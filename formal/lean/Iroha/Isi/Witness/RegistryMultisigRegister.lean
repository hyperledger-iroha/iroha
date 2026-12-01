import Iroha.Isi.Witness.AccountRekeyBase
import Iroha.Isi.Witness.AccountRekeySort
import Iroha.Isi.Registry.MultisigRegisterTakeover

/-! Success witnesses of multisig registration. Bob submits a 2-of-2 specification of alice and carol
with universal identity 6. Under the baseline it names the unregistered account 50, which is created
and rekeyed to the identity derived from the specification. Under the successor it names the derived
identity, which is created. Carol's account, the native record, the two postings and the multisig
and signatory roles are created in both. -/

namespace Iroha.Isi.Witness.AccountRekey
open Iroha Iroha.Isi.Account Iroha.Isi.Account.Rekey Iroha.Isi.Registry

def registerArgs : MultisigRegister.Args := ⟨⟨50⟩, none, specOf [alice, carol] 2, some 6⟩

def creation : AccountCreation.State :=
  {(by fill_empty : AccountCreation.State) with
    beforePolicy := some [1], controller := fun _ => [some 1]}

def registerWorld : World MultisigRegister.State :=
  ⟨ledgerOf [] alice, noAuthz,
   ⟨{base with dir := {base.dir with accounts := (ledgerOf [] alice).account}}, creation, false⟩⟩

theorem multisig_register_succeeds :
    (MultisigRegister.exec codec bob registerArgs).succeeds registerWorld = true := by
  unfold MultisigRegister.exec MultisigRegister.anchored MultisigRegister.fresh MultisigRegister.derived
    MultisigRegister.members Signatory.controller Members.store Members.sync
  simp only [mergeSort_eq]
  decide +kernel

/-- The world whose root selects the successor. -/
def successorWorld : World MultisigRegister.State :=
  {registerWorld with fam := {registerWorld.fam with derived := true}}

/-- The registration of the identity the specification derives. -/
def derivedArgs : MultisigRegister.Args := {registerArgs with account := idOf registerArgs.spec}

theorem derived_register_succeeds :
    (MultisigRegister.exec codec bob derivedArgs).succeeds successorWorld = true := by
  unfold MultisigRegister.exec MultisigRegister.anchored MultisigRegister.fresh MultisigRegister.derived
    MultisigRegister.members Signatory.controller Members.store Members.sync
  simp only [mergeSort_eq]
  decide +kernel

/-- The baseline registration above is refused by the successor. -/
theorem foreign_register_refused :
    (MultisigRegister.exec codec bob registerArgs).succeeds successorWorld = false := by
  unfold MultisigRegister.exec MultisigRegister.anchored MultisigRegister.fresh MultisigRegister.derived
    MultisigRegister.members Signatory.controller Members.store Members.sync
  simp only [mergeSort_eq]
  decide +kernel

witness "iroha.custom" / "Register" := multisig_register_succeeds

end Iroha.Isi.Witness.AccountRekey
