import Iroha.Isi.Witness.CustodyRepoFx
import Iroha.Isi.Witness.EscrowNative
import Iroha.Isi.Custody.SettlementFxReserveCatalogue

/-! Success witnesses of FX corridor reserve funding and refund. Corridor policy 1 (installed through
`SetFxCorridorPolicy`'s model, owner account 9) pays out asset 21 homed in data space 2. The owner
funds 4 of its 10 units into the corridor escrow account 77; the refund (of a disabled policy) returns
4 units from the escrow to the owner. -/

namespace Iroha.Isi.Witness.CustodyRepoFx
open Iroha.Isi.Custody Iroha.Isi.Custody.Settlement Iroha.Isi.Custody.Settlement.Fx
open Iroha.Isi.Witness

def asset : AssetDefId := ⟨21⟩
def space : DataSpaceId := ⟨2⟩

def registry (p : Policy) : Registry := insertPolicy ⟨[], fun _ => none⟩ p

/-- Asset 21 is restricted to data space 2 (live incarnation 3) and allowed algorithm 0 is configured. -/
def reserveRouting : Iroha.Isi.Asset.Routing.State :=
  {(numericBig 9).routing with restricted := fun _ => true, directHome := fun d => if d = asset then some (3, space) else none, liveIncarnation := fun d => if d = asset then some 3 else none}

def reserveNumeric : Iroha.Isi.Asset.Numeric.State :=
  {numericBig 9 with routing := reserveRouting, admission := {(numericBig 9).admission with allowedAlgorithms := .ok [0]}}

def reserveCodec : Reserve.Codec := ⟨Escrow.codec, fun _ _ _ _ _ _ => some [1]⟩

def reserveWorld (p : Policy) (l : Ledger) : World Reserve.Full :=
  ⟨l, ⟨fun _ => [], fun _ => [], fun _ => none⟩,
    ⟨{fxState with registry := some (some (registry p))}, reserveNumeric⟩⟩

def ownerLedger : Ledger where
  spec _ := some ⟨none⟩
  bal k := if k = ⟨owner, asset, .dataspace space⟩ then some 10 else none
  supply d := if d = asset then 10 else 0
  account a := a == owner

def escrowLedger : Ledger where
  spec _ := some ⟨none⟩
  bal k := if k = ⟨⟨77⟩, asset, .dataspace space⟩ then some 4 else none
  supply d := if d = asset then 4 else 0
  account a := a == owner || a == ⟨77⟩

theorem fund_succeeds :
    (Reserve.Funding.exec reserveCodec owner ⟨1, 1, asset, 4⟩).succeeds
      (reserveWorld policy ownerLedger) = true := by decide +kernel
witness "iroha.settlement" / "FundFxCorridorEscrow" := fund_succeeds

theorem refund_succeeds :
    (Reserve.Refund.exec reserveCodec owner ⟨1, 1, asset, 4⟩).succeeds
      (reserveWorld {policy with enabled := false} escrowLedger) = true := by decide +kernel
witness "iroha.settlement" / "RefundFxCorridorEscrow" := refund_succeeds

end Iroha.Isi.Witness.CustodyRepoFx
