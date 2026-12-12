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

/-- Roll service 7 back from revision 2 to revision 1. -/
theorem rollback_succeeds : (Rollback.exec alice ⟨7, 1, fun _ => true, true⟩).succeeds upgraded = true := by
  decide +kernel
witness "soracloud::RollbackSoracloudService" := rollback_succeeds

/-- A canary upgrade at 50 percent traffic, then promoted to 100 percent. -/
def canaryArgs : Admit.Args :=
  { upgradeArgs with bundle := { bundle 2 with canary := 50, maxFailures := 2 } }

def canarying : W := after (Upgrade.exec alice canaryArgs) world

theorem advance_succeeds : (Advance.exec alice ⟨7, 5, true, some 100, fun _ => true, true⟩).succeeds
    canarying = true := by decide +kernel
witness "soracloud::AdvanceSoracloudRollout" := advance_succeeds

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
    bindings := [⟨1, .client, .readWrite, 5, 100, 1000⟩, ⟨2, .plaintext, .readWrite, 6, 100, 1000⟩]
    handlers := [⟨10, .query, 3⟩] }

/-- FHE policy 4 has one active version, admitted at digest 55. -/
def richDeployment : Deployment := { deployment with fhe := [⟨4, some 1, [⟨1, 55, 1, 0, none⟩]⟩] }

def richWorld : W :=
  { world with
    authz := ⟨fun a => if a = alice then [manage, governFhe 7 4] else [], fun _ => [], fun _ => none⟩
    fam := { state with svc := { state.svc with
      revisions := fun s v => if s = 7 ∧ v = 1 then some rich else none
      deployments := [richDeployment] } } }

theorem mutate_succeeds : (StateMutation.exec alice ⟨7, 2, 9, some (10, 77), some 10, .plaintext, 0,
    false, fun _ => true, true, fun _ => true⟩).succeeds richWorld = true := by decide +kernel
witness "soracloud::MutateSoracloudState" := mutate_succeeds

def request : Decryption.Request := ⟨1, 1, 1, 50, 2, true, false, false, true, 4⟩
def policy : Decryption.Policy := ⟨1, 100, 2, true, false, true, 3⟩

theorem decryption_succeeds : (Decryption.exec alice ⟨7, policy, request, fun _ => true, fun _ => true⟩).succeeds
    richWorld = true := by decide +kernel
witness "soracloud::RecordSoracloudDecryptionRequest" := decryption_succeeds

theorem fheRevoke_succeeds : (Fhe.Revoke.exec alice ⟨7, 4, 1, 55, true, fun _ => true⟩).succeeds
    richWorld = true := by decide +kernel
witness "soracloud::RevokeSoracloudFhePolicy" := fheRevoke_succeeds

theorem setRuntime_succeeds : (Receipts.SetRuntime.exec alice ⟨⟨7, 1, 0, 100, 1⟩, true⟩).succeeds
    richWorld = true := by decide +kernel
witness "soracloud::SetSoracloudRuntimeState" := setRuntime_succeeds

/-- A certified query receipt of handler 10. -/
def receipt : Receipt := ⟨1, 7, 1, 10, .query, 3, none, none, 0⟩

theorem receipt_succeeds : (Receipts.RecordReceipt.exec alice ⟨receipt, true, true⟩).succeeds richWorld = true := by
  decide +kernel
witness "soracloud::RecordSoracloudRuntimeReceipt" := receipt_succeeds

end Iroha.Isi.Witness.Soracloud
