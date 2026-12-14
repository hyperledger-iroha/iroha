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
  ⟨5, alice, .hkdf, false, .hkdf, 11, ⟨21, true⟩, ⟨22, true⟩, false, 0⟩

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

/-- An inadmissible key in either role prevents registration or activation. -/
theorem program_refuses_other_suites :
    (RegisterProgram.exec alice { prog with id := 6, resolver := ⟨21, false⟩ }).succeeds (mk st) = false ∧
    (ActivateProgram.exec alice 5).succeeds
      (mk { st with programs := [(5, { prog with opener := ⟨22, false⟩ })] }) = false := by
  decide +kernel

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

def phone (admitted : Bool) : Policy :=
  ⟨8, true, true, alice, true, 5, some ⟨23, admitted⟩, false, 0⟩

/-- Revalidate even an independent phone authority before activating a stored policy. -/
theorem phone_accepts_only_admitted_attestor :
    let s := { st with phoneProgram := 5 }
    (RegisterPolicy.exec alice (phone true)).succeeds (mk s) = true ∧
    (RegisterPolicy.exec alice (phone false)).succeeds (mk s) = false ∧
    (ActivatePolicy.exec alice 8).succeeds (mk { s with policies := [(8, phone true)] }) = true ∧
    (ActivatePolicy.exec alice 8).succeeds (mk { s with policies := [(8, phone false)] }) = false := by
  decide +kernel

/-- The policy owner revokes bob's claim of identifier 300. -/
theorem revoke_succeeds : (Revoke.exec alice 7 300).succeeds (mk st) = true := by decide +kernel
witness "identity::RevokeIdentifier" := revoke_succeeds

end Iroha.Isi.Witness.IdentityPolicy
