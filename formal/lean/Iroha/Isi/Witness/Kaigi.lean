import Iroha.Isi.Witness.KaigiBase

/-! Success witnesses of the Kaigi instructions (public calls). -/

namespace Iroha.Isi.Witness.Kaigi
open Iroha Iroha.Isi.Kaigi

theorem create_succeeds : (create ctx host ⟨newId, host, none, some 8, false, none, 0, false, 0, noArtifacts⟩).succeeds
    base = true := by decide +kernel
witness "iroha.instruction.v1::kaigi::CreateKaigi" := create_succeeds

theorem join_succeeds : (join ctx guest ⟨callId, guest, noArtifacts⟩).succeeds base = true := by
  decide +kernel
witness "iroha.instruction.v1::kaigi::JoinKaigi" := join_succeeds

/-- The guest has joined. -/
def joinedRec : Record := { callRec with participants := [guest] }

theorem leave_succeeds : (leave ctx guest ⟨callId, guest, noArtifacts⟩).succeeds (withCall joinedRec)
    = true := by decide +kernel
witness "iroha.instruction.v1::kaigi::LeaveKaigi" := leave_succeeds

theorem end_succeeds : (endCall ctx host ⟨callId, none, noArtifacts⟩).succeeds base = true := by
  decide +kernel
witness "iroha.instruction.v1::kaigi::EndKaigi" := end_succeeds

theorem usage_succeeds : (recordUsage ctx host ⟨callId, 5, 3, none, none⟩).succeeds base = true := by
  decide +kernel
witness "iroha.instruction.v1::kaigi::RecordKaigiUsage" := usage_succeeds

theorem manifest_succeeds : (setManifest ctx host callId (some route)).succeeds base = true := by
  decide +kernel
witness "iroha.instruction.v1::kaigi::SetKaigiRelayManifest" := manifest_succeeds

/-- The call routes over the three relays. -/
def routedRec : Record := { callRec with manifest := some route }

theorem health_succeeds :
    (reportHealth ctx host ⟨callId, relay1, 1, 90, 0, 0⟩).succeeds (withCall routedRec) = true := by
  decide +kernel
witness "iroha.instruction.v1::kaigi::ReportKaigiRelayHealth" := health_succeeds

theorem register_succeeds : (registerRelay ctx relay1 ⟨relay1, 7, 5⟩).succeeds
    { base with fam := { kstate with relays := fun _ _ => none, registry := [] } } = true := by decide +kernel
witness "iroha.instruction.v1::kaigi::RegisterKaigiRelay" := register_succeeds

/-- Relay 1 is registered in domain 1 and no call names it. -/
def registeredWorld : World State :=
  { base with fam := { kstate with
      registry := [(relay1, 1)]
      deps := fun a => if a = relay1 then [.registration 1 relay1] else [] } }

theorem unregister_succeeds : (unregisterRelay ctx relay1 relay1).succeeds registeredWorld = true := by
  decide +kernel
witness "iroha.instruction.v1::kaigi::UnregisterKaigiRelay" := unregister_succeeds

end Iroha.Isi.Witness.Kaigi
