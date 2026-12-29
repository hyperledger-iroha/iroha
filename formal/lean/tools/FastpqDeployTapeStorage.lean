import FastpqDeployArchiveMount

/-! Absolute byte addresses for the three recovered vectors, their
nested effect arrays and the installed producer. Typed operation values
track the nontrivial payloads of the Rust enum. The whole-word and byte
views of an address are both computed from the same store.

TODO: refine typed operation payloads to the Rust asset, controller and
quantity representations and derive disjointness from the allocator. -/

-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source/read/decode.rs::pub(super) fn take_complete(
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::pub fn finish(&mut self) -> Result<AllocatedFastpqEffectsV1, Error> {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/commitment.rs::impl TryFrom<&FastpqExecutionEffectsV1> for FastpqExecutionEffectCommitmentV1 {
namespace Fastpq.Security.DeployTapeStorage
open DeployResult (Image)
open DeployContext (read read64 encode readWritten)
open FundedTape (Op)
set_option maxHeartbeats 600000
set_option maxRecDepth 8192

structure Memory where
  bytes : Image
  operation : Nat → Option Op

def view (m : Memory) (a : Nat) : Image := fun i => m.bytes (a+i)
def word (m : Memory) (a : Nat) := read64 m.bytes a

theorem views (m : Memory) (a off : Nat) : read64 (view m a) off = word m (a+off) := by
  apply DeployCustody.sameRead
  intro i _
  simp only [view,Nat.add_assoc]

structure Region where
  base : Nat
  size : Nat
  content : Memory

def cover (r : Region) (a : Nat) := r.base ≤ a ∧ a < r.base+r.size
instance (r : Region) (a : Nat) : Decidable (cover r a) := by unfold cover;infer_instance

def apart (r s : Region) := r.base+r.size ≤ s.base ∨ s.base+s.size ≤ r.base
def valid (r : Region) := 0 < r.base ∧ r.base % 8 = 0 ∧ r.base+r.size ≤ 2^64 ∧ r.size < 2^63
def Separate (rs : List Region) := rs.Pairwise apart ∧ ∀ r ∈ rs, valid r

theorem exclusive {r s : Region} {a} (disjoint : apart r s) (one : cover r a) : ¬cover s a := by
  unfold apart at disjoint
  unfold cover at *
  omega

def place (r : Region) (m : Memory) : Memory :=
  ⟨fun a => if cover r a then r.content.bytes (a-r.base) else m.bytes a,
   fun a => if cover r a then r.content.operation (a-r.base) else m.operation a⟩

def store (rs : List Region) (m : Memory) := rs.foldr place m

theorem stored {r : Region} {rs : List Region} (ok : rs.Pairwise apart)
    (mem : r ∈ rs) (m : Memory) {i : Nat} (lt : i < r.size) :
    (store rs m).bytes (r.base+i) = r.content.bytes i ∧
    (store rs m).operation (r.base+i) = r.content.operation i := by
  induction rs with
  | nil => simp at mem
  | cons s ss ih =>
    rw [List.pairwise_cons] at ok
    rcases List.mem_cons.mp mem with rfl | rest
    · have inside : cover r (r.base+i) := by unfold cover; omega
      simp only [store,List.foldr_cons,place,inside,↓reduceIte,Nat.add_sub_cancel_left,and_self]
    · have miss : ¬ cover s (r.base+i) := by
        intro overlap
        exact exclusive (ok.1 r rest) overlap (by unfold cover;omega)
      simp only [store,List.foldr_cons,place,miss,↓reduceIte]
      exact ih ok.2 rest

theorem untouched (rs : List Region) (m : Memory) (a : Nat)
    (outside : ∀ r ∈ rs, ¬ cover r a) :
    (store rs m).bytes a = m.bytes a ∧ (store rs m).operation a = m.operation a := by
  induction rs with
  | nil => exact ⟨rfl,rfl⟩
  | cons r rs ih =>
    rw [List.forall_mem_cons] at outside
    simp only [store,List.foldr_cons,place,outside.1,↓reduceIte]
    exact ih outside.2

def bare (a size : Nat) (b : Image) : Region := ⟨a,size,b,fun _ => none⟩

def array {α : Type} (a stride : Nat) (xs : List α) (code : Nat → α → Image)
    (typed : α → Option Op := fun _ => none) : Region :=
  ⟨a,stride*xs.length,
   fun i => (xs[i/stride]?).bind fun v => code (i/stride) v (i%stride),
   fun i => if i%stride = 0 then (xs[i/stride]?).bind typed else none⟩

theorem offsets (s j i : Nat) (lt : i < s) :
    (s*j+i)/s = j ∧ (s*j+i)%s = i := by
  rw [Nat.add_comm,Nat.add_mul_div_left _ _ (by omega),Nat.div_eq_of_lt lt,
      Nat.add_mul_mod_self_left,Nat.mod_eq_of_lt lt,Nat.zero_add]
  exact ⟨rfl,rfl⟩

variable {α : Type} {a stride j : Nat} {xs : List α} {x : α} {code : Nat → α → Image}
  {typed : α → Option Op} {rs : List Region}

theorem within (hit : xs[j]? = some x) (i : Nat) (lt : i < stride) :
    stride*j+i < stride*xs.length := by
  have endPos := Nat.mul_le_mul_left stride (show j+1 ≤ xs.length from (List.getElem?_eq_some_iff.mp hit).choose)
  rw [Nat.mul_succ] at endPos
  omega

theorem slot (ok : rs.Pairwise apart) (m : Memory)
    (mem : array a stride xs code typed ∈ rs) (hit : xs[j]? = some x)
    (i : Nat) (lt : i < stride) :
    view (store rs m) (a+stride*j) i = code j x i := by
  have h := (stored ok mem m (i := stride*j+i) (within hit i lt)).1
  obtain ⟨div,rem⟩ := offsets stride j i lt
  simp only [array,div,rem,hit,Option.bind_some] at h
  rw [view,Nat.add_assoc]
  exact h

theorem payload (ok : rs.Pairwise apart) (m : Memory)
    (mem : array a stride xs code typed ∈ rs) (hit : xs[j]? = some x)
    (pos : 0 < stride) : (store rs m).operation (a+stride*j) = typed x := by
  have h := (stored ok mem m (i := stride*j+0) (within hit 0 pos)).2
  obtain ⟨div,rem⟩ := offsets stride j 0 pos
  simp only [array,div,rem,hit,Option.bind_some,↓reduceIte] at h
  exact h

theorem addressable (ok : Separate rs) (mem : array a stride xs code typed ∈ rs)
    (hit : xs[j]? = some x) (i : Nat) (lt : i < stride) :
    a+stride*j+i < 2^64 ∧ stride*j+i < 2^63 := by
  obtain ⟨_,_,fit,short⟩ := ok.2 _ mem
  simp only [array] at fit short
  have := within hit i lt
  omega

/-- All requested bytes agree. The width is explicit so that inactive
storage beyond a record is never compared. -/
def same (x y : Image) (width : Nat) := ∀ i, i < width → x i = y i

theorem load {x y : Image} {n} (eq : same x y n) {off w : Nat} (h : off+w ≤ n) :
    read x off w = read y off w := by
  apply DeployCustody.sameRead
  intro i lt
  exact eq _ (by omega)

#print axioms views
#print axioms exclusive
#print axioms stored
#print axioms untouched
#print axioms offsets
#print axioms within
#print axioms slot
#print axioms payload
#print axioms addressable
#print axioms load
end Fastpq.Security.DeployTapeStorage
