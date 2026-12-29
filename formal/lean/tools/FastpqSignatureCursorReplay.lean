import FastpqSignedFields

/-! Compare the owning compact signature decoder and the transaction tuple
field separately. The single-signature policy adds the 64-byte requirement.
The test vectors fit the per-field ceiling and allocation grants succeed. -/
namespace Fastpq.Security.SignatureCursorReplay
open NoritoProof (Bytes)

def read (framed : Bool) (raw : Bytes) : Option Bytes × Option Bytes :=
  let unpack := SignatureCursor.unpack (2^24) (fun _ => true)
  if framed then
    ((CompactFields.one raw).bind unpack, SignedFields.signature (2^24) (fun _ => true) raw)
  else
    let sig := unpack raw
    (sig,sig)

theorem projected (raw : Bytes) :
    (read true raw).2 = (read true raw).1.filter (fun xs => xs.length == 64) := by
  simp only [read,↓reduceIte,SignedFields.signature,bind]
  cases CompactFields.one raw with
  | none => rfl
  | some body =>
    simp only [Option.bind_some]
    cases SignatureCursor.unpack (2^24) (fun _ => true) body with
    | none => rfl
    | some sig => simp [Option.filter]

private def display : Option Bytes → String
  | none => "-"
  | some xs => String.intercalate "," (xs.map fun n => toString n.toNat)

def replay (path : System.FilePath) : IO Unit := do
  for line in (← IO.FS.lines path) do
    let label::kind::xs := line.splitOn " " | throw (IO.userError "missing label")
    unless kind == "I" || kind == "T" do throw (IO.userError s!"unknown reader {kind}")
    let raw ← xs.mapM fun x => do
      let some n := x.toNat? | throw (IO.userError s!"invalid byte in {label}")
      if n ≥ 256 then throw (IO.userError s!"out-of-range byte in {label}")
      return UInt8.ofNat n
    let (owner,observed) := read (kind == "T") raw
    IO.println s!"{label} {kind} {display owner} {display observed}"

end Fastpq.Security.SignatureCursorReplay

def main (args : List String) : IO Unit := do
  let [path] := args | throw (IO.userError "expected vector path")
  Fastpq.Security.SignatureCursorReplay.replay path
