import FastpqDeployObjectEntry

/-! Immutable byte views used by the retained verifier MIR. A Stack is
the initialized, immutable memory supplied by the caller. The descriptor
carries the allocation identity and extent through both pointer casts.
Validity checks the descriptor arithmetic, including a representable
one-past address. It does not establish allocation liveness on the host. -/
namespace Fastpq.Security.DeployMir
open WideStack (Stack get)
open NoritoProof (Bytes)

structure Slice where
  owner : Nat
  base : Nat
  capacity : Nat
  offset : Nat
  len : Nat
  deriving DecidableEq, Repr

def Slice.ptr (s : Slice) := s.base + s.offset
def Slice.bytes (s : Slice) (m : Stack) := get m s.ptr s.len

def Slice.Valid (s : Slice) : Prop :=
  0 < s.base ∧ s.capacity < 2^63 ∧ s.base + s.capacity < 2^64 ∧
  s.offset + s.len ≤ s.capacity

instance (s : Slice) : Decidable s.Valid := by unfold Slice.Valid; infer_instance

def Slice.left (s : Slice) (i : Nat) := {s with len := i}
def Slice.right (s : Slice) (i : Nat) :=
  {s with offset := s.offset + i, len := s.len - i}

/-- A thin raw pointer after PtrToPtr. The byte length of its source
slice is no longer part of the pointer. -/
structure Pointer where
  owner : Nat
  base : Nat
  capacity : Nat
  offset : Nat
  deriving DecidableEq, Repr

def Slice.asPtr (s : Slice) : Pointer := ⟨s.owner,s.base,s.capacity,s.offset⟩
def Pointer.as32 (p : Pointer) : Slice := ⟨p.owner,p.base,p.capacity,p.offset,32⟩

inductive Fault where
  | invalid
  | bounds
  | unwrap
  deriving DecidableEq, Repr

inductive TryFromSliceError where
  | wrongLength
  deriving DecidableEq, Repr

/-- bb0 unsizing preserves the pointer. A short split would unwind. -/
def unsize64 (s : Slice) : Except Fault Slice :=
  if s.Valid ∧ s.len = 64 then .ok s else .error .invalid

def splitAt (s : Slice) (i : Nat) : Except Fault (Slice × Slice) :=
  if s.Valid then
    if i ≤ s.len then .ok (s.left i,s.right i) else .error .bounds
  else .error .invalid

/-- bb1 and bb8 inspect metadata before the thin cast in bb13 and bb20. -/
def asArray32 (s : Slice) : Except Fault (Option Slice) :=
  if s.Valid then
    if s.len = 32 then .ok (some s.asPtr.as32) else .ok none
  else .error .invalid

def try32 (s : Slice) : Except Fault (Except TryFromSliceError Slice) :=
  match asArray32 s with
  | .error e => .error e
  | .ok none => .ok (.error .wrongLength)
  | .ok (some a) => .ok (.ok a)

def unwrap : Except TryFromSliceError Slice → Except Fault Slice
  | .ok s => .ok s
  | .error _ => .error .unwrap

/-- The second operand is the local array _21.0 borrowed by _27.
The left operand is read directly through its pointer. -/
def rawEq (m : Stack) (s : Slice) (rhs : Bytes) : Except Fault Bool :=
  if s.Valid ∧ s.len = 32 ∧ rhs.length = 32 then
    .ok ((List.range 32).all fun i => rhs[i]? == some (m (s.ptr+i)))
  else .error .invalid

/-- bb21 reaches the bad-signature return without raw_eq or unwrap. -/
def compare32 (m : Stack) (s : Slice) (rhs : Bytes) : Except Fault Bool :=
  if rhs.length = 32 then
    match asArray32 s with
    | .error e => .error e
    | .ok none => .ok false
    | .ok (some a) => rawEq m a rhs
  else .error .invalid

theorem Slice.Valid.bounds {s : Slice} (h : s.Valid) :
    0 < s.ptr ∧ s.ptr + s.len < 2^64 ∧ s.len < 2^63 ∧
    ∀ i < s.len, s.base ≤ s.ptr+i ∧ s.ptr+i < s.base+s.capacity := by
  unfold Slice.Valid at h
  unfold Slice.ptr
  refine ⟨by omega,by omega,by omega,?_⟩
  intro i hi
  omega

structure Partition (m : Stack) (s : Slice) (i : Nat) : Prop where
  split : splitAt s i = .ok (s.left i,s.right i)
  leftValid : (s.left i).Valid
  rightValid : (s.right i).Valid
  leftLen : (s.left i).len = i
  remaining : (s.right i).len = s.len-i
  provenance : (s.left i).owner = s.owner ∧ (s.right i).owner = s.owner ∧
    (s.left i).base = s.base ∧ (s.right i).base = s.base ∧
    (s.left i).capacity = s.capacity ∧ (s.right i).capacity = s.capacity
  start : (s.left i).ptr = s.ptr
  adjacent : (s.left i).ptr + (s.left i).len = (s.right i).ptr
  finish : (s.right i).ptr + (s.right i).len = s.ptr + s.len
  disjoint : ∀ j < (s.left i).len, ∀ k < (s.right i).len,
    (s.left i).ptr + j < (s.right i).ptr + k
  take : (s.left i).bytes m = (s.bytes m).take i
  drop : (s.right i).bytes m = (s.bytes m).drop i
  join : (s.left i).bytes m ++ (s.right i).bytes m = s.bytes m

theorem partition (m : Stack) {s : Slice} (h : s.Valid) {i : Nat} (inside : i ≤ s.len) :
    Partition m s i := by
  have adj : s.ptr+i = (s.right i).ptr := Nat.add_assoc _ _ _
  have join : s.bytes m = (s.left i).bytes m ++ (s.right i).bytes m := by
    have range : List.range s.len = List.range (i+(s.len-i)) := by
      rw [Nat.add_sub_of_le inside]
    unfold Slice.bytes WideStack.get
    rw [range,List.range_add,List.map_append,List.map_map,← adj]
    simp only [Nat.add_assoc]
    rfl
  have len : ((s.left i).bytes m).length = i := by simp [Slice.bytes,Slice.left,WideStack.get]
  refine ⟨by simp [splitAt,h,inside],?_,?_,rfl,rfl,⟨rfl,rfl,rfl,rfl,rfl,rfl⟩,
    rfl,adj,?_,?_,?_,?_,join.symm⟩
  · exact ⟨h.1,h.2.1,h.2.2.1,Nat.le_trans (Nat.add_le_add_left inside _) h.2.2.2⟩
  · refine ⟨h.1,h.2.1,h.2.2.1,?_⟩
    change s.offset+i+(s.len-i) ≤ s.capacity
    rw [Nat.add_assoc,Nat.add_sub_of_le inside]
    exact h.2.2.2
  · rw [← adj,Nat.add_assoc]
    exact congrArg (s.ptr + ·) (Nat.add_sub_of_le inside)
  · intro j hj k _
    change j < i at hj
    rw [← adj]
    change s.ptr+j < s.ptr+i+k
    omega
  · rw [join,List.take_left' len]
  · rw [join,List.drop_left' len]

theorem cast32 {s : Slice} (h : s.Valid) (w : s.len = 32) :
    s.asPtr.as32 = s ∧ asArray32 s = .ok (some s) ∧ try32 s = .ok (.ok s) := by
  have same : s.asPtr.as32 = s := by
    cases s
    simp only [Slice.asPtr,Pointer.as32] at *
    rw [w]
  have ok : asArray32 s = .ok (some s) := by simp [asArray32,h,w,same]
  exact ⟨same,ok,by rw [try32,ok]⟩

theorem wrongLength (m : Stack) {s : Slice} (h : s.Valid) (w : s.len ≠ 32)
    {rhs : Bytes} (len : rhs.length = 32) :
    asArray32 s = .ok none ∧ try32 s = .ok (.error .wrongLength) ∧
    unwrap (.error .wrongLength) = .error .unwrap ∧
    compare32 m s rhs = .ok false := by
  have no : asArray32 s = .ok none := by simp [asArray32,h,w]
  exact ⟨no,by rw [try32,no],rfl,by simp [compare32,len,no]⟩

theorem outOfBounds {s : Slice} (h : s.Valid) {i : Nat} (bad : s.len < i) :
    splitAt s i = .error .bounds := by simp [splitAt,h,Nat.not_le.mpr bad]

theorem invalid (m : Stack) {s : Slice} (h : ¬s.Valid) (i : Nat) (rhs : Bytes) :
    unsize64 s = .error .invalid ∧ splitAt s i = .error .invalid ∧
    try32 s = .error .invalid ∧ rawEq m s rhs = .error .invalid ∧
    compare32 m s rhs = .error .invalid := by
  simp [unsize64,splitAt,try32,asArray32,rawEq,compare32,h]

theorem raw_eq (m : Stack) {s : Slice} (h : s.Valid) (w : s.len = 32)
    {rhs : Bytes} (len : rhs.length = 32) :
    rawEq m s rhs = .ok (s.bytes m == rhs) := by
  simp only [rawEq,h,w,len,and_self,↓reduceIte]
  congr 1
  rw [Bool.eq_iff_iff,beq_iff_eq,List.all_eq_true]
  constructor
  · intro pass
    apply List.ext_getElem
    · simp [Slice.bytes,WideStack.get,w,len]
    intro i _ hi
    have eq := beq_iff_eq.mp (pass i (List.mem_range.mpr (by omega)))
    rw [List.getElem?_eq_getElem hi] at eq
    simpa [Slice.bytes,WideStack.get] using (Option.some.inj eq).symm
  · rintro rfl i hi
    have lt : i < (s.bytes m).length := by rw [len]; exact List.mem_range.mp hi
    rw [List.getElem?_eq_getElem lt]
    simp [Slice.bytes,WideStack.get]

structure Halves (m : Stack) (s : Slice) : Prop extends Partition m s 32 where
  unsized : unsize64 s = .ok s
  rightLen : (s.right 32).len = 32
  leftCast : asArray32 (s.left 32) = .ok (some (s.left 32))
  rightCast : try32 (s.right 32) = .ok (.ok (s.right 32))
  unwrapped : unwrap (.ok (s.right 32)) = .ok (s.right 32)
  eq : ∀ rhs : Bytes, rhs.length = 32 →
    rawEq m (s.left 32) rhs = .ok ((s.bytes m).take 32 == rhs)
  compared : ∀ rhs : Bytes, rhs.length = 32 →
    compare32 m (s.left 32) rhs = .ok ((s.bytes m).take 32 == rhs)

theorem halves (m : Stack) {s : Slice} (h : s.Valid) (w : s.len = 64) : Halves m s := by
  have p := partition m h (i:=32) (by omega)
  have width : (s.right 32).len = 32 := by rw [p.remaining,w]
  have left := (cast32 p.leftValid p.leftLen).2.1
  have right := (cast32 p.rightValid width).2.2
  have eq (rhs : Bytes) (len : rhs.length = 32) :
      rawEq m (s.left 32) rhs = .ok ((s.bytes m).take 32 == rhs) := by
    rw [raw_eq m p.leftValid p.leftLen len,p.take]
  refine ⟨p,by simp [unsize64,h,w],width,left,right,rfl,eq,?_⟩
  intro rhs len
  simp [compare32,len,left,eq rhs len]

#print axioms Slice.Valid.bounds
#print axioms partition
#print axioms cast32
#print axioms wrongLength
#print axioms outOfBounds
#print axioms invalid
#print axioms raw_eq
#print axioms halves
end Fastpq.Security.DeployMir
