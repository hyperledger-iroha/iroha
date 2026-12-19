import Iroha.Isi.Soracloud.AgentAutonomy

/-! # `RecordSoracloudAgentAutonomyExecution` -/

namespace Iroha.Isi.Soracloud.Agent.Execution

structure Args where
  apartment : Nat
  run : Nat
  process : Nat
  succeeded : Bool
  hasError : Bool
  /-- Service, version and handler, populated together. -/
  context : Option (Nat × Nat × Nat)
  receipt : Option Nat
  journal : Bool
  checkpoint : Bool
  /-- Single-signatory authority (audit signer). -/
  single : AccountId → Bool
  fmtOk : Bool

/-- Outcome shape of the arguments and of `validate_autonomy_execution_attribution`. -/
def shapeOk (x : Args) : Bool :=
  x.succeeded == !x.hasError && x.journal &&
  (if x.succeeded then x.receipt.isSome && x.checkpoint && x.context.isSome
   else x.receipt.isNone && !x.checkpoint)

/-- This run already has an authoritative outcome. -/
def executed (s : State) (apartment run : Nat) : Bool :=
  s.agents.events.any fun e => e.action == .runExecuted && e.apartment == apartment &&
    e.run == some run

/-- The referenced receipt is a prior local read of the named service revision and handler, bound to
no other execution. -/
def receiptOk (s : State) (x : Args) (n : Nat) : Bool :=
  match x.receipt with
  | none => true
  | some id =>
    match s.svc.receipts id with
    | none => false
    | some r => x.succeeded && r.mailbox.isNone && decide (r.emitted < n) &&
        x.context == some (r.service, r.version, r.handler) &&
        !s.agents.events.any (·.receipt == some r.id)

def ev (s : State) (r : Apartment) (x : Args) (n : Nat) : AgentEvent :=
  { event s r .runExecuted n with requestId := some x.run, run := some x.run, receipt := x.receipt }

def after (s : State) (r : Apartment) (x : Args) (n : Nat) : State :=
  s.commitAgent (r.touch n) (ev s r x n)

def exec (a : AccountId) (x : Args) : Prog State Unit := do
  requirePerm a manage
  require (x.fmtOk && decide (0 < x.process)) .malformed
  let w ← view
  let n ← expect w.fam.next .policy
  let r ← expect (w.fam.agents.apartments x.apartment) .notFound
  let u ← expect (r.runs.find? (·.id == x.run)) .notFound
  require (r.process == x.process && u.process == x.process) .policy
  require (!executed w.fam x.apartment x.run) .alreadyExists
  require (receiptOk w.fam x n) .policy
  require (x.single a && shapeOk x) .malformed
  require (accepts (r.touch n) (ev w.fam r x n)) .malformed
  setFam (after w.fam r x n)

def Step (a : AccountId) (x : Args) (w w' : W) : Prop :=
  w.authz.holds a manage = true ∧ x.fmtOk = true ∧ 0 < x.process ∧
  ∃ n, w.fam.next = some n ∧ ∃ r, w.fam.agents.apartments x.apartment = some r ∧
  ∃ u, r.runs.find? (·.id == x.run) = some u ∧ r.process = x.process ∧ u.process = x.process ∧
  executed w.fam x.apartment x.run = false ∧ receiptOk w.fam x n = true ∧ x.single a = true ∧
  shapeOk x = true ∧ accepts (r.touch n) (ev w.fam r x n) = true ∧
  w' = { w with fam := after w.fam r x n }

theorem ok (a x) (w w' : W) : (exec a x).run w = .ok ((), w') ↔ Step a x w w' := by
  isi_ok [exec, Step]
theorem within (a x) : (exec a x).Within Effects.tables := by unfold exec; effects
theorem authority {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w.authz.holds a manage = true := ((ok ..).1 h).1

/-- The outcome is recorded once, for a run approved by the current process generation. -/
theorem records {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) (hk : Keyed w.fam) :
    executed w.fam x.apartment x.run = false ∧ executed w'.fam x.apartment x.run = true ∧
      (∃ r u, w.fam.agents.apartments x.apartment = some r ∧ u ∈ r.runs ∧ u.id = x.run ∧
        u.process = r.process) ∧ w'.fam.seq = w.fam.seq + 1 := by
  obtain ⟨_, _, _, n, hn, r, hr, u, hu, h1, h2, he, _, _, _, _, rfl⟩ := (ok ..).1 h
  refine ⟨he, ?_, ⟨r, u, hr, List.mem_of_find?_eq_some hu, by simpa using List.find?_some hu,
    h2.trans h1.symm⟩, (State.next_eq hn).2⟩
  show ((ev w.fam r x n) :: w.fam.agents.events).any _ = true
  rw [List.any_cons]
  simp [ev, event, hk _ _ hr]

theorem no_replay {a a' x y} {w w' w'' : W} (h : (exec a x).run w = .ok ((), w'))
    (hk : Keyed w.fam) (e1 : y.apartment = x.apartment) (e2 : y.run = x.run) :
    (exec a' y).run w' ≠ .ok ((), w'') := by
  intro h2
  have h1 := (records h hk).2.1
  obtain ⟨_, _, _, _, _, _, _, _, _, _, _, he, _⟩ := (ok ..).1 h2
  rw [e1, e2, h1] at he; cases he

/-- A receipt backs at most one execution. -/
theorem receipt_once {a a' x y id} {w w' w'' : W} (h : (exec a x).run w = .ok ((), w'))
    (hx : x.receipt = some id) (hid : ∀ r, w.fam.svc.receipts id = some r → r.id = id)
    (hy : y.receipt = some id) : (exec a' y).run w' ≠ .ok ((), w'') := by
  intro h2
  obtain ⟨_, _, _, n, _, r, _, _, _, _, _, _, hrc, _, _, _, rfl⟩ := (ok ..).1 h
  obtain ⟨_, _, _, _, _, _, _, _, _, _, _, _, hrc2, _⟩ := (ok ..).1 h2
  unfold receiptOk at hrc2
  rw [hy] at hrc2
  split at hrc2
  · rename_i q; cases q
  · rename_i id' q; cases q
    split at hrc2
    · cases hrc2
    · rename_i rc hrc'
      have hrid := hid rc hrc'
      simp only [Bool.and_eq_true, Bool.not_eq_true'] at hrc2
      have hn := hrc2.2
      rw [show (State.agents (World.fam { w with fam := after w.fam r x n })).events =
        ev w.fam r x n :: w.fam.agents.events from rfl, List.any_cons] at hn
      simp [ev, hx, hrid] at hn

end Iroha.Isi.Soracloud.Agent.Execution
