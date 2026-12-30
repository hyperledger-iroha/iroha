import Iroha.Isi.Witness.SorafsPinAccountCustody

/-! Success witnesses of `MutateSorafsFinalPromotionAuthority`: receipt-custody configure (block 10),
enroll (block 12), then, with the operator's account custody already enrolled by the account custody
witnesses, reserve and check (blocks 14 and 15), complete (block 16), expire (block 16, after the
reservation ended) and revoke (block 14). Worlds are reached by running the instructions. -/

namespace Iroha.Isi.Witness.SorafsPin.Promotion
open Iroha Iroha.Isi.SorafsPin Iroha.Isi.SorafsPin.Promotion Iroha.Isi.Witness.SorafsPin.Custody
open Iroha.Isi.SorafsPin.Control (Env Row Policy Enrollment Journal Exec)

def penv : OpEnv := ⟨env 60, env 50, fun o => 500 + o.rev, fun _ _ _ _ _ _ => 4000⟩

def admin : AccountId := ⟨1⟩
def observer : AccountId := ⟨2⟩
def operator : AccountId := ⟨31⟩

def authz : Authz where
  direct := fun a =>
    if a = admin then [managePerm deployment]
    else if a = observer then [checkPerm deployment]
    else if a = operator then [Control.operate deployment] else []
  roles := fun _ => []
  rolePerms := fun _ => none

def world0 : World State :=
  ⟨emptyLedger, authz, ⟨ctxAt 10 5000, emptyJournal, Witness.SorafsPin.AccountCustody.world2.fam.account,
    fun _ => {}, fun _ _ => none, fun _ _ => none, fun _ => {}, none, fun _ => true⟩⟩

def retime (h now : Nat) (w : World State) : World State :=
  { w with fam := { w.fam with ctx := ctxAt h now } }

def rpol : Policy := policy 61 41

theorem configure_succeeds :
    (configure penv rpol admin ⟨deployment, 0, 0, 5001⟩).succeeds world0 = true := by decide +kernel

witness "iroha.instruction.v1::sorafs::MutateSorafsFinalPromotionAuthority" / "Configure" :=
  configure_succeeds

def world1 : World State :=
  retime 12 6000 (adv (configure penv rpol admin ⟨deployment, 0, 0, 5001⟩) world0)

def enr : Enrollment := enrollment rpol 1 11 6000 888

theorem enroll_succeeds :
    (enroll penv enr admin ⟨deployment, 1, 101, 6001⟩).succeeds world1 = true := by decide +kernel

witness "iroha.instruction.v1::sorafs::MutateSorafsFinalPromotionAuthority" / "Enroll" :=
  enroll_succeeds

def world2 : World State := adv (enroll penv enr admin ⟨deployment, 1, 101, 6001⟩) world1

theorem revoke_succeeds :
    (revoke penv true false admin ⟨deployment, 2, 102, 7001⟩).succeeds (retime 14 8000 world2) = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::MutateSorafsFinalPromotionAuthority" / "Revoke" :=
  revoke_succeeds

/-! ## Operations -/

def intent : Intent := ⟨77, true, true, ⟨0, 0⟩, 9001⟩
def custody : CustodyRef := ⟨888, 102⟩
def source1 : Origin := ⟨1, 0⟩
def req1 : Control.Request := ⟨deployment, 2, 102, 9001⟩

/-- The signed entry that carries the operator's direct instruction. -/
def at14 : World State :=
  { retime 14 8000 world2 with fam := { (retime 14 8000 world2).fam with origin := some source1 } }

theorem reserve_succeeds : (reserveExec penv ⟨intent, custody⟩ operator req1).succeeds at14 = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::MutateSorafsFinalPromotionAuthority" / "Reserve" :=
  reserve_succeeds

def reserved : World State := adv (reserveExec penv ⟨intent, custody⟩ operator req1) at14

/-- The reservation as the model records it: expires one minute after block 14. -/
def reservation : Reservation := ⟨4000, 1, 68000⟩

def row : Op :=
  ⟨deployment, 1, 0, 9001, ⟨14, 0, 8000, operator⟩, some source1, intent, custody, reservation,
    ⟨14, 0, 8000, operator⟩, source1, .reserved⟩

def chk : Check :=
  ⟨1, 1, 5, 1005, operator, 77, custody, 9001, true, .reserved row⟩

theorem check_succeeds :
    (Check.exec penv chk observer ⟨deployment, 2, 102, 0⟩).succeeds (retime 15 8500 reserved) = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::MutateSorafsFinalPromotionAuthority" / "Check" :=
  check_succeeds

def done : CompleteReq := ⟨intent, custody, reservation, ⟨⟨1, 5⟩, 6, 7⟩⟩

def at16 : World State :=
  { retime 16 9000 reserved with fam := { (retime 16 9000 reserved).fam with origin := some ⟨2, 0⟩ } }

theorem complete_succeeds :
    (completeExec penv done operator ⟨deployment, 2, 102, 9002⟩).succeeds at16 = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::MutateSorafsFinalPromotionAuthority" / "Complete" :=
  complete_succeeds

theorem expire_succeeds :
    (expireExec penv 77 reservation operator ⟨deployment, 2, 102, 9003⟩).succeeds
      (retime 16 70000 reserved) = true := by decide +kernel

witness "iroha.instruction.v1::sorafs::MutateSorafsFinalPromotionAuthority" / "Expire" :=
  expire_succeeds

end Iroha.Isi.Witness.SorafsPin.Promotion
