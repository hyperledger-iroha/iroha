import Fastpq.Security.EffectFrame

/-! Compare compiled Rust outer frames at one, two and five effects.
The payloads cover both sides of the compact length boundary at 128. -/

open Fastpq.Security.EffectFrame
open Fastpq.Security.NoritoProof (Bytes)

private def blob (n tag : Nat) : Bytes :=
  (List.range n).map fun i => (31*i+tag).toUInt8

private def fixture (n : Nat) : Batch :=
  let rows := (List.range (2*n)).map fun i => blob (127+i) (i+3)
  let roots := (List.range (n-1)).map fun i => Vector.replicate 32 (2*i+3).toUInt8
  ⟨n.toUInt32,blob 173 1,⟨blob 156 4,Vector.replicate 32 17,rows,blob (n*413) 2⟩,roots⟩

private def compareFrame (dir : System.FilePath) (tag : String) (expected : Bytes) :
    IO Unit := do
  let actual := (← IO.FS.readBinFile (dir / s!"{tag}.bin")).data.toList
  unless actual == expected do
    let same := (actual.zip expected).takeWhile fun (a,b) => a == b
    throw (IO.userError s!"{tag} differs at byte {same.length}, Rust {actual.length}, Lean {expected.length}")
  IO.println s!"Matched {tag}, {actual.length} bytes."

def main (args : List String) : IO Unit := do
  let [path] := args | throw (IO.userError "expected the fixture directory")
  for n in [1,2,5] do
    let b := fixture n
    compareFrame path s!"batch-{n}" (batch b)
    for i in [:n] do
      let some bytes := select b i.toUInt32 | throw (IO.userError "ordinal rejected")
      compareFrame path s!"segment-{n}-{i}" bytes
    if (select b n.toUInt32).isSome then throw (IO.userError "out-of-range ordinal accepted")
    if (select { b with roots := b.roots ++ [Vector.replicate 32 1] } 0).isSome then
      throw (IO.userError "extra root accepted")
