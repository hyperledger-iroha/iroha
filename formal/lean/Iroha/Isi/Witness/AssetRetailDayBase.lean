import Iroha.Isi.Witness.AssetNumBase
import Iroha.Isi.Asset.RetailDayVariants

/-! Base world of the retail DAY monetary witnesses. Definition 30 is activated in data space 5
with issuer alice and reserve bob; carol is an enrolled retail holder. -/

namespace Iroha.Isi.Witness.Asset
open Iroha Iroha.Isi.Asset Iroha.Isi.Asset.RetailDay

def units5 : Nat := 5 * 10 ^ 28
def carol : AccountId := ⟨3⟩
def dayDef : AssetDefId := ⟨30⟩
def space5 : DataSpaceId := ⟨5⟩

def dPolicy : RetailDay.Policy :=
  ⟨dayDef, space5, 1, 1000 * 10 ^ 28, alice, 0, alice, bob, []⟩
def dMarker : Marker := ⟨dayDef, space5, 0, 10, 86400000⟩
def dIdentity (a : AccountId) : Identity :=
  ⟨"iroha.bpng.retail-identity.v1", dayDef, space5, 1, a, 11, 12, 13⟩

def dRows : Path → Uid.Cell Row := fun p =>
  if p = .policy dayDef space5 then .stored (.policy dPolicy)
  else if p = .marker dayDef then .stored (.marker dMarker)
  else if p = .identity dayDef space5 carol then .stored (.identity (dIdentity carol))
  else .absent

def dTables : Tables :=
  ⟨some space5, some space5, fun _ => none, fun d => d = dayDef, fun _ => none, 90000000, dRows,
    [.policy dayDef space5, .marker dayDef, .identity dayDef space5 carol], fun _ => true,
    fun _ => 0, fun _ _ => true⟩

def reserveKey : AssetKey := ⟨bob, dayDef, .dataspace space5⟩
def carolKey : AssetKey := ⟨carol, dayDef, .dataspace space5⟩

def dLedger : Ledger :=
  ⟨fun d => if d = dayDef then some ⟨some 2⟩ else none,
   fun k => if k = reserveKey then some (100 * 10 ^ 28)
            else if k = carolKey then some (50 * 10 ^ 28) else none,
   fun d => if d = dayDef then 150 * 10 ^ 28 else 0,
   fun a => a = alice || a = bob || a = carol⟩

/-- The definition is restricted to data space 5 (incarnation 3). -/
def dRouting : Routing.State :=
  {routing0 with
    worldRoute := some space5, txRoute := some space5, restricted := fun d => d = dayDef,
    directHome := fun d => if d = dayDef then some (3, space5) else none,
    liveIncarnation := fun d => if d = dayDef then some 3 else none}

def dNum : Numeric.State := {num0 with retail := dTables, routing := dRouting}
def dWorld : World Numeric.State := ⟨dLedger, emptyAuthz, dNum⟩

end Iroha.Isi.Witness.Asset
