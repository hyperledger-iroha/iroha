import FastpqFiatPoint

/-! Exercise the translated 64-bit arithmetic and point predicate on
the byte and limb inputs of the strict-field oracle. -/
namespace Fastpq.Security.FiatReplay
open Fastpq.Security
open FiatPoint

def showLimbs (x : StrictField.Limbs) : Option String := do
  let bs ← FiatOutput.to_bytes x
  return String.intercalate "," ([x.a,x.b,x.c,x.d,x.e].map toString) ++ ":" ++ SignatureInput.hex bs

def replay (line : String) : Option String := do
  let [k,l,r] := line.splitOn "\t" | none
  let key ← SignatureInput.parse k.toList
  let x ← StrictField.withLimbs (← (l.splitOn ",").mapM String.toNat?)
  let y ← StrictField.withLimbs (← (r.splitOn ",").mapM String.toNat?)
  guard (key.length = 32)
  let a := StrictField.triple x.raw
  let b := StrictField.triple y.raw
  let out := [toString (strict key),toString (equal x y),toString (equal x StrictField.zeroF)]
  let data := [← FiatSource.from_bytes (fun i => key[i.val]!),x.raw,y.raw,
    (add x y).raw,(sub x y).raw,(neg x).raw,
    ← FiatSource.carry a,← FiatSource.carry_mul a b,← FiatSource.carry_square a]
  return String.intercalate "\t" (out ++ (← data.mapM showLimbs) ++ [SignatureInput.hex (bytes (pow58 x))])

def runPoint : IO Unit := do
  let some file ← IO.getEnv "FASTPQ_FIAT_ROWS" | throw (IO.userError "set FASTPQ_FIAT_ROWS")
  let rows ← IO.FS.lines file
  if rows.isEmpty then throw (IO.userError "empty Fiat replay")
  for s in rows do
    match replay s with
    | none => throw (IO.userError "invalid Fiat replay row")
    | some row => IO.println row

#eval runPoint
end Fastpq.Security.FiatReplay
