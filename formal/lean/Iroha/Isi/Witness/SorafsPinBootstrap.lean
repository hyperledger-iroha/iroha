import Iroha.Isi.Witness.SorafsPinCustodyBase
import Iroha.Isi.SorafsPin.BootstrapFacts

/-! Success witness of `ApplySorafsRepairV1`: the exceptional signed boundary of plan 77 configures
the council, admits two providers with their owners, grants a scoped completion permission and
registers the compliance role for one operator. -/

namespace Iroha.Isi.Witness.SorafsPin.Bootstrap
open Iroha Iroha.Isi.SorafsPin Iroha.Isi.SorafsPin.Bootstrap Iroha.Isi.Witness.SorafsPin.Custody

def owner1 : AccountId := ⟨20⟩
def owner2 : AccountId := ⟨21⟩
def operator : AccountId := ⟨22⟩

def state0 : State where
  entrypoint := some 77
  selection := 3
  height := 50
  nowMs := 1000
  record := none
  certificate := none
  admission := {}
  owners := fun _ => none
  located := fun _ => false
  protectedOwner := false
  grantees := [owner1]
  roleIds := []
  compliance := ⟨0⟩

def ledger : Ledger := { emptyLedger with account := fun a => a = owner1 || a = owner2 || a = operator }

def world0 : World State := ⟨ledger, ⟨fun _ => [], fun _ => [], fun _ => none⟩, state0⟩

def payload : Payload where
  digest := 1
  council := 2
  councilOk := true
  councilBytes := 100
  providers := [⟨some 5, owner1, true, 200⟩, ⟨some 6, owner2, true, 200⟩]
  grants := [⟨owner1, ⟨"CanCompleteSorafsReplicationOrder", [5]⟩, some 5, true⟩]
  operators := [operator]

def plan : Plan := ⟨77, 3, 50, payload, 9⟩

theorem apply_succeeds : (Apply.exec plan ⟨1⟩).succeeds world0 = true := by decide +kernel

witness "iroha.sorafs.bootstrap.repair.apply.v1" := apply_succeeds

end Iroha.Isi.Witness.SorafsPin.Bootstrap
