import Fastpq.Security.EntropyProgram

/-! Replay each input with the private sampler used in Appendix C.
The model collapses both failures to none. For diagnostics, classify
that result by whether all attempts had a word available. The failing
RNG call consumes no word but is included in the reported call count. -/

open Fastpq.Security.EntropyProgram

/- The interpreter cannot keep 131072 pending list constructors on the
stack. Use an accumulator and prove the cursor and output unchanged. -/
private def collectWords {X : Type} (read : Reader X) : Nat → List X → Reader (List X)
  | 0, acc, raw => some (acc.reverse,raw)
  | n+1, acc, raw =>
    match read raw with
    | none => none
    | some (x,rest) => collectWords read n (x::acc) rest

private theorem collect_eq {X : Type} (read : Reader X) (n : Nat) (acc : List X) (raw : Tape) :
    collectWords read n acc raw =
      (fill read n raw).map (fun (xs,r) => (acc.reverse ++ xs,r)) := by
  induction n generalizing acc raw with
  | zero => simp [collectWords,fill]
  | succ n ih =>
    rw [collectWords,fill]
    cases h : read raw with
    | none => rfl
    | some pair =>
      obtain ⟨x,rest⟩ := pair
      simp only [ih,bind,Option.bind]
      cases fill read n rest <;> simp

private theorem empty_eq {X : Type} (read : Reader X) (n : Nat) :
    collectWords read n [] = fill read n := by
  funext raw
  rw [collect_eq]
  cases fill read n raw <;> simp

private def replaySample : Reader Buffers := fun raw => do
  let (t,rest) ← collectWords (base attempts) traceSize [] raw
  let (qc,rest) ← collectWords quartic (quotientSize+compositionSize) [] rest
  return (⟨t,qc.take quotientSize,qc.drop quotientSize⟩,rest)

private theorem replay_eq : replaySample = sample := by
  unfold replaySample sample buffers
  simp only [empty_eq]

private def fullReplay (path : String) : IO Unit := do
  let mut rev := []
  for word in (← IO.FS.readFile path).trimAscii.toString.splitOn " " do
    let some x := word.toNat? | throw (IO.userError "invalid sampler input")
    unless x < 2^64 do throw (IO.userError "not a u64")
    rev := x :: rev
  let some (b,rest) := replaySample rev.reverse | throw (IO.userError "sampler failed")
  IO.println s!"{b.trace.length} {b.quotient.length} {b.composition.length} {rev.length-rest.length}"
  IO.println (String.intercalate " " (rest.map toString))
  IO.println (String.intercalate " " (b.words.map toString))

private def replay (row : String) : Except String String := do
  let name :: limit :: raw := row.splitOn " " | throw "missing sampler input"
  let some budget := limit.toNat? | throw s!"{name}: invalid attempt limit"
  let some words := raw.mapM String.toNat? | throw s!"{name}: invalid word"
  unless words.all (fun x => x < 2^64) do throw s!"{name}: not a u64"
  let (result,calls,suffix) := match base budget words with
    | some (x,rest) => (toString x,words.length - rest.length,rest)
    | none =>
      if words.length < budget then ("failed",words.length + 1,[])
      else ("exhausted",budget,words.drop budget)
  return String.intercalate " " (name :: result :: toString calls :: suffix.map toString)

def main (args : List String) : IO Unit := do
  if let ["--full",path] := args then return ← fullReplay path
  let [path] := args | throw (IO.userError "expected sampler inputs")
  for row in (← IO.FS.readFile path).trimAscii.toString.splitOn "\n" do
    IO.println (← IO.ofExcept (replay row))
