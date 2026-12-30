import Iroha.Isi.Custody.EscrowTypes
import Iroha.Isi.Custody.LockCapture

/-! Immutable opening identity and namespace checked by native escrow capture. -/
namespace Iroha.Isi.Custody.Escrow

structure Opening where
  id : Id
  seller : AccountId
  definition : AssetDefId
  amount : Nat
  custody : AccountId
  kind : Kind
  releaseAuthority : Option AccountId
  expires : Option Nat
  created : Nat
  recipient : Option (Option AccountId)
  conditions : List Condition

def captureRow (openingHash : Opening → Option Nat) (r : Row) : Capture.Row :=
  let kind : Option Capture.Kind := match r.kind with
    | .lock => some (if controlledId r.id then .controlled else if orderbookId r.id then .orderbook else .lock)
    | .marketplace => if controlledId r.id || orderbookId r.id then none else some .marketplace
    | .conditional => if controlledId r.id || orderbookId r.id then none else some .conditional
  let o : Opening := ⟨r.id, r.seller, r.definition, r.amount, r.custody, r.kind,
    r.releaseAuthority, r.expires, r.created, if r.kind == .marketplace then none else some r.buyer,
    r.conditions.map (·.condition)⟩
  ⟨kind, r.status.live, openingHash o⟩

end Iroha.Isi.Custody.Escrow
