import Iroha.Isi.Witness.LockBase

/-! Success witnesses of the four contract-controlled lock instructions. Account 9 is the subject of
the controller contract at address 5, whose binding is valid, active and unowned; the current
selection is the global root. The controller signs every call. Lock 7 is controlled (its control row
decodes to terms without a window) and is released through account 9. -/

namespace Iroha.Isi.Witness.Lock
open Iroha.Isi.Custody Iroha.Isi.Custody.Locks Iroha.Isi.Custody.Locks.Native
open Iroha.Isi.Witness.Escrow

def ctrl : AccountId := ⟨9⟩
def addr : Address := ⟨5⟩
def terms : Terms := ⟨addr, none, none⟩

def binding : Binding := ⟨ctrl, 1, 1, some 1, some 1, none, none, false, none, none⟩

def contract : ContractTables where
  frame := some ⟨addr, ctrl⟩
  subject := fun _ => ctrl
  artifactDataSpace := fun _ _ => some ⟨3⟩
  root := some .global
  instances := fun _ => some 1
  bindings := fun _ => some binding
  addresses := fun a => if a = ctrl then some addr else none
  deriveId := fun _ _ => 0x49434c31 * 2 ^ 224 + 1
  encodeControl := fun _ => some 1
  decodeControl := fun _ => some terms

/-- The controlled lock 7: released through the controller's subject account. -/
def controlledRow : Escrow.Row := {lock with releaseAuthority := some ctrl}

def controlledState (r : Escrow.Row) : Locks.Native.State :=
  let s := stateOf r
  {s with contract, native := {s.native with escrow :=
    {s.native.escrow with controls := fun id => if id = 7 then some (some 1) else none}}}

def grant : Authz := ⟨fun a => if a = ctrl then [⟨"CanTransferAssetWithDefinition", [0]⟩] else [], fun _ => [], fun _ => none⟩

def controlledWorld (r : Escrow.Row) : World Locks.Native.State := ⟨custodyLedger, authz, controlledState r⟩

/-- The controller opens a lock funded by account 1, with the id derived from its key. -/
def openArgs : OpenArgs := ⟨0x49434c31 * 2 ^ 224 + 1, ⟨0⟩, buyer, 1, some ctrl, some 50, []⟩

theorem controlled_open_succeeds :
    (ControlledOpen.exec ctrl openArgs ⟨seller, terms, [1]⟩).succeeds
      ⟨sellerLedger, grant, {stateOf lock with contract}⟩ = true := by
  decide +kernel
witness "iroha.asset.lock.controlled.open.v1" := controlled_open_succeeds

theorem controlled_drawdown_succeeds :
    (ControlledDrawdown.exec ctrl 7 none 1 1).succeeds (controlledWorld controlledRow) = true := by
  decide +kernel
witness "iroha.asset.lock.controlled.drawdown.v1" := controlled_drawdown_succeeds

theorem controlled_cancel_succeeds :
    (ControlledCancel.exec ctrl 7 none 1).succeeds (controlledWorld controlledRow) = true := by
  decide +kernel
witness "iroha.asset.lock.controlled.cancel.v1" := controlled_cancel_succeeds

theorem controlled_expire_succeeds :
    (ControlledExpire.exec ctrl 7 none).succeeds (controlledWorld controlledRow) = true := by
  decide +kernel
witness "iroha.asset.lock.controlled.expire.v1" := controlled_expire_succeeds

end Iroha.Isi.Witness.Lock
