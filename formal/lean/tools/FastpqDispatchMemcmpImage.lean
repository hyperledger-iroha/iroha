import FastpqDispatchMemcmpCall

/-! Joint placement of the Core caller windows, islands, stubs, writable
lazy slot, ordinary GOT entry, platform code and its literal. The initial
slot is read back from the process before applying the image slide.
Unrelated bytes, including supplied digests, can belong to either gap
between the selected regions or to the exterior of both images. -/

-- Rust: crates/iroha_crypto/src/hash.rs::impl<T> PartialEq for HashOf<T>
-- Rust: crates/iroha_core/src/state/trigger_lifecycle.rs::pub(crate) fn direct_trigger_lifecycle_origin(
namespace Fastpq.Security.DispatchMemcmpImage
open IteratorMapping (Process)
open IteratorProcess (word store untouched)
open DispatchMemcmpCore (stubPC stub helperPC helper commonPC common got)
open DispatchMemcmpLink (entry)
open DispatchMemcmpBranches (sections Section)
open DispatchMemcmpCall (Image Away Borrow invoke)
open DispatchMemcmpProcess (Ready)
open DispatchMemcmpLayout (hashPC)
open DispatchCompare (Kind)
open DispatchCopy (Bytes)
noncomputable section
set_option maxHeartbeats 700000
set_option maxRecDepth 16384

variable {slide cache p n : Nat} {m : Process} {x : Bytes}

/-- The two slides are independent. Either image may come first. -/
def Apart (slide cache : Nat) : Prop :=
  slide+0x1344b8000 ≤ entry cache-16 ∨ entry cache+140 ≤ slide+0x100000000

private def data (m : Process) (slide cache : Nat) : Process := fun p =>
  if (slide+got ≤ p ∧ p < slide+got+8) ∨
      (slide+DispatchMemcmpCore.slot ≤ p ∧ p < slide+DispatchMemcmpCore.slot+8)
  then DispatchMemcmpStub.place m slide cache p else m p

/-- All executable sections, including both helpers and the stub, come
from one placement. Only two data words are taken from the stub model. -/
def place (m : Process) (slide cache : Nat) :=
  DispatchMemcmpBranches.place (data (DispatchMemcmpLink.place m cache) slide cache) slide sections

private theorem atData (m : Process) (slide cache p : Nat)
    (hit : (slide+got ≤ p ∧ p < slide+got+8) ∨
      (slide+DispatchMemcmpCore.slot ≤ p ∧ p < slide+DispatchMemcmpCore.slot+8)) :
    place m slide cache p = DispatchMemcmpStub.place (DispatchMemcmpLink.place m cache) slide cache p := by
  have lo : slide+0x13311c000 ≤ p := by unfold got DispatchMemcmpCore.slot at hit; omega
  unfold place
  rw [DispatchMemcmpBranches.outside _ _ _ (.inr lo)]
  simp only [data,hit,↓reduceIte]

private theorem atProvider (m : Process) (sep : Apart slide cache) (p : Nat)
    (lo : entry cache-16 ≤ p) (hi : p < entry cache+140) :
    place m slide cache p = DispatchMemcmpLink.place m cache p := by
  unfold Apart at sep
  unfold place
  rw [DispatchMemcmpBranches.outside _ _ _ (by omega)]
  unfold data got DispatchMemcmpCore.slot
  split
  · omega
  · rfl

theorem mapped (m : Process) (v : DispatchMemcmpBranches.Valid slide)
    (w : DispatchMemcmpLink.Valid cache) (sep : Apart slide cache) :
    Image (place m slide cache) slide cache := by
  have valid : DispatchMemcmpStub.Valid slide cache :=
    ⟨v.align,by have := v.bound; unfold DispatchMemcmpCore.privatePC; omega,w⟩
  have core : DispatchMemcmpBranches.Mapped (place m slide cache) slide :=
    DispatchMemcmpBranches.mapped _ v
  have slots := DispatchMemcmpStub.mapped (DispatchMemcmpLink.place m cache) valid
  have lib := DispatchMemcmpLink.mapped m w
  refine ⟨valid,core,⟨?_,?_,?_,?_,?_⟩,⟨⟨lib.body.align,lib.body.limit,?_⟩,?_⟩⟩
  · apply core (stubPC,stub)
    exact List.mem_append_left _ (List.mem_append_right _ (.head _))
  · apply core (helperPC,helper)
    exact List.mem_append_left _ (List.mem_append_right _ (.tail _ (.head _)))
  · apply core (commonPC,common)
    exact List.mem_append_left _ (List.mem_append_right _ (.tail _ (.tail _ (.head _))))
  · intro i hi
    obtain ⟨c,atC,write,read⟩ := slots.writable i hi
    exact ⟨c,(atData m slide cache _ (.inr (by omega))).trans atC,write,read⟩
  · refine (untouched ?_).trans slots.binder
    intro i hi
    exact atData _ _ _ _ (.inl (by omega))
  · intro j hj
    change j < 4*35 at hj
    exact (atProvider m sep _ (by omega) (by omega)).trans (lib.body.cells j hj)
  · intro i hi
    have lo : 16 ≤ entry cache := by unfold entry DispatchMemcmpWords.offset; omega
    exact (atProvider m sep _ (by omega) (by omega)).trans (lib.ramp i hi)

/-- The retained lazy pointer is a little-endian unslid helper address. -/
theorem initial (m : Process) (slide cache : Nat) :
    word (place m slide cache) (slide+DispatchMemcmpCore.slot) = some helperPC := by
  refine (untouched ?_).trans
    ((DispatchMemcmpStub.unrebased (DispatchMemcmpLink.place m cache) slide cache).trans
      (congrArg some DispatchMemcmpStub.recorded.1))
  intro i hi
  exact atData _ _ _ _ (.inr (by omega))

def rebase (m : Process) (slide : Nat) : Option Process := do
  let ptr ← word m (slide+DispatchMemcmpCore.slot)
  return store m (slide+DispatchMemcmpCore.slot) (slide+ptr)

theorem rebased (m : Process) (slide cache : Nat) :
    rebase (place m slide cache) slide = some (DispatchMemcmpStub.cold (place m slide cache) slide) := by
  unfold rebase
  rw [initial,DispatchMemcmpStub.cold,DispatchMemcmpStub.recorded.1]
  rfl

/-- Exact exclusions for a contiguous range of prior process bytes. -/
structure Free (slide cache p n : Nat) : Prop where
  code : ∀ a ∈ sections, p+n ≤ slide+a.1 ∨ slide+a.1+4*a.2.length ≤ p
  binder : p+n ≤ slide+got ∨ slide+got+8 ≤ p
  slot : Away slide p n
  provider : p+n ≤ entry cache-16 ∨ entry cache+140 ≤ p

theorem exterior (main : p+n ≤ slide+0x100000000 ∨ slide+0x1344b8000 ≤ p)
    (lib : p+n ≤ entry cache-16 ∨ entry cache+140 ≤ p) : Free slide cache p n := by
  refine ⟨?_,by unfold got; omega,by unfold Away DispatchMemcmpCore.slot; omega,lib⟩
  intro a mem
  obtain ⟨_,lo,hi,_⟩ := DispatchMemcmpBranches.fit mem
  omega

private theorem gap (m : Process) (slide p : Nat) (xs : List Section)
    (away : ∀ a ∈ xs, p < slide+a.1 ∨ slide+a.1+4*a.2.length ≤ p) :
    DispatchMemcmpBranches.place m slide xs p = m p := by
  induction xs with
  | nil => rfl
  | cons a xs ih =>
    have sep := away _ (.head _)
    rw [DispatchMemcmpBranches.place,PlatformLink.put]
    split
    · omega
    · exact ih (fun _ h => away _ (.tail _ h))

theorem outside (m : Process) (free : Free slide cache p n) (i : Nat) (hi : i < n) :
    place m slide cache (p+i) = m (p+i) := by
  have noCode : ∀ a ∈ sections, p+i < slide+a.1 ∨ slide+a.1+4*a.2.length ≤ p+i := by
    intro a h
    have := free.code a h
    omega
  unfold place
  rw [gap _ _ _ _ noCode]
  unfold data
  split
  · have := free.binder
    have off := free.slot
    unfold Away at off
    omega
  · exact DispatchMemcmpLink.outside m _ _ (by have := free.provider; omega)

theorem borrow (ready : Ready m x p) (free : Free slide cache p 32) :
    Borrow (place m slide cache) slide x p := by
  refine ⟨⟨ready.1,?_⟩,free.slot⟩
  intro i hi
  rw [outside m free i hi]
  exact ready.2 i hi

theorem compared {y : Bytes} {q : Nat} (v : DispatchMemcmpBranches.Valid slide)
    (w : DispatchMemcmpLink.Valid cache) (sep : Apart slide cache)
    (lazy : Bool) (k : Kind) (left : Ready m x p) (right : Ready m y q)
    (l : Free slide cache p 32) (r : Free slide cache q 32) :
    ∃ out, invoke (place m slide cache) slide cache lazy k p q =
      some (out,slide+(hashPC k+16)+4) ∧
      UInt32.ofNat out.x0 = DispatchMemcmp.compare x p y q 32 ∧
      DispatchMemcmp.Correct x p y q out :=
  DispatchMemcmpCall.compared (mapped m v w sep) lazy k (borrow left l) (borrow right r)

variable {q : Nat} {y : Bytes}

/-- Supply both projections to one process. A shared address can have
only one byte, even if the operands have different base addresses. -/
def Compatible (x : Bytes) (p : Nat) (y : Bytes) (q n : Nat) : Prop :=
  ∀ i, p ≤ i → i < p+n → q ≤ i → i < q+n → x i = y i

theorem disjoint (sep : p+n ≤ q ∨ q+n ≤ p) : Compatible x p y q n := by
  intro i a b c d
  omega

def supply (m : Process) (x : Bytes) (p : Nat) (y : Bytes) (q n : Nat) : Process := fun i =>
  if p ≤ i ∧ i < p+n then some ⟨x i,1,none⟩
  else if q ≤ i ∧ i < q+n then some ⟨y i,1,none⟩
  else m i

def Holds (m : Process) (x : Bytes) (p n : Nat) : Prop :=
  p+n ≤ 2^64 ∧ ∀ i, i < n →
    ∃ c, m (p+i) = some c ∧ IteratorMapping.readable c.perm = true ∧ c.value = x (p+i)

theorem shared (a : Holds m x p n) (b : Holds m y q n) : Compatible x p y q n := by
  intro i lo hi low high
  obtain ⟨c,hc,_,vx⟩ := a.2 (i-p) (by omega)
  obtain ⟨d,hd,_,vy⟩ := b.2 (i-q) (by omega)
  rw [Nat.add_sub_of_le lo] at hc vx
  rw [Nat.add_sub_of_le low] at hd vy
  rw [hc,Option.some.injEq] at hd
  rw [← vx,← vy,hd]

theorem supplied (m : Process) (l : p+n ≤ 2^64) (r : q+n ≤ 2^64)
    (ok : Compatible x p y q n) (f : Free slide cache p n) (g : Free slide cache q n) :
    Holds (place (supply m x p y q n) slide cache) x p n ∧
    Holds (place (supply m x p y q n) slide cache) y q n := by
  have readable : IteratorMapping.readable 1 = true := by decide
  refine ⟨⟨l,?_⟩,⟨r,?_⟩⟩
  · intro i hi
    rw [outside _ f i hi,supply]
    split
    · exact ⟨_,rfl,readable,rfl⟩
    · omega
  · intro i hi
    rw [outside _ g i hi,supply]
    split
    · rename_i hit
      exact ⟨_,rfl,readable,ok _ hit.1 hit.2 (by omega) (by omega)⟩
    split
    · exact ⟨_,rfl,readable,rfl⟩
    · omega

/-- The 33-byte projection includes a tag. memcmp takes the 32 bytes
beginning one address later, with no alignment requirement. -/
theorem payload (h : Holds m x p 33) (f : Free slide cache p 33) :
    Borrow m slide x (p+1) := by
  have endp := h.1
  have sep := f.slot
  unfold Away at sep
  refine ⟨⟨by omega,?_⟩,by unfold Away; omega⟩
  intro i hi
  rw [Nat.add_assoc]
  exact h.2 (1+i) (by omega)

theorem tagged (m : Process) (v : DispatchMemcmpBranches.Valid slide)
    (w : DispatchMemcmpLink.Valid cache) (sep : Apart slide cache)
    (lazy : Bool) (k : Kind) (l : p+33 ≤ 2^64) (r : q+33 ≤ 2^64)
    (ok : Compatible x p y q 33) (f : Free slide cache p 33) (g : Free slide cache q 33) :
    ∃ out, invoke (place (supply m x p y q 33) slide cache) slide cache lazy k (p+1) (q+1) =
      some (out,slide+(hashPC k+16)+4) ∧
      UInt32.ofNat out.x0 = DispatchMemcmp.compare x (p+1) y (q+1) 32 ∧
      DispatchMemcmp.Correct x (p+1) y (q+1) out := by
  obtain ⟨a,b⟩ := supplied m l r ok f g
  exact DispatchMemcmpCall.compared (mapped _ v w sep) lazy k (payload a f) (payload b g)

/-- The concrete disjoint layout exists for every pair of byte maps.
This witnesses the comparison premises even for unequal payloads. -/
theorem exampleLayout (m : Process) (x y : Bytes) (lazy : Bool) (k : Kind) :
    ∃ out, invoke (place (supply m x 0x200000000 y 0x200000040 33) 0 0)
      0 0 lazy k 0x200000001 0x200000041 = some (out,0+(hashPC k+16)+4) ∧
      UInt32.ofNat out.x0 = DispatchMemcmp.compare x 0x200000001 y 0x200000041 32 ∧
      DispatchMemcmp.Correct x 0x200000001 y 0x200000041 out := by
  have v : DispatchMemcmpBranches.Valid 0 := ⟨by decide,by decide⟩
  have w : DispatchMemcmpLink.Valid 0 := ⟨by decide,by decide⟩
  have sep : Apart 0 0 := Or.inl (by decide +kernel)
  have f : Free 0 0 0x200000000 33 := exterior (.inr (by decide)) (.inr (by decide +kernel))
  have g : Free 0 0 0x200000040 33 := exterior (.inr (by decide)) (.inr (by decide +kernel))
  exact tagged m v w sep lazy k (by decide) (by decide) (disjoint (.inl (by decide))) f g

#print axioms disjoint
#print axioms shared
#print axioms supplied
#print axioms payload
#print axioms tagged
#print axioms exampleLayout
#print axioms mapped
#print axioms initial
#print axioms rebased
#print axioms exterior
#print axioms outside
#print axioms borrow
#print axioms compared
end
end Fastpq.Security.DispatchMemcmpImage
