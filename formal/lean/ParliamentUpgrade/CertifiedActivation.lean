import ParliamentUpgrade.BallotBinding
import ParliamentUpgrade.Upgrade

/-! From a frozen runtime proposal and its jury evidence through the G3 receipt,
subsequent signed attestations and the effective-height iteration. -/

-- Rust: crates/iroha_core/src/governance/parliament_anonymous.rs::fn build_certificate(
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/governance_certificate.rs::pub fn certifying_ballot(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/world_pass/runtime_upgrade.rs::fn with_prepared<
-- Rust: crates/iroha_core/src/runtime/change_set.rs::pub fn check_attestation(
-- Rust: crates/iroha_core/src/runtime/change_set.rs::pub fn record_attestation(
-- Rust: crates/iroha_core/src/runtime/change_set.rs::pub fn activate_due(

namespace ParliamentUpgrade

open Iroha.Isi.Runtime.ChangeSets
open Enactment (Rows)
open BallotBinding (AuthenticatedContext)
open Parliament (Evidence)

/-- Authenticated projection from one stored attempt. Its policy, proposal, purpose
and expected head are frozen together; hashes, decoding and restore validation supply
this binding. The certifying closure is derived from the actual deciding jury. -/
structure Proposal where
  attempt : Nat
  purpose : Enactment.Purpose
  emergency : Bool
  ballots : BallotBinding.Bodies
  delay : Nat
  action : Enactment.Action
  expected : Option Nat
  origin : BallotBinding.Origin

def Proposal.evidence (p : Proposal) : Evidence := p.ballots.evidence

def Proposal.certificate (p : Proposal) : Enactment.Certificate :=
  ⟨p.attempt, p.purpose,
   ⟨p.evidence.certifiedHeight, p.evidence.certifiedPosition, p.evidence.certifiedTime⟩,
   p.delay, p.action, p.expected⟩

/-- The check at certificate construction, followed by the later execution of that
stored certificate. Both operations use the same immutable proposal. -/
def enactCertified (p : Proposal) (c : AuthenticatedContext) (before : Rows) : Option Rows :=
  if BallotBinding.check c p.origin p.attempt p.action p.ballots &&
      Parliament.certificateOK p.emergency p.evidence then
    Enactment.execute c.toContext p.certificate before
  else none

/-- Every published verdict traces to the same stored proposal and both closing juries
when Confirmation was required. A hash equality is the precise cryptographic interface. -/
theorem certificate_checks {p c before after} (run : enactCertified p c before = some after) :
    BallotBinding.Verified c p.origin p.attempt p.action p.ballots ∧
    Parliament.certificateOK p.emergency p.evidence = true ∧
    Enactment.execute c.toContext p.certificate before = some after := by
  unfold enactCertified at run
  split at run
  · rename_i accepted
    obtain ⟨bound, ok⟩ := Bool.and_eq_true_iff.mp accepted
    exact ⟨BallotBinding.check_iff.mp bound, ok, run⟩
  · cases run

/-- A changed action whose canonical fingerprints differ from the ones voted on cannot
produce any verdict from those same ballots. This includes two different schedules and
the Schedule/Cancel pair. No assumption of hash injectivity is needed. -/
theorem changed_action_refused (p : Proposal) (c : AuthenticatedContext) (before : Rows)
    (replacement : Enactment.Action)
    (different : c.hashes.fingerprint p.origin.operator replacement p.origin.extra ≠ some p.origin.fingerprints) :
    enactCertified { p with action := replacement } c before = none := by
  cases run : enactCertified { p with action := replacement } c before with
  | none => rfl
  | some after => exact (different (certificate_checks run).1.original).elim

/-- Bind the validator evidence to the scheduled change across any finite sequence
of successful support submissions. At each step the real attestation guards use the
committee and row that were current when *that* statement was submitted. -/
inductive Recorded (r : Record) : List Attestation → Prop
  | empty : Recorded r []
  | attest {xs a} (prior : Recorded r xs) (crypto : Crypto) (state : State)
      (id : a.changeSet = r.changeSet.id)
      (row : state.records a.changeSet = some { r with attestations := xs })
      (checks : ∀ g ∈ attestGuards crypto a state, g.1 = true) :
      Recorded r (recordAtt a xs)

def BoundTo (a : Attestation) (change : ChangeSet) : Prop :=
  a.changeSet = change.id ∧ a.predecessor = change.predecessor ∧
    a.successor = change.successor ∧ a.network = change.network ∧ a.root = change.root

theorem recorded_binding {r xs} (h : Recorded r xs) : ∀ a ∈ xs, BoundTo a r.changeSet := by
  induction h with
  | empty => simp
  | @attest xs a prior crypto state id row checks ih =>
    obtain ⟨rec, lookup, support⟩ := attestGuards_ok.mp checks
    rw [row] at lookup
    cases lookup
    intro b member
    rcases List.mem_append.mp member with left | right
    · exact ih b (List.mem_filter.mp left).1
    · rcases List.mem_cons.mp right with eq | tail
      · subst b
        exact ⟨id, support.predecessor, support.successor, support.network, support.root⟩
      · exact ih b (List.mem_filter.mp tail).1

/-- The scheduled row is created by an enacted receipt for the precise stored action.
Neither a failed nor a superseded attempt can satisfy this statement by finding a row
that another attempt previously scheduled. -/
theorem enacted_schedule {p c before after cs proposed notice}
    (action : p.action = .schedule cs proposed notice)
    (run : enactCertified p c before = some after) (enacted : after.terminal = some .enacted) :
    Parliament.certificateOK p.emergency p.evidence = true ∧
    Enactment.eligible c.toContext p.certificate before = true ∧
    before.record = none ∧ p.expected = none ∧ cs.root = .universal ∧ cs.network = c.network ∧
    c.global = true ∧ after.record = some (Enactment.scheduled c.atPass cs proposed notice (c.supportWindow cs)) ∧
    after.receipt = some ⟨p.attempt, c.atPass, .enacted⟩ := by
  obtain ⟨_, ok, ex⟩ := certificate_checks run
  obtain ⟨eligible, v, r, prep, _, _, _, rfl⟩ := Enactment.committed_iff.mp ex
  cases enacted
  obtain ⟨head, eff⟩ := Enactment.prepare_enacted prep
  have act : p.certificate.action = .schedule cs proposed notice := action
  rw [act] at eff
  obtain ⟨global, network, root, _, _, fresh, exactRow⟩ := Enactment.schedule_effect_iff.mp eff
  rw [fresh] at head
  exact ⟨ok, eligible, fresh, (Option.some.inj head).symm, root, network, global, exactRow, rfl⟩

/-- Read the same World row after governance has committed it. The attestation handler
can only replace its attestations. The block-start iteration uses the row's own identity.
A skipped or lapsed iteration never yields an activated selection here. -/
def activateScheduled (after : Rows) (votes : List Attestation) (block : Upgrade.Block)
    (store : Upgrade.Store) (checks : Upgrade.Checks) : Option (Upgrade.Outcome × Upgrade.Store) := do
  let r ← after.record
  Upgrade.settleOne block r.changeSet.id { r with attestations := votes } store checks

/-- Necessary conditions for an actual activation following this certified schedule.
The conclusion joins jury approval, production authority, governance time, the World
receipt, the authorized selection pair and a signed matching statement from *each*
current validator. Its notices are the ones frozen in the original proposal. -/
theorem certified_activation {p c before after cs proposed notice votes block store checks next}
    (action : p.action = .schedule cs proposed notice)
    (run : enactCertified p c before = some after) (enacted : after.terminal = some .enacted)
    (signed : Recorded (Enactment.scheduled c.atPass cs proposed notice (c.supportWindow cs)) votes)
    (activate : activateScheduled after votes block store checks = some (.activated, next)) :
    Parliament.ApprovalRule .policy p.emergency p.evidence.policy.tally ∧
    (Parliament.narrowMargin p.evidence.policy.tally = true →
      ∃ jury, p.evidence.confirmation = some jury ∧ Parliament.freshConfirmation p.evidence.policy jury = true ∧
        Parliament.ApprovalRule .confirmation p.emergency jury.tally) ∧
    Enactment.authorized c.toContext p.purpose = true ∧ Enactment.due p.certificate.closed c.atPass p.delay = true ∧
    c.selected = true ∧ c.global = true ∧ after.receipt = some ⟨p.attempt, c.atPass, .enacted⟩ ∧
    cs.root = .universal ∧ cs.network = c.network ∧ store.selection = cs.predecessor ∧
    next.selection = cs.successor ∧ cs.effective ≤ block.height ∧
    block.height < Upgrade.windowEnd (Enactment.scheduled c.atPass cs proposed notice (c.supportWindow cs)) ∧
    Iroha.Isi.Runtime.satAdd proposed notice.ms ≤ block.nowMs ∧
    Iroha.Isi.Runtime.satAdd c.atPass.time notice.cushion ≤ block.nowMs ∧
    ∀ v ∈ block.committee, ∃ a ∈ votes,
      Upgrade.Counted block.verify v cs.id block.height a ∧ BoundTo a cs := by
  obtain ⟨ok, el, _, _, root, network, global, row, receipt⟩ := enacted_schedule action run enacted
  simp only [Enactment.eligible, Bool.and_eq_true] at el
  simp only [activateScheduled, row] at activate
  obtain ⟨applied, rfl⟩ := Upgrade.activated_iff.mp activate
  have all := applied.authority.allValidators
  refine ⟨((Parliament.certificate_iff ..).mp ok).2.1,
    Parliament.certificate_narrow_needs_confirmation ok, el.1.1.2, el.1.2, el.2, global, receipt,
    root, network, applied.predecessor, rfl, applied.authority.started, applied.authority.inWindow,
    applied.authority.proposalNotice,
    applied.authority.approvalNotice, ?_⟩
  intro v member
  obtain ⟨a, ha, counted⟩ := all v member
  exact ⟨a, ha, counted, recorded_binding signed a ha⟩

end ParliamentUpgrade
