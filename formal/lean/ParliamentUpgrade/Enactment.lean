import Iroha.Isi.Runtime.ChangeSets

/-! The runtime enactment item (G3), projected onto one stored certified attempt and its
action's change-set row. The pass supplies the authenticated attempt and current selection.
Only the result owner publishes a prepared effect. -/

-- Rust: crates/iroha_core/src/governance/parliament_anonymous.rs::fn certificate_for_execution(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous.rs::fn execution_is_due(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous.rs::fn head_supersedes(
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/governance_certificate.rs::pub fn enact_at_ms(
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/purpose.rs::fn require_production_with(
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/purpose.rs::fn validate_with(
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/purpose.rs::pub fn is_recognized(
-- Rust: crates/iroha_core/src/runtime/catalog/parliament_runtime_enactment.rs::pub(crate) fn selected_in(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/world_pass/runtime_upgrade.rs::pub(super) fn apply(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/world_pass/runtime_upgrade.rs::fn with_prepared<
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/world_pass/runtime_upgrade.rs::fn produce(
-- Rust: crates/iroha_core/src/runtime/change_set/anonymous.rs::pub(crate) fn expected_head(
-- Rust: crates/iroha_core/src/runtime/change_set/anonymous.rs::pub(crate) fn require_global(
-- Rust: crates/iroha_core/src/runtime/change_set/anonymous.rs::fn admit(
-- Rust: crates/iroha_core/src/runtime/change_set/anonymous.rs::pub(crate) fn enact(
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/runtime_enactment.rs::pub fn admit(

namespace ParliamentUpgrade.Enactment

open Iroha.Isi.Runtime (u64Max satAdd)
open Iroha.Isi.Runtime.ChangeSets (ChangeSet Record Notice)

structure Anchor where
  height : Nat
  position : Nat
  time : Nat
  deriving DecidableEq

/-- The same block has one governance time. The checked addition must fit a u64. -/
def due (closed atPass : Anchor) (delay : Nat) : Bool :=
  decide (closed.time + delay ≤ u64Max ∧ closed.time + delay ≤ atPass.time ∧
    (closed.height < atPass.height ∨
      (closed.height = atPass.height ∧ closed.time = atPass.time ∧ closed.position < atPass.position)))

inductive Purpose where
  | candidate
  | qualified (digest : Nat)
  | bootstrap (authorization plan : Nat)
  deriving DecidableEq

inductive Action where
  | schedule (change : ChangeSet) (proposedMs : Nat) (notice : Notice)
  | cancel (changeId : Nat)
  deriving DecidableEq

def Action.target : Action → Nat
  | .schedule change .. => change.id
  | .cancel id => id

/-- Stored for a certified runtime attempt. Identities abstract canonical content hashes. -/
structure Certificate where
  attempt : Nat
  purpose : Purpose
  closed : Anchor
  delay : Nat
  action : Action
  /-- Head of this action's subject at attempt creation. A present head is version 1. -/
  expected : Option Nat

inductive Verdict | enacted | superseded | failed deriving DecidableEq

structure Receipt where
  attempt : Nat
  atPass : Anchor
  verdict : Verdict
  deriving DecidableEq

/-- Rows are scoped to the certificate's attempt ID and the subject of its stored action.
A missing terminal status here represents an attempt carrying the certified input. -/
structure Rows where
  record : Option Record
  terminal : Option Verdict
  receipt : Option Receipt

inductive Admission | accept | reject | defer deriving DecidableEq

structure Context where
  requestedAttempt : Nat
  atPass : Anchor
  network : Nat
  global : Bool
  qualification : Option Nat
  /-- Authorization pinned to this particular deployment, from its verified receipt. -/
  ownerAuthorization : Nat
  /-- Recognized by the header parser, never sufficient for the active deployment. -/
  otherOwnerAuthorization : Nat
  /-- The rule of a later network, recognized by the header parser in the same way. -/
  operatorAuthorization : Nat
  activeBootstrap : Option Nat
  /-- The exact selected result owner, including compiled service closure and table. -/
  selected : Bool
  /-- Canonical fingerprint of the subject's present row. A local codec refusal yields none. -/
  fingerprint : Record → Option Nat
  /-- Remaining schedule admission checks on the projected timeline, including native gates. -/
  supportWindow : ChangeSet → Nat
  admitSchedule : ChangeSet → Admission
  /-- Remaining storage admission, receipt encoding, custody capacity, ordering and allocation. -/
  admitReceipt : Receipt → Bool

def authorized (c : Context) : Purpose → Bool
  | .candidate => false
  | .qualified digest => c.qualification == some digest
  | .bootstrap authorization plan =>
    authorization == c.ownerAuthorization && plan != 0 && c.activeBootstrap == some plan

def observed (c : Context) : Option Record → Option (Option Nat)
  | none => some none
  | some r => do
    let hash ← c.fingerprint r
    guard (hash != 0)
    return some hash

def scheduled (a : Anchor) (cs : ChangeSet) (proposedMs : Nat) (notice : Notice) (width : Nat) : Record :=
  ⟨cs, .scheduled, proposedMs, a.height, a.time, notice, width, []⟩

/-- Semantic failure discards the effect child's writes. Local refusal leaves the item pending.
The cancel input is already looked up by the stored action's change-set ID. -/
def effect (c : Context) (action : Action) (row : Option Record) : Option (Verdict × Option Record) :=
  if !c.global then some (.failed, row) else
  match action with
  | .schedule cs proposed notice =>
    if cs.network = c.network ∧ cs.root = .universal ∧ satAdd c.atPass.height 1 ≤ cs.effective then
      match c.admitSchedule cs with
      | .defer => none
      | .reject => some (.failed, row)
      | .accept =>
        if row.isSome then some (.failed, row)
        else some (.enacted, some (scheduled c.atPass cs proposed notice (c.supportWindow cs)))
    else some (.failed, row)
  | .cancel _ => match row with
    | some r =>
      if r.status == .scheduled then some (.enacted, some { r with status := .cancelled c.atPass.height })
      else some (.failed, row)
    | none => some (.failed, row)

def eligible (c : Context) (cert : Certificate) (rows : Rows) : Bool :=
  c.requestedAttempt == cert.attempt && rows.terminal.isNone &&
    authorized c cert.purpose && due cert.closed c.atPass cert.delay && c.selected

def prepare (c : Context) (cert : Certificate) (rows : Rows) : Option (Verdict × Option Record) := do
  let head ← observed c rows.record
  if head = cert.expected then effect c cert.action rows.record else return (.superseded, rows.record)

/-- A returned world is the original child applied after admission of its complete receipt. -/
def publish (c : Context) (cert : Certificate) (rows : Rows) (v : Verdict) (record : Option Record) :
    Option Rows :=
  let receipt := ⟨cert.attempt, c.atPass, v⟩
  if rows.receipt = none ∧ c.atPass.height ≠ 0 ∧ c.admitReceipt receipt = true then
    some ⟨record, some v, some receipt⟩
  else none

def execute (c : Context) (cert : Certificate) (rows : Rows) : Option Rows :=
  if eligible c cert rows then do
    let (verdict, record) ← prepare c cert rows
    publish c cert rows verdict record
  else none

theorem committed_iff {c cert rows after} :
    execute c cert rows = some after ↔
      eligible c cert rows = true ∧ ∃ v r, prepare c cert rows = some (v, r) ∧
        rows.receipt = none ∧ c.atPass.height ≠ 0 ∧ c.admitReceipt ⟨cert.attempt, c.atPass, v⟩ = true ∧
        after = ⟨r, some v, some ⟨cert.attempt, c.atPass, v⟩⟩ := by
  cases el : eligible c cert rows with
  | false => simp [execute, el]
  | true =>
    simp only [execute, el, if_true, true_and]
    change ((prepare c cert rows).bind _ = some after) ↔ _
    rw [Option.bind_eq_some_iff]
    constructor
    · rintro ⟨⟨v, r⟩, hp, hx⟩
      dsimp only [publish] at hx
      split at hx
      · rename_i accept
        exact ⟨v, r, hp, accept.1, accept.2.1, accept.2.2, (Option.some.inj hx).symm⟩
      · cases hx
    · rintro ⟨v, r, hp, hr, hh, admit, rfl⟩
      exact ⟨⟨v, r⟩, hp, by simp [publish, hr, hh, admit]⟩

theorem candidate_no_execution {c cert rows} (h : cert.purpose = .candidate) :
    execute c cert rows = none := by simp [execute, eligible, h, authorized]

/-- Even with new pass inputs and successful resource admission, a committed attempt cannot rerun. -/
theorem no_replay {c cert rows after} (h : execute c cert rows = some after) (later : Context) :
    execute later cert after = none := by
  obtain ⟨_, _, _, _, _, _, _, rfl⟩ := committed_iff.mp h
  simp [execute, eligible]

theorem prepare_enacted {c cert rows r} (h : prepare c cert rows = some (.enacted, r)) :
    observed c rows.record = some cert.expected ∧ effect c cert.action rows.record = some (.enacted, r) := by
  unfold prepare at h
  cases hh : observed c rows.record with
  | none => simp [hh] at h
  | some head =>
    by_cases he : head = cert.expected
    · exact ⟨by simp [he], by simpa [hh, he] using h⟩
    · simp [hh, he] at h

theorem schedule_effect_iff {c cs proposed notice before after} :
    effect c (.schedule cs proposed notice) before = some (.enacted, after) ↔
      c.global = true ∧ cs.network = c.network ∧ cs.root = .universal ∧
      satAdd c.atPass.height 1 ≤ cs.effective ∧ c.admitSchedule cs = .accept ∧ before = none ∧
      after = some (scheduled c.atPass cs proposed notice (c.supportWindow cs)) := by
  by_cases good : cs.network = c.network ∧ cs.root = .universal ∧ satAdd c.atPass.height 1 ≤ cs.effective
  · obtain ⟨hn, hr, hh⟩ := good
    cases hg : c.global <;> cases ha : c.admitSchedule cs <;> cases before <;>
      simp [effect, hg, hn, hr, hh, ha] <;> exact eq_comm
  · cases hg : c.global <;> simp [effect, hg, good]
    intro hn hr hh
    exact (good ⟨hn, hr, hh⟩).elim

theorem cancel_effect_iff {c id before after} :
    effect c (.cancel id) before = some (.enacted, after) ↔
      c.global = true ∧ ∃ r, before = some r ∧ r.status = .scheduled ∧
        after = some { r with status := .cancelled c.atPass.height } := by
  cases hg : c.global <;> cases before <;> simp [effect, hg]
  split <;> rename_i h <;> simp_all <;> exact eq_comm

/-- Supersession or deterministic execution failure commits the receipt and preserves the
subject's exact row, including earlier attestations. -/
theorem other_outcomes_preserve {c cert rows v r}
    (h : prepare c cert rows = some (v, r)) (hv : v ≠ .enacted) : r = rows.record := by
  cases hh : observed c rows.record with
  | none => simp [prepare, hh] at h
  | some head =>
    by_cases he : head = cert.expected
    · simp [prepare, hh, he] at h
      unfold effect at h
      repeat' split at h
      all_goals simp_all
    · simp [prepare, hh, he] at h
      exact h.2.symm

end ParliamentUpgrade.Enactment
