import FastpqDispatchOrigin

/-! Normal successors in rustc order. The five functions have no local
cleanup destinations. External unwinds propagate to their callers. -/
open Fastpq.Security.DispatchOrigin

private def emit (label : String) (blocks : List (List Nat)) : IO Unit := do
  for (bb,targets) in blocks.zipIdx.map Prod.swap do
    let dest := if targets.isEmpty then "-" else String.intercalate "," (targets.map toString)
    IO.println s!"{label} {bb} {dest} -"

#eval do
  emit "derived" [[7],[3,2,9],[6],[5,4,2,9],[6],[6],[],[8],[1],[]]
  emit "direct" ((List.range 34).map successors)
  emit "batch" [[2,1,4],[3],[3],[],[]]
  emit "ptr" [[1],[]]
  emit "item" [[]]
