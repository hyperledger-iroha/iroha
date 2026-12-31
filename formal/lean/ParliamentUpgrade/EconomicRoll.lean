import ParliamentUpgrade.ParliamentBallot

/-! SORA Parliament constitutional roll, assembly capacity and decision rules.

This is a policy model. The checked jury decision and its quorum are shared with
ParliamentBallot. The other definitions describe the approved roll rules. Their
correspondence to State admission, replay and the scheduler is a separate obligation.

Accounts are unique natural identifiers. Inputs to a cut are the authenticated
register, its exclusions, the frozen minimum, and the authoritative registration
height. Ranked lists are duplicate-free and come from the prescribed draw. The
model proves capacity and eligibility, without proving randomness, attendance,
or the ability to fill every public seat under a tighter assignment cap.
Timestamps are committed milliseconds. Arithmetic describes successful checked
operations. The historical observations, vote corpus and first passing assembly's
opening time must be authenticated before using these results. -/

-- Rust: crates/iroha_data_model/src/governance/types.rs::fn parliament_quorum_seats_v1(
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/outcome.rs::pub fn decide(
-- Rust: crates/iroha_data_model/src/governance/economics/roll.rs::pub const ROBUST_JURY_SEATS_V1:
-- Rust: crates/iroha_data_model/src/governance/economics/roll.rs::pub const SMALLEST_ROLL_V1:
-- Rust: crates/iroha_data_model/src/governance/economics/roll.rs::pub const MOTION_WINDOW_MS_V1:
-- Rust: crates/iroha_data_model/src/governance/economics/roll.rs::pub const SEAT_WINDOW_MS_V1:
-- Rust: crates/iroha_data_model/src/governance/economics/roll.rs::pub const REQUEST_WINDOW_MS_V1:
-- Rust: crates/iroha_data_model/src/governance/economics/roll.rs::pub fn new(citizens:
-- Rust: crates/iroha_data_model/src/governance/economics/roll.rs::pub const fn assembly_people(
-- Rust: crates/iroha_data_model/src/governance/economics/roll.rs::pub const fn two_thirds(
-- Rust: crates/iroha_data_model/src/governance/economics/roll.rs::pub fn fit_assembly(
-- Rust: crates/iroha_data_model/src/governance/economics/roll.rs::pub fn fit_assent(
-- Rust: crates/iroha_data_model/src/governance/economics/roll.rs::pub fn check_present(
-- Rust: crates/iroha_data_model/src/governance/economics/roll.rs::fn robust_target(
-- Rust: crates/iroha_data_model/src/governance/economics/roll.rs::pub fn seated_people(
-- Rust: crates/iroha_core/src/governance/economic_authority/roll.rs::fn assembly(
-- Rust: crates/iroha_core/src/governance/economic_authority/roll.rs::pub(crate) fn voters(
-- Rust: crates/iroha_core/src/governance/economic_authority/roll.rs::pub(crate) fn confirmation_voters(
-- Rust: crates/iroha_core/src/governance/economic_authority/roll.rs::pub(crate) fn register_first_draw(
-- Rust: crates/iroha_core/src/governance/economic_authority/roll.rs::pub(super) fn check_retained(
-- Rust: crates/iroha_core/src/governance/economic_authority/roll.rs::pub(super) fn ballots_needed(
-- Rust: crates/iroha_core/src/governance/economic_authority/roll.rs::fn taken<
-- Rust: crates/iroha_core/src/governance/economic_authority/roll.rs::pub(super) fn fit_opening(
-- Rust: crates/iroha_core/src/governance/economic_authority/lineage.rs::pub(super) fn repeatable(
-- Rust: crates/iroha_core/src/governance/economic_authority/lineage.rs::pub(super) fn motion_end(
-- Rust: crates/iroha_core/src/governance/economic_authority/lineage.rs::pub(super) fn check_opening(
-- Rust: crates/iroha_core/src/governance/economic_authority/lineage.rs::pub(crate) fn slot_limit(
-- Rust: crates/iroha_core/src/governance/economic_authority/lineage.rs::fn citizens_decided(
-- Rust: crates/iroha_core/src/governance/economic_authority/lineage.rs::fn last_opening(
-- Rust: crates/iroha_core/src/governance/economic_authority/lineage.rs::pub(super) fn retry_in_time(
-- Rust: crates/iroha_core/src/governance/economic_authority/lineage.rs::pub(super) fn later_stage_in_time(
-- Rust: crates/iroha_core/src/governance/economic_authority/lineage.rs::pub(super) fn round_in_time(
-- Rust: crates/iroha_core/src/governance/economic_authority.rs::fn validate_approval(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/economic.rs::fn is_constitutional_assembly(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/economic.rs::pub(super) fn least_jury(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/election.rs::pub fn seating(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/restore.rs::fn validate_restored_close(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/economic.rs::pub(super) fn draw_candidates<
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/economic.rs::pub(super) fn request_deadline(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/economic.rs::pub(super) fn ensure_request_in_time(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/economic.rs::pub(super) fn validate_restored_assent(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/economic.rs::pub(super) fn ensure_assembly_elections_closed(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/economic.rs::pub(super) fn validate_restored_assembly_order(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/economic.rs::pub(super) fn lapse_request(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/election.rs::pub(super) fn invitation_close_ms(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/election.rs::fn open_election(

namespace ParliamentUpgrade.EconomicRoll
open Parliament

/-! ## Capacity and disjointness -/

def pool (n : Nat) := n / 3
def confirmation (n : Nat) := max 4 (pool n / 3)
def policy (n : Nat) := pool n - confirmation n

/-- One member may be absent without making turnout arithmetically impossible. -/
def survivesAbsence (seats : Nat) : Prop := max (quorum seats) 3 ≤ seats - 1

theorem absence_iff (s : Nat) : survivesAbsence s ↔ 4 ≤ s := by
  unfold survivesAbsence quorum
  omega

/-- Both constitutional assembly stages, including their confirmations,
test the actual accepted seats at close. Other binding juries retain their floor. -/
def juryFits (assembly : Bool) (seated : Nat) : Prop :=
  (if assembly then 4 else 3) ≤ seated

theorem assembly_seals_iff (seated : Nat) :
    juryFits true seated ↔ survivesAbsence seated := by
  rw [absence_iff]
  rfl

theorem three_cannot_seal_assembly :
    juryFits false 3 ∧ ¬ juryFits true 3 ∧ juryFits true 4 := by
  simp [juryFits]

/-- A pair of disjoint, single-absence-tolerant juries fits exactly from 24.
The upper bound on the citizen ballot is a separate admission condition. -/
theorem minimum_roll (n : Nat) :
    (∃ p c, survivesAbsence p ∧ survivesAbsence c ∧ p + c ≤ pool n) ↔ 24 ≤ n := by
  simp only [absence_iff, pool]
  constructor
  · rintro ⟨p, c, hp, hc, cap⟩
    omega
  · intro h
    exact ⟨4, 4, by omega⟩

/-- These are the uncapped targets. The roster check above also applies
when fewer citizens accept than the draw invited. -/
theorem split_fits {n : Nat} (lo : 24 ≤ n) (hi : n ≤ 1000) :
    policy n + confirmation n = pool n ∧
    survivesAbsence (policy n) ∧ survivesAbsence (confirmation n) ∧
    policy n ≤ 222 ∧ confirmation n ≤ 111 ∧ 3 * pool n ≤ n := by
  simp only [absence_iff, policy, confirmation, pool]
  omega

/-- Reject configurations unable to provide both minimum targets. Fit
Confirmation first. Policy can use the remaining places up to its own cap.
Separate checks must still fit the public bodies and alternate invitations. -/
def fit (n policyCap confirmationCap : Nat) : Option (Nat × Nat) :=
  if 24 ≤ n ∧ n ≤ 1000 ∧ 4 ≤ policyCap ∧ 4 ≤ confirmationCap then
    let c := min confirmationCap (confirmation n)
    some (min policyCap (pool n - c), c)
  else none

theorem configured_caps {n p c x y : Nat} (fitted : fit n p c = some (x, y)) :
    4 ≤ x ∧ x ≤ p ∧ 4 ≤ y ∧ y ≤ c ∧ x + y ≤ pool n ∧
      fit n x y = some (x, y) := by
  unfold fit at fitted
  split at fitted
  next h =>
    obtain ⟨lo, hi, plo, clo⟩ := h
    simp only [Option.some.injEq, Prod.mk.injEq] at fitted
    have yCap : 4 ≤ y ∧ y ≤ c ∧ y ≤ confirmation n := by
      rw [← fitted.2]
      unfold confirmation
      omega
    have enough : 4 + confirmation n ≤ pool n := by
      unfold confirmation pool
      omega
    have smaller : min p (pool n - y) = x := by rw [← fitted.2]; exact fitted.1
    have xCap : 4 ≤ x ∧ x ≤ p ∧ x ≤ pool n - y := by
      rw [← smaller]
      omega
    refine ⟨xCap.1, xCap.2.1, yCap.1, yCap.2.1, by omega, ?_⟩
    rw [fit, if_pos ⟨lo, hi, xCap.1, yCap.1⟩]
    dsimp only
    rw [Nat.min_eq_left yCap.2.2, Nat.min_eq_left xCap.2.2]
  · cases fitted

theorem reject_too_small (n p c : Nat) (low : p < 4 ∨ c < 4) :
    fit n p c = none := by
  unfold fit
  split <;> first | rfl | omega

theorem default_sizes {n : Nat} (lo : 24 ≤ n) (hi : n ≤ 1000) :
    fit n 500 1000 = some (policy n, confirmation n) := by
  have bound := split_fits lo hi
  have confirm : min 1000 (confirmation n) = confirmation n := Nat.min_eq_right (by omega)
  have decision : min 500 (policy n) = policy n := Nat.min_eq_right (by omega)
  simp [fit, hi, lo, confirm]
  exact decision

theorem sizing_examples :
    ([24, 30, 100, 300, 500, 1000] : List Nat).map
        (fun n => (pool n, policy n, confirmation n)) =
    [(8,4,4), (10,6,4), (33,22,11), (100,67,33), (166,111,55), (333,222,111)] := by decide

/-- A positive margin below five percent needs at least 21 decisive votes. -/
theorem narrow_needs_twenty_one {t : Tally}
    (yes : t.nay < t.aye) (narrow : narrowMargin t) : 21 ≤ t.aye + t.nay := by
  simp [narrowMargin] at narrow
  omega

/-- Count a subset once per distinct account, independently of its ordering. -/
private theorem count_subset {xs ys : List Nat} (unique : xs.Nodup) (inside : xs ⊆ ys) :
    xs.length ≤ ys.length := by
  induction xs generalizing ys with
  | nil => simp
  | cons x xs ih =>
    obtain ⟨fresh, rest⟩ := List.nodup_cons.mp unique
    have present : x ∈ ys := inside (by simp)
    have tail : xs ⊆ ys.erase x := by
      intro a ha
      have ne : a ≠ x := by rintro rfl; exact fresh ha
      exact (List.mem_erase_of_ne ne).mpr (inside (by simp [ha]))
    have h := ih rest tail
    rw [List.length_erase_of_mem present] at h
    cases ys with
    | nil => simp at present
    | cons y ys => simp only [List.length_cons] at *; omega

/-- The order may be different on every draw. Remove all earlier sealed
members before spending places on this assembly. -/
def candidates (ranked excluded : List Nat) :=
  ranked.filter fun a => !excluded.contains a

def drawPool (n : Nat) (ranked previous : List Nat) :=
  (candidates ranked previous).take (pool n)

/-- One set of distinct people across every public body, replacement and both
juries. A person may have many assignments, each of which must use a pool place. -/
def occupied (places : List Nat) (bodies : List (List Nat)) :=
  places.filter fun a => bodies.flatten.contains a

theorem seated_iff (a : Nat) (places : List Nat) (bodies : List (List Nat)) :
    a ∈ occupied places bodies ↔ a ∈ places ∧ ∃ b ∈ bodies, a ∈ b := by
  simp [occupied, List.mem_flatten]

/-- This includes every reported assignment when the assignment-to-place check
has succeeded, even if an account occurs in more than one body. -/
theorem distinct_union (n : Nat) (ranked prior : List Nat) (bodies : List (List Nat))
    (unique : ranked.Nodup) (placed : bodies.flatten ⊆ drawPool n ranked prior) :
    let seats := occupied (drawPool n ranked prior) bodies
    seats.Nodup ∧ seats.length ≤ pool n ∧
      (∀ a, a ∈ seats ↔ a ∈ bodies.flatten) ∧
      (∀ a ∈ seats, a ∈ ranked ∧ a ∉ prior) := by
  dsimp only
  refine ⟨?_, ?_, ?_, ?_⟩
  · exact List.filter_sublist.nodup ((List.take_sublist ..).nodup
      (List.filter_sublist.nodup unique))
  · exact Nat.le_trans (List.length_filter_le ..) (by rw [drawPool, List.length_take]; exact Nat.min_le_left ..)
  · intro a
    simp only [occupied, List.mem_filter, List.contains_iff_mem]
    exact ⟨And.right, fun h => ⟨placed h, h⟩⟩
  · intro a ha
    have drawn := List.mem_of_mem_take (List.mem_filter.mp ha).1
    simpa [candidates] using drawn

/-- Exclude the complete seated union of the first assembly from the second.
This property holds even if the second ranking or current eligibility changes. -/
theorem assemblies_disjoint {n : Nat} {first second : List Nat} {a b : List (List Nat)}
    (u : first.Nodup) (v : second.Nodup)
    (ha : a.flatten ⊆ drawPool n first [])
    (hb : b.flatten ⊆ drawPool n second (occupied (drawPool n first []) a)) :
    ∀ x ∈ b.flatten, x ∉ a.flatten := by
  intro x hx hx'
  have seated := (distinct_union n first [] a u ha).2.2.1 x
  obtain ⟨_, _, mem, excluded⟩ := distinct_union n second _ b v hb
  exact (excluded x ((mem x).mpr hx)).2 (seated.mpr hx')

/-- A later generation spends only the unoccupied places. Previously seated
accounts remain charged even if ineligible at the next request. The fresh ranking
is taken after previous-assembly exclusions and the current eligibility check. -/
def extend (people : Nat) (seated ranked : List Nat) : List Nat :=
  seated ++ (candidates ranked seated).take (people - seated.length)

theorem redraw_preserves_cap {people : Nat} {seated ranked : List Nat}
    (bound : seated.length ≤ people) (old : seated.Nodup) (fresh : ranked.Nodup) :
    (extend people seated ranked).Nodup ∧
    (extend people seated ranked).length ≤ people ∧
    seated ⊆ extend people seated ranked := by
  unfold extend
  refine ⟨List.nodup_append.mpr ⟨old, ?_, ?_⟩, ?_, ?_⟩
  · exact (List.take_sublist ..).nodup (List.filter_sublist.nodup fresh)
  · intro a ha b hb eq
    have h : b ∈ ranked ∧ b ∉ seated := by
      simpa [candidates] using List.mem_of_mem_take hb
    exact h.2 (eq ▸ ha)
  · rw [List.length_append, List.length_take]
    omega
  · intro a ha
    exact List.mem_append_left _ ha

/-- The draw can invite previously seated members only if still eligible.
Lost eligibility frees no place. Order is immaterial to membership. -/
def invitations (people : Nat) (seated ranked : List Nat) :=
  seated.filter ranked.contains ++ (candidates ranked seated).take (people - seated.length)

/-- Inductive step for arbitrary failed elections and replacements. The next
charged set consists of exactly the old members and distinct new seat holders,
stays within the fitted limit, and still excludes the other assembly. -/
theorem redraw_union {people : Nat} {seated ranked prior : List Nat} {bodies : List (List Nat)}
    (bound : seated.length ≤ people) (old : seated.Nodup) (fresh : ranked.Nodup)
    (disjoint : ∀ a ∈ seated, a ∉ prior) (eligible : ∀ a ∈ ranked, a ∉ prior)
    (placed : bodies.flatten ⊆ invitations people seated ranked) :
    let charged := occupied (extend people seated ranked) (seated :: bodies)
    charged.Nodup ∧ charged.length ≤ people ∧
    (∀ a, a ∈ charged ↔ a ∈ seated ∨ a ∈ bodies.flatten) ∧
    (∀ a ∈ charged, a ∉ prior) ∧ bodies.flatten ⊆ ranked := by
  obtain ⟨unique, fits, kept⟩ := redraw_preserves_cap bound old fresh
  have invited (a : Nat) (h : a ∈ bodies.flatten) :
      a ∈ extend people seated ranked ∧ a ∈ ranked := by
    rcases List.mem_append.mp (placed h) with left | right
    · obtain ⟨before, now⟩ := List.mem_filter.mp left
      exact ⟨kept before, List.contains_iff_mem.mp now⟩
    · exact ⟨List.mem_append_right _ right, (List.mem_filter.mp (List.mem_of_mem_take right)).1⟩
  have mem (a : Nat) :
      a ∈ occupied (extend people seated ranked) (seated :: bodies) ↔
        a ∈ seated ∨ a ∈ bodies.flatten := by
    simp only [occupied, List.mem_filter, List.contains_iff_mem, List.flatten_cons, List.mem_append]
    exact ⟨And.right, fun h => ⟨h.elim (@kept a) (fun ha => (invited a ha).1), h⟩⟩
  refine ⟨List.filter_sublist.nodup unique, Nat.le_trans (List.length_filter_le ..) fits,
    mem, ?_, fun {a} ha => (invited a ha).2⟩
  intro a ha
  exact ((mem a).mp ha).elim (disjoint a) (fun h => eligible a (invited a h).2)

private theorem partition_length (xs prior : List Nat) :
    (candidates xs prior).length + (xs.filter prior.contains).length = xs.length := by
  unfold candidates
  induction xs with
  | nil => simp
  | cons x xs ih =>
    by_cases h : x ∈ prior <;> simp [h] at * <;> omega

/-- With stable eligibility even full participation in the first assembly
leaves at least two whole pools. No one has to decline to make room. -/
theorem capacity_after_first (ranked seated : List Nat) (unique : ranked.Nodup)
    (bound : seated.length ≤ pool ranked.length) :
    2 * pool ranked.length ≤ (candidates ranked seated).length ∧
      (drawPool ranked.length ranked seated).length = pool ranked.length := by
  have kept : ranked.filter seated.contains ⊆ seated := by
    intro x h
    exact List.contains_iff_mem.mp (List.mem_filter.mp h).2
  have lost := count_subset (List.filter_sublist.nodup unique) kept
  have total := partition_length ranked seated
  simp only [drawPool, List.length_take, pool] at *
  omega

/-! ## Frozen roll and historical coverage -/

/-- The original cut uses the first draw's registration record and current bond.
A later re-registration cannot rewrite this historical input. -/
def freeze (registry excluded : List Nat) (joined bond : Nat → Nat)
    (reviewHeight minimum : Nat) : List Nat :=
  registry.filter fun a =>
    decide (joined a < reviewHeight ∧ minimum ≤ bond a ∧ a ∉ excluded)

/-- Current eligibility is evaluated against this stage's bond threshold.
Use the same conflict exclusions before counting either side of coverage. -/
def eligible (registry excluded : List Nat) (bond : Nat → Nat) (minimum : Nat) :=
  registry.filter fun a => decide (minimum ≤ bond a ∧ a ∉ excluded)

def intersection (roll current : List Nat) := roll.filter current.contains

theorem invitation_iff (a : Nat) (first now exclusions : List Nat)
    (registered oldBond bond : Nat → Nat) (review initial minimum : Nat) :
    a ∈ intersection (freeze first exclusions registered oldBond review initial)
        (eligible now exclusions bond minimum) ↔
      a ∈ first ∧ registered a < review ∧ initial ≤ oldBond a ∧ a ∉ exclusions ∧
      a ∈ now ∧ minimum ≤ bond a := by
  simp [intersection, freeze, eligible]
  grind

theorem two_thirds (n : Nat) : n - pool n = quorum n := by
  unfold pool quorum
  omega

/-- The retained count belongs to this request height. An absent count gives
no evidence and the current register is never used as a substitute at replay. -/
def coverage (roll overlap : Nat) (current : Option Nat) : Bool :=
  match current with
  | none => false
  | some count =>
    decide (24 ≤ roll ∧ roll ≤ 1000 ∧ overlap ≤ roll ∧ overlap ≤ count ∧
      quorum roll ≤ overlap ∧ 2 * count ≤ 3 * overlap)

theorem coverage_exact {n k : Nat} {saved : Option Nat} :
    coverage n k saved ↔ ∃ c, saved = some c ∧ 0 < c ∧ 24 ≤ n ∧ n ≤ 1000 ∧
      k ≤ n ∧ k ≤ c ∧ 2 * n ≤ 3 * k ∧ 2 * c ≤ 3 * k := by
  cases saved with
  | none => simp [coverage]
  | some c => simp [coverage, quorum_le_iff]; omega

/-- The first generation of citizen assent is the only one carrying
the historical count. Other stages and retries must omit it. -/
def generationValid (citizen : Bool) (index n k : Nat) (count : Option Nat) : Bool :=
  if citizen && index == 0 then coverage n k count else count.isNone

theorem retained_count {citizen : Bool} {index n k : Nat} {count : Option Nat}
    (ok : generationValid citizen index n k count) :
    count.isSome = true ↔ citizen = true ∧ index = 0 := by
  unfold generationValid at ok
  cases count <;> split at ok <;> simp_all [coverage]

/-- Comparing raw roll sizes misses turnover. All guards use actual overlap. -/
theorem coverage_boundaries :
    coverage 100 80 (some 150) = false ∧ coverage 100 100 (some 150) = true ∧
    coverage 100 100 (some 151) = false ∧ coverage 100 66 (some 66) = false ∧
    coverage 100 67 (some 67) = true ∧ coverage 100 67 none = false ∧
    coverage 23 23 (some 23) = false ∧ coverage 1001 1001 (some 1001) = false := by decide

/-- At the live cut the register provides both the intersection and the current
population. The retained count alone cannot prove the snapshot's provenance. -/
theorem live_coverage (roll current : List Nat) (unique : roll.Nodup) :
    let k := (intersection roll current).length
    coverage roll.length k (some current.length) ↔
      24 ≤ roll.length ∧ roll.length ≤ 1000 ∧
      2 * roll.length ≤ 3 * k ∧ 2 * current.length ≤ 3 * k := by
  have inside : intersection roll current ⊆ current := by
    intro a ha
    exact List.contains_iff_mem.mp (List.mem_filter.mp ha).2
  have right : (intersection roll current).length ≤ current.length :=
    count_subset (List.filter_sublist.nodup unique) inside
  have left : (intersection roll current).length ≤ roll.length := List.length_filter_le ..
  simp only [coverage, decide_eq_true_eq, quorum_le_iff]
  omega

/-- The same snapshot could have come from two populations with opposite
coverage results. A replay needs the authenticated contemporaneous count. -/
theorem missing_population (n k : Nat) :
    coverage n k none = false ∧
    coverage 100 80 (some 120) ≠ coverage 100 80 (some 121) := by
  exact ⟨rfl, by decide⟩

/-! ## Whole-roll assent and stage outcomes -/

inductive Verdict where
  | advance | confirm | ended | retry | invalid
  deriving DecidableEq, Repr

/-- The accepted corpus is bounded by the actual seal. Only the denominator
for turnout changes. A narrow citizen yes ends the round without confirmation. -/
def wellFormed (n : Nat) (t : Tally) : Bool :=
  decide (24 ≤ n ∧ n ≤ 1000 ∧ t.seats ≤ n) && validTally .policy t

def assent (n : Nat) (t : Tally) : Verdict :=
  if !wellFormed n t then .invalid
  else if t.turnout < quorum n then .retry
  else if t.nay < t.aye ∧ narrowMargin t = false then .advance
  else .ended

theorem retry_iff_short {n : Nat} {t : Tally} (ok : wellFormed n t) :
    assent n t = .retry ↔ 3 * t.turnout < 2 * n := by
  simp only [assent, ok, Bool.not_true, Bool.false_eq_true, if_false]
  have q := quorum_le_iff n t.turnout
  grind

theorem full_roll_pass {n : Nat} {t : Tally} (ok : wellFormed n t) :
    assent n t = .advance ↔
      decideBallot .policy false { t with seats := n } = some (.approved, false) := by
  rw [approval_iff]
  unfold assent
  rw [ok]
  simp [wellFormed, validTally] at ok
  simp [ApprovalRule, Tally.turnout, quorum, narrowMargin] at *
  split <;> simp_all <;> omega

/-- Undercoverage, including a quorate sealed-body loss, cannot become a
terminal rejection. A quorate citizen rejection or narrow yes cannot retry. -/
theorem citizen_final {n : Nat} {t : Tally} (ok : wellFormed n t) :
    assent n t = .ended ↔
      2 * n ≤ 3 * t.turnout ∧ (t.aye ≤ t.nay ∨ narrowMargin t = true) := by
  have q := quorum_le_iff n t.turnout
  simp only [assent, ok, Bool.not_true, Bool.false_eq_true, if_false]
  grind

/-- Turnout among the seated can only become harder to satisfy when the
whole roll supplies the denominator. Abstentions count with both choices. -/
theorem passing_lower_bounds {n : Nat} {t : Tally} (ok : wellFormed n t)
    (passed : assent n t = .advance) :
    3 ≤ t.turnout ∧ 2 * n ≤ 3 * t.turnout ∧
    decideBallot .policy false t = some (.approved, false) := by
  have large := (approval_iff ..).mp ((full_roll_pass ok).mp passed)
  rw [approval_iff]
  simp [ApprovalRule, Tally.turnout, narrowMargin, wellFormed, validTally] at *
  omega

/-- The implementation retains the ordinary sealed-jury verdict, then checks
the accepted count against the frozen target. These two checks are equivalent
to a non-narrow approval at the full roll size, for a valid sealed tally. -/
theorem sealed_plus_roll {n : Nat} {t : Tally} (ok : wellFormed n t) :
    assent n t = .advance ↔
      decideBallot .policy false t = some (.approved, false) ∧ n - pool n ≤ t.turnout := by
  rw [two_thirds, quorum_le_iff]
  constructor
  · intro passed
    exact ⟨(passing_lower_bounds ok passed).2.2, (passing_lower_bounds ok passed).2.1⟩
  · rw [full_roll_pass ok, approval_iff, approval_iff]
    simp [ApprovalRule, Tally.turnout, narrowMargin, wellFormed, validTally] at *
    omega

theorem citizen_no_confirmation (n : Nat) (t : Tally) : assent n t ≠ .confirm := by
  grind [assent]

/-- Two independent two-thirds checks imply a four-ninths turnout floor
relative to the population at the first assent request, including entrants. -/
theorem turnout_vs_current {n k c : Nat} {t : Tally}
    (represented : coverage n k (some c)) (ok : wellFormed n t)
    (passed : assent n t = .advance) : 4 * c ≤ 9 * t.turnout := by
  obtain ⟨_, eq, _, _, _, _, _, _, _⟩ := coverage_exact.mp represented
  cases eq
  have turnout := (passing_lower_bounds ok passed).2.1
  omega

theorem turnout_examples :
    decideBallot .policy false ⟨67,22,23,0⟩ = some (.rejected, false) ∧
    assent 100 ⟨67,22,23,0⟩ = .retry ∧
    assent 100 ⟨67,33,34,0⟩ = .ended ∧
    assent 100 ⟨67,34,33,0⟩ = .ended ∧
    assent 100 ⟨67,11,9,47⟩ = .advance ∧
    assent 100 ⟨67,11,9,48⟩ = .invalid := by decide

/-- The procedure supplies either a validated body decision or an authenticated
reason for stopping before such a decision. A failed execution after approval
is distinct from a rejected ballot. No such reason can be inferred solely from
the absence of a certificate. -/
inductive Close where
  | assembly (confirmationBody : Bool) (result : Outcome) (narrow : Bool)
  | citizen (n : Nat) (tally : Tally)
  | superseded | missingFinding | noSeats | noConfirmationCapacity | missedRequest | executionFailed
  deriving DecidableEq, Repr

def classify : Close → Verdict
  | .assembly _ .rejected _ | .superseded => .ended
  | .assembly false .approved true => .confirm
  | .assembly _ .approved _ => .advance
  | .citizen n t => assent n t
  | .assembly _ .noQuorum _ | .missingFinding | .noSeats
  | .noConfirmationCapacity | .missedRequest | .executionFailed => .retry

/-- Among certified results only a missing quorum allows a new stage attempt.
A missing body, draw or request can also permit one, subject to other limits. -/
theorem retry_classification (reason : Close) :
    classify reason = .retry ↔
      match reason with
      | .assembly _ r _ => r = .noQuorum
      | .citizen n t => wellFormed n t = true ∧ 3 * t.turnout < 2 * n
      | .superseded => False
      | _ => True := by
  cases reason with
  | assembly c r narrow => cases c <;> cases r <;> cases narrow <;> decide
  | citizen n t =>
    by_cases ok : wellFormed n t
    · simp [classify, ok, retry_iff_short ok]
    · simp [classify, assent, ok]
  | _ => decide

/-- History for this exact motion, round and stage. A subsequent missing
request or other nondecision cannot reopen an earlier terminal decision. -/
def retryable (history : List Close) : Bool :=
  !history.isEmpty && history.all fun event => decide (classify event = .retry)

theorem no_retry {prior : List Close} {event : Close} (final : classify event = .ended)
    (later : List Close) : retryable (prior ++ event :: later) = false := by
  simp [retryable, final]

/-! ## Committed deadlines and shared capacity -/

section Clock
-- All proofs are parametric in the duration of a day. Production uses 86,400,000 ms.
variable (dayMs : Nat)

/-- Every citizen draw, including each retry, has its own invitation clock. -/
def acceptingSeats (draw now : Nat) : Bool :=
  decide (draw ≤ now ∧ now < draw + 7 * dayMs)

/-- The window's scheduled close controls, even when the block processing it is late. -/
def withinMotion (firstOpening stageOpening scheduledClose : Nat) : Bool :=
  decide (firstOpening ≤ stageOpening ∧ stageOpening ≤ scheduledClose ∧
    scheduledClose ≤ firstOpening + 90 * dayMs)

theorem invitation_boundaries (draw : Nat) (positive : 0 < dayMs) :
    acceptingSeats dayMs draw draw = true ∧
    acceptingSeats dayMs draw (draw + 7 * dayMs - 1) = true ∧
    acceptingSeats dayMs draw (draw + 7 * dayMs) = false := by
  simp only [acceptingSeats, decide_eq_true_eq, decide_eq_false_iff_not]
  omega

theorem anchored_retry {first stage draw closeTime : Nat}
    (ok : withinMotion dayMs first stage closeTime)
    (fullWindow : draw + 7 * dayMs ≤ closeTime) :
    stage ≤ first + 90 * dayMs ∧ draw ≤ first + 83 * dayMs := by
  simp only [withinMotion, decide_eq_true_eq] at ok
  omega

/-- Four timestamps in the current stage. A missing historical event contributes
zero. A prospective request never resets any of these timestamps. -/
structure WaitStart where
  reviewEnd : Nat
  bodyCurrent : Nat
  failedClose : Nat
  capacityEvidence : Nat

def start (w : WaitStart) :=
  max (max w.reviewEnd w.bodyCurrent) (max w.failedClose w.capacityEvidence)

inductive Phase where
  | requestDue | pulse | invitations | deliberation | voting | exhaustion | execution
  deriving DecidableEq, Repr

def deadline (economic : Bool) (phase : Phase) (w : WaitStart) : Option Nat :=
  if economic && phase == .requestDue then some (start w + 7 * dayMs) else none

def expired (economic : Bool) (phase : Phase) (w : WaitStart) (now : Nat) : Bool :=
  (deadline dayMs economic phase w).any fun d => decide (d ≤ now)

def onTime (w : WaitStart) (now : Nat) :=
  decide (start w ≤ now ∧ now < start w + 7 * dayMs)

theorem expires_exactly (economic : Bool) (phase : Phase) (w : WaitStart) (now : Nat) :
    expired dayMs economic phase w now ↔
      economic = true ∧ phase = .requestDue ∧
      w.reviewEnd + 7 * dayMs ≤ now ∧ w.bodyCurrent + 7 * dayMs ≤ now ∧
      w.failedClose + 7 * dayMs ≤ now ∧ w.capacityEvidence + 7 * dayMs ≤ now := by
  cases economic <;> cases phase <;> simp [expired, deadline, start] <;> omega

/-- From the first eligible block on, the same clocks admit exactly one of
a timely request or expiry. Delaying expiry processing cannot admit a late request. -/
theorem timeout_partition {w : WaitStart} {now : Nat} (ready : start w ≤ now) :
    onTime dayMs w now ↔ expired dayMs true .requestDue w now = false := by
  simp [onTime, expired, deadline, ready]

theorem late_block (w : WaitStart) (delay : Nat) :
    expired dayMs true .requestDue w (start w + 7 * dayMs + delay) = true ∧
    onTime dayMs w (start w + 7 * dayMs + delay) = false := by
  simp [onTime, expired, deadline] <;> omega

/-- The authenticated history includes every stage and retry of this exact
motion and round. In particular it includes the last citizen attempt. -/
def latest (first : Nat) : List Nat → Nat
  | [] => first
  | h :: tail => max h (latest first tail)

theorem latest_bound {first opening : Nat} {rest : List Nat}
    (recorded : opening ∈ first :: rest) : opening ≤ latest first rest := by
  induction rest with
  | nil => simpa [latest] using Nat.le_of_eq (List.mem_singleton.mp recorded)
  | cons h tail ih =>
    simp only [List.mem_cons] at recorded
    rw [latest]
    by_cases head : opening = h
    · exact head ▸ Nat.le_max_left ..
    · have earlier := ih (by simp only [List.mem_cons]; grind)
      exact Nat.le_trans earlier (Nat.le_max_right ..)

/-- New rounds use the last opening across all stages. Voting windows
within a round keep the original first assembly clock. -/
def nextRound (previous requested first : Nat) (rest : List Nat) (now : Nat) (active : Bool) : Bool :=
  !active && decide (requested = previous + 1 ∧ latest first rest + 90 * dayMs ≤ now)

theorem separated_rounds {previous requested first now : Nat} {rest : List Nat} {active : Bool}
    (opened : nextRound dayMs previous requested first rest now active) :
    active = false ∧ requested = previous + 1 ∧
      ∀ prior ∈ first :: rest, prior + 90 * dayMs ≤ now := by
  simp only [nextRound, Bool.and_eq_true, Bool.not_eq_true', decide_eq_true_eq] at opened
  refine ⟨opened.1, opened.2.1, ?_⟩
  intro prior h
  have anchor := latest_bound h
  omega

/-- A first-assembly retry and the next round cannot both open. Each retry
must be strictly before the boundary measured from its predecessor, and it
becomes the new reference point. Later stages instead use withinMotion. -/
def firstRetry (before now : Nat) (history : List Close) : Bool :=
  retryable history && decide (before ≤ now ∧ now < before + 90 * dayMs)

theorem no_simultaneous_opening {previous requested first now before : Nat}
    {rest : List Nat} {active : Bool} {history : List Close}
    (recorded : before ∈ first :: rest)
    (opened : nextRound dayMs previous requested first rest now active) :
    firstRetry dayMs before now history = false := by
  have due := (separated_rounds dayMs opened).2.2 before recorded
  simp [firstRetry, Nat.not_lt.mpr due]

theorem cross_stage_example :
    nextRound 1 0 1 0 [40,80] 90 false = false ∧
    nextRound 1 0 1 0 [40,80] 170 false = true ∧
    nextRound 1 0 1 0 [40,80] 170 true = false := by decide

end Clock

/-- The reservation constrains only new economic starts. A verified
continuation can take the last slot. Other proposal kinds retain their rules. -/
def hasSlot (capacity used : Nat) (continuation : Bool) : Bool :=
  decide (used < if continuation then capacity else max 1 (capacity - 1))

theorem last_slot {capacity used : Nat} (k : 1 < capacity)
    (last : used + 1 = capacity) :
    hasSlot capacity used false = false ∧ hasSlot capacity used true = true := by
  simp only [hasSlot, Bool.false_eq_true, if_false, if_true, decide_eq_true_eq,
    decide_eq_false_iff_not]
  omega

theorem capacity_one : hasSlot 1 0 false = true ∧ hasSlot 1 1 true = false := by decide

end ParliamentUpgrade.EconomicRoll
