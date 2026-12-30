import Iroha.Isi.Witness.SorafsPinCustodyBase
import Iroha.Isi.SorafsMarket.Reputation.Handlers

/-! Success witnesses of the reputation journal instructions: the journal manager activates the
first authority policy, then the proof-of-retrievability recorder appends a PoR entry and the token
recorder appends a stream-token delivery entry for a pending delivery. -/

namespace Iroha.Isi.Witness.SorafsMarket.Reputation
open Iroha Iroha.Isi.SorafsMarket Iroha.Isi.SorafsMarket.Reputation
open Iroha.Isi.Witness.SorafsPin.Custody (adv emptyLedger)

def manager : AccountId := ⟨1⟩
def porRec : AccountId := ⟨2⟩
def disputeRec : AccountId := ⟨3⟩
def tokenRec : AccountId := ⟨4⟩
def provOwner : AccountId := ⟨20⟩

def policy : Policy := ⟨1, none, porRec, disputeRec, tokenRec, 1000000, 0⟩

def state0 : State where
  op := ⟨fun _ => true, fun _ => 777, fun _ => true⟩
  active := none
  history := []
  events := []
  ids := []
  sources := []
  head := none
  owners := [(5, provOwner)]
  declared := [5]
  watermark := none
  deliveries := []

def authz : Authz where
  direct := fun a =>
    if a = manager then [manages] else if a = porRec || a = tokenRec then [records] else []
  roles := fun _ => []
  rolePerms := fun _ => none

def ledger : Ledger :=
  { emptyLedger with account := fun a =>
      a = manager || a = porRec || a = disputeRec || a = tokenRec || a = provOwner }

def world0 : World State := ⟨ledger, authz, state0⟩

/-- Block `h` at millisecond `ms`. -/
def blk (h ms : Nat) : Block := ⟨h, h - 1, ms⟩

theorem setPolicy_succeeds :
    (SetPolicy.exec (blk 10 5000000) manager ⟨policy, some 1⟩).succeeds world0 = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::SetSorafsReputationJournalAuthorityPolicy" := setPolicy_succeeds

def world1 : World State := adv (SetPolicy.exec (blk 10 5000000) manager ⟨policy, some 1⟩) world0

/-- A PoR entry about provider 5 under policy digest 777. -/
def porEntry : Entry := ⟨11, 12, 1, none, 5, 777, porRec, 5100000, .por, 0⟩

theorem por_succeeds : (Por.exec (blk 11 5200000) porRec porEntry).succeeds world1 = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::AppendSorafsPorReputationJournalEntry" := por_succeeds

def tokenEntry : Entry := ⟨21, 22, 1, none, 5, 777, tokenRec, 5100000, .token, 0⟩

/-- A pending delivery of gateway 9, sequence 1, valid until block 20 / 6 000 000 ms. -/
def delivery : Delivery := ⟨some tokenEntry, 99, 10, 5000000, 20, 6000000, .pending⟩

def world2 : World State :=
  { world1 with fam := { world1.fam with deliveries := [((9, 1), delivery)] } }

theorem token_succeeds :
    (Token.exec (blk 11 5200000) tokenRec ⟨tokenEntry, (9, 1), some 99⟩).succeeds world2 = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::AppendSorafsStreamTokenReputationJournalEntry" := token_succeeds

end Iroha.Isi.Witness.SorafsMarket.Reputation
