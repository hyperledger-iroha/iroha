import Lean
import Sumeragi.VoteReplay

/-! Re-evaluate both vote-receipt and QC formation traces in the kernel. -/
open Lean Elab Term Sumeragi.VoteReplay

set_option maxRecDepth 65536
set_option maxHeartbeats 12000000
deriving instance ToExpr for Sumeragi.VotePool.Kind
deriving instance ToExpr for Row

-- Change the canonical contents of three real frames and repair each CRC.
-- Keep all row metadata, signatures and the rest of the native execution.
private def changedFrames (rows : List Row) : Option (List (String × List Row)) := do
  let .committee _ _ proxy ← rows[0]? | none
  let .vote j r auth packet ← rows[8]? | none
  let sig ← Sumeragi.VoteReplayWire.read (.vote j) .prepare 1 0 r packet
  let changedVote := fun index result =>
    let bytes := Sumeragi.VoteReplayWire.encode (.vote index) .prepare 1 0 result sig
    rows.set 8 (.vote j r auth bytes)
  let .qc k h v result qc members ← rows[20]? | none
  let aggregate ← Sumeragi.VoteReplayWire.read (.qc members) k h v result qc
  let first ← members.head?
  let others := (List.range 7).filter (fun i => i == proxy || (i != first && members.contains i))
  let changedQC := Sumeragi.VoteReplayWire.encode (.qc others) k h v result aggregate
  return [("claimed signer",changedVote proxy r),("result digest",changedVote j 1),
    ("certificate bitmap",rows.set 20 (.qc k h v result changedQC members))]

elab "voteCapture%" : term => do
  let some file ← IO.getEnv "SUMERAGI_LEAN_VOTE_TRACE" | throwError "missing SUMERAGI_LEAN_VOTE_TRACE"
  let input ← IO.FS.readFile file
  match parse input with
  | .ok rows =>
    unless check rows do throwError "vote capture diverges from receive and exact-quorum formation"
    let some changes := changedFrames rows | throwError "could not generate canonical wire controls"
    for (name,changed) in changes do
      if check changed then throwError "replay accepted a canonical packet with a changed {name}"
    return toExpr rows
  | .error e => throwError "could not decode vote capture: {e}"

private def observed : List Row := voteCapture%

example : replay observed = some 18 := verified (by decide +kernel)
