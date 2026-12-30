import Iroha.Isi.Witness.SorafsPinCustodyBase
import Iroha.Isi.SorafsPin.AuthorityReach

/-! Success witnesses of the SoraFS authority governance instructions: a bonded citizen proposes to
grant the reserve-policy authority to an account in the admission window of term 1, and a
Parliament manager then opens the first Parliament attempt for that proposal. -/

namespace Iroha.Isi.Witness.SorafsPin.Authority
open Iroha Iroha.Isi.SorafsPin Iroha.Isi.SorafsPin.Authority Iroha.Isi.Witness.SorafsPin.Custody

def citizen : AccountId := ⟨1⟩
def candidate : AccountId := ⟨2⟩
def manager : AccountId := ⟨3⟩

/-- Height 100 of network 9, five-block epochs, a 500 bond required of citizens. -/
def state0 : State where
  active := true
  network := 9
  height := 100
  epochLength := some 5
  bond := fun a => if a = citizen then some 1000 else none
  requiredBond := 500
  baseline := fun _ => false
  standalone := fun _ => false
  proposals := []
  leases := []
  heads := fun _ => none
  owners := fun _ => none
  completion := fun _ => none
  compliance := ⟨0⟩
  complianceEpochs := false

def ledger : Ledger := { emptyLedger with account := fun a => a = candidate }

def authz : Authz where
  direct := fun a => if a = manager then [manage] else []
  roles := fun _ => []
  rolePerms := fun _ => none

def world0 : World State := ⟨ledger, authz, state0⟩

/-- Grant at term 1 (window 321 to 641, admission opens at block 1 and closes at block 316). -/
def proposal : Proposal :=
  ⟨1, 2, 3, 4, 9, true, candidate, .reservePolicy, .grant, 5, 1, 0, none⟩

theorem propose_succeeds : (Propose.exec citizen proposal).succeeds world0 = true := by decide +kernel

witness "iroha.sorafs.authority.propose.v1" := propose_succeeds

def world1 : World AState :=
  let w := adv (Propose.exec citizen proposal) world0
  ⟨w.ledger, w.authz, ⟨w.fam, fun _ _ => none, 5, true, true⟩⟩

theorem create_succeeds : (Create.exec manager proposal 0).succeeds world1 = true := by decide +kernel

witness "iroha.sorafs.authority.attempt.create.v1" := create_succeeds

end Iroha.Isi.Witness.SorafsPin.Authority
