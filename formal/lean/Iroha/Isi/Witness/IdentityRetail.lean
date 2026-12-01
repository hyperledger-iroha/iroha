import Iroha.Core.Witness
import Iroha.Isi.Identity.Retail

/-! Success witness of the retail identity binding. -/

namespace Iroha.Isi.Witness.IdentityRetail
open Iroha Iroha.Isi.Identity.Retail Iroha.Isi.Nexus

def emptyAuthz : Authz := ⟨fun _ => [], fun _ => [], fun _ => none⟩

def issuer : AccountId := ⟨1⟩
def holder : AccountId := ⟨2⟩
def asset : AssetDefId := ⟨3⟩

def pol : Policy := ⟨asset, 4, 1, 10 ^ 30, [], issuer, 77, ⟨8⟩, ⟨9⟩⟩

/-- The activation row binds the digest `C.digest = 123`. -/
def C : Crypto := ⟨fun _ => 123, fun _ _ => true⟩

def act : Activation := ⟨asset, 4, 123, 86400000, 2 * 86400000⟩

def st : State :=
  { lane := some 4, worldLane := some 4
    policies := fun d ds => if d = asset ∧ ds = 4 then some pol else none
    activations := fun d => if d = asset then some act else none
    identities := [] }

def w : World State :=
  ⟨⟨fun _ => none, fun _ => none, fun _ => 0, fun a => a = holder⟩, emptyAuthz, st⟩

def att : Attestation := ⟨true, asset, 4, 1, holder, 5, 6, 0⟩

/-- The pinned issuer binds the identity of an existing holder account. -/
theorem bind_succeeds : (Bind.exec C issuer att).succeeds w = true := by decide +kernel
witness "iroha.asset.retail_day.identity.bind.v1" := bind_succeeds

end Iroha.Isi.Witness.IdentityRetail
