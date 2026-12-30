import Iroha.Isi.Witness.SorafsMarketTokenCustody
import Iroha.Isi.SorafsMarket.Token.AuthorityCheck

/-! Success witnesses of the stream-token operation authority: on top of the enrolled custody of
`SorafsMarketTokenCustody`, the provider's operator reserves a signing request (block 14), completes
it (block 16) or lets it expire (block 16, after the reservation ended), and an observer checks the
live reservation (block 20). -/

namespace Iroha.Isi.Witness.SorafsMarket.TokenAuthority
open Iroha Iroha.Isi.SorafsMarket Iroha.Isi.SorafsMarket.Token.Authority
open Iroha.Isi.Witness.SorafsPin.Custody (adv emptyLedger)

def operator : AccountId := Iroha.Isi.Witness.SorafsMarket.TokenCustody.owner
def observer : AccountId := ⟨2⟩

def op : Opaque where
  intent := fun _ => true
  digest := fun r => 500 + r.revision
  from_ := fun _ => 0
  until_ := fun _ => 1000000000000
  binding := fun _ => 555
  keyAccount := fun n => ⟨n⟩
  reservation := fun _ _ _ _ _ _ => 4000
  committed := fun _ => true
  context := fun h => 3000 + h

/-- The custody is enrolled and unrevoked (the custody world before its revocation). -/
def state0 : State where
  op := op
  network := 1
  custody := Iroha.Isi.Witness.SorafsMarket.TokenCustody.world2.fam
  heads := []
  recs := []
  admissions := []
  slots := []

def authz : Authz where
  direct := fun a =>
    if a = operator then [operate 5, Iroha.Isi.SorafsMarket.Token.Custody.manage 5] else if a = observer then [check_ 5] else []
  roles := fun _ => []
  rolePerms := fun _ => none

def ledger : Ledger := { emptyLedger with account := fun a => a = operator || a = observer }

def world0 : World State := ⟨ledger, authz, state0⟩

def blk (h ms : Nat) : Block := ⟨h, h - 1, ms⟩

/-- The custody control is revision 2 (digest 1002). -/
def req : Req := ⟨1, 5, 2, 1002, 9000⟩

/-- A directly signed instruction (transaction `tx`) at entry 1, index 0. -/
def ctx (tx : Nat) : Ctx := ⟨some 0, true, tx, some 1⟩

/-- Issued at 1 000 ms, valid for a day; the custody record digest is the enrollment digest 3000
and the control digest 1002. -/
def reviewed : Reviewed := ⟨7, 555, 3000, 1002, 1000, 86400000, ⟨0, 0⟩⟩

theorem reserve_succeeds :
    (Reserve.exec (blk 14 8000) (ctx 100) operator req reviewed).succeeds world0 = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::MutateSorafsStreamTokenAuthority" / "Reserve" := reserve_succeeds

def world1 : World State := adv (Reserve.exec (blk 14 8000) (ctx 100) operator req reviewed) world0

/-- The reservation lasts one minute after block 14. -/
def reservation : Reservation := ⟨4000, 1, 68000⟩

def completion : Completion := ⟨reviewed, reservation, ⟨1, 77⟩, 5, 6⟩

theorem complete_succeeds :
    (Complete.exec (blk 16 9000) (ctx 101) operator req completion).succeeds world1 = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::MutateSorafsStreamTokenAuthority" / "Complete" := complete_succeeds

theorem expire_succeeds :
    (Expire.exec (blk 16 70000) (ctx 102) operator req ⟨7, reservation⟩).succeeds world1 = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::MutateSorafsStreamTokenAuthority" / "Expire" := expire_succeeds

def row : Row :=
  ⟨5, 2, 1002, reviewed, reservation, .reserved, ⟨14, 100, 1, 0, 8000, operator⟩, none⟩

def check : CheckArgs := ⟨observer, operator, 1, 15, 2015, 3015, reviewed, .reserved row⟩

theorem check_succeeds :
    (Check.exec (blk 20 10000) (ctx 103) observer req check).succeeds world1 = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::MutateSorafsStreamTokenAuthority" / "Check" := check_succeeds

end Iroha.Isi.Witness.SorafsMarket.TokenAuthority
