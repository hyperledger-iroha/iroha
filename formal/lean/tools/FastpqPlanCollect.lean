import FastpqPlanEntry

/-! Ordered collection of the five MultiproofPlan results. The two
headers in a plan describe indices and sibling positions. They have the
same lengths as the corresponding FriRound vectors after preflight,
but different element layouts and independent backing pointers.

The loop models Rust 1.99.1's Result::from_iter, try_process,
GenericShunt, SpecFromIterNested and extend_desugared. At stride 96
the minimum initial capacity is four. The shunt's lower hint is zero.
The fifth successful item triggers reserve(1), growing to eight slots.
A residual stops iteration and leaves the initialized prefix to drop.
An infallible Vec allocation failure is an abort, not a plan error.

The source model uses the previously checked constructor moves. Matching
the specialized iterator code to this loop, obtaining the producer
temporaries and implementing the allocator and destructor effects remain
outside the machine-code windows. -/

-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::fn new(queries: &[usize])
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::pub(super) const FRI_LENGTHS:
namespace Fastpq.Security.PlanCollect
open ProofArrays (DeepProof positions groups shape expected round preflight)
open BodyArguments (proofSlot entrySP)
open HeapBridge (dst Placed)
open HeapPlan (Address)
open ReturnBytes (Memory copy)
open DecodedHeap (header)
open DecodeMoves (execute piece)
set_option maxRecDepth 16384
set_option maxHeartbeats 3000000

/-- The index sequence is generated from the initial queries alone. -/
def folded (d : DeepProof) : Nat → List Nat
  | 0 => positions d
  | i+1 => QueryPaths.groups (shape i).1 ((folded d i).map (fun j => (j,())))

structure Input where
  index : Fin 5
  leaves : Nat
  indices : List Nat

def input (d : DeepProof) (i : Fin 5) : Input :=
  ⟨i,(shape i.val).1,folded d (i.val+1)⟩

def requests (d : DeepProof) := (List.finRange 5).map (input d)

theorem geometry (d : DeepProof) :
    (requests d).map Input.index = [0,1,2,3,4] ∧
      (requests d).map Input.leaves = [524288,32768,4096,512,128] := by
  exact ⟨rfl,rfl⟩

theorem derived (d : DeepProof) (ok : preflight d = true) (i : Nat) (hi : i < 5) :
    folded d (i+1) = groups d i := by
  simp only [preflight,Bool.and_eq_true,List.all_eq_true,List.mem_range] at ok
  induction i with
  | zero =>
    have h := ok.2 0 hi
    simp only [ProofArrays.checkRound,Bool.and_eq_true,decide_eq_true_eq] at h
    exact h.1.1.symm
  | succ i ih =>
    have h := ok.2 (i+1) hi
    simp only [ProofArrays.checkRound,Bool.and_eq_true,decide_eq_true_eq] at h
    rw [folded,ih (by omega)]
    exact h.1.1.symm

/-- Two distinct slots for the constructor's retained vector fields. -/
inductive Field where
  | indices | siblings
  deriving DecidableEq, Repr

def off : Field → Nat
  | .indices => 0
  | .siblings => 24

def request (a : Address) (d : DeepProof) (i : Fin 5) (f : Field) : DecodedHeap.Request :=
  let n := HeapBuild.dimensions d i
  let h := match f with
    | .indices => HeapBuild.buffer a (27+2*i.val) n.1 n.1 8
    | .siblings => HeapBuild.buffer a (28+2*i.val) n.2 (HeapBuild.grow n.2) 8
  ⟨proofSlot+(520+96*i.val+off f),8,if f = .indices then 8 else 16,h⟩

theorem indexed (a : Address) (d : DeepProof) (i : Fin 5) (f : Field) :
    (dst a d)[27+2*i.val+off f/24]? = some (request a d i f) := by
  have cases5 : i = 0 ∨ i = 1 ∨ i = 2 ∨ i = 3 ∨ i = 4 := by omega
  rcases cases5 with rfl|rfl|rfl|rfl|rfl <;> cases f <;> rfl

theorem lengths (a : Address) (d : DeepProof) (ok : preflight d = true) (i : Fin 5) :
    (input d i).indices = groups d i.val ∧
    (request a d i .indices).header.length = (round d i.val).groups.length ∧
    (request a d i .siblings).header.length = (round d i.val).siblings.length := by
  refine ⟨derived _ ok _ i.isLt,?_⟩
  change (HeapBuild.dimensions d i).1 = (round d i.val).groups.length ∧
    (HeapBuild.dimensions d i).2 = (round d i.val).siblings.length
  rw [HeapBuild.dimensions_eq d ok]
  exact ⟨rfl,rfl⟩

/-- Materialize one successful Result locally. Neither the collection
buffer nor any of the other four Results is read by this producer. -/
def writes (i : Fin 5) :=
  PlanMoves.makePlan ((piece .rounds).src+96*i.val) PlanMoves.resultSlot

def payload (m : Memory) (i : Fin 5) : Memory :=
  fun j => execute (writes i) m (PlanMoves.resultSlot+8+j)

def slot (i : Fin 5) (f : Field) :=
  PlanMoves.origin (HeapBridge.origin (proofSlot+(520+96*i.val+off f)))

theorem source (i : Fin 5) (f : Field) :
    let p := PlanMoves.resultSlot+8+off f
    DecodeMoves.origin (writes i).reverse p 16 = some (slot i f) ∧
    DecodeMoves.origin (writes i).reverse (p+16) 8 = some (slot i f+16) := by
  have cases5 : i = 0 ∨ i = 1 ∨ i = 2 ∨ i = 3 ∨ i = 4 := by omega
  rcases cases5 with rfl|rfl|rfl|rfl|rfl <;> cases f <;> decide +kernel

theorem produced (m : Memory) (a : Address) (d : DeepProof) (ok : Placed a d)
    (i : Fin 5) (f : Field) :
    header (payload (PlanEntry.tape m a d) i) (off f) = some (request a d i f).header := by
  have read := PlanEntry.filled m a d ok (request a d i f)
    (List.mem_of_getElem? (indexed a d i f))
  change header _ (slot i f) = _ at read
  refine Eq.trans ?_ read
  apply DecodeMoves.header_eq
  intro j hj
  unfold payload
  rw [← Nat.add_assoc]
  by_cases lt : j < 16
  · exact DecodeMoves.origin_ok _ _ _ _ _ (source i f).1 j lt
  obtain ⟨k,rfl⟩ := Nat.exists_eq_add_of_le (Nat.le_of_not_gt lt)
  rw [← Nat.add_assoc,← Nat.add_assoc]
  exact DecodeMoves.origin_ok _ _ _ _ _ (source i f).2 k (by omega)

structure Allocation where
  first : Option Nat
  grown : Option Nat

/-- The two addresses describe successive lifetimes. In particular
the allocator may extend in place. -/
def Fits (u v : Nat) : Prop :=
  entrySP ≤ u ∧ u%8 = 0 ∧ u+384 ≤ 2^64 ∧
  entrySP ≤ v ∧ v%8 = 0 ∧ v+768 ≤ 2^64

def write (m record : Memory) (dst : Nat) : Memory :=
  fun p => if dst ≤ p ∧ p < dst+96 then record (p-dst) else m p

/-- Allocator growth is specified by its byte effect. Read the old
allocation before invalidating it. The preserved prefix belongs to
the new allocation even if the addresses overlap. -/
def grow (m : Memory) (u v : Nat) (n : Nat) : Memory :=
  fun p => if v ≤ p ∧ p < v+n then m (u+(p-v))
    else if v+n ≤ p ∧ p < v+2*n then none else ReportDrop.unmap m u n p

structure Vec where
  mem : Memory
  ptr : Nat
  len : Nat
  cap : Nat

def push (s : Vec) (alloc : Allocation) (record : Memory) : Option Vec := do
  let t ← if s.len = s.cap then do
      let cap := max 4 (max (2*s.cap) (s.len+1))
      if s.cap = 0 then
        pure (Vec.mk s.mem (← alloc.first) 0 cap)
      else
        let v ← alloc.grown
        pure (Vec.mk (grow s.mem s.ptr v (96*s.cap)) v s.len cap)
    else pure s
  return ⟨write t.mem record (t.ptr+96*t.len),t.ptr,t.len+1,t.cap⟩

/-- A residual carries the owned prefix for destruction. Abort records
the element that had already been produced at allocation failure. -/
inductive Exit (ε : Type) where
  | done (s : Vec)
  | residual (index : Fin 5) (e : ε) (owned : Vec)
  | abort (index : Fin 5) (owned : Vec)

variable {ε : Type}

def loop (alloc : Allocation) (mapPlan : Input → Except ε Memory) :
    List Input → Vec → Exit ε
  | [],s => .done s
  | x::xs,s =>
    match mapPlan x with
    | .error e => .residual x.index e s
    | .ok record =>
      match push s alloc record with
      | none => .abort x.index s
      | some t => loop alloc mapPlan xs t

def mapped (tape : Memory) (fail : Input → Option ε) (x : Input) : Except ε Memory :=
  match fail x with
  | some e => .error e
  | none => .ok (payload tape x.index)

def collect (d : DeepProof) (m tape : Memory) (alloc : Allocation)
    (fail : Input → Option ε) : Exit ε :=
  loop alloc (mapped tape fail) (requests d) ⟨m,8,0,0⟩

/-- Closed forms for the successive initialized prefixes, with no
assumptions about the other contents of the allocation. -/
def one (m tape : Memory) (u : Nat) := write m (payload tape 0) u
def two (m tape : Memory) (u : Nat) := write (one m tape u) (payload tape 1) (u+96)
def three (m tape : Memory) (u : Nat) := write (two m tape u) (payload tape 2) (u+192)
def four (m tape : Memory) (u : Nat) := write (three m tape u) (payload tape 3) (u+288)
def five (m tape : Memory) (u v : Nat) :=
  write (grow (four m tape u) u v 384) (payload tape 4) (v+384)

def before (m tape : Memory) (u : Nat) (i : Fin 5) : Vec :=
  match i.val with
  | 0 => ⟨m,8,0,0⟩
  | 1 => ⟨one m tape u,u,1,4⟩
  | 2 => ⟨two m tape u,u,2,4⟩
  | 3 => ⟨three m tape u,u,3,4⟩
  | _ => ⟨four m tape u,u,4,4⟩

def Clear (d : DeepProof) (fail : Input → Option ε) :=
  ∀ i : Fin 5, fail (input d i) = none

theorem first_abort (d : DeepProof) (m tape : Memory) (v : Option Nat)
    (fail : Input → Option ε) (ok : fail (input d 0) = none) :
    collect d m tape ⟨none,v⟩ fail = .abort 0 ⟨m,8,0,0⟩ := by
  change loop _ _ (input d 0 :: _) _ = _
  rw [loop,mapped,ok]
  rfl

theorem first_error (d : DeepProof) (m tape : Memory) (u : Nat) (v : Option Nat)
    (fail : Input → Option ε) (i : Fin 5) (e : ε)
    (earlier : ∀ j : Fin 5, j < i → fail (input d j) = none)
    (bad : fail (input d i) = some e) :
    collect d m tape ⟨some u,v⟩ fail = .residual i e (before m tape u i) := by
  have cases5 : i = 0 ∨ i = 1 ∨ i = 2 ∨ i = 3 ∨ i = 4 := by omega
  change loop _ _ [input d 0,input d 1,input d 2,input d 3,input d 4] _ = _
  rcases cases5 with rfl|rfl|rfl|rfl|rfl
  · rw [loop,mapped,bad]; rfl
  · have e0 := earlier 0 (by decide)
    simp only [loop,mapped,e0,bad]
    rfl
  · have e0 := earlier 0 (by decide)
    have e1 := earlier 1 (by decide)
    simp only [loop,mapped,e0,e1,bad]
    rfl
  · have e0 := earlier 0 (by decide)
    have e1 := earlier 1 (by decide)
    have e2 := earlier 2 (by decide)
    simp only [loop,mapped,e0,e1,e2,bad]
    rfl
  · have e0 := earlier 0 (by decide)
    have e1 := earlier 1 (by decide)
    have e2 := earlier 2 (by decide)
    have e3 := earlier 3 (by decide)
    simp only [loop,mapped,e0,e1,e2,e3,bad]
    rfl

theorem outcome (d : DeepProof) (m tape : Memory) (u : Nat) (v : Option Nat)
    (fail : Input → Option ε) (ok : Clear d fail) :
    collect d m tape ⟨some u,v⟩ fail =
      match v with
      | some p => .done ⟨five m tape u p,p,5,8⟩
      | none => .abort 4 (before m tape u 4) := by
  change loop _ _ [input d 0,input d 1,input d 2,input d 3,input d 4] _ = _
  unfold Clear at ok
  cases v <;>
    simp only [loop,mapped,ok] <;> rfl

theorem initial_error (d : DeepProof) (m tape : Memory) (alloc : Allocation)
    (fail : Input → Option ε) (e : ε) (bad : fail (input d 0) = some e) :
    collect d m tape alloc fail = .residual 0 e ⟨m,8,0,0⟩ := by
  change loop _ _ (input d 0 :: _) _ = _
  rw [loop,mapped,bad]
  rfl

private theorem checked (alloc : Allocation) (tape : Memory) (fail : Input → Option ε)
    (xs : List Input) (s t : Vec) (done : loop alloc (mapped tape fail) xs s = .done t) :
    ∀ x ∈ xs, fail x = none := by
  induction xs generalizing s with
  | nil => simp
  | cons x xs ih =>
    simp only [loop,mapped] at done
    cases h : fail x with
    | some e => simp only [h] at done; contradiction
    | none =>
      simp only [h] at done
      split at done
      · contradiction
      · intro y hy
        rcases List.mem_cons.mp hy with rfl|rest
        · exact h
        · exact ih _ done y rest

theorem success_iff (d : DeepProof) (m tape : Memory) (alloc : Allocation)
    (fail : Input → Option ε) (s : Vec) :
    collect d m tape alloc fail = .done s ↔ Clear d fail ∧
      ∃ u v, alloc = ⟨some u,some v⟩ ∧ s = ⟨five m tape u v,v,5,8⟩ := by
  constructor
  · intro h
    have all : Clear d fail := by
      intro i
      apply checked _ _ _ _ _ _ h (input d i)
      exact List.mem_map.mpr ⟨i,by simp,rfl⟩
    refine ⟨all,?_⟩
    obtain ⟨_|u,_|v⟩ := alloc
    · rw [first_abort _ _ _ _ _ (all 0)] at h; contradiction
    · rw [first_abort _ _ _ _ _ (all 0)] at h; contradiction
    · rw [outcome _ _ _ _ _ _ all] at h; contradiction
    · rw [outcome _ _ _ _ _ _ all] at h
      exact ⟨u,v,rfl,(Exit.done.inj h).symm⟩
  · rintro ⟨all,u,v,rfl,rfl⟩
    exact outcome _ _ _ _ (some v) _ all

private theorem at_write (m r : Memory) (p j : Nat) (lt : j < 96) :
    write m r p (p+j) = r j := by
  simp [write,lt]

private theorem away (m r : Memory) (p j : Nat) (out : j < p ∨ p+96 ≤ j) :
    write m r p j = m j := by
  unfold write
  split <;> first | omega | rfl

theorem prefix_byte (m tape : Memory) (u : Nat) (i : Fin 5) (hi : i.val < 4)
    (j : Nat) (hj : j < 96) :
    four m tape u (u+96*i.val+j) = payload tape i j := by
  have cases4 : i = 0 ∨ i = 1 ∨ i = 2 ∨ i = 3 := by omega
  unfold four three two one
  rcases cases4 with rfl|rfl|rfl|rfl
  · change write _ _ (u+288) (u+j) = _
    rw [away _ _ _ _ (by omega),away _ _ _ _ (by omega),away _ _ _ _ (by omega)]
    exact at_write _ _ _ _ hj
  · change write _ _ (u+288) (u+96+j) = _
    rw [away _ _ _ _ (by omega),away _ _ _ _ (by omega)]
    exact at_write _ _ _ _ hj
  · change write _ _ (u+288) (u+192+j) = _
    rw [away _ _ _ _ (by omega)]
    exact at_write _ _ _ _ hj
  · exact at_write _ _ _ _ hj

theorem grown_byte (m : Memory) (u v j : Nat) (hj : j < 384) :
    grow m u v 384 (v+j) = m (u+j) := by
  simp [grow,hj]

/-- Every initialized byte is in the correct 96-byte element. This
includes uninitialized padding represented by none. -/
theorem ordered (m tape : Memory) (u v : Nat)
    (i : Fin 5) (j : Nat) (hj : j < 96) :
    five m tape u v (v+96*i.val+j) = payload tape i j := by
  unfold five
  by_cases hi : i.val < 4
  · rw [away _ _ _ _ (by omega),Nat.add_assoc,grown_byte _ _ _ _ (by omega),← Nat.add_assoc]
    exact prefix_byte _ _ _ _ hi _ hj
  · have eq : i = 4 := by omega
    subst i
    exact at_write _ _ _ _ hj

def Outside (p u v : Nat) := (p < u ∨ u+384 ≤ p) ∧ (p < v ∨ v+768 ≤ p)

theorem live (m tape : Memory) (p u v : Nat) (outside : Outside p u v) :
    five m tape u v p = m p := by
  unfold Outside at outside
  rw [five,away _ _ _ _ (by omega),grow]
  have off : four m tape u p = m p := by
    unfold four three two one
    rw [away _ _ _ _ (by omega),away _ _ _ _ (by omega),
      away _ _ _ _ (by omega),away _ _ _ _ (by omega)]
  simp only [ReportDrop.unmap,show ¬(u ≤ p ∧ p < u+384) by omega,↓reduceIte,
    show ¬(v ≤ p ∧ p < v+384) by omega,show ¬(v+384 ≤ p ∧ p < v+2*384) by omega,off]

theorem collected (m base : Memory) (a : Address) (d : DeepProof) (ok : Placed a d)
    (u v : Nat) (i : Fin 5) (f : Field) :
    header (five base (PlanEntry.tape m a d) u v) (v+96*i.val+off f) =
      some (request a d i f).header := by
  refine Eq.trans ?_ (produced m a d ok i f)
  apply DecodeMoves.header_eq
  intro j hj
  rw [Nat.add_assoc]
  exact ordered _ _ u v i (off f+j) (by cases f <;> simp only [off] <;> omega)

/-- The three copy destinations in Vec::try_from and Result::expect.
After setting len=0, Rust takes the array, drops the empty Vec (freeing
the full eight-element allocation) and moves the Result payload. -/
def scratch := DecodeMoves.plansSP-0x10-0x240+0x38
def result := DecodeMoves.plansSP+0x588
def target := (piece .rounds).src

theorem copies : PlanMoves.tryInto =
    [⟨PlanMoves.dataSlot,scratch,480⟩,⟨scratch,result,480⟩,⟨result,target,480⟩] := rfl

def transfer (s : Vec) : Memory :=
  let empty := {s with len := 0}
  let first := copy empty.mem empty.ptr scratch 480
  let second := copy first scratch result 480
  copy (ReportDrop.unmap second empty.ptr (96*empty.cap)) result target 480

def tryArray (s : Vec) : Except Vec Memory :=
  if s.len = 5 then .ok (transfer s) else .error s

theorem wrong_length (s : Vec) (bad : s.len ≠ 5) : tryArray s = .error s := by
  simp [tryArray,bad]

private theorem copied (m : Memory) (src dest j : Nat) (ok : j < 480) :
    copy m src dest 480 (dest+j) = m (src+j) := by simp [copy,ok]

theorem transferred (m : Memory) {v : Nat} (above : entrySP ≤ v) (j : Nat) (ok : j < 480) :
    transfer ⟨m,v,5,8⟩ (target+j) = m (v+j) := by
  have low : result+480 ≤ entrySP := by decide
  simp only [transfer]
  rw [copied _ _ _ _ ok]
  simp only [ReportDrop.unmap,show ¬(v ≤ result+j ∧ result+j < v+96*8) by omega,↓reduceIte]
  rw [copied _ _ _ _ ok,copied _ _ _ _ ok]

def Protected (p u v : Nat) :=
  Outside p u v ∧ (p < scratch ∨ scratch+480 ≤ p) ∧
    (p < result ∨ result+480 ≤ p) ∧ (p < target ∨ target+480 ≤ p)

theorem protected_byte (m tape : Memory) (p u v : Nat) (safe : Protected p u v) :
    transfer ⟨five m tape u v,v,5,8⟩ p = m p := by
  have off := safe.1
  unfold Protected Outside at safe
  simp only [transfer,copy,ReportDrop.unmap,
    show ¬(target ≤ p ∧ p < target+480) by omega,
    show ¬(scratch ≤ p ∧ p < scratch+480) by omega,
    show ¬(result ≤ p ∧ p < result+480) by omega,
    show ¬(v ≤ p ∧ p < v+96*8) by omega,↓reduceIte,live m tape p u v off]

theorem freed (m : Memory) {v : Nat} (above : entrySP ≤ v) (p : Nat)
    (lo : v ≤ p) (hi : p < v+768) : transfer ⟨m,v,5,8⟩ p = none := by
  have low : target+480 ≤ entrySP := by decide
  simp only [transfer,copy,ReportDrop.unmap,show ¬(target ≤ p ∧ p < target+480) by omega,
    lo,show p < v+96*8 by omega,and_self,↓reduceIte]

theorem element (m base : Memory) (a : Address) (d : DeepProof) (ok : Placed a d)
    {u v : Nat} (fit : Fits u v) (i : Fin 5) (f : Field) :
    header (transfer ⟨five base (PlanEntry.tape m a d) u v,v,5,8⟩)
        (target+96*i.val+off f) = some (request a d i f).header := by
  refine Eq.trans ?_ (collected m base a d ok u v i f)
  apply DecodeMoves.header_eq
  intro j hj
  have lim : off f ≤ 24 := by cases f <;> decide
  simp only [Nat.add_assoc]
  exact transferred _ fit.2.2.2.1 _ (by omega)

theorem matches_decoder (m base : Memory) (a : Address) (d : DeepProof) (ok : Placed a d)
    {u v : Nat} (fit : Fits u v) (i : Fin 5) (f : Field) :
    header (transfer ⟨five base (PlanEntry.tape m a d) u v,v,5,8⟩)
      (target+96*i.val+off f) =
    header (PlanEntry.build m a d) (request a d i f).slot := by
  have mem := List.mem_of_getElem? (indexed a d i f)
  exact (element m base a d ok fit i f).trans (PlanEntry.initialized m a d ok _ mem).2.symm

/-- Completion exposes the indexed headers, the original live bytes and
the discharge of the allocation. Only allocator placement and successful
producer results are required. No output-memory observations are inputs. -/
theorem retained (m base : Memory) (a : Address) (d : DeepProof) (ok : Placed a d)
    {u v : Nat} (fit : Fits u v) (fail : Input → Option ε) (success : Clear d fail) :
    ∃ s after, collect d base (PlanEntry.tape m a d) ⟨some u,some v⟩ fail = .done s ∧
      s.ptr = v ∧ s.len = 5 ∧ s.cap = 8 ∧ tryArray s = .ok after ∧
      (∀ i f, header s.mem (v+96*i.val+off f) = some (request a d i f).header ∧
        header after (target+96*i.val+off f) = some (request a d i f).header) ∧
      (∀ p, Outside p u v → s.mem p = base p) ∧
      (∀ p, Protected p u v → after p = base p) ∧
      (∀ p, v ≤ p → p < v+768 → after p = none) := by
  let s : Vec := ⟨five base (PlanEntry.tape m a d) u v,v,5,8⟩
  exact ⟨s,transfer s,outcome _ _ _ _ (some v) _ success,rfl,rfl,rfl,rfl,
    fun i f => ⟨collected _ _ _ _ ok u v i f,element _ _ _ _ ok fit i f⟩,
    fun p => live _ _ p _ _,fun p => protected_byte _ _ p _ _,freed _ fit.2.2.2.1⟩

end Fastpq.Security.PlanCollect
