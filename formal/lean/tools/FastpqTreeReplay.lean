import FastpqFundedWalk

/-! Compare each preorder image, including nil edges and cached heights,
with the funded Rust arena. Keys are already distinct and in allocation
order. A refusal reports the counter after the failing lookup and the
unchanged tree. No physical node index appears in this projection. -/
namespace Fastpq.Security.TreeReplay
open FundedTree (Tree height)
open FundedWalk (attempt)

def image : Tree → String
  | .nil => "-"
  | .node l x r =>
    s!"{x.lo}:{x.hi}:{height (.node l x r)},{image l},{image r}"

def parse (s : String) : Option (Nat × List Nat) := do
  let cap :: a :: b :: more := s.splitOn " " | none
  let limit ← cap.toNat?
  guard (limit < 2^64)
  let keys := if b = "-" && more.isEmpty then [a] else a :: b :: more
  let bases ← keys.mapM (fun word => do
    let n ← word.toNat?
    guard (n < 2^32)
    return n)
  return (limit,bases)

def replay (row : Nat) (line : String) : IO Unit := do
  let some (limit,bases) := parse line | throw (IO.userError "invalid funded tree input")
  let mut tree : Tree := .nil
  let mut steps := 0
  for base in bases, ordinal in [:bases.length] do
    match attempt tree base bases.length limit steps with
    | none => throw (IO.userError "interval capacity refusal")
    | some (.error e) =>
      if e.cause != .limit then throw (IO.userError "unexpected funded tree refusal")
      IO.println s!"{row} {ordinal} {e.steps} - {image tree}"
      break
    | some (.ok (p,total,next)) =>
      tree := next
      steps := total
      IO.println s!"{row} {ordinal} {steps} {p} {image tree}"

def run : IO Unit := do
  let some file ← IO.getEnv "FASTPQ_TREE_ROWS" | return ()
  let lines ← IO.FS.lines file
  if lines.isEmpty then throw (IO.userError "empty funded tree inputs")
  for line in lines, row in [:lines.size] do replay row line

#eval run
end Fastpq.Security.TreeReplay
