import Iroha.Core.Witness
import Iroha.Isi.Nexus.EndorsementCatalog

/-! Success witnesses of the domain committee, endorsement policy and endorsement instructions. -/

namespace Iroha.Isi.Witness.NexusEndorsement
open Iroha Iroha.Isi.Nexus Iroha.Isi.Nexus.Endorsement

def emptyLedger : Ledger := ⟨fun _ => none, fun _ => none, fun _ => 0, fun _ => false⟩

def alice : AccountId := ⟨1⟩

/-- Alice may manage consensus keys. -/
def authz : Authz := ⟨fun a => if a = alice then [manageKeys] else [], fun _ => [], fun _ => none⟩

/-- Every public key `k` has the live endorsement key record `k`; domain 1 exists. -/
def st : State :=
  { height := 100, overlap := 5, grace := 5, defaultQuorum := 0, defaultKeys := []
    dataspaces := [], domains := fun d => d = 1, keysByPk := fun k => [k]
    keys := fun k => some ⟨true, false, 0, none, 1000 + k⟩
    committees := [], policies := [], records := [], byDomain := [] }

def w : World State := ⟨emptyLedger, authz, st⟩

/-- Three members, two of whom must sign. -/
def committee : Committee := ⟨1, [10, 11, 12], 2, 0⟩

theorem register_succeeds : (Register.exec alice committee).succeeds w = true := by decide +kernel
witness "nexus::RegisterDomainCommittee" := register_succeeds

/-- The committee exists. -/
def w1 : World State := ⟨emptyLedger, authz, { st with committees := [(1, committee)] }⟩

theorem setPolicy_succeeds : (SetPolicy.exec alice 1 ⟨1, 50, true⟩).succeeds w1 = true := by
  decide +kernel
witness "nexus::SetDomainEndorsementPolicy" := setPolicy_succeeds

/-- A required policy for domain 1. -/
def w2 : World State :=
  ⟨emptyLedger, authz, { st with committees := [(1, committee)], policies := [(1, ⟨1, 50, true⟩)] }⟩

def C : Crypto := ⟨fun d => d, fun _ => 777, fun _ _ _ => true⟩

/-- An endorsement issued at 90 for domain 1, signed by committee members 10 and 11. -/
def endorsement : Endorsement :=
  ⟨⟨1, 1, 1, 1, 90, 200, none, none, none, 0⟩, [(10, 1), (11, 2)]⟩

theorem submit_succeeds : (Submit.exec C alice endorsement).succeeds w2 = true := by decide +kernel
witness "nexus::SubmitDomainEndorsement" := submit_succeeds

end Iroha.Isi.Witness.NexusEndorsement
