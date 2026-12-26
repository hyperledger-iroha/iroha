import Iroha.Isi.Witness.SorafsPinPinBase
import Iroha.Isi.Witness.SorafsPinCustodyBase
import Iroha.Isi.SorafsPin.CapacityReach

/-! The registered owner of provider 5 declares 100 GiB backed by an owner-funded reserve.
The catalog witness uses the owner-reporting selection. After the complete reliability
binding, an independent meter reports the window against the same declaration and credit. -/

namespace Iroha.Isi.Witness.SorafsPin.Capacity
open Iroha Iroha.Isi.SorafsPin Iroha.Isi.SorafsPin.Capacity Iroha.Isi.Witness.SorafsPin.PinBase

open Iroha.Isi.Witness.SorafsPin.Custody (adv)

def owner : AccountId := ⟨20⟩
def completionSigner : AccountId := ⟨21⟩
def meter : AccountId := ⟨22⟩

def cfg : Config :=
  ⟨true, [owner], fun _ => none, true, 100000, true, 5000, 9000, 9000, 3, 1000, 2, 2, 2⟩

/-- Funds are in 10^-28 units: the reserve holds 10^30 beyond a debt of 100. -/
def credit : Credit :=
  ⟨true, 10 ^ 30, 10 ^ 30, 0, 0, 0, 0, none, 0, 0, none⟩

def state (pin : Pin.State) : State where
  pin := pin
  cfg := cfg
  completionSigner := fun p => (pin.completion p).map (fun _ => completionSigner)
  decls := fun _ => none
  ledgers := fun _ => none
  credit := fun p => if p = provider then some credit else none
  reservePolicy := true
  reserve := fun p => if p = provider then some ⟨owner, 200, 10 ^ 30 + 100, 100⟩ else none
  custodySpendable := 10 ^ 31
  custodyReserved := 10 ^ 30

def ledger : Ledger := { PinBase.ledger with account := fun a => a = owner }

def decl : Declaration :=
  ⟨1, provider, 100, 0, 1000000000, 1000, some .hot, some owner, [(7, 50)], true, true⟩

/-- No capacity row yet: the declaration creates it. -/
def world0 : World State := ⟨ledger, PinBase.authz, state { emptyState with capacity := [] }⟩

theorem declare_succeeds : (Declare.exec owner decl).succeeds world0 = true := by decide +kernel

witness "iroha.instruction.v1::sorafs::RegisterCapacityDeclaration" := declare_succeeds

def world1 : World State := adv (Declare.exec owner decl) world0

/-- 80 GiB used of 100 over a one-hour window, with 1 GiB served. -/
def report : Report := ⟨provider, 1, 100, 100, 80, 1000, 4600, 10000, 10000, 1073741824, 0, 0, 0, 0⟩

theorem telemetry_succeeds : (Telemetry.exec owner report).succeeds world1 = true := by decide +kernel

witness "iroha.instruction.v1::sorafs::RecordCapacityTelemetry" := telemetry_succeeds

/-- All three accounts have both permission and submitter approval.
Only the independent meter passes the provider identity checks. -/
def withMeter (registered : World State) (epoch : Nat) : World State :=
  let allowed := [owner, completionSigner, meter]
  { ledger := { registered.ledger with account := allowed.contains }
    authz := ⟨fun a => if allowed.contains a then [Reliability.meterPerm] else [],
      fun _ => [], fun _ => none⟩
    fam := { registered.fam with
      cfg := { registered.fam.cfg with submitters := allowed }
      pin := { registered.fam.pin with nowMs := epoch * 1000 } } }

def meteredWorld := withMeter world1 4600

/-- All seventeen interfaces in `SORAFS_RELIABILITY.rebinds` have a single implementation. -/
def measured := Reliability.selectedTelemetry 17 17 true

theorem original_owner_retry_succeeds :
    let original := Reliability.selectedTelemetry 0 17 true owner report
    original.succeeds (adv original world1) = true := by decide +kernel

theorem metered_succeeds : (measured meter report).succeeds meteredWorld = true := by decide +kernel

/-- With consensus at 4602 every window has closed. Only the declaration term changes.
Both endpoints are inclusive, and a one-second overrun at either end fails. -/
theorem metered_term_inclusive :
    let register := Declare.exec owner { decl with validFrom := 1000, validUntil := 4600 }
    let narrow := withMeter (adv register world0) 4602
    let wide := withMeter world1 4602
    let early := measured meter { report with windowStart := 999 }
    let late := measured meter { report with windowEnd := 4601 }
    register.succeeds world0 = true ∧ (measured meter report).succeeds narrow = true ∧
    early.succeeds wide = true ∧ early.succeeds narrow = false ∧
    late.succeeds wide = true ∧ late.succeeds narrow = false := by
  decide +kernel

/-- Storage costs one ninth of an XOR rounded to nine places, plus one tenth for egress.
The ledger and credit record the same debit. -/
theorem metered_fee_debited :
    let after := (adv (measured meter report) meteredWorld).fam
    let debit := 211111111 * Pricing.nano
    (after.ledger provider).accrued = debit ∧
    (after.credit provider).map Credit.available = some (credit.available - debit) := by
  decide +kernel

theorem metered_replay_refused :
    (measured meter report).succeeds (adv (measured meter report) meteredWorld) = false := by
  decide +kernel

theorem metered_self_reports_refused :
    (measured owner report).succeeds meteredWorld = false ∧
    (measured completionSigner report).succeeds meteredWorld = false := by decide +kernel

theorem metered_invalid_counts_refused :
    (measured meter { report with pdpFailures := 1 }).succeeds meteredWorld = false ∧
    (measured meter { report with potrBreaches := 1 }).succeeds meteredWorld = false := by
  decide +kernel

theorem metered_future_or_unauthorized_refused :
    (measured meter { report with windowEnd := 4601 }).succeeds meteredWorld = false ∧
    (measured meter report).succeeds { meteredWorld with authz := PinBase.authz } = false := by
  decide +kernel

theorem metered_idle_succeeds :
    (measured meter { report with effective := 0, utilised := 0, egressBytes := 0 }).succeeds
      meteredWorld = true := by decide +kernel

/-- The provider used 300 GiB over earlier windows and then renewed its declaration of 100 GiB
under the original rules. -/
def renewedWorld (registered : World State) : World State :=
  { registered with fam := { registered.fam with
      ledgers := fun p => if p = provider then
        some { declared := 100, utilised := 300, lastStart := 100, lastEnd := 900, nonce := 0 }
      else none } }

/-- The original rules refuse every later report. The reliability rules accept the next one. -/
theorem metered_after_renewal :
    (Telemetry.exec owner report).succeeds (renewedWorld world1) = false ∧
    (measured meter report).succeeds (renewedWorld meteredWorld) = true := by decide +kernel

/-- The last window ended long before the current term. Only the time inside the term counts
as a gap. -/
theorem metered_after_lapse :
    let lapsed := { report with windowStart := 300000, windowEnd := 303600 }
    let register := Declare.exec owner { decl with validFrom := 299000 }
    let now := renewedWorld (withMeter (adv register world0) 303600)
    let old := renewedWorld (withMeter world1 303600)
    register.succeeds world0 = true ∧ (measured meter lapsed).succeeds now = true ∧
    (measured meter lapsed).succeeds old = false := by decide +kernel

/-- With 1 unit of credit left the ledger still records the full fee and the credit ends
at zero. -/
theorem metered_exhausted_credit :
    let poor : World State := { meteredWorld with fam := { meteredWorld.fam with
      credit := fun p => if p = provider then some { credit with available := 1 } else none } }
    let after := (adv (measured meter report) poor).fam
    (measured meter report).succeeds poor = true ∧
    (after.ledger provider).accrued = 211111111 * Pricing.nano ∧
    (after.credit provider).map Credit.available = some 0 := by decide +kernel

theorem incomplete_binding_refused :
    (Reliability.selectedTelemetry 16 17 true meter report).succeeds meteredWorld = false ∧
    (Reliability.selectedTelemetry 17 17 false meter report).succeeds meteredWorld = false := by
  decide +kernel

end Iroha.Isi.Witness.SorafsPin.Capacity
