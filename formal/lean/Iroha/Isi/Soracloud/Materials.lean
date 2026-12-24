import Iroha.Isi.Soracloud.ServiceEvents

/-!
# Service configuration and secret material

`SetSoracloudServiceConfig`, `DeleteSoracloudServiceConfig`, `SetSoracloudServiceSecret` and
`DeleteSoracloudServiceSecret`: one generation step per accepted delta, and the delta never removes
a material that the active revision or the baseline of its canary requires.
-/

namespace Iroha.Isi.Soracloud.Materials

structure Args where
  service : Nat
  name : Nat
  /-- `None` deletes. -/
  value : Option Nat
  /-- The signer is the authority's single signatory and its signature covers the payload. -/
  signed : AccountId → Bool
  /-- Canonical material name and value checks of the stored entry. -/
  fmtOk : Bool
  /-- Secret envelopes only: `SecretEnvelopeEncryptionV1::require_production_support`. -/
  encryption : Encryption

def putConfig (d : Deployment) (x : Args) (n g : Nat) : Deployment :=
  { d with
    configs := match x.value with
      | some v => mapPut d.configs x.name ⟨v, n⟩
      | none => mapDel d.configs x.name
    configGen := g }

def putSecret (d : Deployment) (x : Args) (n g : Nat) : Deployment :=
  { d with
    secrets := match x.value with
      | some v => mapPut d.secrets x.name ⟨v, n⟩
      | none => mapDel d.secrets x.name
    secretGen := g }

/-- The stored deployment together with its audit event. -/
def step (s : State) (d : Deployment) (action : ServiceAction) (n : Nat) : State :=
  s.commitService d (d.event action n s.env)

/-- `record_deployment_state` and `record_audit_event` accept the row. -/
def accepts (s : State) (d : Deployment) (b : Bundle) (action : ServiceAction) (n : Nat) : Bool :=
  d.matches b && (d.event action n s.env).valid

/-- `apply_service_config_mutation` and its audit event. -/
def config (a : AccountId) (x : Args) : Prog State Unit := do
  let w ← view
  require (serviceOp w a x.service .config) .unauthorized
  require (x.signed a) .verification
  let n ← expect w.fam.next .policy
  let d ← expect (w.fam.deployment x.service) .notFound
  let b ← expect (w.fam.activeBundle d) .notFound
  let g ← expect (addMax maxU64 d.configGen 1) .policy
  require (x.value.isSome || (mapGet d.configs x.name).isSome) .notFound
  require (b.materialsOk (putConfig d x n g).configs d.secrets) .policy
  require (w.fam.baselineReady (putConfig d x n g)) .policy
  require (x.fmtOk && accepts w.fam (putConfig d x n g) b .config n) .malformed
  setFam (step w.fam (putConfig d x n g) .config n)

/-- `apply_service_secret_mutation` and its audit event. -/
def secret (a : AccountId) (x : Args) : Prog State Unit := do
  let w ← view
  require (serviceOp w a x.service .secret) .unauthorized
  require (x.value.isNone || x.encryption.supported w.fam.svc.taira) .policy
  require (x.signed a) .verification
  let n ← expect w.fam.next .policy
  let d ← expect (w.fam.deployment x.service) .notFound
  let b ← expect (w.fam.activeBundle d) .notFound
  let g ← expect (addMax maxU64 d.secretGen 1) .policy
  require (x.value.isSome || (mapGet d.secrets x.name).isSome) .notFound
  require (b.materialsOk d.configs (putSecret d x n g).secrets) .policy
  require (w.fam.baselineReady (putSecret d x n g)) .policy
  require (x.fmtOk && accepts w.fam (putSecret d x n g) b .secret n) .malformed
  setFam (step w.fam (putSecret d x n g) .secret n)

def ConfigStep (a : AccountId) (x : Args) (w w' : W) : Prop :=
  serviceOp w a x.service .config = true ∧ x.signed a = true ∧
  ∃ n, w.fam.next = some n ∧ ∃ d, w.fam.deployment x.service = some d ∧
  ∃ b, w.fam.activeBundle d = some b ∧ ∃ g, addMax maxU64 d.configGen 1 = some g ∧
  (x.value.isSome = true ∨ (mapGet d.configs x.name).isSome = true) ∧
  b.materialsOk (putConfig d x n g).configs d.secrets = true ∧
  w.fam.baselineReady (putConfig d x n g) = true ∧
  x.fmtOk = true ∧ accepts w.fam (putConfig d x n g) b .config n = true ∧
  w' = { w with fam := step w.fam (putConfig d x n g) .config n }

def SecretStep (a : AccountId) (x : Args) (w w' : W) : Prop :=
  serviceOp w a x.service .secret = true ∧
  (x.value.isNone = true ∨ x.encryption.supported w.fam.svc.taira = true) ∧ x.signed a = true ∧
  ∃ n, w.fam.next = some n ∧ ∃ d, w.fam.deployment x.service = some d ∧
  ∃ b, w.fam.activeBundle d = some b ∧ ∃ g, addMax maxU64 d.secretGen 1 = some g ∧
  (x.value.isSome = true ∨ (mapGet d.secrets x.name).isSome = true) ∧
  b.materialsOk d.configs (putSecret d x n g).secrets = true ∧
  w.fam.baselineReady (putSecret d x n g) = true ∧
  x.fmtOk = true ∧ accepts w.fam (putSecret d x n g) b .secret n = true ∧
  w' = { w with fam := step w.fam (putSecret d x n g) .secret n }

theorem config_ok (a x) (w w' : W) :
    (config a x).run w = .ok ((), w') ↔ ConfigStep a x w w' := by
  isi_ok [config, ConfigStep]

theorem secret_ok (a x) (w w' : W) :
    (secret a x).run w = .ok ((), w') ↔ SecretStep a x w w' := by
  isi_ok [secret, SecretStep]

theorem config_within (a x) : (config a x).Within Effects.tables := by unfold config; effects
theorem secret_within (a x) : (secret a x).Within Effects.tables := by unfold secret; effects

/-- The config generation and the global sequence each advance by exactly one, the version, process
generation, lease and secrets are untouched, and the materials that the active revision and the
canary baseline require stay present. -/
theorem config_advance {a x} {w w' : W} (h : ConfigStep a x w w') :
    ∃ d d', w.fam.deployment x.service = some d ∧ w'.fam.deployment d.service = some d' ∧
      d'.configGen = d.configGen + 1 ∧ d'.secretGen = d.secretGen ∧ d'.version = d.version ∧
      d'.process = d.process ∧ d'.lease = d.lease ∧ w'.fam.seq = w.fam.seq + 1 ∧
      w.fam.baselineReady d' = true ∧
      ∃ b, w.fam.activeBundle d = some b ∧ b.materialsOk d'.configs d'.secrets = true := by
  obtain ⟨_, _, n, hn, d, hd, b, hb, g, hg, _, hm, hr, _, _, rfl⟩ := h
  refine ⟨d, putConfig d x n g, hd, ?_, (addMax_eq_some.1 hg).2, rfl, rfl, rfl, rfl,
    (State.next_eq hn).2, hr, b, hb, hm⟩
  rw [step, deployment_commit]; exact if_pos rfl

theorem secret_advance {a x} {w w' : W} (h : SecretStep a x w w') :
    ∃ d d', w.fam.deployment x.service = some d ∧ w'.fam.deployment d.service = some d' ∧
      d'.secretGen = d.secretGen + 1 ∧ d'.configGen = d.configGen ∧ d'.version = d.version ∧
      d'.process = d.process ∧ d'.lease = d.lease ∧ w'.fam.seq = w.fam.seq + 1 ∧
      w.fam.baselineReady d' = true ∧
      ∃ b, w.fam.activeBundle d = some b ∧ b.materialsOk d'.configs d'.secrets = true := by
  obtain ⟨_, _, _, n, hn, d, hd, b, hb, g, hg, _, hm, hr, _, _, rfl⟩ := h
  refine ⟨d, putSecret d x n g, hd, ?_, (addMax_eq_some.1 hg).2, rfl, rfl, rfl, rfl,
    (State.next_eq hn).2, hr, b, hb, hm⟩
  rw [step, deployment_commit]; exact if_pos rfl

/-- What readiness of the canary baseline says about one deployment row. -/
theorem baselineReady_spec {s : State} {d : Deployment} (h : s.baselineReady d = true)
    {r : Rollout} (hr : d.active = some r) {b : Bundle}
    (hb : s.svc.revisions d.service r.baseline = some b) : b.materialsOk d.configs d.secrets = true := by
  unfold State.baselineReady at h
  rw [hr] at h
  dsimp only at h
  rw [hb] at h
  exact h

/-- A deleted material cannot be deleted again. -/
theorem mapGet_mapDel {β : Type} (m : List (Nat × β)) (k : Nat) : mapGet (mapDel m k) k = none := by
  unfold mapGet mapDel
  rw [Option.map_eq_none_iff, List.find?_eq_none]
  intro x hx
  have := (List.mem_filter.1 hx).2
  simpa using this

namespace SetConfig
def exec (a : AccountId) (x : Args) (v : Nat) : Prog State Unit := config a { x with value := some v }
theorem ok (a x v) (w w' : W) : (exec a x v).run w = .ok ((), w') ↔
    ConfigStep a { x with value := some v } w w' := config_ok _ _ _ _
theorem within (a x v) : (exec a x v).Within Effects.tables := config_within _ _
theorem authority {a x v} {w w' : W} (h : (exec a x v).run w = .ok ((), w')) :
    serviceOp w a x.service .config = true ∧ x.signed a = true :=
  ⟨((ok ..).1 h).1, ((ok ..).1 h).2.1⟩
theorem advance {a x v} {w w' : W} (h : (exec a x v).run w = .ok ((), w')) :
    ∃ d d', w.fam.deployment x.service = some d ∧ w'.fam.deployment d.service = some d' ∧
      d'.configGen = d.configGen + 1 ∧ w'.fam.seq = w.fam.seq + 1 := by
  obtain ⟨d, d', h1, h2, h3, _, _, _, _, h4, _⟩ := config_advance ((ok ..).1 h)
  exact ⟨d, d', h1, h2, h3, h4⟩
end SetConfig

namespace DeleteConfig
def exec (a : AccountId) (x : Args) : Prog State Unit := config a { x with value := none }
theorem ok (a x) (w w' : W) : (exec a x).run w = .ok ((), w') ↔
    ConfigStep a { x with value := none } w w' := config_ok _ _ _ _
theorem within (a x) : (exec a x).Within Effects.tables := config_within _ _
theorem authority {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    serviceOp w a x.service .config = true ∧ x.signed a = true :=
  ⟨((ok ..).1 h).1, ((ok ..).1 h).2.1⟩
/-- The entry existed before and is gone afterwards; one that the active revision or the baseline of
its canary requires cannot be removed. -/
theorem removes {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    ∃ d d' b, w.fam.deployment x.service = some d ∧ (mapGet d.configs x.name).isSome = true ∧
      w'.fam.deployment d.service = some d' ∧ mapGet d'.configs x.name = none ∧
      w.fam.activeBundle d = some b ∧ x.name ∉ b.requiredConfigs ∧
      (∀ r base, d.active = some r → w.fam.svc.revisions d.service r.baseline = some base →
        x.name ∉ base.requiredConfigs) ∧
      d'.configGen = d.configGen + 1 ∧ w'.fam.seq = w.fam.seq + 1 := by
  obtain ⟨_, _, n, hn, d, hd, b, hb, g, hg, hv, hm, hr, _, _, rfl⟩ := (ok ..).1 h
  have hv : (mapGet d.configs x.name).isSome = true := by simpa using hv
  refine ⟨d, putConfig d { x with value := none } n g, b, hd, hv, ?_, mapGet_mapDel d.configs x.name, hb, ?_, ?_,
    (addMax_eq_some.1 hg).2, (State.next_eq hn).2⟩
  · rw [step, deployment_commit]; exact if_pos rfl
  · intro hr
    simp only [Bundle.materialsOk, Bool.and_eq_true, List.all_eq_true] at hm
    have := hm.1 _ hr
    simp [putConfig, mapGet_mapDel] at this
  · intro r base ha hbase hreq
    have hb := baselineReady_spec hr (show (putConfig d { x with value := none } n g).active = some r
      from ha) hbase
    simp only [Bundle.materialsOk, Bool.and_eq_true, List.all_eq_true] at hb
    have := hb.1 _ hreq
    simp [putConfig, mapGet_mapDel] at this
end DeleteConfig

namespace SetSecret
def exec (a : AccountId) (x : Args) (v : Nat) : Prog State Unit := secret a { x with value := some v }
theorem ok (a x v) (w w' : W) : (exec a x v).run w = .ok ((), w') ↔
    SecretStep a { x with value := some v } w w' := secret_ok _ _ _ _
theorem within (a x v) : (exec a x v).Within Effects.tables := secret_within _ _
theorem authority {a x v} {w w' : W} (h : (exec a x v).run w = .ok ((), w')) :
    serviceOp w a x.service .secret = true ∧ x.signed a = true :=
  ⟨((ok ..).1 h).1, ((ok ..).1 h).2.2.1⟩
/-- Only a supported envelope is stored, and the secret generation advances by one. -/
theorem advance {a x v} {w w' : W} (h : (exec a x v).run w = .ok ((), w')) :
    x.encryption.supported w.fam.svc.taira = true ∧ ∃ d d', w.fam.deployment x.service = some d ∧
      w'.fam.deployment d.service = some d' ∧ d'.secretGen = d.secretGen + 1 ∧
      w'.fam.seq = w.fam.seq + 1 := by
  have hs := (ok ..).1 h
  obtain ⟨d, d', h1, h2, h3, _, _, _, _, h4, _⟩ := secret_advance hs
  exact ⟨by simpa using hs.2.1, d, d', h1, h2, h3, h4⟩
end SetSecret

namespace DeleteSecret
def exec (a : AccountId) (x : Args) : Prog State Unit := secret a { x with value := none }
theorem ok (a x) (w w' : W) : (exec a x).run w = .ok ((), w') ↔
    SecretStep a { x with value := none } w w' := secret_ok _ _ _ _
theorem within (a x) : (exec a x).Within Effects.tables := secret_within _ _
theorem authority {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    serviceOp w a x.service .secret = true ∧ x.signed a = true :=
  ⟨((ok ..).1 h).1, ((ok ..).1 h).2.2.1⟩
/-- As for configuration: no secret of the active revision or of the canary baseline can go. -/
theorem removes {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    ∃ d d' b, w.fam.deployment x.service = some d ∧ (mapGet d.secrets x.name).isSome = true ∧
      w'.fam.deployment d.service = some d' ∧ mapGet d'.secrets x.name = none ∧
      w.fam.activeBundle d = some b ∧ x.name ∉ b.requiredSecrets ∧
      (∀ r base, d.active = some r → w.fam.svc.revisions d.service r.baseline = some base →
        x.name ∉ base.requiredSecrets) ∧
      d'.secretGen = d.secretGen + 1 ∧ w'.fam.seq = w.fam.seq + 1 := by
  obtain ⟨_, _, _, n, hn, d, hd, b, hb, g, hg, hv, hm, hr, _, _, rfl⟩ := (ok ..).1 h
  have hv : (mapGet d.secrets x.name).isSome = true := by simpa using hv
  refine ⟨d, putSecret d { x with value := none } n g, b, hd, hv, ?_, mapGet_mapDel d.secrets x.name, hb, ?_, ?_,
    (addMax_eq_some.1 hg).2, (State.next_eq hn).2⟩
  · rw [step, deployment_commit]; exact if_pos rfl
  · intro hr
    simp only [Bundle.materialsOk, Bool.and_eq_true, List.all_eq_true] at hm
    have := hm.2 _ hr
    simp [putSecret, mapGet_mapDel] at this
  · intro r base ha hbase hreq
    have hb := baselineReady_spec hr (show (putSecret d { x with value := none } n g).active = some r
      from ha) hbase
    simp only [Bundle.materialsOk, Bool.and_eq_true, List.all_eq_true] at hb
    have := hb.2 _ hreq
    simp [putSecret, mapGet_mapDel] at this
end DeleteSecret

isi "iroha.instruction.v1::soracloud::SetSoracloudServiceConfig" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::SetSoracloudServiceConfig {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn require_service_operation(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn apply_service_config_mutation(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn require_canary_baseline_materials(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn next_service_material_generation(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn verify_service_config_set_provenance(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn load_active_bundle(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn record_deployment_state(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn record_audit_event(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn next_soracloud_audit_sequence(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn ensure_soracloud_sequence_is_next(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn require_soracloud_permission(",
    "crates/iroha_data_model/src/soracloud/deployment.rs::pub fn validate_against_active_bundle("]
  model := SetConfig.exec
  characterization := [SetConfig.ok]
  effects := [SetConfig.within]
  authority := [SetConfig.authority]
  invariant := [SetConfig.advance]

isi "iroha.instruction.v1::soracloud::DeleteSoracloudServiceConfig" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::DeleteSoracloudServiceConfig {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn require_service_operation(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn apply_service_config_mutation(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn require_canary_baseline_materials(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn verify_service_config_delete_provenance(",
    "crates/iroha_data_model/src/soracloud/fhe.rs::pub fn validate_required_service_materials("]
  model := DeleteConfig.exec
  characterization := [DeleteConfig.ok]
  effects := [DeleteConfig.within]
  authority := [DeleteConfig.authority]
  invariant := [DeleteConfig.removes]

isi "iroha.instruction.v1::soracloud::SetSoracloudServiceSecret" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::SetSoracloudServiceSecret {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn require_service_operation(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn apply_service_secret_mutation(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn require_canary_baseline_materials(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn verify_service_secret_set_provenance("]
  model := SetSecret.exec
  characterization := [SetSecret.ok]
  effects := [SetSecret.within]
  authority := [SetSecret.authority]
  invariant := [SetSecret.advance]

isi "iroha.instruction.v1::soracloud::DeleteSoracloudServiceSecret" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::DeleteSoracloudServiceSecret {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn require_service_operation(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn apply_service_secret_mutation(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn require_canary_baseline_materials(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn verify_service_secret_delete_provenance("]
  model := DeleteSecret.exec
  characterization := [DeleteSecret.ok]
  effects := [DeleteSecret.within]
  authority := [DeleteSecret.authority]
  invariant := [DeleteSecret.removes]

end Iroha.Isi.Soracloud.Materials
