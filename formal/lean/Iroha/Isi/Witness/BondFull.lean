import Iroha.Isi.Witness.BondBase
import Iroha.Isi.Witness.NumericBase
import Iroha.Isi.Finance.BondClaim
import Iroha.Isi.Finance.BondRetire

/-! Success witnesses of the bond instructions that move value through the shared numeric state:
funding a recorded cash flow, claiming a funded one, and retiring treasury units. The first coupon
(flow 0) is recorded and due 300 (funding), respectively funded with 300 and entitling the holder of
three bond units to 300 (claim). The payment asset has no precision limit. -/

namespace Iroha.Isi.Witness.Bond
open Iroha.Isi.Finance.Bond

def later' (w : World State) (t : Nat) : World State := {w with fam := {w.fam with now := t}}

/-- Flow 0 of the coupon bond after `f` modified it, at time 2500. -/
def withFlow (f : Flow → Flow) : World State :=
  let w := later' (registered couponTerms 1000) 2500
  match w.fam.load d with
  | none => w
  | some r => {w with fam := w.fam.store (r.setFlow 0 (f r.flows.head!))}

def payAsset : AssetDefId := Witness.Bond.pay

def fundLedger : Ledger := {ledger with
  bal := fun k => if k = ⟨issuer, d, .global⟩ then some (7 * U) else if k = ⟨holder, d, .global⟩ then some (3 * U)
    else if k = ⟨agent, payAsset, .global⟩ then some 500 else none,
  supply := fun x => if x = d then 10 * U else if x = payAsset then 500 else 0}

def full (w : World State) (l : Ledger) : World Full :=
  ⟨l, w.authz, ⟨w.fam, numericAt 9, fun _ _ _ _ _ _ _ _ => some [1], fun _ _ _ _ _ _ => some 1⟩⟩

theorem fund_succeeds :
    (FundCashflow.exec agent d 0 ⟨agent, payAsset, .global⟩).succeeds
      (full (withFlow fun f => {f with status := .recorded, due := 300, entitled := 3 * U, holders := 1})
        fundLedger) = true := by decide +kernel
witness "iroha.bond" / "FundCashflow" := fund_succeeds

def fundedWorld : World State :=
  let w := withFlow fun f => {f with status := .funded, due := 300, funded := 300, entitled := 3 * U, holders := 1}
  {w with fam := {w.fam with entitlements := fun d' i' a' =>
    if d' = d ∧ i' = 0 ∧ a' = holder then some ⟨3 * U, 300, none⟩ else none}}

def claimLedger : Ledger := {fundLedger with
  bal := fun k => if k = ⟨issuer, d, .global⟩ then some (7 * U) else if k = ⟨holder, d, .global⟩ then some (3 * U)
    else if k = ⟨vault, payAsset, .global⟩ then some 300 else none,
  supply := fun x => if x = d then 10 * U else if x = payAsset then 300 else 0,
  account := fun a => a == issuer || a == agent || a == holder || a == vault}

theorem claim_succeeds :
    (ClaimCashflow.exec holder d 0 holder).succeeds (full fundedWorld claimLedger) = true := by
  decide +kernel
witness "iroha.bond" / "ClaimCashflow" := claim_succeeds

/-- The issuer retires two of the seven bond units it holds. -/
theorem retire_succeeds :
    (RetireTreasuryUnits.exec issuer d (2 * U)).succeeds (full (registered couponTerms 1000) fundLedger) = true := by
  decide +kernel
witness "iroha.bond" / "RetireTreasuryUnits" := retire_succeeds

end Iroha.Isi.Witness.Bond
