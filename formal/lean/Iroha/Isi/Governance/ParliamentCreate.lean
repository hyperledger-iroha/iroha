import Iroha.Isi.Governance.ParliamentSafety

/-!
# `CreateParliamentGovernanceAttemptV1`

`Proposal` adds what attempt creation reads about the typed proposal. The expected head, the
payout-runtime and SCCP preflights are reads of other families' tables and appear as the decisions
they return.
-/

namespace Iroha.Isi.Governance.Parliament

/-- The typed proposal of an attempt request. -/
structure Proposal where
  content : Nat
  sccp : Bool
  /-- The proposal kind is the producer finance module’s `EconomicMandate`. -/
  isEconomic : Bool
  /-- `first_release_exact_json_u64_invariant_error().is_none()`. -/
  jsonSafe : Bool
  /-- `governance_proposals[fingerprint].kind == proposal`. -/
  retained : Bool
  /-- Canonical certificate-only record: no standalone state, operator bound. -/
  certificateOnly : Bool
  /-- Payout-runtime preflight for accepted proposal kinds. -/
  preflight : Bool
  /-- `attempt_expected_head` succeeded. -/
  head : Bool
  /-- Initial risk and ordered bodies from `parliament_attempt_policy_v1`. Validation fee
  policy, payout lifecycle and economic mandates share the constitutional monetary pipeline. -/
  risk : Nat
  required : List (Body × Bool)

/-- Attempt facts of the chain: identifier derivation, pulse cadence and delay. -/
structure Chain where
  attemptId : (content sequence : Nat) → Nat
  /-- `parliament_sortition_pulse_epoch_length_v1`. -/
  epochLength : Option Nat
  pulseDelay : Nat

/-- Strictly increasing stages. -/
def sorted : List (Body × Bool) → Bool
  | x :: y :: rest => decide (x.1.stage < y.1.stage) && sorted (y :: rest)
  | _ => true

/-- `required_pipeline_is_canonical`: ordered, ends with the hidden Policy Jury, no Confirmation. -/
def pipelineOk (rs : List (Body × Bool)) : Bool :=
  sorted rs && rs.getLast? == some (.policy, true) && rs.all (fun r => r.1 != .confirmation && r.2 == (r.1 == .policy))

/-- `MONETARY_REQUIRED_BODIES_V1` includes MPC and FMA before oversight. Only the
Policy Jury uses the hidden binding ballot. -/
theorem monetary_pipeline_ok :
    pipelineOk [(.rules, false), (.agenda, false), (.interest, false), (.review, false),
      (.coordination, false), (.mpc, false), (.fma, false), (.oversight, false),
      (.policy, true)] = true := by decide

def retryable : Status → Bool
  | .rejected | .superseded | .failed => true
  | _ => false

def previous (ch : Chain) (s : State) (p : Proposal) (seq : Nat) : Option Attempt :=
  if seq = 0 then none else s.attempts (ch.attemptId p.content (seq - 1))

def createChecks (ch : Chain) (who : AccountId) (p : Proposal) (seq : Nat) (w : World State) :
    List (Bool × Err) :=
  let s := w.fam
  let prev := previous ch s p seq
  let expected := (prev.map Attempt.status).getD .active
  [(p.sccp || w.authz.holds who canManage, .unauthorized),
   (!p.isEconomic, .policy), (p.jsonSafe, .malformed),
   (decide (seq ≤ maxRetries), .policy), (p.retained && (s.hosts p.content).isSome, .notFound),
   (seq == 0 || prev.isSome, .notFound), (prev.all (fun a => retryable a.status), .policy),
   (prev.all (fun a => decide (a.redraws < maxRedraws)), .policy),
   (p.certificateOnly && (s.hosts p.content).any (fun h => h.bound && h.status == expected), .policy),
   -- The current binding-ballot predicate returns false. Even a retained
   -- route proposal must pass this gate again at every attempt.
   (!p.sccp, .policy), (p.preflight, .policy), ((s.attempts (ch.attemptId p.content seq)).isNone, .alreadyExists),
   (ch.epochLength.any (fun l => decide (2 ≤ l)), .policy), (p.head, .policy),
   (ch.attemptId p.content seq != 0 && p.content != 0, .malformed), (decide (ch.pulseDelay ≠ 0), .policy),
   (pipelineOk p.required, .malformed)]

def newAttempt (ch : Chain) (p : Proposal) (seq redraws : Nat) : Attempt :=
  ⟨ch.attemptId p.content seq, p.content, seq, p.risk, false, 0, .active, p.required, redraws,
    ch.pulseDelay, ch.epochLength.getD 0, [], fun _ => none, [], fun _ => none, [], fun _ => none, [],
    fun _ => none, [], [], [], [], none⟩

def created (ch : Chain) (p : Proposal) (seq : Nat) (s : State) : State :=
  let a := newAttempt ch p seq (((previous ch s p seq).map Attempt.redraws).getD 0)
  { s with
    attempts := put s.attempts a.id (some a)
    hosts := put s.hosts p.content ((s.hosts p.content).map (fun h => { h with status := .active })) }

namespace CreateParliamentGovernanceAttempt

def exec (ch : Chain) (who : AccountId) (p : Proposal) (seq : Nat) : Prog State Unit :=
  writes (fun w => createChecks ch who p seq w ++ [(w.fam.stores (newAttempt ch p seq
    (((previous ch w.fam p seq).map Attempt.redraws).getD 0)), .policy)]) (fun w => created ch p seq w.fam)

theorem ok_iff (ch : Chain) (who : AccountId) (p : Proposal) (seq : Nat) (w w' : World State) :
    (exec ch who p seq).run w = .ok ((), w') ↔
      (∀ g ∈ createChecks ch who p seq w ++ [(w.fam.stores (newAttempt ch p seq
        (((previous ch w.fam p seq).map Attempt.redraws).getD 0)), .policy)], g.1 = true) ∧
      w' = { w with fam := created ch p seq w.fam } := writes_ok ..

theorem within (ch : Chain) (who : AccountId) (p : Proposal) (seq : Nat) :
    (exec ch who p seq).Within Effects.tables := writes_within _ _

/-- A manager creates attempts; only SCCP attempts are permissionless. -/
theorem authority {ch who p seq w w'} (h : (exec ch who p seq).run w = .ok ((), w')) :
    p.sccp = true ∨ w.authz.holds who canManage = true := by
  have := ((ok_iff ..).1 h).1 (p.sccp || w.authz.holds who canManage, .unauthorized)
    (by simp [createChecks])
  simpa using this

/-- The generic creator refuses economic mandates before looking up retained proposals,
including retries by an authorized Parliament manager. -/
theorem no_economic_attempt {ch who p seq w w'} (h : (exec ch who p seq).run w = .ok ((), w')) :
    p.isEconomic = false := by
  have guard := ((ok_iff ..).1 h).1 (!p.isEconomic, .policy) (by simp [createChecks])
  simpa using guard

/-- Stored SCCP proposals can never create timed-OVN attempts. Only anonymous ballots supply s0.
The genesis operator enacts a proposal directly and creates no Parliament attempt. -/
theorem ballot_required {ch who p seq w w'} (h : (exec ch who p seq).run w = .ok ((), w')) :
    p.sccp = false := by
  have check := ((ok_iff ..).1 h).1 (!p.sccp, .policy) (by simp [createChecks])
  simpa using check

/-- An attempt is created once, for a retained proposal, after its exact predecessor ended without
enactment, and starts fresh. -/
theorem fresh {ch who p seq w w'} (h : (exec ch who p seq).run w = .ok ((), w')) :
    w.fam.attempts (ch.attemptId p.content seq) = none ∧
    (∃ a, w'.fam.attempts (ch.attemptId p.content seq) = some a ∧ a.status = .active ∧
      a.stage = 0 ∧ a.certificate = none ∧ a.riskLocked = false) ∧
    (seq ≠ 0 → ∃ q, w.fam.attempts (ch.attemptId p.content (seq - 1)) = some q ∧
      retryable q.status = true ∧ q.redraws < maxRedraws) := by
  obtain ⟨hc, rfl⟩ := (ok_iff ..).1 h
  have hm : ∀ g ∈ createChecks ch who p seq w, g.1 = true :=
    fun g hg => hc g (List.mem_append_left _ hg)
  have h₁ := hm ((w.fam.attempts (ch.attemptId p.content seq)).isNone, .alreadyExists)
    (by simp [createChecks])
  have h₂ := hm (seq == 0 || (previous ch w.fam p seq).isSome, .notFound) (by simp [createChecks])
  have h₃ := hm ((previous ch w.fam p seq).all (fun a => retryable a.status), .policy)
    (by simp [createChecks])
  have h₄ := hm ((previous ch w.fam p seq).all (fun a => decide (a.redraws < maxRedraws)), .policy)
    (by simp [createChecks])
  refine ⟨by simpa using h₁, ⟨_, by simp only [created, newAttempt, put_same]; rfl, rfl, rfl, rfl, rfl⟩,
    fun hs => ?_⟩
  simp only [previous, hs, if_false, beq_iff_eq, Bool.or_eq_true, false_or] at h₂ h₃ h₄
  obtain ⟨q, hq⟩ := Option.isSome_iff_exists.1 h₂
  exact ⟨q, hq, by simpa [hq] using h₃, by simpa [hq] using h₄⟩

isi "iroha.governance.parliament.attempt.create.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for gov::CreateParliamentGovernanceAttemptV1", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn create_parliament_host_attempt(",
    "crates/iroha_core/src/governance/parliament.rs::pub(crate) fn try_new_with_randomness_redraws_before_attempt(", "crates/iroha_core/src/governance/parliament.rs::pub(crate) fn parliament_attempt_policy_v1(",
    "crates/iroha_core/src/governance/parliament.rs::const MONETARY_REQUIRED_BODIES_V1:",
    "crates/iroha_data_model/src/governance/types/baseline.rs::macro_rules! proposals {",
    "crates/iroha_data_model/src/governance/types/baseline.rs::proposals! {"]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority, no_economic_attempt]
  invariant := [fresh, ballot_required]

end CreateParliamentGovernanceAttempt

end Iroha.Isi.Governance.Parliament
