import Iroha.Isi.Witness.SorafsPinCustodyBase
import Iroha.Isi.SorafsMarket.Token.GatewayCatalog

/-! Success witnesses of the stream-token gateway instructions: the gateway manager installs the
first policy (block 10), the operator admits an accepted request that takes a lease and a quota row
(block 12), and from that world the operator acknowledges the expired delivery, releases the lease or
expires it, the journal manager cancels the pending delivery and an observer checks the admission.
All times are milliseconds; the only due item at the expiry check is the lease (the quota row retires
a minute later), so the due prefix is a single element. -/

namespace Iroha.Isi.Witness.SorafsMarket.TokenGateway
open Iroha Iroha.Isi.SorafsMarket Iroha.Isi.SorafsMarket.Token.Gateway
open Iroha.Isi.SorafsMarket.Token.Authority (Ctx Exec)
open Iroha.Isi.Witness.SorafsPin.Custody (adv emptyLedger)

def manager : AccountId := ⟨72⟩
def operator : AccountId := ⟨70⟩
def observer : AccountId := ⟨71⟩
def journalMgr : AccountId := ⟨73⟩
def recorder : AccountId := ⟨74⟩

def op : Opaque where
  gatewayId := fun _ _ => 900
  policyDigest := fun _ => 77
  binds := fun _ _ => true
  keys := fun c => [c]
  policyRec := fun r => 600 + r.policy.qual.revision
  mutRec := fun m => 1000 + m.after.revision
  request := fun _ => true
  requestDigest := fun r => 5000 + r.attempt
  shape := fun _ _ => true
  scope := fun p t => p * 1000 + t
  leaseId := fun _ s _ => 20000 + s

def rpolicy : RPolicy := ⟨4444, recorder⟩

def state0 : State where
  op := op
  network := 1
  gws := []
  sources := []
  dstates := []
  watermark := none
  shapeOk := fun _ => true
  sourceDigest := fun _ => 33
  active := some rpolicy
  policyAt := fun _ => some rpolicy
  providerOk := fun _ => true
  intentOk := fun _ _ => true
  journal := fun _ => none
  delivered := fun _ _ => false
  expiredAt := fun _ _ now => decide (5001000 ≤ now)
  cancelled := fun _ _ => true

def authz : Authz where
  direct := fun a =>
    if a = manager then [manageGateway]
    else if a = operator then [Token.Gateway.operate 900]
    else if a = observer then [checkGateway 900]
    else if a = journalMgr then [manageJournal]
    else if a = recorder then [recordJournal] else []
  roles := fun _ => []
  rolePerms := fun _ => none

def ledger : Ledger :=
  { emptyLedger with account := fun a =>
      a = manager || a = operator || a = observer || a = journalMgr || a = recorder }

def world0 : World State := ⟨ledger, authz, state0⟩

def blk (h ms : Nat) : Block := ⟨h, h - 1, ms⟩
def ctx (tx : Nat) : Ctx := ⟨some 0, true, tx, some 1⟩

def qual : Qual := ⟨900, 1, 77, 10, 5, 1000⟩

def policy : Policy := ⟨1, 2, qual, [(operator, 1)], [(observer, 2)], true, 1, 1000000000000, 300000⟩

theorem configure_succeeds :
    (Configure.exec (blk 10 4000000) (ctx 1) manager ⟨1, 900, 0, 0, 8000⟩ policy).succeeds world0
      = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::MutateSorafsStreamTokenGateway" / "Configure" := configure_succeeds

def world1 : World State :=
  adv (Configure.exec (blk 10 4000000) (ctx 1) manager ⟨1, 900, 0, 0, 8000⟩ policy) world0

def req : Req := ⟨1, 900, 1, 77, 8001⟩

/-- Validated at 5 000 000 ms; the signed quota allows two streams, ten requests a minute and
1 000 bytes a second, and the token lasts until second 10 000. -/
def request : Request :=
  ⟨1, 5, 10, some 3, some 4, 5000000, .accepted, some ⟨7, 2, 10, 1000, 100, 9000, 10000⟩⟩

theorem admit_succeeds :
    (Admit.exec (blk 12 5000500) (ctx 2) operator req request).succeeds world1 = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::MutateSorafsStreamTokenGateway" / "Admit" := admit_succeeds

def world2 : World State := adv (Admit.exec (blk 12 5000500) (ctx 2) operator req request) world1

/-- The admission record: sequence 1, lease 20001 until 5 001 000 ms, token until second 10 000. -/
def record : Record :=
  ⟨1, qual, 5, 1, 10, some 3, some 4, 5000000, .accepted, none, some 20001, some 5001000, some 10000⟩

theorem acknowledge_succeeds :
    (Acknowledge.exec (blk 14 5002000) (ctx 3) operator req record).succeeds world2 = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::MutateSorafsStreamTokenGateway" / "Acknowledge" :=
  acknowledge_succeeds

theorem release_succeeds :
    (ReleaseLease.exec (blk 14 5000800) (ctx 3) operator req record).succeeds world2 = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::MutateSorafsStreamTokenGateway" / "ReleaseLease" := release_succeeds

theorem expire_succeeds :
    (Expire.exec (blk 14 5002000) (ctx 3) operator req 10).succeeds world2 = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::MutateSorafsStreamTokenGateway" / "Expire" := expire_succeeds

theorem cancel_succeeds :
    (CancelDelivery.exec (blk 14 5000800) (ctx 3) journalMgr req record 4444 9).succeeds world2
      = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::MutateSorafsStreamTokenGateway" / "CancelReputationDelivery" :=
  cancel_succeeds

def chain : Chain :=
  ⟨fun _ => true, fun h => 2000 + h, fun h => 3000 + h, fun _ _ _ => 0, fun _ => true⟩

/-- The observer reads back the admission of sequence 1, still awaiting acknowledgement. -/
def check : CheckArgs :=
  ⟨observer, operator, 13, 2013, 3013, .admission 5001 record (.pending 0), true⟩

theorem check_succeeds :
    (Check.exec chain (blk 14 5000900) (ctx 3) observer req check).succeeds world2 = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::MutateSorafsStreamTokenGateway" / "Check" := check_succeeds

end Iroha.Isi.Witness.SorafsMarket.TokenGateway
