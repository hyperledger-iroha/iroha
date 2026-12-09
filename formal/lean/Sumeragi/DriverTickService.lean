import Sumeragi.DriverTick
import Sumeragi.DriverOrdering
import Sumeragi.DriverTimeoutReservation

/-! One active view's timer, successful timeout signing and ordered service
of its broadcast at Kernel::effect. Record and packet identities are the
observations of complete Rust objects used by the driver projection. -/
namespace Sumeragi.DriverTickService
open DriverTick DriverTimeoutReservation

structure Context (QC Signature : Type) where
  domain : Domain Nat Nat
  slot : Nat
  index : Nat
  keyAt : Nat → Nat
  qcView : QC → View
  sign : Nat → SignFields Nat Nat → Option Signature
  liveQC : Option QC
  liveLoad : List UInt8
  hasPeers : Bool
  recordId : Reservation QC → Nat
  packetId : Vote Nat Nat QC Signature → Nat

def Context.owner (c : Context α σ) : DriverPersistence.Key := ⟨c.domain.instanceId, c.keyAt c.slot⟩

/-- The observed result of the signing call for this invocation. Both the
control-flow outcome and the transported vote read this same result. -/
def Context.vote (c : Context α σ) (r : Reservation α) := buildTimeout c.domain c.slot c.index c.qcView r c.sign

def Context.packet (c : Context α σ) (v : Vote Nat Nat α σ) : DriverBarrier.Action :=
  {kind := .Broadcast, id := c.packetId v, bytes := DriverBarrier.timeoutPayloadBytes}

private def input (c : Context α σ) (s : State α) (current wanted : View) : Input α :=
  let base := Input.mk current wanted c.liveQC c.liveLoad true false c.hasPeers
  withSigner c.domain c.slot c.index c.qcView c.sign s base

def reservation (c : Context α σ) (s : State α) (v : View) := chosen s (input c s v v)

/-- Events from the due-view branch after build, stage and retransmit handlers. -/
def tickOutput (c : Context α σ) (s : State α) (r : ViewDeadline.Round) (duration now : Millis) :
    List (Output α) :=
  match ViewDeadline.request true s.fence r duration now with
  | none => []
  | some w => (attempt s (input c s r.view w)).2

/-- Feed the reducer's ordered observations to Kernel::route. The local signing
call does not emit a driver action. A broadcast forwards the returned signed
vote, retaining its identity and payload_bytes result. -/
def routeOutputs (c : Context α σ) (s : DriverPipeline.State) :
    List (Output α) → DriverPipeline.State × List DriverBarrier.Action
  | [] => (s, [])
  | .persist r :: tail => routeOutputs c (DriverPipeline.routeRecord s c.owner (c.recordId r)) tail
  | .sign _ :: tail => routeOutputs c s tail
  | .broadcast r :: tail =>
    match c.vote r with
    | none => routeOutputs c s tail
    | some vote =>
      let (next, immediate) := DriverPipeline.routeHeld s (c.packet vote)
      let (last, rest) := routeOutputs c next tail
      (last, immediate.toList ++ rest)

def recorded (c : Context α σ) (s : DriverPipeline.State) (r : Reservation α) :=
  DriverPipeline.routeRecord s c.owner (c.recordId r)

/-- Check capacity at the actual admission point after any queued same-key
record has been superseded. Existing unrelated held effects are allowed. -/
def Fits (c : Context α σ) (s : DriverPipeline.State) (r : Reservation α) (v : Vote Nat Nat α σ) :=
  let b := (recorded c s r).barrier
  b.held.length + 1 ≤ b.effectsLimit ∧ b.bytes + (c.packet v).bytes ≤ b.bytesLimit

/-- A free action slot suffices only when held bulk bytes already fit their
limit. Rust charges zero bulk bytes for the timeout itself. -/
theorem fits_iff (c : Context α σ) (s : DriverPipeline.State) (r : Reservation α) (v : Vote Nat Nat α σ) :
    Fits c s r v ↔
      (recorded c s r).barrier.held.length < (recorded c s r).barrier.effectsLimit ∧
      (recorded c s r).barrier.bytes ≤ (recorded c s r).barrier.bytesLimit := Iff.rfl

/-- No immediate publication. The exact newly held broadcast is returned
after the preceding effects, by the time every outstanding write is serviced. -/
def Delivered (c : Context α σ) (s : DriverPipeline.State) (outputs : List (Output α))
    (r : Reservation α) (v : Vote Nat Nat α σ) (now : Millis) : Prop :=
  let recState := recorded c s r
  let routed := routeOutputs c s outputs
  let finish := DriverOrdering.cycles now (DriverPersistence.live routed.1.writes).length routed.1
  routed.2 = [] ∧ (DriverPersistence.live routed.1.writes).length ≤
      (DriverPersistence.live s.writes).length + 1 ∧
    routed.1.barrier.held = recState.barrier.held ++ [(recState.writes.last, c.packet v)] ∧
    finish.1.barrier.pending = none ∧ finish.2 = recState.barrier.held.map Prod.snd ++ [c.packet v]

theorem routeAndService {c : Context α σ} {s : DriverPipeline.State} {r : Reservation α}
    {v : Vote Nat Nat α σ} {outputs : List (Output α)} {stored} (path : DriverPipeline.Reached stored s)
    (room : s.writes.last + 1 < 2^64) (order : outputs = [.persist r, .sign r, .broadcast r])
    (signed : c.vote r = some v) (fits : Fits c s r v) (now : Millis)
    (ready : DriverPersistence.due s.writes now = true) : Delivered c s outputs r v now := by
  subst outputs
  let recState := recorded c s r
  let packet := c.packet v
  let routed := DriverPipeline.routeHeld recState packet
  have reach : DriverPipeline.Reached stored routed.1 := .offer (.record path c.owner (c.recordId r) room) packet
  have gated : DriverBarrier.gated packet = true := rfl
  have admitted := DriverBarrier.heldOnAdmit recState.barrier recState.writes.last packet rfl gated
  have delayed : routed.2 = none := congrArg Prod.snd admitted
  have held : routed.1.barrier.held = recState.barrier.held ++ [(recState.writes.last,packet)] := by
    change (DriverBarrier.admit recState.barrier packet).1.held = _
    rw [admitted]
    exact DriverBarrier.holdBroadcastWithinLimits rfl fits.1 fits.2
  have forwarded : routeOutputs c s [.persist r, .sign r, .broadcast r] = (routed.1, []) := by
    simp only [routeOutputs, signed, List.append_nil]
    change (_, routed.2.toList) = _
    rw [delayed]
    rfl
  obtain ⟨cleared, _, released⟩ := DriverOrdering.drainAfterWrites reach now ready
  have count : (DriverPersistence.live routed.1.writes).length ≤ (DriverPersistence.live s.writes).length + 1 := by
    change (s.writes.flight.toList ++ (s.writes.waiting.filter _ ++ [_])).length ≤
      (s.writes.flight.toList ++ s.writes.waiting).length + 1
    simp only [List.length_append, List.length_singleton]
    have bound (p : DriverPersistence.Entry → Bool) :
        s.writes.flight.toList.length + ((s.writes.waiting.filter p).length + 1) ≤
          s.writes.flight.toList.length + s.writes.waiting.length + 1 := by
      have := List.length_filter_le p s.writes.waiting
      omega
    exact bound _
  unfold Delivered
  rw [forwarded]
  exact ⟨rfl, count, held, cleared,
    by simpa only [held, List.map_append, List.map_cons, List.map_nil] using released⟩

/-- A sampled loop reaches a persistent view deadline, with at most epsilon
between adjacent successful service samples. The round and signer fence are
the stable observations at the view branch. A successful signer has peers,
the barrier has capacity, and the quiet writer services all outstanding work
successfully at or after its retry deadline. The two bounds have different
units: local milliseconds to Tick, and writer cycles from admission to effect. -/
theorem dueViewToEffect (c : Context α σ) (s : State α) (pre : DriverPipeline.State)
    (round : ViewDeadline.Round) (duration d clock serviceNow : Millis) (epsilon n : Nat)
    (states : Nat → Core) (queues : Nat → Queues) (sample : Nat → Millis)
    (start : (sample 0).val ≤ d.val) (crosses : d.val ≤ (sample n).val)
    (gaps : ∀ j < n, (sample (j+1)).val ≤ (sample j).val + epsilon)
    (active : ∀ j ≤ n, (∀ k < j, (sample k).val < d.val) →
      (states j).halted = false ∧ (states j).atSlot .view = some d)
    (stillDue : ViewDeadline.deadline round duration ≤ d.val)
    (fresh : ∀ old ∈ s.fence, old.val < round.view.val)
    (v : Vote Nat Nat α σ) (signs : c.vote (reservation c s round.view) = some v)
    (peers : c.hasPeers = true) {stored} (path : DriverPipeline.Reached stored pre)
    (room : pre.writes.last + 1 < 2^64) (fits : Fits c pre (reservation c s round.view) v)
    (ready : DriverPersistence.due pre.writes serviceNow = true) :
    ∃ j ≤ n, d.val ≤ (sample j).val ∧ (sample j).val ≤ d.val + epsilon ∧
      nextInput (states j) (queues j) (sample j) = some (.timer, queues j) ∧
      ViewDeadline.request true s.fence round duration (clockAtHandle clock (sample j)) = some round.view ∧
      Delivered c pre (tickOutput c s round duration (clockAtHandle clock (sample j)))
        (reservation c s round.view) v (clockAtHandle serviceNow (sample j)) := by
  obtain ⟨j, bound, lo, hi, picked, live, view⟩ :=
    tickWithin states queues sample .view d epsilon n start crosses gaps active
  have request := (dueViewRequestsTimeout _ (queues j) _ clock live round s.fence duration d view lo stillDue fresh).2
  let i := input c s round.view round.view
  have allowed : permitted s i = true := freshPermitted rfl rfl fresh
  have ok : i.succeeds = true := by
    change (c.vote (reservation c s round.view)).isSome = true
    simp [signs]
  have readyAfter : DriverPersistence.due pre.writes (clockAtHandle serviceNow (sample j)) = true := by
    cases retry : pre.writes.retryAt <;> simp [DriverPersistence.due, retry, clockAtHandle] at ready ⊢
    omega
  refine ⟨j, bound, lo, hi, picked, request, routeAndService path room ?_ signs fits _ readyAfter⟩
  simpa only [tickOutput, request] using successfulOutput (i := i) allowed ok peers

/-- The first write belongs to a different signer. Two worker cycles release
the view-three vote; the first successful write cannot release it. -/
private def exercise : Prop :=
  let c : Context Nat Nat := ⟨⟨7,8,9⟩, 1, 2, id, fun _ => 2, fun _ f => some (100 + f.view.val),
    some 2, [1], true, fun r => 10 + r.view.val, fun v => 1000 + v.signature⟩
  let s : State Nat := ⟨none, none, none⟩
  let round : ViewDeadline.Round := ⟨1,3,some 1,1,0⟩
  let timer : Core := ⟨false, fun k => if k = .view then some 11 else none⟩
  let queues : Queues := ⟨[21], [36]⟩
  let pre := DriverPipeline.routeRecord (DriverPipeline.initial ⟨1,1⟩ 1 0) ⟨7,4⟩ 77
  let out := tickOutput c s round 10 (clockAtHandle 1 11)
  let routed := (routeOutputs c pre out).1
  let r := reservation c s 3
  let v : Vote Nat Nat Nat Nat := ⟨c.domain, ⟨3,some 2,[1]⟩, 2, 103⟩
  nextInput timer queues 10 = some (.localEvent 21, ⟨[],[36]⟩) ∧
    nextInput timer queues 11 = some (.timer, queues) ∧ c.vote r = some v ∧
    out = [.persist r,.sign r,.broadcast r] ∧ Delivered c pre out r v 12 ∧
    (DriverOrdering.cycles 12 1 routed).2 = [] ∧
    (DriverOrdering.cycles 12 2 routed).2 = [c.packet v]

example : exercise := by unfold exercise Delivered; decide +kernel

/-- A protected block may leave the queue above its byte limit. With a slot
still free, even the zero-bulk timeout is then the only droppable entry. -/
example :
    let protectedBlock : DriverBarrier.Action := {kind := .CommitBlock, bytes := 6}
    let timeout : DriverBarrier.Action := {kind := .Broadcast, bytes := DriverBarrier.timeoutPayloadBytes}
    let b := DriverBarrier.persisting {effectsLimit := 2, bytesLimit := 5} 1
    let over := (DriverBarrier.admit b protectedBlock).1
    over.held.length < over.effectsLimit ∧ over.bytesLimit < over.bytes ∧
      (DriverBarrier.admit over timeout).1.held = [(1,protectedBlock)] := by decide +kernel

end Sumeragi.DriverTickService
