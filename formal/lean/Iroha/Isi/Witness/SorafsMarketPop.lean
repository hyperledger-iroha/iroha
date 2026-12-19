import Iroha.Isi.Witness.SorafsPinCustodyBase
import Iroha.Isi.SorafsMarket.Pop.Reachable

/-! Success witnesses of the PoP credential registry: the registry manager installs the first issuer
policy, the issuer commits a two-credential batch and then publishes a revocation list that revokes
one of them. -/

namespace Iroha.Isi.Witness.SorafsMarket.Pop
open Iroha Iroha.Isi.SorafsMarket Iroha.Isi.SorafsMarket.Pop
open Iroha.Isi.Witness.SorafsPin.Custody (adv emptyLedger)

def manager : AccountId := ⟨1⟩
def issuer : AccountId := ⟨2⟩

def policy : Policy := ⟨1, 1, none, 3, issuer, 9, 10, 10, 100000, 60, false⟩

def state0 : State where
  op := ⟨fun _ => true, fun _ => 800, fun _ n => n + 1, fun seq _ _ _ _ _ => 5000 + seq,
    fun _ => true, fun _ => true, fun n => n⟩
  policy := none
  status := none
  audits := []
  credentials := []
  nonces := []
  roots := []
  lists := []
  revocations := []

def authz : Authz where
  direct := fun a => if a = manager then [manages] else if a = issuer then [operates] else []
  roles := fun _ => []
  rolePerms := fun _ => none

def ledger : Ledger := { emptyLedger with account := fun a => a = manager || a = issuer }

def world0 : World State := ⟨ledger, authz, state0⟩

/-- Block `h` at second `s`. -/
def blk (h s : Nat) : Block := ⟨h, h - 1, s * 1000⟩

theorem setPolicy_succeeds : (SetPolicy.exec (blk 5 1000) manager policy).succeeds world0 = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::SetSorafsPopIssuerPolicy" := setPolicy_succeeds

def world1 : World State := adv (SetPolicy.exec (blk 5 1000) manager policy) world0

def items : List Commitment :=
  [⟨11, 1, 500, 1, 1, 1900, 2900⟩, ⟨12, 2, 500, 1, 1, 1900, 2900⟩]

def batch : Batch where
  digest := 800
  root := ⟨500, 1, 2, none, 3, 9, 2000⟩
  list := ⟨1, 500, 600, 3, 9, 2000, []⟩
  items := items
  payload := 1

theorem commit_succeeds : (Commit.exec (blk 6 2000) issuer batch).succeeds world1 = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::CommitSorafsPopCredentialBatch" := commit_succeeds

def world2 : World State := adv (Commit.exec (blk 6 2000) issuer batch) world1

/-- The second publication revokes the credential with nonce 1 at second 2500. -/
def revocation : Publish := ⟨800, ⟨2, 500, 601, 3, 9, 3000, [⟨1, 2500, 5⟩]⟩, 2⟩

theorem publish_succeeds : (Publish.exec (blk 7 3000) issuer revocation).succeeds world2 = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::PublishSorafsPopRevocationList" := publish_succeeds

end Iroha.Isi.Witness.SorafsMarket.Pop
