import Fastpq.CompositionEvaluation

/-! Run the same 301-word four-lane evaluator used in the composition proof
on the inputs and outputs of a fresh Rust execution. -/

open Fastpq Fastpq.QuerySampler

private def check (line : String) : Except String Unit := do
  let words ← (line.splitOn " ").mapM fun token =>
    token.toNat?.elim (.error "invalid word") .ok
  unless words.length == 309 && words.all (· < modulus) do
    throw "expected four challenge limbs, 301 words and four canonical outputs"
  let a::b::c::d::rest := words | throw "missing challenge"
  let row := (rest.take 301).toArray
  let out := CompositionEvaluation.nativeBatchRow
    ⟨BitVec.ofNat 64 a,BitVec.ofNat 64 b,BitVec.ofNat 64 c,BitVec.ofNat 64 d⟩
    (fun i => BitVec.ofNat 64 row[i.val]!)
  let limbs := [out.c0,out.c1,out.c2,out.c3]
  unless limbs == rest.drop 301 do
    throw s!"weighted row differs, Lean {limbs}, Rust {rest.drop 301}"

def main (args : List String) : IO Unit := do
  let [path] := args | throw (IO.userError "expected a composition capture")
  let lines := (← IO.FS.readFile path).trimAscii.toString.splitOn "\n"
  unless lines.length == 5 do throw (IO.userError "expected five composition rows")
  for line in lines do
    IO.ofExcept (check line)
  IO.println "Matched 20 Rust and Lean nativeBatchRow limbs across five 301-word rows."
