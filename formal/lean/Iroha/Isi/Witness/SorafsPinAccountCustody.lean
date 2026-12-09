import Iroha.Isi.Witness.SorafsPinCustodyBase

/-! Success witnesses of the final-promotion account custody instructions. The worlds are produced
by running the instructions in order: configure at block 10, enroll at block 12, check at block 13,
revoke at block 14. -/

namespace Iroha.Isi.Witness.SorafsPin.AccountCustody
open Iroha Iroha.Isi.SorafsPin Iroha.Isi.SorafsPin.Control Iroha.Isi.Witness.SorafsPin.Custody

def aenv : Env := env 50
def admin : AccountId := ⟨1⟩
def observer : AccountId := ⟨2⟩
/-- The account whose key the custody governs. -/
def operator : AccountId := ⟨31⟩

def pol : Policy := policy 51 31

def authz : Authz where
  direct := fun a =>
    if a = admin then [accountManage deployment]
    else if a = observer then [accountCheck deployment]
    else if a = operator then [operate deployment] else []
  roles := fun _ => []
  rolePerms := fun _ => none

def world0 : World Control.State := ⟨emptyLedger, authz, ⟨ctxAt 10 5000, emptyJournal⟩⟩

def retime (h now : Nat) (w : World Control.State) : World Control.State :=
  { w with fam := { w.fam with ctx := ctxAt h now } }

theorem configure_succeeds :
    (Account.configure aenv pol admin ⟨deployment, 0, 0, 5001⟩).succeeds world0 = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::MutateSorafsFinalPromotionAccountCustody" / "Configure" :=
  configure_succeeds

def world1 : World Control.State :=
  retime 12 6000 (adv (Account.configure aenv pol admin ⟨deployment, 0, 0, 5001⟩) world0)

/-- The attested record is anchored at committed block 11, after control row 1. -/
def enr : Enrollment := enrollment pol 1 11 6000 777

theorem enroll_succeeds :
    (Account.enroll aenv enr admin ⟨deployment, 1, 101, 6001⟩).succeeds world1 = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::MutateSorafsFinalPromotionAccountCustody" / "Enroll" :=
  enroll_succeeds

def world2 : World Control.State :=
  adv (Account.enroll aenv enr admin ⟨deployment, 1, 101, 6001⟩) world1

/-- The enrolled custody is live; the observer checks it for the operator account. -/
def chk : Check := ⟨1, 1, 5, 1005, 3, operator⟩

theorem check_succeeds :
    (Account.check aenv observer ⟨deployment, 2, 102, 0⟩ chk).succeeds (retime 13 7000 world2) = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::MutateSorafsFinalPromotionAccountCustody" / "Check" :=
  check_succeeds

theorem revoke_succeeds :
    (Account.revoke aenv true false admin ⟨deployment, 2, 102, 7001⟩).succeeds
      (retime 14 8000 world2) = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::MutateSorafsFinalPromotionAccountCustody" / "Revoke" :=
  revoke_succeeds

end Iroha.Isi.Witness.SorafsPin.AccountCustody
