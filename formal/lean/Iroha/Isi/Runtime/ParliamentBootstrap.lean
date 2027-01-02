import Iroha.Isi.Runtime.TairaActivation

/-! The one-use SORA Parliament bootstrap certificate for each authorized Taira deployment. The signed boundary authenticates
the deployment, four plan signatures, ordered roster, registered proposer and exact release
addition. The deployment projection `taira` includes both Taira chain/ledger pairs with a recorded
decision for this instruction. For ledger 2536, `Crypto.certified` requires the release-pinned
chain, authorization digest, predecessor, notice and proposer digest. It does not authorize other
activation kinds on 2536. A later network on the Taira chain has the operator of its signed
genesis in `operator`: that account must send the certificate and be its runtime proposer.
The handler consumes the matching kind/plan marker and stores the complete frame. -/

namespace Iroha.Isi.Runtime.ChangeSets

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

/-- Under a recorded decision no second plan can be authorized, even after cancellation or lapse. -/
theorem bootstrap_spent {s : State} {old : Certificate} (stored : s.receipts .parliamentBootstrap = some old)
    (c who) {cert : Certificate} (recorded : cert.authorization ≠ c.operatorRule) :
    arm c .parliamentBootstrap who cert s = s := by
  simp [arm, boundaryOk, reusable, stored, recorded]

/-- Under the operator rule a second plan needs the retained attempt's record, and that record must have lapsed. -/
theorem bootstrap_replaced {s : State} {old : Certificate} (stored : s.receipts .parliamentBootstrap = some old)
    {c who cert} (fresh : s.boundary = none) (armed : (arm c .parliamentBootstrap who cert s).boundary ≠ none) :
    cert.authorization = c.operatorRule ∧
      ∃ r h, s.records old.changeSet.id = some r ∧ r.status = .lapsed h := by
  by_cases rule : cert.authorization = c.operatorRule
  · refine ⟨rule, ?_⟩
    cases row : s.records old.changeSet.id with
    | none => exact absurd fresh (by simpa [arm, boundaryOk, reusable, stored, rule, row, fresh] using armed)
    | some r =>
      cases status : r.status with
      | lapsed h => exact ⟨r, h, rfl, status⟩
      | _ =>
        have same := taira_once (c := c) (who := who) (cert := cert) stored row (by simp [status])
        exact absurd fresh (same ▸ armed)
  · exact absurd fresh (bootstrap_spent stored c who rule ▸ armed)

theorem bootstrap_records {c index who cert} {w w' : World State}
    (h : (scheduleBootstrap c index who cert).run w = .ok ((), w')) :
    w.fam.records cert.changeSet.id = none ∧ w'.fam.receipts .parliamentBootstrap = some cert ∧
      ∃ r, w'.fam.records cert.changeSet.id = some r ∧ r.status = .scheduled ∧ r.changeSet = cert.changeSet :=
  taira_records h

theorem bootstrap_boundary {s : State} {c who cert} (fresh : s.boundary = none)
    (armed : (arm c .parliamentBootstrap who cert s).boundary ≠ none) :
    s.globalScope = true ∧ deploys c .parliamentBootstrap who cert s = true ∧ c.certified .parliamentBootstrap cert = true ∧
    s.registeredAccount cert.runtimeProposer = true ∧ cert.committee = s.roster ∧
    reusable c .parliamentBootstrap cert s = true ∧ c.authorized .parliamentBootstrap s cert.changeSet = true := by
  have h := (arm_authority fresh armed).1
  simp only [boundaryOk, Bool.and_eq_true, beq_iff_eq, decide_eq_true_eq] at h
  simp_all

/-- The handler's success on an originally unarmed overlay has the exact boundary's
authority. While the scheduled attempt has not lapsed, nothing else can be scheduled. -/
theorem bootstrap_from_signed {c index who cert} {w after : World State} (fresh : w.fam.boundary = none)
    (ran : (scheduleBootstrap c index who cert).run
      { w with fam := arm c .parliamentBootstrap who cert w.fam } = .ok ((), after)) :
    w.fam.globalScope = true ∧ w.fam.registeredAccount cert.runtimeProposer = true ∧
    c.certified .parliamentBootstrap cert = true ∧ deploys c .parliamentBootstrap who cert w.fam = true ∧
    ∀ sender later, arm c .parliamentBootstrap sender later { after.fam with boundary := none } =
      { after.fam with boundary := none } := by
  have authorized := bootstrap_authority ran
  have set : (arm c .parliamentBootstrap who cert w.fam).boundary ≠ none := by
    change (arm c .parliamentBootstrap who cert w.fam).boundary = some _ at authorized
    simp [authorized]
  obtain ⟨global, deployed, certified, account, _, _, _⟩ := bootstrap_boundary fresh set
  exact ⟨global, account, certified, deployed,
    fun sender later => by
      obtain ⟨_, kept, _, row, scheduled, _⟩ := bootstrap_records ran
      exact taira_once (s := { after.fam with boundary := none }) kept row (by simp [scheduled])⟩

/-- On a network without a recorded decision only its genesis operator can schedule, with a plan
that names this account and the operator rule. All four validators must have signed that plan, so
neither the operator nor the validators can do it alone. -/
theorem bootstrap_by_operator {c index who cert} {w after : World State} (fresh : w.fam.boundary = none)
    (later : w.fam.taira = false)
    (ran : (scheduleBootstrap c index who cert).run
      { w with fam := arm c .parliamentBootstrap who cert w.fam } = .ok ((), after)) :
    w.fam.operator = some who ∧ cert.runtimeProposer = who ∧ cert.authorization = c.operatorRule ∧
      c.certified .parliamentBootstrap cert = true := by
  obtain ⟨_, _, signed, deployed, _⟩ := bootstrap_from_signed fresh ran
  by_cases rule : cert.authorization = c.operatorRule
  · simp only [deploys, decides, rule, if_true, bne_self_eq_false, Bool.false_or, Bool.and_eq_true,
      beq_iff_eq] at deployed
    obtain ⟨named, rfl⟩ := deployed
    exact ⟨named, rfl, rule, signed⟩
  · simp [deploys, decides, rule, later] at deployed

/-- A second schedule runs only under the operator rule, and only after the retained attempt lapsed. -/
theorem bootstrap_replaces_lapsed {c index who cert old} {w after : World State}
    (fresh : w.fam.boundary = none) (stored : w.fam.receipts .parliamentBootstrap = some old)
    (ran : (scheduleBootstrap c index who cert).run
      { w with fam := arm c .parliamentBootstrap who cert w.fam } = .ok ((), after)) :
    cert.authorization = c.operatorRule ∧
      ∃ r h, w.fam.records old.changeSet.id = some r ∧ r.status = .lapsed h := by
  have authorized := bootstrap_authority ran
  refine bootstrap_replaced stored (who := who) fresh ?_
  change (arm c .parliamentBootstrap who cert w.fam).boundary = some _ at authorized
  simp [authorized]

/-- A deployment with a recorded decision never accepts the operator rule. -/
theorem recorded_refuses_operator_rule {c index who cert} {w after : World State}
    (fresh : w.fam.boundary = none) (recorded : w.fam.operator = none)
    (ran : (scheduleBootstrap c index who cert).run
      { w with fam := arm c .parliamentBootstrap who cert w.fam } = .ok ((), after)) :
    cert.authorization ≠ c.operatorRule := by
  intro rule
  have deployed := (bootstrap_from_signed fresh ran).2.2.2.1
  simp [deploys, decides, rule, recorded] at deployed

/-- The authority read by a later transaction from the retained canonical certificate
and the activated row. Its proposal identity and notice must still match that certificate. -/
def activeBootstrap (c : Crypto) (s : State) : Option Certificate := do
  let cert ← s.receipts .parliamentBootstrap
  let r ← s.records cert.changeSet.id
  if decides c s cert && s.globalScope && c.certified .parliamentBootstrap cert &&
      cert.chain == s.chain && cert.network == s.network && decide (cert.changeSet.effective ≤ s.height) &&
      r.changeSet == cert.changeSet && r.notice == cert.notice && r.window == 1 && r.status == .activated cert.changeSet.effective then
    some cert
  else none

theorem active_bootstrap_iff {c s cert} :
    activeBootstrap c s = some cert ↔
      s.receipts .parliamentBootstrap = some cert ∧ decides c s cert = true ∧ s.globalScope = true ∧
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
  rust := ["crates/iroha_core/src/runtime/taira_parliament_bootstrap.rs::fn execute_admitted(",
    "crates/iroha_core/src/runtime/taira_parliament_bootstrap.rs::impl Execute for ScheduleTairaParliamentBootstrapV1",
    "crates/iroha_core/src/runtime/taira_activation.rs::pub(crate) fn prepare_signed_boundary(",
    "crates/iroha_core/src/runtime/taira_activation.rs::impl<'a> Schedule<'a> {",
    "crates/iroha_core/src/runtime/taira_activation.rs::fn sole_instruction(",
    "crates/iroha_core/src/runtime/taira_parliament_bootstrap.rs::pub(super) fn validate_context(",
    "crates/iroha_core/src/runtime/taira_parliament_bootstrap.rs::fn scoped_plan(",
    "crates/iroha_core/src/runtime/taira_parliament_bootstrap.rs::fn plan_record_matches(",
    "crates/iroha_core/src/runtime/taira_parliament_bootstrap.rs::fn activated(",
    "crates/iroha_data_model/src/runtime/taira_parliament_bootstrap.rs::pub fn verify(",
    "crates/iroha_core/src/runtime/taira_parliament_bootstrap.rs::pub(super) fn is_deployment(",
    "crates/iroha_core/src/runtime/taira_parliament_bootstrap.rs::fn names(",
    "crates/iroha_core/src/runtime/taira_parliament_bootstrap.rs::fn decision(",
    "crates/iroha_core/src/runtime/taira_parliament_bootstrap.rs::pub(super) fn may_schedule(",
    "crates/iroha_core/src/runtime/taira_parliament_bootstrap.rs::fn retained_lapsed(",
    "crates/iroha_data_model/src/runtime/taira_parliament_bootstrap.rs::pub fn is_taira_2536_parliament_deployment(",
    "crates/iroha_data_model/src/runtime/taira_parliament_bootstrap.rs::fn matches_2536_decision(",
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
  authority := [bootstrap_authority, bootstrap_from_signed, bootstrap_by_operator,
    recorded_refuses_operator_rule, bootstrap_replaces_lapsed]
  invariant := [bootstrap_records]

-- Both transports reach the same semantic action only after exact certificate recovery.
isi "iroha.runtime.taira_parliament_bootstrap.schedule_compact.v1" where
  rust := ["crates/iroha_core/src/runtime/taira_parliament_bootstrap.rs::impl Execute for ScheduleCompactTairaParliamentBootstrapV1",
    "crates/iroha_core/src/runtime/taira_parliament_bootstrap.rs::fn execute_admitted(",
    "crates/iroha_data_model/src/runtime/taira_parliament_bootstrap/compact.rs::pub fn unpack_unverified(",
    "crates/iroha_data_model/src/runtime/taira_parliament_bootstrap/compact.rs::fn expand(",
    "crates/iroha_data_model/src/runtime/taira_parliament_bootstrap/compact.rs::fn common_prefix(",
    "crates/iroha_data_model/src/runtime/taira_parliament_bootstrap/compact.rs::fn pack(",
    "crates/iroha_data_model/src/runtime/taira_parliament_bootstrap/compact.rs::fn visit_lists(",
    "crates/iroha_core/src/runtime/taira_activation.rs::pub(crate) fn prepare_signed_boundary(",
    "crates/iroha_core/src/runtime/taira_activation.rs::impl<'a> Schedule<'a> {",
    "crates/iroha_core/src/runtime/taira_activation.rs::fn sole_instruction(",
    "crates/iroha_core/src/runtime/taira_parliament_bootstrap.rs::pub(super) fn validate_context(",
    "crates/iroha_core/src/runtime/taira_parliament_bootstrap.rs::fn scoped_plan(",
    "crates/iroha_core/src/runtime/taira_parliament_bootstrap.rs::fn plan_record_matches(",
    "crates/iroha_core/src/runtime/taira_parliament_bootstrap.rs::fn activated(",
    "crates/iroha_data_model/src/runtime/taira_parliament_bootstrap.rs::pub fn verify(",
    "crates/iroha_core/src/runtime/taira_parliament_bootstrap.rs::pub(super) fn is_deployment(",
    "crates/iroha_core/src/runtime/taira_parliament_bootstrap.rs::fn names(",
    "crates/iroha_core/src/runtime/taira_parliament_bootstrap.rs::fn decision(",
    "crates/iroha_core/src/runtime/taira_parliament_bootstrap.rs::pub(super) fn may_schedule(",
    "crates/iroha_core/src/runtime/taira_parliament_bootstrap.rs::fn retained_lapsed(",
    "crates/iroha_data_model/src/runtime/taira_parliament_bootstrap.rs::pub fn is_taira_2536_parliament_deployment(",
    "crates/iroha_data_model/src/runtime/taira_parliament_bootstrap.rs::fn matches_2536_decision(",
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
  authority := [bootstrap_authority, bootstrap_from_signed, bootstrap_by_operator,
    recorded_refuses_operator_rule, bootstrap_replaces_lapsed]
  invariant := [bootstrap_records]

end Iroha.Isi.Runtime.ChangeSets
