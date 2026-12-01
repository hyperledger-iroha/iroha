import Iroha.Isi.Witness.SorafsPinCustodyBase
import Iroha.Isi.SorafsMarket.Admission.Propose
import Iroha.Isi.SorafsMarket.Admission.Genesis

/-! Success witnesses of the provider admission instructions: the signed genesis instruction installs
the council and admits two providers (their owners are established and receive the repair
permission), and a bonded citizen proposes establishing an owner. -/

namespace Iroha.Isi.Witness.SorafsMarket.Admission
open Iroha Iroha.Isi.SorafsMarket Iroha.Isi.SorafsMarket.Admission
open Iroha.Isi.Witness.SorafsPin.Custody (emptyLedger)

def owner1 : AccountId := ⟨20⟩
def owner2 : AccountId := ⟨21⟩

/-- Nothing exists under the admission prefix yet. -/
def state0 : State where
  foreign := false
  council := none
  heads := []
  records := []
  count := 0
  historyBytes := 0
  historyMax := 1000000
  frameLen := fun _ => 100
  owners := []
  musubi := 0
  refresh := fun m _ _ => some m

def ledger : Ledger := { emptyLedger with account := fun a => a = owner1 || a = owner2 }

def world0 : World State := ⟨ledger, ⟨fun _ => [], fun _ => [], fun _ => none⟩, state0⟩

/-- The direct signed instruction of the initial genesis block 1 at second 1000. -/
def ctx : Ctx := ⟨⟨1, 0, 1000000⟩, true, true, true, 16, 100000⟩

def init : Init :=
  ⟨⟨true, 7⟩, [⟨5, owner1, 1, 1000000, true, 51⟩, ⟨6, owner2, 1, 1000000, true, 52⟩], 2000⟩

theorem initialize_succeeds : (Initialize.exec ctx ⟨1⟩ init).succeeds world0 = true := by decide +kernel

witness "iroha.sorafs.v1.provider_admission.initialize" := initialize_succeeds

def citizen : AccountId := ⟨1⟩

def proposals : Proposals where
  subjectOk := fun _ _ => true
  fingerprint := fun _ => 4242
  exactU64 := fun _ => true
  standalone := fun _ => false
  citizens := [(citizen, 1000)]
  bond := 500
  proposals := []

def world1 : World Proposals := ⟨emptyLedger, ⟨fun _ => [], fun _ => [], fun _ => none⟩, proposals⟩

theorem propose_succeeds :
    (Propose.exec ⟨10, 9, 1000000⟩ citizen (.establish 5 owner1)).succeeds world1 = true := by
  decide +kernel

witness "iroha.instruction.v1::governance::ProposeSorafsProviderGovernance" := propose_succeeds

end Iroha.Isi.Witness.SorafsMarket.Admission
