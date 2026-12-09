import Iroha.Isi.Witness.AccountSigning
import Iroha.Isi.Account.ContractOwnership

/-! Success witnesses of the direct contract ownership offer, acceptance and cancellation. The
instance at address 100 is bound to subject account 7, owned by alice, active with code hash 9
at revision 1. Alice offers it to contractBob, contractBob accepts a pending offer, and alice cancels a pending
offer. -/

namespace Iroha.Isi.Witness.Account
open Iroha Iroha.Isi.Account.Contract

def contractBob : AccountId := ⟨2⟩
def subject7 : AccountId := ⟨7⟩

def contractLedger : Ledger :=
  {ledger1 with account := fun a => a = alice || a = contractBob || a = subject7}

def lifecycle0 : Lifecycle :=
  ⟨1, .direct alice, .account alice, none, false, some 9, some 9, 1, none⟩

def contractState (l : Lifecycle) : Iroha.Isi.Account.Contract.State :=
  ⟨fun a => if a = 100 then some ⟨subject7, l⟩ else none,
   fun a => if a = 100 then some 9 else none, fun _ => subject7⟩

def contractWorld (l : Lifecycle) : World Iroha.Isi.Account.Contract.State :=
  ⟨contractLedger, emptyAuthz, contractState l⟩

def lifecyclePending : Lifecycle := {lifecycle0 with pending := some (.account contractBob)}

theorem offer_ownership_succeeds :
    (Offer.exec alice 100 1 (.account contractBob)).succeeds (contractWorld lifecycle0) = true := by
  decide +kernel

theorem accept_ownership_succeeds :
    (Accept.exec contractBob 100 1).succeeds (contractWorld lifecyclePending) = true := by decide +kernel

theorem cancel_ownership_succeeds :
    (Cancel.exec alice 100 1).succeeds (contractWorld lifecyclePending) = true := by decide +kernel

witness "iroha.instruction.v1::smart_contract_code::OfferContractOwnership" := offer_ownership_succeeds
witness "iroha.instruction.v1::smart_contract_code::AcceptContractOwnership" := accept_ownership_succeeds
witness "iroha.instruction.v1::smart_contract_code::CancelContractOwnershipOffer" := cancel_ownership_succeeds

end Iroha.Isi.Witness.Account
