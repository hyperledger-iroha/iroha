import Iroha.Isi.Witness.BondBase

/-! Success witnesses of the bond instructions that touch only the bond tables: registration, paying
agent replacement, default declaration, cash-flow closing, issuer call and record-date snapshots. -/

namespace Iroha.Isi.Witness.Bond
open Iroha.Isi.Finance.Bond

theorem register_succeeds : (Register.exec issuer d terms).succeeds world = true := by decide +kernel
witness "iroha.bond" / "Register" := register_succeeds

theorem replaceAgent_succeeds :
    (ReplacePayingAgent.exec issuer d newAgent).succeeds (registered terms 1000) = true := by
  decide +kernel
witness "iroha.bond" / "ReplacePayingAgent" := replaceAgent_succeeds

/-- The same world with the clock moved to `t`. -/
def later (w : World State) (t : Nat) : World State := {w with fam := {w.fam with now := t}}

/-- The first coupon fell due at 2000, the grace period of 10 ended, and nothing was funded. -/
theorem default_succeeds :
    (DeclareDefault.exec agent d 0 9).succeeds (later (registered couponTerms 1000) 2500) = true := by
  decide +kernel
witness "iroha.bond" / "DeclareDefault" := default_succeeds

/-- Flow 0 was funded with 300 and nothing has been paid out yet. -/
def fundedBond : World State :=
  let w := later (registered couponTerms 1000) 2500
  match w.fam.load d with
  | none => w
  | some r =>
    let f := r.flows.head!
    {w with fam := w.fam.store (r.setFlow 0 {f with status := .funded, funded := 300})}

theorem close_succeeds : (CloseCashflow.exec agent d 0).succeeds fundedBond = true := by
  decide +kernel
witness "iroha.bond" / "CloseCashflow" := close_succeeds

theorem call_succeeds : (Call.exec issuer d 3000).succeeds (registered couponTerms 1000) = true := by
  decide +kernel
witness "iroha.bond" / "Call" := call_succeeds

/-- The holder owns three bond units at the record date of the first coupon. -/
def holderLedger : Ledger :=
  {ledger with bal := fun k => if k = ⟨holder, d, .global⟩ then some (3 * U) else ledger.bal k}

def holderWorld : World State :=
  let w := later (registered couponTerms 1000) 2000
  ⟨holderLedger, w.authz, {w.fam with assetIndex := fun _ => [⟨holder, d, .global⟩]}⟩

theorem record_succeeds : (RecordCashflow.exec holder d 0).succeeds holderWorld = true := by
  decide +kernel
witness "iroha.bond" / "RecordCashflow" := record_succeeds

end Iroha.Isi.Witness.Bond
