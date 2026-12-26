import Iroha.Isi.Witness.SorafsPinCustodyBase
import Iroha.Isi.SorafsMarket.Outcome.Reachable

/-! Success witnesses of the proof outcome instructions: the manager installs the signer policy of
provider 5, then a recorder submits a provider-signed accepted PDP archive and a gateway-signed
PoTR receipt. -/

namespace Iroha.Isi.Witness.SorafsMarket.Outcome
open Iroha Iroha.Isi.SorafsMarket Iroha.Isi.SorafsMarket.Outcome
open Iroha.Isi.Witness.SorafsPin.Custody (adv emptyLedger)

def manager : AccountId := ⟨1⟩
def recorder : AccountId := ⟨2⟩
def provOwner : AccountId := ⟨20⟩

def state0 : State where
  keysOk := fun _ => true
  digest := fun _ => 700
  signed := fun _ _ => true
  archiveDigest := fun _ => 33
  recordOk := fun _ => true
  owners := [(5, provOwner)]
  policies := []
  outcomes := []
  events := []
  head := none

def authz : Authz where
  direct := fun a => if a = manager then [manages] else []
  roles := fun _ => []
  rolePerms := fun _ => none

def ledger : Ledger := { emptyLedger with account := fun a => a = manager || a = recorder }

def world0 : World State := ⟨ledger, authz, state0⟩

/-- Block `h` at second `s`. -/
def blk (h s : Nat) : Block := ⟨h, h - 1, s * 1000⟩

def policy : Policy := ⟨1, 5, 1, none, 9, 41, 42, 43, 1000, 100000⟩

theorem setPolicy_succeeds : (SetPolicy.exec (blk 5 1500) manager policy).succeeds world0 = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::SetSorafsProofOutcomeSignerPolicy" := setPolicy_succeeds

def world1 : World State := adv (SetPolicy.exec (blk 5 1500) manager policy) world0

/-- An accepted challenge answered by the provider's signed proof inside its deadline. -/
def archive : Archive :=
  ⟨1, 1, 11, 12, 13, 5, 3, 9, 2000, 3000, 2500, .accepted, some (77, 41, 11, true), 4, 4, 100, true⟩

theorem pdp_succeeds : (Pdp.exec (blk 6 2600) recorder archive).succeeds world1 = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::SubmitSorafsProofOutcome" / "Pdp" := pdp_succeeds

def receipt : Receipt := ⟨21, 22, 5, 13, 43, 42, 2000000, 2100000, 1, true⟩

theorem potr_succeeds : (Potr.exec (blk 6 2600) recorder receipt 9).succeeds world1 = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::SubmitSorafsProofOutcome" / "Potr" := potr_succeeds

end Iroha.Isi.Witness.SorafsMarket.Outcome
