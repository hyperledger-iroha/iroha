import Iroha.Isi.Witness.AssetNumBase

/-! Success witnesses of the FI registry instructions. Alice owns the global definition 10 and is
a member of policy 7 (revision 1) through her binding. The owner enrols bob as FI, bob attests
alice's wallet, alice links her wallet to that FI under the attestation. -/

namespace Iroha.Isi.Witness.Asset
open Iroha Iroha.Isi.Asset Iroha.Isi.Asset.Fi

def fiBase : Fi.State :=
  {fi0.toState with
    fiSize := fun _ => some 8, attSize := fun _ => some 8, linkSize := fun _ => some 8,
    anchorSize := fun _ => some 8}

def fiElig : Eligibility := ⟨def1, bob, 1, true⟩
def fiAtt : Attestation := ⟨def1, alice, bob, 5, 1, true⟩
def fiLink : Link := ⟨⟨def1, alice, bob, 5, 1, true⟩, 1, 1, none, false, false⟩
def fiPolicy : Fi.Policy := ⟨def1, 7, 1, [alice], none, false, none, none⟩

def fiWorld : World Fi.State := ⟨ledger0, emptyAuthz, fiBase⟩

theorem fi_set_succeeds : (setFi alice fiElig).succeeds fiWorld = true := by decide +kernel

/-- Bob is an enabled FI and the slash sink of definition 10. He can be disabled only while enrollment
does not govern the asset; a malformed enrollment row refuses as well. -/
theorem fi_custody_stays :
    let set := fun (on : Bool) (e : Row Enrollment) => (setFi alice ⟨def1, bob, 2, on⟩).succeeds
      {fiWorld with fam := {fiBase with
        fi := fun k => if k = (def1, bob) then some ⟨8, some fiElig⟩ else none
        enrollment := fun _ => e, staking := ⟨some ⟨def1, alice, bob⟩, none, []⟩}}
    set false (some ⟨8, some ⟨def1, 5⟩⟩) = false ∧ set true (some ⟨8, some ⟨def1, 5⟩⟩) = true ∧
    set false none = true ∧ set false (some ⟨8, none⟩) = false := by decide +kernel

/-- Bob's eligibility row exists, so he can attest. -/
def attWorld : World Fi.State :=
  {fiWorld with fam := {fiBase with fi := fun k => if k = (def1, bob) then some ⟨8, some fiElig⟩ else none}}

theorem fi_attestation_succeeds : (setAtt bob fiAtt).succeeds attWorld = true := by decide +kernel

/-- Eligibility, attestation, binding and policy rows of the link. -/
def linkWorld : World Fi.State :=
  {fiWorld with fam := {fiBase with
    fi := fun k => if k = (def1, bob) then some ⟨8, some fiElig⟩ else none,
    att := fun k => if k = fiAtt.key then some ⟨8, some fiAtt⟩ else none,
    binding := fun k => if k = (def1, alice) then some ⟨8, some ⟨def1, alice, 7⟩⟩ else none,
    policy := fun k => if k = (def1, 7) then some ⟨8, some fiPolicy⟩ else none}}

theorem fi_link_succeeds : (setLink alice fiLink 1).succeeds linkWorld = true := by decide +kernel

witness "iroha.asset.fi.set.v1" := fi_set_succeeds
witness "iroha.asset.fi.link.attestation.set.v1" := fi_attestation_succeeds
witness "iroha.asset.fi.link.set.v1" := fi_link_succeeds

end Iroha.Isi.Witness.Asset
