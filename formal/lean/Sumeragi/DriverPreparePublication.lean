import Sumeragi.DriverPrepare
import Sumeragi.DriverFileWorker

/-! The Prepare signer, same-key file and polled peer send. The signing and
execution-admission interfaces authenticate newly produced signatures. An
existing cache must already authenticate the full vote under its signing key. -/
namespace Sumeragi.DriverPreparePublication
open DriverPrepare DriverPersistence DriverPipeline DriverTimeoutRelease DriverVoteRoute DriverOutbox

theorem polledPrepare {c : DriverPrepare.Config α σ} (codec : DriverFileWorker.Codec)
    (log : List DriverFileWorker.Invocation) {origin before service i routing sig dst s d}
    (history : DriverPrepare.Trace c (DriverFileWorker.Written codec.encode log) origin before service i routing sig dst s d)
    (job : DriverFileWorker.Completion) (seen : job.observed log) (flight : d.writes.flight = some job.entry)
    (kept : job.full = false ∨ job.ok codec.encode = true) (now : Time)
    (pre post : List DriverBarrier.Action) (out : (job.finish codec.encode d now).2 = pre ++ dst.action :: post)
    (own : List Nat) (targets : DriverBarrier.Action → List Nat) (other : DriverBarrier.Action → List Op)
    (old : List Op) (loads : List (List Op)) (remote : recipients own dst.peers ≠ [])
    (count : (old ++ pre.flatMap (operations own (destinations dst targets) other)).length / limit < loads.length) :
    c.readPacket dst.action.id = some (c.packet i.candidate sig) ∧ Authentic c i.candidate sig ∧
    (cache before i.candidate = some sig ∨ ∃ a, i.admission = some a ∧
      candidateAllowed c before i routing.stage a = true ∧ service.check a (request c i) = true ∧
      service.sign c.slot c.domain i.candidate = some sig) ∧
    (polls (old ++ (job.finish codec.encode d now).2.flatMap (operations own (destinations dst targets) other)) loads)[
      (old ++ pre.flatMap (operations own (destinations dst targets) other)).length]? =
        some (.send (recipients own dst.peers) (c.packetId (c.packet i.candidate sig))) ∧
    ∃ w ∈ log, ∃ bytes snap, origin ≤ w.seq ∧ w.key = c.owner ∧
      lastFile c.owner (job.finish codec.encode d now).1.receipts = some (DriverFileWorker.owned w) ∧
      (DriverFileWorker.run codec.encode w).1.acknowledged = some bytes ∧
      (codec.read c.owner bytes).bind c.decode = some snap ∧
      PrepareReservation.Compatible i.candidate snap.reservation ∧
      (i.candidate.view = snap.reservation.view →
        i.candidate.value = snap.reservation.value ∧ snap.signature = some sig) := by
  have member' : dst.action ∈ (job.finish codec.encode d now).2 := by rw [out]; simp
  obtain ⟨done,ack⟩ := DriverFileWorker.Completion.releasing seen flight kept member'
  rw [done] at out ⊢
  have pass : ToEffect (DriverFileWorker.Written codec.encode log) d dst.action (completeOk d job.entry.seq).1.receipts :=
    .released job.entry.seq ack (by rw [out]; simp)
  obtain ⟨packet,auth,cause,n,token,snap,lo,latest,written,decoded,higher,same⟩ := DriverPrepare.published history pass
  obtain ⟨w,ran,bytes,exactEntry,num,key,file,read⟩ := DriverFileWorker.recordReceipt written
  have chosen := history.selected
  refine ⟨packet,auth,cause,?_,w,ran,bytes,snap,num ▸ lo,key,exactEntry ▸ latest,file,?_,higher,same⟩
  · rw [out]; exact releasedToPollAt chosen own targets other old pre post loads remote count
  · simp [read,decoded]

end Sumeragi.DriverPreparePublication
