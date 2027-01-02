import Iroha.Isi.Runtime.ParliamentBootstrap

/-! Unanimous consent to schedule one testing-only Parliament addition. The candidate
receipt and marker are disjoint from the deployment-specific bootstrap. The marker
stands for the domain-separated identity of the full plan. This model describes
completed checks. A local codec refusal during root authentication, admission or
scheduling discards the transaction overlay before it can publish any result. -/

namespace Iroha.Isi.Runtime.ChangeSets.Candidate

/-- Observations of the native genesis executor and original output seal. The direct
frame binds the authority, transaction, entrypoint and instruction index and excludes
callbacks. The network identity comes from the signed genesis header. -/
structure GrantSource where
  network : Nat
  signedGlobalGenesis : Bool
  directFrame : Bool
  canonical : Bool
  uniqueAndVacant : Bool
  deriving DecidableEq

/-- Only authenticated original genesis sources contribute to the native receipt.
The separately authenticated testing policy may precede or follow the grant. -/
structure Genesis where
  baseline : Nat
  testing : Bool
  grant : Option GrantSource
  deriving DecidableEq

def Genesis.grantReceipt (g : Genesis) : Option Nat := do
  let source ← g.grant
  if g.testing && source.signedGlobalGenesis && source.directFrame &&
      source.canonical && source.uniqueAndVacant then some source.network else none

structure Plan where
  chain : Nat
  network : Nat
  changeSet : ChangeSet
  evidence : Nat
  notice : Notice
  committee : List Nat
  expiresMs : Nat
  deriving DecidableEq

structure Consent where
  plan : Plan
  signatures : List Nat
  frame : Nat
  deriving DecidableEq

/-- The index enumerates the finite record table, including cancelled and lapsed rows.
Both notice lengths and the support window come from the committed policy. -/
structure Tables where
  host : State
  index : List Nat
  covers : ∀ i, host.records i ≠ none → i ∈ index
  original : Genesis
  qualified : Bool
  activationNotice : Notice
  disableNotice : Notice
  window : Nat
  provenanceAllowsEmpty : Bool
  marker : Option Plan
  receipt : Option Consent
  /-- Ordinary custom-parameter state after genesis, distinct from the native receipt. -/
  opaqueGrant : Option Nat := none

/-- The ordinary addition can restrict earlier interfaces, including the closure of
timed-OVN admission. Such a draft takes the committed disable notice. -/
def Tables.requiredNotice (s : Tables) (p : Plan) : Notice :=
  if p.changeSet.disables then s.disableNotice else s.activationNotice

structure Checks where
  /-- The outer transaction has exactly this signed instruction. -/
  soleSigned : AccountId → Consent → Bool
  /-- Bound and canonical Norito encoding for the plan and retained certificate. -/
  framed : Consent → Bool
  /-- Signature at the specified key over the candidate domain and exact plan. -/
  verifies : Nat → Plan → Nat → Bool
  /-- The release's anonymous Parliament draft at the effective height and evidence digest.
  The candidate requires the complete addition and timed-OVN admission closures. A service-only
  projection such as AXT source receipts cannot supply this draft. -/
  draft : State → Nat → Nat → Option ChangeSet
  /-- Ordinary publication and successor checks against the fresh selection. -/
  projects : State → ChangeSet → Bool

def foundation (s : Tables) : Bool :=
  s.host.globalScope && !s.host.taira && !s.qualified && decide (1 < s.host.height) &&
    s.original.grantReceipt == some s.host.network && s.original.testing &&
    s.host.selection == s.original.baseline && s.host.admin.isNone &&
    s.index.isEmpty && s.receipt.isNone

def unanimous (c : Checks) (a : Consent) (roster : List Nat) : Bool :=
  a.plan.committee == roster && roster.length == 4 && decide roster.Nodup &&
    a.signatures.length == 4 &&
    (roster.zip a.signatures).all fun pair => c.verifies pair.1 a.plan pair.2

def matchesDraft (c : Checks) (p : Plan) (s : Tables) : Bool :=
  p.chain == s.host.chain && p.network == s.host.network &&
    p.changeSet.network == p.network && p.changeSet.root == .universal &&
    p.changeSet.predecessor == s.host.selection && p.changeSet.predecessor != p.changeSet.successor &&
    !p.changeSet.spartan && p.evidence != 0 &&
    c.draft s.host p.changeSet.effective p.evidence == some p.changeSet

def timely (p : Plan) (s : State) : Bool :=
  decide (0 < s.nowMs ∧ s.nowMs ≤ p.expiresMs ∧ 0 < p.notice.blocks ∧
    s.height + p.notice.blocks ≤ p.changeSet.effective)

/-- A fresh signed overlay cannot inherit a token from any other schedule. Local
codec deferrals discard the entire overlay before any schedule can commit. -/
def arm (c : Checks) (who : AccountId) (a : Consent) (s : Tables) : Option Plan :=
  if s.host.boundary.isNone && s.marker.isNone && c.soleSigned who a && foundation s &&
      c.framed a && unanimous c a s.host.roster && matchesDraft c a.plan s && timely a.plan s.host
  then some a.plan else none

def row (s : Tables) (p : Plan) : Record :=
  ⟨p.changeSet, .scheduled, s.host.nowMs, s.host.height, s.host.nowMs,
    s.requiredNotice p, s.window, []⟩

/-- The one-use marker is consumed before ordinary enactment. Only the schedule,
containment reviews and the candidate receipt are persisted. -/
def recorded (s : Tables) (a : Consent) : Tables :=
  { s with
    marker := none
    receipt := some a
    host := { s.host with
      records := put s.host.records a.plan.changeSet.id (some (row s a.plan))
      containments := reviewed s.host a.plan.changeSet }
    index := a.plan.changeSet.id :: s.index
    covers := by
      intro i present
      by_cases eq : i = a.plan.changeSet.id
      · exact List.mem_cons.mpr (.inl eq)
      · exact List.mem_cons.mpr (.inr (s.covers i (by simpa [put, eq] using present))) }

def schedule (c : Checks) (who : AccountId) (a : Consent) : Prog Tables Unit :=
  update (fun w =>
    [(arm c who a w.fam == some a.plan, .unauthorized),
     (w.fam.provenanceAllowsEmpty, .policy),
     (c.projects w.fam.host a.plan.changeSet, .policy),
     (validWindow a.plan.changeSet.effective w.fam.window, .policy),
     (a.plan.notice == w.fam.requiredNotice a.plan, .policy)])
    (fun w => recorded w.fam a)

theorem schedule_ok (c who a) (w w' : World Tables) :
    (schedule c who a).run w = .ok ((), w') ↔
      arm c who a w.fam = some a.plan ∧ w.fam.provenanceAllowsEmpty = true ∧
      c.projects w.fam.host a.plan.changeSet = true ∧
      validWindow a.plan.changeSet.effective w.fam.window = true ∧
      a.plan.notice = w.fam.requiredNotice a.plan ∧ w' = { w with fam := recorded w.fam a } := by
  rw [schedule, update_ok]
  simp only [List.forall_mem_cons, List.not_mem_nil, false_implies, implies_true,
    and_true, beq_iff_eq, and_assoc]

theorem schedule_within (c who a) : (schedule c who a).Within Effects.tables :=
  update_within _ _

theorem schedule_authority {c who a} {w w' : World Tables}
    (h : (schedule c who a).run w = .ok ((), w')) :
    c.soleSigned who a = true ∧ foundation w.fam = true ∧ c.framed a = true ∧
    unanimous c a w.fam.host.roster = true ∧ matchesDraft c a.plan w.fam = true ∧
    timely a.plan w.fam.host = true := by
  have armed := ((schedule_ok ..).1 h).1
  unfold arm at armed
  split at armed
  · rename_i approved
    simp only [Bool.and_eq_true, and_assoc] at approved
    exact approved.2.2
  · contradiction

theorem original_and_fresh {c who a} {w w' : World Tables}
    (h : (schedule c who a).run w = .ok ((), w')) :
    w.fam.host.globalScope = true ∧ w.fam.host.taira = false ∧ w.fam.qualified = false ∧
    w.fam.original.grantReceipt = some w.fam.host.network ∧ w.fam.original.testing = true ∧
    w.fam.host.selection = w.fam.original.baseline ∧ w.fam.host.admin = none ∧
    w.fam.receipt = none ∧ ∀ i, w.fam.host.records i = none := by
  have auth := (schedule_authority h).2.1
  simp only [foundation, Bool.and_eq_true, Bool.not_eq_true', beq_iff_eq, List.isEmpty_iff,
    Option.isNone_iff_eq_none, and_assoc] at auth
  obtain ⟨global, localChain, gate, _, grant, testing, baseline, noAdmin, empty, fresh⟩ := auth
  refine ⟨global, localChain, gate, grant, testing, baseline, noAdmin, fresh, fun i => ?_⟩
  cases eq : w.fam.host.records i with
  | none => rfl
  | some _ =>
    have present := w.fam.covers i (by simp [eq])
    simp [empty] at present

theorem ordered_signatures {c who a} {w w' : World Tables}
    (h : (schedule c who a).run w = .ok ((), w')) :
    a.plan.committee = w.fam.host.roster ∧ w.fam.host.roster.length = 4 ∧
    w.fam.host.roster.Nodup ∧ a.signatures.length = 4 ∧
    ∀ pair ∈ w.fam.host.roster.zip a.signatures, c.verifies pair.1 a.plan pair.2 = true := by
  simpa only [unanimous, Bool.and_eq_true, beq_iff_eq, decide_eq_true_eq, List.all_eq_true,
    and_assoc] using (schedule_authority h).2.2.2.1

theorem exact_addition {c who a} {w w' : World Tables}
    (h : (schedule c who a).run w = .ok ((), w')) :
    a.plan.chain = w.fam.host.chain ∧ a.plan.network = w.fam.host.network ∧
    a.plan.changeSet.network = a.plan.network ∧ a.plan.changeSet.root = .universal ∧
    a.plan.changeSet.predecessor = w.fam.host.selection ∧
    a.plan.changeSet.predecessor ≠ a.plan.changeSet.successor ∧
    a.plan.changeSet.spartan = false ∧ a.plan.evidence ≠ 0 ∧
    c.draft w.fam.host a.plan.changeSet.effective a.plan.evidence = some a.plan.changeSet ∧
    0 < w.fam.host.nowMs ∧ w.fam.host.nowMs ≤ a.plan.expiresMs ∧
    0 < a.plan.notice.blocks ∧ w.fam.host.height + a.plan.notice.blocks ≤ a.plan.changeSet.effective := by
  simpa only [matchesDraft, timely, Bool.and_eq_true, Bool.not_eq_true', beq_iff_eq,
    bne_iff_ne, decide_eq_true_eq, and_assoc] using (schedule_authority h).2.2.2.2

/-- A write of even the canonical bytes to the ordinary parameter after genesis
cannot give an otherwise ungranted network the required signed source. -/
theorem original_grant {c who a} {w w' : World Tables} (value : Option Nat)
    (h : (schedule c who a).run { w with fam := { w.fam with opaqueGrant := value } } =
      .ok ((), w')) :
    ∃ source, w.fam.original.grant = some source ∧ source.network = w.fam.host.network ∧
      source.signedGlobalGenesis = true ∧ source.directFrame = true ∧
      source.canonical = true ∧ source.uniqueAndVacant = true := by
  have issued : w.fam.original.grantReceipt = some w.fam.host.network :=
    (original_and_fresh h).2.2.2.1
  cases grant : w.fam.original.grant with
  | none => simp [Genesis.grantReceipt, grant] at issued
  | some source =>
    simp only [Genesis.grantReceipt, grant, bind, Option.bind] at issued
    split at issued
    · rename_i authorized
      simp only [Bool.and_eq_true, and_assoc] at authorized
      exact ⟨source, rfl, Option.some.inj issued, authorized.2⟩
    · contradiction

theorem full_support {c who a} {w w' : World Tables}
    (h : (schedule c who a).run w = .ok ((), w')) :
    a.plan.notice = w.fam.requiredNotice a.plan ∧
    validWindow a.plan.changeSet.effective w.fam.window = true ∧
    w'.fam.host.records a.plan.changeSet.id = some (row w.fam a.plan) ∧
    (row w.fam a.plan).window = w.fam.window ∧ w'.fam.marker = none ∧ w'.fam.receipt = some a := by
  obtain ⟨_, _, _, valid, notice, rfl⟩ := (schedule_ok ..).1 h
  exact ⟨notice, valid, by simp [recorded], rfl, rfl, rfl⟩

theorem no_other_authority {c who a} {w w' : World Tables}
    (h : (schedule c who a).run w = .ok ((), w')) :
    w'.fam.original = w.fam.original ∧ w'.fam.qualified = false ∧
    w'.fam.host.selection = w.fam.host.selection ∧ w'.fam.host.receipts = w.fam.host.receipts ∧
    w'.authz = w.authz ∧
    (∀ d cert, activeBootstrap d w'.fam.host = some cert → activeBootstrap d w.fam.host = some cert) ∧
    ∀ d next b, arm d next b w'.fam = none := by
  obtain ⟨_, _, gate, _⟩ := original_and_fresh h
  obtain ⟨_, _, _, _, _, rfl⟩ := (schedule_ok ..).1 h
  refine ⟨rfl, gate, rfl, rfl, rfl, ?_, ?_⟩
  · intro d cert active
    obtain ⟨held, named, global, ok, chain, network, due, r, stored, change, notice, width, status⟩ :=
      active_bootstrap_iff.mp active
    have other : cert.changeSet.id ≠ a.plan.changeSet.id := by
      intro same
      simp only [recorded, same, put_self, Option.some.injEq] at stored
      rw [← stored] at status
      simp [row] at status
    refine active_bootstrap_iff.mpr ⟨held, named, global, ok, chain, network, due, r, ?_, change, notice, width, status⟩
    simpa [recorded, put_ne other] using stored
  · intro d next b
    simp [arm, foundation, recorded]

isi "iroha.runtime.parliament_candidate_activation.schedule.v1" where
  rust := ["crates/iroha_core/src/runtime/parliament_candidate_activation.rs::impl Execute for ScheduleParliamentCandidateActivationV1",
    "crates/iroha_core/src/runtime/parliament_candidate_activation.rs::pub(super) fn validate_context(",
    "crates/iroha_core/src/runtime/taira_activation.rs::pub(crate) fn prepare_signed_boundary(",
    "crates/iroha_core/src/runtime/taira_activation.rs::impl<'a> Schedule<'a> {",
    "crates/iroha_core/src/runtime/taira_activation.rs::pub(crate) fn admitted_by_boundary(",
    "crates/iroha_core/src/state/parliament_candidate_testing.rs::pub(crate) fn candidate_grant_path(",
    "crates/iroha_core/src/state/parliament_candidate_testing.rs::pub(crate) fn arm_direct_parliament_candidate_testing(",
    "crates/iroha_core/src/state/parliament_candidate_testing.rs::pub(crate) fn consume_parliament_candidate_testing_parameter(",
    "crates/iroha_core/src/state/parliament_candidate_testing.rs::pub fn validate_genesis_output(",
    "crates/iroha_data_model/src/runtime/parliament_candidate_activation.rs::pub fn verify(",
    "crates/iroha_data_model/src/runtime/parliament_candidate_activation.rs::pub fn validate(",
    "crates/iroha_data_model/src/runtime/parliament_candidate_activation.rs::pub fn signing_bytes(",
    "crates/iroha_core/src/runtime.rs::fn draft_addition_for_selection(",
    "crates/iroha_core/src/runtime/catalog/parliament_runtime_enactment.rs::pub(super) fn draft_parliament_anonymous(",
    "crates/iroha_core/src/runtime/catalog/service_addition.rs::pub(super) fn draft_service_addition(",
    "crates/iroha_core/src/runtime/catalog/service_addition.rs::pub(super) fn draft_service_change(",
    "crates/iroha_core/src/runtime/change_set.rs::pub fn needs_disable_notice(",
    "crates/iroha_core/src/runtime/change_set.rs::pub fn notice_for(",
    "crates/iroha_core/src/runtime/change_set/anonymous.rs::pub(crate) fn require_global(",
    "crates/iroha_core/src/runtime/change_set/anonymous.rs::pub(crate) fn admit_proposal(",
    "crates/iroha_core/src/runtime/change_set/anonymous.rs::pub(crate) fn enact(",
    "crates/iroha_core/src/runtime/change_set/anonymous.rs::pub(super) fn upgrade_policy(",
    "crates/iroha_core/src/runtime/change_set/anonymous.rs::fn check_provenance(",
    "crates/iroha_core/src/runtime/change_set/anonymous.rs::fn id(",
    "crates/iroha_core/src/runtime/change_set/anonymous.rs::fn apply_checked(",
    "crates/iroha_core/src/runtime/change_set/anonymous.rs::fn admit(",
    "crates/iroha_core/src/runtime/change_set.rs::pub(super) fn checked_support_window(",
    "crates/iroha_core/src/runtime/change_set.rs::fn spartan_cutover("]
  model := schedule
  characterization := [schedule_ok]
  effects := [schedule_within]
  authority := [schedule_authority, original_and_fresh, original_grant, ordered_signatures,
    exact_addition]
  invariant := [full_support, no_other_authority]

end Iroha.Isi.Runtime.ChangeSets.Candidate
