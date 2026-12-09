import Iroha.Isi.Witness.EscrowBase
import Iroha.Isi.Witness.NumericBase
import Iroha.Isi.Custody.EscrowNativeCatalogClose
import Iroha.Isi.Custody.EscrowNativeCatalogOpen

/-! Success witnesses of the native escrow instructions on the composed numeric world: opening a
marketplace and a conditional escrow, release, cancellation, dispute resolution, conditional expiry
and condition attestation. Block time is 9. Account 2 is the custody account and holds one unit of
asset 0 in the standard fixture ledger; account 1 (the seller) holds one unit in `sellerLedger`.
Escrow-capture profiles are not installed (see `EscrowBase`). -/

namespace Iroha.Isi.Witness.Escrow
open Iroha.Isi.Custody Iroha.Isi.Custody.Escrow Iroha.Isi.Custody.EscrowNative

def fillCodec : EscrowNumeric.Codec := by
  repeat' first | exact none | exact [] | exact default | intro _ | constructor

def codec : EscrowNumeric.Codec := {fillCodec with
  encRetained := fun _ _ _ _ _ _ => some [1], encFunding := fun _ _ _ _ => some [1]}

def unit : Row := {row with amount := 1, remaining := 1}

def native (r : Row) : NativeWorld.State := ⟨stateOf r, numericAt 9, codec⟩

def custodyLedger : Ledger := NumericFixture.ledger
def sellerLedger : Ledger := {custodyLedger with
  bal := fun k => if k = (⟨⟨1⟩, ⟨0⟩, .global⟩ : AssetKey) then some 1 else none}

def nw (r : Row) : World NativeWorld.State := ⟨custodyLedger, authz, native r⟩

theorem open_succeeds : (openMarket ⟨8, ⟨0⟩, 1, []⟩ seller).succeeds
    ⟨sellerLedger, authz, native unit⟩ = true := by decide +kernel
witness "iroha.instruction.v1::escrow::OpenAssetEscrow" := open_succeeds

/-- An oracle condition attested by account 9 and a 20-tick window; expiry 50. -/
def conditions : List Condition := [.oracle "temp" ⟨9⟩ (.equals (.boolean true)) 1, .within "w" 20]

theorem openConditional_succeeds :
    (openConditional buyer conditions 50 ⟨8, ⟨0⟩, 1, []⟩ seller).succeeds
      ⟨sellerLedger, authz, native unit⟩ = true := by decide +kernel
witness "iroha.instruction.v1::escrow::OpenConditionalEscrow" := openConditional_succeeds

def paid : Row := {unit with buyer := some buyer, status := .paymentSent}

theorem release_succeeds : (releaseMarket 7 seller).succeeds (nw paid) = true := by decide +kernel
witness "iroha.instruction.v1::escrow::ReleaseAssetEscrow" := release_succeeds

theorem cancel_succeeds : (cancelMarket 7 seller).succeeds (nw unit) = true := by decide +kernel
witness "iroha.instruction.v1::escrow::CancelAssetEscrow" := cancel_succeeds

def resolver : Authz := ⟨fun _ => [⟨"CanResolveEscrowDispute", []⟩], fun _ => [], fun _ => none⟩

/-- The whole unit goes to the buyer. -/
theorem resolve_succeeds :
    (resolveMarket 1 0 [4] 7 ⟨9⟩).succeeds
      ⟨custodyLedger, resolver, native {unit with buyer := some buyer, status := .disputed}⟩ = true := by
  decide +kernel
witness "iroha.instruction.v1::escrow::ResolveEscrowDispute" := resolve_succeeds

def lockedConditional : Row :=
  {unit with buyer := some buyer, status := .locked, kind := .conditional, expires := some 50, conditions := conditions.map (fun c => ⟨c, none, none⟩)}

/-- The deadline passed: the remaining unit returns to the seller. -/
theorem expire_succeeds :
    (expireConditional 7 ⟨9⟩).succeeds
      (nw {lockedConditional with expires := some 5}) = true := by decide +kernel
witness "iroha.instruction.v1::escrow::ExpireConditionalEscrow" := expire_succeeds

/-- The last pending oracle condition is attested, releasing the unit to the buyer. -/
theorem attest_succeeds :
    (EscrowNative.attest 7 ⟨"temp", .boolean true, none⟩ ⟨9⟩).succeeds (nw lockedConditional) = true := by
  decide +kernel
witness "iroha.instruction.v1::escrow::AttestEscrowCondition" := attest_succeeds

end Iroha.Isi.Witness.Escrow
