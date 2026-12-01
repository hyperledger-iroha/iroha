import Iroha.Core.Witness
import Iroha.Isi.Account.SigningKey

/-! Success witnesses of signing-key installation and revocation. Alice owns the account; the key
is the (non-account) identity 50. Revocation removes the key of her generation-1 record. -/

namespace Iroha.Isi.Witness.Account
open Iroha Iroha.Isi.Account.SigningKey

def alice : AccountId := ⟨1⟩
def emptyAuthz : Authz := ⟨fun _ => [], fun _ => [], fun _ => none⟩
def ledger1 : Ledger := ⟨fun _ => none, fun _ => none, fun _ => 0, fun a => a = alice⟩

def freshKeys : Iroha.Isi.Account.SigningKey.State := ⟨fun _ => none, fun _ => none, fun _ => []⟩

def installWorld : World Iroha.Isi.Account.SigningKey.State := ⟨ledger1, emptyAuthz, freshKeys⟩

theorem signing_key_install_succeeds :
    (Install.exec alice alice ⟨50⟩).succeeds installWorld = true := by decide +kernel

/-- Alice's generation-1 record holds key 50, whose reservation is active. -/
def revokeWorld : World Iroha.Isi.Account.SigningKey.State :=
  ⟨ledger1, emptyAuthz,
    ⟨fun a => if a = alice then some ⟨1, some ⟨50⟩⟩ else none,
     fun k => if k = ⟨50⟩ then some ⟨alice, 1, true⟩ else none, fun _ => []⟩⟩

theorem signing_key_revoke_succeeds : (Revoke.exec alice alice).succeeds revokeWorld = true := by
  decide +kernel

witness "iroha.account.signing_key.set.v1" / "Some" := signing_key_install_succeeds
witness "iroha.account.signing_key.set.v1" / "None" := signing_key_revoke_succeeds

end Iroha.Isi.Witness.Account
