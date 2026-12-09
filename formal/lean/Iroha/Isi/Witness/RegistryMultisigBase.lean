import Iroha.Isi.Witness.RegistryBase
import Iroha.Isi.Registry.MultisigPropose

/-! Base world of the multisig witnesses: the multisig account 100 is registered with a single
signatory alice (weight 1, quorum 1, ttl 3600) in a coherent native state row; no proposal exists
yet; the deferred-consent service is absent from the selected profile (so no capture is needed). -/

namespace Iroha.Isi.Witness.Registry
open Iroha Iroha.Isi.Registry Iroha.Isi.Registry.MultisigPropose Iroha.Isi.Registry.MultisigIdentity

def msAccount : AccountId := ⟨100⟩
def msSpec : AccountSpec := ⟨[(alice, 1)], 1, 3600⟩
def msRow : Row := ⟨msAccount, msSpec, none⟩

def identityCodecs : Codecs :=
  ⟨fun a => some [UInt8.ofNat a.id], fun b => some ("ed25519", b), fun _ _ => msAccount,
   fun b => if b = [1] then some msRow else none, fun _ => none, fun _ => none,
   fun a => a.id, fun _ => none, fun _ => "h"⟩

def identityNames : Names :=
  ⟨fun k => if k = 100 then some [1] else none, fun _ => none, fun _ => none, fun _ => ⟨5⟩,
   fun _ => "wonderland"⟩

/-- The proposal created by `proposeArgs` (see `RegistryMultisig`) with approvals `rest`. -/
def msProposal0 : Multisig.Proposal :=
  ⟨0, msAccount, 1, 77, 99, none, [[1, 2]], 10, 3610, []⟩

/-- Row bytes are `9` followed by the ids of the approvals: a faithful coding of the stored row. -/
def msProposalCodec : Multisig.Codec :=
  ⟨fun a => a.id, fun i => toString i, fun _ _ _ => 77,
   fun b => match b with
     | 9 :: r => some {msProposal0 with approvals := r.map (fun x => ⟨x.toNat⟩)}
     | _ => none,
   fun _ => some 99, fun _ => some [5], fun _ _ _ _ => some [6]⟩

def msCodec : MultisigPropose.Codec :=
  ⟨identityCodecs, msProposalCodec, fun _ => 99, fun p => some (9 :: p.approvals.map (fun a => UInt8.ofNat a.id)),
   fun _ _ _ => [8]⟩

def emptySelection : DeferredCapture.Selection := ⟨0, 0, 0, [], [], [], [], []⟩

def msBase : Multisig.State :=
  ⟨5, 10, 0, some 7, [], fun _ => none, fun _ => none, fun _ => none, none, 0⟩

/-- A live proposal of the multisig account approved by alice. -/
def msLiveRow : (Nat × String) × Multisig.Bytes := ((100, "77"), [9, 1])

def msBaseLive : Multisig.State := {msBase with live := [msLiveRow]}

def msState : MultisigPropose.State :=
  ⟨msBase, identityNames, ⟨[], []⟩,
   ⟨emptySelection, emptySelection, [], 5, fun _ => some [], 0⟩⟩

def msLedger : Ledger := {aliceLedger with account := fun a => a = alice || a = msAccount}

def msWorld : World MultisigPropose.State := ⟨msLedger, emptyAuthz, msState⟩

def msLiveWorld : World Multisig.State := ⟨msLedger, emptyAuthz, msBaseLive⟩

end Iroha.Isi.Witness.Registry
