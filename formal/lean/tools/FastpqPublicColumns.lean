import Fastpq.PublicColumns
import Fastpq.SmtFixedRows

/-! Emit the full public phase schedule and the ordered sparse SMT cells for
the statement words received by both the Lean and source-compiled Rust harnesses. -/
open Fastpq Fastpq.PublicColumns

private def line (values : List Nat) : String := String.intercalate " " (values.map toString)

/-- Inputs contain the two paths followed by old/new roots, then old/new leaves
for each update, each digest in its original eight-limb order. -/
private def statement (input : String) : Except String SmtFixedRows.Statement := do
  let fields := input.trimAscii.toString.splitOn " "
  let words ← fields.mapM fun token => do
    let some n := token.toNat? | throw "expected an unsigned integer"
    unless n < 2^32 do throw "statement word exceeds u32"
    return n.toUInt32
  let w := words.toArray
  unless w.size == 50 do throw "expected 50 statement words"
  let digest := fun (d : Nat) (i : Fin 8) => w[2+8*d+i.val]!
  return {
    roots := ⟨digest 0, digest 1⟩
    updates := fun u => ⟨digest (2+2*u.val), digest (3+2*u.val), w[u.val]!⟩
  }

/-- A native table cell is stored as an integer before the opening-field embedding. -/
private def word (s : SmtFixedRows.Checked) (i : Fin 704) (j : Fin 49) : Nat :=
  SmtFixedRows.value s.statement (Fastpq.SparsePublicTable.position i.val) j.val

private theorem emitted_cell (F : Type) [Lean.Grind.Field F] (s : SmtFixedRows.Checked)
    (i : Fin 704) (j : Fin 49) :
    letI := Lean.Grind.Semiring.natCast (α := F)
    (word s i j : F) = SmtFixedRows.rows F s i j := rfl

def main : IO Unit := do
  IO.println (line (List.ofFn (fun i => (publicIndex i).val)))
  IO.println (line (List.ofFn (fun i => (committedIndex i).val)))
  for p in [:512] do
    IO.println (line (List.ofFn (base p)))
  let stdin ← IO.getStdin
  let mut ordinal := 0
  repeat
    let input ← stdin.getLine
    if input.isEmpty then break
    let s ← IO.ofExcept (statement input)
    match SmtFixedRows.construct s with
    | some checked =>
      IO.println s!"smt {ordinal} accepted"
      for i in List.finRange 704 do
        IO.println (line (Fastpq.SparsePublicTable.position i.val :: List.ofFn (word checked i)))
    | none => IO.println s!"smt {ordinal} rejected"
    ordinal := ordinal + 1
