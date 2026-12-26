import Iroha.Isi.Witness.RegistryMultisigBase
import Iroha.Isi.Witness.RegistryPermBase
import Iroha.Isi.Registry.MultisigApproveCatalog
import Iroha.Isi.Registry.MultisigCancel

/-! Success witnesses of the multisig instructions that act on a proposal (world in
`RegistryMultisigBase`): the sole signatory alice proposes one instruction for the multisig account
100; alice approves a fresh proposal, which reaches the quorum of 1 and dispatches its body (the
supplied executor is the identity program); the multisig account cancels its live proposal; and the
multisig account invalidates its outstanding proposals (one live row, which is retired as a
terminal). Lists of two or more members are avoided because `List.mergeSort` does not reduce in the
kernel. -/

namespace Iroha.Isi.Witness.Registry
open Iroha Iroha.Isi.Registry Iroha.Isi.Registry.MultisigPropose Iroha.Isi.Registry.MultisigExecute
open Iroha.Isi.Finance.Oracle

def proposeArgs : Args := ⟨msAccount, 1, [⟨[1, 2], some "x", .ordinary⟩], none⟩

theorem multisig_propose_succeeds :
    (MultisigPropose.exec msCodec alice proposeArgs).succeeds msWorld = true := by decide +kernel

/-! ### Approval with dispatch -/

def msLiveFresh : Multisig.State := {msBase with live := [((100, "77"), [9])]}

def feeTables : DeferredFee.Tables :=
  ⟨⟨default, feeCodec, ⟨none, fun _ => false, fun _ => 0⟩⟩, permSpecial, fun _ => none, fun _ => none, fun _ => none,
   default, none, false⟩

def execState : MultisigExecute.State Unit :=
  ⟨⟨{msState with base := msLiveFresh}, fun _ => none⟩, feeTables, [], [], ()⟩

def execWorld : World (MultisigExecute.State Unit) := ⟨msLedger, emptyAuthz, execState⟩

def identityRunner : Executor Unit := fun _ _ => pure ()
def approvalInputs : MultisigApproval.Inputs := ⟨fun _ => none, fun _ _ _ _ _ _ => some [3]⟩
def noFeeCodec : DeferredFee.Codec := ⟨fun _ => none, fun _ => none⟩

theorem multisig_approve_succeeds :
    (MultisigApprove.exec identityRunner msCodec approvalInputs noFeeCodec alice msAccount 77 99).succeeds
      execWorld = true := by decide +kernel

/-! ### Cancellation and invalidation -/

theorem multisig_cancel_succeeds :
    (Multisig.Cancel.exec msProposalCodec (fun _ => .other) msAccount msAccount 77 99).succeeds
      msLiveWorld = true := by decide +kernel

theorem multisig_invalidate_succeeds :
    (Multisig.invalidate msProposalCodec msAccount msAccount).succeeds msLiveWorld = true := by
  decide +kernel

/-- The four successful calls above are refused once the checkpoint has reserved occurrence 77. -/
theorem multisig_reserved_refused :
    let held := fun (b : Multisig.State) => {b with reserved := fun i => i == "77"}
    (MultisigPropose.exec msCodec alice proposeArgs).succeeds
      {msWorld with fam := {msState with base := held msBase}} = false ∧
    (MultisigApprove.exec identityRunner msCodec approvalInputs noFeeCodec alice msAccount 77 99).succeeds
      {execWorld with fam := {execState with
        approval := {execState.approval with proposals := {msState with base := held msLiveFresh}}}} = false ∧
    (Multisig.Cancel.exec msProposalCodec (fun _ => .other) msAccount msAccount 77 99).succeeds
      {msLiveWorld with fam := held msBaseLive} = false ∧
    (Multisig.invalidate msProposalCodec msAccount msAccount).succeeds
      {msLiveWorld with fam := held msBaseLive} = false := by decide +kernel

witness "iroha.custom" / "Propose" := multisig_propose_succeeds
witness "iroha.custom" / "Approve" := multisig_approve_succeeds
witness "iroha.custom" / "Cancel" := multisig_cancel_succeeds
witness "iroha.custom" / "InvalidateOutstanding" := multisig_invalidate_succeeds

end Iroha.Isi.Witness.Registry
