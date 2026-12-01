import Iroha.Isi.Governance.ContractProposals

/-! Emergency holds, data-trigger permission governance and `SetContractParliamentDelegation`. -/

namespace Iroha.Isi.Governance.Proposal
variable {R : Type}

namespace ProposeContractEmergencyHold

/-- `MAX_CONTRACT_EMERGENCY_HOLD_BLOCKS_V1`. -/
def maxBlocks : Nat := 3600

structure Input where
  address : Nat
  revision : Nat
  code : Nat
  incident : Nat
  duration : Nat
  /-- The trimmed reason; `none` when nothing remains. -/
  reason : Option Nat

def checks (a : AccountId) (i : Input) (w : World (State R)) : List (Bool × Err) :=
  let s := w.fam
  [(bondedCitizen s a, .unauthorized),
   (i.incident != 0 && decide (1 ≤ i.duration ∧ i.duration ≤ maxBlocks), .malformed),
   (i.reason.isSome, .malformed)] ++ contractChecks w i.address i.revision ++
  [((s.contracts i.address).all (fun c => c.hold.isNone), .policy),
   ((s.instances i.address).isSome, .notFound), (s.instances i.address == some i.code, .policy)]

def kind (i : Input) : Kind :=
  .emergencyHold i.address i.revision i.code i.incident i.duration (i.reason.getD 0)

def exec (c : Codec) (a : AccountId) (i : Input) : Prog (State R) Unit :=
  propose c (checks a i) a (fun _ => kind i) (fun _ r => r.kind == kind i) id

theorem ok_iff (c : Codec) (a : AccountId) (i : Input) (w w' : World (State R)) :
    (exec c a i).run w = .ok ((), w') ↔
      ((∀ g ∈ checks a i w, g.1 = true) ∧
        ∀ g ∈ submitChecks c a (kind i) (fun r => r.kind == kind i) w.fam, g.1 = true) ∧
      w' = { w with fam := submitted c a (kind i) w.fam } := propose_ok ..

theorem within (c : Codec) (a : AccountId) (i : Input) :
    (exec c a i : Prog (State R) Unit).Within Effects.tables := propose_within _ _ _ _ _ _

theorem authority {c : Codec} {a i} {w w' : World (State R)}
    (h : (exec c a i).run w = .ok ((), w')) : bondedCitizen w.fam a = true :=
  ((ok_iff ..).1 h).1.1 (bondedCitizen w.fam a, .unauthorized) (by simp [checks])

/-- A hold is bounded, and no second hold starts before the first has its retrospective. -/
theorem contained {c : Codec} {a i} {w w' : World (State R)}
    (h : (exec c a i).run w = .ok ((), w')) : 1 ≤ i.duration ∧ i.duration ≤ maxBlocks ∧
      ∀ k, w.fam.contracts i.address = some k → k.hold = none := by
  have hc := ((ok_iff ..).1 h).1.1
  have hd := hc (i.incident != 0 && decide (1 ≤ i.duration ∧ i.duration ≤ maxBlocks), .malformed)
    (by simp [checks])
  have hh := hc ((w.fam.contracts i.address).all (fun c => c.hold.isNone), .policy)
    (by simp [checks])
  simp only [Bool.and_eq_true, decide_eq_true_eq] at hd
  refine ⟨hd.2.1, hd.2.2, fun k hk => ?_⟩
  simpa [hk] using hh

theorem once {c : Codec} {a i} {w w' : World (State R)} (h : (exec c a i).run w = .ok ((), w')) :
    Extends w.fam w'.fam := propose_extends h

isi "iroha.instruction.v1::governance::ProposeContractEmergencyHold" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for gov::ProposeContractEmergencyHold", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn submit_contract_governance_proposal(", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn checked_contract_lifecycle("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  invariant := [once, contained]

end ProposeContractEmergencyHold

namespace ProposeGlobalDataTriggerPermissionGovernance

def permission (a : AccountId) : Perm := ⟨"CanRegisterGlobalDataTrigger", [a.id]⟩

/-- The grant is read from the direct permissions only, not through roles. -/
def granted (w : World (State R)) (x : AccountId) : Bool := (w.authz.direct x).contains (permission x)

def checks (a x : AccountId) (grant : Bool) (w : World (State R)) : List (Bool × Err) :=
  [(bondedCitizen w.fam a, .unauthorized), (w.ledger.account x, .notFound),
   (granted w x != grant, .policy)]

def exec (c : Codec) (a x : AccountId) (grant : Bool) : Prog (State R) Unit :=
  propose c (checks a x grant) a (fun _ => .dataTrigger x grant)
    (fun _ r => r.kind == .dataTrigger x grant) id

theorem ok_iff (c : Codec) (a x : AccountId) (grant : Bool) (w w' : World (State R)) :
    (exec c a x grant).run w = .ok ((), w') ↔
      ((∀ g ∈ checks a x grant w, g.1 = true) ∧
        ∀ g ∈ submitChecks c a (.dataTrigger x grant) (fun r => r.kind == .dataTrigger x grant) w.fam,
          g.1 = true) ∧
      w' = { w with fam := submitted c a (.dataTrigger x grant) w.fam } := propose_ok ..

theorem within (c : Codec) (a x : AccountId) (grant : Bool) :
    (exec c a x grant : Prog (State R) Unit).Within Effects.tables := propose_within _ _ _ _ _ _

theorem authority {c : Codec} {a x grant} {w w' : World (State R)}
    (h : (exec c a x grant).run w = .ok ((), w')) : bondedCitizen w.fam a = true :=
  ((ok_iff ..).1 h).1.1 (bondedCitizen w.fam a, .unauthorized) (by simp [checks])

/-- A proposal never asks for the state that already holds, and itself changes no permission. -/
theorem needed {c : Codec} {a x grant} {w w' : World (State R)}
    (h : (exec c a x grant).run w = .ok ((), w')) : granted w x ≠ grant ∧ w'.authz = w.authz := by
  obtain ⟨⟨hc, _⟩, rfl⟩ := (ok_iff ..).1 h
  have := hc (granted w x != grant, .policy) (by simp [checks])
  exact ⟨by simpa using this, rfl⟩

theorem once {c : Codec} {a x grant} {w w' : World (State R)}
    (h : (exec c a x grant).run w = .ok ((), w')) : Extends w.fam w'.fam := propose_extends h

isi "iroha.instruction.v1::governance::ProposeGlobalDataTriggerPermissionGovernance" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for gov::ProposeGlobalDataTriggerPermissionGovernance", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn has_direct_global_data_trigger_permission("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  invariant := [once, needed]

end ProposeGlobalDataTriggerPermissionGovernance

namespace SetContractParliamentDelegation

def checks (a : AccountId) (address revision : Nat) (delegated : Bool) (w : World (State R)) :
    List (Bool × Err) :=
  contractChecks w address revision ++
  [((w.fam.contracts address).all (fun c => c.owner == .account a), .unauthorized),
   ((w.fam.contracts address).all (fun c =>
      c.delegated == delegated || decide (c.revision + 1 ≤ u64Max)), .arithmetic)]

def after (address : Nat) (delegated : Bool) (s : State R) : State R :=
  match s.contracts address with
  | some c =>
    let c' := { c with delegated := delegated, revision := c.revision + 1 }
    if c.delegated = delegated then s else { s with contracts := put s.contracts address (some c') }
  | none => s

def exec (a : AccountId) (address revision : Nat) (delegated : Bool) : Prog (State R) Unit :=
  writes (checks a address revision delegated) (fun w => after address delegated w.fam)

theorem ok_iff (a : AccountId) (address revision : Nat) (delegated : Bool)
    (w w' : World (State R)) : (exec a address revision delegated).run w = .ok ((), w') ↔
      (∀ g ∈ checks a address revision delegated w, g.1 = true) ∧
      w' = { w with fam := after address delegated w.fam } := writes_ok ..

theorem within (a : AccountId) (address revision : Nat) (delegated : Bool) :
    (exec a address revision delegated : Prog (State R) Unit).Within Effects.tables :=
  writes_within _ _

/-- Only the account that owns the contract delegates it or takes the delegation back. -/
theorem authority {a address revision delegated} {w w' : World (State R)}
    (h : (exec a address revision delegated).run w = .ok ((), w')) :
    ∃ c, w.fam.contracts address = some c ∧ c.owner = .account a ∧ c.revision = revision := by
  have hc := ((ok_iff ..).1 h).1
  have hs := hc ((w.fam.contracts address).isSome, .notFound) (by simp [checks, contractChecks])
  have ho := hc ((w.fam.contracts address).all (fun c => c.owner == .account a), .unauthorized)
    (by simp [checks])
  have hr := hc ((w.fam.contracts address).all (fun k => k.revision == revision), .policy)
    (by simp [checks, contractChecks])
  obtain ⟨c, hk⟩ := Option.isSome_iff_exists.1 hs
  exact ⟨c, hk, by simpa [hk] using ho, by simpa [hk] using hr⟩

/-- The revision never decreases, strictly grows on a change, and nothing but the delegation of
this one contract changes. -/
theorem revision_grows {a address revision delegated} {w w' : World (State R)}
    (h : (exec a address revision delegated).run w = .ok ((), w')) :
    ∃ c c', w.fam.contracts address = some c ∧ w'.fam.contracts address = some c' ∧
      c'.delegated = delegated ∧ c'.owner = c.owner ∧ c'.active = c.active ∧ c'.hold = c.hold ∧
      (if c.delegated = delegated then c' = c else c'.revision = c.revision + 1) ∧
      ∀ x, x ≠ address → w'.fam.contracts x = w.fam.contracts x := by
  obtain ⟨c, hk, _, _⟩ := authority h
  obtain ⟨_, rfl⟩ := (ok_iff ..).1 h
  by_cases hd : c.delegated = delegated
  · refine ⟨c, c, hk, ?_, hd, rfl, rfl, rfl, by rw [if_pos hd], fun x _ => ?_⟩ <;>
      simp [after, hk, hd]
  · refine ⟨c, { c with delegated := delegated, revision := c.revision + 1 }, hk, ?_, rfl, rfl, rfl,
      rfl, by rw [if_neg hd], fun x hx => ?_⟩
    · simp [after, hk, hd]
    · simp [after, hk, hd, put_ne _ _ hx]

isi "iroha.instruction.v1::smart_contract_code::SetContractParliamentDelegation" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for scode::SetContractParliamentDelegation", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn checked_contract_lifecycle(", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_direct_contract_owner(", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn next_contract_lifecycle_revision("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  invariant := [revision_grows]

end SetContractParliamentDelegation
end Iroha.Isi.Governance.Proposal
