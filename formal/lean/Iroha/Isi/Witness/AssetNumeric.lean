import Iroha.Isi.Witness.AssetNumBase
import Iroha.Isi.Asset.ProducerCustody

/-! Success witnesses of the numeric asset instructions: alice (owner of definition 10, holding
100 units) transfers 5 units to bob, mints 5 units to bob, and burns 5 units of her own. -/

namespace Iroha.Isi.Witness.Asset
open Iroha Iroha.Isi.Asset Iroha.Isi.Asset.Numeric

def numericUnits5 : Nat := 5 * 10 ^ 28
def aliceKey : AssetKey := ⟨alice, def1, .global⟩
def bobKey : AssetKey := ⟨bob, def1, .global⟩

theorem transfer_succeeds : (Transfer.exec alice aliceKey bob numericUnits5).succeeds numWorld = true := by
  decide +kernel

private def held (who : AccountId) : World Numeric.State :=
  {numWorld with fam := {num0 with custody := custody0.withProducer (· == who)}}

/-- Only the reverse registration differs from the successful ordinary cases. -/
example : (Transfer.exec alice aliceKey bob numericUnits5).succeeds (held alice) = false :=
  by decide +kernel
example : (Transfer.exec alice aliceKey bob numericUnits5).succeeds (held bob) = false :=
  by decide +kernel
example : (Mint.exec alice bobKey numericUnits5).succeeds (held bob) = false := by decide +kernel
example : (Burn.exec alice aliceKey numericUnits5).succeeds (held alice) = false := by decide +kernel

private def signedInput (selector : String) : Transfer.Origin :=
  { debit := some ⟨7, bob, selector, alice, def1, numericUnits5⟩
    genesis := false, instructionIndex := 0, rootSnapshot := some 1, effectSnapshot := some 1
    rootAnyone := true, context := some (7, selector, bob) }

private def debitSucceeds (o : Transfer.Origin) (units : Nat) : Bool :=
  let q := units * 10 ^ 28
  let authority := Transfer.debitAuthority o bob aliceKey bob q
  (Transfer.exec authority aliceKey bob q).succeeds numWorld

/-- Bob is the invoked subject and has no ordinary permission to debit Alice. -/
theorem signed_swap_debit :
    let exact := signedInput "route_exact_in_base"
    let pool := signedInput "swap_exact_in"
    debitSucceeds exact 5 = true ∧ debitSucceeds exact 4 = false ∧
    debitSucceeds pool 4 = true ∧ debitSucceeds pool 6 = false ∧
    debitSucceeds {exact with instructionIndex := 1} 5 = false ∧
    debitSucceeds {exact with effectSnapshot := some 2} 5 = false ∧
    debitSucceeds {exact with context := none} 5 = false ∧
    debitSucceeds {exact with debit := none} 5 = false := by
  decide +kernel

theorem mint_succeeds : (Mint.exec alice bobKey numericUnits5).succeeds numWorld = true := by
  decide +kernel

theorem burn_succeeds : (Burn.exec alice aliceKey numericUnits5).succeeds numWorld = true := by
  decide +kernel

witness "iroha.transfer" / "Asset" := transfer_succeeds
witness "iroha.mint" / "Asset" := mint_succeeds
witness "iroha.burn" / "Asset" := burn_succeeds

end Iroha.Isi.Witness.Asset
