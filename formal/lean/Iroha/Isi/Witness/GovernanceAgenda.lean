import Iroha.Core.Witness
import Iroha.Isi.Governance.Bridge

/-! Success witness of the ministry agenda submission: any signer may put a valid proposal on the
agenda of a block whose transaction hash is known. -/

namespace Iroha.Isi.Witness.GovernanceAgenda
open Iroha Iroha.Isi.Governance Iroha.Isi.Governance.Ministry

def w : World State :=
  ⟨⟨fun _ => none, fun _ => none, fun _ => 0, fun _ => false⟩,
   ⟨fun _ => [], fun _ => [], fun _ => none⟩, ⟨100, some 9, fun _ => none⟩⟩

/-- Every signer, here chosen arbitrarily, records agenda item 1 with content 2. -/
theorem agenda_succeeds (a : AccountId) : (SubmitAgendaProposal.exec a 1 2 true).succeeds w = true := by
  exact Prog.succeeds_iff.2 ⟨(), _, SubmitAgendaProposal.submit_permissionless a 1 2 9 w rfl rfl⟩
witness "iroha.instruction.v1::ministry::SubmitAgendaProposal" := agenda_succeeds

end Iroha.Isi.Witness.GovernanceAgenda
