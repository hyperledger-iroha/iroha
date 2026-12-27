import Sumeragi.AvailabilityNativeFrontier

/-! Work and address bounds for the native readiness cache. A cache scan examines
occupied slots in complete stripes after the old frontier reaches its threshold.
Row authentication, allocation and RS16 decoding have separate costs. -/
namespace Sumeragi.Availability.FrontierWork

open Frontier

/-- Stripe indices inspected by the suffix loop, including the first short stripe. -/
def scanVisits (k : Nat) (count : Nat → Nat) (start : Nat) : Nat → List Nat
  | 0 => []
  | left + 1 =>
    start :: (if NativeRules.short (count start) k then []
      else scanVisits k count (NativeRules.scanNextStripe start) left)

private theorem scan_bounds (k : Nat) (count : Nat → Nat) (c : Cursor) (left : Nat) :
    (scanVisits k count c.stripe left).Pairwise (· < ·) ∧
    c.stripe ≤ (scan k count c left).stripe ∧
    ∀ s ∈ scanVisits k count c.stripe left,
      c.stripe ≤ s ∧ s ≤ (scan k count c left).stripe ∧ s < c.stripe + left := by
  induction left generalizing c with
  | zero => simp [scanVisits, scan]
  | succ left ih =>
    by_cases gap : count c.stripe < k
    · simp [scanVisits, scan, NativeRules.short, gap]
    · let next : Cursor := ⟨c.stripe + 1, count c.stripe⟩
      obtain ⟨ordered, advanced, between⟩ := ih next
      change c.stripe + 1 ≤ _ at advanced
      simp only [scanVisits, NativeRules.short, decide_eq_true_eq, gap, if_false,
        NativeRules.scanNextStripe, scan, List.pairwise_cons, List.mem_cons]
      dsimp only [next] at advanced
      refine ⟨⟨fun s h => (between s h).1, ordered⟩, by omega, ?_⟩
      intro s h
      rcases h with rfl | tail
      · exact ⟨Nat.le_refl _, by omega, by omega⟩
      · obtain ⟨after, before, stop⟩ := between s tail
        change c.stripe + 1 ≤ s at after
        change s < c.stripe + 1 + left at stop
        exact ⟨by omega, before, by omega⟩

/-- The suffix iterations triggered by one successful row admission. -/
def pushedVisits (stripes k : Nat) (count : Nat → Nat) (stripe : Nat)
    (c : Cursor) : List Nat :=
  if NativeRules.atFront stripe c.stripe &&
      NativeRules.hitsThreshold (NativeRules.incrementRows c.rows) k then
    let start := NativeRules.nextStripe c.stripe
    scanVisits k count start (stripes - start)
  else []

private theorem push_bounds (stripes k : Nat) (count : Nat → Nat) (s : Nat) (c : Cursor) :
    (pushedVisits stripes k count s c).Pairwise (· < ·) ∧
    c.stripe ≤ (advance stripes k count s c).stripe ∧
    ∀ t ∈ pushedVisits stripes k count s c,
      c.stripe < t ∧ t ≤ (advance stripes k count s c).stripe ∧ t < stripes := by
  by_cases front : s = c.stripe <;> by_cases full : c.rows + 1 = k <;>
    simp [pushedVisits, NativeRules.atFront, NativeRules.hitsThreshold, NativeRules.incrementRows,
      NativeRules.nextStripe, front, full, advance] at *
  let next : Cursor := ⟨c.stripe + 1, k⟩
  obtain ⟨ordered, advanced, between⟩ := scan_bounds k count next (stripes - next.stripe)
  dsimp only [next] at advanced
  refine ⟨ordered, by omega, ?_⟩
  intro t ht
  obtain ⟨after, before, stop⟩ := between t ht
  change c.stripe + 1 ≤ t at after
  change t < c.stripe + 1 + (stripes - (c.stripe + 1)) at stop
  exact ⟨after, before, by omega⟩

/-- Chronological sequence of suffix-loop iterations across a history of fresh
admissions, as opposed to the separate authentication or reconstruction passes. -/
def visits (width stripes k : Nat) : List Chunk → List Nat
  | [] => []
  | c :: prior =>
    let (slots, cursor) := replay width stripes k prior
    let count := countRows width (putRow slots c.stripe c.index c.bytes)
    visits width stripes k prior ++ pushedVisits stripes k count c.stripe cursor

/-- All indices scanned across the entire receiver history increase strictly.
A stripe hit by an early break is never rescanned when its missing row arrives. -/
theorem ordered_visits (width stripes k : Nat) (history : List Chunk) :
    (visits width stripes k history).Pairwise (· < ·) ∧
    ∀ s ∈ visits width stripes k history,
      s ≤ (replay width stripes k history).2.stripe ∧ s < stripes := by
  induction history with
  | nil => simp [visits]
  | cons c prior ih =>
    obtain ⟨priorOrder, priorRange⟩ := ih
    let state := replay width stripes k prior
    let count := countRows width (putRow state.1 c.stripe c.index c.bytes)
    obtain ⟨order, advanced, bounds⟩ := push_bounds stripes k count c.stripe state.2
    simp only [visits, replay, List.pairwise_append, List.mem_append]
    refine ⟨⟨priorOrder, order, ?_⟩, ?_⟩
    · intro a ha b hb
      exact Nat.lt_of_le_of_lt (priorRange a ha).1 (bounds b hb).1
    · intro t ht
      rcases ht with early | now
      · exact ⟨Nat.le_trans (priorRange t early).1 advanced, (priorRange t early).2⟩
      · exact (bounds t now).2

/-- Each loop iteration counts exactly one complete stripe. The total number
of slot inspections used by these counts is bounded by one full slot table. -/
theorem inspected_slots_le_table (width stripes k : Nat) (history : List Chunk) :
    (visits width stripes k history).length * width ≤ stripes * width := by
  obtain ⟨ordered, bounds⟩ := ordered_visits width stripes k history
  have unique := ordered.imp (fun h => Nat.ne_of_lt h)
  have incl : visits width stripes k history ⊆ List.range stripes :=
    fun _ hx => List.mem_range.mpr (bounds _ hx).2
  have size := length_le_of_distinct_subset unique incl
  exact Nat.mul_le_mul_right width (by simpa using size)

/-- The scanned indices stay behind or at the cursor of the flat native buffer
for the same admissions. The total inspection bound uses that buffer's actual size. -/
theorem native_scan_bound {p src f h g hist slots} (run : Acquired p src f h g hist slots)
    (parity : Nat) (layout : g.width = g.k + parity) :
    let st := NativeFrontier.replay g.stripes g.k parity hist
    let seen := visits g.width g.stripes g.k hist
    (∀ s ∈ seen, s ≤ st.cursor.stripe) ∧ seen.length * g.width ≤ st.rows.length := by
  obtain ⟨size, _, _, cursor⟩ := NativeFrontier.replay_refines run parity layout
  dsimp only
  rw [size, cursor]
  exact ⟨fun s hs => ((ordered_visits _ _ _ _).2 s hs).1, inspected_slots_le_table ..⟩

/-- Linear addresses, cursor increments, and suffix slice starts fit in the
native index type whenever the checked slot table fits. This includes a slice
at the exact end. -/
theorem native_bounds {stripes width k limit s i atStripe tally : Nat}
    (table : stripes * width ≤ limit) (within : s < stripes) (col : i < width)
    (cursor : atStripe < stripes) (gap : tally < k) (data : k ≤ width) :
    s * width + i < stripes * width ∧ NativeRules.stripeOf (s * width + i) width = s ∧
    NativeRules.incrementRows tally ≤ limit ∧ NativeRules.nextStripe atStripe ≤ limit ∧
    NativeRules.scanStart (NativeRules.nextStripe atStripe) width ≤ stripes * width := by
  have pos : 0 < width := by omega
  have one : 1 ≤ stripes := by omega
  have wfit : width ≤ limit := Nat.le_trans (by simpa using Nat.mul_le_mul_right width one) table
  have sfit : stripes ≤ limit := Nat.le_trans (by simpa using Nat.mul_le_mul_left stripes pos) table
  exact ⟨NativeFrontier.address_lt within col, NativeFrontier.address_stripe col s,
    by simp [NativeRules.incrementRows]; omega,
    by simp [NativeRules.nextStripe]; omega, Nat.mul_le_mul_right width cursor⟩

end Sumeragi.Availability.FrontierWork
