import Fastpq.Security.ConcreteAir

/-! Load the Rust compiler's graph and ungrouped phase table into the
same typed program used by the verifier. Compare every register and every
output slot with the native scratch evaluator. -/

open Fastpq.Security.ConcreteAir
open Fastpq.Security.StatementVerifier (Program)

private def modulus := 18446744069414584321

private def arithmetic : Arithmetic Nat :=
  ⟨fun w => w.toNat % modulus,fun a b => (a+b)%modulus,
    fun a b => (a+modulus-b)%modulus,fun a b => a*b%modulus⟩

private def row (lines : Array String) (i count : Nat) : Except String (Array Nat) := do
  let some line := lines[i]? | throw s!"missing row {i}"
  let mut out := #[]
  for token in line.splitOn " " do
    let some n := token.toNat? | throw s!"invalid register at row {i}"
    out := out.push n
  unless out.size == count do throw s!"wrong row width at {i}"
  return out

private def node (words : Array Nat) : Except String Op := do
  match words.toList with
  | [0,w,0] =>
    unless w < modulus do throw "noncanonical literal"
    return .literal w.toUInt64
  | [1,i,0] => return .input i
  | [2,i,j] => return .add i j
  | [3,i,j] => return .sub i j
  | [4,i,j] => return .mul i j
  | _ => throw "invalid opcode or operands"

private def sample (h : Program) (lines : Array String) (offset : Nat) : Except String Unit := do
  let inputs ← row lines offset 620
  let phases ← row lines (offset+1) 512
  let expected ← row lines (offset+2) h.count
  let outputs ← row lines (offset+3) 680
  unless inputs.all (· < modulus) && phases.all (· < modulus) do throw "noncanonical input"
  let regs := registers arithmetic (fun i => inputs[i.val]!) h.code
  for i in [:h.count] do
    unless regs.toArray[i]! == expected[i]! do throw s!"register {i} differs"
  for slot in slots do
    let actual := value arithmetic regs (fun i => phases[i.val]!) (h.equations slot)
    let i := position slot 0
    unless actual == outputs[i]! do throw s!"hash slot {i} differs"

private def check (lines : Array String) : Except String Unit := do
  let [count,masks,refs,degree] := (← row lines 0 4).toList | throw "bad header"
  unless count == 3682 && masks == 209 && refs == 199026 && degree == 2 do
    throw "unexpected q77 profile"
  let mut ops := #[]
  for i in [:count] do ops := ops.push (← node (← row lines (1+i) 3))
  let mut sheet := #[]
  for i in [:512] do sheet := sheet ++ (← row lines (1+count+i) 680)
  let some ledger := load ops.toList sheet | throw "invalid graph or phase reference"
  unless ledger.count == count && operands ledger.code == ops.toList do
    throw "operand round trip differs"
  let offset := 1 + count + 512 + masks + 680
  unless lines.size == offset + 12 do throw "incomplete native scratch capture"
  for k in [:3] do sample ledger lines (offset+4*k)
  -- A forward operand and a phase ID outside the program fail at import.
  unless (load (.input 620 :: ops.toList.tail) sheet).isNone do throw "invalid column accepted"
  unless (load (.add 0 0 :: ops.toList.tail) sheet).isNone do throw "forward operand accepted"
  unless (load ops.toList (sheet.set! 0 (count+1))).isNone do throw "invalid phase ID accepted"
  -- Swapping both operands of one subtraction preserves its formal degree.
  let some j := ops.findIdx? (fun op => match op with | .sub _ _ => true | _ => false)
    | throw "no subtraction in the graph"
  let some (.sub a b) := ops[j]? | throw "missing subtraction"
  let some swapped := load (ops.set! j (.sub b a)).toList sheet
    | throw "operand swap broke the graph shape"
  match sample swapped lines offset with
  | .error err => unless err == s!"register {j} differs" do throw err
  | .ok _ => throw "subtraction operand swap went undetected"

def main (args : List String) : IO Unit := do
  let [path] := args | throw (IO.userError "expected compiler capture")
  let lines := ((← IO.FS.readFile path).trimAscii.toString.splitOn "\n").toArray
  IO.ofExcept (check lines)
  IO.println "Imported 3682 Rust instructions and 348160 phase entries into StatementVerifier.Program."
  IO.println "Matched 3682 registers and 680 hash slots for each of three Goldilocks inputs."
  IO.println "Rejected an invalid column, a forward operand, an invalid phase ID and a subtraction swap."
