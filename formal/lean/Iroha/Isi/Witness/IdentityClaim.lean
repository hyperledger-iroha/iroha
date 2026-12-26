import Iroha.Core.Witness
import Iroha.Isi.Identity.Catalog

/-! Success witness of `ClaimIdentifier`. -/

namespace Iroha.Isi.Witness.IdentityClaim
open Iroha Iroha.Isi.Identity Iroha.Isi.Nexus

def emptyLedger : Ledger := ⟨fun _ => none, fun _ => none, fun _ => 0, fun _ => false⟩
def emptyAuthz : Authz := ⟨fun _ => [], fun _ => [], fun _ => none⟩

def alice : AccountId := ⟨1⟩
def bob : AccountId := ⟨2⟩

/-- An active production HKDF program owned by alice; its commitment 11 carries digests (1,2,3). -/
def prog : Program := ⟨5, alice, .hkdf, false, .hkdf, 11, .invalid, ⟨21, true⟩, ⟨22, true⟩, true, 0⟩

/-- An active non-phone policy over that program. -/
def pol : Policy := ⟨7, false, false, alice, false, 5, none, true, 0⟩

/-- Bob has the UAID 40 and no identifier yet. -/
def st : State :=
  { nowMs := 1000, network := 1, isTaira := false, phoneProgram := 99
    accounts := fun a => if a = bob then some ⟨some 40, []⟩ else none
    programs := [(5, prog)], policies := [(7, pol)], claims := [], opaqueUaids := [] }

def w : World State := ⟨emptyLedger, emptyAuthz, st⟩

/-- Every signature and opening verifies; the identifier hashes are `(o + 1000, o + 2000)`. -/
def C : Crypto :=
  ⟨fun c => if c = 11 then some (1, 2, 3) else none, fun p => p + 500,
   fun _ o => (o + 1000, o + 2000), fun _ _ => true, fun _ _ => true, fun _ _ => true⟩

/-- A receipt opened at 900 whose lease ends at 1100. -/
def receipt : Receipt :=
  ⟨1, 7, bob, 40, 1077, 2077,
   ⟨5, .hkdf, false, (1, 2, 3), 505, 9, 77, 77, 900, some 1100⟩,
   ⟨5, 9, 77, 2, 3, 77, 900, some 1100, 0⟩, none, true, 0⟩

/-- The policy owner claims identifier 1077 for bob. -/
theorem claim_succeeds : (ClaimId.exec C alice bob receipt).succeeds w = true := by decide +kernel
witness "identity::ClaimIdentifier" := claim_succeeds

/-- A BFV policy admitted on Taira cannot issue identifier claims there. -/
theorem claim_stays_production :
    let g := { prog with
      backend := .bfvAffine, commitmentBackend := .bfvAffine
      publicParameters := .affine true true true }
    let s := { st with isTaira := true }
    let r := { receipt with execution := { receipt.execution with backend := .bfvAffine } }
    g.validForChain s.isTaira = true ∧
    (ClaimId.exec C alice bob receipt).succeeds { w with fam := s } = true ∧
    (ClaimId.exec C alice bob r).succeeds { w with fam := { s with programs := [(5, g)] } } = false := by
  decide +kernel

/-- Even a positive signature oracle cannot admit a claim under a rejected resolver key. -/
theorem claim_requires_admitted_resolver :
    (ClaimId.exec C alice bob receipt).succeeds
      { w with fam := { st with programs := [(5, { prog with resolver := ⟨21, false⟩ })] } } = false := by
  decide +kernel

end Iroha.Isi.Witness.IdentityClaim
