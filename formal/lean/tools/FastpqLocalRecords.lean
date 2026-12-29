import FastpqHeapAdmission

/-! Storage used by the six normal releases before DecodedProof.
The capacities describe the serial q77 target. The four local buffers
are a collected array of field pairs, a boxed selector table, the
reserved queries, and the 923 coefficients. The Arc owns the canonical
encoded prefix. The two strong references belong to the binding and
its transcript clone. -/
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_composition.rs::struct DeepComposition {
-- Rust: crates/fastpq_prover/src/backend/fixed_schedule.rs::struct PeriodicSelectors {
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::pub fn decode(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn decode_tape(
-- Rust: crates/fastpq_prover/src/backend/compact_sha3.rs::struct AbsorbedPrefix {

namespace Fastpq.Security.LocalRecords
open ReturnBytes (Memory)
open ReportDrop (word)
open BodyArguments (boundSP decodedSP closureSP entrySP)
open DecodedHeap (Request)
set_option maxRecDepth 16384
set_option maxHeartbeats 1800000

structure Blocks where
  pairs : Nat
  selectors : Nat
  queries : Nat
  alphas : Nat
  arc : Nat
  encoded : Nat
  deriving Repr, DecidableEq

def resident (p bytes align : Nat) :=
  entrySP ≤ p ∧ p%align = 0 ∧ p+bytes ≤ 2^64

structure Fits (x : Blocks) (n : Nat) : Prop where
  pairs : resident x.pairs (301*64) 8
  selectors : resident x.selectors (512*8) 8
  queries : resident x.queries (77*4) 4
  alphas : resident x.alphas (923*32) 8
  arc : resident x.arc 448 8
  encoded : resident x.encoded n 1
  size : 0 < n ∧ n < 2^63

def locals (x : Blocks) (n : Nat) : List Request :=
  [⟨boundSP+0x1bc8,8,64,⟨x.pairs,301,301⟩⟩,
   ⟨boundSP+0x1a10,8,8,⟨x.selectors,512,512⟩⟩,
   ⟨boundSP+0x16d0,4,4,⟨x.queries,77,77⟩⟩,
   ⟨boundSP+0x7e0,8,32,⟨x.alphas,923,923⟩⟩,
   ⟨ReturnCleanup.arcSlot,8,1,⟨x.arc,448,448⟩⟩,
   ⟨x.arc+16,1,1,⟨x.encoded,n,n⟩⟩]

/-- For the last two entries only the allocation part of Request is
used. A Box has two words. The transcript and binding share one Arc. -/
def records (x : Blocks) (n : Nat) (qs : List Request) := locals x n ++ qs

def phase := 2^63+2

/-- The fields read by the linked drop recipes, before the local Arc
release. All addresses here are relative to the verifier stack or Arc. -/
def stack (x : Blocks) : Nat → Option Nat
  | 0x1bc8 => some 301
  | 0x1bd0 => some x.pairs
  | 0x1bd8 => some 301
  | 0x1a10 => some x.selectors
  | 0x1a18 => some 512
  | 0x16d0 => some 77
  | 0x16d8 => some x.queries
  | 0x16e0 => some 77
  | 0x7e0 => some 923
  | 0x7e8 => some x.alphas
  | 0x7f0 => some 923
  | 0x360 => some phase
  | 0x388 => some x.arc
  | 0x29b0 => some x.arc
  | _ => none

def counts (x : Blocks) (n : Nat) : Nat → Option Nat
  | 0 => some 2
  | 8 => some 1
  | 16 => some x.encoded
  | 24 => some n
  | _ => none

def cell (x : Blocks) (n p : Nat) :=
  if p < entrySP then stack x (p-boundSP)
  else if x.arc ≤ p then counts x n (p-x.arc) else none

def put (m : Memory) (x : Blocks) (n : Nat) : Memory := fun i =>
  match cell x n (i-i%8) with
  | some w => (DecoderRefinement.writeLE 8 w)[i%8]?
  | none => m i

def Area (x : Blocks) (i : Nat) :=
  i < boundSP+8600 ∨ (decodedSP ≤ i ∧ i < closureSP-32) ∨
    (x.arc ≤ i ∧ i < x.arc+32)

def Same (x : Blocks) (m b : Memory) := ∀ i, Area x i → b i = m i

def Holds (x : Blocks) (n : Nat) (m : Memory) :=
  (∀ k v, stack x k = some v → word m (boundSP+k) = some v) ∧
  (∀ k v, counts x n k = some v → word m (x.arc+k) = some v)

theorem shape (x : Blocks) {k v} (ok : stack x k = some v) :
    k%8 = 0 ∧ (k+8 ≤ 8600 ∨ k = 0x29b0) ∧
    (v < 2^64 ∨ v = x.pairs ∨ v = x.selectors ∨ v = x.queries ∨
      v = x.alphas ∨ v = x.arc) := by
  unfold stack at ok
  split at ok <;> cases ok <;> simp [phase]

theorem arc_shape (x : Blocks) (n : Nat) {k v} (ok : counts x n k = some v) :
    k%8 = 0 ∧ k+8 ≤ 32 ∧ (v < 2^64 ∨ v = x.encoded ∨ v = n) := by
  unfold counts at ok
  split at ok <;> cases ok <;> simp

theorem word_put (m : Memory) (x : Blocks) (n p v : Nat) (aligned : p%8 = 0)
    (fit : v < 2^64) (hit : cell x n p = some v) :
    word (put m x n) p = some v := by
  apply (HeapWrite.word_iff ..).mpr
  refine ⟨fit,?_⟩
  intro i b hb
  have hi : i < 8 := (List.getElem?_eq_some_iff.mp hb).choose
  have small : (p+i)%8 = i := by omega
  simp only [put,Nat.add_sub_cancel,hit,small,hb]

theorem initialized (m : Memory) (x : Blocks) (n : Nat) (ok : Fits x n) :
    Holds x n (put m x n) := by
  have high : entrySP ≤ x.arc := ok.arc.1
  constructor
  · intro k v hv
    obtain ⟨align,lim,size⟩ := shape x hv
    have below : boundSP+0x29b0+8 ≤ entrySP := by decide
    apply word_put _ _ _ _ _ _ _
    · simp only [cell,show boundSP+k < entrySP by omega,↓reduceIte,Nat.add_sub_cancel_left,hv]
    · have eq : boundSP%8 = 0 := by decide
      omega
    · have a := ok.arc.2.2
      have b := ok.pairs.2.2
      have c := ok.selectors.2.2
      have d := ok.queries.2.2
      have e := ok.alphas.2.2
      omega
  · intro k v hv
    obtain ⟨align,lim,size⟩ := arc_shape x n hv
    refine word_put _ _ _ _ _ ?_ ?_ ?_
    · have eq := ok.arc.2.1
      omega
    · have len := ok.size
      have bytes := ok.encoded.2.2
      omega
    · simp only [cell,show ¬x.arc+k < entrySP by omega,show x.arc ≤ x.arc+k by omega,
        ↓reduceIte,Nat.add_sub_cancel_left,hv]

theorem stack_area (x : Blocks) {k v} (ok : stack x k = some v)
    (i : Nat) (hi : i < 8) : Area x (boundSP+k+i) := by
  rcases (shape x ok).2.1 with low|rfl
  · exact .inl (by omega)
  · have a : decodedSP ≤ boundSP+0x29b0 := by decide
    have b : boundSP+0x29b0+8 ≤ closureSP-32 := by decide
    exact .inr (.inl (by omega))

theorem holds_of_same {x : Blocks} {n : Nat} {m b : Memory}
    (ok : Holds x n m) (same : Same x m b) : Holds x n b := by
  constructor
  · intro k v hv
    rw [← ok.1 k v hv,word,word,ReturnCleanup.load_eq _ _ (fun i hi => same _ (stack_area x hv i hi))]
  · intro k v hv
    have lim := (arc_shape x n hv).2.1
    rw [← ok.2 k v hv,word,word,ReturnCleanup.load_eq _ _ (fun i hi => same _ (.inr (.inr (by omega))))]

end Fastpq.Security.LocalRecords
