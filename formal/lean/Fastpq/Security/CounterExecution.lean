import Fastpq.Security.CounterMachine

/-! Symbolic execution of the work updates. Each block loads the live
slots at its own stack offsets. The result is inspected after the last
store. The block inputs model normal returns by intervening callees. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn authenticate(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_tree(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn check_chains(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(
-- Rust: crates/fastpq_prover/src/backend/merkle_multiproof.rs::struct MultiproofWork {

namespace Fastpq.Security.CounterExecution
open CounterImage CounterMachine
open ReportMachine (Value Memory State setReg store)
open ReportExecution (wrap)
set_option maxRecDepth 16384
set_option maxHeartbeats 8500000

def blank : Memory := fun _ _ => .absent
def start (m : Memory) : State := setReg {mem := m} 8 (.ptr .result 0)
def put (m : Memory) (addr n : Nat) := store m .stack addr (.num n)
def read (s : State) (off : Nat) := s.mem .stack off
def number : Value → Option Nat
  | .num n => some n
  | _ => none

structure Tuple where
  tag : Value
  payload : Option (List Nat)

def output (n : Nat) (s : State) : Tuple :=
  ⟨s.mem .result 0,ReportExecution.words s .result 8 n⟩

def tuple (pad : UInt64) (fields : List Nat) : Tuple :=
  ⟨ReportTry.tagWord .absent pad,some fields⟩

def merkle (pad : UInt64) (leaves siblings parents width : Nat) :=
  let m := store (store blank .stack 0x30 (.ptr .result 0)) .stack 0x60 (.ptr .stack 0x1d0)
  let w := put (put (put (put m 0x90 leaves) 0x98 siblings) 0xa0 parents) 0xa8 width
  execute tree pad 95 {mem := w} (output 1)

theorem parent_field (pad : UInt64) (l s p w : Nat) :
    merkle pad l s p w = some (tuple pad [p]) := by rfl

def beginPair (p : Nat) :=
  let initial := (execute save 0 6 (start blank) (·.mem)).getD blank
  execute row 0 125 {mem := put initial 0x338 p} (fun s => (read s 0x170,read s 0x328))

theorem pair_spills (p : Nat) :
    beginPair p = some (.ptr .result 0,.num p) := by rfl

def middle (l p l' p' : Nat) : State :=
  let m := put (put blank 0x328 p) 0x628 p'
  {mem := put (put m 0x1b0 l) 0x4a0 l'}

def totals (s : State) := (read s 0x90,read s 0x328)

theorem middle_trace (l p l' p' : Nat) :
    observe quotient 0 278 (middle l p l' p') totals =
      some ([decide (wrap p p' < p),decide (wrap l l' < l)],(.num (wrap l l'),.num (wrap p p'))) := by
  rfl

def lastPair (l p t : Nat) : State :=
  let m := store blank .stack 0x170 (.ptr .result 0)
  {mem := put (put (put m 0x90 l) 0x328 p) 0x9d8 t}

theorem pair_trace (pad : UInt64) (l p t : Nat) :
    observe finishPair pad 449 (lastPair l p t) (output 2) =
      some ([decide (wrap p t < p),decide (wrap l 1 < l)],tuple pad [wrap l 1,wrap p t]) := by
  rfl

structure Counts where
  checks : Nat
  leaves : Nat
  parents : Nat
  deriving DecidableEq, Repr

def pointers : Memory :=
  store (store (store blank .stack 0x360 (.ptr .stack 0x9ee0))
    .stack 0x368 (.ptr .stack 0xb9c8)) .stack 0x370 (.ptr .result 0)

def startWalk :=
  (execute spills 0 18 (start blank) (·.mem)).bind fun m =>
    execute CounterImage.clear 0 165 {mem := m} (fun s =>
      (read s 0x360,read s 0x368,read s 0x370,read s 0xa1a8,read s 0xa1b0,read s 0xa1b8))

theorem zeroed : startWalk = some
    (.ptr .stack 0x9ee0,.ptr .stack 0xb9c8,.ptr .result 0,.num 0,.num 0,.num 0) := by rfl

def walk (c : Counts) : State :=
  {mem := put (put (put pointers 0xa1a8 c.checks) 0xa1b0 c.leaves) 0xa1b8 c.parents}

def readCounts (s : State) : Option Counts := do
  return ⟨← number (read s 0xa1a8),← number (read s 0xa1b0),← number (read s 0xa1b8)⟩

theorem increment_trace (c : Counts) :
    observe increment 0 952 (walk c) readCounts =
      some ([decide (wrap c.checks 1 < c.checks)],some {c with checks := wrap c.checks 1}) := by
  rfl

def layer (c : Counts) (l p : Nat) : State :=
  {mem := put (put (walk c).mem 0xb900 p) 0xa618 l}

theorem layer_trace (c : Counts) (l p : Nat) :
    observe CounterImage.round 0 693 (layer c l p) readCounts =
      some ([decide (wrap c.parents p < c.parents),decide (wrap c.leaves l < c.leaves)],
        some ⟨c.checks,wrap c.leaves l,wrap c.parents p⟩) := by
  rfl

def finishWalk (pad : UInt64) (c : Counts) :=
  execute CounterImage.result pad 347 (walk c) (output 3)

theorem triple_trace (pad : UInt64) (c : Counts) :
    finishWalk pad c = some (tuple pad [c.checks,c.leaves,c.parents]) := by rfl

end Fastpq.Security.CounterExecution
