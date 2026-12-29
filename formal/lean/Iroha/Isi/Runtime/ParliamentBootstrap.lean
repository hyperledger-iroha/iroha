import Iroha.Isi.Runtime.TairaActivation

/-! The one-use SORA Parliament bootstrap certificate for each authorized Taira deployment. The signed boundary authenticates
the deployment, four plan signatures, ordered roster, registered proposer and exact release
addition. The deployment projection includes both Taira chain/ledger pairs for this instruction.
For ledger 2536, `Crypto.certified` requires the pinned chain, predecessor and proposer digest.
It checks either the published authorization and notice or the consumed authorization and
exact original plan, including its notice. The consumed authorization is never queued and
requires the original signed transaction in block 2,282. Neither authorization permits other
activation kinds on 2536.
The handler consumes the matching kind/plan marker and stores the complete frame. -/

namespace Iroha.Isi.Runtime.ChangeSets

/-- Queue admission rejects the historical authorization before checking the roster or plan. -/
def bootstrapQueue (cert : Certificate) (valid : Bool) : Bool :=
  queueOriginAllowed .parliamentBootstrap cert && valid

theorem committed_bootstrap_never_queued {cert : Certificate}
    (historical : cert.authorization = committed2536Authority) (valid : Bool) :
    bootstrapQueue cert valid = false := by
  simp [bootstrapQueue, queueOriginAllowed, historical]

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
theorem bootstrap_from_signed {c index who cert} {w after : World State} (fresh : w.fam.boundary = none)
    (ran : (scheduleBootstrap c index who cert).run
      { w with fam := arm c .parliamentBootstrap cert w.fam } = .ok ((), after)) :
    w.fam.globalScope = true ∧ w.fam.registeredAccount cert.runtimeProposer = true ∧
    c.certified .parliamentBootstrap cert = true ∧
    ∀ later, arm c .parliamentBootstrap later { after.fam with boundary := none } =
      { after.fam with boundary := none } := by
  have authorized := bootstrap_authority ran
  have set : (arm c .parliamentBootstrap cert w.fam).boundary ≠ none := by
    change (arm c .parliamentBootstrap cert w.fam).boundary = some _ at authorized
    simp [authorized]
  obtain ⟨global, _, certified, account, _, _, _⟩ := bootstrap_boundary fresh set
  exact ⟨global, account, certified, fun later => bootstrap_spent (s := { after.fam with boundary := none })
    (bootstrap_records ran).2.1 c later⟩

/-- The consumed authorization cannot enter the queue. A successful execution from a fresh
overlay fixes both its plan and the original block, parent, intent and instruction. -/
theorem bootstrap_original_history {c index who} {cert : Certificate} {w after : World State}
    (fresh : w.fam.boundary = none) (historical : cert.authorization = committed2536Authority)
    (ran : (scheduleBootstrap c index who cert).run
      { w with fam := arm c .parliamentBootstrap cert w.fam } = .ok ((), after)) :
    queueOriginAllowed .parliamentBootstrap cert = false ∧ cert.plan = committed2536Plan ∧
      w.fam.height = 2282 ∧ w.fam.signedSchedule = some committed2536Context ∧
      ∀ valid, bootstrapQueue cert valid = false := by
  have authorized := bootstrap_authority ran
  have set : (arm c .parliamentBootstrap cert w.fam).boundary ≠ none := by
    change (arm c .parliamentBootstrap cert w.fam).boundary = some _ at authorized
    simp [authorized]
  have allowed := (arm_authority fresh set).1
  simp only [boundaryOk, Bool.and_eq_true] at allowed
  have excluded : queueOriginAllowed .parliamentBootstrap cert = false := by
    simp [queueOriginAllowed, historical]
  have history : cert.plan = committed2536Plan ∧ w.fam.height = 2282 ∧
      w.fam.signedSchedule = some committed2536Context := by
    simpa [signedHistory, excluded] using allowed.2
  exact ⟨excluded, history.1, history.2.1, history.2.2, committed_bootstrap_never_queued historical⟩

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

/-- Reading an activated receipt never depends on the requesting transaction's digests. -/
theorem active_bootstrap_context_independent (c : Crypto) (s : State) (ctx : Option SignedScheduleContext) :
    activeBootstrap c { s with signedSchedule := ctx } = activeBootstrap c s := by
  rfl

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
    "crates/iroha_core/src/runtime/taira_activation.rs::fn sole_instruction(",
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
  authority := [bootstrap_authority, bootstrap_from_signed, bootstrap_original_history]
  invariant := [bootstrap_records]

end Iroha.Isi.Runtime.ChangeSets
