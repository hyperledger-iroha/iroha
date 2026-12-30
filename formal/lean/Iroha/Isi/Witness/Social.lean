import Iroha.Isi.Witness.NumericBase
import Iroha.Isi.Custody.SocialCatalog

/-! Success witnesses of the three Twitter-promotion instructions.

The fixture is the one of `Social.Full.Witness`: pool account 1 holds 5 units of asset 3, account 2
is the receiver bound to the key's digest, and the transaction has its ordinary transcript journal
slot. Sending pays the bound receiver. For cancellation the key's digest instead has an escrow row of
2 units from the pool, held at the escrow account 8, and no binding. The claim witness is the
existing closed theorem. -/

namespace Iroha.Isi.Witness.Social
open Iroha.Isi.Custody.Social Iroha.Isi.Custody.Social.Full.Witness

def start' : World Full.Tables := start fillNumeric

theorem send_succeeds : (Block.send encoding context pool key 2).succeeds start' = true := by
  decide +kernel
witness "iroha.instruction.v1::social::SendToTwitter" := send_succeeds

witness "iroha.instruction.v1::social::ClaimTwitterFollowReward" := Block.claim_permissionless

def escrowLedger : Ledger := {Full.Witness.ledger with
  bal := fun k => if k = poolKey then some 3 else if k = ⟨⟨8⟩, definition, .global⟩ then some 2 else none,
  supply := fun d => if d = definition then 5 else 0,
  account := fun a => a == pool || a == receiver || a == ⟨8⟩}

def escrowTables : Iroha.Isi.Custody.Social.State := {localState with
  bindings := fun _ => none,
  escrows := fun d => if d = key.digest then some ⟨key, pool, 2, 1⟩ else none}

def escrowWorld : World Full.Tables :=
  ⟨escrowLedger, ⟨fun _ => [], fun _ => [], fun _ => none⟩, ⟨escrowTables, numericState fillNumeric⟩⟩

theorem cancel_succeeds : (Block.cancel encoding context pool key).succeeds escrowWorld = true := by
  decide +kernel
witness "iroha.instruction.v1::social::CancelTwitterEscrow" := cancel_succeeds

end Iroha.Isi.Witness.Social
