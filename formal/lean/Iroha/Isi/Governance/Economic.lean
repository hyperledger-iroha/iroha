import Iroha.Isi.Governance.AnonExec

/-!
# Signed producer finance proposals

The economic entry point shares the Parliament attempt table and its capacity and retry rules.
Selection, bounded frame decoding, the mandate hash, qualified ballot evidence and the frozen
electorate are abstract inputs. A successful proposal does not enact a mandate or move funds.
-/

namespace Iroha.Isi.Governance.Anonymous.Economic
open Parliament (Body)

/-- The monetary bodies followed by the conditional Confirmation Jury. -/
def pipeline : List Body :=
  [.rules, .agenda, .interest, .review, .coordination, .mpc, .fma,
    .oversight, .policy, .confirmation]

/-- The signed operation and its bounded inner proposal, after projecting the ledger reads. -/
structure Input where
  selected : Bool
  protocol : AccountId → Bool
  framesValid : Bool
  createAttempt : Bool
  operation : Nat
  /-- Digest of the complete signed operation, computed by the executor. -/
  requestDigest : Nat
  business : Nat
  facility : Nat
  motionFacility : Nat
  mandate : Nat
  motionHash : Nat
  prior : Nat
  /-- Absent books have revision zero. Malformed books supply no revision. -/
  revision : Nat → Option Nat
  recusals : List AccountId
  qualified : Bool
  /-- Root, predecessor, mandate terms, electorate and policy checks in economic_authority. -/
  admitted : Bool
  request : Request
  sequence : Nat

def checks (env : Env) (who : AccountId) (i : Input) (w : World State) : List (Bool × Err) :=
  [(i.selected, .policy), (!i.protocol who, .unauthorized), (i.framesValid, .malformed),
   (i.createAttempt, .policy), (i.operation != 0, .malformed), (i.facility != 0, .malformed),
   (i.mandate != 0, .malformed), ((w.fam.economicReceipts i.operation).isNone, .alreadyExists),
   (i.business == i.facility, .policy),
   (i.revision i.facility == some i.prior, .policy), (i.motionFacility == i.facility, .malformed),
   (i.motionHash == i.mandate, .malformed), (decide (who ∈ i.recusals), .unauthorized),
   (!i.request.isRuntime, .policy), (w.fam.globalRoot, .policy), (w.fam.production, .policy),
   (i.qualified, .policy), (i.admitted, .policy),
   (i.request.risk == 2, .policy), (decide (i.request.pipeline = pipeline), .policy),
   ((w.fam.freeze i.request.pipeline).all (fun p => decide (p.required = pipeline)), .policy)] ++
  createChecks env i.request i.sequence w.fam true

/-- Only a successful proposal records the operation. Order projections never publish. -/
def recorded (env : Env) (i : Input) (s : State) : State :=
  { created env i.request i.sequence s with
    economicReceipts := fun k => if k = i.operation then (some i.requestDigest) else s.economicReceipts k }

def exec (env : Env) (who : AccountId) (i : Input) : Prog State Unit :=
  writes (checks env who i) (fun w => recorded env i w.fam)

theorem ok_iff (env : Env) (who : AccountId) (i : Input) (w w' : World State) :
    (exec env who i).run w = .ok ((), w') ↔
      (∀ g ∈ checks env who i w, g.1 = true) ∧
      w' = { w with fam := recorded env i w.fam } := writes_ok ..

theorem within (env : Env) (who : AccountId) (i : Input) :
    (exec env who i).Within Effects.tables := writes_within _ _

/-- Only a recused, non-protocol signer may open a qualified global attempt. -/
theorem authority {env who i w w'} (h : (exec env who i).run w = .ok ((), w')) :
    i.selected = true ∧ i.protocol who = false ∧ who ∈ i.recusals ∧
    w.fam.globalRoot = true ∧ w.fam.production = true ∧ i.qualified = true := by
  have c := ((ok_iff ..).1 h).1
  exact ⟨c (i.selected, .policy) (by simp [checks]),
    by simpa using c (!i.protocol who, .unauthorized) (by simp [checks]),
    of_decide_eq_true (c (decide (who ∈ i.recusals), .unauthorized) (by simp [checks])),
    c (w.fam.globalRoot, .policy) (by simp [checks]),
    c (w.fam.production, .policy) (by simp [checks]),
    c (i.qualified, .policy) (by simp [checks])⟩

/-- The comparison uses the named facility's current revision and the signed motion hash. -/
theorem bound {env who i w w'} (h : (exec env who i).run w = .ok ((), w')) :
    i.createAttempt = true ∧ i.revision i.facility = some i.prior ∧
    i.motionFacility = i.facility ∧ i.motionHash = i.mandate ∧
    i.request.isEconomic = true ∧ i.request.risk = 2 ∧ i.request.pipeline = pipeline := by
  have c := ((ok_iff ..).1 h).1
  exact ⟨c (i.createAttempt, .policy) (by simp [checks]),
    by simpa using c (i.revision i.facility == some i.prior, .policy) (by simp [checks]),
    by simpa using c (i.motionFacility == i.facility, .malformed) (by simp [checks]),
    by simpa using c (i.motionHash == i.mandate, .malformed) (by simp [checks]),
    by simpa using c (i.request.isEconomic == true, .policy) (by simp [checks, createChecks]),
    by simpa using c (i.request.risk == 2, .policy) (by simp [checks]),
    of_decide_eq_true (c (decide (i.request.pipeline = pipeline), .policy) (by simp [checks]))⟩

/-- Each successful operation consumes a fresh identifier and preserves all other receipts. -/
theorem replay {env who i w w'} (h : (exec env who i).run w = .ok ((), w')) :
    w.fam.economicReceipts i.operation = none ∧
    w'.fam.economicReceipts i.operation = some i.requestDigest ∧
    ∀ k, k ≠ i.operation → w'.fam.economicReceipts k = w.fam.economicReceipts k := by
  obtain ⟨c, rfl⟩ := (ok_iff ..).1 h
  have fresh := c ((w.fam.economicReceipts i.operation).isNone, .alreadyExists) (by simp [checks])
  exact ⟨by simpa using fresh, by simp [recorded], fun k hk => by simp [recorded, hk]⟩

isi "iroha.governance.economics.execute.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/producer_finance.rs::impl Execute for ExecuteEconomicOperationV1",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance.rs::pub(crate) fn installed(",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance.rs::fn load_book(",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance.rs::fn project(",
    "crates/iroha_data_model/src/governance/economics/authority.rs::pub fn checked_mandate(",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn validate(",
    "crates/iroha_core/src/smartcontracts/isi/parliament_anonymous.rs::pub(crate) fn create_economic_attempt(",
    "crates/iroha_core/src/smartcontracts/isi/parliament_anonymous.rs::fn create_attempt(",
    "crates/iroha_core/src/smartcontracts/isi/parliament_anonymous.rs::pub(crate) fn anonymous_pipeline_v1(",
    "crates/iroha_core/src/governance/parliament.rs::pub(crate) fn parliament_attempt_policy_v1(",
    "crates/iroha_core/src/governance/parliament.rs::const MONETARY_REQUIRED_BODIES_V1:",
    "crates/iroha_core/src/governance/economic_authority.rs::pub(crate) fn qualified(",
    "crates/iroha_core/src/governance/economic_authority.rs::pub(crate) fn admit("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  invariant := [bound, replay]

end Iroha.Isi.Governance.Anonymous.Economic
