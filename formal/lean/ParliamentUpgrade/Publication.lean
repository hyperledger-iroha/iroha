import ParliamentUpgrade.CertifiedActivation

/-! Publication of the staged result when this change is the last due iteration in a
block. Earlier iterations are represented by their resulting store. -/

-- Rust: crates/iroha_core/src/runtime/change_set.rs::pub fn activate_due(
-- Rust: crates/iroha_data_model/src/runtime/lifecycle.rs::fn apply_with_identities(

namespace ParliamentUpgrade

open Iroha.Isi.Runtime.ChangeSets

/-- Native checks evaluated for the scheduled descriptor in the current World. -/
structure NativeChecks where
  /-- The identity of the current selection could be computed. -/
  known : Bool
  accepted : Bool
  stranded : Bool
  supported : Option Bool

/-- Inputs supplied by canonical descriptor decoding and release checks. Both readers
take the actual scheduled change. The successor calculation also takes the previous
selection and published definitions. A node may publish only after the transactional
installation, release support and other final block checks all succeed. -/
structure Release where
  publications : ChangeSet → Upgrade.Publications
  resolve : ChangeSet → Upgrade.Store → Option Nat
  remaining : ChangeSet → Upgrade.Store → NativeChecks
  complete : Upgrade.Store → Bool

def Release.checks (release : Release) (cs : ChangeSet) (store : Upgrade.Store) : Upgrade.Checks :=
  let native := release.remaining cs store
  ⟨native.known, release.publications cs, release.resolve cs store, native.accepted, native.stranded,
    native.supported⟩

/-- Observe the event and the new World only on successful completion of this block. -/
def commitLast (after : Enactment.Rows) (votes : List Attestation) (block : Upgrade.Block)
    (store : Upgrade.Store) (release : Release) : Option (Upgrade.Outcome × Upgrade.Store) := do
  let r ← after.record
  let (outcome, next) ← activateScheduled after votes block store (release.checks r.changeSet store)
  if release.complete next then some (outcome, next) else none

theorem committed_last_iff {after votes block store release result next} :
    commitLast after votes block store release = some (result, next) ↔
      ∃ r, after.record = some r ∧
        activateScheduled after votes block store (release.checks r.changeSet store) = some (result, next) ∧
        release.complete next = true := by
  cases h : after.record with
  | none => simp [commitLast, h]
  | some r =>
    simp only [commitLast, h, Option.some.injEq, exists_eq_left']
    change ((activateScheduled after votes block store _).bind _ = _) ↔ _
    rw [Option.bind_eq_some_iff]
    constructor
    · rintro ⟨⟨o, t⟩, run, finish⟩
      dsimp at finish
      split at finish
      · cases finish; exact ⟨run, by assumption⟩
      · cases finish
    · rintro ⟨run, ok⟩
      exact ⟨(result, next), run, by simp [ok]⟩

/-- On a completed activation, every publication read from the certified change is present,
earlier descriptors retain their content, and every current validator signed a statement
bound to its network, root and selection pair. -/
theorem certified_publication {p c before after cs proposed notice votes block store release next}
    (action : p.action = .schedule cs proposed notice)
    (run : enactCertified p c before = some after) (enacted : after.terminal = some .enacted)
    (signed : Recorded (Enactment.scheduled c.atPass cs proposed notice (c.supportWindow cs)) votes)
    (committed : commitLast after votes block store release = some (.activated, next)) :
    Parliament.ApprovalRule .policy p.emergency p.evidence.policy.tally ∧
    release.complete next = true ∧ next.selection = cs.successor ∧
    (∀ k d, (k, d) ∈ release.publications cs → next.definitions k = some d) ∧
    (∀ k d, store.definitions k = some d → next.definitions k = some d) ∧
    ∀ v ∈ block.committee, ∃ a ∈ votes,
      Upgrade.Counted block.verify v cs.id block.height a ∧ BoundTo a cs := by
  obtain ⟨_, _, _, _, _, _, _, row, _⟩ := enacted_schedule action run enacted
  obtain ⟨r, lookup, iter, finished⟩ := committed_last_iff.mp committed
  rw [row] at lookup
  cases lookup
  have source := certified_activation action run enacted signed iter
  obtain ⟨approval, _, _, _, _, _, _, _, _, _, selection, _, _, _, _, witnesses⟩ := source
  simp only [activateScheduled, row] at iter
  obtain ⟨valid, rfl⟩ := Upgrade.activated_iff.mp iter
  exact ⟨approval, finished, selection,
    fun _ _ member => Upgrade.published_new valid.fresh member,
    fun _ _ old => Upgrade.published_immutable valid.fresh old, witnesses⟩

/-- Sufficient conditions for progress when this certificate is serviced, support arrives
by its effective height, and the local node can complete the resulting block. The theorem
constructs both the receipt and the published successor. No network fairness is assumed. -/
theorem approved_schedule_completes (p : Proposal) (c : BallotBinding.AuthenticatedContext)
    (cs : ChangeSet) (proposed : Nat) (notice : Notice)
    (votes : List Attestation) (block : Upgrade.Block) (store : Upgrade.Store) (release : Release)
    (action : p.action = .schedule cs proposed notice) (head : p.expected = none)
    (bound : BallotBinding.Verified c p.origin p.attempt p.action p.ballots)
    (decision : Parliament.certificateOK p.emergency p.evidence = true)
    (due : Enactment.eligible c.toContext p.certificate ⟨none, none, none⟩ = true)
    (global : c.global = true) (network : cs.network = c.network) (root : cs.root = .universal)
    (later : Iroha.Isi.Runtime.satAdd c.atPass.height 1 ≤ cs.effective)
    (admission : c.admitSchedule cs = .accept) (height : c.atPass.height ≠ 0)
    (receipt : c.admitReceipt ⟨p.attempt, c.atPass, .enacted⟩ = true)
    (ready : Upgrade.Activation block cs.id { Enactment.scheduled c.atPass cs proposed notice (c.supportWindow cs) with
      attestations := votes } store (release.checks cs store))
    (complete : release.complete ⟨cs.successor, Upgrade.publish store.definitions (release.publications cs)⟩ = true) :
    ∃ after, enactCertified p c ⟨none, none, none⟩ = some after ∧
      after.receipt = some ⟨p.attempt, c.atPass, .enacted⟩ ∧
      commitLast after votes block store release =
        some (.activated, ⟨cs.successor, Upgrade.publish store.definitions (release.publications cs)⟩) := by
  let r := Enactment.scheduled c.atPass cs proposed notice (c.supportWindow cs)
  let after : Enactment.Rows := ⟨some r, some .enacted, some ⟨p.attempt, c.atPass, .enacted⟩⟩
  refine ⟨after, ?_, rfl, ?_⟩
  · simp only [enactCertified, BallotBinding.check_iff.mpr bound, decision, Bool.and_self, if_true]
    apply Enactment.committed_iff.mpr
    refine ⟨due, .enacted, some r, ?_, rfl, height, receipt, rfl⟩
    have eff := Enactment.schedule_effect_iff.mpr
      ⟨global, network, root, later, admission, rfl, rfl (a := some r)⟩
    simpa [Enactment.prepare, Enactment.observed, Proposal.certificate, action, head] using eff
  · apply committed_last_iff.mpr
    exact ⟨r, rfl, Upgrade.activated_iff.mpr ⟨ready, rfl⟩, complete⟩

end ParliamentUpgrade
