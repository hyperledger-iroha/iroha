import FastpqShaContext
import FastpqShaEngine
import FastpqShaGraviola
import FastpqChallengeMachine

/-! Replay the compiled SHA-512 paths on signed and synthetic public inputs. -/
namespace Fastpq.Security.ShaReplay
open NoritoProof (Bytes)
open SignatureInput
open DecoderRefinement (writeLE)

private def splits (raw : Bytes) : Bool := Id.run do
  let pad := Sha.pad raw
  for i in [:97] do
    for j in [i:97] do
      let parts := [raw.take i,(raw.drop i).take (j-i),raw.drop j]
      if ShaContext.run parts != some pad || (ShaBlock.run parts).map Prod.fst != some pad then
        return false
  return true

-- Load the captured code and constants at a nonzero page slide. Fill the
-- surrounding image and the incoming stack with address-dependent bytes.
private def slide : Nat := 0x4000
example : ScalarLink.Valid slide := by unfold ScalarLink.Valid; decide
private def image := ContextLink.load Nat.toUInt8 (fun _ => none) slide

private def trace (signed : Bool) (line : String) : Option String := do
  let fields ← (line.splitOn "\t").mapM (fun s => parse s.toList)
  let chunks ← if signed then do
    let [sig,key,msg] := fields | none
    guard (key.length == 32 && sig.length == 64)
    let hash : SourceAdmission.Hash ← if h : msg.length = 32 then
      some ⟨msg.toArray,by simp [h]⟩ else none
    guard (SignatureInput.verifyEd key hash sig)
    pure [sig.take 32,key,msg]
  else pure fields
  let raw := chunks.flatten
  guard (raw.length == 96)
  if signed then guard (splits raw)
  let padded ← ShaContext.run chunks
  let native := ShaGraviola.finish (ShaGraviola.read padded)
  let arm ← ShaEngine.hash true chunks
  let soft ← ShaEngine.hash false chunks
  guard (arm == soft && native == arm && arm == Sha.digest raw)
  let r := raw.take 32
  let key := (raw.drop 32).take 32
  let msg := raw.drop 64
  -- Keep every original chunk split above and also run the verifier's
  -- three 32-byte calls on this same transcript.
  let state ← ChallengeMachine.execute image slide Nat.toUInt8 r key msg
  guard (WideStack.lanes state == arm)
  if signed then
    -- Withhold one byte of the first update instruction in the loaded image.
    let missing := fun p => if p = slide + ChallengeLink.update then none else image p
    guard (ChallengeMachine.execute missing slide Nat.toUInt8 r key msg).isNone
  if h : msg.length = 32 then
    let m : SourceAdmission.Hash := ⟨msg.toArray,by simp [h]⟩
    let k := SignatureInput.challenge key m r
    return hex arm ++ hex (writeLE 32 k)
  else none

private def sample (n : UInt64) : ShaArm.Pair :=
  let lane := fun i => ((n*2+i)*0xab483a7658ffe239) ^^^ 0xdfb8531638324d8b
  (lane 0,lane 1)

def replay : IO Unit := do
  let some path ← IO.getEnv "FASTPQ_SHA_INPUT" | throw (IO.userError "missing input file")
  let lines ← IO.FS.lines path
  for line in lines, index in [:lines.size] do
    let some out := trace (index == 0) line
      | throw (IO.userError s!"invalid SHA trace or unequal outputs at row {index}")
    IO.println out
  if (← IO.getEnv "FASTPQ_SHA_LANES") == some "--lanes" then
    for i in [:2048] do
      let a := sample (i.toUInt64*3)
      let b := sample (i.toUInt64*3+1)
      let c := sample (i.toUInt64*3+2)
      for p in [ShaArm.sha512h a b c,ShaArm.sha512h2 a b c,ShaArm.su0 a b,ShaArm.su1 a b c] do
        IO.println s!"{p.1} {p.2}"

-- The loaded image imports FastpqDigest, which already owns main.
#eval replay
end Fastpq.Security.ShaReplay
