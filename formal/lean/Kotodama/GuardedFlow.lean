import Kotodama.FlowBudget
import Kotodama.GuardedWords

/-! # A checked graph for two calls and a shared error path

The Rust test `terminal_abort_tail_shared_by_two_guards_has_a_checked_gas_limit`
compares every admitted word and every suffix price with `GuardedWords`. Here
the kernel reconstructs the edges independently of the exported prices.
Word zero is a dead HALT. All edges from the priced fragment must stay within it.

This is a finite instance. The input is already admitted and its frame and
envelope sizes, numeric gas schedule, terminal host behavior and trace fidelity
are hypotheses. The theorem requires a local bound at each executed step.
It makes no assertion about a different image, or about argument preparation,
ledger publication, or fees. -/

namespace Kotodama.GuardedFlow
open FlowBudget GuardedWords

/-- Table validation visits each numeric node and charges its pointer envelope. -/
def numericSlot : Nat := 1 + 8 + (16 + 7 + 32 + 1048576)

/-- One argument and one result, a 16-byte frame and one result bitmap byte. -/
def privateFrame : Nat := 2 * numericSlot + 2 + 1

/-- Two arguments and one result, an 80-byte frame, one result bitmap byte
and one word for host result allocation. -/
def rootFrame : Nat := 3 * numericSlot + 10 + 1 + 8

/-- Offsets use word units relative to the current PC. Reject underflow. -/
def destination (pc word bits : Nat) : Option Nat :=
  let width := 2 ^ bits
  let field := word % width
  if field * 2 < width then some (pc + field)
  else if width ≤ pc + field then some (pc + field - width)
  else none

/-- Local gas includes the opcode. Normal completion of CONTRACT_ABORT
terminates the invocation. Invalid arguments trap before the next word. -/
def decode (pc word : Nat) : Option (Flow × Nat) := do
  let op := word / 16777216
  let next := Flow.next (pc + 1)
  if word == 0x48004000 then return (.ret, 2)
  if word == 0x60000004 then return (.ret, 5 + 16 + 65536)
  if word == 0x600000e0 then return (next, 5 + 16 + 1048576)
  if word == 0x60010105 then return (next, 5 + 2116)
  if word == 0x6001010d || word == 0x6001010f then return (next, 5 + 2044)
  if op == 0x40 || op == 0x41 then
    let target ← destination pc word 14
    return (.branch (pc + 1) target, 1)
  if op == 0x46 then
    let target ← destination pc word 19
    match word / 524288 % 32 with
    | 0 => return (.next target, 2)
    | 1 =>
      guard (target == 1)
      return (.call target (pc + 1), 2 + privateFrame)
    | _ => none
  else if op == 0x30 || op == 0x31 then return (next, 3)
  else if op == 0x20 || op == 0x23 || op == 0x34 || op == 0x35 then return (next, 1)
  else none

def instruction (pc : Nat) : Option (Flow × Nat) :=
  rows[pc]?.bind (fun pair => decode pc pair.1)

def code (pc : Nat) : Flow := ((instruction pc).getD (.ret, 0)).1
def own (pc : Nat) : Nat := ((instruction pc).getD (.ret, 0)).2
def table (pc : Nat) : Nat := (rows[pc]?.getD (0, 0)).2

def priced (pc : Nat) : Bool := pc != 0 && decide (pc < rows.size) && (instruction pc).isSome

def targets : Flow → Bool
  | .ret => true
  | .next i => priced i
  | .branch i j | .call i j => priced i && priced j

/-- The maximum price alone cannot detect a missing cheaper branch.
Require the reviewed targets at every PC independently of the recurrence. -/
def shape (pc : Nat) : Bool :=
  match pc, code pc with
  | 31, .branch 32 84 | 36, .branch 37 40 | 43, .branch 44 89 | 48, .branch 49 52 => true
  | 39, .next 94 | 51, .next 94 | 88, .next 34 | 93, .next 46 => true
  | 57, .call 1 58 | 64, .call 1 65 => true
  | 0, .ret | 16, .ret | 83, .ret | 99, .ret => true
  | i, .next n =>
      ![0, 16, 31, 36, 39, 43, 48, 51, 57, 64, 83, 88, 93, 99].contains i && n == i + 1
  | _, _ => false

set_option maxHeartbeats 4000000 in
/-- Check every word. Only the unentered first word may lack a price. -/
theorem checked : ∀ i : Fin rows.size,
    table i = own i + rest table (code i) ∧
    table i ≤ 18446744073709551615 ∧ targets (code i) = true ∧ shape i = true ∧
    (i.val = 0 ∨ priced i = true) := by
  decide

theorem closed : Closed code own table := by
  intro i
  by_cases h : i < rows.size
  · exact (checked ⟨i, h⟩).1
  · have off : rows[i]? = none := Array.getElem?_eq_none (Nat.le_of_not_gt h)
    simp [table, code, own, instruction, off, rest]

theorem bound {enter body leave : Plan}
    (checks : (FlowBudget.measure enter).reserve + (FlowBudget.measure leave).reserve ≤ rootFrame)
    (trace : FlowBudget.Trace code own 17 body) :
    FlowBudget.Fits (FlowBudget.measure (frame enter body leave)) 7355221 := by
  have price : rootFrame + table 17 = 7355221 := by decide
  rw [← price]
  exact frame_price checks (FlowBudget.path closed trace)

/-- A trace justified only by net debits yields no peak funding claim. -/
theorem net_bound {enter body leave : Plan}
    (checks : (FlowBudget.measure enter).spend + (FlowBudget.measure leave).spend ≤ rootFrame)
    (trace : FlowBudget.Trace code own 17 (debits body)) :
    (FlowBudget.measure (frame enter body leave)).spend ≤ 7355221 := by
  have result : FlowBudget.Fits (FlowBudget.measure (debits (frame enter body leave))) 7355221 := by
    apply bound (enter := debits enter) (leave := debits leave) _ trace
    rw [net_exact, net_exact]
    exact checks
  rw [net_exact] at result
  exact result.2

example : (decode 99 0x60000004).isSome = true ∧ own 99 = 65557 ∧ table 99 = 65557 := by decide
example : destination 1 0x4607fffe 19 = none := by decide
example : destination 57 0x460fffc8 19 = some 1 := by decide
example : (decode 57 0x460fffc9).isSome = false := by decide
example : (decode 99 0x48004001).isSome = false := by decide
example : targets (.next 100) = false ∧ targets (.call 0 1) = false := by decide
example : rootFrame + table 17 > 7355220 := by decide

end Kotodama.GuardedFlow
