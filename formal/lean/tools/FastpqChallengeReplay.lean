import Fastpq.Security.InteractiveLines
import Fastpq.QuerySampler

/-! Replay the exact bytes that the compiled Rust tape owner decoded.
The proof models take little-endian u64 words as input. This adapter adds
byte lengths and Rust error names and compares every decoded coordinate. -/

open Fastpq Fastpq.Security

/-- Traverse the 923 groups once in coefficient order. -/
private def groups : Nat → List Nat → List Nat
  | 0, _ => []
  | n+1, xs => xs.take 4 ++ groups n (xs.drop 4)

private theorem groups_eq (n : Nat) (xs : List Nat) :
    groups n xs = (List.ofFn (Tapes.groupLimbs id n xs)).flatten := by
  induction n generalizing xs with
  | zero => simp [groups]
  | succ n ih =>
    rw [groups,ih,Tapes.groupLimbs,List.ofFn_succ]
    rfl

private theorem read_map {A B : Type} (f : A → B) (n : Nat) (xs : List Nat)
    (post : List Nat → Option A) :
    (Tapes.read Game.p n xs post).map f =
      Tapes.read Game.p n xs (fun l => (post l).map f) := by
  induction xs generalizing n post with
  | nil => cases n <;> rfl
  | cons x xs ih =>
    cases n with
    | zero => rfl
    | succ n =>
      rw [Tapes.read,Tapes.read]
      split <;> apply ih

private def alpha (xs : List Nat) := Tapes.read Game.p 3692 xs (fun l => some (groups 923 l))
private def scalar (xs : List Nat) := Tapes.read Game.p 4 xs some
private def ood (xs : List Nat) := Tapes.read Game.p 4 xs (Tapes.nonbase id)

/-- These executable projections avoid constructing the finite sample spaces. -/
private theorem alpha_eq (xs : List Nat) :
    alpha xs = ((Tapes.coefficientDraw id).decode xs).map (fun v => (List.ofFn v).flatten) := by
  change alpha xs = (Tapes.read Game.p 3692 xs
    (fun l => some (Tapes.groupLimbs id 923 l))).map _
  rw [read_map]
  simp only [alpha,groups_eq,Option.map_some]

private theorem scalar_eq (xs : List Nat) : scalar xs = (Tapes.scalar id).decode xs := rfl
private theorem ood_eq (xs : List Nat) : ood xs = (Tapes.ood id).decode xs := rfl

private def words (raw : ByteArray) : List Nat := Id.run do
  let mut result := #[]
  for i in [:raw.size / 8] do
    let mut w := 0
    for j in [:8] do
      w := w + (raw[8*i+j]!.toNat <<< (8*j))
    result := result.push w
  return result.toList

private def extent : Nat → Nat
  | 1 => 32
  | 2 => 29584
  | 10 => 744
  | _ => 80

private def decode (i : Nat) (raw : ByteArray) : String × List Nat := Id.run do
  if raw.size != extent i then return ("Length", [])
  if i == 1 then return ("Dummy", [])
  let xs := words raw
  if i == 10 then
    let some queries := QuerySampler.decode xs | return ("Exhausted", [])
    return ("Queries", queries)
  let fields := if i == 2 then alpha xs else if i == 3 then ood xs else scalar xs
  let some limbs := fields | do
    if i == 3 && (scalar xs).isSome then return ("BaseOod", [])
    return ("Exhausted", [])
  return ("Fields", limbs)

private def nat (s : String) : Except String Nat :=
  s.toNat?.elim (.error s!"invalid natural {s}") .ok

private def check (data : ByteArray) (rows : List String) : Except String Nat := do
  let mut cursor := 0
  let mut count := 0
  let mut frozen := []
  for row in rows do
    let name :: round :: size :: tag :: output := row.splitOn " " | throw "malformed Rust row"
    let i ← nat round
    let n ← nat size
    unless 1 ≤ i && i ≤ 10 && cursor + n ≤ data.size do throw s!"bad input for {name}"
    let expected ← output.mapM nat
    let (status, actual) := decode i (data.extract cursor (cursor+n))
    unless tag == status do throw s!"{name}: Rust {tag}, Lean {status}"
    unless expected == actual do throw s!"{name}: {tag} values differ"
    if name == s!"frozen-{i}" then
      frozen := i :: frozen
      count := count + actual.length
    cursor := cursor + n
  unless cursor == data.size do throw "trailing input bytes"
  unless frozen.reverse == List.range' 1 10 && count == 3692 + 7*4 + 77 do
    throw "incomplete q77 transcript"
  return count

def main (args : List String) : IO Unit := do
  let [raw,trace] := args | throw (IO.userError "expected raw tapes and Rust results")
  let data ← IO.FS.readBinFile raw
  let rows := (← IO.FS.readFile trace).trimAscii.toString.splitOn "\n"
  let count ← IO.ofExcept (check data rows)
  -- The comparison must catch a changed limb even with the correct variant and length.
  let changed := rows.map fun row =>
    match row.splitOn " " with
    | "frozen-2" :: i :: size :: "Fields" :: x :: xs =>
      String.intercalate " " ("frozen-2" :: i :: size :: "Fields" ::
        toString (x.toNat! + 1) :: xs)
    | _ => row
  match check data changed with
  | .ok _ => throw (IO.userError "modified alpha passed")
  | .error why => unless why == "frozen-2: Fields values differ" do throw (IO.userError why)
  IO.println (s!"Matched ten q77 tapes ({count-77} limbs and 77 positions) " ++
    s!"and {rows.length-10} boundary cases against Rust.")
