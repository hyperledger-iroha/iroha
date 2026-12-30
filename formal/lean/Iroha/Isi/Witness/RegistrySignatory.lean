import Iroha.Isi.Witness.AccountRekeyBase
import Iroha.Isi.Witness.AccountRekeySort
import Iroha.Isi.Registry.SignatoryCatalog

/-! Success witnesses of the signatory and quorum edits. Each is submitted by the multisig account
itself, changes its identity and moves its 50 units of definition 10 to the new one.

* `AddSignatory`: carol, whose account is registered on the way, joins the 1-of-1 account of alice.
* `RemoveSignatory`: bob leaves the 2-of-2 account of alice and bob; the quorum drops to 1.
* `SetAccountQuorum`: the 1-of-2 account of alice and bob becomes a 2-of-2 account. -/

namespace Iroha.Isi.Witness.AccountRekey
open Iroha Iroha.Isi.Account Iroha.Isi.Account.Rekey Iroha.Isi.Registry

/-- No alias lineage is needed: the signer is the edited account. -/
def lineage : Controller.AuthorityState :=
  {(by fill_empty : Controller.AuthorityState) with height := 5}

def signatoryWorld (s : Native.Spec) : World Signatory.State :=
  ⟨ledgerOf [idOf s] (idOf s), msAuthz s, ⟨msState s, lineage⟩⟩

def ofAlice : Native.Spec := specOf [alice] 1
def oneOfTwo : Native.Spec := specOf [alice, bob] 1
def twoOfTwo : Native.Spec := specOf [alice, bob] 2

theorem add_signatory_succeeds :
    (AddSignatory.exec codec (idOf ofAlice) (idOf ofAlice) 3).succeeds (signatoryWorld ofAlice) = true := by
  unfold AddSignatory.exec Signatory.exec Signatory.prepared Signatory.edited Signatory.insert
    Signatory.controller Signatory.members Members.store Members.sync
  simp only [mergeSort_eq]
  decide +kernel

theorem remove_signatory_succeeds :
    (RemoveSignatory.exec codec (idOf twoOfTwo) (idOf twoOfTwo) 2).succeeds (signatoryWorld twoOfTwo)
      = true := by
  unfold RemoveSignatory.exec Signatory.exec Signatory.prepared Signatory.members Members.store
    Members.sync Native.read Native.derive
  simp only [mergeSort_eq]
  decide +kernel

theorem set_quorum_succeeds :
    (SetAccountQuorum.exec codec (idOf oneOfTwo) (idOf oneOfTwo) 2 (by decide)).succeeds
      (signatoryWorld oneOfTwo) = true := by
  unfold SetAccountQuorum.exec Signatory.exec Signatory.prepared Signatory.controller
    Signatory.members Members.store Members.sync Native.read Native.derive
  simp only [mergeSort_eq]
  decide +kernel

witness "iroha.instruction.v1::transparent::AddSignatory" := add_signatory_succeeds
witness "iroha.instruction.v1::transparent::RemoveSignatory" := remove_signatory_succeeds
witness "iroha.instruction.v1::transparent::SetAccountQuorum" := set_quorum_succeeds

end Iroha.Isi.Witness.AccountRekey
