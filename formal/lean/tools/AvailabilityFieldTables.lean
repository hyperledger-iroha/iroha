import Sumeragi.AvailabilityFieldArithmetic

/-! Execute the Lean model of the RS16 constructor and check every table entry and nonzero inverse. -/
open Sumeragi.Availability

def main : IO Unit := do
  let some t := FieldTableBuild.build | throw (IO.userError "field table construction failed")
  unless t.exp.size == 131070 && t.log.size == 65536 do
    throw (IO.userError s!"wrong array sizes: exp={t.exp.size}, log={t.log.size}")
  unless t.log[0]? == some 0 && FieldArithmetic.inv t 0 == some none &&
      FieldArithmetic.mul t 0 1 == some 0 && FieldArithmetic.mul t 1 0 == some 0 do
    throw (IO.userError "incorrect zero logarithm or zero reader branch")
  let mut word : UInt16 := 1
  for i in [:65535] do
    unless word != 0 && t.exp[i]? == some word && t.exp[i+65535]? == some word do
      throw (IO.userError s!"wrong exponent table entry at {i} for word {word}")
    unless t.log[word.toNat]? == some (UInt16.ofNat i) do
      throw (IO.userError s!"wrong logarithm for word {word} at exponent {i}")
    unless FieldArithmetic.pow t (i+65535) == some word do
      throw (IO.userError s!"wrong period-reduced exponent at {i}")
    let some (some inverse) := FieldArithmetic.inv t word
      | throw (IO.userError s!"inverse lookup failed for {word}")
    unless WordProduct.mul word inverse == 1 && FieldArithmetic.mul t word inverse == some 1 do
      throw (IO.userError s!"incorrect inverse {inverse} for {word}")
    word := Codec.mulX word
  unless word == 1 do throw (IO.userError "generator did not return to one")
  IO.println "RS16 field tables checked: 131070 exponent entries, 65536 logarithms and 65535 nonzero inverses."
