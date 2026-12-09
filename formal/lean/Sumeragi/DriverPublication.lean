import Sumeragi.DriverFileWorker
import Sumeragi.DriverOutbox
import Sumeragi.DriverTickService

/-! Local publication of one original timeout. Kernel::effect applies the
terminal recovery guard, filters local keys, and appends the send to the FIFO.
The following run models serviced polls with normal publication throughout. -/
namespace Sumeragi.DriverPublication
open DriverCoupled DriverTimeoutReservation DriverFileWorker DriverOutbox
open DriverPersistence DriverTimeoutRelease

/-- For this specified occurrence in the release prefix, return the signed
packet to the Rust dispatcher and identify the worker call that acknowledged
the covering file. An OS read returning those exact bytes reestablishes the
original fence. Later appends cannot postpone an existing FIFO slot. -/
theorem pollTimeout {c : Config α ε σ} (codec : Codec) (log : List Invocation)
    {origin before request s d} (history : DriverCoupled.Trace c (Written codec.encode log) origin before request s d)
    (finishing : Invocation) (ran : finishing ∈ log) (inFlight : d.writes.flight = some (owned finishing))
    (now : Time) (pre post : List DriverBarrier.Action)
    (occurrence : (complete codec.encode d finishing now).2 = pre ++ c.broadcast (chosen before request) :: post)
    (own coreKeys committee : List Nat) (otherTargets : DriverBarrier.Action → List Nat)
    (other : DriverBarrier.Action → List Op) (old : List Op) (service : List (List Op))
    (peers : recipients own (recipients coreKeys committee) ≠ [])
    (enough : (old ++ pre.flatMap (operations own
      (timeoutTargets (c.broadcast (chosen before request)) coreKeys committee otherTargets) other)).length /
        limit < service.length) :
    let r := chosen before request
    let a := c.broadcast r
    let to := timeoutTargets a coreKeys committee otherTargets
    ∃ sig w bytes next,
      c.sign c.slot ⟨c.domain,r.view,r.carried.map c.qcView,r.load⟩ = some sig ∧
      c.readPacket a.id = some ⟨c.domain,r,c.index,sig⟩ ∧
      (polls (old ++ (complete codec.encode d finishing now).2.flatMap (operations own to other)) service)[
        (old ++ pre.flatMap (operations own to other)).length]? =
          some (.send (recipients own (recipients coreKeys committee)) a.id) ∧
      w ∈ log ∧ w.key = c.owner ∧ origin ≤ w.seq ∧ lastFile c.owner
        (complete codec.encode d finishing now).1.receipts = some (owned w) ∧
      (run codec.encode w).1.acknowledged = some bytes ∧
      (∀ stage ∈ DriverPipeline.stages, w.step stage = true) ∧
      (codec.read c.owner bytes).bind c.decode = some next ∧ RestartFence r next := by
  have member : c.broadcast (chosen before request) ∈ (complete codec.encode d finishing now).2 := by
    rw [occurrence]; simp
  obtain ⟨sig,w,bytes,next,mem,signed,wire,lo,key,file,_,ack,stages,decoded,fence⟩ :=
    releasedTimeout codec log history finishing ran inFlight now member
  obtain ⟨same,identity⟩ := exactWire c wire
  have kind : (c.broadcast (chosen before request)).kind = .Broadcast := by rw [same]; rfl
  refine ⟨sig,w,bytes,next,signed,identity,?_,mem,key,lo,file,ack,stages,decoded,fence⟩
  rw [occurrence]
  let dest := timeoutTargets (c.broadcast (chosen before request)) coreKeys committee otherTargets
  have remote : recipients own (dest (c.broadcast (chosen before request))) ≠ [] := by
    simpa [dest, timeoutTargets] using peers
  simpa only [dest,timeoutTargets,if_pos rfl] using
    pollReleasedAt own dest other _ kind old pre post service remote enough

open DriverTickService in
/-- Apply the local-send bound to the writer-service conclusion of
`DriverTickService.dueViewToEffect`. Earlier effects can add reports and sends.
The bound starts with the number of operations ahead of the selected send. -/
theorem servicedToPoll {c : Context α σ} {s out r v now} (served : Delivered c s out r v now)
    (own : List Nat) (to : DriverBarrier.Action → List Nat) (other : DriverBarrier.Action → List Op)
    (old : List Op) (loads : List (List Op)) (peers : recipients own (to (c.packet v)) ≠ [])
    (enough : (old ++ ((recorded c s r).barrier.held.map Prod.snd).flatMap
      (operations own to other)).length / limit < loads.length) :
    let routed := routeOutputs c s out
    let released := (DriverOrdering.cycles now (live routed.1.writes).length routed.1).2
    Op.send (recipients own (to (c.packet v))) (c.packet v).id ∈
      polls (old ++ released.flatMap (operations own to other)) loads := by
  dsimp only
  rw [served.2.2.2.2]
  exact pollReleased own to other (c.packet v) rfl old _ [] loads peers enough

end Sumeragi.DriverPublication
