import Iroha.Isi.Runtime.TairaActivation

/-! The one-use SORA Parliament bootstrap certificate for each authorized Taira deployment. The signed boundary authenticates
the deployment, four plan signatures, ordered roster, registered proposer and exact release
addition. The deployment projection includes both Taira chain/ledger pairs for this instruction.
For ledger 2536, `Crypto.certified` requires the release-pinned deployment, predecessor,
proposer and either the current authorization and notice or the exact committed plan.
Only the original signed transaction at height 2282 can execute the latter. -/

namespace Iroha.Isi.Runtime.ChangeSets

/-- Hash identities projected from the parent, block, signed entrypoint and sole instruction.
Missing parent or missing entrypoint evidence cannot supply a complete origin. -/
structure BootstrapOrigin where
  parent : Nat
  block : Nat
  intent : Nat
  instruction : Nat
  deriving DecidableEq

/-- Release constants shared by plan validation and the historical block check. -/
structure CommittedBootstrap where
  authorization : Nat
  plan : Nat
  origin : BootstrapOrigin

/-- Queue eligibility for the sole bootstrap instruction, given the usual queue checks. -/
def bootstrapQueue (pins : CommittedBootstrap) (cert : Certificate) (valid : Bool) : Bool :=
  cert.authorization != pins.authorization && valid

theorem committed_bootstrap_never_queued {pins : CommittedBootstrap} {cert : Certificate}
    (historical : cert.authorization = pins.authorization) (valid : Bool) :
    bootstrapQueue pins cert valid = false := by
  simp [bootstrapQueue, historical]

/-- Semantic qualification of the signed transaction. The committed decision adds a check
before ordinary boundary admission. A local codec refusal discards the overlay as usual. -/
def prepareBootstrap (pins : CommittedBootstrap) (origin : Option BootstrapOrigin)
    (c : Crypto) (cert : Certificate) (s : State) : State :=
  if cert.authorization = pins.authorization →
      cert.plan = pins.plan ∧ s.height = 2282 ∧ origin = some pins.origin then
    arm c .parliamentBootstrap cert s
  else s

def scheduleBootstrap (c : Crypto) (index : List Nat) (who : AccountId) (cert : Certificate) :=
  taira c index .parliamentBootstrap who cert

theorem bootstrap_ok (c index who cert) (w w' : World State) :
    (scheduleBootstrap c index who cert).run w = .ok ((), w') ↔
      w.fam.boundary = some (.parliamentBootstrap, cert.plan) ∧ Enactable c index cert.changeSet w.fam ∧
      c.framed cert = true ∧ w' = { w with fam := tairaAfter .parliamentBootstrap cert w.fam } :=
  taira_ok ..

theorem bootstrap_within (c index who cert) : (scheduleBootstrap c index who cert).Within Effects.tables :=
  taira_within c index .parliamentBootstrap who cert

theorem bootstrap_authority {c index who cert} {w w' : World State}
    (h : (scheduleBootstrap c index who cert).run w = .ok ((), w')) :
    w.fam.boundary = some (.parliamentBootstrap, cert.plan) := taira_authority h

/-- No second plan can be authorized on a fresh transaction, even after cancellation or lapse. -/
theorem bootstrap_spent {s : State} {old : Certificate} (stored : s.receipts .parliamentBootstrap = some old)
    (c cert) : arm c .parliamentBootstrap cert s = s := by
  simp [arm, boundaryOk, reusable, stored]

theorem bootstrap_records {c index who cert} {w w' : World State}
    (h : (scheduleBootstrap c index who cert).run w = .ok ((), w')) :
    w.fam.records cert.changeSet.id = none ∧ w'.fam.receipts .parliamentBootstrap = some cert ∧
      ∃ r, w'.fam.records cert.changeSet.id = some r ∧ r.status = .scheduled ∧ r.changeSet = cert.changeSet :=
  taira_records h

theorem bootstrap_boundary {s : State} {c cert} (fresh : s.boundary = none)
    (armed : (arm c .parliamentBootstrap cert s).boundary ≠ none) :
    s.globalScope = true ∧ s.taira = true ∧ c.certified .parliamentBootstrap cert = true ∧
    s.registeredAccount cert.runtimeProposer = true ∧ cert.committee = s.roster ∧
    s.receipts .parliamentBootstrap = none ∧ c.authorized .parliamentBootstrap s cert.changeSet = true := by
  have h := (arm_authority fresh armed).1
  simp only [boundaryOk, reusable, Bool.and_eq_true, beq_iff_eq, decide_eq_true_eq] at h
  simp_all

/-- The handler's success on an originally unarmed overlay has the exact boundary's
authority and consumes the bootstrap permanently. -/
theorem bootstrap_from_signed {pins origin c index who cert} {w after : World State} (fresh : w.fam.boundary = none)
    (ran : (scheduleBootstrap c index who cert).run
      { w with fam := prepareBootstrap pins origin c cert w.fam } = .ok ((), after)) :
    (cert.authorization = pins.authorization →
      cert.plan = pins.plan ∧ w.fam.height = 2282 ∧ origin = some pins.origin ∧
      ∀ valid, bootstrapQueue pins cert valid = false) ∧
    w.fam.globalScope = true ∧ w.fam.registeredAccount cert.runtimeProposer = true ∧
    c.certified .parliamentBootstrap cert = true ∧
    ∀ later, arm c .parliamentBootstrap later { after.fam with boundary := none } =
      { after.fam with boundary := none } := by
  unfold prepareBootstrap at ran
  split at ran
  case isFalse =>
    have unauthorized := bootstrap_authority ran
    simp [fresh] at unauthorized
  rename_i history
  have authorized := bootstrap_authority ran
  have set : (arm c .parliamentBootstrap cert w.fam).boundary ≠ none := by
    change (arm c .parliamentBootstrap cert w.fam).boundary = some _ at authorized
    simp [authorized]
  obtain ⟨global, _, certified, account, _, _, _⟩ := bootstrap_boundary fresh set
  refine ⟨?_, global, account, certified, fun later => bootstrap_spent (s := { after.fam with boundary := none })
    (bootstrap_records ran).2.1 c later⟩
  intro historical
  obtain ⟨plan, height, transaction⟩ := history historical
  exact ⟨plan, height, transaction, committed_bootstrap_never_queued historical⟩

/-- The authority read by a later transaction from the retained canonical certificate
and the activated row. Its proposal identity and notice must still match that certificate. -/
def activeBootstrap (c : Crypto) (s : State) : Option Certificate := do
  let cert ← s.receipts .parliamentBootstrap
  let r ← s.records cert.changeSet.id
  if s.taira && s.globalScope && c.certified .parliamentBootstrap cert &&
      cert.chain == s.chain && cert.network == s.network && decide (cert.changeSet.effective ≤ s.height) &&
      r.changeSet == cert.changeSet && r.notice == cert.notice && r.window == 1 && r.status == .activated cert.changeSet.effective then
    some cert
  else none

theorem active_bootstrap_iff {c s cert} :
    activeBootstrap c s = some cert ↔
      s.receipts .parliamentBootstrap = some cert ∧ s.taira = true ∧ s.globalScope = true ∧
      c.certified .parliamentBootstrap cert = true ∧ cert.chain = s.chain ∧ cert.network = s.network ∧
      cert.changeSet.effective ≤ s.height ∧ ∃ r, s.records cert.changeSet.id = some r ∧
        r.changeSet = cert.changeSet ∧ r.notice = cert.notice ∧ r.window = 1 ∧ r.status = .activated cert.changeSet.effective := by
  cases receipt : s.receipts .parliamentBootstrap with
  | none => simp [activeBootstrap, receipt]
  | some held =>
    cases row : s.records held.changeSet.id with
    | none => simp [activeBootstrap, receipt, row]; rintro rfl; simp [row]
    | some r =>
      simp only [activeBootstrap, receipt, row, bind, Option.bind, Option.some.injEq]
      constructor
      · intro h
        split at h
        · cases h
          rename_i validated
          simp only [Bool.and_eq_true, beq_iff_eq, decide_eq_true_eq] at validated
          obtain ⟨⟨⟨⟨⟨⟨⟨⟨⟨t, g⟩, ok⟩, ch⟩, net⟩, due⟩, cs⟩, notice⟩, width⟩, status⟩ := validated
          exact ⟨rfl, t, g, ok, ch, net, due, r, row, cs, notice, width, status⟩
        · cases h
      · rintro ⟨rfl, t, g, ok, ch, net, due, q, lookup, cs, notice, width, status⟩
        rw [row] at lookup
        cases lookup
        simp [t, g, ok, ch, net, due, cs, notice, width, status]

isi "iroha.runtime.taira_parliament_bootstrap.schedule.v1" where
  rust := ["crates/iroha_core/src/runtime/taira_parliament_bootstrap.rs::impl Execute for ScheduleTairaParliamentBootstrapV1",
    "crates/iroha_core/src/runtime/taira_activation.rs::pub(crate) fn prepare_signed_boundary(",
    "crates/iroha_core/src/runtime/taira_activation.rs::impl<'a> Schedule<'a> {",
    "crates/iroha_core/src/runtime/taira_activation.rs::pub(crate) fn queue_admits(",
    "crates/iroha_core/src/runtime/taira_activation/committed_parliament.rs::pub(super) fn check(",
    "crates/iroha_core/src/runtime/taira_activation/committed_parliament.rs::fn matches_history(",
    "crates/iroha_core/src/runtime/taira_activation/committed_parliament.rs::const PARENT:",
    "crates/iroha_core/src/runtime/taira_activation/committed_parliament.rs::const BLOCK:",
    "crates/iroha_core/src/runtime/taira_activation/committed_parliament.rs::const INTENT:",
    "crates/iroha_core/src/runtime/taira_activation/committed_parliament.rs::const INSTRUCTION_SHA256:",
    "crates/iroha_core/src/runtime/taira_parliament_bootstrap.rs::pub(super) fn validate_context(",
    "crates/iroha_core/src/runtime/taira_parliament_bootstrap.rs::fn scoped_plan(",
    "crates/iroha_core/src/runtime/taira_parliament_bootstrap.rs::fn plan_record_matches(",
    "crates/iroha_core/src/runtime/taira_parliament_bootstrap.rs::fn activated(",
    "crates/iroha_data_model/src/runtime/taira_parliament_bootstrap.rs::pub fn verify(",
    "crates/iroha_core/src/runtime/taira_parliament_bootstrap.rs::pub(super) fn is_deployment(",
    "crates/iroha_data_model/src/runtime/taira_parliament_bootstrap.rs::pub fn is_taira_2536_parliament_deployment(",
    "crates/iroha_data_model/src/runtime/taira_parliament_bootstrap.rs::fn matches_2536_decision(",
    "crates/iroha_data_model/src/runtime/taira_parliament_bootstrap.rs::pub fn is_committed_2536(",
    "crates/iroha_data_model/src/runtime/taira_parliament_bootstrap.rs::fn matches_committed_2536(",
    "crates/iroha_data_model/src/governance/anonymous_ballot/purpose.rs::pub(crate) const TAIRA_2536_COMMITTED_AUTHORIZATION:",
    "crates/iroha_data_model/src/governance/anonymous_ballot/purpose.rs::pub(crate) const TAIRA_2536_COMMITTED_PLAN:",
    "crates/iroha_data_model/src/runtime/taira_parliament_bootstrap.rs::pub fn validate(",
    "crates/iroha_core/src/runtime/change_set.rs::pub fn enact(",
    "crates/iroha_core/src/runtime/change_set.rs::fn admit_projection<S>(",
    "crates/iroha_data_model/src/block/header.rs::pub const fn is_genesis(",
    "crates/iroha_core/src/runtime/change_set.rs::impl EngineRule {",
    "crates/iroha_core/src/runtime/change_set.rs::fn successor_under<S>(",
    "crates/iroha_core/src/runtime/change_set.rs::fn due_records(",
    "crates/iroha_core/src/runtime/change_set.rs::fn project_ordered_records<S>(",
    "crates/iroha_core/src/runtime/change_set.rs::fn successor_at_projection<S>(",
    "crates/iroha_core/src/runtime/change_set.rs::pub(super) fn checked_support_window(",
    "crates/iroha_core/src/runtime/change_set.rs::fn spartan_cutover("]
  model := scheduleBootstrap
  characterization := [bootstrap_ok]
  effects := [bootstrap_within]
  authority := [bootstrap_authority, bootstrap_from_signed]
  invariant := [bootstrap_records]

end Iroha.Isi.Runtime.ChangeSets
