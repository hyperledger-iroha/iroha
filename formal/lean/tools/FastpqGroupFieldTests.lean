import FastpqGroupLinear
import FastpqGroupProduct
import FastpqGroupSquare
import FastpqGroupReduce

/-! Compare the arm64 register models with direct arithmetic on whole
integers. The ordered grid also exercises loose representatives, both carry
directions and the terminal corrections at the edge of the four-word range. -/
open Fastpq.Security
open Fastpq.Security.GroupScan (Field unpack)
open Fastpq.Security.SignatureInput (prime basePoint d)

private def radix : Nat := 2^256

private def pack (x : Nat) : Field :=
  ((x%2^64,x/2^64%2^64),(x/2^128%2^64,x/2^192%2^64))

private def inputs : List Nat :=
  let edges := [63,64,127,128,191,192,255].flatMap fun i => [2^i-1,2^i,2^i+1]
  let mixed := [
    0x0123456789abcdeffedcba98765432100123456789abcdeffedcba9876543210,
    0xfedcba98765432100123456789abcdeffedcba98765432100123456789abcdef,
    0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa,
    0x5555555555555555555555555555555555555555555555555555555555555555,
    0x0000000000000000ffffffffffffffff0000000000000000ffffffffffffffff,
    0xffffffffffffffff0000000000000000ffffffffffffffff0000000000000000,
    0x8000000000000000800000000000000080000000000000008000000000000000,
    0x7fffffffffffffff7fffffffffffffff7fffffffffffffff7fffffffffffffff]
  let b := basePoint
  let neg := SignatureInput.opposite b
  let b2 := SignatureInput.add b b
  let b3 := SignatureInput.add b2 b
  [0,1,2,18,19,20,37,38,39] ++ edges ++
    [prime-1,prime,prime+1,2*prime-1,2*prime,2*prime+1,
     radix-20,radix-19,radix-18,radix-2,radix-1] ++ mixed ++
    [d,(2*d)%prime,b.x,b.y,b.t,neg.x,neg.t,
     b2.x,b2.y,b2.z,b2.t,b3.x,b3.y,b3.z,b3.t]

/-- Compare all eight words before checking both reduction modes. A weak
output may differ from the canonical residue by exactly one prime. -/
private def checkWide (op : String) (x y n : Nat) (w : Field × Field) : IO Unit := do
  unless w == (pack n,pack (n/radix)) do
    throw (IO.userError s!"wrong eight-word {op} for {x}, {y}")
  let residue := n%prime
  let weak := GroupReduce.reduce false w
  unless weak == pack residue || weak == pack (residue+prime) do
    throw (IO.userError s!"wrong weak reduction of {op} for {x}, {y}")
  unless GroupReduce.reduce true w == pack residue do
    throw (IO.userError s!"wrong canonical reduction of {op} for {x}, {y}")

/-- The last ADC or SBC discards the carry. Outside the proved field
bounds we compare only the four stored words, including this wraparound. -/
private def checkSum (op : String) (x y : Nat) (out : Field) : IO Unit := do
  let n := x+y
  let expected := if n < radix then n else n-2*prime
  unless out == pack expected do
    throw (IO.userError s!"wrong {op} words for {x}, {y}")
  if n < radix+2*prime then
    unless unpack out % prime == n%prime do
      throw (IO.userError s!"wrong {op} residue for {x}, {y}")

private def checkPair (x y : Nat) (a b : Field) : IO Unit := do
  let n := x+y
  let m := x+radix-y
  unless GroupLinear.sum a b == (pack n,n/radix) do
    throw (IO.userError s!"wrong sum or carry for {x}, {y}")
  unless GroupLinear.diff a b == (pack m,m/radix) do
    throw (IO.userError s!"wrong difference or no-borrow flag for {x}, {y}")
  checkSum "addition" x y (GroupLinear.add a b)
  let out := GroupLinear.sub a b
  let expected := if y ≤ x then x-y else m+2*prime
  unless out == pack expected do
    throw (IO.userError s!"wrong subtraction words for {x}, {y}")
  if y ≤ x+2*prime then
    unless unpack out % prime == (x+2*prime-y)%prime do
      throw (IO.userError s!"wrong subtraction residue for {x}, {y}")
  if x < 2*prime && y ≤ 2*prime && unpack out ≥ 2*prime then
    throw (IO.userError s!"unreduced difference for {x}, {y}")
  checkWide "product" x y (x*y) (GroupProduct.product a b)
  checkWide "concatenation" x y (x+radix*y) (a,b)

def main : IO Unit := do
  let xs := inputs
  unless xs.length == 64 && xs.eraseDups.length == xs.length do
    throw (IO.userError "expected 64 distinct field inputs")
  for x in xs do
    let a := pack x
    unless unpack a == x && GroupLinear.low (x%2^64) == pack (x%2^64) do
      throw (IO.userError s!"wrong input limbs for {x}")
    unless GroupLinear.normalize a == pack (x%(2*prime)) do
      throw (IO.userError s!"wrong initial coordinate reduction for {x}")
    checkSum "doubling" x x (GroupLinear.twice a)
    checkWide "square" x x (x*x) (GroupSquare.square a)
    for y in xs do
      checkPair x y a (pack y)
  let pairs := xs.length * xs.length
  IO.println s!"Checked normalization, doubling and squaring for {xs.length} inputs."
  IO.println s!"Checked addition, subtraction and multiplication for {pairs} ordered pairs."
  IO.println s!"Checked weak and canonical reduction on {xs.length+2*pairs} eight-word inputs, including {pairs} concatenations."
