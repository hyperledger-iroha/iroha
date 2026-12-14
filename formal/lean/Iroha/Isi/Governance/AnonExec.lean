import Iroha.Isi.Governance.AnonSteps
import Iroha.Isi.Governance.ParliamentState

/-! The anonymous Parliament handlers (`smartcontracts/isi/parliament_anonymous.rs`). -/

namespace Iroha.Isi.Governance.Anonymous
open Parliament (Body Status Seat)

/-- `ParliamentCredentialSourceV1` of the one-use direct signed original. -/
structure Source where
  height : Nat
  input : Nat
  entrypoint : Nat
  deriving DecidableEq

structure Credential where
  commitment : Nat
  source : Source
  deriving DecidableEq

structure State where
  height : Nat
  now : Nat
  /-- Citizens with their bond, in account order. -/
  citizens : Table AccountId Nat
  /-- V1 bounds of a candidate snapshot. -/
  snapshotOk : List AccountId → Bool
  attempts : Nat → Option Attempt
  /-- `parliament_anonymous_due`: the nonterminal attempts. -/
  due : List Nat
  registrations : Nat → Option Credential
  /-- Qualified release or committed candidate testing. -/
  purpose : Bool
  candidatePolicy : Bool
  /-- `max_nonterminal_attempts`, `none` when the committed value is unreadable. -/
  limit : Option Nat
  /-- The policy frozen for a pipeline from committed parameters. -/
  freeze : List Body → Option Policy
  /-- `direct_parliament_registration` and `direct_parliament_runtime`, still bound to the input. -/
  registration : Option Source
  runtimeOriginal : Option Nat
  /-- `require_global`. -/
  globalRoot : Bool
  /-- `change_set::anonymous::admit_proposal` of an action. -/
  admits : Nat → Bool
  /-- Runtime proposer of the authenticated, activated network bootstrap plan. -/
  bootstrapProposer : Option AccountId := none

structure Env where
  attemptId : (content sequence : Nat) → Nat
  electionId : Nat → Body → Nat → Nat
  /-- A registration proof verifies for this seat and commitment. -/
  verifies : (election assignment commitment : Nat) → Bool
  /-- `current head` readable for the proposal content. -/
  head : Nat → Bool

/-- The proposal of a creation request. -/
structure Request where
  content : Nat
  operator : Option AccountId
  isRuntime : Bool
  isSccp : Bool
  jsonSafe : Bool
  risk : Nat
  pipeline : List Body

def retryable : Status → Bool
  | .rejected | .superseded | .failed => true
  | _ => false

def eligible (s : State) (bond : Nat) : List AccountId :=
  (s.citizens.filter (fun e => decide (bond ≤ e.2))).map (·.1)

/-- `store_attempt`. -/
def store (s : State) (id : Nat) (a : Attempt) : State :=
  { s with
    attempts := put s.attempts id (some a)
    due := if terminal a.status then s.due.filter (· != id)
      else if s.due.contains id then s.due else id :: s.due }

def previous (env : Env) (s : State) (content seq : Nat) : Option Attempt :=
  if seq = 0 then none else s.attempts (env.attemptId content (seq - 1))

/-- `create_attempt`. -/
def createChecks (env : Env) (r : Request) (seq : Nat) (s : State) : List (Bool × Err) :=
  let id := env.attemptId r.content seq
  let p := previous env s r.content seq
  let f := s.freeze r.pipeline
  -- The qualified binding ballot is unavailable, including for retries.
  [(!r.isSccp, .policy), (r.jsonSafe, .malformed), (s.purpose, .policy), ((s.attempts id).isNone, .alreadyExists),
   (seq == 0 || p.isSome, .notFound), (p.all (fun a => retryable a.status), .policy),
   (s.limit.isSome, .policy), (s.limit.all (fun k => decide (s.due.length < k)), .policy),
   (f.isSome, .policy), (env.head r.content, .policy), (id != 0 && r.content != 0, .malformed),
   (f.all (fun f => decide (seq ≤ f.maxAttempts)), .policy),
   (seq == 0 || f.all (fun f => decide ((p.map Attempt.redraws).getD 0 < f.maxRedraws)), .policy)]

def newAttempt (env : Env) (r : Request) (seq : Nat) (s : State) : Attempt :=
  { id := env.attemptId r.content seq, content := r.content, sequence := seq, operator := r.operator,
    isRuntime := r.isRuntime, risk := r.risk, riskLocked := false, stage := 0, status := .active,
    policy := (s.freeze r.pipeline).getD ⟨[], 0, 0, 0, 0, 0, 0, 0, 0, fun _ => false, fun _ => 0⟩,
    redrawsBefore := ((previous env s r.content seq).map Attempt.redraws).getD 0, createdAt := s.now,
    started := none, early := none, generations := [], bodies := [] }

def created (env : Env) (r : Request) (seq : Nat) (s : State) : State :=
  store s (env.attemptId r.content seq) (newAttempt env r seq s)

namespace CreateAttempt

def checks (env : Env) (r : Request) (seq : Nat) (w : World State) : List (Bool × Err) :=
  (!r.isRuntime, .policy) :: createChecks env r seq w.fam

/-- The signer is not consulted. -/
def exec (env : Env) (_who : AccountId) (r : Request) (seq : Nat) : Prog State Unit :=
  writes (checks env r seq) (fun w => created env r seq w.fam)

theorem ok_iff (env : Env) (who : AccountId) (r : Request) (seq : Nat) (w w' : World State) :
    (exec env who r seq).run w = .ok ((), w') ↔
      (∀ g ∈ checks env r seq w, g.1 = true) ∧ w' = { w with fam := created env r seq w.fam } :=
  writes_ok ..

theorem within (env : Env) (who : AccountId) (r : Request) (seq : Nat) :
    (exec env who r seq).Within Effects.tables := writes_within _ _

/-- Any signer creates an attempt that any other signer could: no permission or bond is read. -/
theorem create_permissionless {env : Env} {a b : AccountId} {r seq} {w w' : World State}
    (h : (exec env a r seq).run w = .ok ((), w')) : (exec env b r seq).run w = .ok ((), w') := h

/-- No candidate-testing request or retry can occupy a slot for SCCP content. -/
theorem no_sccp_attempt {env who r seq w w'} (h : (exec env who r seq).run w = .ok ((), w')) :
    r.isSccp = false := by
  have hc := ((ok_iff ..).1 h).1
  have guard := hc (!r.isSccp, .policy) (by simp [checks, createChecks])
  simpa using guard

/-- The attempt is fresh, retries a terminal non-enacted predecessor, and respects the cap. -/
theorem fresh {env who r seq w w'} (h : (exec env who r seq).run w = .ok ((), w')) :
    w.fam.attempts (env.attemptId r.content seq) = none ∧
    (∃ k, w.fam.limit = some k ∧ w.fam.due.length < k) ∧
    ∃ a, w'.fam.attempts (env.attemptId r.content seq) = some a ∧ a.status = .active ∧ a.stage = 0 := by
  obtain ⟨hc, rfl⟩ := (ok_iff ..).1 h
  have h₁ := hc ((w.fam.attempts (env.attemptId r.content seq)).isNone, .alreadyExists)
    (by simp [checks, createChecks])
  have h₂ := hc (w.fam.limit.isSome, .policy) (by simp [checks, createChecks])
  have h₃ := hc (w.fam.limit.all (fun k => decide (w.fam.due.length < k)), .policy)
    (by simp [checks, createChecks])
  obtain ⟨k, hk⟩ := Option.isSome_iff_exists.1 h₂
  exact ⟨by simpa using h₁, ⟨k, hk, by simpa [hk] using h₃⟩, _, by simp only [created, store, put_same]; rfl,
    rfl, rfl⟩

/-- While the admission cap is taken by nonterminal attempts, whoever created them, every further
creation is refused. -/
theorem starved_counterexample {env who r seq k} {w : World State} (hk : w.fam.limit = some k)
    (hf : k ≤ w.fam.due.length) : ∀ w', (exec env who r seq).run w ≠ .ok ((), w') := by
  intro w' h
  obtain ⟨_, ⟨k', hk', hlt⟩, _⟩ := fresh h
  rw [hk] at hk'; cases hk'; omega

/-- The operator of an operator-bound proposal is whoever the request names: the signer is not
compared with it. The plain family refuses this (`proposal_operator_v1`). -/
theorem operator_unbound_counterexample {env : Env} {a b : AccountId} {r seq} {w w' : World State}
    (_hop : r.operator = some b) (h : (exec env a r seq).run w = .ok ((), w')) :
    ∃ x, w'.fam.attempts (env.attemptId r.content seq) = some x ∧ x.operator = some b := by
  obtain ⟨_, rfl⟩ := (ok_iff ..).1 h
  exact ⟨_, by simp only [created, store, put_same]; rfl, _hop⟩

isi "iroha.governance.parliament.anonymous.attempt.create.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/parliament_anonymous.rs::impl Execute for CreateAnonymousParliamentAttemptV1", "crates/iroha_core/src/smartcontracts/isi/parliament_anonymous.rs::fn create_attempt(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/governance.rs::pub(in crate::smartcontracts::isi) fn require_parliament_attempt(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/parliament_iface.rs::pub const fn parliament_binding_ballot_available()", "crates/iroha_core/src/governance/parliament_anonymous.rs::fn validate_bindings(", "crates/iroha_core/src/state/parliament_anonymous_tables.rs::pub(crate) fn store_attempt("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [create_permissionless, no_sccp_attempt]
  invariant := [fresh]
  property := [starved_counterexample, operator_unbound_counterexample]

end CreateAttempt
end Iroha.Isi.Governance.Anonymous
