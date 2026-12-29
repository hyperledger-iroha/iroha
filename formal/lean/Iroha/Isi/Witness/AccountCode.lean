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
    (RegisterC10.exec alice art manifest).succeeds withCode = true := by decide +kernel

/-- The same stored artifact passes at its declared bound and fails under a lowered ceiling. -/
theorem manifest_registration_rechecks_trace_ceiling :
    let verify := {codeVerify with
      artifact := fun p _ _ => some {verified p with zk := true, cycles := 1000}}
    let stored := fun ceiling => {withCode with fam :=
      {withCode.fam with verify, cycleCeiling := ceiling}}
    let ordinary := RegisterManifest.exec alice art manifest
    let governed := RegisterC10.exec alice art manifest
    ordinary.succeeds (stored 1000) = true ∧ governed.succeeds (stored 1000) = true ∧
      (match ordinary.run (stored 999), governed.run (stored 999) with
        | .error .policy, .error .policy => true
        | _, _ => false) = true := by decide +kernel

example :
    let accepts := fun (r : Runtime) => (RegisterC10.exec alice art manifest).succeeds
      {withCode with fam := {withCode.fam with runtime := r}}
    accepts {codeRuntime with c10ServicesProfiles := []} = false ∧
    accepts {codeRuntime with selection := {codeRuntime.selection with binds := [⟨triggerWire, 12, 13⟩]}} = false ∧
    accepts {codeRuntime with c10Implementations := [13]} = false := by decide +kernel

example :
    let r := {codeRuntime with selection := {codeRuntime.selection with restrictions :=
      [⟨10, .admissionClosed, 5⟩, ⟨12, .deprecated, 1⟩, ⟨13, .completionOnly, 6⟩]}}
    (r.c10Binding codeWire).isSome = true ∧
    r.newC10Registration codeWire 4 = true ∧ r.newC10Registration codeWire 5 = false ∧
    r.newC10Registration triggerWire 5 = true ∧ r.newC10Registration triggerWire 6 = false := by
  decide +kernel

/-- The selected service may change refusal reporting, but both roots store the same bytes. -/
theorem ordinary_admission_independent_of_service :
    let s := {codeState with runtime := {codeRuntime with c10ServicesProfiles := []}}
    codeState.runtime.service = true ∧ s.runtime.service = false ∧
      (RegisterBytes.exec alice art codeBytes).succeeds codeWorld = true ∧
      (RegisterBytes.exec alice art codeBytes).succeeds {codeWorld with fam := s} = true ∧
      (storeBytes codeState art codeBytes).c10Marked = false ∧
      (storeBytes s art codeBytes).c10Marked = false := by decide +kernel

/-- A selected lifecycle host must bind the compiled metering schedule. -/
theorem lifecycle_hash_requires_exact_metering :
    let named := fun (metering : Nat) => {codeState with
      verify := {codeVerify with advertisedHash := fun _ => some 2},
      runtime := {codeRuntime with
        selection := {codeRuntime.selection with active := [4]}
        hosts := fun _ => some ⟨1, 2, metering⟩}}
    let accepts := fun n => (RegisterBytes.exec alice art codeBytes).succeeds
      {codeWorld with fam := named n}
    accepts 5 = true ∧ accepts 6 = false := by decide +kernel

/-- Selecting the paired host alone cannot admit a joint spend. Check the receipt
owner on the same root, the published profile and the paired metering schedule. -/
theorem paired_host_requires_receipts_and_exact_metering :
    let service := fun (hash : Nat) => [("iroha.runtime.axt.source_receipts.v1", hash)]
    let accepts := fun (active : List Nat) (commitment : Nat)
        (entries : List (String × Nat)) (meter : Nat) =>
      let runtime := {codeRuntime with
        selection := {codeRuntime.selection with active, commitment}
        hosts := fun id => if id = 7 then some ⟨1, 3, meter⟩ else none
        published := [(1, .services entries)]}
      let verify := {codeVerify with advertisedHash := fun _ => some 3}
      (RegisterBytes.exec alice art codeBytes).succeeds
        {codeWorld with fam := {codeState with runtime, verify}}
    accepts [7] 9 (service 8) 6 = true ∧ accepts [7] 14 (service 8) 6 = true ∧
      accepts [] 9 (service 8) 6 = false ∧ accepts [7] 9 [] 6 = false ∧
      accepts [7] 9 (service 10) 6 = false ∧ accepts [7] 10 (service 8) 6 = false ∧
      accepts [7] 9 (service 8) 5 = false := by decide +kernel

/-- A zero id never selects a host, even if supplied by the abstract catalog. -/
theorem zero_host_id_is_refused :
    let r := {codeRuntime with hostId := fun _ => 0, hosts := fun _ => some ⟨1, 2, 5⟩}
    r.activates .lifecycle 0 = false := by decide +kernel

/-- The ZK bound must be positive and may reach the exact registration ceiling. -/
theorem trace_bound_matches_header_mode :
    let accepts := fun (zk : Bool) (cycles : Nat) =>
      let verify := {codeVerify with artifact := fun p _ _ => some {verified p with zk, cycles}}
      (RegisterBytes.exec alice art codeBytes).succeeds
        {codeWorld with fam := {codeState with verify}}
    accepts false 1 = false ∧ accepts true 0 = false ∧
      accepts true 1000 = true ∧ accepts true 1001 = false := by decide +kernel

witness "iroha.instruction.v1::smart_contract_code::RegisterSmartContractBytes" := register_bytes_succeeds
witness "iroha.instruction.v1::smart_contract_code::RemoveSmartContractBytes" := remove_bytes_succeeds
witness "iroha.instruction.v1::smart_contract_code::UploadSmartContractCodeChunk" := upload_chunk_succeeds
witness "iroha.instruction.v1::smart_contract_code::FinalizeSmartContractCodeUpload" := finalize_upload_succeeds
witness "iroha.instruction.v1::smart_contract_code::CancelSmartContractCodeUpload" := cancel_upload_succeeds
witness "iroha.instruction.v1::smart_contract_code::RegisterSmartContractCode" := register_manifest_succeeds
witness "iroha.smart_contract.code.c10.register.v1" := register_c10_succeeds

end Iroha.Isi.Witness.Account
