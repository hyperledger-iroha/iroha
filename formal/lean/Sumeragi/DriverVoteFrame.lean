import Sumeragi.DriverTransport
import Sumeragi.DriverPrepareSigning
import Sumeragi.DriverCoupled
import Sumeragi.DriverCommitPublication

/-! Frame metadata for the Vote and Timeout constructors emitted by the three
publication paths. Reading an opaque operation ID projects the retained typed
packet in Lean. The Rust worker already holds that message and encodes it once. -/
namespace Sumeragi.DriverVoteFrame
open DriverOutbox DriverTransport

inductive Kind where | vote | timeout
  deriving DecidableEq

def Kind.tag : Kind → Nat | .vote => 1 | .timeout => 3
private def Kind.rust : Kind → String | .vote => "Vote" | .timeout => "Timeout"

inductive Class where | control | proposal | bulk
  deriving DecidableEq

/-- Identifiers for the abstract class field in DriverTransport.Frame. -/
def Class.id : Class → Nat | .control => 0 | .proposal => 1 | .bulk => 2
private def Class.rust : Class → String | .control => "Control" | .proposal => "Proposal" | .bulk => "Bulk"

private inductive Tags where | one (tag : Nat) | range (lo hi : Nat)
private def Tags.contains (tag : Nat) : Tags → Bool
  | .one n => tag == n
  | .range lo hi => lo ≤ tag && tag ≤ hi
private def Tags.rust : Tags → String
  | .one n => toString n
  | .range lo hi => toString lo ++ "..=" ++ toString hi

private def classes : List (List Tags × Class) := [
  ([.range 1 6, .one 8, .one 10], .control),
  ([.one 0, .one 9], .proposal), ([.one 7, .one 11], .bulk)]

def classOfTag (tag : Nat) : Option Class :=
  (classes.find? (fun entry => entry.1.any (Tags.contains tag))).map Prod.snd

def trafficClass (k : Kind) := (classOfTag k.tag).getD .control

/-- Both constructors select a declared Control entry before the default. -/
theorem declaredControl (k : Kind) : classOfTag k.tag = some .control ∧ trafficClass k = .control := by
  cases k <;> decide

/-- Each constructor selects exactly the opaque reader used in its publication proof. -/
inductive Source : Type → Type 1 where
  | prepare (c : DriverPrepare.Config α σ) : Source (DriverPrepare.Packet σ)
  | commit (c : DriverCommitPublication.PacketCodec) : Source DriverVoteRoute.SignedCommit
  | timeout (c : DriverCoupled.Config α ε σ) : Source (DriverTimeoutReservation.Vote Nat ε α σ)

def Source.read : Source P → Nat → Option P
  | .prepare c => c.readPacket
  | .commit c => c.read
  | .timeout c => c.readPacket

def Source.kind : Source P → Kind | .prepare _ => .vote | .commit _ => .vote | .timeout _ => .timeout

def Source.instanceId : Source P → P → Nat
  | .prepare _, v => v.domain.instanceId
  | .commit _, v => v.fields.instanceId
  | .timeout _, v => v.domain.instanceId

def Source.wire (s : Source P) (encode : P → Option (List UInt8)) : Wire where
  encode id := (s.read id).bind encode
  instanceOf id := ((s.read id).map s.instanceId).getD 0
  classOf _ := (trafficClass s.kind).id

theorem prepareMetadata (c : DriverPrepare.Config α σ) (v : PrepareReservation.Vote) (sig : σ)
    (encode : DriverPrepare.Packet σ → Option (List UInt8)) :
    let s := Source.prepare c
    let id := c.packetId (c.packet v sig)
    (s.wire encode).instanceOf id = c.domain.instanceId ∧ (s.wire encode).classOf id = Class.control.id := by
  simp [Source.wire, Source.read, Source.kind, Source.instanceId, DriverPrepare.Config.packet, c.packetRoundTrip,
    (declaredControl .vote).2]

theorem commitMetadata (c : DriverCommitPublication.PacketCodec) (v : DriverVoteRoute.SignedCommit)
    (encode : DriverVoteRoute.SignedCommit → Option (List UInt8)) :
    let w := (Source.commit c).wire encode
    w.instanceOf (c.id v) = v.fields.instanceId ∧ w.classOf (c.id v) = Class.control.id := by
  simp [Source.wire, Source.read, Source.kind, Source.instanceId, c.roundTrip, (declaredControl .vote).2]

theorem timeoutMetadata (c : DriverCoupled.Config α ε σ) {id : Nat} {v : DriverTimeoutReservation.Vote Nat ε α σ}
    (packet : c.readPacket id = some v) (encode : DriverTimeoutReservation.Vote Nat ε α σ → Option (List UInt8)) :
    let w := (Source.timeout c).wire encode
    w.instanceOf id = v.domain.instanceId ∧ w.classOf id = Class.control.id := by
  simp [Source.wire, Source.read, Source.kind, Source.instanceId, packet, (declaredControl .timeout).2]

/-- Apply the indexed publication result for a Prepare, Commit or Timeout.
An encoder can decline the retained packet. When it returns these bytes,
each local backend call at the selected slot gets the signed instance and
Control class, in addition to the same bytes. -/
theorem polledVoteFrame (s : Source P) {id : Nat} {v : P} (packet : s.read id = some v)
    {pending : List Op} {loads : List (List Op)} {idx : Nat} {peers : List Nat}
    (polled : (polls pending loads)[idx]? = some (.send peers id))
    (run : Nat → Op → Result) (width outer : Nat) (encode : P → Option (List UInt8)) (steps : Steps)
    (earlier : ∀ j x, j < idx → (polls pending loads)[j]? = some x → (run j x).stopped = false)
    (selected : run idx (.send peers id) = dispatchSend width outer (s.wire encode) steps peers id)
    (entered : admits width outer = true) {bytes : List UInt8} (encoded : encode v = some bytes)
    (gate : ∀ i p, i < peers.length → admits width (steps i p).gateWord = true)
    (normal : ∀ i p, i < peers.length → (steps i p).outcome ≠ .unwind) :
    let f : Frame := ⟨s.instanceId v, Class.control.id, bytes⟩
    (dispatchLoop run 0 (polls pending loads))[idx]? =
      some (.send peers id, ⟨false, [id], ⟨peers, peers.map (·,f), false⟩⟩) := by
  have actual := polledSendAtToNet polled run width outer (s.wire encode) steps bytes earlier selected entered
    (by simp [Source.wire, packet, encoded]) gate normal
  simpa [Source.wire, packet, (declaredControl s.kind).2] using actual

private def instanceArm (kind : Kind) (variableName : String) :=
  "Self::" ++ kind.rust ++ "(" ++ variableName ++ ") => &" ++ variableName ++ ".instance,"
private def tagArm (kind : Kind) := "Self::" ++ kind.rust ++ "(_) => " ++ toString kind.tag ++ ","
private def classArm (entry : List Tags × Class) :=
  String.intercalate " | " (entry.1.map Tags.rust) ++ " => Some(TrafficClass::" ++ entry.2.rust ++ "),"

def rustRules : List (String × String) := [
  ("wireInstance", "pub fn instance(&self) -> &Hash32 { match self {
    Self::Proposal(p) => &p.proposal.instance," ++ instanceArm .vote "x" ++
    "Self::Qc(c) => &c.instance," ++ instanceArm .timeout "t" ++ "Self::Tc(t) => &t.instance,
    Self::Status(s) => &s.instance, Self::SyncRequest(r) => &r.instance, Self::SyncResponse(r) => &r.instance,
    Self::PayloadRequest(r) => &r.instance, Self::PayloadManifest(r) => &r.header.instance,
    Self::PayloadChunk(r) => &r.instance, Self::ApplicationControl(m) => &m.context.instance, } }"),
  ("wireTag", "pub fn wire_tag(&self) -> u32 { match self { Self::Proposal(_) => 0," ++ tagArm .vote ++
    "Self::Qc(_) => 2," ++ tagArm .timeout ++ "Self::Tc(_) => 4, Self::Status(_) => 5,
    Self::SyncRequest(_) => 6, Self::SyncResponse(_) => 7, Self::PayloadRequest(_) => 8,
    Self::PayloadManifest(_) => 9, Self::PayloadChunk(_) => 11, Self::ApplicationControl(_) => 10, } }"),
  ("wireTrafficClass", "pub fn traffic_class(&self) -> TrafficClass {
    class_of_tag(self.wire_tag()).unwrap_or(TrafficClass::Control) }"),
  ("wireClassOfTag", "fn class_of_tag(tag: u32) -> Option<TrafficClass> { match tag {" ++
    String.join (classes.map classArm) ++ "_ => None, } }")]

end Sumeragi.DriverVoteFrame
