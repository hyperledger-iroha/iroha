import Fastpq.FieldExtension
import Lean

/-! Replay vectors for the CPU Goldilocks word operations and Fp4 multiplication. -/
open Lean Fastpq.Field Fastpq.FieldExtension
open Fastpq.QuerySampler (modulus)

private def scalar (left right : Nat) : Json :=
  let a := BitVec.ofNat 64 left
  let b := BitVec.ofNat 64 right
  Json.mkObj [("left", toJson left), ("right", toJson right),
    ("add", toJson (addBase a b)), ("sub", toJson (subBase a b)), ("mul", toJson (mulBase a b))]

private def wide (high low : Nat) : Json :=
  Json.mkObj [("high", toJson high), ("low", toJson low),
    ("reduced", toJson (reduceWide (high * 2^64 + low)))]

private def limbs (v : Coefficients Nat) := [v.c0, v.c1, v.c2, v.c3]

private def extension (left right : Coefficients Nat) : Json :=
  let result := mul (left.map (BitVec.ofNat 64)) (right.map (BitVec.ofNat 64))
  Json.mkObj [("left", toJson (limbs left)), ("right", toJson (limbs right)),
    ("product", toJson (limbs result))]

private def vectors : String := Id.run do
  let maxWord := 2^64 - 1
  let halfWord := 2^32
  let last := modulus - 1
  let x : Coefficients Nat := ⟨0, 1, 0, 0⟩
  let x2 : Coefficients Nat := ⟨0, 0, 1, 0⟩
  let x3 : Coefficients Nat := ⟨0, 0, 0, 1⟩
  let large : Coefficients Nat := ⟨last, last, last, last⟩
  return (Json.mkObj [
    ("scalar", toJson [scalar 0 1, scalar last 1, scalar last last, scalar modulus 1,
      scalar maxWord maxWord, scalar 0 maxWord]),
    -- Each of the four borrow/carry combinations in the wide fold occurs here.
    ("wide", toJson [wide 0 modulus, wide 1 0, wide 1 maxWord, wide halfWord 0,
      wide (halfWord + 2) 0, wide maxWord maxWord]),
    -- The three monomials cross degrees 4, 5 and 6. Four near-maximal products
    -- in the dense case cause three carries out of the 128-bit accumulator.
    ("extension", toJson [extension x x3, extension x2 x3, extension x3 x3,
      extension large large, extension ⟨1, 2, 3, 4⟩ ⟨5, 6, 7, 8⟩])]).pretty 110 ++ "\n"

def main (args : List String) : IO Unit := do
  let path := "vectors/fastpq_field.json"
  match args with
  | ["--write"] => IO.FS.writeFile path vectors
  | ["--check"] =>
    unless (← IO.FS.readFile path) == vectors do
      throw (IO.userError s!"stale {path}; review the field model and regenerate with --write")
    IO.println s!"{path} matches the Lean field model."
  | _ => throw (IO.userError "expected --check or --write")
