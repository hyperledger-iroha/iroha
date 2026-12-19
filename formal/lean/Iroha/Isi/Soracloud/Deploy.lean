import Iroha.Isi.Soracloud.Admit
import Iroha.Isi.Soracloud.ReconcileFacts

/-! # `DeploySoracloudService` -/

namespace Iroha.Isi.Soracloud.Deploy
open Admit

def exec (a : AccountId) (x : Args) : Prog State Unit := do
  preflight false a x
  let w ← view
  require (isAbsent x.precondition) .malformed
  expectNone (w.fam.deployment x.bundle.service) .alreadyExists
  expectNone (w.fam.svc.revisions x.bundle.service x.bundle.version) .alreadyExists
  let n ← expect w.fam.next .policy
  let cg ← expect (nextGen x.configs.isEmpty 0) .policy
  let sg ← expect (nextGen x.secrets.isEmpty 0) .policy
  require (x.bundle.materialsOk (x.mergeConfigs [] n) (x.mergeSecrets [] n)) .malformed
  let l ← expect (buildLease x.bundle none w.fam.env.height false) .arithmetic
  let v ← expect (buildVolumes x.bundle l none) .policy
  require (x.fmtOk && (deployRow x n cg sg l v).matches x.bundle) .malformed
  let s ← expect (placeDeploy (addRevision w.fam x.bundle (deployRow x n cg sg l v)) x.bundle) .policy
  require (admitEvent (deployRow x n cg sg l v) .deploy none n w.fam.env.height).valid .malformed
  setFam (log s (admitEvent (deployRow x n cg sg l v) .deploy none n w.fam.env.height))

def Step (a : AccountId) (x : Args) (w w' : W) : Prop :=
  Preflight false a x w ∧ isAbsent x.precondition = true ∧
  w.fam.deployment x.bundle.service = none ∧
  w.fam.svc.revisions x.bundle.service x.bundle.version = none ∧
  ∃ n, w.fam.next = some n ∧ ∃ cg, nextGen x.configs.isEmpty 0 = some cg ∧
  ∃ sg, nextGen x.secrets.isEmpty 0 = some sg ∧
  x.bundle.materialsOk (x.mergeConfigs [] n) (x.mergeSecrets [] n) = true ∧
  ∃ l, buildLease x.bundle none w.fam.env.height false = some l ∧
  ∃ v, buildVolumes x.bundle l none = some v ∧ x.fmtOk = true ∧
  (deployRow x n cg sg l v).matches x.bundle = true ∧
  ∃ s, placeDeploy (addRevision w.fam x.bundle (deployRow x n cg sg l v)) x.bundle = some s ∧
  (admitEvent (deployRow x n cg sg l v) .deploy none n w.fam.env.height).valid = true ∧
  w' = { w with fam := log s (admitEvent (deployRow x n cg sg l v) .deploy none n w.fam.env.height) }

theorem ok (a x) (w w' : W) : (exec a x).run w = .ok ((), w') ↔ Step a x w w' := by
  isi_ok [exec, Step, preflight_ok]

theorem within (a x) : (exec a x).Within Effects.tables := by
  unfold exec; effects [preflight_within]

theorem authority {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w.authz.holds a manage = true ∧ x.signed a = true :=
  ⟨((ok ..).1 h).1.1, ((ok ..).1 h).1.2.1⟩

theorem place_frame {s s' : State} {b : Bundle} (h : placeDeploy s b = some s') :
    s'.env = s.env ∧ s'.seq = s.seq ∧ s'.svc = s.svc ∧ s'.hf = s.hf ∧ s'.agents = s.agents ∧
      s'.models = s.models := by
  unfold placeDeploy at h
  split at h
  · exact reconcile_frame h
  · cases h; exact ⟨rfl, rfl, rfl, rfl, rfl, rfl⟩

/-- The first revision exists with process generation one, under the next sequence; a second deploy
of the same service is refused; nothing else of the service tables changes. -/
theorem creates {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w.fam.deployment x.bundle.service = none ∧ w'.fam.seq = w.fam.seq + 1 ∧
    w'.fam.svc.revisions x.bundle.service x.bundle.version = some x.bundle ∧
    (∃ d, w'.fam.deployment x.bundle.service = some d ∧ d.version = x.bundle.version ∧
      d.process = 1 ∧ d.revisions = 1 ∧ d.fhe = []) ∧
    ∀ k, k ≠ x.bundle.service → w'.fam.deployment k = w.fam.deployment k := by
  obtain ⟨_, _, hd, _, n, hn, cg, _, sg, _, _, l, _, v, _, _, _, s, hs, _, rfl⟩ := (ok ..).1 h
  obtain ⟨_, _, hsvc, _⟩ := place_frame hs
  have dep : ∀ k, (log s (admitEvent (deployRow x n cg sg l v) .deploy none n
      w.fam.env.height)).deployment k =
      if x.bundle.service = k then some (deployRow x n cg sg l v) else w.fam.deployment k := by
    intro k
    show s.svc.deployments.find? _ = _
    rw [hsvc]
    exact find_putDeployment _ _ _
  refine ⟨hd, (State.next_eq hn).2, ?_, ⟨deployRow x n cg sg l v, ?_, rfl, rfl, rfl, rfl⟩, ?_⟩
  · show s.svc.revisions _ _ = _
    rw [hsvc]; exact if_pos ⟨rfl, rfl⟩
  · rw [dep]; exact if_pos rfl
  · intro k hk; rw [dep]; exact if_neg (Ne.symm hk)

theorem no_second_deploy {a a' x y} {w w' w'' : W} (h : (exec a x).run w = .ok ((), w'))
    (e : y.bundle.service = x.bundle.service) : (exec a' y).run w' ≠ .ok ((), w'') := by
  intro h2
  obtain ⟨_, _, _, ⟨d, hd, _⟩, _⟩ := creates h
  have := (creates h2).1
  rw [e, hd] at this
  cases this

/-- The declared deposit and prepaid balance of a hosted lease are recorded without any transfer:
the ledger is untouched, whatever the bundle declares. -/
theorem prepaid_unbacked {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w'))
    (hp : x.bundle.plane = .http) : w'.ledger = w.ledger ∧
    ∃ d l, w'.fam.deployment x.bundle.service = some d ∧ d.lease = some l ∧
      l.prepaid = x.bundle.economics.prepaid ∧ l.deposit = x.bundle.economics.deposit := by
  obtain ⟨_, _, _, _, n, _, cg, _, sg, _, _, l, hl, v, _, _, _, s, hs, _, rfl⟩ := (ok ..).1 h
  obtain ⟨_, _, hsvc, _⟩ := place_frame hs
  refine ⟨rfl, deployRow x n cg sg l v, ?_⟩
  simp only [buildLease, hp, ne_eq, not_true_eq_false, if_false, Option.bind_none,
    Option.bind_eq_bind, Option.bind_eq_some_iff, Option.some.injEq] at hl
  obtain ⟨e, _, rfl⟩ := hl
  refine ⟨_, ?_, rfl, rfl, rfl⟩
  show s.svc.deployments.find? _ = _
  rw [hsvc]
  exact (find_putDeployment _ _ _).trans (if_pos rfl)

isi "soracloud::DeploySoracloudService" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::DeploySoracloudService {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn admit_bundle(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn enforce_service_mutation_precondition(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn verify_bundle_provenance(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn insert_admitted_bundle(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::pub(crate) fn refresh_hosted_lease_status(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::pub fn project_http_service_lease_state(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn build_http_service_lease_state(",
    "crates/iroha_data_model/src/soracloud/schema.rs::fn minimum_hosted_runtime_prepaid(",
    "crates/iroha_data_model/src/soracloud/schema.rs::fn validate_execution_plane_requirements(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn build_http_service_lease_volume_states(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn reconcile_inrou_service_placements(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn select_inrou_replica_placement(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn record_deployment_state(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn record_audit_event("]
  model := exec
  characterization := [ok]
  effects := [within]
  authority := [authority]
  conservation := [prepaid_unbacked]
  invariant := [creates, no_second_deploy]

end Iroha.Isi.Soracloud.Deploy
