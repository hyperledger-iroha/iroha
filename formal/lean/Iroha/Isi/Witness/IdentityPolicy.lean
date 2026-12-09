import Iroha.Core.Witness
import Iroha.Isi.Identity.Catalog

/-! Success witnesses of the RAM-LFE program and identifier policy instructions and
of the revocation of a claimed identifier. -/

namespace Iroha.Isi.Witness.IdentityPolicy
open Iroha Iroha.Isi.Identity Iroha.Isi.Nexus

def emptyLedger : Ledger := ⟨fun _ => none, fun _ => none, fun _ => 0, fun _ => false⟩
def emptyAuthz : Authz := ⟨fun _ => [], fun _ => [], fun _ => none⟩

def alice : AccountId := ⟨1⟩
def bob : AccountId := ⟨2⟩

/-- A production HKDF program owned by alice. -/
def prog : Program :=
  ⟨5, alice, .hkdf, false, .hkdf, 11, 21, 22, false, 0⟩

/-- An ordinary (non-phone) active-able policy over program 5. -/
def pol : Policy := ⟨7, false, false, alice, false, 5, none, false, 0⟩

def mk (f : State) : World State := ⟨emptyLedger, emptyAuthz, f⟩

def st : State :=
  { nowMs := 1000, network := 1, phoneProgram := 99
    accounts := fun a => if a = bob then some ⟨some 40, [300]⟩ else none
    programs := [(5, prog)], policies := [(7, pol)]
    claims := [(300, ⟨7, 300, 1, none, 40, bob, 900, some 1100⟩)]
    opaqueUaids := [(300, 40)] }

/-- Registering a new program. -/
theorem registerProgram_succeeds :
    (RegisterProgram.exec alice { prog with id := 6 }).succeeds (mk st) = true := by decide +kernel
witness "identity::RegisterRamLfeProgramPolicy" := registerProgram_succeeds

/-- Activating the inactive program 5. -/
theorem activateProgram_succeeds : (ActivateProgram.exec alice 5).succeeds (mk st) = true := by
  decide +kernel
witness "identity::ActivateRamLfeProgramPolicy" := activateProgram_succeeds

/-- Deactivating an active program. -/
theorem deactivateProgram_succeeds :
    (DeactivateProgram.exec alice 5).succeeds
      (mk { st with programs := [(5, { prog with active := true })] }) = true := by decide +kernel
witness "identity::DeactivateRamLfeProgramPolicy" := deactivateProgram_succeeds

/-- Registering a new non-phone policy. -/
theorem registerPolicy_succeeds :
    (RegisterPolicy.exec alice { pol with id := 8 }).succeeds (mk st) = true := by decide +kernel
witness "identity::RegisterIdentifierPolicy" := registerPolicy_succeeds

/-- Activating the inactive policy 7. -/
theorem activatePolicy_succeeds : (ActivatePolicy.exec alice 7).succeeds (mk st) = true := by
  decide +kernel
witness "identity::ActivateIdentifierPolicy" := activatePolicy_succeeds

/-- The policy owner revokes bob's claim of identifier 300. -/
theorem revoke_succeeds : (Revoke.exec alice 7 300).succeeds (mk st) = true := by decide +kernel
witness "identity::RevokeIdentifier" := revoke_succeeds

end Iroha.Isi.Witness.IdentityPolicy
