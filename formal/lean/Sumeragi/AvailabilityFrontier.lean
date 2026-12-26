import Sumeragi.AvailabilitySafety

/-! The incremental readiness check in `PayloadAcquisition::push`. After a fresh
admission at the first incomplete stripe, only the transition reaching the threshold
scans subsequent stripes. Rows there may already have arrived in any order. -/
namespace Sumeragi.Availability.Frontier

def countRows (width : Nat) (slots : Slots) (stripe : Nat) : Nat :=
  (List.range width).countP fun i => (slots stripe i).isSome

/-- A list of distinct coordinates fits inside any list containing them all. -/
theorem length_le_of_distinct_subset {xs ys : List Nat}
    (distinct : xs.Nodup) (sub : xs ⊆ ys) : xs.length ≤ ys.length := by
  induction xs generalizing ys with
  | nil => simp
  | cons x xs ih =>
    obtain ⟨fresh, tail⟩ := List.nodup_cons.mp distinct
    have member := sub (List.mem_cons_self ..)
    have bound := ih tail (ys := ys.erase x) (fun {i} hi =>
      (List.mem_erase_of_ne (show i ≠ x from fun eq => fresh (eq ▸ hi))).2 (sub (List.mem_cons_of_mem _ hi)))
    rw [List.length_erase_of_mem member] at bound
    have := List.length_pos_of_mem member
    simp only [List.length_cons]
    omega

theorem ready_iff_count {stripes width k slots} : Ready stripes width k slots ↔
    ∀ s < stripes, k ≤ countRows width slots s := by
  constructor
  · intro ready s hs
    obtain ⟨indices, distinct, enough, all⟩ := ready s hs
    rw [countRows, List.countP_eq_length_filter]
    exact Nat.le_trans enough (length_le_of_distinct_subset distinct (fun {i} hi =>
      List.mem_filter.mpr ⟨List.mem_range.mpr (all i hi).1, (all i hi).2⟩))
  · intro counts s hs
    refine ⟨(List.range width).filter (fun i => (slots s i).isSome), ?_, ?_, ?_⟩
    · exact List.nodup_range.filter _
    · simpa [countRows, List.countP_eq_length_filter] using counts s hs
    · intro i hi
      exact ⟨List.mem_range.mp (List.mem_filter.mp hi).1, (List.mem_filter.mp hi).2⟩

/-- A receiver confined to fewer than k coordinates in a single stripe cannot
complete. Other stripes and the number of duplicate deliveries are unrestricted. -/
theorem insufficientCoordinates {stripes width k s : Nat} {slots : Slots} {allowed : List Nat}
    (inside : s < stripes) (short : allowed.length < k)
    (only : ∀ i, (slots s i).isSome = true → i ∈ allowed) : ¬ Ready stripes width k slots := by
  intro ready
  obtain ⟨indices, distinct, enough, present⟩ := ready s inside
  have size := length_le_of_distinct_subset (ys := allowed) distinct
    (fun {i} hi => only i (present i hi).2)
  omega

/-- A fresh slot increases precisely one stripe's count. -/
private theorem count_put {slots : Slots} {s i : Nat} {bytes : Bytes}
    (fresh : slots s i = none) (width t : Nat) :
    countRows width (putRow slots s i bytes) t =
      countRows width slots t + (if s = t ∧ i < width then 1 else 0) := by
  induction width with
  | zero => simp [countRows]
  | succ w ih =>
    simp only [countRows, List.range_succ, List.countP_append, List.countP_cons,
      List.countP_nil] at ih ⊢
    rw [ih]
    by_cases same : s = t
    · subst t
      by_cases atEnd : i = w
      · subst w
        simp [putRow, fresh]
      · have earlier : i < w + 1 ↔ i < w := by omega
        simp [putRow, atEnd, earlier]
        omega
    · simp [putRow, same]

/-- A single new coordinate crosses the readiness threshold exactly when it
completes the one deficient stripe and all other stripes already suffice. -/
theorem last_row {g : Shape} {slots : Slots} {s i : Nat} (bytes : Bytes)
    (stripe : s < g.stripes) (index : i < g.width) (fresh : slots s i = none)
    (deficit : countRows g.width slots s + 1 = g.k)
    (others : ∀ t < g.stripes, t ≠ s → g.k ≤ countRows g.width slots t) :
    ¬ Ready g.stripes g.width g.k slots ∧ Ready g.stripes g.width g.k (putRow slots s i bytes) := by
  constructor
  · intro ready
    have := ready_iff_count.mp ready s stripe
    omega
  · apply ready_iff_count.mpr
    intro t ht
    rw [count_put fresh]
    by_cases same : s = t
    · subst t; simp [index, deficit]
    · simpa [same] using others t ht (Ne.symm same)

structure Cursor where
  stripe : Nat
  rows : Nat
  deriving DecidableEq, Repr

/-- At the end `rows` is unused, as in Rust. -/
structure Correct (stripes k : Nat) (count : Nat → Nat) (c : Cursor) : Prop where
  bound : c.stripe ≤ stripes
  prefixReady : ∀ s < c.stripe, k ≤ count s
  firstGap : c.stripe < stripes → c.rows = count c.stripe ∧ c.rows < k

/-- Scan the already buffered stripes after the old frontier reaches exactly k. -/
def scan (k : Nat) (count : Nat → Nat) (c : Cursor) : Nat → Cursor
  | 0 => c
  | left + 1 =>
    if count c.stripe < k then ⟨c.stripe, count c.stripe⟩
    else scan k count ⟨c.stripe + 1, count c.stripe⟩ left

private theorem scan_correct (k : Nat) (count : Nat → Nat) (c : Cursor) (left : Nat)
    (before : ∀ s < c.stripe, k ≤ count s) :
    Correct (c.stripe + left) k count (scan k count c left) := by
  induction left generalizing c with
  | zero => exact ⟨by simp [scan], before, by simp [scan]⟩
  | succ left ih =>
    simp only [scan]
    split
    · rename_i gap
      exact ⟨by simp, before, fun _ => ⟨rfl, gap⟩⟩
    · rename_i full
      have prior : ∀ s < c.stripe + 1, k ≤ count s := by
        intro s hs
        by_cases eq : s = c.stripe
        · subst s; omega
        · exact before s (by omega)
      simpa [Nat.add_assoc, Nat.add_comm, Nat.add_left_comm] using
        ih (⟨c.stripe + 1, count c.stripe⟩ : Cursor) prior

/-- The counters change only for a new, admitted, in-bounds coordinate. `count`
reads the slots after that admission. -/
def advance (stripes k : Nat) (count : Nat → Nat) (s : Nat) (c : Cursor) : Cursor :=
  if s = c.stripe then
    if c.rows + 1 = k then
      scan k count ⟨c.stripe + 1, c.rows + 1⟩ (stripes - (c.stripe + 1))
    else ⟨c.stripe, c.rows + 1⟩
  else c

theorem initial {stripes width k : Nat} (positive : 0 < k) :
    Correct stripes k (countRows width emptySlots) ⟨0, 0⟩ :=
  ⟨Nat.zero_le _, by simp, by simp [countRows, emptySlots, positive]⟩

theorem advance_correct {stripes width k s i : Nat} {slots : Slots} {bytes : Bytes} {c : Cursor}
    (ok : Correct stripes k (countRows width slots) c)
    (hs : s < stripes) (hi : i < width) (fresh : slots s i = none) :
    let count := countRows width (putRow slots s i bytes)
    Correct stripes k count (advance stripes k count s c) := by
  dsimp only
  let count := countRows width (putRow slots s i bytes)
  have inc (t) : count t = countRows width slots t + (if s = t then 1 else 0) := by
    simpa [count, hi] using count_put (bytes := bytes) fresh width t
  have before : ∀ t < c.stripe, k ≤ count t := by
    intro t ht
    rw [inc]
    exact Nat.le_trans (ok.prefixReady t ht) (Nat.le_add_right ..)
  change Correct stripes k count (advance stripes k count s c)
  by_cases atFront : s = c.stripe
  · have ⟨tally, gap⟩ := ok.firstGap (atFront ▸ hs)
    have counted : count c.stripe = c.rows + 1 := by simp [inc, atFront, tally]
    by_cases threshold : c.rows + 1 = k
    · rw [advance, if_pos atFront, if_pos threshold]
      have prior : ∀ t < c.stripe + 1, k ≤ count t := by
        intro t ht
        by_cases eq : t = c.stripe
        · simp [eq, counted, threshold]
        · exact before t (by omega)
      have result := scan_correct k count (⟨c.stripe + 1, c.rows + 1⟩ : Cursor)
        (stripes - (c.stripe + 1)) prior
      simpa [Nat.add_sub_of_le (show c.stripe + 1 ≤ stripes by omega)] using result
    · simp only [advance, if_pos atFront, if_neg threshold]
      exact ⟨ok.bound, before, fun _ => ⟨counted.symm, show c.rows + 1 < k by omega⟩⟩
  · rw [advance, if_neg atFront]
    exact ⟨ok.bound, before, fun h => by simpa [inc, atFront] using ok.firstGap h⟩

/-- Replay just the cache updates for successful distinct row pushes, oldest first.
All unsuccessful input leaves both the cache and occupied slots unchanged. -/
def replay (width stripes k : Nat) : List Chunk → Slots × Cursor
  | [] => (emptySlots, ⟨0, 0⟩)
  | chunk :: previous =>
    let (slots, c) := replay width stripes k previous
    let next := putRow slots chunk.stripe chunk.index chunk.bytes
    (next, advance stripes k (countRows width next) chunk.stripe c)

/-- The optimized native guard is equivalent to the declarative per-stripe threshold
on every authenticated row history, including arbitrary out-of-order acquisition. -/
theorem cached_guard_iff_ready {p src f h g hist slots}
    (run : Acquired p src f h g hist slots) :
    (replay g.width g.stripes g.k hist).2.stripe = g.stripes ↔
      Ready g.stripes g.width g.k slots := by
  have invariant : (replay g.width g.stripes g.k hist).1 = slots ∧
      Correct g.stripes g.k (countRows g.width slots) (replay g.width g.stripes g.k hist).2 := by
    induction run with
    | start manifest => exact ⟨rfl, initial manifest.nonempty.2.1⟩
    | push prior valid fresh ih =>
      simp only [replay, ih.1]
      exact ⟨True.intro, advance_correct ih.2 valid.stripeBound valid.indexBound fresh⟩
  obtain ⟨_, ok⟩ := invariant
  rw [ready_iff_count]
  constructor
  · intro complete s hs
    exact ok.prefixReady s (by omega)
  · intro ready
    have bound := ok.bound
    apply Classical.byContradiction
    intro gap
    have lt : (replay g.width g.stripes g.k hist).2.stripe < g.stripes := by omega
    obtain ⟨eq, short⟩ := ok.firstGap lt
    have := ready _ lt
    omega

end Sumeragi.Availability.Frontier
