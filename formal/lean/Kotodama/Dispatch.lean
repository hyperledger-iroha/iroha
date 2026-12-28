import Kotodama.NativeGas

/-!
# Reserved syscall dispatch

This model follows execute_reserved_syscall in ivm/src/ivm.rs and the trace custody
checks in ivm/register_logging.rs. It starts after SCALL, policy and event admission
and preparation of the host register log. Assume reserved metering, no staged context,
an empty reserve, and post-opcode gas v ≤ cap ≤ 2^64 − 1. The host supplies the quote
q and actual cost a. Preparation has no side effects. Execution does not move spendable
gas or the limit independently. A trap carries the optional cost from split_metered.
A local refusal preserves its owner and has no completed VM verdict.

The caller supplies the logger state, recorder refusal and privacy decisions. The
privacy predicates describe an ordinary ZK signature with an output-only register.
Some modeled combinations are fault injections. Reachability and ABI correspondence
are separate obligations. Assume unwind mode, successful masking and scrubbing, no
second failure during cleanup or delta recording, and no panic outside the callbacks.
A resumed callback panic restores the saved output window. This makes no claim about
aborts, memory, other host effects, proof publication or ledger settlement.
-/
namespace Kotodama.Dispatch
open Kotodama.NativeGas

inductive Reply
  | ok (gas : Nat)
  | trap (gas : Option Nat)
  | deferHost (owner : Nat)
  deriving Repr, DecidableEq

inductive Exit
  | success | trap | privacy | outOfGas | trace | capture
  | deferred (owner : Nat)
  | exceeded (quoted actual : Nat)
  | unwind
  deriving Repr, DecidableEq

inductive Window
  | original | cleared | attempted
  deriving Repr, DecidableEq

/-- Missing isolation while a logger is active differs from an inconsistent
owner. The supplied fault matters only if dispatch reaches its gate. -/
inductive Logger
  | off | active | noPrepareShell | badPrepareShell | prepareRestore
  | noBodyShell | badBodyShell | bodyRestore
  deriving Repr, DecidableEq

/-- The window tracks only saved output registers. The attempted phase covers
a body that may have written no values. recordChanges means the VM called the
delta recorder. scrub means a full trace scrub, excluding detached-shell cleanup. -/
structure Record where
  reason : Exit
  remaining : Nat
  reserve : Nat
  callbacks : Nat
  window : Window
  recordChanges : Bool
  scrub : Bool
  deriving Repr, DecidableEq

/-- An internal balance can survive an unfinished attempt. Only a successful
call or a deterministic VM failure has a completed result here. -/
def completed (o : Record) : Option Result :=
  match o.reason with
  | .success => some ⟨o.remaining, .success⟩
  | .trap | .privacy | .outOfGas => some ⟨o.remaining, .trap⟩
  | _ => none

/-- A previous local host refusal outranks trace restoration failure.
The identity of such an owner is represented by an opaque token. -/
def first : Reply → Exit
  | .deferHost owner => .deferred owner
  | _ => .trace

def recorded (l : Logger) : Bool :=
  l == .active

/-- Neither recorder refusal nor insufficient gas changes the balance. -/
def debit (v q : Nat) (recorderRefuses : Bool) : Option Exit :=
  if v < q then some .outOfGas
  else if recorderRefuses then some .capture
  else none

def charged (cap v q a : Nat) (recording privateOutput : Bool) (cause : Exit) : Record :=
  let settled := settle cap v q a (cause == .success)
  let verdict :=
    if q < a then Exit.exceeded q a
    else if cause == .success && privateOutput then .privacy
    else cause
  ⟨verdict, settled.balance, 0, 2, .attempted, recording, false⟩

def bill (cap v q : Nat) (recording privateOutput : Bool) : Reply → Record
  | .ok a => charged cap v q a recording privateOutput .success
  | .trap price => charged cap v q (price.getD q) recording privateOutput .trap
  | .deferHost owner => charged cap v q q recording privateOutput (.deferred owner)

/-- Entered only after the quote was debited. A callback with no reply unwinds. -/
def execute (cap v q : Nat) (l : Logger) (body : Option Reply) (privateOutput : Bool) : Record :=
  if l == .noBodyShell || l == .badBodyShell then
    ⟨.trace, v - q, 0, 1, .cleared, false, l == .badBodyShell⟩
  else match body with
    | none => ⟨.unwind, v - q, 0, 2, .original, false, true⟩
    | some b =>
      if l == .bodyRestore then ⟨first b, v - q, 0, 2, .attempted, false, true⟩
      else bill cap v q (recorded l) privateOutput b

def refused (v : Nat) (why : Exit) : Record :=
  ⟨why, v, 0, 1, .original, false, false⟩

/-- Unlike an unmetered refusal, a metered preparation trap invokes the
debit path even when the reported cost is zero. -/
def prepared (cap v : Nat) (l : Logger) (packet privateOutput : Bool)
    (body : Option Reply) : Reply → Record
  | .ok q =>
    match debit v q packet with
    | some why => refused v why
    | none => execute cap v q l body privateOutput
  | .trap none => refused v .trap
  | .trap (some a) =>
    match debit v a packet with
    | some why => refused v why
    | none => refused (prepareError v (some a)).balance .trap
  | .deferHost owner => refused v (.deferred owner)

/-- Privacy rejection, then preparation isolation, callback, log restoration,
then the optional debit. Early isolation errors leave the window cleared.
The packet flag means the optional capture recorder refuses an attempted debit.
A missing callback reply represents unwinding. -/
def run (cap v : Nat) (privateInput : Bool) (l : Logger) (packet : Bool)
    (prep body : Option Reply) (privateOutput : Bool) : Record :=
  if privateInput then ⟨.privacy, v, 0, 0, .original, false, false⟩
  else if l == .noPrepareShell || l == .badPrepareShell then
    ⟨.trace, v, 0, 0, .cleared, false, l == .badPrepareShell⟩
  else match prep with
    | none => ⟨.unwind, v, 0, 1, .original, false, true⟩
    | some p =>
      if l == .prepareRestore then ⟨first p, v, 0, 1, .cleared, false, true⟩
      else prepared cap v l packet privateOutput body p

variable {cap v q a : Nat} (packet privateOutput : Bool) (prep body : Option Reply)

theorem privacy_early (l : Logger) :
    run cap v true l packet prep body privateOutput =
      ⟨.privacy, v, 0, 0, .original, false, false⟩ := by rfl

theorem prepare_isolation :
    run cap v false .noPrepareShell packet prep body privateOutput =
      ⟨.trace, v, 0, 0, .cleared, false, false⟩ ∧
    run cap v false .badPrepareShell packet prep body privateOutput =
      ⟨.trace, v, 0, 0, .cleared, false, true⟩ := by exact ⟨rfl, rfl⟩

theorem prepare_unwind (l : Logger) (has : l ≠ .noPrepareShell) (ok : l ≠ .badPrepareShell) :
    run cap v false l packet none body privateOutput =
      ⟨.unwind, v, 0, 1, .original, false, true⟩ := by
  cases l <;> first | rfl | contradiction

theorem priority (owner n : Nat) (cost : Option Nat) :
    first (.deferHost owner) = .deferred owner ∧ first (.trap cost) = .trace ∧
      first (.ok n) = .trace := by exact ⟨rfl, rfl, rfl⟩

theorem prepare_restore (p : Reply) :
    run cap v false .prepareRestore packet (some p) body privateOutput =
      ⟨first p, v, 0, 1, .cleared, false, true⟩ := by rfl

theorem prepare_local (l : Logger) (owner : Nat) :
    prepared cap v l packet privateOutput body (.deferHost owner) =
      ⟨.deferred owner, v, 0, 1, .original, false, false⟩ := by rfl

theorem prepare_unmetered (l : Logger) :
    prepared cap v l packet privateOutput body (.trap none) =
      ⟨.trap, v, 0, 1, .original, false, false⟩ := by rfl

theorem refused_exact (why : Exit) :
    refused v why = ⟨why, v, 0, 1, .original, false, false⟩ := by rfl

theorem insufficient (l : Logger) (short : v < q) :
    prepared cap v l packet privateOutput body (.ok q) = refused v .outOfGas ∧
    prepared cap v l packet privateOutput body (.trap (some q)) = refused v .outOfGas := by
  simp [prepared, debit, short]

theorem recorder_refused (l : Logger) (fits : q ≤ v) :
    prepared cap v l true privateOutput body (.ok q) = refused v .capture ∧
    prepared cap v l true privateOutput body (.trap (some q)) = refused v .capture := by
  simp [prepared, debit, Nat.not_lt.mpr fits]

theorem prepare_metered (l : Logger) (fits : a ≤ v) :
    prepared cap v l false privateOutput body (.trap (some a)) =
      ⟨.trap, v - a, 0, 1, .original, false, false⟩ := by
  simp [prepared, debit, refused, prepareError, Nat.not_lt.mpr fits]

theorem quote_debited (l : Logger) (fits : q ≤ v) :
    prepared cap v l false privateOutput body (.ok q) = execute cap v q l body privateOutput := by
  simp [prepared, debit, Nat.not_lt.mpr fits]

theorem body_isolation :
    execute cap v q .noBodyShell body privateOutput =
      ⟨.trace, v - q, 0, 1, .cleared, false, false⟩ ∧
    execute cap v q .badBodyShell body privateOutput =
      ⟨.trace, v - q, 0, 1, .cleared, false, true⟩ := by exact ⟨rfl, rfl⟩

theorem body_unwind (l : Logger) (has : l ≠ .noBodyShell) (ok : l ≠ .badBodyShell) :
    execute cap v q l none privateOutput =
      ⟨.unwind, v - q, 0, 2, .original, false, true⟩ := by
  cases l <;> first | rfl | contradiction

theorem body_restore (b : Reply) :
    execute cap v q .bodyRestore (some b) privateOutput =
      ⟨first b, v - q, 0, 2, .attempted, false, true⟩ := by rfl

theorem records (b : Reply) :
    execute cap v q .active (some b) privateOutput = bill cap v q true privateOutput b ∧
    execute cap v q .off (some b) privateOutput = bill cap v q false privateOutput b := by
  exact ⟨rfl, rfl⟩

variable (recording : Bool)

theorem overrun (fits : q ≤ v) (excess : q < a) :
    bill cap v q recording privateOutput (.ok a) =
      ⟨.exceeded q a, 0, 0, 2, .attempted, recording, false⟩ ∧
    bill cap v q recording privateOutput (.trap (some a)) =
      ⟨.exceeded q a, 0, 0, 2, .attempted, recording, false⟩ := by
  simp [bill, charged, settle, excess, Nat.not_lt.mpr fits]

theorem charged_return (inside : v ≤ cap) (valid : cap ≤ ceiling) (fits : q ≤ v) (paid : a ≤ q) :
    bill cap v q recording privateOutput (.ok a) =
      ⟨if privateOutput then .privacy else .success, v - a, 0, 2, .attempted, recording, false⟩ := by
  simp [bill, charged, refund inside valid fits paid, Nat.not_lt.mpr paid]

theorem charged_trap (inside : v ≤ cap) (valid : cap ≤ ceiling) (fits : q ≤ v) (paid : a ≤ q) :
    bill cap v q recording privateOutput (.trap (some a)) =
      ⟨.trap, v - a, 0, 2, .attempted, recording, false⟩ := by
  simp [bill, charged, refund inside valid fits paid, Nat.not_lt.mpr paid]

theorem unmetered (inside : v ≤ cap) (valid : cap ≤ ceiling) (fits : q ≤ v) :
    bill cap v q recording privateOutput (.trap none) =
      ⟨.trap, v - q, 0, 2, .attempted, recording, false⟩ := by
  simp [bill, charged, refund inside valid fits (Nat.le_refl q)]

theorem body_local (inside : v ≤ cap) (valid : cap ≤ ceiling) (fits : q ≤ v) (owner : Nat) :
    bill cap v q recording privateOutput (.deferHost owner) =
      ⟨.deferred owner, v - q, 0, 2, .attempted, recording, false⟩ := by
  simp [bill, charged, refund inside valid fits (Nat.le_refl q)]

theorem completed_success (r : Record) (balance : Nat) :
    completed r = some ⟨balance, .success⟩ ↔ r.reason = .success ∧ balance = r.remaining := by
  cases e : r.reason <;> simp [completed, e, eq_comm]

theorem completed_trap (r : Record) (balance : Nat) :
    completed r = some ⟨balance, .trap⟩ ↔
    (r.reason = .trap ∨ r.reason = .privacy ∨ r.reason = .outOfGas) ∧ balance = r.remaining := by
  cases e : r.reason <;> simp [completed, e, eq_comm]

theorem verdict (r : Record) :
    completed r = none ↔ r.reason = .trace ∨ r.reason = .capture ∨ r.reason = .unwind ∨
      (∃ owner, r.reason = .deferred owner) ∨ (∃ x y, r.reason = .exceeded x y) := by
  cases e : r.reason <;> simp [completed, e]

def Safe (v : Nat) (o : Record) : Prop := o.reserve = 0 ∧ o.remaining ≤ v

theorem bill_safe (b : Reply) : Safe v (bill cap v q recording privateOutput b) := by
  have h (a : Nat) (ok : Bool) : (settle cap v q a ok).balance ≤ v := by
    unfold settle
    split
    · exact Nat.le_refl _
    split <;> simp <;> omega
  cases b <;> simp [Safe, bill, charged, h]

theorem execute_safe (l : Logger) : Safe v (execute cap v q l body privateOutput) := by
  unfold execute
  split
  · exact ⟨rfl, Nat.sub_le ..⟩
  · cases body with
    | none => exact ⟨rfl, Nat.sub_le ..⟩
    | some b =>
      simp only
      split
      · exact ⟨rfl, Nat.sub_le ..⟩
      · exact bill_safe ..

theorem prepared_safe (l : Logger) (p : Reply) :
    Safe v (prepared cap v l packet privateOutput body p) := by
  cases p with
  | ok q =>
    simp only [prepared]
    cases debit v q packet
    · exact execute_safe ..
    · exact ⟨rfl, Nat.le_refl _⟩
  | trap a =>
    cases a with
    | none => exact ⟨rfl, Nat.le_refl _⟩
    | some a =>
      simp only [prepared]
      cases debit v a packet
      · exact ⟨rfl, by simp [refused, prepareError]; split <;> omega⟩
      · exact ⟨rfl, Nat.le_refl _⟩
  | deferHost => exact ⟨rfl, Nat.le_refl _⟩

theorem run_safe (l : Logger) (privateInput : Bool) :
    Safe v (run cap v privateInput l packet prep body privateOutput) := by
  unfold run
  split
  · exact ⟨rfl, Nat.le_refl _⟩
  split
  · exact ⟨rfl, Nat.le_refl _⟩
  cases prep with
  | none => exact ⟨rfl, Nat.le_refl _⟩
  | some p =>
    simp only
    split
    · exact ⟨rfl, Nat.le_refl _⟩
    · exact prepared_safe ..

/-- A fault at a later gate cannot alter a preparation debit or its failure. -/
theorem before_body (l : Logger) (p : Reply)
    (missing : l ≠ .noPrepareShell) (bad : l ≠ .badPrepareShell) (restore : l ≠ .prepareRestore) :
    run cap v false l packet (some p) body privateOutput =
      prepared cap v l packet privateOutput body p := by
  cases l <;> first | rfl | contradiction

theorem clean_dispatch (l : Logger) (healthy : l = .off ∨ l = .active) (p : Reply) :
    run cap v false l packet (some p) body privateOutput =
      prepared cap v l packet privateOutput body p := by
  rcases healthy with rfl|rfl <;> rfl

/-- A post-settlement privacy trap changes the return kind without revoking the refund. -/
theorem end_to_end (inside : v ≤ cap) (valid : cap ≤ ceiling) (fits : q ≤ v) (paid : a ≤ q) :
    run cap v false .active false (some (.ok q)) (some (.ok a)) privateOutput =
      ⟨if privateOutput then .privacy else .success, v - a, 0, 2, .attempted, true, false⟩ := by
  rw [clean_dispatch _ _ _ _ (.inr rfl), quote_debited _ _ _ fits, (records _ _).1]
  exact charged_return _ _ inside valid fits paid

/-- On a competing body trace failure a prior host owner survives. An unmetered
local result is not an executed trap even though the internal debit remains. -/
theorem refused_restore (owner : Nat) (fits : q ≤ v) :
    let r := run cap v false .bodyRestore false (some (.ok q))
      (some (.deferHost owner)) privateOutput
    r.reason = .deferred owner ∧ completed r = none ∧ r.remaining = v - q ∧ r.reserve = 0 := by
  simp [run, prepared, debit, Nat.not_lt.mpr fits, execute, first, completed]

theorem caught (fits : q ≤ v) :
    run cap v false .active false (some (.ok q)) none privateOutput =
      ⟨.unwind, v - q, 0, 2, .original, false, true⟩ := by
  rw [clean_dispatch _ _ _ _ (.inr rfl), quote_debited _ _ _ fits]
  rfl

/-- Independent VM outcomes at v = 17. Include both a zero metered debit and
an absent debit, competing local refusals, unwind and post-refund privacy traps. -/
theorem checked :
    let grant := some (Reply.ok 8)
    let ok := some (Reply.ok 3)
    let localError := some (Reply.deferHost 42)
    let call := run 17 17 false
    run 17 17 true .active false grant ok false =
      ⟨.privacy, 17, 0, 0, .original, false, false⟩ ∧
    call .badPrepareShell false grant ok false =
      ⟨.trace, 17, 0, 0, .cleared, false, true⟩ ∧
    call .prepareRestore false localError ok false =
      ⟨.deferred 42, 17, 0, 1, .cleared, false, true⟩ ∧
    call .active true none ok false =
      ⟨.unwind, 17, 0, 1, .original, false, true⟩ ∧
    call .off true (some (.trap none)) ok false =
      ⟨.trap, 17, 0, 1, .original, false, false⟩ ∧
    call .active false (some (.trap (some 7))) ok false =
      ⟨.trap, 10, 0, 1, .original, false, false⟩ ∧
    call .off true (some (.trap (some 0))) ok false =
      ⟨.capture, 17, 0, 1, .original, false, false⟩ ∧
    call .off true (some (.ok 18)) ok false =
      ⟨.outOfGas, 17, 0, 1, .original, false, false⟩ ∧
    call .badBodyShell true grant ok false =
      ⟨.capture, 17, 0, 1, .original, false, false⟩ ∧
    call .badBodyShell false grant ok false =
      ⟨.trace, 9, 0, 1, .cleared, false, true⟩ ∧
    call .active false grant none false =
      ⟨.unwind, 9, 0, 2, .original, false, true⟩ ∧
    call .bodyRestore false grant localError false =
      ⟨.deferred 42, 9, 0, 2, .attempted, false, true⟩ ∧
    call .active false grant localError false =
      ⟨.deferred 42, 9, 0, 2, .attempted, true, false⟩ ∧
    call .active false grant grant false =
      ⟨.success, 9, 0, 2, .attempted, true, false⟩ ∧
    call .active false grant ok true =
      ⟨.privacy, 14, 0, 2, .attempted, true, false⟩ ∧
    call .active false grant (some (.trap (some 3))) true =
      ⟨.trap, 14, 0, 2, .attempted, true, false⟩ ∧
    call .off false grant (some (.trap (some 9))) false =
      ⟨.exceeded 8 9, 0, 0, 2, .attempted, false, false⟩ ∧
    completed (call .off true grant ok false) = none ∧
    completed (call .off false grant ok false) = some ⟨14, .success⟩ ∧
    completed (call .off false grant (some (.trap none)) false) = some ⟨9, .trap⟩ := by
  decide

end Kotodama.Dispatch
