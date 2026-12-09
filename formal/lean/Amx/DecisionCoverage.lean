import Iroha.Isi.Amx.Participant

/-! The participant validates archived contexts before checking retained coverage.
Only interval order and the live tracker's connected range matter for this pass.
Epoch authentication is supplied by the surrounding validation and restore path. -/
-- Rust: crates/iroha_data_model/src/sumeragi_amx/participant.rs::pub fn validate(&self)
-- Rust: crates/iroha_data_model/src/sumeragi_amx/participant.rs::fn covers_decision_intervals(
-- Rust: crates/iroha_data_model/src/sumeragi_amx/participant.rs::fn unresolved_yes(
-- Rust: crates/iroha_data_model/src/sumeragi_amx/participant.rs::fn decision_coverage_matches_each_authenticated_height_at_gaps_and_bounds(

namespace Amx.DecisionCoverage
open Iroha.Isi.Amx

/-- Height facts checked by the caller before the coverage scan. -/
structure Ordered (xs : List Epoch) (live tip : Nat) : Prop where
  intervals : ∀ e ∈ xs, e.first ≤ e.last ∧ e.last < live
  disjoint : xs.Pairwise (fun a b => a.last < b.first)
  bounds : live ≤ tip ∧ tip ≤ u64Max

def Contains (xs : List Epoch) (h : Nat) : Prop :=
  ∃ e ∈ xs, e.first ≤ h ∧ h ≤ e.last

def finish (deadline : Nat) := min (deadline+1) u64Max

/-- The begin height must already be observable. The remaining obligation
ends at the earlier of the live tip and the saturating abort height. -/
def Required (xs : List Epoch) (live tip begun deadline : Nat) : Prop :=
  begun ≤ tip ∧ ∀ h, begun ≤ h → h ≤ min (finish deadline) tip →
    live ≤ h ∨ Contains xs h

/-- Scan the slice returned by partition_point, advancing the next uncovered height. -/
def walk : List Epoch → Nat → Nat → Bool
  | [], _, _ => false
  | e :: es, needed, stop =>
    if e.first > needed then false
    else if e.last ≥ stop then true
    else walk es (e.last+1) stop

/-- The partition point is the first entry whose last height reaches the begin.
`partition_spec` below establishes both sides of this cut on ordered input. -/
def olderSlice (xs : List Epoch) (needed : Nat) :=
  xs.dropWhile (fun e => decide (e.last < needed))

/-- Consume the contiguous suffix from newest to oldest. The checked addition
cannot wrap because even the newest archived height precedes the live range. -/
def suffix : List Epoch → Nat → List Epoch × Nat
  | [], live => ([], live)
  | e :: rev, live =>
    if e.last < u64Max ∧ e.last+1 = live then suffix rev e.first
    else ((e::rev).reverse, live)

def scan (cut : List Epoch × Nat) (tip begun deadline : Nat) : Bool :=
  if begun ≥ cut.2 then decide (begun ≤ tip)
  else if finish deadline ≥ cut.2 then false
  else walk (olderSlice cut.1 begun) begun (finish deadline)

def check (archive : List Epoch) (live tip begun deadline : Nat) : Bool :=
  scan (suffix archive.reverse live) tip begun deadline

def liveStart (t : Tracker) := (t.previous.getD t.current).first

/-- Compute the cut once, as the Rust method does, then test all unresolved Yes votes. -/
def validate (p : Participant) : Bool :=
  let cut := suffix p.contexts.reverse (liveStart p.tracker)
  (p.prepared.filter PEntry.open).all fun e =>
    scan cut p.tracker.current.last e.begunAt e.deadline

theorem advance_safe (e : Epoch) (deadline : Nat) (continueScan : e.last < finish deadline) :
    e.last+1 ≤ u64Max := by unfold finish at continueScan; omega

private theorem tail_order {e : Epoch} {es : List Epoch} {live tip : Nat}
    (h : Ordered (e::es) live tip) :
    Ordered es live tip ∧ (∀ a ∈ es, e.last < a.first) := by
  obtain ⟨before, tail⟩ := List.pairwise_cons.mp h.disjoint
  exact ⟨⟨fun a ha => h.intervals a (by simp [ha]), tail, h.bounds⟩, before⟩

/-- Dropping the matching prefix selects exactly the slice at Rust's partition
point. Every discarded comparison succeeds and every remaining comparison fails. -/
theorem partition_spec {xs : List Epoch} {live tip : Nat} (ord : Ordered xs live tip)
    (needed : Nat) :
    ∃ pre, xs = pre ++ olderSlice xs needed ∧
      (∀ e ∈ pre, e.last < needed) ∧ (∀ e ∈ olderSlice xs needed, needed ≤ e.last) := by
  induction xs with
  | nil => exact ⟨[], by simp [olderSlice]⟩
  | cons e es ih =>
    obtain ⟨order, before⟩ := tail_order ord
    by_cases skipped : e.last < needed
    · obtain ⟨pre, eq, left, right⟩ := ih order
      have tail : olderSlice (e::es) needed = olderSlice es needed := by simp [olderSlice, skipped]
      rw [tail]
      refine ⟨e::pre, congrArg (List.cons e) eq, ?_, right⟩
      intro a ha
      rcases List.mem_cons.mp ha with eq | mem
      · subst a; exact skipped
      · exact left a mem
    · have keep : olderSlice (e::es) needed = e::es := by simp [olderSlice, skipped]
      rw [keep]
      refine ⟨[], rfl, by simp, ?_⟩
      intro a ha
      rcases List.mem_cons.mp ha with eq | mem
      · subst a; omega
      · have := before a mem
        have := order.intervals a mem
        omega

/-- Any implementation satisfying Rust's partition-point contract returns
the same suffix, including the empty and all-matching cases. -/
theorem partition_unique (pre rest : List Epoch) (needed : Nat)
    (left : ∀ e ∈ pre, e.last < needed) (right : ∀ e ∈ rest, needed ≤ e.last) :
    olderSlice (pre++rest) needed = rest := by
  induction pre with
  | nil =>
    cases rest with
    | nil => rfl
    | cons e es =>
      have keep := Nat.not_lt_of_ge (right e (by simp))
      simp [olderSlice, keep]
  | cons e es ih =>
    have skip := left e (by simp)
    have tail := ih (fun a ha => left a (by simp [ha]))
    simpa [olderSlice, skip] using tail

private theorem contains_cons {e : Epoch} {es : List Epoch} {h : Nat} :
    Contains (e::es) h ↔ (e.first ≤ h ∧ h ≤ e.last) ∨ Contains es h := by
  simp [Contains]

private theorem search_iff {xs : List Epoch} {live tip : Nat} (ord : Ordered xs live tip)
    (needed stop : Nat) (bound : needed ≤ stop) :
    walk (olderSlice xs needed) needed stop = true ↔
      ∀ h, needed ≤ h → h ≤ stop → Contains xs h := by
  induction xs generalizing needed with
  | nil =>
    simp only [olderSlice, List.dropWhile_nil, walk, Bool.false_eq_true, false_iff]
    intro all
    simpa [Contains] using all needed (Nat.le_refl _) bound
  | cons e es ih =>
    obtain ⟨order, before⟩ := tail_order ord
    by_cases skip : e.last < needed
    · have tail : olderSlice (e::es) needed = olderSlice es needed := by simp [olderSlice, skip]
      rw [tail, ih order needed bound]
      exact ⟨fun all h a b => contains_cons.mpr (.inr (all h a b)),
        fun all h a b => (contains_cons.mp (all h a b)).resolve_left (by omega)⟩
    have keep : olderSlice (e::es) needed = e::es := by simp [olderSlice, skip]
    rw [keep, walk]
    by_cases gap : e.first > needed
    · simp only [gap, if_true, Bool.false_eq_true, false_iff]
      intro all
      obtain ⟨a, ha, low, _⟩ := (contains_cons.mp
        (all needed (Nat.le_refl _) bound)).resolve_left (by omega)
      have := before a ha
      omega
    rw [if_neg gap]
    by_cases done : e.last ≥ stop
    · rw [if_pos done]
      exact ⟨fun _ h _ _ => contains_cons.mpr (.inl (by omega)), fun _ => rfl⟩
    have noSkip : olderSlice es (e.last+1) = es := by
      cases es with
      | nil => rfl
      | cons a rest =>
        have first := before a (by simp)
        have valid := order.intervals a (by simp)
        simp [olderSlice, show ¬a.last < e.last+1 by omega]
    rw [if_neg done, ← noSkip]
    have next := ih order (e.last+1) (by omega)
    rw [next, noSkip]
    constructor
    · intro all h low high
      by_cases past : e.last < h
      · exact contains_cons.mpr (.inr (all h (by omega) high))
      · exact contains_cons.mpr (.inl (by omega))
    · intro all h low high
      exact (contains_cons.mp (all h (by omega) high)).resolve_left (by omega)

private theorem scan_iff {xs : List Epoch} {live tip begun deadline : Nat}
    (ord : Ordered xs live tip) (gap : ∀ e ∈ xs, e.last+1 < live)
    (valid : begun ≤ finish deadline) :
    scan (xs,live) tip begun deadline = true ↔ Required xs live tip begun deadline := by
  have := ord.bounds
  simp only [scan, Required]
  split
  · simp only [decide_eq_true_eq]
    exact ⟨fun h => ⟨h, fun _ _ _ => .inl (by omega)⟩, And.left⟩
  split
  · simp only [Bool.false_eq_true, false_iff]
    rintro ⟨_, all⟩
    obtain ⟨e, he, _, high⟩ := (all (live-1) (by omega) (by omega)).resolve_left (by omega)
    have := gap e he
    omega
  · rw [search_iff ord _ _ valid]
    exact ⟨fun all => ⟨by omega, fun h a b => .inr (all h a (by omega))⟩,
      fun all h a b => (all.2 h a (by omega)).resolve_left (by omega)⟩

private theorem suffix_iff (rev : List Epoch) {live tip begun deadline : Nat}
    (ord : Ordered rev.reverse live tip) (valid : begun ≤ finish deadline) :
    scan (suffix rev live) tip begun deadline = true ↔
      Required rev.reverse live tip begun deadline := by
  induction rev generalizing live with
  | nil => exact scan_iff ord (by simp) valid
  | cons e rev ih =>
    rw [List.reverse_cons] at ord ⊢
    have h := ord.intervals e (by simp)
    have bounds := ord.bounds
    obtain ⟨pairwise, _, before⟩ := List.pairwise_append.mp ord.disjoint
    have earlier (a : Epoch) (ha : a ∈ rev.reverse) := before a ha e (by simp)
    have prior (a : Epoch) (ha : a ∈ rev.reverse) := ord.intervals a (by simp [ha])
    rw [suffix]
    split
    · have next : Ordered rev.reverse e.first tip :=
        ⟨fun a ha => ⟨(prior a ha).1, earlier a ha⟩, pairwise, by omega⟩
      rw [ih next]
      have hit (height : Nat) :
          (e.first ≤ height ∨ Contains rev.reverse height) ↔
          (live ≤ height ∨ Contains (rev.reverse++[e]) height) := by
        simp only [Contains, List.mem_append, List.mem_singleton, or_and_right,
          exists_or, exists_eq_left]
        grind only
      simp only [Required, hit]
    · rw [List.reverse_cons]
      apply scan_iff ord _ valid
      intro a ha
      rcases List.mem_append.mp ha with mem | mem
      · have := earlier a mem
        omega
      · simp only [List.mem_singleton] at mem
        subst a
        omega

/-- Exact single-entry test, including a begin beyond the tip and a deadline
at the largest native height. -/
theorem check_iff {xs : List Epoch} {live tip begun deadline : Nat}
    (ord : Ordered xs live tip) (interval : begun ≤ deadline) (fits : deadline ≤ u64Max) :
    check xs live tip begun deadline = true ↔ Required xs live tip begun deadline := by
  simpa [check] using suffix_iff xs.reverse (live := live) (tip := tip)
    (begun := begun) (deadline := deadline) (by simpa using ord) (by unfold finish; omega)


/-- Any retained or live epoch containing the height is a coverage witness. -/
def Stored (p : Participant) (h : Nat) : Prop :=
  ∃ e, (e = p.tracker.current ∨ p.tracker.previous = some e ∨ e ∈ p.contexts) ∧
    e.first ≤ h ∧ h ≤ e.last

private theorem stored_iff {c : Crypto} {p : Participant}
    (tracker : p.tracker.valid c = true)
    (wellFormed : ∀ e, p.tracker.previous = some e → e.first ≤ e.last)
    (h : Nat) (bound : h ≤ p.tracker.current.last) :
    (liveStart p.tracker ≤ h ∨ Contains p.contexts h) ↔ Stored p h := by
  cases eq : p.tracker.previous with
  | none =>
    simp only [liveStart, eq, Option.getD_none, Stored, Contains]
    grind only
  | some e =>
    have valid := wellFormed e eq
    simp [Tracker.valid, eq] at tracker
    simp only [liveStart, eq, Option.getD_some, Stored, Contains]
    grind only

/-- Exact participant-level coverage. The tracker's verified handoff joins its
two live epochs. Unresolved Yes entries require a retained or live witness at
every height up to the earlier of the (saturating) abort height and the tip. -/
theorem validate_iff {c : Crypto} {p : Participant}
    (tracker : p.tracker.valid c = true)
    (wellFormed : ∀ e, p.tracker.previous = some e → e.first ≤ e.last)
    (ord : Ordered p.contexts (liveStart p.tracker) p.tracker.current.last)
    (bounds : ∀ x ∈ p.prepared, x.begunAt < x.deadline ∧ x.deadline ≤ u64Max) :
    validate p = true ↔
      ∀ x ∈ p.prepared, x.open = true →
        x.begunAt ≤ p.tracker.current.last ∧
        ∀ h, x.begunAt ≤ h → h ≤ min (finish x.deadline) p.tracker.current.last → Stored p h := by
  have entry (x : PEntry) (hx : x ∈ p.prepared) :=
    check_iff ord (Nat.le_of_lt (bounds x hx).1) (bounds x hx).2
  simp only [validate, List.all_eq_true, List.mem_filter]
  constructor
  · intro passed x hx yes
    obtain ⟨beginBound, all⟩ := (entry x hx).mp (passed x ⟨hx,yes⟩)
    exact ⟨beginBound, fun h a b =>
      (stored_iff tracker wellFormed h (by omega)).mp (all h a b)⟩
  · intro covered x mem
    obtain ⟨beginBound, all⟩ := covered x mem.1 mem.2
    exact (entry x mem.1).mpr ⟨beginBound, fun h a b =>
      (stored_iff tracker wellFormed h (by omega)).mpr (all h a b)⟩

end Amx.DecisionCoverage
