import Fastpq.QuadraticLedger
import Fastpq.Security.PrivacyAffine

/-! Check every captured register and slot using the very same one-node
functions as the graph proofs. Arrays give constant-time operand lookup. -/
open Fastpq Fastpq.AirEvaluator

private def natural (s : String) : Except String Nat :=
  s.toNat?.elim (.error "expected an unsigned integer") .ok

private def index (n value : Nat) : Except String (Fin n) :=
  if h : value < n then .ok ⟨value,h⟩ else .error s!"index {value} out of range {n}"

private def node (n : Nat) (op : String) (a b : Nat) : Except String (Node n) := do
  match op with
  | "c" =>
    unless a < 2^64 && b == 0 do throw "invalid literal"
    return .constant a.toUInt64
  | "i" =>
    unless b == 0 do throw "invalid input"
    return .input (← index 620 a)
  | "+" => return .add (← index n a) (← index n b)
  | "-" => return .sub (← index n a) (← index n b)
  | "*" => return .mul (← index n a) (← index n b)
  | _ => throw "unknown node"

private def column (retained : Nat) (i : Fin 310) : Nat :=
  match PublicColumns.slot ⟨i.val, by omega⟩ with
  | .inl _ => 65409
  | .inr _ => retained

private structure Grades where
  degree : Nat
  honest : Nat
  candidate : Nat
  privateNext : Nat

private def termIds (nodes masks : Nat) : List String → Except String (List (Fin nodes × Fin masks))
  | [] => return []
  | a :: b :: rest => do
    let e ← index nodes (← natural a)
    let m ← index masks (← natural b)
    return (e,m) :: (← termIds nodes masks rest)
  | [_] => throw "incomplete term"

private def words (lines : Array String) (i : Nat) : List String := lines[i]!.splitOn " "

private def check (lines : Array String) : Except String String := do
  let [nodes, masks, locals, edges, maskWidth, maxDegree, limit] ← (words lines 0).mapM natural
    | throw "bad header"
  unless nodes > 0 && masks > 0 && locals == 597 && edges == 83 && maskWidth == 65409 &&
      maxDegree == 2 && (limit == 2^32-1 || limit == 2^64-1) do throw "unsupported profile"
  unless lines.size == 1+nodes+locals+edges do throw "incomplete degree capture"
  let mut regs : Array Grades := #[]
  let mut actualMax := 0
  for i in [:nodes] do
    let [op,a,b,d,w,c,n] := words lines (i+1) | throw s!"malformed node {i}"
    let op ← node regs.size op (← natural a) (← natural b)
    let degree := QuadraticLedger.step (fun j => regs[j].degree) op
    let some width := GraphDegree.degreeStep limit (HashSlotDegree.rowWidths (column 65698))
      (fun j => regs[j].honest) op | throw s!"register degree overflow at {i}"
    let some cand := GraphDegree.degreeStep limit (HashSlotDegree.rowWidths (column 131072))
      (fun j => regs[j].candidate) op | throw s!"candidate register overflow at {i}"
    let some priv := GraphDegree.degreeStep limit Security.privateNextWidths
      (fun j => regs[j].privateNext) op | throw s!"next register overflow at {i}"
    unless degree == (← natural d) && width == (← natural w) && cand == (← natural c) &&
        priv == (← natural n) && cand ≤ 262143 do
      throw s!"node {i} differs: Lean {degree}/{width}/{cand}/{priv}, Rust {d}/{w}/{c}/{n}"
    actualMax := max actualMax degree
    regs := regs.push ⟨degree,width,cand,priv⟩
  unless actualMax == maxDegree do throw "maximum symbolic degree differs"
  let mut maxWidth := 0
  let mut maxCandidate := 0
  let mut maxNext := 0
  let mut count := 0
  for s in [:locals+edges] do
    let w :: c :: p :: n :: tail := words lines (nodes+1+s) | throw s!"malformed slot {s}"
    let terms ← termIds regs.size masks tail
    unless terms.length == (← natural n) do throw s!"term count differs at slot {s}"
    let some width := HashSlotDegree.sumBound limit (fun j => regs[j].honest) maskWidth 0 terms
      | throw s!"slot degree overflow at {s}"
    let some cand := HashSlotDegree.sumBound limit (fun j => regs[j].candidate) maskWidth 0 terms
      | throw s!"candidate width overflow at {s}"
    let some priv := HashSlotDegree.sumBound limit (fun j => regs[j].privateNext) 1 0 terms
      | throw s!"next width overflow at {s}"
    unless width == (← natural w) && width ≤ 196803 && cand == (← natural c) &&
        cand ≤ 327551 && priv == (← natural p) && priv ≤ (if s < locals then 1 else 2) do
      throw s!"slot {s} differs: Lean {width}/{cand}/{priv}, Rust {w}/{c}/{p}"
    count := count + terms.length
    maxWidth := max maxWidth width
    maxCandidate := max maxCandidate cand
    maxNext := max maxNext priv
  unless maxNext == 2 do throw "missing next-row dependence"
  return s!"Matched {nodes} registers and {locals+edges} slots over {count} terms. Maximum symbolic degree {actualMax}. Maximum slot widths: honest {maxWidth}, candidate {maxCandidate}, private next {maxNext}."

/-- A single wrong claimed value must fail at the affected register or slot. -/
private def rejectChanged (lines : Array String) (row field : Nat) (expected : String) : IO Unit := do
  let fields := (words lines row).toArray
  let wrong := toString ((← IO.ofExcept (natural fields[field]!)) + 1)
  let line := String.intercalate " " (fields.set! field wrong).toList
  match check (lines.set! row line) with
  | .error why => unless why.startsWith expected do throw (IO.userError why)
  | .ok _ => throw (IO.userError "changed Rust degree passed")

def main (args : List String) : IO Unit := do
  let [capture] := args | throw (IO.userError "expected Rust degree capture path")
  let lines := ((← IO.FS.readFile capture).trimAscii.toString.splitOn "\n").toArray
  let report ← IO.ofExcept (check lines)
  rejectChanged lines 1 3 "node 0 differs"
  rejectChanged lines 1 5 "node 0 differs"
  rejectChanged lines 1 6 "node 0 differs"
  rejectChanged lines (lines.size-1) 0 "slot 679 differs"
  rejectChanged lines (lines.size-1) 1 "slot 679 differs"
  rejectChanged lines (lines.size-1) 2 "slot 679 differs"
  IO.println report
