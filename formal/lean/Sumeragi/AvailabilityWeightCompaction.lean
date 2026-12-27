import Sumeragi.AvailabilityWeightRules
import Std

/-! In-place updates of the compact RS16 weight slice. The retained loop reads
the original systematic seed at its index before writing to the compacted slot.
The parity loop receives only its destination slot and never reads a seed. -/
namespace Sumeragi.Availability.WeightCompaction

variable {W : Type u}

/-- Read each surviving systematic seed at its original index and write its
corrected value into the next destination slot of the same slice. -/
def writeRetained (update : Nat → Nat → W → Option W) : List Nat → Nat → List W → Option (List W)
  | [], _, weights => some weights
  | index :: rest, slot, weights =>
    if WeightRules.compactWrite slot index < weights.length then do
      let seed ← weights[WeightRules.compactRead slot index]?
      let weight ← update slot index seed
      writeRetained update rest (slot + 1) (weights.set (WeightRules.compactWrite slot index) weight)
    else none

/-- Fill a contiguous parity suffix. No value from the input slice is passed to
the coefficient calculation. Out-of-range destinations fail. -/
def writeParity (update : Nat → Option W) : Nat → Nat → List W → Option (List W)
  | 0, _, weights => some weights
  | count + 1, slot, weights =>
    if WeightRules.parityWrite slot < weights.length then do
      let weight ← update slot
      writeParity update count (slot + 1) (weights.set (WeightRules.parityWrite slot) weight)
    else none

/-- First compact the surviving systematic weights, then fill all parity slots.
The suffix begins at data.len() minus missing.len() in the decoder. -/
def run (indices : List Nat) (missingCount : Nat) (seed : List W) (retained : Nat → Nat → W → Option W)
    (parity : Nat → Option W) : Option (List W) := do
  let weights ← writeRetained retained indices 0 seed
  let present := WeightRules.presentCount seed.length missingCount
  writeParity parity (seed.length - present) present weights

/-- Below the next destination all weights are final. From there on all reads
still see the original slice. In particular the allocated length is invariant. -/
structure Slice (seed expected weights : List W) (slot : Nat) : Prop where
  length : weights.length = seed.length
  written : ∀ j < slot, weights[j]? = expected[j]?
  unread : ∀ j, slot ≤ j → weights[j]? = seed[j]?

private theorem Slice.advance {seed expected weights : List W} {slot : Nat} {w : W}
    (slice : Slice seed expected weights slot) (bound : slot < weights.length)
    (entry : expected[slot]? = some w) : Slice seed expected (weights.set slot w) (slot + 1) where
  length := by simpa using slice.length
  written := by
    intro j hj
    by_cases same : j = slot
    · subst j; simp [bound, entry]
    · rw [List.getElem?_set_ne (Ne.symm same)]
      exact slice.written j (by omega)
  unread := by
    intro j hj
    rw [List.getElem?_set_ne (show slot ≠ j by omega)]
    exact slice.unread j (by omega)

private theorem retainedLoop {seed expected : List W} {update : Nat → Nat → W → Option W}
    (sameLength : expected.length = seed.length) (indices : List Nat) (slot : Nat) (weights : List W)
    (slice : Slice seed expected weights slot) (inBounds : slot ≤ seed.length)
    (ascending : indices.Pairwise (· < ·)) (ahead : ∀ i ∈ indices, slot ≤ i)
    (bound : ∀ i ∈ indices, i < seed.length)
    (step : ∀ pos i, indices[pos]? = some i →
      (seed[i]?).bind (update (slot + pos) i) = expected[slot + pos]?) :
    ∃ out, writeRetained update indices slot weights = some out ∧
      Slice seed expected out (slot + indices.length) ∧ slot + indices.length ≤ seed.length := by
  induction indices generalizing slot weights with
  | nil => exact ⟨weights, rfl, slice, inBounds⟩
  | cons i rest ih =>
    obtain ⟨ltTail, ordered⟩ := List.pairwise_cons.mp ascending
    have hi := bound i (.head _)
    have before := ahead i (.head _)
    have dest : slot < weights.length := by have := slice.length; omega
    have valid : slot < expected.length := by omega
    have read : weights[i]? = some seed[i] := by rw [slice.unread i before, List.getElem?_eq_getElem hi]
    have written : expected[slot]? = some expected[slot] := List.getElem?_eq_getElem valid
    have updated : update slot i seed[i] = some expected[slot] := by
      simpa only [Nat.add_zero, List.getElem?_eq_getElem hi, Option.bind_some, written]
        using step 0 i rfl
    have next := slice.advance dest written
    obtain ⟨out, done, finalSlice, finalBound⟩ := ih (slot + 1) _ next (by omega) ordered
      (fun j hj => by have := ltTail j hj; omega)
      (fun j hj => bound j (.tail _ hj))
      (fun pos j atPos => by
        simpa only [Nat.add_assoc, Nat.add_comm 1 pos] using step (pos + 1) j atPos)
    refine ⟨out, ?_, ?_, ?_⟩
    · simpa [writeRetained, WeightRules.compactRead, WeightRules.compactWrite, dest, read, updated] using done
    · simpa [Nat.add_assoc, Nat.add_comm 1] using finalSlice
    · simpa [Nat.add_assoc, Nat.add_comm 1] using finalBound

private theorem parityLoop {seed expected : List W} {update : Nat → Option W}
    (sameLength : expected.length = seed.length) (count slot : Nat) (weights : List W)
    (slice : Slice seed expected weights slot) (size : slot + count = seed.length)
    (step : ∀ j, slot ≤ j → j < seed.length → update j = expected[j]?) :
    writeParity update count slot weights = some expected := by
  induction count generalizing slot weights with
  | zero =>
    simp only [writeParity, Option.some.injEq]
    apply List.ext_getElem?
    intro i
    by_cases h : i < slot
    · exact slice.written i h
    · have length := slice.length
      rw [List.getElem?_eq_none (by omega), List.getElem?_eq_none (by omega)]
  | succ n ih =>
    have len := slice.length
    have dest : slot < weights.length := by omega
    have valid : slot < expected.length := by omega
    have written := List.getElem?_eq_getElem valid
    have updated : update slot = some expected[slot] := (step slot (by omega) (by omega)).trans written
    have later := ih (slot + 1) _ (slice.advance dest written) (by omega)
      (fun j hj bound => step j (by omega) bound)
    simpa [writeParity, WeightRules.parityWrite, dest, updated] using later

/-- A retained row is never read behind the compaction cursor. Every later
source is strictly above the destination being overwritten at this step. -/
theorem slot_le_source {indices : List Nat} (ascending : indices.Pairwise (· < ·))
    {slot index : Nat} (found : indices[slot]? = some index) : slot ≤ index := by
  have lower : ∀ (xs : List Nat) (base pos i : Nat), xs.Pairwise (· < ·) →
      (∀ j ∈ xs, base ≤ j) → xs[pos]? = some i → base + pos ≤ i := by
    intro xs
    induction xs with
    | nil => simp
    | cons x xs ih =>
      intro base pos i ordered ahead item
      have next := List.pairwise_cons.mp ordered
      cases pos with
      | zero =>
        have : x = i := Option.some.inj item
        simpa [this] using ahead x (.head _)
      | succ pos =>
        have head := ahead x (.head _)
        have step := ih (base + 1) pos i next.2
          (fun j hj => by have := next.1 j hj; omega) item
        omega
  simpa using lower indices 0 slot index ascending (fun _ _ => Nat.zero_le _) found

/-- Retained compaction alone establishes the entire corrected prefix and
preserves every position in the untouched suffix. -/
theorem retained_correct (indices : List Nat) (seed expected : List W)
    (retained : Nat → Nat → W → Option W)
    (sameLength : expected.length = seed.length) (ascending : indices.Pairwise (· < ·))
    (bound : ∀ i ∈ indices, i < seed.length)
    (keep : ∀ (slot i : Nat), indices[slot]? = some i →
      (seed[i]?).bind (retained slot i) = expected[slot]?) :
    ∃ out, writeRetained retained indices 0 seed = some out ∧
      Slice seed expected out indices.length ∧ indices.length ≤ seed.length := by
  have initial : Slice seed expected seed 0 := ⟨rfl, by omega, fun _ _ => rfl⟩
  simpa using retainedLoop sameLength indices 0 seed initial (Nat.zero_le _)
    ascending (fun _ _ => Nat.zero_le _) bound (by simpa using keep)

/-- Every strictly increasing, in-range selection compacts its original seeds
into the retained prefix. The parity loop fills the rest, provided each callback
succeeds with the specified output value. -/
theorem run_correct (indices : List Nat) (missingCount : Nat) (seed expected : List W)
    (retained : Nat → Nat → W → Option W) (parity : Nat → Option W)
    (sameLength : expected.length = seed.length) (coverage : indices.length + missingCount = seed.length)
    (ascending : indices.Pairwise (· < ·))
    (bound : ∀ i ∈ indices, i < seed.length)
    (keep : ∀ (slot i : Nat), indices[slot]? = some i →
      (seed[i]?).bind (retained slot i) = expected[slot]?)
    (fill : ∀ slot, indices.length ≤ slot → slot < seed.length → parity slot = expected[slot]?) :
    run indices missingCount seed retained parity = some expected := by
  obtain ⟨weights, done, finalSlice, _⟩ := retained_correct indices seed expected retained
    sameLength ascending bound keep
  have present : WeightRules.presentCount seed.length missingCount = indices.length := by
    unfold WeightRules.presentCount; omega
  simp only [run, done, present]
  exact parityLoop sameLength _ _ weights finalSlice (by omega) fill

/-- Access selected nodes at the Rust indexing expressions for retained and
parity coefficients. A missing node causes the checked traversal to fail. -/
def runNodes {N : Type u} (indices : List Nat) (missingCount : Nat) (seed : List W) (nodes : List N)
    (retained : N → W → Option W) (parity : N → Option W) : Option (List W) :=
  run indices missingCount seed
    (fun slot index w => nodes[WeightRules.compactNode slot index]?.bind (fun x => retained x w))
    (fun slot => nodes[slot]?.bind parity)

/-- Successful checked lookup and correction at each original source imply
the complete in-place result, including the suffix populated from parity nodes. -/
theorem runNodes_correct {N : Type u} (indices : List Nat) (missingCount : Nat) (seed expected : List W)
    (nodes : List N) (retained : N → W → Option W) (parity : N → Option W)
    (sameLength : expected.length = seed.length) (coverage : indices.length + missingCount = seed.length)
    (ascending : indices.Pairwise (· < ·)) (bound : ∀ i ∈ indices, i < seed.length)
    (keep : ∀ (slot i : Nat), indices[slot]? = some i →
      (seed[i]?).bind (fun w => nodes[slot]?.bind (fun x => retained x w)) = expected[slot]?)
    (fill : ∀ slot, indices.length ≤ slot → slot < seed.length →
      nodes[slot]?.bind parity = expected[slot]?) :
    runNodes indices missingCount seed nodes retained parity = some expected :=
  run_correct indices missingCount seed expected _ _ sameLength coverage ascending bound keep fill

example : runNodes [1, 3] 2 [1, 2, 3, 4] [2, 4, 5, 6]
    (fun n w => some (n+w)) (fun n => some (n*2)) = some [4, 8, 10, 12] := by decide

example : runNodes [2] 0 [1] [5] (fun n w => some (n+w)) some = none ∧
    runNodes [] 1 [7] ([] : List Nat) (fun n w => some (n+w)) some = none := by decide

end Sumeragi.Availability.WeightCompaction
