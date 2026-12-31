import Iroha.Isi.Governance.AnonSteps
import Iroha.Isi.Governance.ParliamentState

/-! The anonymous Parliament handlers (`smartcontracts/isi/parliament_anonymous.rs`).

The generic and runtime creators refuse economic mandates, which only the selected producer
finance instruction can create (`Economics`). `AnonReach` proves that no other instruction
of this family adds one.
-/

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

/-- Projection of the positioned pass once qualification ends. The review
block height is separate from the millisecond anchors. The current stage's
entry is no earlier than the end of review. The caller projects the latest
NoRoster invitation close from committed elections, zero when none closed.
Infeasible draws and capacity evidence are read directly from generations. -/
structure RequestProgress where
  reviewHeight : Nat
  currentSince : Nat
  failedAt : Nat := 0

structure State where
  height : Nat
  now : Nat
  /-- Citizens with their bond, in account order. -/
  citizens : Table AccountId Nat
  /-- Current registration heights of the same citizens. A re-registration
  replaces its old height. The register has at most one row per account. -/
  registeredAt : AccountId → Option Nat := fun _ => none
  progress : Nat → Option RequestProgress := fun _ => none
  /-- Projection of the unique first generation's AssentAwaitingPulse or
  AssentDrawn count per attempt. The remaining status projects to awaiting
  or drawn. Later requests never replace that historical observation. -/
  citizenCounts : Nat → Option Nat := fun _ => none
  /-- Seat and alternate ceilings returned by fit_bodies for the first
  assembly. A missing pair denotes a failed fit or policy validation. -/
  publicFit : Policy → Nat → Option (Nat × Nat) := fun _ _ => none
  /-- V1 bounds of a candidate snapshot. -/
  snapshotOk : List AccountId → Bool
  attempts : Nat → Option Attempt
  /-- `parliament_anonymous_due`: the nonterminal attempts. -/
  due : List Nat
  registrations : Nat → Option Credential
  /-- Qualified release or committed candidate testing. -/
  purpose : Bool
  /-- Production requires a selected G3 owner for the requested effect. -/
  production : Bool := false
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

inductive EconomicStage where
  | ordinary | first | second | citizens
  deriving DecidableEq

/-- The selected creator authenticates stage, motion, round, the proposer's
bond, recusals and the exact chain of enacted predecessors. For later stages
firstId is the result of first_assembly, following both links for assent.
It identifies the assembly that passed. Its content identifies every
first-assembly attempt of that exact motion round, including rejected ones.
The creator checks history and fits the frozen policy at opening if a roll
already exists. Only the earliest first draw may establish a new roll.
This transaction model assumes that projection and the committed stage
anchors. No request supplies voter identities, eligible counts or clocks. -/
structure EconomicReview where
  recusals : List AccountId
  stage : EconomicStage
  firstId : Option Nat
  requiredFinding : (instanceId : Nat) → Option Nat

structure Env where
  /-- Canonical derivation on admitted content and bounded sequences.
  The register contains only attempts under their own exact keys. -/
  attemptId : (content sequence : Nat) → Nat
  electionId : Nat → Body → Nat → Nat
  /-- A registration proof verifies for this seat and commitment. -/
  verifies : (election assignment commitment : Nat) → Bool
  /-- `current head` readable for the proposal content. -/
  head : Nat → Bool
  /-- Canonical frame lengths observed in the native executor, never supplied by the signer. -/
  proposalBytes : Nat → Nat
  initialFrameBytes : Attempt → Nat
  /-- Content is classified from the canonical proposal, never from a signer flag. -/
  economic : Nat → Option EconomicReview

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

/-- A missing attempt is evidence failure. An existing attempt without a
draw request simply did not establish a voter roll. -/
inductive RollLookup where
  | missing | untaken | saved (members : List AccountId)
  deriving DecidableEq

/-- Generations here are newest first. An earlier roll or lookup failure
is final, independent of later generations and of the result of a vote. -/
def RollLookup.visit : RollLookup → Option Attempt → RollLookup
  | .untaken, none => .missing
  | .untaken, some a =>
    match a.generations.getLast? with
    | some g => .saved g.candidates
    | none => .untaken
  | prior, _ => prior

/-- The prefix examined by roll::taken at opening, in increasing sequence
order. The first request wins even if its attempt subsequently failed. -/
def taken (env : Env) (s : State) (content : Nat) : Nat → RollLookup
  | 0 => .untaken
  | n + 1 => (taken env s content n).visit (s.attempts (env.attemptId content n))

/-- Use the supplied current attempt, even if the register still has its
earlier state. It can supply a roll only when every predecessor lacked one. -/
def rollOf (env : Env) (s : State) (a : Attempt) : RollLookup :=
  (taken env s a.content a.sequence).visit (some a)

theorem prefix_final {env s content i j result}
    (found : taken env s content i = result) (finalized : result ≠ .untaken) (later : i ≤ j) :
    taken env s content j = result := by
  induction later with
  | refl => exact found
  | step _ ih => rw [taken, ih]; cases result <;> first | rfl | contradiction

theorem retry_keeps_earliest {env s content n prior g} (a : Attempt)
    (earlier : taken env s content n = .untaken)
    (stored : s.attempts (env.attemptId content n) = some prior)
    (requested : prior.generations.getLast? = some g)
    (same : a.content = content) (later : n < a.sequence) :
    rollOf env s a = .saved g.candidates := by
  have first : taken env s content (n + 1) = .saved g.candidates := by
    simp [taken, earlier, stored, RollLookup.visit, requested]
  unfold rollOf
  rw [same, prefix_final first (by simp) later]
  rfl

theorem missing_roll_history {env s content n} (a : Attempt)
    (earlier : taken env s content n = .untaken)
    (absent : s.attempts (env.attemptId content n) = none)
    (same : a.content = content) (later : n < a.sequence) :
    rollOf env s a = .missing := by
  have missing : taken env s content (n + 1) = .missing := by
    simp [taken, earlier, absent, RollLookup.visit]
  unfold rollOf
  rw [same, prefix_final missing (by decide) later]
  rfl

/-- The current freeze supplies every policy field. A retry cannot reopen
proposal-wide redraws that the previous freeze withheld. -/
def lineagePolicy (current : Policy) : Option Attempt → Policy
  | none => current
  | some prior => { current with maxRedraws := min prior.policy.maxRedraws current.maxRedraws }

def newAttempt (env : Env) (r : Request) (seq : Nat) (s : State) : Attempt :=
  let prior := previous env s r.content seq
  let current := (s.freeze r.pipeline).getD ⟨[], 0, 0, 0, 0, 0, 0, 0, 0, fun _ => false,
    fun _ => 0, fun _ => 0⟩
  { id := env.attemptId r.content seq, content := r.content, sequence := seq, operator := r.operator,
    isRuntime := r.isRuntime, risk := r.risk, riskLocked := false, stage := 0, status := .active,
    policy := lineagePolicy current prior,
    redrawsBefore := (prior.map Attempt.redraws).getD 0, createdAt := s.now,
    started := none, early := none, generations := [], bodies := [],
    proposalBytes := env.proposalBytes r.content }

/-- `create_attempt`. -/
def createChecks (env : Env) (r : Request) (seq : Nat) (s : State) : List (Bool × Err) :=
  let id := env.attemptId r.content seq
  let p := previous env s r.content seq
  let f := s.freeze r.pipeline
  let a := newAttempt env r seq s
  -- Generic and runtime creators cannot admit economic content. Its selected
  -- creator has separate proposer and qualified ballot checks in Economics.
  [(!r.isSccp, .policy), ((env.economic r.content).isNone, .policy),
   (r.jsonSafe, .malformed), (s.purpose, .policy), ((s.attempts id).isNone, .alreadyExists),
   (seq == 0 || p.isSome, .notFound), (p.all (fun a => retryable a.status), .policy),
   (!s.production || r.isRuntime || r.isSccp, .policy),
   (s.limit.isSome, .policy), (s.limit.all (fun k => decide (s.due.length < k)), .policy),
   (f.isSome, .policy), (env.head r.content, .policy), (id != 0 && r.content != 0, .malformed),
   (f.all (fun f => decide (seq ≤ f.maxAttempts)), .policy),
   (seq == 0 || decide (a.redrawsBefore < a.policy.maxRedraws), .policy),
   (decide (env.initialFrameBytes a ≤ Capacity.maxBytes), .policy),
   (a.reservation.isSome, .policy)]

def created (env : Env) (r : Request) (seq : Nat) (s : State) : State :=
  store s (env.attemptId r.content seq) (newAttempt env r seq s)

/-- The redraw component of `validate_bindings` and `validate_restored_retry_v1`.
Restore checks both adjacent rows without reconstructing historical parameters. -/
def restoredRedrawLink (prior next : Attempt) : Bool :=
  next.redrawsBefore == prior.redraws &&
    decide (next.redrawsBefore < next.policy.maxRedraws ∧
      next.policy.maxRedraws ≤ prior.policy.maxRedraws)

/-- The exact retry row inherits all spent units, tightens to both ceilings and
still has at least one generation left under that same frozen limit. -/
def RetryBudget (env : Env) (r : Request) (seq : Nat) (s s' : State) : Prop :=
  ∃ prior current next, previous env s r.content seq = some prior ∧ retryable prior.status = true ∧
    s.freeze r.pipeline = some current ∧ s'.attempts (env.attemptId r.content seq) = some next ∧
    next.policy = { current with maxRedraws := min prior.policy.maxRedraws current.maxRedraws } ∧
    next.redrawsBefore = prior.redraws ∧ prior.redraws < next.policy.maxRedraws ∧
    restoredRedrawLink prior next = true

theorem retry_budget {env r seq s s'} (retry : seq ≠ 0)
    (hc : ∀ g ∈ createChecks env r seq s, g.1 = true)
    (stored : s'.attempts (env.attemptId r.content seq) = some (newAttempt env r seq s)) :
    RetryBudget env r seq s s' := by
  let next := newAttempt env r seq s
  have existsPrior := hc (seq == 0 || (previous env s r.content seq).isSome, .notFound)
    (by simp [createChecks])
  have terminal := hc ((previous env s r.content seq).all (fun a => retryable a.status), .policy)
    (by simp [createChecks])
  have frozen := hc ((s.freeze r.pipeline).isSome, .policy) (by simp [createChecks])
  have room := hc (seq == 0 || decide (next.redrawsBefore < next.policy.maxRedraws), .policy)
    (by simp [createChecks, next])
  simp [retry] at existsPrior room
  obtain ⟨prior, old⟩ := Option.isSome_iff_exists.mp existsPrior
  obtain ⟨current, now⟩ := Option.isSome_iff_exists.mp frozen
  have paid : next.redrawsBefore = prior.redraws := by simp [next, newAttempt, old]
  have policy : next.policy = { current with
      maxRedraws := min prior.policy.maxRedraws current.maxRedraws } := by
    simp [next, newAttempt, old, now, lineagePolicy]
  refine ⟨prior, current, next, old, by simpa [old] using terminal, now, stored,
    policy, paid, paid ▸ room, ?_⟩
  have bound : next.policy.maxRedraws ≤ prior.policy.maxRedraws := by
    rw [policy]; exact Nat.min_le_left _ _
  simp only [restoredRedrawLink, Bool.and_eq_true, beq_iff_eq, decide_eq_true_eq]
  exact ⟨paid, room, bound⟩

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

/-- Even a Parliament manager cannot use the generic creator for producer finance. -/
theorem no_economic_attempt {env who r seq w w'} (h : (exec env who r seq).run w = .ok ((), w')) :
    env.economic r.content = none := by
  have hc := ((ok_iff ..).1 h).1
  have guard := hc ((env.economic r.content).isNone, .policy) (by simp [checks, createChecks])
  simpa using guard

/-- A production purpose cannot occupy an admission slot for an unhandled effect. -/
theorem production_has_owner {env who r seq w w'}
    (h : (exec env who r seq).run w = .ok ((), w'))
    (prod : w.fam.production = true) : r.isRuntime = true ∨ r.isSccp = true := by
  have hc := ((ok_iff ..).1 h).1
  have owner := hc (!w.fam.production || r.isRuntime || r.isSccp, .policy)
    (by simp [checks, createChecks])
  simpa [prod] using owner

/-- Both the stored initial frame and the two complete draw reservations fit. -/
theorem reserved_creation {env r seq s} (hc : ∀ g ∈ createChecks env r seq s, g.1 = true) :
    let a := newAttempt env r seq s
    env.initialFrameBytes a ≤ Capacity.maxBytes ∧ ∃ b, a.reservation = some b ∧ b.room = true := by
  let a := newAttempt env r seq s
  have frame := hc (decide (env.initialFrameBytes a ≤ Capacity.maxBytes), .policy)
    (by simp [createChecks, a])
  have room := hc (a.reservation.isSome, .policy) (by simp [createChecks, a])
  obtain ⟨b, hb⟩ := Option.isSome_iff_exists.mp room
  refine ⟨of_decide_eq_true frame, b, hb, ?_⟩
  change Capacity.initial a.policy a.proposalBytes = some b at hb
  simp only [Capacity.initial] at hb
  split at hb
  · cases hb; assumption
  · contradiction

theorem initial_capacity {env who r seq w w'} (h : (exec env who r seq).run w = .ok ((), w')) :
    let a := newAttempt env r seq w.fam
    env.initialFrameBytes a ≤ Capacity.maxBytes ∧ ∃ b, a.reservation = some b ∧ b.room = true :=
  reserved_creation fun g hg => ((ok_iff ..).1 h).1 g (List.mem_cons_of_mem _ hg)

theorem retry_inherits {env who r seq w w'} (retry : seq ≠ 0)
    (h : (exec env who r seq).run w = .ok ((), w')) :
    RetryBudget env r seq w.fam w'.fam := by
  obtain ⟨hc, rfl⟩ := (ok_iff ..).1 h
  exact retry_budget retry (fun g hg => hc g (List.mem_cons_of_mem _ hg)) (by simp [created, store])

theorem no_redraw_left {env who r seq w prior current} (retry : seq ≠ 0)
    (old : previous env w.fam r.content seq = some prior) (now : w.fam.freeze r.pipeline = some current)
    (spent : prior.policy.maxRedraws ≤ prior.redraws ∨ current.maxRedraws ≤ prior.redraws) :
    ∀ w', (exec env who r seq).run w ≠ .ok ((), w') := by
  intro w' h
  obtain ⟨a, p, next, ha, _, hp, _, frozen, _, left, _⟩ := retry_inherits retry h
  rw [old] at ha; cases ha
  rw [now] at hp; cases hp
  rw [frozen] at left
  change prior.redraws < min prior.policy.maxRedraws current.maxRedraws at left
  omega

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
    "crates/iroha_core/src/governance/parliament_anonymous.rs::pub fn try_new(",
    "crates/iroha_core/src/governance/parliament_anonymous.rs::pub(crate) fn supports_production_effect(",
    "crates/iroha_core/src/governance/economic_authority.rs::pub(crate) fn qualified(",
    "crates/iroha_core/src/governance/parliament_anonymous/qualification.rs::const OWNER:",
    "crates/iroha_core/src/governance/parliament_anonymous/qualification.rs::const RELEASE:",
    "crates/iroha_core/src/governance/parliament_anonymous/qualification.rs::fn verify(",
    "crates/iroha_core/src/governance/parliament_anonymous/qualification.rs::fn verified(",
    "crates/iroha_core/src/governance/parliament_anonymous/qualification.rs::pub(crate) fn qualified_record(",
    "crates/iroha_data_model/src/governance/anonymous_ballot/qualification.rs::pub const PARLIAMENT_BALLOT_QUALIFICATION_V1:",
    "crates/iroha_core/src/governance/parliament_anonymous/restore.rs::pub(crate) fn validate_restored_retry_v1<",
    "crates/iroha_core/src/governance/parliament_anonymous/capacity.rs::pub(super) fn validate_attempt_capacity(",
    "crates/iroha_core/src/governance/parliament_anonymous/capacity.rs::pub(super) fn generation_room(",
    "crates/iroha_core/src/governance/parliament_anonymous/ballot_capacity.rs::pub(crate) fn validated_successor(",
    "crates/iroha_core/src/smartcontracts/isi/parliament_anonymous.rs::pub(crate) fn require_recorded_purpose(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/governance.rs::pub(crate) fn require_parliament_attempt(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/parliament_iface.rs::pub(crate) fn parliament_binding_ballot_available(", "crates/iroha_core/src/governance/parliament_anonymous.rs::fn validate_bindings(", "crates/iroha_core/src/state/parliament_anonymous_tables.rs::pub(crate) fn store_attempt("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [create_permissionless, no_sccp_attempt, no_economic_attempt, production_has_owner]
  invariant := [fresh, initial_capacity, retry_inherits, no_redraw_left]
  property := [starved_counterexample, operator_unbound_counterexample]

end CreateAttempt
end Iroha.Isi.Governance.Anonymous
