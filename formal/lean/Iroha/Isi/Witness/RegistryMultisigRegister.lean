import Iroha.Isi.Witness.AccountRekeyBase
import Iroha.Isi.Witness.AccountRekeySort
import Iroha.Isi.Registry.MultisigRegisterTakeover

/-! Success witness of multisig registration. Bob submits a 2-of-2 specification of alice and carol
for the unregistered account 50 with universal identity 6. Account 50 is created and rekeyed to the
identity derived from the specification; carol's account, the native record, the two postings and
the multisig and signatory roles are created. -/

namespace Iroha.Isi.Witness.AccountRekey
open Iroha Iroha.Isi.Account Iroha.Isi.Account.Rekey Iroha.Isi.Registry

def registerArgs : MultisigRegister.Args := ⟨⟨50⟩, none, specOf [alice, carol] 2, some 6⟩

def creation : AccountCreation.State :=
  {(by fill_empty : AccountCreation.State) with
    beforePolicy := some [1], controller := fun _ => [some 1]}

def registerWorld : World MultisigRegister.State :=
  ⟨ledgerOf [] alice, noAuthz,
   ⟨{base with dir := {base.dir with accounts := (ledgerOf [] alice).account}}, creation⟩⟩

theorem multisig_register_succeeds :
    (MultisigRegister.exec codec bob registerArgs).succeeds registerWorld = true := by
  unfold MultisigRegister.exec MultisigRegister.fresh MultisigRegister.derived MultisigRegister.members
    Signatory.controller Members.store Members.sync
  simp only [mergeSort_eq]
  decide +kernel

witness "iroha.custom" / "Register" := multisig_register_succeeds

end Iroha.Isi.Witness.AccountRekey
