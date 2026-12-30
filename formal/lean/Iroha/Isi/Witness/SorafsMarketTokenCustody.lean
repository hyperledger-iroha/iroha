import Iroha.Isi.Witness.SorafsPinCustodyBase
import Iroha.Isi.SorafsMarket.Token.CustodyCatalog

/-! Success witnesses of the stream-token signer custody instructions: the provider's owner
configures the first policy (block 10), enrolls an attested record anchored at the committed block
11 (block 12) and later revokes the signer key (block 14). -/

namespace Iroha.Isi.Witness.SorafsMarket.TokenCustody
open Iroha Iroha.Isi.SorafsMarket Iroha.Isi.SorafsMarket.Token.Custody
open Iroha.Isi.Witness.SorafsPin.Custody (adv emptyLedger)

def owner : AccountId := ⟨20⟩

/-- Row digests are `1000 + revision`; block hashes are `2000 + height`. -/
def op : Opaque where
  scope := 77
  policyOk := fun _ => true
  digest := fun r => 1000 + r.revision
  request := fun _ _ => 5
  hash := fun h => 2000 + h
  enrolled := fun _ _ _ => true
  retained := fun _ _ => true

def state0 : State where
  op := op
  owners := [(5, owner)]
  heads := []
  recs := []
  heights := []
  keys := []

def authz : Authz where
  direct := fun a => if a = owner then [manage 5] else []
  roles := fun _ => []
  rolePerms := fun _ => none

def ledger : Ledger := { emptyLedger with account := fun a => a = owner }

def world0 : World State := ⟨ledger, authz, state0⟩

/-- Block `h` at millisecond `ms`. -/
def blk (h ms : Nat) : Block := ⟨h, h - 1, ms⟩

def policy : Policy := ⟨77, 5, 11, 1, 1, 9, 3, 0, 12, 1, 1, 8, 0, 0⟩

theorem configure_succeeds :
    (Configure.exec (blk 10 5000) owner 5 0 0 policy).succeeds world0 = true := by decide +kernel

witness "iroha.instruction.v1::sorafs::MutateSorafsStreamTokenCustody" / "Configure" := configure_succeeds

def world1 : World State := adv (Configure.exec (blk 10 5000) owner 5 0 0 policy) world0

/-- The attestation is anchored at committed block 11 under the control record 1 (digest 1001). -/
def enrollment : Enrollment := ⟨3000, 1, 0, ⟨11, 2011, 1001⟩⟩

theorem enroll_succeeds :
    (Enroll.exec (blk 12 6000) owner 5 1 1001 enrollment).succeeds world1 = true := by decide +kernel

witness "iroha.instruction.v1::sorafs::MutateSorafsStreamTokenCustody" / "Enroll" := enroll_succeeds

def world2 : World State := adv (Enroll.exec (blk 12 6000) owner 5 1 1001 enrollment) world1

theorem revoke_succeeds :
    (Revoke.exec (blk 14 7000) owner 5 2 1002 true false).succeeds world2 = true := by decide +kernel

witness "iroha.instruction.v1::sorafs::MutateSorafsStreamTokenCustody" / "Revoke" := revoke_succeeds

end Iroha.Isi.Witness.SorafsMarket.TokenCustody
