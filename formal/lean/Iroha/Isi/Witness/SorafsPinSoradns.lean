import Iroha.Isi.Witness.SorafsPinCustodyBase
import Iroha.Isi.SorafsPin.SoradnsReach

/-! Success witnesses of the SoraDNS directory instructions: a release signer is added, a draft
signed by it is submitted and published, a resolver is revoked and unrevoked, a signer is removed
and the rotation policy is replaced. Chained worlds are reached by running the instructions. -/

namespace Iroha.Isi.Witness.SorafsPin.Soradns
open Iroha Iroha.Isi.SorafsPin Iroha.Isi.SorafsPin.Soradns Iroha.Isi.Witness.SorafsPin.Custody

def anyone : AccountId := ⟨7⟩

def policy0 : Policy := ⟨3600000, 600000, true, 2⟩

/-- Time 10^6 ms; no signer, draft, directory or revocation yet; any signature verifies. -/
def state0 : State where
  nowMs := 1000000
  verifies := fun _ => true
  signers := fun _ => false
  pending := fun _ => none
  records := fun _ => none
  history := fun _ => none
  historyLen := 0
  prevOf := fun _ => none
  latest := none
  lastPublish := none
  policy := policy0
  revocations := fun _ => none

def world0 : World State := ⟨emptyLedger, ⟨fun _ => [], fun _ => [], fun _ => none⟩, state0⟩

theorem addSigner_succeeds : (AddSigner.exec anyone 11).succeeds world0 = true := by decide +kernel

witness "iroha.instruction.v1::soradns::AddReleaseSigner" := addSigner_succeeds

def world1 : World State := adv (AddSigner.exec anyone 11) world0

def record : Record := ⟨1, 990000, 4, 5000, 6000, none, 11, 12, 0⟩
def submission : Submission := ⟨record, 8000, 6000, 11, 12⟩

theorem submit_succeeds : (Submit.exec anyone submission).succeeds world1 = true := by decide +kernel

witness "iroha.instruction.v1::soradns::SubmitDirectoryDraft" := submit_succeeds

def world2 : World State := adv (Submit.exec anyone submission) world1

theorem publish_succeeds : (Publish.exec anyone 5000 none).succeeds world2 = true := by decide +kernel

witness "iroha.instruction.v1::soradns::PublishDirectory" := publish_succeeds

theorem revoke_succeeds : (Revoke.exec anyone 31 2).succeeds world2 = true := by decide +kernel

witness "iroha.instruction.v1::soradns::RevokeResolver" := revoke_succeeds

theorem unrevoke_succeeds :
    (Unrevoke.exec anyone 31).succeeds (adv (Revoke.exec anyone 31 2) world2) = true := by
  decide +kernel

witness "iroha.instruction.v1::soradns::UnrevokeResolver" := unrevoke_succeeds

theorem removeSigner_succeeds : (RemoveSigner.exec anyone 11).succeeds world1 = true := by
  decide +kernel

witness "iroha.instruction.v1::soradns::RemoveReleaseSigner" := removeSigner_succeeds

theorem setPolicy_succeeds : (SetPolicy.exec anyone ⟨7200000, 300000, false, 3⟩).succeeds world2 = true := by
  decide +kernel

witness "iroha.instruction.v1::soradns::SetDirectoryRotationPolicy" := setPolicy_succeeds

end Iroha.Isi.Witness.SorafsPin.Soradns
