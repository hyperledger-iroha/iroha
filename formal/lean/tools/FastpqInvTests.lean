import FastpqInvSetup
import FastpqInvCode
import FastpqInvLoop
import FastpqInvMachine

/-! Differential tests for the inversion setup and ten-block evaluator.
A fixed sequence of four-word inputs exercises both halves of the
256-bit range. Each code mutation changes one byte at a time. -/
namespace Fastpq.Security.InvTests
open SignatureInput (prime invert)
open GroupText (entry text)
open GroupScan (unpack)

private def edges : List Nat :=
  let limbs := [63,64,127,128,191,192,255].flatMap fun i => [2^i-1,2^i,2^i+1]
  [0,1,2,18,19,20,37,38,39] ++ limbs ++
    [prime-1,prime,prime+1,2*prime-1,2*prime,2*prime+1,
     2^256-20,2^256-19,2^256-18,2^256-2,2^256-1]

private def vectors : List Nat := Id.run do
  let mut x : UInt64 := 0x6a09e667f3bcc909
  let mut out := []
  for _ in [:64] do
    let mut z := 0
    for _ in [:4] do
      x := x * 6364136223846793005 + 1442695040888963407
      z := z * 2^64 + x.toNat
    out := z :: out
  return out

private def stack (z : Nat) : GroupLookup.Stack := fun i =>
  if 224 ≤ i ∧ i < 256 then z / 2^(8*(i-224))%2^64 else 17*i+3

private def checkSetup (z : Nat) : IO Unit := do
  let s := stack z
  let t := InvSetup.run s
  unless t.x20 == 288 && t.x21 == 10 && t.x22 == 1 && t.pc == 1413 do
    throw (IO.userError "incorrect inversion entry registers")
  for (off,n) in [(0,prime),(32,z%prime),(64,0),(96,InvSetup.seed)] do
    unless unpack (GroupVariable.field t.stack off) == n do
      throw (IO.userError s!"wrong setup value at SP+{off} for {z}")
  for j in [16:180] do
    unless t.stack (8*j) == s (8*j) do
      throw (IO.userError s!"changed stack word {j} during inversion setup")

private def checkCode : IO Unit := do
  unless decide (InvSetup.matchesCode text) && InvCode.check text do
    throw (IO.userError "original inversion words rejected")
  if decide (InvSetup.matchesCode (text.take 1146)) || InvCode.check (text.take 2125) then
    throw (IO.userError "truncated inversion words accepted")
  let words := text.toArray
  for pc in [1098:2126] do
    for j in [:4] do
      let changed := text.set pc (words[pc]! ^^^ (1 <<< (8*j)))
      let accepted := if pc < 1147 then decide (InvSetup.matchesCode changed)
        else InvCode.check changed
      if accepted then
        throw (IO.userError s!"accepted changed word {pc}, byte {j}")

/-- The mapped test uses the full linked image at a nonzero slide. Deny
one byte of a setup instruction, an interleaved multiply and the final
store, and repeat with the byte missing or its value changed. -/
private def checkMachine : IO Unit := do
  let slide : Nat := 16384
  let m := GroupLink.load (fun _ => 0) (fun _ => none) slide
  let some z := vectors.head? | throw (IO.userError "missing test vector")
  let start := stack z
  let some finish := InvMachine.execute m slide start
    | throw (IO.userError "valid mapped inversion rejected")
  unless GroupVariable.field finish 288 == GroupRecode.limbs (invert z) do
    throw (IO.userError "incorrect mapped reciprocal at SP+288")
  for i in [16:180] do
    if i < 36 || 40 ≤ i then
      unless finish (8*i) == start (8*i) do
        throw (IO.userError s!"changed preserved word at SP+{8*i}")
  for (pc,j) in [(1144,1),(1918,2),(2125,3)] do
    let addr := slide + entry + 4*pc + j
    let some cell := m addr | throw (IO.userError s!"unmapped word {pc}")
    let replace := fun new => fun p => if p == addr then new else m p
    let denied := replace (some {cell with perm := 1})
    let missing := replace none
    let changed := replace (some {cell with value := cell.value ^^^ 1})
    for (name,process) in [("non-executable",denied),("missing",missing),("changed",changed)] do
      if (InvMachine.execute process slide start).isSome then
        throw (IO.userError s!"accepted {name} byte {j} of word {pc}")

private def test : IO Unit := do
  let xs := edges ++ vectors
  unless edges.length == 41 && vectors.length == 64 && xs.eraseDups.length == xs.length do
    throw (IO.userError "expected distinct inversion vectors")
  for z in xs do
    checkSetup z
    let result := InvLoop.evaluate ⟨InvSteps.initial z,0,InvSetup.seed⟩ 9
    let expected := invert z
    unless result == (expected : Int) do
      throw (IO.userError s!"inversion mismatch for {z}")
    let out := InvMachine.run (InvSetup.run (stack z))
    unless GroupVariable.field out 288 == GroupRecode.limbs expected do
      throw (IO.userError s!"wrong reciprocal words for {z}")
    let unit := if z%prime == 0 then 0 else 1
    unless SignatureInput.mul z result.toNat == unit do
      throw (IO.userError s!"wrong inverse product for {z}")
  checkCode
  checkMachine
  IO.println "Checked 41 inversion boundaries, 64 deterministic inputs, 4112 byte mutations and mapped execution with 9 rejection cases."

#eval test
end Fastpq.Security.InvTests
