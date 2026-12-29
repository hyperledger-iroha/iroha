import FastpqKeyChain
import FastpqKeyStore
import FastpqBorrowedLink

/-! Differential checks for the public-key constructor. The strict
validator runs first, so the two zero-X encodings with an unset sign
bit exercise the point decoder alone, outside strict admission. -/
namespace Fastpq.Security.KeyTests
open SignatureInput (prime compress basePoint scale yPart decodePoint)
open NoritoProof (Bytes)
open DecoderRefinement (writeLE)
open WideStack (Stack get)

private def paint (salt : Nat) : Stack := fun i => (salt+73*i).toUInt8

private def stored (key : Bytes) (status x y dst : Nat) : IO Unit := do
  let s := paint 91
  let scratch := paint 143
  let t := KeyStore.run s dst x y key status
  let high := (KeyStore.transfer s scratch dst x y key status).2
  for i in [272:336] do
    unless high i == scratch i do throw (IO.userError s!"changed saved register byte {i}")
  if status == 0 then
    unless t dst == 0 && get t (dst+8) 32 == writeLE 32 x &&
        get t (dst+40) 32 == writeLE 32 y && get t (dst+72) 32 == key do
      throw (IO.userError s!"wrong constructor output at {dst}")
  else
    unless t dst == 1 && t (dst+1) == (if status == 2 then 0 else 2) do
      throw (IO.userError s!"wrong error discriminant for status {status}")
  for i in [0:dst+120] do
    let live := if status == 0 then i == dst || (dst+8 ≤ i && i < dst+104)
      else i == dst || i == dst+1
    unless live || t i == s i do throw (IO.userError s!"changed unrelated output byte {i}")

private def vector (y b n : Nat) (expect : Option Nat) : IO Unit := do
  let key := writeLE 32 (y+2^255*b)
  let (status,x,out) := KeyChain.decode KeyChain.ops (fun i => n+17*i) key
  unless out == y do throw (IO.userError s!"incorrect Y for {y}, sign {b}")
  match expect with
  | some a =>
    unless status == 0 && x == a do throw (IO.userError s!"incorrect X for {y}, sign {b}")
  | none =>
    unless status == 1 do throw (IO.userError s!"accepted invalid Y {y}, sign {b}")
  stored key status x out (8*(1 + n%4))

private def check : IO Unit := do
  let words := (List.range 551).map (BorrowedLink.instruction KeyText.entry)
  unless words == KeyText.text do throw (IO.userError "wrong constructor bytes")
  let mut pos := 0
  let mut negs := 0
  for n in [1:9] do
    let y := yPart (compress (scale n basePoint))
    let t := KeyRoot.test y
    if t == 1 then pos := pos+1
    else if t == prime-1 then negs := negs+1
    else throw (IO.userError s!"unexpected root criterion on multiple {n}")
    for b in [0:2] do
      let key := writeLE 32 (y+2^255*b)
      let some a := decodePoint key | throw (IO.userError "strict decoder rejected valid point")
      unless a.y == y && a.x%2 == b do throw (IO.userError "strict decoder lost input bits")
      vector y b n (some a.x)
  unless pos == 3 && negs == 5 do throw (IO.userError "missing a root-selection case")
  for y in [1,prime-1] do
    vector y 0 13 (some 0)
    vector y 1 77 none
  for y in [prime,prime+1,2^255-1] do
    for b in [0:2] do vector y b 15 none
  for y in [2,7,8,11] do
    let t := KeyRoot.test y
    unless t != 0 && t != 1 && t != prime-1 do throw (IO.userError "expected nonsquare")
    for b in [0:2] do vector y b 121 none
  for len in [0,31,33] do stored (writeLE len 1) 2 0 0 8
  IO.println s!"Checked both signs on {pos} direct and {negs} corrected roots, two zero-X points, 16 decoder refusals and three length error stores."

#eval check
end Fastpq.Security.KeyTests
