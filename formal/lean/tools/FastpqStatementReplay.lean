import Fastpq.Security.StatementBinding

/-! Replay the same sealed two-update statement with four distinct caller
contexts through the encoders used in the context injectivity proof. -/

open Fastpq.SmtFixedRows Fastpq.Security Fastpq.Security.StatementBinding
open Fastpq.Security.NoritoProof (Bytes)

private def fixtureDigest (tag : Nat) : Digest := fun i =>
  let bytes := (List.range 4).map fun j => (73*tag + 29*(4*i.val+j)).toUInt8
  (DecoderRefinement.little bytes).toUInt32 ||| (if i.val = 7 then 0x01000000 else 0)

private def ports : Statement :=
  ⟨⟨fixtureDigest 4,fixtureDigest 5⟩,fun i =>
    if i.val = 0 then ⟨fixtureDigest 0,fixtureDigest 1,0x89abcdef⟩
    else ⟨fixtureDigest 2,fixtureDigest 3,0x10203040⟩⟩

private def identity :=
  "fastpq:compact:v1:compact-transfer:v1:342cols:597local+83edge+243smt:65536rows".toUTF8.data.toList

private def compareBytes (dir : System.FilePath) (tag stage : String) (expected : Bytes) :
    IO Unit := do
  let actual := (← IO.FS.readBinFile (dir / s!"{tag}-{stage}.bin")).data.toList
  unless actual == expected do
    let mismatch := (actual.zip expected).takeWhile fun (a,b) => a == b
    throw (IO.userError s!"{tag} {stage} differs at byte {mismatch.length}, Rust length {actual.length}, Lean length {expected.length}")

def main (args : List String) : IO Unit := do
  let [path] := args | throw (IO.userError "expected the fixture directory")
  let dir : System.FilePath := path
  let profile := (← IO.FS.readBinFile (dir / "profile.bin")).data.toList
  unless profile.length == 3871 do throw (IO.userError "unexpected transcript descriptor size")
  let some fixed := construct ports | throw (IO.userError "invalid public marker")
  let bytes := (List.range 16384).map fun i => (i*37).toUInt8
  for (tag,caller) in [("absent",none),("empty",some []),("short",some (bytes.take 257)),
      ("long",some bytes)] do
    let src : Source := ⟨identity,fixed,caller⟩
    let payload := src.payload
    let ctx := src.encoded
    let pref := absorbed profile ctx
    compareBytes dir tag "statement" payload
    compareBytes dir tag "context" ctx
    compareBytes dir tag "prefix" pref
    IO.println s!"Matched {tag} caller, {payload.length} statement bytes, {ctx.length} context bytes, {pref.length} prefix bytes."
