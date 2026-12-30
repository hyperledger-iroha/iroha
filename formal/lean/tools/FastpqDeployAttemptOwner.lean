import FastpqDeployAliasStore

/-! Project one disposable transaction, from an already classified SNS
read through the executor checks and the publication guards. A Nat is an
opaque handle for the entire original refusal, including its reason and
any retry evidence. Reuse diagnostics and a newly observed encoder limit
have distinct tags. Histories contain no reset or replacement transaction.

The guards below use normal returns. The body, fee transcript flush,
remaining journals and encoder observations are inputs. No theorem here
constructs ownership from diagnostic text or models allocation and unwind. -/

-- Rust: crates/iroha_core/src/execution_attempt.rs::pub(crate) enum ExecutionAttemptState {
-- Rust: crates/iroha_core/src/execution_attempt.rs::fn record(&mut self, owner: impl Into<ExecutionDeferred>) {
-- Rust: crates/iroha_core/src/execution_attempt.rs::fn take_owner(&mut self) -> Option<ExecutionDeferred> {
-- Rust: crates/iroha_core/src/execution_attempt.rs::fn ensure_ready(&mut self) -> Result<(), ExecutionDeferred> {
-- Rust: crates/iroha_core/src/execution_attempt.rs::pub(crate) fn record_execution_deferral(&self, reason: impl Into<ExecutionDeferred>) {
-- Rust: crates/iroha_core/src/execution_attempt.rs::pub(crate) fn attempt_error_to_instruction_error(
-- Rust: crates/iroha_core/src/execution_attempt.rs::pub(crate) fn ensure_execution_ready(&mut self) -> Result<(), ExecutionDeferred> {
-- Rust: crates/iroha_core/src/sns.rs::fn sns_decode_error(error: norito::core::DecodeAttemptError, context: &'static str) -> SnsError {
-- Rust: crates/iroha_core/src/sns.rs::pub fn into_attempt_error<E>(
-- Rust: crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn unique_account_dataspace_hint(
-- Rust: crates/norito/src/core/encode_work.rs::pub enum EncodeWorkRefusal {
-- Rust: crates/iroha_core/src/executor.rs::pub(crate) fn execute_transaction_with_fee_input(
-- Rust: crates/iroha_core/src/executor_execution_effects.rs::pub(crate) fn finish_execution_effect_budget(&mut self) -> Result<(), ValidationFail> {
-- Rust: crates/iroha_core/src/executor_execution_fee.rs::pub(crate) fn close_execution_fee_meter(&mut self) {
-- Rust: crates/iroha_core/src/state.rs::pub fn apply(mut self: Box<Self>) {
-- Rust: crates/iroha_core/src/state.rs::fn prepare_apply(&mut self) -> Result<(), &'static str> {
-- Rust: crates/iroha_core/src/state.rs::if self.prepare_apply().is_ok() {
namespace Fastpq.Security.DeployAttemptOwner
set_option maxHeartbeats 600000
set_option maxRecDepth 8192

inductive State where
  | ready
  | refused (owner : Nat)
  | moved
  deriving DecidableEq, Repr

def refused : State → Bool
  | .ready => false
  | _ => true

def record (s : State) (o : Nat) : State :=
  match s with
  | .ready => .refused o
  | _ => s

def takeOwner (s : State) : State × Option Nat :=
  match s with
  | .refused o => (.moved,some o)
  | _ => (s,none)

inductive Failure where
  | original (owner : Nat)
  | capacity
  | reuse
  deriving DecidableEq, Repr

/-- The internal state check distinguishes absence of an owner in a fresh
slot from absence after a move. -/
def ensureReady (s : State) : State × Option Failure :=
  let (t,owner) := takeOwner s
  match owner with
  | some o => (t,some (.original o))
  | none => (t,if refused s then some .reuse else none)

inductive Encode where
  | clear
  | source
  | active
  deriving DecidableEq, Repr

/-- The non-Source encoder refusal first tries to record ActiveMemoryCapacity.
In a fresh slot it is immediately exported. In either other state the
record is ignored before the existing slot is checked. -/
def ensure (s : State) (e : Encode) : State × Option Failure :=
  if e = .active ∧ s = .ready then (.moved,some .capacity) else ensureReady s

theorem retained (s : State) (o : Nat) (h : refused s = true) : record s o = s := by
  cases s <;> first | rfl | contradiction

theorem once (o : Nat) :
    takeOwner (record .ready o) = (.moved,some o) ∧
    takeOwner (takeOwner (record .ready o)).1 = (.moved,none) := ⟨rfl,rfl⟩

theorem fresh (s : State) (e : Encode) :
    (ensure s e).2 = none ↔ s = .ready ∧ e ≠ .active := by
  cases s <;> cases e <;> simp [ensure,ensureReady,takeOwner,refused]

inductive Attempt (E : Type) where
  | rejected (error : E)
  | deferred (owner : Nat)

inductive Diagnostic where
  | decoded
  | malformed
  | incomplete
  deriving DecidableEq, Repr

/-- WorldTransaction retains the owner and returns a fixed ISI diagnostic.
A completed rejection keeps the caller's original error. -/
def instruction (s : State) (incomplete : E) : Attempt E → State × E
  | .rejected error => (s,error)
  | .deferred o => (record s o,incomplete)

/-- The decode observation has already separated the local refusal from
a completed malformed record. A decoded record may still fail identity
or lease checks in the outer resolver. -/
def read (s : State) : DeployAliasStore.Read → State × Diagnostic
  | .record _ => (s,.decoded)
  | .malformed => instruction s .incomplete (.rejected .malformed)
  | .deferred o => instruction s .incomplete (.deferred o)

theorem deferred (s : State) (o : Nat) :
    read s (.deferred o) = (record s o,.incomplete) := rfl

theorem completed (s : State) (r : DeployAliasStore.Read) :
    r.complete = true ↔ (read s r).1 = s ∧ (read s r).2 ≠ .incomplete := by
  cases r <;> simp [DeployAliasStore.Read.complete,read,instruction]

/-- The direct take operation is also the test accessor. In production
ensureReady uses the same move through takeOwner. -/
inductive Event where
  | record (o : Nat)
  | take
  | check (e : Encode)
  deriving DecidableEq, Repr

def step (s : State) : Event → State × Option Failure
  | .record o => (record s o,none)
  | .take => ((takeOwner s).1,(takeOwner s).2.map Failure.original)
  | .check e => ensure s e

def run (s : State) : List Event → State × List Failure
  | [] => (s,[])
  | x::xs =>
    let t := step s x
    let rest := run t.1 xs
    (rest.1,t.2.toList ++ rest.2)

theorem permanent (s : State) (xs : List Event) (h : refused s = true) :
    refused (run s xs).1 = true := by
  induction xs generalizing s with
  | nil => exact h
  | cons x xs ih =>
    apply ih (step s x).1
    cases s with
    | ready => contradiction
    | refused o | moved => cases x <;> first | rfl | rename_i e; cases e <;> rfl

theorem moved (xs : List Event) :
    (run .moved xs).1 = .moved ∧ ∀ f ∈ (run .moved xs).2, f = .reuse := by
  induction xs with
  | nil => simp [run]
  | cons x xs ih =>
    cases x with
    | record _ | take => exact ih
    | check e =>
      cases e <;> change (run .moved xs).1 = .moved ∧
        ∀ f ∈ Failure.reuse :: (run .moved xs).2, f = .reuse
      all_goals
        exact ⟨ih.1, fun f mem => (List.mem_cons.mp mem).elim id (ih.2 f)⟩

theorem held (o : Nat) (xs : List Event) :
    (run (.refused o) xs = (.refused o,[])) ∨
    ∃ tail, run (.refused o) xs = (.moved,.original o :: tail) ∧ ∀ f ∈ tail, f = .reuse := by
  induction xs with
  | nil => exact .inl rfl
  | cons x xs ih =>
    have out : ((run .moved xs).1,Failure.original o :: (run .moved xs).2) =
        (State.moved,Failure.original o :: (run .moved xs).2) := by rw [(moved xs).1]
    cases x with
    | record _ => exact ih
    | take => exact .inr ⟨_,out,(moved xs).2⟩
    | check e => cases e <;> exact .inr ⟨_,out,(moved xs).2⟩

/-- First refusal as determined by the input history, independently of
the machine state. Encoder Source does not contribute a local refusal. -/
def first : List Event → Option Failure
  | [] => none
  | .record o :: _ => some (.original o)
  | .check .active :: _ => some .capacity
  | _ :: xs => first xs

/-- At most one actual owner is exported. Every subsequent failure is a
reuse violation, even if a different refusal arrives in the meantime. -/
def Accounted (s : State) (fs : List Failure) : Option Failure → Prop
  | none => s = .ready ∧ fs = []
  | some f => (∃ o, f = .original o ∧ s = .refused o ∧ fs = []) ∨
    (s = .moved ∧ ∃ tail, fs = f::tail ∧ ∀ e ∈ tail, e = .reuse)

theorem history (xs : List Event) :
    Accounted (run .ready xs).1 (run .ready xs).2 (first xs) := by
  induction xs with
  | nil => exact ⟨rfl,rfl⟩
  | cons x xs ih =>
    cases x with
    | take => exact ih
    | record o =>
      change Accounted (run (.refused o) xs).1 (run (.refused o) xs).2 (some (.original o))
      rcases held o xs with h|⟨tail,h,all⟩
      · rw [h]; exact .inl ⟨o,rfl,rfl,rfl⟩
      · rw [h]; exact .inr ⟨rfl,tail,rfl,all⟩
    | check e =>
      cases e with
      | clear | source => exact ih
      | active => exact .inr ⟨(moved xs).1,_,rfl,(moved xs).2⟩

theorem refused_iff (xs : List Event) :
    refused (run .ready xs).1 = true ↔ (first xs).isSome = true := by
  have h := history xs
  cases eq : first xs with
  | none => rw [eq] at h; rw [h.1]; decide
  | some f =>
    rw [eq] at h
    rcases h with ⟨o,_,s,_⟩ | ⟨s,_⟩ <;> rw [s] <;> exact iff_of_true rfl rfl

inductive Verdict where
  | success
  | rejected (id : Nat)
  | deferred (f : Failure)
  deriving DecidableEq, Repr

/-- On a successful guard the effects result takes precedence over the
body result. Both are ValidationFail handles on error. -/
def exit (s : State) (e : Encode) (effects body : Option Nat) : State × Verdict :=
  let t := ensure s e
  match t.2 with
  | some f => (t.1,.deferred f)
  | none => (t.1,match effects.orElse (fun _ => body) with
    | some i => .rejected i
    | none => .success)

theorem exported (o : Nat) (e : Encode) (effects body : Option Nat) :
    exit (.refused o) e effects body = (.moved,.deferred (.original o)) := by cases e <;> rfl

theorem reused (e : Encode) (effects body : Option Nat) :
    exit .moved e effects body = (.moved,.deferred .reuse) := by cases e <;> rfl

/-- Entry and exit project exactly the execution readiness checks. A
successful fee-meter close has no effect on the transaction's retry slot.
A failed entry does not enter the supplied body history. -/
def execute (s : State) (entry : Encode) (bodyEvents : List Event) (leave : Encode)
    (effects body : Option Nat) : State × Verdict :=
  match ensure s entry with
  | (t,some f) => (t,.deferred f)
  | (t,none) => exit (run t bodyEvents).1 leave effects body

theorem entered (s : State) (entry : Encode) (xs : List Event) (leave : Encode)
    (effects body : Option Nat) :
    execute s entry xs leave effects body = (.ready,.success) ↔
    s = .ready ∧ entry ≠ .active ∧ first xs = none ∧ leave ≠ .active ∧
      effects = none ∧ body = none := by
  have unused : (run .ready xs).1 = .ready ↔ first xs = none := by
    have hr := refused_iff xs
    cases h : (run .ready xs).1 <;> cases e : first xs <;> simp_all [refused]
  cases s <;> cases entry <;> first
    | simp [execute,ensure,ensureReady,takeOwner,refused]
    | skip
  all_goals
    cases hr : (run .ready xs).1 <;> cases leave <;>
      simp [exit,ensure,ensureReady,takeOwner,refused,Option.orElse,← unused,hr]
    all_goals cases effects <;> cases body <;> simp

inductive Publication where
  | reject
  | poison
  | apply
  deriving DecidableEq, Repr

structure Guards where
  outputLimit : Bool
  storageBefore : Bool
  storageAfter : Bool
  flushFailed : Bool
  outputClosed : Bool
  lifecycle : Bool
  callbacks : Bool
  contracts : Bool
  quota : Bool
  effects : Bool
  deriving Repr

def worldApply (s : State) (lifecycle : Bool) := !(refused s) && lifecycle

/-- A deterministic lifecycle limit short-circuits only before a local
storage refusal or an execution refusal. The flush can itself incur
additional events. Failure at any later guard poisons the output plan. -/
def prepareApply (s : State) (g : Guards) (flush : List Event) : Publication :=
  if g.outputLimit && !g.storageBefore && !refused s then .reject
  else if g.flushFailed || g.storageAfter || g.outputClosed || !g.lifecycle ||
      !g.callbacks || !g.contracts || !g.quota || !g.effects || refused (run s flush).1
    then .poison
    else .apply

theorem blocked (s : State) (h : refused s = true) (lifecycle : Bool)
    (g : Guards) (flush : List Event) :
    worldApply s lifecycle = false ∧ prepareApply s g flush = .poison := by
  simp [worldApply,prepareApply,h,permanent s flush h]

theorem publication (xs : List Event) (h : (first xs).isSome = true)
    (lifecycle : Bool) (g : Guards) (flush : List Event) :
    worldApply (run .ready xs).1 lifecycle = false ∧
    prepareApply (run .ready xs).1 g flush = .poison :=
  blocked _ ((refused_iff xs).mpr h) lifecycle g flush

#print axioms retained
#print axioms once
#print axioms fresh
#print axioms deferred
#print axioms completed
#print axioms permanent
#print axioms moved
#print axioms held
#print axioms history
#print axioms refused_iff
#print axioms exported
#print axioms reused
#print axioms entered
#print axioms blocked
#print axioms publication
end Fastpq.Security.DeployAttemptOwner
