import Iroha.Core.Witness
import Iroha.Isi.Soracloud.Witness
import Iroha.Isi.Soracloud.Deploy
import Iroha.Isi.Soracloud.Rollback
import Iroha.Isi.Soracloud.RolloutStep
import Iroha.Isi.Soracloud.Materials
import Iroha.Isi.Soracloud.StateMutation
import Iroha.Isi.Soracloud.Decryption
import Iroha.Isi.Soracloud.Fhe
import Iroha.Isi.Soracloud.Receipts

/-! Success witnesses of the service instructions of Soracloud, on the base world of
`Iroha.Isi.Soracloud.Witness`: alice, who holds `CanManageSoracloud`, manages deterministic service 7,
whose revision 1 is deployed. Signatures and canonical-text checks accept (the `signed` and `fmtOk`
fields). Each world is the model's own successor of the previous instruction. -/

namespace Iroha.Isi.Witness.Soracloud
open Iroha Iroha.Isi.Soracloud Iroha.Isi.Soracloud.Witness

def after {σ : Type} (p : Prog σ Unit) (w : World σ) : World σ :=
  match p.run w with
  | .ok (_, w') => w'
  | .error _ => w

/-! ## Deploy, upgrade, roll out, roll back -/

/-- A new deterministic service 8. -/
def deployArgs : Admit.Args :=
  { bundle := { bundle 1 with service := 8 }, configs := [], secrets := [], precondition := .absent
    signed := fun _ => true, fmtOk := true }

theorem deploy_succeeds : (Deploy.exec alice deployArgs).succeeds world = true := by decide +kernel
witness "soracloud::DeploySoracloudService" := deploy_succeeds

theorem upgradeService_succeeds : (Upgrade.exec alice upgradeArgs).succeeds world = true := by decide +kernel
witness "soracloud::UpgradeSoracloudService" := upgradeService_succeeds

/-- A release-only maintainer can upgrade its service without a platform grant. -/
def maintainer : AccountId := ⟨2⟩

def releaseWorld : W :=
  { world with authz := { world.authz with direct := fun a =>
      if a = maintainer then [ServiceOperation.release.token 7] else world.authz.direct a } }

theorem scoped_release_succeeds :
    (Upgrade.exec maintainer upgradeArgs).succeeds releaseWorld = true := by decide +kernel

theorem scoped_release_limits :
    (Deploy.exec maintainer deployArgs).succeeds releaseWorld = false ∧
    (Upgrade.exec maintainer { upgradeArgs with configs := [(4, 5)] }).succeeds releaseWorld = false ∧
    (Upgrade.exec maintainer { upgradeArgs with bundle := { bundle 2 with resourcesId := 2 } }).succeeds
      releaseWorld = false ∧
    serviceOp releaseWorld maintainer 7 .secret = false ∧ serviceOp releaseWorld maintainer 7 .state = false ∧
    serviceOp releaseWorld maintainer 8 .release = false := by decide +kernel

theorem restricted_release_denied :
    (Upgrade.exec maintainer upgradeArgs).succeeds
      { releaseWorld with fam := { state with env := { env with servicePermissionActive := false } } } =
        false := by decide +kernel

def upgraded : W := after (Upgrade.exec alice upgradeArgs) world

/-- Roll service 7 back from revision 2 to revision 1. The signature names revision 2 exactly. -/
def rollbackArgs : Rollback.Args := ⟨7, 1, .exact true 2 2 2 2 0 0, fun _ => true, true⟩

theorem rollback_succeeds : (Rollback.exec alice rollbackArgs).succeeds upgraded = true := by
  decide +kernel
witness "soracloud::RollbackSoracloudService" := rollback_succeeds

/-- A rollback that names an earlier process, or runs a second time, is refused. -/
theorem stale_rollback_refused :
    (Rollback.exec alice { rollbackArgs with precondition := .exact true 2 2 2 1 0 0 }).succeeds
      upgraded = false ∧
    (Rollback.exec alice rollbackArgs).succeeds (after (Rollback.exec alice rollbackArgs) upgraded) =
      false := by decide +kernel

/-- A canary upgrade at 50 percent traffic, then promoted to 100 percent. -/
def canaryArgs : Admit.Args :=
  { upgradeArgs with bundle := { bundle 2 with canary := 50, maxFailures := 2 } }

def canarying : W := after (Upgrade.exec alice canaryArgs) world

theorem advance_succeeds : (Advance.exec alice ⟨7, 5, 5, true, some 100, fun _ => true, true⟩).succeeds
    canarying = true := by decide +kernel
witness "soracloud::AdvanceSoracloudRollout" := advance_succeeds

/-- The same state with its block clock at `ms`. -/
def atMs (w : W) (ms : Nat) : W :=
  { w with fam := { w.fam with env := { w.fam.env with rawMs := ms } } }

def unhealthy (expected : Nat) : Advance.Args :=
  ⟨7, 5, expected, false, none, fun _ => true, true⟩

/-- The canary after one unhealthy step. -/
def failedOnce : W := after (Advance.exec alice (unhealthy 5)) canarying

/-- The active version after a second unhealthy step that comes `ms` after the first one. -/
def versionAfter (ms : Nat) : Option Nat :=
  ((after (Advance.exec alice (unhealthy 6)) (atMs failedOnce (1000 + ms))).fam.deployment 7).map
    (·.version)

/-- Two failures inside the 60 second window return the canary to its baseline. A second failure
after the window starts a new run, and a repeated step is refused. -/
theorem health_window : versionAfter 60000 = some 1 ∧ versionAfter 60001 = some 2 ∧
    (Advance.exec alice (unhealthy 6)).succeeds (atMs failedOnce 61001) = true ∧
    (Advance.exec alice (unhealthy 5)).succeeds failedOnce = false := by decide +kernel

/-- A canary that no longer requires material 3, which its baseline still needs. -/
def materialCanary : W :=
  after (Upgrade.exec alice canaryArgs)
    { world with fam := { state with svc := { state.svc with
        revisions := fun s v =>
          if s = 7 ∧ v = 1 then some { bundle 1 with requiredConfigs := [3] } else none
        deployments := [{ deployment with configs := [(3, ⟨9, 1⟩)] }] } } }

theorem baseline_material_protected :
    (materialCanary.fam.deployment 7).map (·.version) = some 2 ∧
    (Materials.DeleteConfig.exec alice ⟨7, 3, none, fun _ => true, true, .plaintext⟩).succeeds
      materialCanary = false := by decide +kernel

def routed (b : Bundle) (t : Nat) : Bundle := { b with route := some ⟨true, t, 0⟩ }

/-- Service 7 holds public route 5. -/
def routeHeld : W :=
  { world with fam := { state with svc := { state.svc with
      revisions := fun s v => if s = 7 ∧ v = 1 then some (routed (bundle 1) 5) else none } } }

/-- Another service cannot claim a public route that a running service holds. -/
theorem claimed_route_refused :
    (Deploy.exec alice { deployArgs with bundle := routed deployArgs.bundle 5 }).succeeds routeHeld =
      false ∧
    (Deploy.exec alice { deployArgs with bundle := routed deployArgs.bundle 6 }).succeeds routeHeld =
      true := by decide +kernel

/-! ## Configuration and secrets -/

def mat : Materials.Args := ⟨7, 1, none, fun _ => true, true, .plaintext⟩

theorem setConfig_succeeds : (Materials.SetConfig.exec alice mat 5).succeeds world = true := by
  decide +kernel
witness "iroha.instruction.v1::soracloud::SetSoracloudServiceConfig" := setConfig_succeeds

theorem setSecret_succeeds : (Materials.SetSecret.exec alice mat 5).succeeds world = true := by
  decide +kernel
witness "iroha.instruction.v1::soracloud::SetSoracloudServiceSecret" := setSecret_succeeds

def withMaterials : W :=
  after (Materials.SetSecret.exec alice mat 5) (after (Materials.SetConfig.exec alice mat 5) world)

theorem deleteConfig_succeeds : (Materials.DeleteConfig.exec alice mat).succeeds withMaterials = true := by
  decide +kernel
witness "iroha.instruction.v1::soracloud::DeleteSoracloudServiceConfig" := deleteConfig_succeeds

theorem deleteSecret_succeeds : (Materials.DeleteSecret.exec alice mat).succeeds withMaterials = true := by
  decide +kernel
witness "iroha.instruction.v1::soracloud::DeleteSoracloudServiceSecret" := deleteSecret_succeeds

/-! ## Service with bindings, handlers and an FHE policy -/

def rich : Bundle :=
  { bundle 1 with
    bindings := [⟨1, .client, .readWrite, 5, 100, 1000⟩, ⟨2, .plaintext, .readWrite, 6, 100, 1000⟩,
      ⟨3, .fhe, .readWrite, 7, 100, 1000⟩]
    handlers := [⟨10, .query, 3⟩] }

/-- Services receive the Taira flag from chain identity and the public key from the fixture. -/
def chainWorld (taira : Bool) : W :=
  { world with
    authz := ⟨fun a => if a = alice then [manage, governFhe 7 4] else [], fun _ => [], fun _ => none⟩
    fam := { state with svc := { state.svc with
      taira := taira
      revisions := fun s v => if s = 7 ∧ v = 1 then some rich else none } } }

def ref1 : Fhe.Revoke.Args := ⟨7, 4, 1, 55, true, fun _ => true⟩
def ref2 : Fhe.Revoke.Args := { ref1 with version := 2, digest := 56 }
def fixture : FheMaterial := ⟨41, true, true, true, true, true, 100⟩
def register : Fhe.Change.Args := ⟨ref1, true, 1, 55, fixture⟩
def rotate : Fhe.Change.Args := { register with version := 2, digest := 56 }

theorem register_succeeds :
    (Fhe.Register.exec alice register).succeeds (chainWorld true) = true := by decide +kernel
witness "soracloud::RegisterSoracloudFhePolicy" := register_succeeds

def richWorld : W := after (Fhe.Register.exec alice register) (chainWorld true)
def forRotation : W :=
  { richWorld with fam := { richWorld.fam with env := { env with txHash := some 10 } } }

theorem rotate_succeeds :
    (Fhe.Rotate.exec alice rotate).succeeds forRotation = true := by decide +kernel
witness "soracloud::RotateSoracloudFhePolicy" := rotate_succeeds

def rotated : W := after (Fhe.Rotate.exec alice rotate) forRotation

def cipher : StateMutation.Args :=
  { service := 7, binding := 3, key := 9, payload := some (10, 77), declaredSize := some 10
    encryption := .fhe, governance := 8, fheBound := some ⟨41, true, 2⟩
    ciphertextOk := true, openingsOk := true, backendOk := true
    signed := fun _ => true, fmtOk := true, prefixOk := fun _ => true }

theorem ciphertext_admitted :
    (StateMutation.exec alice cipher).succeeds rotated = true := by decide +kernel

def admitted : W := after (StateMutation.exec alice cipher) rotated

def runArgs : Fhe.Run.Args :=
  { ref := ref2, binding := 3, inputs := [⟨9, 10, 77⟩], key := 10, prefixOk := fun _ => true
    specOk := fun _ => true, keysOk := fun _ => true, evaluate := fun _ _ => some ⟨12, 99, 3⟩ }

theorem run_succeeds : (Fhe.Run.exec alice runArgs).succeeds admitted = true := by decide +kernel
witness "soracloud::RunSoracloudFheJob" := run_succeeds

theorem output_linked_to_rotation :
    (StateMutation.lookup (after (Fhe.Run.exec alice runArgs) admitted).fam.svc.entries (7, 3, 10)).map
      (fun e => (e.linkage, e.commitment, e.fheBound)) = some (10, 99, some ⟨41, true, 3⟩) := by
  decide +kernel

theorem production_closed :
    (Fhe.Register.exec alice register).succeeds (chainWorld false) = false ∧
    (StateMutation.exec alice cipher).succeeds (chainWorld false) = false ∧
    (Fhe.Run.exec alice runArgs).succeeds (chainWorld false) = false ∧
    (Fhe.Rotate.exec alice rotate).succeeds (chainWorld false) = false := by decide +kernel

theorem material_rejections :
    (Fhe.Register.exec alice { register with material := { fixture with publicKey := 42 } }).succeeds
      (chainWorld true) = false ∧
    (Fhe.Register.exec alice register).succeeds richWorld = false ∧
    (Fhe.Rotate.exec alice { rotate with version := 3 }).succeeds forRotation = false ∧
    (Fhe.Rotate.exec alice rotate).succeeds rotated = false := by decide +kernel

theorem proof_rejections :
    (StateMutation.exec alice { cipher with openingsOk := false }).succeeds rotated = false ∧
    (StateMutation.exec alice { cipher with backendOk := false }).succeeds rotated = false ∧
    (StateMutation.exec alice { cipher with fheBound := some ⟨41, false, 2⟩ }).succeeds rotated = false := by
  decide +kernel

theorem unproved_not_consumed :
    (StateMutation.exec alice { cipher with fheBound := none }).succeeds rotated = true ∧
    (Fhe.Run.exec alice runArgs).succeeds
      (after (StateMutation.exec alice { cipher with fheBound := none }) rotated) = false := by
  decide +kernel

theorem job_rejections :
    (Fhe.Run.exec alice { runArgs with ref := ref1 }).succeeds admitted = false ∧
    (Fhe.Run.exec alice { runArgs with ref := { ref2 with digest := 55 } }).succeeds admitted = false ∧
    (Fhe.Run.exec alice { runArgs with inputs := [⟨9, 10, 76⟩] }).succeeds admitted = false ∧
    (Fhe.Run.exec alice { runArgs with evaluate := fun _ _ => some ⟨101, 99, 3⟩ }).succeeds admitted =
      false ∧
    (Fhe.Run.exec alice runArgs).succeeds (after (Fhe.Revoke.exec alice ref2) admitted) = false := by
  decide +kernel

theorem mutate_succeeds : (StateMutation.exec alice ⟨7, 2, 9, some (10, 77), some 10, .plaintext, 0,
    none, false, false, false, fun _ => true, true, fun _ => true⟩).succeeds richWorld = true := by decide +kernel
witness "soracloud::MutateSoracloudState" := mutate_succeeds

def request : Decryption.Request := ⟨1, 1, 1, 50, 2, true, false, false, true, 4⟩
def policy : Decryption.Policy := ⟨1, 100, 2, true, false, true, 3⟩

def fheRequest : Decryption.Args :=
  ⟨7, policy, { request with binding := 3 }, fun _ => true, fun _ => true⟩

theorem chain_qualification :
    rich.supported false = false ∧ rich.supported true = true ∧
    (Materials.SetSecret.exec alice { mat with encryption := .fhe } 5).succeeds
      (chainWorld false) = false ∧
    (Materials.SetSecret.exec alice { mat with encryption := .fhe } 5).succeeds
      (chainWorld true) = true ∧
    (Decryption.exec alice fheRequest).succeeds (chainWorld false) = false ∧
    (Decryption.exec alice fheRequest).succeeds (chainWorld true) = true := by
  decide +kernel

theorem decryption_succeeds : (Decryption.exec alice ⟨7, policy, request, fun _ => true, fun _ => true⟩).succeeds
    richWorld = true := by decide +kernel
witness "soracloud::RecordSoracloudDecryptionRequest" := decryption_succeeds

theorem fheRevoke_succeeds : (Fhe.Revoke.exec alice ⟨7, 4, 1, 55, true, fun _ => true⟩).succeeds
    richWorld = true := by decide +kernel
witness "soracloud::RevokeSoracloudFhePolicy" := fheRevoke_succeeds

theorem setRuntime_succeeds : (Receipts.SetRuntime.exec alice ⟨⟨7, 1, 0, 100, 1⟩, true⟩).succeeds
    richWorld = true := by decide +kernel
witness "soracloud::SetSoracloudRuntimeState" := setRuntime_succeeds

/-- A release grant alone cannot report runtime state. Even a manager must name the active
revision and its admitted bundle, with load at most 10,000 basis points. -/
theorem setRuntime_rejections :
    (Receipts.SetRuntime.exec maintainer ⟨runtimeRow, true⟩).succeeds releaseWorld = false ∧
    (Receipts.SetRuntime.exec alice ⟨runtimeRow, true⟩).succeeds upgraded = false ∧
    (Receipts.SetRuntime.exec alice ⟨{ runtimeRow with bundleHash := 2 }, true⟩).succeeds world = false ∧
    (Receipts.SetRuntime.exec alice ⟨{ runtimeRow with loadBps := 10001 }, true⟩).succeeds world = false := by
  decide +kernel

/-- A certified query receipt of handler 10. -/
def receipt : Receipt := ⟨1, 7, 1, 10, .query, 3, none, none, 0⟩

theorem receipt_succeeds : (Receipts.RecordReceipt.exec alice ⟨receipt, true, true⟩).succeeds richWorld = true := by
  decide +kernel
witness "soracloud::RecordSoracloudRuntimeReceipt" := receipt_succeeds

end Iroha.Isi.Witness.Soracloud
