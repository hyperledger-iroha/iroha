import Iroha.Isi.Asset.FiEscrow

/-! FI observation types, exact consent and occurrence fields, and contract subject lookup.
Hashes are natural-number names for big-endian digest bytes; the low bit is Iroha's marker. -/
namespace Iroha.Isi.Asset.Fi

structure Offramp where
  asset : AssetDefId
  wallet : AccountId
  amount : Nat
  linkRev : Nat
  policyRev : Nat
  deriving DecidableEq, Inhabited

structure Controller where
  address : Nat
  subject : AccountId
  entrypoint : String
  deriving DecidableEq, Inhabited

structure Receipt where
  incarnation : Nat
  network : Nat
  call : Nat
  instructionHash : Nat
  i : Offramp
  authority : AccountId
  controller : Option Controller
  fi : Eligibility
  att : Attestation
  link : Link
  uid : Nat
  policyRev : Nat
  policyHash : Nat
  height : Nat
  time : Nat
  idx : Nat
  deriving DecidableEq, Inhabited

def incarnationValid (x : Nat) := x > 1 && x % 2 == 1

def Receipt.fields (v : Receipt) : Bool :=
  let i := v.i
  let l := v.link
  incarnationValid v.incarnation && linkShape l && i.amount != 0 && i.linkRev == l.rev &&
    i.policyRev == v.policyRev && v.policyRev != 0 && v.uid != 0 && v.height != 0 &&
    i.asset == l.asset && i.wallet == l.wallet && l.enabled && v.fi.enabled && v.att.enabled &&
    v.fi.asset == i.asset && v.fi.fi == l.fi && v.fi.rev == l.fiRev &&
    v.att.asset == i.asset && v.att.wallet == i.wallet && v.att.fi == l.fi &&
    v.att.ref == l.ref && v.att.rev == l.attRev &&
    match v.controller with
    | none => v.authority == i.wallet
    | some c => v.authority != i.wallet && l.waterfall && l.controller == some c.address &&
        c.subject == v.authority && !c.entrypoint.isEmpty

inductive Target where
  | approval (v : Link) (policyRev : Nat)
  | transfer (i : Offramp) (fi : AccountId) (ref fiRev attRev : Nat)
  deriving DecidableEq, Inhabited

def Target.valid : Target → Bool
  | .approval v n => n != 0 && linkShape v
  | .transfer i f r x y =>
    i.linkRev != 0 && i.policyRev != 0 && i.amount != 0 && r != 0 &&
    x != 0 && y != 0 && i.wallet != f

def Target.key : Target → AttKey
  | .approval v _ => v.toAttestation.key
  | .transfer i f r .. => (i.asset,i.wallet,f,r)

structure Snapshot where
  asset : AssetDefId
  incarnation : Nat
  wallet : AccountId
  uid : Nat
  fiAccount : AccountId
  ref : Nat
  binding : Option Binding
  policy : Option Policy
  fi : Option Eligibility
  att : Option Attestation
  link : Option Link
  controller : Option (Nat × AccountId)
  deriving DecidableEq, Inhabited

structure Floor where
  challenge : Nat
  requestHash : Nat
  height : Nat
  blockHash : Nat
  deriving Inhabited

structure Hold where
  incident : Nat
  proposal : Nat
  governanceAttempt : Nat
  reason : String
  imposed : Nat
  expires : Nat
  deriving Inhabited

structure Lifecycle where
  version : Nat
  revision : Nat
  activeHash : Option Nat
  retainedHash : Option Nat
  /-- None denotes Parliament ownership. -/
  owner : Option AccountId
  pending : Option (Option AccountId)
  delegated : Bool
  /-- Proposal content and governance attempt for a Parliament deployment. -/
  parliamentOrigin : Option (Nat × Nat)
  hold : Option Hold
  subject : AccountId
  deriving Inhabited

def Hold.valid (h : Hold) : Bool :=
  h.incident != 0 && h.proposal != 0 && h.governanceAttempt != 0 &&
  h.reason.toList.any (fun c => !(" \t\n\r".toList.contains c ||
    [11,12,133,160,5760,8232,8233,8239,8287,12288].contains c.toNat ||
    (8192 ≤ c.toNat && c.toNat ≤ 8202))) &&
  h.imposed != 0 && h.imposed < h.expires && h.expires - h.imposed ≤ 3600

def Lifecycle.valid (x : Lifecycle) :=
  x.version == 1 && x.revision != 0 && (x.activeHash.isNone || x.activeHash == x.retainedHash) &&
  x.pending != some x.owner && (!x.owner.isNone || !x.delegated) &&
  x.parliamentOrigin.all (fun (p,g) => p != 0 && g != 0) && x.hold.all Hold.valid

structure Metadata where
  wireVersion : Nat
  scope : Scope
  amxHash : Nat
  policyHash : Nat
  chunkSize : Nat
  dataShards : Nat
  parityShards : Nat
  maxPayload : Nat
  maxChunks : Nat
  deriving Inhabited

def Metadata.valid (m : Metadata) : Bool :=
  let capacity := m.chunkSize * m.dataShards
  let stripes := (m.maxPayload + capacity - 1) / capacity
  let rem := m.maxPayload - (stripes - 1) * capacity
  let k2 := 2 * m.dataShards
  let last := 2 * ((rem + k2 - 1) / k2)
  let width := m.dataShards + m.parityShards
  m.wireVersion == 1 && m.scope != .dataspace ⟨0⟩ && m.amxHash % 2 == 1 && m.policyHash % 2 == 1 &&
    2 ≤ m.chunkSize && m.chunkSize ≤ 262144 && m.chunkSize % 2 == 0 &&
    1 ≤ m.dataShards && m.dataShards ≤ 16 && 1 ≤ m.parityShards && m.parityShards ≤ 16 &&
    1 ≤ m.maxPayload && m.maxPayload ≤ 16777216 && 1 ≤ m.maxChunks && m.maxChunks ≤ 1024 &&
    stripes * width ≤ m.maxChunks && ((stripes - 1) * m.chunkSize + last) * width ≤ 33554432

abbrev ReceiptKey := AssetDefId × AccountId × Nat × Nat

/-- The machine word ceiling is explicit for checked host-width conversions. Canonical codec
operations (including the caller's active allocation/codec scope) may refuse. -/
structure Observation extends State where
  wordMax : Nat
  ceiling : Nat
  height : Nat
  time : Nat
  network : Nat
  blockHashes : Nat → Option Nat
  receipts : ReceiptKey → Row Receipt
  bindingForAddress : Nat → Option Lifecycle
  bindingFrameSize : Lifecycle → Option Nat
  handshake : Row Metadata
  /-- Original JSON decoder observed a deferred resource refusal on this handshake payload. -/
  handshakeDeferred : Bool
  addressSpace : Nat → Option DataSpaceId
  receiptSize : Receipt → Option Nat
  receiptHash : Receipt → Option Nat
  targetSize : Target → Option Nat
  snapshotSize : Snapshot → Option Nat
  snapshotHash : Snapshot → Option Nat
  accountSize : AccountId → Option Nat
  accountCopies : AccountId → Bool
  addressCopies : Nat → Bool
  policyFrameSize : Policy → Option Nat
  offRampFrameSize : Offramp → Option Nat
  policyHash : Policy → Option Nat
  instructionHash : Offramp → Option Nat
  purposeEncodes : Offramp → Link → AccountId → Bool
  sellerIndex : AccountId → List Nat
  appliedTranscripts : Nat → Nat
  pendingCalls : List Nat

def authorized (a : AccountId) (asset : AssetDefId) (wallet : AccountId) (historical : Bool)
    (w : World Observation) : Checks :=
  [(w.ledger.account a && w.ledger.account wallet,.policy),
   ((w.ledger.spec asset).isSome,.policy),
   (w.fam.global asset && (w.fam.owner asset == a || (historical && wallet == a)),.policy)]

def limits (s : Observation) : Checks :=
  [(s.ceiling ≤ s.wordMax,.policy), (s.ceiling*8 ≤ s.wordMax,.policy)]

def floorChecks (s : Observation) (f : Floor) : Checks :=
  [(f.height ≤ s.wordMax && f.height != 0,.policy),
   (f.challenge != 0 && f.requestHash != 0 && f.blockHash != 0 && f.height < s.height &&
     s.blockHashes (f.height-1) == some f.blockHash,.policy)]

def fits (n : Option Nat) (b : Nat) := n.any (· ≤ b)

def scopeAllowed (s : Observation) (address : Nat) :=
  (value s.handshake).any fun m => m.valid && match m.scope with
    | .global => true
    | .dataspace d => s.addressSpace address == some d

def observedSubject (w : World Observation) (address : Nat) (active : Bool) : Option AccountId := do
  let code ← w.fam.instanceHash address
  guard (scopeAllowed w.fam address)
  let b ← w.fam.bindingForAddress address
  guard (b.subject == w.fam.subjectForAddress address && b.valid && b.activeHash == some code)
  guard (!active || b.hold.all (fun h => !(h.imposed ≤ w.fam.height && w.fam.height < h.expires)))
  guard (w.fam.addressForSubject b.subject == some address && w.ledger.account b.subject)
  return b.subject

end Iroha.Isi.Asset.Fi
