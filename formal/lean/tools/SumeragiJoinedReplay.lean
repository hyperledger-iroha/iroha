import Lean
import Sumeragi.JoinedReplay

open Lean Elab Term Sumeragi.JoinedReplay
set_option maxRecDepth 65536
set_option maxHeartbeats 32000000
deriving instance ToExpr for Sumeragi.StoreReplay.Identity
deriving instance ToExpr for Sumeragi.StoreReplay.Stage
deriving instance ToExpr for Sumeragi.StoreReplay.Outcome
deriving instance ToExpr for Sumeragi.StoreReplay.Snapshot
deriving instance ToExpr for Sumeragi.StoreReplay.Row
deriving instance ToExpr for Capture

private def changed (xs : List UInt8) := xs.set 0 (xs.headD 0 + 1)

elab "joinedCapture%" : term => do
  let some path ← IO.getEnv "SUMERAGI_LEAN_JOINED_TRACE" | throwError "missing joined trace"
  let .ok t := parse (← IO.FS.readFile path) | throwError "bad joined trace"
  unless verifies t do throwError "native QC, disk frame or Core feedback diverged"
  let otherDisk := t.storage.map fun
    | .request h f => .request h {f with qc := changed f.qc}
    | .observed stage outcome s => .observed stage outcome {s with
        frame := s.frame.map (fun f => {f with qc := changed f.qc})}
  -- The alternate storage history is internally consistent on its own.
  unless Sumeragi.StoreReplay.check otherDisk do throwError "invalid cross-capture mutation"
  let width := (t.size+7)/8
  let aggregate := t.certificate.drop (t.certificate.length-96)
  let voters := t.shares.map Prod.fst
  let encodeQC := fun signers sig => Sumeragi.VoteReplayWire.encodeIn t.instanceId t.epoch t.context
    width (.qc signers) .commit t.height 0 t.applied.2.1 t.applied.2.2 sig
  -- Recompute the Norito lengths and checksum for each changed QC.
  if t.size % 8 != 0 then
    let forged := encodeQC (voters ++ [t.size]) aggregate
    let some raw := readBitmap forged width | throwError "missing bitmap in mutation"
    if Sumeragi.CertificateBitmap.wellFormed t.size raw || verifies {t with certificate := forged} then
      throwError "accepted nonzero spare signer bit"
  for m in [{t with certificate := encodeQC voters (changed aggregate)}, {t with storage := otherDisk}, {t with context := changed t.context},
            {t with shares := t.shares.drop 1}, {t with certificate := changed t.certificate},
            {t with header := changed t.header}, {t with applied := (t.height,t.applied.2.1,changed t.applied.2.2)},
            {t with refused := t.genesis}, {t with feedback := (t.genesis,t.feedback.2)}] do
    if verifies m then throwError "accepted a changed joined execution"
  return toExpr t

private def observed : Capture := joinedCapture%
example : verifies observed = true := by decide +kernel
