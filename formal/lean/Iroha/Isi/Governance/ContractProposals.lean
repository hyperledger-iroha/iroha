import Iroha.Isi.Governance.Proposals

/-! Contract and data-trigger proposals, and the direct owner's Parliament delegation. -/

namespace Iroha.Isi.Governance.Proposal
variable {R : Type}

/-- `checked_contract_lifecycle`. -/
def contractChecks (w : World (State R)) (address revision : Nat) : List (Bool × Err) :=
  let c := w.fam.contracts address
  [(c.isSome, .notFound), (c.all Contract.valid, .malformed),
   (c.all (fun c => w.ledger.account c.subject), .notFound),
   (c.all (fun c => c.active == w.fam.instances address), .policy),
   (c.all (fun c => c.revision == revision), .policy)]

/-- A theorem of every proposal handler built with `propose`. -/
theorem propose_extends {c : Codec} {checks a k same} {w w' : World (State R)}
    (h : (propose c checks a k same id).run w = .ok ((), w')) : Extends w.fam w'.fam := by
  obtain ⟨_, rfl⟩ := (propose_ok ..).1 h
  exact submitted_extends ..

/-- After a success the exact content is retained under its fingerprint, still `Proposed`. -/
theorem propose_retained {c : Codec} {checks a k same pre} {w w' : World (State R)}
    (h : (propose c checks a k same pre).run w = .ok ((), w')) :
    ∃ r, w'.fam.proposals (c.fingerprint (k w.fam)) = some r ∧ r.status = .proposed ∧
      (∀ o, r.kind.operator = some o → o = r.proposer) := by
  obtain ⟨⟨_, hc⟩, rfl⟩ := (propose_ok ..).1 h
  cases hp : (pre w.fam).proposals (c.fingerprint (k w.fam)) with
  | some r =>
    simp only [submitChecks, hp] at hc
    have hb := hc (certificateOnly c (pre w.fam) (c.fingerprint (k w.fam)) r, .policy) (by simp)
    simp only [certificateOnly, Bool.and_eq_true, Option.all_eq_true, beq_iff_eq] at hb
    refine ⟨r, ?_, hb.1.1.1.1.2, hb.1.2⟩
    simp only [submitted, hp, Option.isSome_some, if_true]
  | none =>
    simp only [submitChecks, hp] at hc
    have hb := hc _ (List.mem_singleton.2 rfl)
    simp only [certificateOnly, Bool.and_eq_true, Option.all_eq_true, beq_iff_eq] at hb
    refine ⟨_, ?_, hb.1.1.1.1.2, hb.1.2⟩
    simp only [submitted, hp, Option.isSome_none, Bool.false_eq_true, if_false, stored, put_same]

namespace ProposeDeployContract

structure Input where
  address : Nat
  code : Nat
  abi : Nat
  version : Nat
  provenance : Nat
  /-- The provenance signature decodes (or none is given). -/
  signatureOk : Bool

def permission (address : Nat) : Perm := ⟨"CanProposeContractDeployment", [address]⟩

def checks (a : AccountId) (i : Input) (w : World (State R)) : List (Bool × Err) :=
  [(w.authz.holds a (permission i.address), .unauthorized), (i.version == 1, .malformed),
   (i.signatureOk, .malformed), (w.fam.abiKnown i.abi, .policy)]

def kind (a : AccountId) (i : Input) : Kind :=
  .deploy a i.address i.code i.abi i.version i.provenance

def exec (c : Codec) (a : AccountId) (i : Input) : Prog (State R) Unit :=
  propose c (checks a i) a (fun _ => kind a i) (fun _ r => r.kind == kind a i) id

theorem ok_iff (c : Codec) (a : AccountId) (i : Input) (w w' : World (State R)) :
    (exec c a i).run w = .ok ((), w') ↔
      ((∀ g ∈ checks a i w, g.1 = true) ∧
        ∀ g ∈ submitChecks c a (kind a i) (fun r => r.kind == kind a i) w.fam, g.1 = true) ∧
      w' = { w with fam := submitted c a (kind a i) w.fam } := propose_ok ..

theorem within (c : Codec) (a : AccountId) (i : Input) :
    (exec c a i : Prog (State R) Unit).Within Effects.tables := propose_within _ _ _ _ _ _

theorem authority {c : Codec} {a i} {w w' : World (State R)}
    (h : (exec c a i).run w = .ok ((), w')) : w.authz.holds a (permission i.address) = true :=
  ((ok_iff ..).1 h).1.1 (w.authz.holds a (permission i.address), .unauthorized) (by simp [checks])

theorem once {c : Codec} {a i} {w w' : World (State R)} (h : (exec c a i).run w = .ok ((), w')) :
    Extends w.fam w'.fam := propose_extends h

isi "iroha.instruction.v1::governance::ProposeDeployContract" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for gov::ProposeDeployContract", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn validate_governance_deploy_contract_input(", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_certificate_only_proposal_status_v1(", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn standalone_governance_state_contains_proposal_id_v1(",
    "crates/iroha_core/src/state.rs::pub(crate) fn storage_invariant_error("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  invariant := [once]

end ProposeDeployContract

namespace ProposeContractLifecycleGovernance

structure Input where
  operator : AccountId
  address : Nat
  revision : Nat
  action : Lifecycle

def ownerOrParliament (s : State R) (a : AccountId) (c : Contract) : Bool :=
  c.owner == .account a || ((c.owner == .parliament || c.delegated) && bondedCitizen s a)

def actionChecks (a : AccountId) (i : Input) (w : World (State R)) (c : Contract) :
    List (Bool × Err) :=
  let s := w.fam
  match i.action with
  | .activate v abi _ => [(v == 1, .malformed), (s.abiKnown abi, .policy),
      (ownerOrParliament s a c, .unauthorized)]
  | .deactivate code _ => [(s.instances i.address == some code, .policy),
      (ownerOrParliament s a c, .unauthorized)]
  | .offer n => [(c.owner == .parliament && bondedCitizen s a, .unauthorized),
      (w.ledger.account n, .notFound)]
  | .cancelOffer => [(c.owner == .parliament && bondedCitizen s a, .unauthorized)]
  | .accept => [(c.pending == some .parliament && bondedCitizen s a, .unauthorized)]
  | .retrospective p t inc f => [(bondedCitizen s a, .unauthorized), (f != 0, .malformed),
      (c.hold.isSome, .notFound),
      (c.hold.all (fun h => h.proposal == p && h.attempt == t && h.incident == inc), .policy),
      (c.hold.all (fun h => decide (h.expires ≤ s.height)), .policy)]

def checks (a : AccountId) (i : Input) (w : World (State R)) : List (Bool × Err) :=
  [(i.operator == a, .unauthorized), (i.revision != 0, .malformed)] ++
  contractChecks w i.address i.revision ++
  (match w.fam.contracts i.address with
   | some c => actionChecks a i w c
   | none => [])

def kind (i : Input) : Kind := .lifecycle i.operator i.address i.revision i.action

def exec (c : Codec) (a : AccountId) (i : Input) : Prog (State R) Unit :=
  propose c (checks a i) a (fun _ => kind i) (fun _ r => r.kind == kind i) id

theorem ok_iff (c : Codec) (a : AccountId) (i : Input) (w w' : World (State R)) :
    (exec c a i).run w = .ok ((), w') ↔
      ((∀ g ∈ checks a i w, g.1 = true) ∧
        ∀ g ∈ submitChecks c a (kind i) (fun r => r.kind == kind i) w.fam, g.1 = true) ∧
      w' = { w with fam := submitted c a (kind i) w.fam } := propose_ok ..

theorem within (c : Codec) (a : AccountId) (i : Input) :
    (exec c a i : Prog (State R) Unit).Within Effects.tables := propose_within _ _ _ _ _ _

/-- The operator signs, and is the contract's own account owner or a currently bonded citizen. -/
theorem authority {c : Codec} {a i} {w w' : World (State R)}
    (h : (exec c a i).run w = .ok ((), w')) : i.operator = a ∧
      ∃ k, w.fam.contracts i.address = some k ∧ k.revision = i.revision ∧
        (k.owner = .account a ∨ bondedCitizen w.fam a = true) := by
  have hc := ((ok_iff ..).1 h).1.1
  have ho := hc (i.operator == a, .unauthorized) (by simp [checks])
  have hs := hc ((w.fam.contracts i.address).isSome, .notFound) (by simp [checks, contractChecks])
  have hr := hc ((w.fam.contracts i.address).all (fun k => k.revision == i.revision), .policy)
    (by simp [checks, contractChecks])
  obtain ⟨k, hk⟩ := Option.isSome_iff_exists.1 hs
  have ha : ∀ g ∈ actionChecks a i w k, g.1 = true := fun g hg => hc g (by simp [checks, hk, hg])
  refine ⟨by simpa using ho, k, hk, by simpa [hk] using hr, ?_⟩
  cases hi : i.action <;> simp only [actionChecks, hi, List.forall_mem_cons, ownerOrParliament,
    Bool.and_eq_true, Bool.or_eq_true, beq_iff_eq] at ha
  · exact ha.2.2.1.imp id (·.2)
  · exact ha.2.1.imp id (·.2)
  · exact .inr ha.1.2
  · exact .inr ha.1.2
  · exact .inr ha.1.2
  · exact .inr ha.1

theorem once {c : Codec} {a i} {w w' : World (State R)} (h : (exec c a i).run w = .ok ((), w')) :
    Extends w.fam w'.fam := propose_extends h

isi "iroha.instruction.v1::governance::ProposeContractLifecycleGovernance" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for gov::ProposeContractLifecycleGovernance", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn submit_contract_governance_proposal(", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn checked_contract_lifecycle(", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn checked_expired_contract_emergency_hold_retrospective(", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn is_bonded_citizen("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  invariant := [once]

end ProposeContractLifecycleGovernance
end Iroha.Isi.Governance.Proposal
