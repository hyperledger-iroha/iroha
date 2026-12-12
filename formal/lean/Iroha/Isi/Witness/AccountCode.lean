import Iroha.Isi.Witness.AccountCodeBase

/-! Success witnesses of the contract-code byte, upload and manifest instructions (world in
`AccountCodeBase`). Registration stores the bytes `[1,2,3]` of artifact (5, 7); removal erases
registered bytes without manifests; the upload stages the only chunk of a 3-byte artifact and is
then finalized (which consumes the staging); cancellation clears alice's staging; the manifest and
C10 registrations bind the registered bytes to a signed manifest. -/

namespace Iroha.Isi.Witness.Account
open Iroha Iroha.Isi.Account.Code

def withCode : World Iroha.Isi.Account.Code.State :=
  {codeWorld with fam := {codeState with code := fun k => if k = art then some codeBytes else none}}

def staged : World Iroha.Isi.Account.Code.State :=
  {codeWorld with fam := {codeState with
    descriptors := fun a => if a = alice then (({} : Std.TreeMap Artifact Descriptor).insert art ⟨3, 1⟩) else {},
    chunks := fun a k i => if a = alice ∧ k = art ∧ i = 0 then some codeBytes else none}}

theorem register_bytes_succeeds : (RegisterBytes.exec alice art codeBytes).succeeds codeWorld = true := by
  decide +kernel
theorem remove_bytes_succeeds : (RemoveBytes.exec alice art).succeeds withCode = true := by decide +kernel
theorem upload_chunk_succeeds :
    (Upload.exec alice art ⟨3, 1⟩ 0 codeBytes).succeeds codeWorld = true := by decide +kernel
theorem finalize_upload_succeeds :
    (Finalize.exec alice art ⟨3, 1⟩).succeeds staged = true := by decide +kernel
theorem cancel_upload_succeeds : (CancelUpload.exec alice art).succeeds staged = true := by decide +kernel
theorem register_manifest_succeeds :
    (RegisterManifest.exec alice art manifest).succeeds withCode = true := by decide +kernel
theorem register_c10_succeeds :
    (RegisterC10.exec alice art manifestC10).succeeds withCode = true := by decide +kernel

witness "iroha.instruction.v1::smart_contract_code::RegisterSmartContractBytes" := register_bytes_succeeds
witness "iroha.instruction.v1::smart_contract_code::RemoveSmartContractBytes" := remove_bytes_succeeds
witness "iroha.instruction.v1::smart_contract_code::UploadSmartContractCodeChunk" := upload_chunk_succeeds
witness "iroha.instruction.v1::smart_contract_code::FinalizeSmartContractCodeUpload" := finalize_upload_succeeds
witness "iroha.instruction.v1::smart_contract_code::CancelSmartContractCodeUpload" := cancel_upload_succeeds
witness "iroha.instruction.v1::smart_contract_code::RegisterSmartContractCode" := register_manifest_succeeds
witness "iroha.smart_contract.code.c10.register.v1" := register_c10_succeeds

end Iroha.Isi.Witness.Account
