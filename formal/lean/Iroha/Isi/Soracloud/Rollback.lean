import Iroha.Isi.Soracloud.Upgrade

/-! # `RollbackSoracloudService` -/

namespace Iroha.Isi.Soracloud.Rollback
open Admit

structure Args where
  service : Nat
  target : Nat
  /-- Signed exact current revision. -/
  precondition : Precondition
  signed : AccountId → Bool
  /-- Nonblank target and canonical stored text. -/
  fmtOk : Bool

def row (d : Deployment) (b : Bundle) (target n p : Nat) (l : Option Lease) : Deployment :=
  { d with
    version := target, serviceHash := b.serviceHash, containerHash := b.containerHash
    process := p, processSeq := n, active := none, lease := l, volumes := buildVolumes b l }

def targetAllowed (manager : Bool) (cur b : Bundle) : Bool :=
  Upgrade.termsAllowed manager cur b && cur.sameIdentity b

/-- `activate_retained_revision`: every way back to an admitted revision, signed or automatic, makes
the same checks of scope, support, identity, materials, budget and host capacity. -/
def activate (s : State) (manager : Bool) (d : Deployment) (target n : Nat) : Option Deployment := do
  let cur ← s.activeBundle d
  let b ← s.svc.revisions d.service target
  if targetAllowed manager cur b && b.supported s.svc.taira && b.materialsOk d.configs d.secrets then do
    let p ← Upgrade.nextProcess d.process
    let l ← Upgrade.switchLease s d b false
    some (row d b target n p l)
  else none

theorem activate_spec {s : State} {m : Bool} {d r : Deployment} {t n : Nat}
    (h : activate s m d t n = some r) :
    ∃ cur b p l, s.activeBundle d = some cur ∧ s.svc.revisions d.service t = some b ∧
      targetAllowed m cur b = true ∧ b.supported s.svc.taira = true ∧
      b.materialsOk d.configs d.secrets = true ∧ Upgrade.nextProcess d.process = some p ∧
      Upgrade.switchLease s d b false = some l ∧ r = row d b t n p l := by
  unfold activate at h
  simp only [Option.bind_eq_bind, Option.bind_eq_some_iff] at h
  obtain ⟨cur, hc, b, hb, h⟩ := h
  split at h
  · rename_i hok
    simp only [Bool.and_eq_true] at hok
    simp only [Option.bind_eq_some_iff, Option.some.injEq] at h
    obtain ⟨p, hp, l, hl, rfl⟩ := h
    exact ⟨cur, b, p, l, hc, hb, hok.1.1, hok.1.2, hok.2, hp, hl, rfl⟩
  · cases h

/-- An explicit rollback also forgets the last rollout. -/
def settled (r : Deployment) : Deployment := { r with last := none }

def event (d : Deployment) (old n : Nat) (env : Env) : ServiceEvent :=
  { d.event .rollback n env with fromVersion := some old, lease := d.lease }

def after (s : State) (d' : Deployment) (old n : Nat) : State :=
  s.commitService d' (event d' old n s.env)

def exec (a : AccountId) (x : Args) : Prog State Unit := do
  let w ← view
  require (serviceOp w a x.service .release) .unauthorized
  require (x.signed a) .verification
  let d ← expect (w.fam.deployment x.service) .notFound
  require (exactMatches x.precondition d) .policy
  require x.fmtOk .malformed
  require (x.target != d.version) .policy
  let n ← expect w.fam.next .policy
  let r ← expect (activate w.fam (w.authz.holds a manage) d x.target n) .policy
  let b ← expect (w.fam.svc.revisions d.service x.target) .notFound
  require ((settled r).matches b) .malformed
  require (event (settled r) d.version n w.fam.env).valid .malformed
  let placed ← expect (placeUpgrade (after w.fam (settled r) d.version n) b d.version) .policy
  setFam placed

def Step (a : AccountId) (x : Args) (w w' : W) : Prop :=
  serviceOp w a x.service .release = true ∧ x.signed a = true ∧
  ∃ d, w.fam.deployment x.service = some d ∧ exactMatches x.precondition d = true ∧
  x.fmtOk = true ∧ (x.target != d.version) = true ∧ ∃ n, w.fam.next = some n ∧
  ∃ r, activate w.fam (w.authz.holds a manage) d x.target n = some r ∧
  ∃ b, w.fam.svc.revisions d.service x.target = some b ∧ (settled r).matches b = true ∧
  (event (settled r) d.version n w.fam.env).valid = true ∧
  ∃ placed, placeUpgrade (after w.fam (settled r) d.version n) b d.version = some placed ∧
  w' = { w with fam := placed }

theorem ok (a x) (w w' : W) : (exec a x).run w = .ok ((), w') ↔ Step a x w w' := by
  isi_ok [exec, Step]

theorem within (a x) : (exec a x).Within Effects.tables := by unfold exec; effects

theorem authority {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    serviceOp w a x.service .release = true ∧ x.signed a = true :=
  ⟨((ok ..).1 h).1, ((ok ..).1 h).2.1⟩

theorem find_service {s : State} {k : Nat} {d : Deployment} (h : s.deployment k = some d) :
    d.service = k := by
  have := List.find?_some (show s.svc.deployments.find? _ = some d from h)
  simpa using this

/-- A rollback re-activates an admitted revision under a new process generation, the revision count
and the material generations unchanged, and clears the rollout. -/
theorem advances {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    ∃ d d', w.fam.deployment x.service = some d ∧ w'.fam.deployment x.service = some d' ∧
      d'.version = x.target ∧ x.target ≠ d.version ∧ d'.process = d.process + 1 ∧
      d'.revisions = d.revisions ∧ d'.configGen = d.configGen ∧ d'.secretGen = d.secretGen ∧
      d'.active = none ∧ w'.fam.seq = w.fam.seq + 1 ∧ w'.fam.svc.revisions = w.fam.svc.revisions := by
  obtain ⟨_, _, d, hd, _, _, hne, n, hn, r, hr, _, _, _, _, placed, hs, rfl⟩ := (ok ..).1 h
  obtain ⟨_, b, p, l, _, _, _, _, _, hp, _, rfl⟩ := activate_spec hr
  obtain ⟨_, hseq, hsvc, _⟩ := Upgrade.place_frame hs
  have hrev := congrArg ServiceTables.revisions hsvc
  refine ⟨d, settled (row d b x.target n p l), hd, ?_, rfl, by simpa using hne,
    (Upgrade.nextProcess_eq hp).2, rfl, rfl, rfl, rfl, hseq.trans (State.next_eq hn).2, hrev⟩
  change placed.svc.deployments.find? _ = _
  rw [hsvc]
  exact (find_putDeployment _ _ _).trans (if_pos (find_service hd))

/-- A rollback starts only from the exact revision, process and material generations that its
signature names. -/
theorem names_current {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    ∃ d, w.fam.deployment x.service = some d ∧ exactMatches x.precondition d = true := by
  obtain ⟨_, _, d, hd, he, _⟩ := (ok ..).1 h
  exact ⟨d, hd, he⟩

/-- The same signed rollback never runs twice in a row: the first run ends the process it names. -/
theorem no_replay {a a' x} {w w' w'' : W} (h : (exec a x).run w = .ok ((), w')) :
    (exec a' x).run w' ≠ .ok ((), w'') := by
  intro h2
  obtain ⟨d, d', hd, hd', _, _, hp, _⟩ := advances h
  obtain ⟨d₁, h₁, e₁⟩ := names_current h
  obtain ⟨d₂, h₂, e₂⟩ := names_current h2
  rw [hd] at h₁
  rw [hd'] at h₂
  cases h₁
  cases h₂
  have := exactMatches_process e₁ e₂
  omega

/-- The lease incarnation, reporting epoch, settled usage and checkpoints survive a rollback. -/
theorem lease_kept {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w'))
    {d : Deployment} (hd : w.fam.deployment x.service = some d) {l : Lease}
    (hl : d.lease = some l) {b : Bundle} (hb : w.fam.svc.revisions d.service x.target = some b)
    (hp : b.plane = .http) :
    ∃ d' l', w'.fam.deployment x.service = some d' ∧ d'.lease = some l' ∧ l'.started = l.started ∧
      l'.epoch = l.epoch ∧ l'.settled = l.settled ∧ l'.checkpoints = l.checkpoints ∧
      l'.prepaid = l.prepaid ∧ l'.expires = l.expires := by
  obtain ⟨_, _, d₀, hd₀, _, _, _, n, _, r, hr, _, _, _, _, placed, hs, rfl⟩ := (ok ..).1 h
  rw [hd] at hd₀; cases hd₀
  obtain ⟨_, b₀, p, l₀, _, hb₀, _, _, _, _, hl₀, rfl⟩ := activate_spec hr
  rw [hb] at hb₀; cases hb₀
  obtain ⟨l', rfl, a1, a2, a3, a4, _, _, _, _, a6, a7⟩ := buildLease_keeps hl hp (Upgrade.switchLease_ok hl₀).1
  obtain ⟨_, _, hsvc, _⟩ := Upgrade.place_frame hs
  refine ⟨settled (row d b x.target n p (some l')), l', ?_, rfl, a1, a2, a3, a4, a6, a7⟩
  change placed.svc.deployments.find? _ = _
  rw [hsvc]
  exact (find_putDeployment _ _ _).trans (if_pos (find_service hd))

/-- A hosted rollback uses the same carry-then-reconcile operation as an upgrade.
No placement can refer to an abandoned deployment. -/
theorem placements_current {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w'))
    {b : Bundle} (hb : w.fam.svc.revisions x.service x.target = some b) (hh : hosted b = true) :
    PlacementsCurrent w'.fam := by
  obtain ⟨_, _, d, hd, _, _, _, _, _, _, _, b₀, hb₀, _, _, _, hs, rfl⟩ := (ok ..).1 h
  rw [find_service hd, hb] at hb₀
  cases hb₀
  unfold placeUpgrade at hs
  rw [if_pos hh, Option.bind_eq_some_iff] at hs
  obtain ⟨_, _, hr⟩ := hs
  exact reconcile_current hr

/-- Health observations never follow a rollback across revisions. -/
theorem runtime_cleared {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w'.fam.svc.runtime x.service = none := by
  obtain ⟨_, _, d, hd, _, _, _, _, _, r, hr, _, _, _, _, placed, hs, rfl⟩ := (ok ..).1 h
  obtain ⟨_, _, _, _, _, _, _, _, _, _, _, rfl⟩ := activate_spec hr
  obtain ⟨_, _, hsvc, _⟩ := Upgrade.place_frame hs
  change placed.svc.runtime x.service = none
  rw [hsvc]
  change upd w.fam.svc.runtime d.service none x.service = none
  rw [find_service hd, upd_same]

/-- Returning to a prior revision requires the same reservation checks as an upgrade. -/
theorem capacity_checked {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    ∃ d b l, w.fam.deployment x.service = some d ∧ w.fam.svc.revisions d.service x.target = some b ∧
      buildLease b (some d) w.fam.env.height false = some l ∧ Upgrade.capacity w.fam d b l = true := by
  obtain ⟨_, _, d, hd, _, _, _, _, _, _, hr, _⟩ := (ok ..).1 h
  obtain ⟨_, b, _, l, _, hb, _, _, _, _, hl, _⟩ := activate_spec hr
  exact ⟨d, b, l, hd, hb, Upgrade.switchLease_ok hl⟩

isi "soracloud::RollbackSoracloudService" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::RollbackSoracloudService {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn enforce_service_mutation_precondition(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn activate_retained_revision(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn build_http_service_lease_volume_states(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn require_inrou_revision_capacity(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn exact_inrou_placement_host_is_eligible(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn checked_inrou_host_reservation_usage(",
    "crates/iroha_core/src/soracloud_runtime.rs::pub fn validate_inrou_revision_reporter_capacity(",
    "crates/iroha_data_model/src/soracloud/schema.rs::pub fn requires_reporting_rollover_for_revision(",
    "crates/iroha_core/src/soracloud_runtime.rs::pub fn resolve_reserved_inrou_placement_record(",
    "crates/iroha_core/src/soracloud_runtime.rs::fn inrou_placement_record_at(",
    "crates/iroha_core/src/soracloud_runtime.rs::pub fn inrou_bundle_per_replica_storage_bytes(",
    "crates/iroha_data_model/src/soracloud/schema.rs::pub fn egress_window_for_slot(",
    "crates/iroha_data_model/src/soracloud/schema.rs::pub fn has_revision_egress(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn require_service_operation(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn enforce_service_release_scope(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn verify_rollback_provenance(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn load_admitted_bundle(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn next_service_process_generation(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::pub(crate) fn refresh_hosted_lease_status(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::pub fn project_http_service_lease_state(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn build_http_service_lease_state(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn record_deployment_state(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn carry_inrou_placement_across_revision_change(",
    "crates/iroha_core/src/runtime/catalog/additions.rs::pub const INROU_WATERMARKS:",
    "crates/iroha_core/src/runtime/catalog/single_rebind.rs::pub(crate) fn inrou_watermarks_enabled(",
    "crates/iroha_core/src/runtime/catalog/single_rebind.rs::fn selected(",
    "crates/iroha_core/src/runtime/catalog/single_rebind.rs::fn checked_binding<'a>(",
    "crates/iroha_core/src/runtime/catalog.rs::pub fn native_module(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn reconcile_inrou_service_placements(",
    "crates/iroha_core/src/soracloud_runtime.rs::pub fn validate_soracloud_service_revision_identity("]
  model := exec
  characterization := [ok]
  effects := [within]
  authority := [authority]
  invariant := [advances, names_current, no_replay, lease_kept, capacity_checked]
  property := [placements_current, runtime_cleared]

end Iroha.Isi.Soracloud.Rollback
