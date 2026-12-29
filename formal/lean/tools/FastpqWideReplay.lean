import FastpqAffineLink
import FastpqAffineNeg
import FastpqWideMachine

/-! Inputs are little-endian digests or tagged x-coordinates. Require a canonical result
before serializing it to four words for the independent Rust comparison. -/
namespace Fastpq.Security.WideReplay
open DecoderRefinement (writeLE)

theorem negation_code :
    (AffineLink.text.drop 5).take 19 = AffineNeg.text := by rfl

def trace (line : String) : Option String := do
  if line.startsWith "x " then
    let bytes ← SignatureInput.parse (line.toList.drop 2)
    guard (bytes.length == 32 && DecoderRefinement.little bytes < SignatureInput.prime)
    let n ← AffineNeg.words bytes
    guard (n < SignatureInput.prime)
    return SignatureInput.hex (writeLE 32 n)
  let bytes ← SignatureInput.parse line.toList
  guard (bytes.length == 64)
  let n ← WideMachine.scalar (ScalarWords.load 8 bytes)
  guard (n < SignatureInput.order)
  return SignatureInput.hex (writeLE 32 n)

private def replay : IO Unit := do
  let some path ← IO.getEnv "FASTPQ_WIDE_INPUT" | throw (IO.userError "missing input file")
  for line in (← IO.FS.lines path) do
    let some out := trace line
      | throw (IO.userError "invalid input, incomplete execution or noncanonical output")
    IO.println out

#eval replay
end Fastpq.Security.WideReplay
