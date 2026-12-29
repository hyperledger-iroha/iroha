import Fastpq.Security.BodyImage

/-! Normal control flow inside verify_committed's closure, verify_decoded
and verify_bound. The five work-counter overflow checks remain visible.
The call interface supplies typed results. The interpreter checks which call
is live when a branch consumes its tag and which value reaches RET. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_committed(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_decoded(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn fields(

namespace Fastpq.Security.BodyMachine
open BodyDecoder BodyImage MirTranslation
set_option maxRecDepth 16384
set_option maxHeartbeats 30000000

inductive Tag where
  | operand (s : Site)
  | branched (s : Site)
  | pointer
  | empty

structure State where
  pc : Nat := 0
  fillBytes : Nat := 0
  iteration : Nat := 0
  addition : Nat := 0
  live : Tag := .empty
  output : Option Bit := none

inductive Transition where
  | goto (next : State)
  | branch (s : Site) (index : Nat) (yes no : State)
  | done (v : Bit)
  | fault

/-- A non-null zip result selects the loop body. Calls returning the
DecodedProof and composition vectors use the reserved all-ones niche.
The other Try branches compare the low u16 tag against 65535. -/
def niche : Site → Bool
  | .decoder | .ood => true
  | _ => false

def test (s : State) (pc dest : Nat) (kind : Bool) : Transition :=
  match s.live with
  | .branched k =>
    if niche k = kind then
      .branch k s.iteration {s with pc := pc+1,live := .empty} {s with pc := dest,live := .empty}
    else .fault
  | _ => .fault

/-- The table omits only data operations and calls with no control
result. Resume at the first retained instruction at or after the PC. -/
def step (p : Table) (s : State) : Transition :=
  match p.find? (fun x => s.pc ≤ x.1) with
  | none => .fault
  | some (i,op) =>
    let next := {s with pc := i+1}
    match op with
    | .jump k => .goto {s with pc := k}
    | .input k => .goto {next with live := .operand k}
    | .branch =>
      match s.live with
      | .operand k => .goto {next with live := .branched k}
      | _ => .fault
    | .forward k => .goto {next with output := some (.ask k s.iteration)}
    | .tag16 dest => test s i dest false
    | .niche dest => test s i dest true
    | .different dest =>
      match s.live with
      | .operand .dummy => .branch .dummy s.iteration next {s with pc := dest}
      | _ => .fault
    | .fill dest =>
      if s.fillBytes = 160 then .goto next
      else .goto {s with pc := dest,fillBytes := s.fillBytes+32}
    | .advance => .goto {next with live := .pointer,iteration := s.iteration+1}
    | .present dest =>
      match s.live with
      | .pointer => .goto {next with pc := if 32*s.iteration ≤ s.fillBytes then dest else i+1}
      | _ => .fault
    | .query dest => .branch .queries s.iteration {s with pc := dest} next
    | .carry dest => .branch .count s.addition {next with addition := s.addition+1} {s with pc := dest}
    | .result b => .goto {next with output := some (.lit b)}
    | .ret => match s.output with | some b => .done b | none => .fault
    | .trap | .invalid => .fault

def run (p : Table) (x : Inputs) : Nat → State → Option Bool
  | 0,_ => none
  | n+1,s =>
    match step p s with
    | .fault => none
    | .done b => some (b.eval x)
    | .goto a => run p x n a
    | .branch k i a b => run p x n (if x k i then a else b)

def lower (p : Table) : Nat → State → Tree
  | 0,_ => .stuck
  | n+1,s =>
    match step p s with
    | .fault => .stuck
    | .done b => .done b
    | .goto a => lower p n a
    | .branch k i a b => .test k i (lower p n a) (lower p n b)

theorem correct (p : Table) (x : Inputs) (n : Nat) (s : State) :
    run p x n s = (lower p n s).eval x := by
  induction n generalizing s with
  | zero => rfl
  | succ n ih =>
    rw [run,lower]
    cases step p s with
    | fault | done => rfl
    | goto => exact ih _
    | branch k i a b => cases e : x k i <;> simp [Tree.eval,e,ih]

def compileBody (t : Table) := lower t 512 {}
def interpret (base : Bases) (code : List Record) (x : Inputs) :=
  run (scan base 0 [] code) x 512 {}

theorem closure_tree :
    compileBody closureCode = tests [(.policy,0),(.decoder,0)] (result .decoded) := by rfl

theorem decoded_tree :
    compileBody decodedCode = tests [(.binding,0)] (result .bound) := by rfl

def arithmetic : Nat → Nat → Tree
  | 0,_ => accept
  | n+1,i => .test .count i (arithmetic n (i+1)) .stuck

def finalPath := tests finalChecks (arithmetic 5 0)

theorem bound_tree_checked :
    compileBody boundCode = tests initial (tests folds
      (.test .queries 6 (.test .queries 6 finalPath finalPath)
        (.test .queries 6 reject reject))) := by rfl

end Fastpq.Security.BodyMachine
