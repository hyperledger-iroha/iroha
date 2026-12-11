import Fastpq.RadixSchedule
import Fastpq.FieldInverse
import Fastpq.Geometry

/-! Compare the fresh Rust FFT and IFFT with independent modular Fourier sums.
For wide domains only six coefficients are populated. Each frequency still
checks every output row, including the first stage above the cache block. -/

open Fastpq
open Fastpq.QuerySampler (modulus)

private def mul (a b : Nat) := a*b%modulus
private def power (a n : Nat) := FieldInverse.powerLoop mul 1 a n

private def sample (i n : Nat) : Nat :=
  if n > 64 && ![0, 1, n/2-1, n/2, n/2+1, n-1].contains i then 0
  else match i%5 with
    | 0 => 2^64-1
    | 1 => modulus+i%17
    | 2 => modulus-1
    | 3 => i*i*i+193
    | _ => 2^64-1-i*31

private def numbers (lines : Array String) (i : Nat) : Except String (List Nat) := do
  let some line := lines[i]? | throw "truncated transform capture"
  (line.splitOn " ").mapM (fun word => word.toNat?.elim (.error "invalid natural") .ok)

/-- A mode with coefficient a at index j contributes a * root^(i*j) to
frequency i. Its next contribution is this one multiplied by root^j. -/
private structure Mode where
  forward : Nat
  inverse : Nat
  step : Nat
  inverseStep : Nat

private def check (lines : Array String) : Except String Nat := do
  let mut cursor := 0
  let mut count := 0
  for bits in [0,1,2,3,4,5,6,12,13] do
    let n := 2^bits
    let g := power Geometry.initialRoot (2^(23-bits))
    let inv := power g (modulus-2)
    let scale := power n (modulus-2)
    unless (← numbers lines cursor) == [bits,g] do throw s!"wrong domain for {bits} bits"
    cursor := cursor+1
    let mut modes : Array Mode := #[]
    for j in [:n] do
      let a := sample j n
      if a%modulus != 0 then
        modes := modes.push ⟨a%modulus, mul a scale, power g j, power inv j⟩
    for i in [:n] do
      let [partner,forward,inverse] ← numbers lines cursor | throw "invalid transform row"
      unless partner == RadixSchedule.reverseIndex bits i do
        throw s!"bit reversal differs at bits={bits}, row={i}"
      cursor := cursor+1
      let mut f := 0
      let mut r := 0
      for m in modes do
        f := (f+m.forward)%modulus
        r := (r+m.inverse)%modulus
      -- fft returns the original single word before canonicalization; ifft scales it.
      let expected := if bits=0 then sample 0 1 else f
      unless forward == expected && inverse == r do
        throw s!"transform differs at bits={bits}, row={i}: Rust {forward}/{inverse}, Lean {expected}/{r}"
      modes := modes.map (fun m => {m with forward := mul m.forward m.step,
                                           inverse := mul m.inverse m.inverseStep})
    count := count+2*n
  unless cursor == lines.size do throw "trailing transform rows"
  return count

def main (args : List String) : IO Unit := do
  let [path] := args | throw (IO.userError "expected Rust transform capture")
  let lines := ((← IO.FS.readFile path).trimAscii.toString.splitOn "\n").toArray
  let count ← IO.ofExcept (check lines)
  let changed := lines.set! (lines.size-1) "8191 0 18446744069414584321"
  match check changed with
  | .ok _ => throw (IO.userError "modified inverse output passed")
  | .error why => unless why.startsWith "transform differs at bits=13, row=8191" do
      throw (IO.userError why)
  IO.println s!"Matched {count/2} bit-reversal entries and {count} Rust forward and inverse words across nine domains from 1 to 8192 rows."
