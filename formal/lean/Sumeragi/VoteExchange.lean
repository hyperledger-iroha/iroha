import Sumeragi.ReceivedQuorum
import Sumeragi.VotePoolAgreement

/-! One published Prepare or Commit vote from its polled sender slot to a
served vote at its destination. The link records an observed delivery for
that operation and recipient occurrence. Network delivery, decoding, open
gates and finite ingress service are explicit interfaces. -/
namespace Sumeragi.VoteExchange
open DriverOutbox DriverTransport VoteIngress VotePool ReceivedQuorum

inductive Cast : Type → Type 1 where
  | prepare (c : DriverPrepare.Config α Nat) : Cast (DriverPrepare.Packet Nat)
  | commit (c : DriverCommitPublication.PacketCodec) : Cast DriverVoteRoute.SignedCommit

def Cast.source : Cast P → DriverVoteFrame.Source P
  | .prepare c => .prepare c | .commit c => .commit c

def Cast.project : Cast P → P → Vote
  | .prepare _ => preparePacket | .commit _ => commitPacket

private theorem castInstance (s : Cast P) (v : P) :
    s.source.instanceId v = (s.project v).fields.instanceId := by cases s <;> rfl

structure Dispatch where
  pending : List Op
  loads : List (List Op)
  worker : Nat → Op → Result
  opIndex : Nat
  peerIndex : Nat

def Dispatch.call (s : Dispatch) : Option (Nat × Frame) := do
  let (_, result) ← (dispatchLoop s.worker 0 (polls s.pending s.loads))[s.opIndex]?
  result.sends.physical[s.peerIndex]?

structure Endpoint where
  decode : List UInt8 → Option Vote
  openWire : Bool
  admission : Admission
  queue : Queue Vote
  every : Nat
  core : Receiver

/-- External observation indexed by operation, destination occurrence, remote
key and actual frame. An arrival identifies the authenticated immediate sender
and bytes presented to the selected destination's deliver method. -/
abbrev Link := Nat → Nat → Nat → Frame → Option (Nat × List UInt8)

def receiveCall (s : Dispatch) (link : Link) (nodes : Nat → Endpoint) : Option (Nat × Nat × Queue Vote) := do
  let (dest, frame) ← s.call
  let (sender, bytes) ← link s.opIndex s.peerIndex dest frame
  let rx := nodes dest
  let after ← admitFrame rx.decode (fun v => v.fields.instanceId) rx.openWire rx.admission sender bytes rx.queue
  return (dest, sender, after)

def wireFrame (v : Vote) (bytes : List UInt8) : Frame :=
  ⟨v.fields.instanceId, DriverVoteFrame.Class.control.id, bytes⟩

def queued (rx : Endpoint) (sender : Nat) (v : Vote) := pushVote rx.queue rx.admission.cap sender v

structure Passage (s : Dispatch) (link : Link) (nodes : Nat → Endpoint) (dest sender : Nat)
    (v : Vote) (bytes : List UInt8) (serviceIndex : Nat) : Prop where
  called : s.call = some (dest, wireFrame v bytes)
  arrived : link s.opIndex s.peerIndex dest (wireFrame v bytes) = some (sender,bytes)
  accepted : receiveCall s link nodes = some (dest,sender,queued (nodes dest) sender v)
  serviced : (drain (nodes dest).every (queued (nodes dest) sender v)
    (queued (nodes dest) sender v).rows.length)[serviceIndex]? = some (Envelope sender v)
  laneDrained : ((drain (nodes dest).every (queued (nodes dest) sender v)
    (queued (nodes dest) sender v).rows.length).drop (serviceIndex+1)).filter (fromLane .control sender) = []

private theorem latest {e : Entry Vote} {xs : List (Entry Vote)} (member : e ∈ xs) :
    ∃ pre post, xs = pre ++ e :: post ∧ e ∉ post := by
  induction xs with
  | nil => contradiction
  | cons a xs ih =>
    by_cases old : e ∈ xs
    · obtain ⟨pre,post,cut,last⟩ := ih old
      exact ⟨a :: pre,post,by rw [cut]; rfl,last⟩
    · have eq := (List.mem_cons.mp member).resolve_right old
      exact ⟨[],xs,by simp [eq],old⟩

/-- The supplied poll and packet-read equalities are those exported by
polledPrepare and polledCommit. Repeated sends and peer keys retain their
selected ordinals. Both validators use the very same encoded bytes. -/
theorem exchanged (s : Cast P) (tx : Dispatch) (link : Link) (nodes : Nat → Endpoint)
    {id : Nat} {packet : P} {peers : List Nat} {dest sender : Nat} {bytes : List UInt8}
    (readPacket : s.source.read id = some packet)
    (polled : (polls tx.pending tx.loads)[tx.opIndex]? = some (.send peers id))
    (recipient : peers[tx.peerIndex]? = some dest)
    (width outer : Nat) (encode : P → Option (List UInt8)) (steps : Steps)
    (earlier : ∀ j x, j < tx.opIndex → (polls tx.pending tx.loads)[j]? = some x → (tx.worker j x).stopped = false)
    (selected : tx.worker tx.opIndex (.send peers id) = dispatchSend width outer (s.source.wire encode) steps peers id)
    (entered : admits width outer = true) (encoded : encode packet = some bytes)
    (gate : ∀ i p, i ≤ tx.peerIndex → peers[i]? = some p → admits width (steps i p).gateWord = true)
    (normal : ∀ i p, i < tx.peerIndex → peers[i]? = some p → (steps i p).outcome ≠ .unwind)
    (arrival : link tx.opIndex tx.peerIndex dest (wireFrame (s.project packet) bytes) = some (sender,bytes))
    (decoded : (nodes dest).decode bytes = some (s.project packet))
    (openWire : (nodes dest).openWire = true)
    (openGates : let a := (nodes dest).admission
      a.gateOpen = true ∧ a.alive = true ∧ a.lockAcquired = true ∧ a.stillOpen = true ∧ a.stillAlive = true)
    (context : (s.project packet).fields.instanceId = (nodes dest).admission.instanceId)
    (remote : sender ∉ (nodes dest).admission.own)
    (room : (nodes dest).queue.sinceBulk + (queued (nodes dest) sender (s.project packet)).rows.length < 2^32) :
    ∃ turn, Passage tx link nodes dest sender (s.project packet) bytes turn := by
  let f := wireFrame (s.project packet) bytes
  have framed : frame (s.source.wire encode) id = some f := by
    simp [frame, DriverVoteFrame.Source.wire, readPacket, encoded, f, wireFrame, castInstance,
      (DriverVoteFrame.declaredControl s.source.kind).2]
  have polledAt := reachedPolledSendAt polled tx.worker width outer (s.source.wire encode) steps earlier selected
  have callAt := visitSelected width steps f 0 tx.peerIndex peers dest recipient (by simpa using gate)
    (by simpa using normal)
  have called : tx.call = some (dest,f) := by
    simpa [Dispatch.call,polledAt,dispatchSend,entered,framed] using callAt
  obtain ⟨accepted,member⟩ := delivered (nodes dest).decode (s.project packet) decoded
    (nodes dest).admission sender (nodes dest).queue (nodes dest).every openGates context remote room
  -- The new envelope was appended behind any equal retained copies in this
  -- peer's FIFO. Select the last equal envelope in the quiet drain.
  obtain ⟨pre,post,cut,last⟩ := latest member
  let q := queued (nodes dest) sender (s.project packet)
  let lane := fromLane (P := Vote) .control sender
  have endOfLane : ((drain (nodes dest).every q q.rows.length).filter lane).getLast? =
      some (Envelope sender (s.project packet)) := by
    rw [drainFIFO q _ _ _ _ rfl room]
    simp [q,queued,pushVote,fromLane,Envelope]
  have laneCut : drain (nodes dest).every q q.rows.length = pre ++ Envelope sender (s.project packet) :: post := cut
  rw [laneCut] at endOfLane
  have finished : post.filter lane = [] := by
    apply List.getLast?_eq_none_iff.mp
    cases h : (post.filter lane).getLast? with
    | none => rfl
    | some e =>
      have front : lane (Envelope sender (s.project packet)) = true := by simp [lane,fromLane,Envelope]
      have eq : e = Envelope sender (s.project packet) := by
        simpa [List.filter_cons,front, List.getLast?_cons, h] using endOfLane
      exact False.elim (last (eq ▸ (List.mem_filter.mp (List.mem_of_getLast? h)).1))
  refine ⟨pre.length,called,arrival,by simp [receiveCall,called,f,arrival,openWire,accepted,queued],?_,?_⟩
  · simp [queued,cut]
  · simpa [queued,cut,lane] using finished

/-- Inspect the result of the actual popped vote's step in the receiver
state at that turn. All preceding turns may have changed the pool. -/
def certificateAt (r : Receiver) (agg : Aggregate) (raise : Raise) (p : Pool)
    (served : List (Entry Vote)) (i : Nat) : Option QC := do
  let e ← served[i]?
  match e.payload with
  | .vote v => (step r agg raise p e.peer v).2
  | _ => none

theorem Passage.certified {s link nodes dest sender v bytes i} (path : Passage s link nodes dest sender v bytes i)
    {c : Committee} {h : History c} {d : VotePoolAgreement.Domain} {agg raise pool qc}
    (sameCommittee : (nodes dest).core.config.committee = c.members)
    (auth : VotePoolAgreement.Authenticated h d (nodes dest).core.authentic)
    (held : Custody c.members.length pool (nodes dest).core.authentic)
    (reentry : ∀ p st, Custody c.members.length p (nodes dest).core.authentic →
      Custody c.members.length (raise p st).1 (nodes dest).core.authentic)
    (formed : let q := queued (nodes dest) sender v
      certificateAt (nodes dest).core agg raise pool (drain (nodes dest).every q q.rows.length) i = some qc) :
    qc.fields = v.fields ∧ d.matches v.fields ∧ Certified h (VotePoolAgreement.event v.fields) := by
  have yes : (step (nodes dest).core agg raise pool sender v).2 = some qc := by
    simpa only [certificateAt,path.serviced,Option.bind_some,Envelope] using formed
  obtain ⟨_,_,_,_,_,same,exactQC⟩ := ReceivedQuorum.formed
    (by simpa only [sameCommittee] using held) (by simpa only [sameCommittee] using reentry) yes
  rw [sameCommittee] at exactQC
  exact ⟨same,same ▸ VotePoolAgreement.certified auth exactQC⟩

end Sumeragi.VoteExchange
