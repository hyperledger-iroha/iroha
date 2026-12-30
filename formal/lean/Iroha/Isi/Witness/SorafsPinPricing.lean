import Iroha.Core.Witness
import Iroha.Isi.SorafsPin.Pricing

/-! Success witness of `SetPricingSchedule`: a holder of `CanSetSorafsPricing` installs a valid
three-tier schedule over a different, older one. -/

namespace Iroha.Isi.Witness.SorafsPin.Pricing
open Iroha Iroha.Isi.SorafsPin Iroha.Isi.SorafsPin.Pricing

def sched : Schedule where
  version := 1
  xor := true
  default := .hot
  tiers := [⟨.hot, 3, 2⟩, ⟨.warm, 2, 1⟩, ⟨.cold, 1, 1⟩]
  multiplierBps := 12000
  onboardBps := 5000
  onboardSecs := 86400
  windowSecs := 3600
  graceSecs := 60
  alertBps := 2000
  loyaltyMonths := 6
  loyaltyBps := 500
  commitments := [(10, 100), (100, 300)]
  notesOk := true

def admin : AccountId := ⟨1⟩

def emptyLedger : Ledger := ⟨fun _ => none, fun _ => none, fun _ => 0, fun _ => false⟩
def authz : Authz := ⟨fun a => if a = admin then [permission] else [], fun _ => [], fun _ => none⟩

/-- The installed schedule is an invalid, version-0 one. -/
def world : World State := ⟨emptyLedger, authz, ⟨{ sched with version := 0 }⟩⟩

theorem set_succeeds : (Set.exec admin sched).succeeds world = true := by decide +kernel

witness "iroha.instruction.v1::sorafs::SetPricingSchedule" := set_succeeds

end Iroha.Isi.Witness.SorafsPin.Pricing
