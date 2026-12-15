import ParliamentUpgrade.ActivationRust

/-! Necessary and sufficient conditions for a due row to stage its activation
event, updated record and definition overlay at block start. -/

-- Rust: crates/iroha_core/src/runtime/change_set.rs::pub fn activate_due(
-- Rust: crates/iroha_data_model/src/runtime/lifecycle.rs::fn apply_with_identities(

namespace ParliamentUpgrade.ActivationRust
open Iroha.Isi.Runtime.ChangeSets
open Upgrade (Block Store Definitions Publications)

/-- The incoming list is in strict identity order and has no key in the current World.
The lower bound is the identity of the previous descriptor, if any. -/
private theorem publications_iff (defs : Definitions) (prev : Option Nat) (xs : Publications) :
    Upgrade.checkPublications defs prev xs = true ↔
    (∀ p ∈ prev, ∀ x ∈ xs, p < x.1) ∧ xs.Pairwise (fun a b => a.1 < b.1) ∧
      ∀ x ∈ xs, defs x.1 = none := by
  induction xs generalizing prev with
  | nil => simp [Upgrade.checkPublications]
  | cons head tail ih =>
    rcases head with ⟨k, val⟩
    simp only [Upgrade.checkPublications, Bool.and_eq_true, Option.isNone_iff_eq_none,
      Option.all_eq_true, decide_eq_true_eq, ih, Option.mem_some_iff, forall_eq',
      List.pairwise_cons, List.mem_cons, forall_eq_or_imp]
    constructor
    · rintro ⟨⟨smaller, fresh⟩, later, sorted, free⟩
      exact ⟨fun p hp => ⟨smaller p hp, fun x hx => Nat.lt_trans (smaller p hp) (later x hx)⟩,
        ⟨later, sorted⟩, fresh, free⟩
    · rintro ⟨lower, ⟨later, sorted⟩, fresh, free⟩
      exact ⟨⟨fun p hp => (lower p hp).1, fresh⟩, later, sorted, free⟩

/-- Storage, transition and release conditions at this point in the ordered worklist.
Each activated row requires local release support even when another row
replaces its selection before the end of the block. -/
structure Installable (cs : ChangeSet) (s : Store) (x : Observations) : Prop where
  predecessor : s.selection = cs.predecessor
  predecessorEncodes : x.predecessorEncodes = true
  encodedDescriptors : ∀ item ∈ x.descriptors, item.1.isSome = true
  ordered : (publications x.descriptors).Pairwise (fun a b => a.1 < b.1)
  fresh : ∀ item ∈ publications x.descriptors, s.definitions item.1 = none
  successor : x.resolved = some cs.successor
  capacity : x.capacity = true
  transitions : x.transitions = true
  migration : x.migration = true
  sccpVerifiers : x.sccpVerifiers = true
  obligations : x.stranded = none
  release : x.support = .supported ∧ nativePass x.native = true
  installers : x.installs = true

/-- Authorization supplies a height inside the support window, the frozen notice and a
counted signature for each member of the block's current committee. -/
structure RowReady (b : Block) (id : Nat) (r : Record) (s : Store) (x : Observations) : Prop
    extends Installable r.changeSet s x where
  authority : Upgrade.Authorization b id r

theorem row_ready_of {b id r s x} (authority : Upgrade.Authorization b id r)
    (install : Installable r.changeSet s x) : RowReady b id r s x := ⟨install, authority⟩

/-- Complete observable result of a successful per-row activation. -/
def activatedRow (b : Block) (id : Nat) (r : Record) (s : Store) (x : Observations) : RowResult :=
  ⟨.activated, {r with status := .activated b.height},
   ⟨r.changeSet.successor, Upgrade.publish s.definitions (publications x.descriptors)⟩,
   some (.activated, id, b.height, some r.changeSet.successor)⟩

private theorem release_iff (x : Observations) :
    releaseCheck x = some true ↔ x.support = .supported ∧ nativePass x.native = true := by
  cases h : x.support <;> simp [releaseCheck, h]

private theorem readiness_iff (b : Block) (id : Nat) (r : Record) (s : Store) (x : Observations) :
    RowReady b id r s x ↔ Upgrade.Activation b id r s (checks x) ∧ x.installs = true := by
  have descriptors := publications_iff s.definitions none (publications x.descriptors)
  simp only [Option.not_mem_none, false_implies, implies_true, true_and] at descriptors
  constructor
  · intro h
    refine ⟨⟨h.authority, h.predecessorEncodes, h.predecessor, descriptors.mpr ⟨h.ordered, h.fresh⟩,
      h.successor, ?_, ?_, (release_iff x).mpr h.release⟩, h.installers⟩
    · simp [checks, encoded, List.all_eq_true.mpr h.encodedDescriptors,
        h.capacity, h.transitions, h.migration, h.sccpVerifiers]
    · simp [checks, h.obligations]
  · rintro ⟨a, installs⟩
    have ok := a.supported
    simp only [checks, encoded, Bool.and_eq_true, List.all_eq_true] at ok
    obtain ⟨⟨⟨⟨enc, cap⟩, tr⟩, mig⟩, verifiers⟩ := ok
    obtain ⟨sort, fresh⟩ := descriptors.mp a.fresh
    exact row_ready_of a.authority ⟨a.predecessor, a.known, enc, sort, fresh, a.successor, cap, tr, mig,
      verifiers,
      Option.isNone_iff_eq_none.mp (Option.isSome_eq_false_iff.mp a.obligations),
      (release_iff x).mp a.checked, installs⟩

/-- Sufficient readiness conditions construct the exact row, store and event returned
by the production dispatch. No successful activation appears among the premises. -/
theorem runRow_of_ready {b id r s x} (h : RowReady b id r s x) :
    runRow b id r s x = some (activatedRow b id r s x) := by
  obtain ⟨activation, installed⟩ := (readiness_iff ..).mp h
  have stage := Upgrade.activated_iff.mpr ⟨activation, rfl⟩
  rw [runRow_refines, stage]
  simp [observe, installed, activatedRow, checks, Upgrade.History.writeOutcome]

/-- Activation can occur exactly on these inputs, including success of the native
installers. Their refusal returns no staged result even after candidate validation. -/
theorem runRow_activates_iff {b id r s x} :
    (∃ row, runRow b id r s x = some row ∧ row.outcome = .activated) ↔ RowReady b id r s x := by
  constructor
  · rintro ⟨row, run, outcome⟩
    have stage := completed_row run
    rw [outcome] at stage
    apply (readiness_iff ..).mpr
    refine ⟨(Upgrade.activated_iff.mp stage).1, ?_⟩
    rw [runRow_refines, stage] at run
    cases installs : x.installs <;> simp_all [observe]
  · intro h
    exact ⟨_, runRow_of_ready h, rfl⟩

/-- The native lapse branch writes the terminal height and emits a lapse event
for the worklist key. Its selection and definition table are the incoming store. -/
def lapsedRow (b : Block) (id : Nat) (r : Record) (s : Store) : RowResult :=
  ⟨.lapsed, {r with status := .lapsed b.height}, s, some (.lapsed, id, b.height, none)⟩

/-- A due row that lacks notice or support may wait only with the matching
predecessor and at least one more height. Waiting creates neither write nor event. -/
theorem waiting_row_skips {b id r s x} (scheduled : r.status = .scheduled)
    (reached : r.changeSet.effective ≤ b.height)
    (denied : ready b.verify b.committee id b.height b.nowMs r = false)
    (later : hasLater r b.height = true)
    (known : x.predecessorEncodes = true) (pred : s.selection = r.changeSet.predecessor) :
    runRow b id r s x = some ⟨.skipped, r, s, none⟩ := by
  simp [runRow, runDue, due, scheduled, reached, denied, later, known, pred]

/-- For a due row with no earlier barrier, these are all the reasons and
all the conditions for an event-free wait. A different predecessor must lapse. -/
theorem waiting_row_iff {b id r s x} (scheduled : r.status = .scheduled)
    (reached : r.changeSet.effective ≤ b.height) :
    runRow b id r s x = some ⟨.skipped, r, s, none⟩ ↔
      ready b.verify b.committee id b.height b.nowMs r = false ∧
      hasLater r b.height = true ∧ x.predecessorEncodes = true ∧
      s.selection = r.changeSet.predecessor := by
  constructor
  · intro run
    have h : Upgrade.settleOne b id r s (checks x) = some (.skipped, s) := completed_row run
    have dueNow : (r.status != .scheduled || decide (b.height < r.changeSet.effective)) = false := by
      simp [scheduled, Nat.not_lt_of_ge reached]
    simp only [Upgrade.settleOne, dueNow, Bool.false_eq_true, if_false, checks_known] at h
    rw [ready_refines, later_refines]
    split at h
    · rename_i pending
      split at h
      · cases h
      · rename_i known
        split at h
        · rename_i pred
          simp only [Bool.and_eq_true, Bool.not_eq_true', Bool.not_eq_false, beq_iff_eq] at pending known pred
          exact ⟨pending.1, pending.2, known, pred⟩
        · cases h
    · split at h
      · cases result : (checks x).releaseChecks with
        | none => simp [result] at h
        | some flag => cases flag <;> simp [result] at h
      · cases h
  · rintro ⟨denied, later, known, pred⟩
    exact waiting_row_skips scheduled reached denied later known pred

theorem predecessor_refusal {b id r s x} (selected : due r b.height = true)
    (denied : ready b.verify b.committee id b.height b.nowMs r = false)
    (later : hasLater r b.height = true) (refusal : x.predecessorEncodes = false) :
    runRow b id r s x = none := by
  simp [runRow, runDue, selected, denied, later, refusal]

theorem predecessor_mismatch {b id r s x} (selected : due r b.height = true)
    (denied : ready b.verify b.committee id b.height b.nowMs r = false)
    (later : hasLater r b.height = true)
    (known : x.predecessorEncodes = true) (pred : s.selection ≠ r.changeSet.predecessor) :
    runRow b id r s x = some (lapsedRow b id r s) := by
  simp [runRow, runDue, selected, denied, later, known, pred, lapsedRow]

/-- At the last height of its window (or later), a due row that fails authorization lapses
before candidate construction, the release lookup and the installers. Their observations
may therefore be arbitrary. -/
theorem unauthorized_due_lapses {b id r s x} (scheduled : r.status = .scheduled)
    (reached : r.changeSet.effective ≤ b.height)
    (last : ¬ u64SatAdd b.height 1 < supportWindowEnd r) (denied : ¬ Upgrade.Authorization b id r) :
    runRow b id r s x = some (lapsedRow b id r s) := by
  cases hr : ready b.verify b.committee id b.height b.nowMs r with
  | true => exact (denied (ready_authorized.mp hr)).elim
  | false => simp [runRow, runDue, due, hasLater, scheduled, reached, last, hr, filterRelease, lapsedRow]

private theorem unsupported {b : Block} {id : Nat} {r : Record} {v : Nat} (member : v ∈ b.committee)
    (missing : ∀ a ∈ r.attestations, ¬ Upgrade.Counted b.verify v id b.height a) :
    committeeSupports b.verify b.committee r.attestations id b.height = false := by
  cases h : committeeSupports b.verify b.committee r.attestations id b.height
  · rfl
  · rw [support_refines] at h
    obtain ⟨a, stored, counted⟩ := Upgrade.support_iff.mp h v member
    exact (missing a stored counted).elim

/-- At the last height of the window one missing current validator suffices for a lapse,
regardless of other signatures. -/
theorem missing_validator_lapses {b id r s x v} (scheduled : r.status = .scheduled)
    (reached : r.changeSet.effective ≤ b.height) (last : ¬ u64SatAdd b.height 1 < supportWindowEnd r)
    (member : v ∈ b.committee)
    (missing : ∀ a ∈ r.attestations, ¬ Upgrade.Counted b.verify v id b.height a) :
    runRow b id r s x = some (lapsedRow b id r s) := by
  apply unauthorized_due_lapses scheduled reached last
  intro auth
  obtain ⟨a, stored, counted⟩ := auth.allValidators v member
  exact missing a stored counted

/-- Before the last height of the window one missing current validator makes the row
wait: no write and no event. -/
theorem missing_validator_waits {b id r s x v} (scheduled : r.status = .scheduled)
    (reached : r.changeSet.effective ≤ b.height) (early : u64SatAdd b.height 1 < supportWindowEnd r)
    (known : x.predecessorEncodes = true) (pred : s.selection = r.changeSet.predecessor)
    (member : v ∈ b.committee)
    (missing : ∀ a ∈ r.attestations, ¬ Upgrade.Counted b.verify v id b.height a) :
    runRow b id r s x = some ⟨.skipped, r, s, none⟩ := by
  apply waiting_row_skips scheduled reached _ (by simp [hasLater, early]) known pred
  simp [ready, unsupported (r := r) member missing]

/-- At the last height of the window either unelapsed interval of the frozen notice
suffices for a due row to lapse, including when the other interval has elapsed. -/
theorem unelapsed_notice_lapses {b id r s x} (scheduled : r.status = .scheduled)
    (reached : r.changeSet.effective ≤ b.height) (last : ¬ u64SatAdd b.height 1 < supportWindowEnd r)
    (early : b.nowMs < Iroha.Isi.Runtime.satAdd r.proposedMs r.notice.ms ∨
      b.nowMs < Iroha.Isi.Runtime.satAdd r.approvedMs r.notice.cushion) :
    runRow b id r s x = some (lapsedRow b id r s) := by
  apply unauthorized_due_lapses scheduled reached last
  intro auth
  exact early.elim (Nat.not_lt_of_ge auth.proposalNotice) (Nat.not_lt_of_ge auth.approvalNotice)

end ParliamentUpgrade.ActivationRust
