import Iroha.Isi.Witness.SorafsPinCustodyBase
import Iroha.Isi.SorafsMarket.Replication.Reachable

/-! Success witnesses of the replication order instructions: an owner installs and revokes its
provider's completion authority, an issuer issues and revises a two-provider order for an approved
pin, a provider's signer completes its share and an overdue order is expired. -/

namespace Iroha.Isi.Witness.SorafsMarket.Replication
open Iroha Iroha.Isi.SorafsMarket Iroha.Isi.SorafsMarket.Replication
open Iroha.Isi.Witness.SorafsPin.Custody (adv emptyLedger)

def issuer : AccountId := ⟨1⟩
def owner5 : AccountId := ⟨20⟩
def owner6 : AccountId := ⟨21⟩
def signer5 : AccountId := ⟨30⟩
def signer6 : AccountId := ⟨31⟩

def auth5 : Auth := ⟨owner5, signer5, ⟨1, 1, none, 900⟩⟩
def auth6 : Auth := ⟨owner6, signer6, ⟨2, 1, none, 901⟩⟩

def pin : Pin :=
  ⟨100, 200, 7, 300, 400, 1000, 2, 100000, 400, some 500, none, none, .approved 500⟩

def state0 : State where
  syntaxOk := fun _ => true
  isAuto := fun _ => false
  autoId := fun d => d
  autoSlice := fun _ => some 1
  owners := [(5, owner5), (6, owner6)]
  auths := []
  pins := [(100, pin)]
  orders := []
  archives := []
  byOrder := []
  musubi := 0

def authz : Authz where
  direct := fun a =>
    if a = issuer then [issues] else if a = signer5 then [completes 5] else []
  roles := fun _ => []
  rolePerms := fun _ => none

def ledger : Ledger := { emptyLedger with account := fun a => a = owner5 || a = owner6 || a = signer5 || a = signer6 }

/-- No completion authority is installed yet. -/
def bare : World State := ⟨ledger, authz, state0⟩

theorem setAuth_succeeds : (SetAuth.exec owner5 5 none auth5).succeeds bare = true := by decide +kernel

witness "iroha.instruction.v1::sorafs::SetProviderIngestCompletionAuthority" := setAuth_succeeds

/-- Both providers hold an installed authority. -/
def world0 : World State :=
  adv (SetAuth.exec owner6 6 none auth6) (adv (SetAuth.exec owner5 5 none auth5) bare)

theorem revoke_succeeds : (Revoke.exec owner5 5 auth5).succeeds world0 = true := by decide +kernel

witness "iroha.instruction.v1::sorafs::RevokeProviderIngestCompletionAuthority" := revoke_succeeds

def order : Order :=
  ⟨7, 100, 200, 7, 2, [⟨5, 10, none⟩, ⟨6, 10, none⟩], 1000, 5000, 1000, 99000, 98000, []⟩

def issue : Issue := ⟨7, 1000, 5000, order, 200, none⟩

theorem issue_succeeds : (Issue.exec issuer issue).succeeds world0 = true := by decide +kernel

witness "iroha.instruction.v1::sorafs::IssueReplicationOrder" := issue_succeeds

def world1 : World State := adv (Issue.exec issuer issue) world0

theorem revise_succeeds :
    (Revise.exec issuer ⟨7, 1, 2, [⟨5, 12, none⟩, ⟨6, 12, none⟩]⟩).succeeds world1 = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::ReviseReplicationOrderAssignments" := revise_succeeds

/-- Block 4 at second 2000; block 3 is committed with hash 33. -/
def ctx (now : Nat) : Ctx := ⟨⟨5, 4, now * 1000⟩, fun h => if h = 3 then some 33 else none⟩

def done : Complete := ⟨7, 5, 1500, 1, auth5, ⟨3, 33⟩⟩

theorem complete_succeeds : (Complete.exec (ctx 2000) signer5 done).succeeds world1 = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::CompleteReplicationOrder" := complete_succeeds

def musubi : Musubi := ⟨fun _ _ => true, fun s _ => some s.musubi⟩

theorem expire_succeeds :
    (Expire.exec musubi (ctx 7000) issuer ⟨7, 6000⟩).succeeds world1 = true := by decide +kernel

witness "iroha.instruction.v1::sorafs::ExpireReplicationOrder" := expire_succeeds

end Iroha.Isi.Witness.SorafsMarket.Replication
