import Iroha.Isi.Governance.ContractProposals

/-! Validation-fee pricing and conversion proposals. Both are bound to the bonded citizen who
submits them, and pricing proposals form a hash chain. -/

namespace Iroha.Isi.Governance.Proposal
variable {R : Type}

/-- A currently bonded citizen proposes; a retained row must be its own exact preimage. -/
def ownRow (k : Kind) (a : AccountId) (r : Row) : Bool := r.kind == k && r.proposer == a

namespace ProposeValidationFeePolicy

structure Input where
  /-- `policy_invariant_error().is_none()`: a pure check of the submitted policy. -/
  shapeOk : Bool
  network : Nat
  version : Nat
  previous : Option Nat
  effective : Nat
  scale : Nat
  asset : AssetDefId
  xor : AssetDefId
  treasury : AccountId
  /-- The complete reward custody identity. -/
  custody : Nat
  /-- The complete canonical policy. -/
  content : Nat

def headOk (i : Input) : Option (Nat × Nat × Nat) → List (Bool × Err)
  | none => [(i.version == 1 && i.previous.isNone, .policy)]
  | some (v, h, t) => [(decide (v + 1 ≤ u64Max), .arithmetic),
      (i.version == v + 1 && i.previous == some h, .policy), (decide (t < i.effective), .policy)]

def checks (a : AccountId) (i : Input) (w : World (State R)) : List (Bool × Err) :=
  let s := w.fam
  let reg := s.fees.bind id
  [(bondedCitizen s a, .unauthorized), (i.shapeOk, .malformed), (i.network == s.network, .malformed),
   (s.xorAsset i.xor, .policy), (i.asset != s.votingAsset, .policy),
   ((s.assets i.asset).isSome, .notFound), ((s.assets i.asset).all Asset.global, .policy),
   ((s.assets i.asset).all (fun d => d.scale == some i.scale), .spec),
   (w.ledger.account i.treasury, .notFound), (s.fees.isSome, .malformed),
   ((reg.bind FeeRegistry.payout).isSome, .policy),
   (reg.bind FeeRegistry.payout == some i.custody, .policy)] ++
  headOk i (reg.bind FeeRegistry.pricing)

def kind (a : AccountId) (i : Input) : Kind := .feePolicy a i.content

def exec (c : Codec) (a : AccountId) (i : Input) : Prog (State R) Unit :=
  propose c (checks a i) a (fun _ => kind a i) (fun _ => ownRow (kind a i) a) id

theorem ok_iff (c : Codec) (a : AccountId) (i : Input) (w w' : World (State R)) :
    (exec c a i).run w = .ok ((), w') ↔
      ((∀ g ∈ checks a i w, g.1 = true) ∧
        ∀ g ∈ submitChecks c a (kind a i) (ownRow (kind a i) a) w.fam, g.1 = true) ∧
      w' = { w with fam := submitted c a (kind a i) w.fam } := propose_ok ..

theorem within (c : Codec) (a : AccountId) (i : Input) :
    (exec c a i : Prog (State R) Unit).Within Effects.tables := propose_within _ _ _ _ _ _

theorem authority {c : Codec} {a i} {w w' : World (State R)}
    (h : (exec c a i).run w = .ok ((), w')) : bondedCitizen w.fam a = true :=
  ((ok_iff ..).1 h).1.1 (bondedCitizen w.fam a, .unauthorized) (by simp [checks])

/-- Pricing follows the enacted head exactly and never reassigns the protected custody. -/
theorem chained {c : Codec} {a i} {w w' : World (State R)}
    (h : (exec c a i).run w = .ok ((), w')) : ∃ reg, w.fam.fees = some (some reg) ∧
      reg.payout = some i.custody ∧ match reg.pricing with
        | none => i.version = 1 ∧ i.previous = none
        | some (v, hash, t) => i.version = v + 1 ∧ i.previous = some hash ∧ t < i.effective := by
  have hc := ((ok_iff ..).1 h).1.1
  have hp := hc ((w.fam.fees.bind id).bind FeeRegistry.payout == some i.custody, .policy)
    (by simp [checks])
  have hh : ∀ g ∈ headOk i ((w.fam.fees.bind id).bind FeeRegistry.pricing), g.1 = true :=
    fun g hg => hc g (by simp [checks, hg])
  cases hf : w.fam.fees with
  | none => simp [hf] at hp
  | some o =>
    cases o with
    | none => simp [hf] at hp
    | some reg =>
      refine ⟨reg, rfl, by simpa [hf] using hp, ?_⟩
      rw [hf] at hh
      simp only [Option.bind_some, id] at hh
      cases hr : reg.pricing with
      | none =>
        simp only [hr, headOk, List.mem_singleton, forall_eq, Bool.and_eq_true, beq_iff_eq,
          Option.isNone_iff_eq_none] at hh
        exact hh
      | some x =>
        obtain ⟨v, hash, t⟩ := x
        simp only [hr, headOk, List.forall_mem_cons, Bool.and_eq_true, beq_iff_eq,
          decide_eq_true_eq] at hh
        exact ⟨hh.2.1.1, hh.2.1.2, hh.2.2.1⟩

theorem once {c : Codec} {a i} {w w' : World (State R)} (h : (exec c a i).run w = .ok ((), w')) :
    Extends w.fam w'.fam := propose_extends h

isi "iroha.instruction.v1::governance::ProposeValidationFeePolicy" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for gov::ProposeValidationFeePolicy", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn validate_validation_fee_policy_proposal(", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn validation_fee_policy_registry(", "crates/iroha_core/src/state.rs::pub(crate) fn put_governance_proposal(",
    "crates/iroha_core/src/state.rs::pub(crate) fn storage_invariant_error("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  invariant := [once, chained]

end ProposeValidationFeePolicy

namespace ProposeValidationFeePayoutLifecycle

structure Input where
  /-- `invariant_error().is_none()` and a non-zero derived lifecycle seal: pure checks. -/
  shapeOk : Bool
  sealOk : Bool
  asset : AssetDefId
  xor : AssetDefId
  /-- The lane whose validators earn the rewards. -/
  lane : Nat
  treasury : AccountId
  vault : AccountId
  pool : AccountId
  poolContract : Nat
  poolCode : Nat
  custody : Nat
  content : Nat

def checks (a : AccountId) (i : Input) (w : World (State R)) : List (Bool × Err) :=
  let s := w.fam
  [(bondedCitizen s a, .unauthorized), (i.shapeOk, .malformed), (i.sealOk, .malformed),
   ((s.assets i.asset).isSome, .notFound), ((s.assets i.asset).all (fun d => d.scale == some 2), .spec),
   (s.xorAsset i.xor, .policy), (s.stakingLane i.lane, .policy), (w.ledger.account i.treasury, .notFound),
   (w.ledger.account i.vault, .notFound), (w.ledger.account i.pool, .notFound),
   (s.instances i.poolContract == some i.poolCode, .policy), (s.fees.isSome, .malformed),
   (((s.fees.bind id).bind FeeRegistry.payout).all (· == i.custody), .policy)]

def kind (a : AccountId) (i : Input) : Kind := .feePayout a i.content

def exec (c : Codec) (a : AccountId) (i : Input) : Prog (State R) Unit :=
  propose c (checks a i) a (fun _ => kind a i) (fun _ => ownRow (kind a i) a) id

theorem ok_iff (c : Codec) (a : AccountId) (i : Input) (w w' : World (State R)) :
    (exec c a i).run w = .ok ((), w') ↔
      ((∀ g ∈ checks a i w, g.1 = true) ∧
        ∀ g ∈ submitChecks c a (kind a i) (ownRow (kind a i) a) w.fam, g.1 = true) ∧
      w' = { w with fam := submitted c a (kind a i) w.fam } := propose_ok ..

theorem within (c : Codec) (a : AccountId) (i : Input) :
    (exec c a i : Prog (State R) Unit).Within Effects.tables := propose_within _ _ _ _ _ _

theorem authority {c : Codec} {a i} {w w' : World (State R)}
    (h : (exec c a i).run w = .ok ((), w')) : bondedCitizen w.fam a = true :=
  ((ok_iff ..).1 h).1.1 (bondedCitizen w.fam a, .unauthorized) (by simp [checks])

/-- A conversion proposal names the deployed pool code and keeps any enacted custody. -/
theorem keeps_custody {c : Codec} {a i} {w w' : World (State R)}
    (h : (exec c a i).run w = .ok ((), w')) :
    w.fam.instances i.poolContract = some i.poolCode ∧
      ∀ reg x, w.fam.fees = some (some reg) → reg.payout = some x → x = i.custody := by
  have hc := ((ok_iff ..).1 h).1.1
  have hp := hc (w.fam.instances i.poolContract == some i.poolCode, .policy) (by simp [checks])
  have hk := hc (((w.fam.fees.bind id).bind FeeRegistry.payout).all (· == i.custody), .policy)
    (by simp [checks])
  refine ⟨by simpa using hp, fun reg x hr hx => ?_⟩
  simpa [hr, hx] using hk

/-- Every later block records the validator service of the reward lane before its transactions, so a
lane without a stake-elected owner is never proposed. -/
theorem lane_owned {c : Codec} {a i} {w w' : World (State R)}
    (h : (exec c a i).run w = .ok ((), w')) : w.fam.stakingLane i.lane = true :=
  ((ok_iff ..).1 h).1.1 (w.fam.stakingLane i.lane, .policy) (by simp [checks])

theorem once {c : Codec} {a i} {w w' : World (State R)} (h : (exec c a i).run w = .ok ((), w')) :
    Extends w.fam w'.fam := propose_extends h

isi "iroha.instruction.v1::governance::ProposeValidationFeePayoutLifecycle" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for gov::ProposeValidationFeePayoutLifecycle", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_payout_lane_has_staking_owner(", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn validation_fee_policy_registry(", "crates/iroha_core/src/state.rs::pub(crate) fn put_governance_proposal(",
    "crates/iroha_core/src/state.rs::pub(crate) fn storage_invariant_error("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  invariant := [once, keeps_custody, lane_owned]

end ProposeValidationFeePayoutLifecycle
end Iroha.Isi.Governance.Proposal
