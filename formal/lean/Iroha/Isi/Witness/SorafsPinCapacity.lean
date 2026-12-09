import Iroha.Isi.Witness.SorafsPinPinBase
import Iroha.Isi.Witness.SorafsPinCustodyBase
import Iroha.Isi.SorafsPin.CapacityReach

/-! Success witnesses of the capacity instructions: the registered owner of provider 5 declares
100 GiB backed by an owner-funded reserve, then reports a window of telemetry that accrues storage
and egress fees and settles them against the provider's credit. -/

namespace Iroha.Isi.Witness.SorafsPin.Capacity
open Iroha Iroha.Isi.SorafsPin Iroha.Isi.SorafsPin.Capacity Iroha.Isi.Witness.SorafsPin.PinBase

open Iroha.Isi.Witness.SorafsPin.Custody (adv)

def owner : AccountId := ⟨20⟩

def cfg : Config :=
  ⟨true, [owner], fun _ => none, true, 100000, true, 5000, 9000, 9000, 3, 1000, 2, 2, 2⟩

/-- Funds are in 10^-28 units: the reserve holds 10^30 beyond a debt of 100. -/
def credit : Credit :=
  ⟨true, 10 ^ 30, 10 ^ 30, 0, 0, 0, 0, none, 0, 0, none⟩

def state (pin : Pin.State) : State where
  pin := pin
  cfg := cfg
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
def report : Report := ⟨provider, 1, 100, 100, 80, 1000, 4600, 10000, 10000, 1073741824, 0, 0⟩

theorem telemetry_succeeds : (Telemetry.exec owner report).succeeds world1 = true := by decide +kernel

witness "iroha.instruction.v1::sorafs::RecordCapacityTelemetry" := telemetry_succeeds

end Iroha.Isi.Witness.SorafsPin.Capacity
