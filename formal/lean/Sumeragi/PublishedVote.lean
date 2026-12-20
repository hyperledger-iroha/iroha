import Sumeragi.DriverPreparePublication
import Sumeragi.VoteExchange

/-! Connect the signer and the newest acknowledged sender file to the exact
packet serviced by another node. Dispatch ordinals and packet identities come
from the actual release. The network supplies arrival and the codec round trip. -/
namespace Sumeragi.PublishedVote
open DriverPersistence DriverOutbox DriverTransport DriverVoteRoute VoteExchange

/-- Outbound FIFO and file completion shared by both vote kinds. -/
structure Release (dst : Delivery) where
  file : DriverFileWorker.Codec
  log : List DriverFileWorker.Invocation
  state : DriverPipeline.State
  job : DriverFileWorker.Completion
  now : Time
  observed : job.observed log
  flight : state.writes.flight = some job.entry
  /-- Not a capacity refusal, which releases through its sequence number. -/
  kept : job.full = false ∨ job.ok file.encode = true
  before : List DriverBarrier.Action
  after : List DriverBarrier.Action
  released : (job.finish file.encode state now).2 = before ++ dst.action :: after
  own : List Nat
  targets : DriverBarrier.Action → List Nat
  other : DriverBarrier.Action → List Op
  old : List Op
  loads : List (List Op)
  remote : recipients own dst.peers ≠ []
  enough : (old ++ before.flatMap (operations own (destinations dst targets) other)).length / limit < loads.length

def Release.dispatch {dst} (r : Release dst) (worker : Nat → Op → Result) (peerIndex : Nat) : Dispatch :=
  let ops := operations r.own (destinations dst r.targets) r.other
  ⟨r.old ++ (r.job.finish r.file.encode r.state r.now).2.flatMap ops, r.loads, worker,
    (r.old ++ r.before.flatMap ops).length, peerIndex⟩

def Release.durable {dst} (r : Release dst) (origin : Nat) (owner : Key) (bytes : List UInt8) : Prop :=
  ∃ w ∈ r.log, origin ≤ w.seq ∧ w.key = owner ∧
    DriverTimeoutRelease.lastFile owner (r.job.finish r.file.encode r.state r.now).1.receipts = some (DriverFileWorker.owned w) ∧
    (DriverFileWorker.run r.file.encode w).1.acknowledged = some bytes

/-- External service and codec inputs for the specific released packet. The
caller supplies observed network arrival on the selected peer call. -/
structure Network (P : Type) where
  worker : Nat → Op → Result
  peerIndex : Nat
  dest : Nat
  sender : Nat
  link : Link
  nodes : Nat → Endpoint
  width : Nat
  outer : Nat
  steps : Steps
  encode : P → Option (List UInt8)

structure Ready (s : Cast P) {dst} (r : Release dst) (n : Network P) (id : Nat) (v : P)
    (bytes : List UInt8) : Prop where
  recipient : (recipients r.own dst.peers)[n.peerIndex]? = some n.dest
  earlier : let tx := r.dispatch n.worker n.peerIndex
    ∀ j x, j < tx.opIndex → (polls tx.pending tx.loads)[j]? = some x → (n.worker j x).stopped = false
  selected : let tx := r.dispatch n.worker n.peerIndex
    let peers := recipients r.own dst.peers
    n.worker tx.opIndex (.send peers id) = dispatchSend n.width n.outer (s.source.wire n.encode) n.steps peers id
  entered : admits n.width n.outer = true
  encoded : n.encode v = some bytes
  gate : ∀ i p, i ≤ n.peerIndex → (recipients r.own dst.peers)[i]? = some p → admits n.width (n.steps i p).gateWord = true
  normal : ∀ i p, i < n.peerIndex → (recipients r.own dst.peers)[i]? = some p → (n.steps i p).outcome ≠ .unwind
  arrival : n.link (r.dispatch n.worker n.peerIndex).opIndex n.peerIndex n.dest (wireFrame (s.project v) bytes) =
    some (n.sender,bytes)
  decoded : (n.nodes n.dest).decode bytes = some (s.project v)
  wireOpen : (n.nodes n.dest).openWire = true
  gates : let a := (n.nodes n.dest).admission
    a.gateOpen = true ∧ a.alive = true ∧ a.lockAcquired = true ∧ a.stillOpen = true ∧ a.stillAlive = true
  context : (s.project v).fields.instanceId = (n.nodes n.dest).admission.instanceId
  remote : n.sender ∉ (n.nodes n.dest).admission.own

private theorem served {s : Cast P} {dst} {r : Release dst} {n id v bytes} (ok : Ready s r n id v bytes)
    (read : s.source.read id = some v)
    (polled : let tx := r.dispatch n.worker n.peerIndex
      (polls tx.pending tx.loads)[tx.opIndex]? = some (.send (recipients r.own dst.peers) id)) :
    ∃ turn, Passage (r.dispatch n.worker n.peerIndex) n.link n.nodes n.dest n.sender (s.project v) bytes turn :=
  exchanged s _ _ _ read polled ok.recipient n.width n.outer n.encode n.steps ok.earlier ok.selected
    ok.entered ok.encoded ok.gate ok.normal ok.arrival ok.decoded ok.wireOpen ok.gates ok.context ok.remote

/-- Authenticated Prepare from its actual fresh signing or matching cache,
through the covering same-key record to the recipient's service ordinal. -/
theorem prepare {c : DriverPrepare.Config α Nat} {dst} (r : Release dst)
    {origin before service i routing sig state}
    (history : DriverPrepare.Trace c (DriverFileWorker.Written r.file.encode r.log)
      origin before service i routing sig dst state r.state)
    (n : Network (DriverPrepare.Packet Nat)) {bytes}
    (net : Ready (.prepare c) r n (c.packetId (c.packet i.candidate sig)) (c.packet i.candidate sig) bytes) :
    ∃ fileBytes snap turn,
      DriverPrepare.Authentic c i.candidate sig ∧ r.durable origin c.owner fileBytes ∧
      (r.file.read c.owner fileBytes).bind c.decode = some snap ∧
      PrepareReservation.Compatible i.candidate snap.reservation ∧
      (i.candidate.view = snap.reservation.view → i.candidate.value = snap.reservation.value ∧ snap.signature = some sig) ∧
      Passage (r.dispatch n.worker n.peerIndex) n.link n.nodes n.dest n.sender
        (ReceivedQuorum.preparePacket (c.packet i.candidate sig)) bytes turn := by
  obtain ⟨_,auth,_,polled,w,mem,disk,snap,seq,key,last,ack,read,compatible,same⟩ :=
    DriverPreparePublication.polledPrepare r.file r.log history r.job r.observed r.flight r.kept r.now
      r.before r.after r.released r.own r.targets r.other r.old r.loads r.remote r.enough
  obtain ⟨turn,path⟩ := served net (c.packetRoundTrip _ _) polled
  exact ⟨disk,snap,turn,auth,⟨w,mem,seq,key,last,ack⟩,read,compatible,same,path⟩

/-- The signed Commit is selected by the reducer. The same-key file carries
its lock or a higher certified lock. The served packet carries the original
Commit fields and the exact signature returned by the selected signing slot. -/
theorem commit {C : Committee} {h : History C} {p : DriverCommitLock.Projection}
    {s : CommitSite} {routing : Routing} {dst} (r : Release dst)
    (keyAt : Nat → Nat) (codec : DriverCommitPublication.PacketCodec) (sign : Nat → CommitFields → Option Nat)
    (emitted : .network dst ∈ tryCommit s routing sign codec.id)
    {initial : DriverCommitLock.Cert} (lock : s.high = some initial.candidate)
    (owner : ∀ slot index, s.signer = some (slot,index) → p.key = ⟨s.instanceId,keyAt slot⟩)
    {origin q} (history : DriverCommitLock.Trace h p (DriverFileWorker.Written r.file.encode r.log)
      initial origin dst.action q r.state)
    (n : Network SignedCommit)
    (net : ∀ v, codec.read dst.action.id = some v → ∃ bytes, Ready (.commit codec) r n (codec.id v) v bytes) :
    ∃ slot index sig value fileBytes next bytes turn,
      let packet : SignedCommit := ⟨s.fields value,index,sig⟩
      s.signer = some (slot,index) ∧ sign slot (s.fields value) = some sig ∧ s.high = some ⟨s.view,value⟩ ∧
      r.durable origin ⟨s.instanceId,keyAt slot⟩ fileBytes ∧ (r.file.read p.key fileBytes).bind p.decode = some next ∧
      DriverCommitLock.Certified h next ∧ s.view ≤ next.candidate.view ∧ (s.view = next.candidate.view → next = initial) ∧
      Passage (r.dispatch n.worker n.peerIndex) n.link n.nodes n.dest n.sender (ReceivedQuorum.commitPacket packet) bytes turn := by
  obtain ⟨slot,index,sig,value,w,disk,next,me,signed,decoded,high,polled,mem,key,seq,last,ack,read,cert,view,same,_⟩ :=
    DriverCommitPublication.polledCommit keyAt codec r.file r.log sign emitted lock owner history r.job
      r.observed r.flight r.kept r.now r.before r.after r.released r.own r.targets r.other r.old r.loads r.remote r.enough
  obtain ⟨bytes,ready⟩ := net _ decoded
  obtain ⟨turn,path⟩ := served ready (codec.roundTrip _) polled
  exact ⟨slot,index,sig,value,disk,next,bytes,turn,me,signed,high,
    ⟨w,mem,seq,key,owner _ _ me ▸ last,ack⟩,read,cert,view,same,path⟩

end Sumeragi.PublishedVote
