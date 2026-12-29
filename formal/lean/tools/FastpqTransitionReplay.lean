import FastpqTransitionMaterial
import FastpqTapeInput

/-! Rebuild the complete execution-effect statement from the original
chronological effects. Rust supplies the six advertised input fields.
The external comparison checks each emitted byte and digest. -/
namespace Fastpq.Security.TransitionReplay
open PaymentDigest (hex)
open TapeInput (bytes)
open TransitionStatement (Statement)

private def inputs (line : String) : Option EffectPublic.Public := do
  let [dsid,slot,old,new,perm,tx] := line.splitOn "\t" | none
  let n ← slot.toNat?
  guard (n < 2^64)
  return ⟨⟨(← bytes 16 dsid).toList,n.toUInt64,← bytes 32 perm,← bytes 32 tx⟩,
    ← bytes 32 old,← bytes 32 new⟩

private def run : IO Unit := do
  let some file ← IO.getEnv "FASTPQ_TRANSITION_PUBLIC" | throw (IO.userError "missing public inputs")
  let some p := inputs (← IO.FS.readFile file).trimAscii.toString
    | throw (IO.userError "invalid public fields")
  let c ← TapeInput.readContext
  let t ← TapeInput.load
  let lim : FundedTape.Limits := ⟨2*t.length,8*t.length⟩
  let some o := FundedTape.prepare t lim | throw (IO.userError "preparation failed")
  unless p.inputs.dataSpace == SourceAdmission.dsid c.2.dataSpace &&
      EffectPublic.read (EffectPublic.body p) == some p do
    throw (IO.userError "invalid public input bytes")
  IO.println (String.intercalate "\t" ["public",hex (EffectPublic.body p),hex (EffectPublic.frame p)])
  let xs := TransitionRows.rows t o
  unless xs.length == 2*t.length do throw (IO.userError "wrong transition count")
  for (x,i) in xs.zipIdx do
    let frame := TransitionWire.rowFrame x
    unless TransitionWire.readRowFrame frame == some x do throw (IO.userError "bad row")
    IO.println (String.intercalate "\t" ["transition",toString i,hex (TransitionWire.body x),hex frame])
  let ordering := TransitionWire.digest xs
  let vector := TransitionWire.frame xs
  unless TransitionWire.readFrame vector == some xs &&
      TransitionWire.bounded xs vector.length == some (ordering,vector.length) &&
      (TransitionWire.bounded xs (vector.length-1)).isNone do
    throw (IO.userError "ordering frame limit")
  IO.println (String.intercalate "\t" ["sequence",hex (TransitionWire.sequence xs),
    hex vector,hex ordering.toList])
  let some roots := TransitionTree.derive t o | throw (IO.userError "invalid update tree")
  unless roots.oldRoot == p.oldRoot && roots.newRoot == p.newRoot &&
      roots.intermediate.length + 1 == t.length do throw (IO.userError "root chain mismatch")
  IO.println (String.intercalate "\t" ("intermediate" :: roots.intermediate.map (fun r => hex r.toList)))
  let s : Statement := ⟨p,ordering,xs,⟨c,t⟩⟩
  let raw := TransitionStatement.body s
  let frame := TransitionStatement.frame s
  let digest := TransitionStatement.digest s
  unless (TransitionStatement.readFrame frame).map TransitionStatement.body == some raw &&
      (TransitionStatement.read (raw ++ [0])).isNone &&
      (TransitionStatement.readFrame (frame.set 6 0)).isNone &&
      ExactWriter.bounded TransitionStatement.domain frame frame.length == some (digest,frame.length) &&
      (ExactWriter.bounded TransitionStatement.domain frame (frame.length-1)).isNone do
    throw (IO.userError "statement frame mismatch")
  let some commitment := EffectTape.digest s.tape | throw (IO.userError "journal digest")
  let leaf : SourceAdmission.Leaf := ⟨c.1,0,0,t.length.toUInt32,c.2,commitment,p.inputs.slot,
    p.inputs.permissionRoot,p.inputs.txSetHash⟩
  let n := (2*t.length).toUInt64
  let limits : TransitionLimits.Limits := ⟨t.length.toUInt64,n,frame.length.toUInt64⟩
  let short := {limits with maxPublicBytes := limits.maxPublicBytes-1}
  let some made := TransitionMaterial.generate leaf s.tape lim limits n
    | throw (IO.userError "source materialization")
  let e : TransitionMaterial.Expectations := ⟨digest,p,commitment⟩
  unless TransitionStatement.body (TransitionMaterial.build leaf s.tape made) == raw &&
      (TransitionMaterial.verify leaf s e lim limits).isSome &&
      (TransitionMaterial.verify leaf s e lim short).isNone &&
      (TransitionMaterial.verify leaf s {e with statement := commitment} lim limits).isNone &&
      (TransitionMaterial.generate leaf s.tape lim short n).isNone &&
      (TransitionMaterial.generate leaf s.tape lim limits (n-1)).isNone do
    throw (IO.userError "producer or independent verifier limit")
  IO.println (String.intercalate "\t" ["statement",hex raw,hex frame,hex digest.toList])

#eval run
end Fastpq.Security.TransitionReplay
