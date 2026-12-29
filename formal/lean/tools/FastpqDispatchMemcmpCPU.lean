import FastpqDispatchCopy
import FastpqDispatchMemcmpWords
import FastpqDispatchLanes

/-! Instruction semantics of the arm64e platform comparison on a pair
of 32-byte views. The PC counts words from the entry, and branch
targets use the encoded signed 19-bit displacement. A load uses the
view corresponding to its base register. Loads may be unaligned. The
two views need not be disjoint. The literal address is image-relative.

Only the caller-visible X0 and the first mismatch index are returned.
The index records the address of the LDRB on the left, relative to its
original pointer. Only C and Z are live across the conditional branches.
The path never writes SP, LR, a callee-saved register or data memory.
TODO: establish image selection, executable and readable spans, valid
borrow lifetimes and transfer to this entry from the production node. -/

-- Rust: crates/iroha_crypto/src/hash.rs::impl<T> PartialEq for HashOf<T>
-- Rust: crates/iroha_core/src/state/trigger_lifecycle.rs::pub(crate) fn direct_trigger_lifecycle_origin(
namespace Fastpq.Security.DispatchMemcmp
open DispatchCopy (Bytes)
open DispatchMemcmpWords (code literal offset)
open DispatchLanes (Block cmeq orr uminv index sub)
set_option maxRecDepth 16384
set_option maxHeartbeats 160000

structure Result where
  x0 : Nat
  index : Option Nat

def Correct (m : Bytes) (p : Nat) (s : Bytes) (q : Nat) (r : Result) : Prop :=
  (r = ⟨0, none⟩ ∧ ∀ i, i < 32 → m (p+i) = s (q+i)) ∨
  ∃ i, i < 32 ∧ m (p+i) ≠ s (q+i) ∧ (∀ j, j < i → m (p+j) = s (q+j)) ∧
    r = ⟨sub (m (p+i)) (s (q+i)), some i⟩

theorem unique {m p s q r t} : Correct m p s q r → Correct m p s q t → r = t := by
  rintro (⟨rfl,a⟩ | ⟨i,hi,ne,b,rfl⟩) (⟨rfl,c⟩ | ⟨j,hj,diff,d,rfl⟩)
  · rfl
  · exact (diff (a _ hj)).elim
  · exact (ne (c _ hi)).elim
  · have eq : i = j := by
      have l : ¬ i < j := fun h => ne (d i h)
      have g : ¬ j < i := fun h => diff (b j h)
      omega
    rw [eq]

structure State where
  pc : Nat
  x0 : Nat
  x1 : Nat
  x2 : Nat
  x3 : Nat
  x4 : Nat
  x5 : Nat
  v0 : Block
  v1 : Block
  c : Bool
  z : Bool
  atByte : Option Nat

private def limit : Nat := 2^64
def vec (m : Bytes) (p : Nat) : Block := fun i => m (p+i)
def scalar (n : Nat) : Block := fun i => if i = 0 then UInt8.ofNat n else 0
private def fmov (v : Block) :=
  (v 0).toNat + 256*(v 1).toNat + 65536*(v 2).toNat + 16777216*(v 3).toNat
private def data (lit : List Nat) : Block := fun i => UInt8.ofNat (lit[i]?.getD 0)

private theorem moved (v : Block) : fmov (scalar (uminv v)) = uminv v := by
  have := DispatchLanes.bound v
  simp [fmov,scalar,UInt8.toNat_ofNat',Nat.mod_eq_of_lt (show uminv v < 2^8 by omega)]

private def target (pc w : Nat) :=
  let k := w / 32 % 2^19
  if k < 2^18 then pc+k else pc-(2^19-k)

private def imm (w : Nat) := w / 1024 % 4096
private def post (w : Nat) := w / 4096 % 512

/-- Fixed register selections and operation widths are checked by
matching the entire encoding. An unsupported instruction stops. -/
def step (lit : List Nat) (m : Bytes) (base : Nat) (s : Bytes)
    (r : State) (w : Nat) : Option State :=
  let t := {r with pc := r.pc+1}
  if w == 0xf1004042 then
    let d := if imm w ≤ r.x2 then r.x2 - imm w else r.x2+limit-imm w
    some {t with x2 := d, c := decide (imm w ≤ r.x2), z := decide (r.x2 = imm w)}
  else if w == 0x54000443 then some {t with pc := if !r.c then target r.pc w else t.pc}
  else if w == 0x54000200 then some {t with pc := if r.z then target r.pc w else t.pc}
  else if w == 0x54ffff28 then some {t with pc := if r.c && !r.z then target r.pc w else t.pc}
  else if w == 0x8b020004 then some {t with x4 := (r.x0+r.x2) % limit}
  else if w == 0x8b020025 then some {t with x5 := (r.x1+r.x2) % limit}
  else if w == 0xd503201f then some t
  else if w == 0x3cc10400 then some {t with v0 := vec m r.x0, x0 := (r.x0+post w) % limit}
  else if w == 0x3cc10421 then some {t with v1 := vec s r.x1, x1 := (r.x1+post w) % limit}
  else if w == 0x6e218c01 then some {t with v1 := cmeq r.v0 r.v1}
  else if w == 0x6e31a820 then some {t with v0 := scalar (uminv r.v1)}
  else if w == 0x1e260003 then some {t with x3 := fmov r.v0}
  else if w == 0x340001a3 || w == 0x34000063 then
    some {t with pc := if r.x3 = 0 then target r.pc w else t.pc}
  else if w == 0xaa0403e0 then some {t with x0 := r.x4}
  else if w == 0xaa0503e1 then some {t with x1 := r.x5}
  else if w == 0xca000000 then some {t with x0 := 0}
  else if w == 0x9cfffc40 then
    if 4*target (offset/4+r.pc) w = offset-16 ∧ lit.length = 16 then
      some {t with v0 := data lit}
    else none
  else if w == 0x4ea01c21 then some {t with v1 := orr r.v1 r.v0}
  else if w == 0x6e31a821 then some {t with v1 := scalar (uminv r.v1)}
  else if w == 0x1e260023 then some {t with x3 := fmov r.v1}
  else if w == 0xd1004063 then some {t with x3 := (r.x3 + limit - imm w) % limit}
  else if w == 0x38636800 then
    let addr := (r.x0+r.x3) % limit
    some {t with x0 := (m addr).toNat, atByte := some (addr-base)}
  else if w == 0x38636821 then some {t with x1 := (s ((r.x1+r.x3) % limit)).toNat}
  else if w == 0xcb010000 then some {t with x0 := (r.x0 + limit - r.x1) % limit}
  else none

def tick (ws lit : List Nat) (m : Bytes) (base : Nat) (s : Bytes) (r : State) :
    Nat → Option Result
  | 0 => none
  | n+1 => do
    let w ← ws[r.pc]?
    if w = 0xd65f03c0 then return ⟨r.x0,r.atByte⟩
    tick ws lit m base s (← step lit m base s r w) n

/-- Exactly 33 steps suffice on the longest path for X2 = 32. All
other lengths are outside the caller specialization. -/
def run (ws lit : List Nat) (m : Bytes) (p : Nat) (s : Bytes) (q n : Nat) : Option Result :=
  if n = 32 then tick ws lit m p s ⟨0,p,q,n,0,0,0,scalar 0,scalar 0,false,false,none⟩ 33
  else none

private def test (pc : Nat) (m : Bytes) (a : Nat) (s : Bytes) (b x2 x4 x5 : Nat) : State :=
  let mask := cmeq (vec m a) (vec s b)
  let low := scalar (uminv mask)
  ⟨pc,(a+16)%limit,(b+16)%limit,x2,fmov low,x4,x5,low,mask,true,decide (x2 = 0),none⟩

private def start (m : Bytes) (p : Nat) (s : Bytes) (q : Nat) (pc : Nat) :=
  test pc m p s q 16 ((p+16)%limit) ((q+16)%limit)

private def last (m : Bytes) (a : Nat) (s : Bytes) (b : Nat) (pc : Nat) :=
  test pc m a s b 0 a b

/-- Stop before the next conditional fetch. This lets the proof
split on W3 without reducing later instructions speculatively. -/
private def walk (m : Bytes) (p : Nat) (s : Bytes) (r : State) : Nat → Option State
  | 0 => some r
  | n+1 => do
    let w ← code[r.pc]?
    if w = 0xd65f03c0 then none
    else walk m p s (← step literal m p s r w) n

private theorem follow (m : Bytes) (p : Nat) (s : Bytes) (fuel count : Nat) (r t : State)
    (go : walk m p s r count = some t) :
    tick code literal m p s r (fuel+count) = tick code literal m p s t fuel := by
  induction count generalizing r with
  | zero =>
    cases go
    rfl
  | succ n ih =>
    rw [walk] at go
    rw [Nat.add_succ,tick]
    cases h : code[r.pc]? with
    | none => simp [h] at go
    | some w =>
      by_cases ret : w = 0xd65f03c0
      · simp [h,ret] at go
      cases st : step literal m p s r w with
      | none => simp [h,ret,st] at go
      | some u =>
        simp [h,ret,st] at go
        simpa [ret,st] using ih u go

private theorem prefix32 (m : Bytes) (p : Nat) (s : Bytes) (q : Nat) :
    run code literal m p s q 32 = tick code literal m p s (start m p s q 13) 20 := by
  let r : State := ⟨8,p,q,16,0,(p+16)%limit,(q+16)%limit,scalar 0,scalar 0,true,false,none⟩
  exact (follow m p s 25 8 ⟨0,p,q,32,0,0,0,scalar 0,scalar 0,false,false,none⟩ r rfl).trans
    (follow m p s 20 5 r (start m p s q 13) rfl)

private theorem next32 (m : Bytes) (p : Nat) (s : Bytes) (q : Nat) :
    tick code literal m p s (start m p s q 14) 19 =
      tick code literal m p s (last m ((p+16)%limit) s ((q+16)%limit) 23) 10 := by
  let r : State := {start m p s q 14 with pc := 18, x2 := 0, z := true}
  exact (follow m p s 15 4 (start m p s q 14) r rfl).trans
    (follow m p s 10 5 r (last m ((p+16)%limit) s ((q+16)%limit) 23) rfl)

private theorem zero32 (m : Bytes) (p a : Nat) (s : Bytes) (b : Nat) :
    tick code literal m p s (last m a s b 24) 9 = some ⟨0,none⟩ := by
  rfl

private theorem branch1 (m : Bytes) (p : Nat) (s : Bytes) (q : Nat) :
    tick code literal m p s (start m p s q 13) 20 =
      tick code literal m p s (start m p s q
        (if uminv (cmeq (vec m p) (vec s q)) = 0 then 26 else 14)) 19 := by
  refine follow m p s 19 1 (start m p s q 13) _ ?_
  rw [← moved (cmeq (vec m p) (vec s q))]
  rfl

private theorem branch2 (m : Bytes) (p a : Nat) (s : Bytes) (b : Nat) :
    tick code literal m p s (last m a s b 23) 10 =
      tick code literal m p s (last m a s b
        (if uminv (cmeq (vec m a) (vec s b)) = 0 then 26 else 24)) 9 := by
  refine follow m p s 9 1 (last m a s b 23) _ ?_
  rw [← moved (cmeq (vec m a) (vec s b))]
  rfl

private def addr (a i : Nat) :=
  ((a+16)%limit + ((i+limit-16)%limit)) % limit

private theorem reload (a i : Nat) (left : a+16 ≤ 2^64) (small : i < 16) :
    addr a i = a+i := by
  unfold addr limit
  omega

private theorem ramp : ∀ i, i < 16 → data literal i = UInt8.ofNat i := by
  intro i hi
  have : ∀ j : Fin 16, data literal j.val = UInt8.ofNat j.val := by decide
  exact this ⟨i,hi⟩

private def different (m : Bytes) (base a : Nat) (s : Bytes) (b i : Nat) : Result :=
  ⟨sub (m (addr a i)) (s (addr b i)), some (addr a i-base)⟩

/-- Both CBZ instructions arrive at word 26. The literal is loaded
there, and the selected lane is relative to the post-indexed pointers. -/
private theorem difference (m : Bytes) (base a : Nat) (s : Bytes) (b x2 x4 x5 fuel : Nat) :
    tick code literal m base s (test 26 m a s b x2 x4 x5) (fuel+9) =
    some (different m base a s b (index (vec m a) (vec s b))) := by
  change some (different m base a s b
      (fmov (scalar (uminv (orr (cmeq (vec m a) (vec s b)) (data literal)))))) = _
  rw [moved,DispatchLanes.or_literal _ _ ramp]
  rfl

/-- The reads can end exactly at the address-space limit. The final
backward offset still reaches the differing byte after wraparound. -/
theorem executed (m : Bytes) (p : Nat) (s : Bytes) (q : Nat)
    (left : p+32 ≤ 2^64) (right : q+32 ≤ 2^64) :
    ∃ r, run code literal m p s q 32 = some r ∧ Correct m p s q r := by
  rw [prefix32,branch1]
  by_cases h : uminv (cmeq (vec m p) (vec s q)) = 0
  · simp only [h,↓reduceIte]
    obtain ⟨small,ne,earlier⟩ := DispatchLanes.first _ _ h
    let i := index (vec m p) (vec s q)
    refine ⟨_,difference m p p s q 16 ((p+16)%limit) ((q+16)%limit) 10,
      .inr ⟨i,by exact Nat.lt_trans small (by decide),ne,earlier,?_⟩⟩
    unfold different
    rw [reload p _ (by omega) small,reload q _ (by omega) small,Nat.add_sub_cancel_left]
  simp only [h,↓reduceIte]
  rw [next32,Nat.mod_eq_of_lt (show p+16 < limit by unfold limit; omega),
    Nat.mod_eq_of_lt (show q+16 < limit by unfold limit; omega),branch2]
  have first : ∀ i, i < 16 → m (p+i) = s (q+i) := (DispatchLanes.equal _ _).mp h
  by_cases g : uminv (cmeq (vec m (p+16)) (vec s (q+16))) = 0
  · simp only [g,↓reduceIte]
    obtain ⟨small,ne,earlier⟩ := DispatchLanes.first _ _ g
    let i := index (vec m (p+16)) (vec s (q+16))
    refine ⟨_,difference m p (p+16) s (q+16) 0 (p+16) (q+16) 0,
      .inr ⟨16+i,by unfold i; omega,?_,?_,?_⟩⟩
    · rw [← Nat.add_assoc,← Nat.add_assoc]
      exact ne
    · intro j hj
      by_cases lo : j < 16
      · exact first _ lo
      have eq := earlier (j-16) (by unfold i at hj; omega)
      unfold vec at eq
      rwa [show p+16+(j-16) = p+j by omega,show q+16+(j-16) = q+j by omega] at eq
    · unfold different
      rw [reload _ _ left small,reload _ _ right small,Nat.add_assoc,Nat.add_assoc,
          Nat.add_sub_cancel_left]
  simp only [g,↓reduceIte,zero32]
  refine ⟨_,rfl,.inl ⟨rfl,?_⟩⟩
  intro j hj
  by_cases lo : j < 16
  · exact first j lo
  have eq := (DispatchLanes.equal _ _).mp g (j-16) (by omega)
  unfold vec at eq
  rwa [show p+16+(j-16) = p+j by omega,show q+16+(j-16) = q+j by omega] at eq

#print axioms unique
#print axioms executed
end Fastpq.Security.DispatchMemcmp
