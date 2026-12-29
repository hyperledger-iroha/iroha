import FastpqDeployResident
import FastpqDeploySealIR
import FastpqManifestCodec

/-! Normal fixed-sequence initialization in the recovered owner. A retry
compares every initialized element before appending further elements.
The memory projection records every active field of the 240-byte leaf.
Inactive union bytes and padding have no specified value.

TODO: connect the allocator result, word loads, object representations
and lifetime of the disjoint backing to a single native memory. -/

-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source/read/decode.rs::macro_rules! fixed_sequence {
-- Rust: crates/iroha_allocation/src/allocation/buffer.rs::pub fn new(capacity: usize, budget: &AllocationBudget)
-- Rust: crates/iroha_allocation/src/allocation/buffer.rs::pub fn push_reserved(&mut self, value: T)
-- Rust: crates/iroha_core/src/fastpq/lane/source.rs::impl SourceOwner
namespace Fastpq.Security.DeployArchiveMemory
open SourceAdmission (Leaf)
open DeployBinding (Context)
open DeployResult (Image)
open DeploySealIR (copy copied)
open DecoderRefinement (writeLE)
open DeployResident (vectorBase used)
set_option maxHeartbeats 600000
set_option maxRecDepth 8192

/-- Compare retained elements in order. On reaching the first vacant
slot, pass the untouched suffix to the push loop. -/
def resume {α : Type} [DecidableEq α] : List α → List α → Option (List α)
  | [], xs => some xs
  | _::_, [] => none
  | a::as, x::xs => if a = x then resume as xs else none

theorem resumed {α : Type} [DecidableEq α] (cache input tail : List α) :
    resume cache input = some tail ↔ input = cache ++ tail := by
  induction cache generalizing input with
  | nil => simp [resume]
  | cons a as ih =>
    cases input with
    | nil => simp [resume]
    | cons x xs =>
      by_cases same : a = x
      · simp [resume,same,ih]
      · simp [resume,same,Ne.symm same]

/-- Successful allocation of a nonempty array, with the reservation
already split. The limit is the decoded u32 policy. -/
structure Backing where
  base : Nat
  capacity : Nat
  limit : UInt32
  admitted : capacity ≤ limit.toNat
  aligned : base % 8 = 0
  live : 0 < base
  fits : base + 240 * capacity ≤ 2^64

theorem layout (b : Backing) : 240 * b.capacity < 2^63 := by
  have := b.limit.toNat_lt
  have := b.admitted
  omega

theorem slot (b : Backing) (j : Nat) (lt : j < b.capacity) :
    (b.base + 240*j) % 8 = 0 ∧ b.base + 240*j + 239 < 2^64 ∧ 240*j < 2^63 := by
  have := b.fits
  have := b.aligned
  have := layout b
  omega

def route (l : Leaf) : Image := fun i =>
  match l.entry.route with
  | none => (writeLE 4 0)[i]?
  | some (lane,incarnation) =>
    if i < 4 then (writeLE 4 1)[i]?
    else if i < 36 then incarnation.toList[i-4]?
    else (writeLE 4 lane.toNat)[i-36]?

def fields (l : Leaf) : Image := fun i =>
  if 236 ≤ i then (writeLE 1 (ManifestCodec.kind l.entry.kind))[i-236]?
  else if 232 ≤ i then (writeLE 4 l.count.toNat)[i-232]?
  else if 228 ≤ i then (writeLE 4 l.entryIndex.toNat)[i-228]?
  else if 224 ≤ i then (writeLE 4 l.index.toNat)[i-224]?
  else if 192 ≤ i then l.txSetHash.toList[i-192]?
  else if 160 ≤ i then l.permissionRoot.toList[i-160]?
  else if 152 ≤ i then (writeLE 8 l.slot.toNat)[i-152]?
  else if 120 ≤ i then l.digest.toList[i-120]?
  else if 112 ≤ i then (writeLE 8 l.entry.dataSpace.toNat)[i-112]?
  else if 80 ≤ i then l.entry.hash.toList[i-80]?
  else if 72 ≤ i then (writeLE 8 l.source.height.toNat)[i-72]?
  else if 40 ≤ i then l.source.network.toList[i-40]?
  else route l i

theorem indexBytes (l : Leaf) (i : Nat) (hi : i < 4) :
    fields l (224+i) = DeployContext.encode l.index.toNat i := by
  have h : i = 0 ∨ i = 1 ∨ i = 2 ∨ i = 3 := by omega
  rcases h with rfl | rfl | rfl | rfl <;> rfl

theorem indexRead (l : Leaf) :
    DeployContext.read (fields l) 224 4 = l.index.toNat :=
  DeployContext.readWritten _ _ _ _ (indexBytes l) l.index.toNat_lt

def push : List Leaf → Nat → Image → Image
  | [], _, mem => mem
  | l::ls, pos, mem => push ls (pos+240) (copy mem pos (fields l) 0 240)

theorem before (ls : List Leaf) (p a : Nat) (mem : Image) (left : a < p) :
    push ls p mem a = mem a := by
  induction ls generalizing p mem with
  | nil => rfl
  | cons l ls ih =>
    rw [push,ih _ _ (by omega)]
    simp [copy,show ¬ p ≤ a by omega]

theorem appended (xs ys : List Leaf) (p : Nat) (mem : Image) :
    push (xs ++ ys) p mem = push ys (p+240*xs.length) (push xs p mem) := by
  induction xs generalizing p mem with
  | nil => simp [push]
  | cons l xs ih =>
    rw [List.cons_append,push,ih,List.length_cons,push]
    congr 1
    omega

theorem initialized {ls : List Leaf} {j : Nat} {l : Leaf} (p : Nat) (mem : Image)
    (row : ls[j]? = some l) (i : Nat) (lt : i < 240) :
    push ls p mem (p+240*j+i) = fields l i := by
  induction ls generalizing p mem j with
  | nil => simp at row
  | cons x xs ih =>
    cases j with
    | zero =>
      simp only [List.getElem?_cons_zero,Option.some.injEq] at row
      subst x
      simp only [Nat.mul_zero,Nat.add_zero,push]
      rw [before _ _ _ _ (by omega),copied _ _ _ _ _ _ lt,Nat.zero_add]
    | succ j =>
      rw [List.getElem?_cons_succ] at row
      rw [push,show p+240*(j+1)+i = p+240+240*j+i by omega]
      exact ih _ _ row

/-- At every iteration the preflighted capacity suffices. The final
address can be one past the end and is never dereferenced. -/
theorem reserved (b : Backing) (cache tail : List Leaf)
    (size : (cache ++ tail).length = b.capacity) (j : Nat) (lt : j < tail.length) :
    cache.length+j < b.capacity ∧
    b.base + 240*cache.length + 240*j + 239 < 2^64 := by
  rw [List.length_append] at size
  have := b.fits
  omega

theorem retry [DecidableEq Leaf] (b : Backing) (mem : Image) (cache input tail : List Leaf)
    (size : input.length = b.capacity) (ok : resume cache input = some tail) :
    push tail (b.base+240*cache.length) (push cache b.base mem) = push input b.base mem ∧
    ∀ j, j < tail.length → cache.length+j < b.capacity := by
  rw [(resumed ..).mp ok] at size ⊢
  exact ⟨(appended ..).symm,fun j lt => (reserved b cache tail size j lt).1⟩

theorem publicFields (l : Leaf) (i : Nat) (h : used i) :
    fields l i = DeployResident.read l i := by
  unfold used at h
  simp only [fields,DeployResident.read,show ¬ 236 ≤ i by omega,
    show ¬ 232 ≤ i by omega,show ¬ 228 ≤ i by omega,show ¬ 224 ≤ i by omega,↓reduceIte]
  rcases h with ⟨lo,hi⟩ | ⟨lo,hi⟩
  · simp only [lo,hi,show ¬ 192 ≤ i by omega,show ¬ 160 ≤ i by omega,
      show ¬ 152 ≤ i by omega,show ¬ 120 ≤ i by omega,↓reduceIte]
  · simp only [lo,show ¬ i < 120 by omega,↓reduceIte]
    repeat' first | rfl | omega | split

/-- Overlay the initialized array on a disjoint producer. Other images
keep their existing contents outside the allocation. -/
def install (c : Context) (b : Backing) (ls : List Leaf) (mem : Image) : Context :=
  { c with image := fun p i =>
    if b.base ≤ p+i ∧ p+i < b.base+240*ls.length then push ls b.base mem (p+i)
    else c.image p i }

theorem placed {ls : List Leaf} {j : Nat} {l : Leaf} (c : Context) (b : Backing) (mem : Image)
    (row : ls[j]? = some l) (i : Nat) (lt : i < 240) :
    (install c b ls mem).image (b.base+240*j) i = fields l i := by
  have bound := List.getElem?_eq_some_iff.mp row
  obtain ⟨hj,_⟩ := bound
  change (if _ then _ else _) = _
  split
  · exact initialized _ _ row i lt
  · omega

theorem resident (c : Context) (b : Backing) (ls : List Leaf) (mem : Image)
    (ptr : vectorBase c = b.base) :
    DeployResident.Resident (install c b ls mem) ls := by
  intro j l row i use
  have same : vectorBase (install c b ls mem) = b.base := ptr
  rw [same,placed c b mem row i (by unfold used at use; omega)]
  exact publicFields _ _ use

#print axioms indexBytes
#print axioms indexRead
#print axioms before
#print axioms appended
#print axioms reserved
#print axioms publicFields
#print axioms placed
#print axioms resumed
#print axioms layout
#print axioms slot
#print axioms initialized
#print axioms retry
#print axioms resident
end Fastpq.Security.DeployArchiveMemory
