import Iroha.Isi.Soracloud.ModelWeights
import Iroha.Isi.Soracloud.UploadedModel

/-! # Model instructions: reachability and registration -/

namespace Iroha.Isi.Soracloud.Model
open Uploaded

/-- Every model registry command. -/
inductive Step : W → W → Prop
  | artifact {a x w w'} : (RegisterArtifact.exec a x).run w = .ok ((), w') → Step w w'
  | weight {a x w w'} : (RegisterWeight.exec a x).run w = .ok ((), w') → Step w w'
  | promote {a x w w'} : (Promote.exec a x).run w = .ok ((), w') → Step w w'
  | rollback {a x w w'} : (Rollback.exec a x).run w = .ok ((), w') → Step w w'
  | upload {a x w w'} : (Register.exec a x).run w = .ok ((), w') → Step w w'
  | finalize {a x w w'} : (Finalize.exec a x).run w = .ok ((), w') → Step w w'

theorem Step.safe {w w' : W} (h : Step w w') (hc : CurrentExists w.fam.models) :
    CurrentExists w'.fam.models ∧ w.fam.seq ≤ w'.fam.seq := by
  cases h with
  | artifact h =>
    obtain ⟨_, _, hs, hw, hr⟩ := RegisterArtifact.registers h
    refine ⟨fun k r v hk hv => ?_, by omega⟩
    rw [hw]; rw [hr] at hk; exact hc k r v hk hv
  | weight h =>
    obtain ⟨h1, h2, _⟩ := RegisterWeight.registers h hc
    exact ⟨h1, by omega⟩
  | promote h =>
    obtain ⟨h1, h2, _⟩ := Promote.promotes h hc
    exact ⟨h1, by omega⟩
  | rollback h =>
    obtain ⟨h1, h2, _⟩ := Rollback.rolls_back h hc
    exact ⟨h1, by omega⟩
  | upload h =>
    obtain ⟨_, _, _, _, _, _, _, v, hv, rfl⟩ := (Register.ok ..).1 h
    have hf := hv.frame
    refine ⟨?_, by show _ ≤ v.fam.seq; rw [hf]; exact Nat.le_refl _⟩
    show CurrentExists { v.fam.models with uploads := _ }
    rw [hf]; exact hc
  | finalize h =>
    obtain ⟨h1, h2, _⟩ := Finalize.finalizes h hc
    exact ⟨h1, by omega⟩

inductive Reach (w₀ : W) : W → Prop
  | refl : Reach w₀ w₀
  | step {w w'} : Reach w₀ w → Step w w' → Reach w₀ w'

/-- In every reachable state a registry's current version is a registered weight. -/
theorem Reach.safe {w₀ w : W} (h : Reach w₀ w) (h₀ : CurrentExists w₀.fam.models) :
    CurrentExists w.fam.models := by
  induction h with
  | refl => exact h₀
  | step _ hs ih => exact (hs.safe ih).1

isi "soracloud::RegisterSoracloudModelArtifact" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::RegisterSoracloudModelArtifact {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn verify_model_artifact_register_provenance(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn record_model_artifact(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn record_model_artifact_audit_event("]
  model := RegisterArtifact.exec
  characterization := [RegisterArtifact.ok]
  effects := [RegisterArtifact.within]
  authority := [RegisterArtifact.authority]
  invariant := [RegisterArtifact.registers, RegisterArtifact.no_replay]

isi "soracloud::RegisterSoracloudModelWeight" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::RegisterSoracloudModelWeight {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn verify_model_weight_register_provenance(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn record_model_weight_version(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn record_model_registry(",
    "crates/iroha_data_model/src/soracloud/deployment.rs::impl SoraModelWeightVersionRecordV1 {"]
  model := RegisterWeight.exec
  characterization := [RegisterWeight.ok]
  effects := [RegisterWeight.within]
  authority := [RegisterWeight.authority]
  invariant := [RegisterWeight.registers, RegisterWeight.no_replay]

isi "soracloud::PromoteSoracloudModelWeight" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::PromoteSoracloudModelWeight {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn require_model_weight_selection(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn require_active_sorafs_uploaded_model_pin(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn service_allows_uploaded_model_plane(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn verify_model_weight_promote_provenance(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn record_model_weight_version("]
  model := Promote.exec
  characterization := [Promote.ok]
  effects := [Promote.within]
  authority := [Promote.authority]
  invariant := [Promote.promotes]

isi "soracloud::RollbackSoracloudModelWeight" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::RollbackSoracloudModelWeight {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn require_model_weight_selection(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn require_active_sorafs_uploaded_model_pin(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn service_allows_uploaded_model_plane(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn verify_model_weight_rollback_provenance(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn validate_model_weight_reason("]
  model := Rollback.exec
  characterization := [Rollback.ok]
  effects := [Rollback.within]
  authority := [Rollback.authority]
  invariant := [Rollback.rolls_back]
  property := [Rollback.prior_promotion, Rollback.rejects_unpromoted]

isi "soracloud::RegisterSoracloudUploadedModelBundle" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::RegisterSoracloudUploadedModelBundle {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn require_active_sorafs_uploaded_model_pin(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn transfer_uploaded_model_amount(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn service_allows_uploaded_model_plane(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn resolve_fee_asset_definition_id(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn record_uploaded_model_bundle(",
    "crates/iroha_data_model/src/soracloud/deployment.rs::impl SoraUploadedModelBundleV1 {"]
  model := Register.exec
  characterization := [Register.ok]
  effects := [Register.within]
  authority := [Register.authority]
  conservation := [Register.conservation, Register.free_storage_counterexample]
  invariant := [Register.registers, Register.no_replay]

isi "soracloud::FinalizeSoracloudUploadedModelBundle" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::FinalizeSoracloudUploadedModelBundle {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn verify_uploaded_model_finalize_provenance(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn require_active_sorafs_uploaded_model_pin(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn record_model_artifact("]
  model := Finalize.exec
  characterization := [Finalize.ok]
  effects := [Finalize.within]
  authority := [Finalize.authority]
  invariant := [Finalize.finalizes, Finalize.no_replay]
  property := [Finalize.keeps_selection]

end Iroha.Isi.Soracloud.Model
