import Iroha.Isi.Game.Basic

/-! Records of game_partition.rs and runtime/native_game.rs. Receipt, transfer and witness
identities are the tuples whose domain-separated hash Rust stores (collision resistance is assumed
by using the preimage itself); the unit identity is a function of world, origin and nonce. -/

namespace Iroha.Isi.Game.Partition

def maxWorlds : Nat := 16
def maxPeers : Nat := 2
def maxUnits : Nat := 64
def maxReceipts : Nat := 256
def maxWork : Nat := 4096
def i32Max : Int := 2147483647

structure GameUnit where
  id : Nat
  origin : Nat
  owner : AccountId
  hp : Nat
  x : Int
  seq : Nat
  work : Nat
  deriving DecidableEq, Repr

structure Export where
  world : Nat
  source : Nat
  destination : Nat
  kernel : Nat
  unit : GameUnit
  height : Nat
  deriving DecidableEq, Repr

structure Receipt where
  world : Nat
  source : Nat
  destination : Nat
  unit : Nat
  seq : Nat
  deriving DecidableEq, Repr

def Export.receipt (e : Export) : Receipt := ⟨e.world, e.source, e.destination, e.unit.id, e.unit.seq⟩

/-- A registered foreign root: its authenticated tracker and its endpoint list. -/
structure Peer where
  inst : Nat
  /-- `AmxForeignInstanceV1::validate` and the Taira-global result scope. -/
  trackerOk : Bool
  endpoints : Nat
  endpointsOk : Bool
  deriving DecidableEq, Repr

structure Known where
  id : Nat
  seq : Nat
  deriving DecidableEq, Repr

structure Part where
  world : Nat
  inst : Nat
  kernel : Nat
  controller : AccountId
  peers : List Peer
  units : List GameUnit
  exports : List Export
  imported : List Receipt
  known : List Known
  deriving DecidableEq, Repr

def Part.unit? (p : Part) (id : Nat) : Option GameUnit := p.units.find? fun u => u.id == id
def Part.seq? (p : Part) (id : Nat) : Option Nat := (p.known.find? fun k => k.id == id).map (·.seq)
def Part.peer? (p : Part) (i : Nat) : Option Peer := p.peers.find? fun q => q.inst == i

/-- `GamePartitionStateV1::validate`. -/
def Part.valid (p : Part) : Bool :=
  decide (p.peers.length ≤ maxPeers) && decide (p.units.length ≤ maxUnits) &&
  decide (p.exports.length ≤ maxReceipts) && decide (p.imported.length ≤ maxReceipts) &&
  decide (p.known.length ≤ maxReceipts) &&
  p.peers.all (fun q => q.trackerOk && q.inst != p.inst && q.endpoints != 0 &&
    decide (q.endpoints ≤ 4) && q.endpointsOk) &&
  decide (p.peers.map (·.inst)).Nodup &&
  decide ((p.units.map (·.id)).Pairwise (· < ·)) && decide ((p.known.map (·.id)).Pairwise (· < ·)) &&
  p.units.all (fun u => decide (u.work ≤ maxWork) && p.seq? u.id == some u.seq) &&
  p.exports.all (fun e => e.world == p.world && e.source == p.inst && e.kernel == p.kernel &&
    e.unit.seq != 0 && decide (e.unit.work ≤ maxWork) && e.height != 0 &&
    !p.units.any (fun u => u.id == e.unit.id && decide (u.seq ≤ e.unit.seq)) &&
    (p.peers.map (·.inst)).contains e.destination &&
    (p.seq? e.unit.id).any (fun s => decide (e.unit.seq ≤ s))) &&
  decide (p.exports.map (·.receipt)).Nodup && decide p.imported.Nodup

/-- Insert into an identifier-ordered list. -/
def insertUnit (u : GameUnit) : List GameUnit → List GameUnit
  | [] => [u]
  | x :: xs => if u.id < x.id then u :: x :: xs else x :: insertUnit u xs

def insertKnown (k : Known) : List Known → List Known
  | [] => [k]
  | x :: xs => if k.id < x.id then k :: x :: xs else x :: insertKnown k xs

/-- `set_watermark`: overwrite, or insert while identity retention has room. -/
def setWatermark (p : Part) (id seq : Nat) : Option Part :=
  if (p.seq? id).isSome then
    some { p with known := p.known.map fun k => if k.id = id then { k with seq := seq } else k }
  else if p.known.length < maxReceipts then
    some { p with known := insertKnown ⟨id, seq⟩ p.known }
  else none

/-! ## Reserved transfers -/

inductive Role where
  | destination | source
  deriving DecidableEq, Repr

structure Intent where
  world : Nat
  source : Nat
  destination : Nat
  kernel : Nat
  unit : GameUnit
  nonce : Nat
  height : Nat
  deriving DecidableEq, Repr

structure Transfer where
  world : Nat
  source : Nat
  destination : Nat
  unit : Nat
  seq : Nat
  nonce : Nat
  deriving DecidableEq, Repr

def Intent.id (i : Intent) : Transfer :=
  ⟨i.world, i.source, i.destination, i.unit.id, i.unit.seq, i.nonce⟩

def Intent.valid (i : Intent) : Bool :=
  i.source != i.destination && i.height != 0 && i.unit.seq != 0 && decide (i.unit.work ≤ maxWork)

structure Reservation where
  intent : Intent
  height : Nat
  deriving DecidableEq, Repr

def Reservation.valid (r : Reservation) : Bool := r.intent.valid && r.height != 0

structure Exported where
  reservation : Reservation
  exported : Export
  deriving DecidableEq, Repr

def Exported.valid (e : Exported) : Bool :=
  e.reservation.valid && e.exported.world == e.reservation.intent.world &&
  e.exported.source == e.reservation.intent.source &&
  e.exported.destination == e.reservation.intent.destination &&
  e.exported.kernel == e.reservation.intent.kernel &&
  e.exported.unit == e.reservation.intent.unit && e.exported.height != 0

/-- The acknowledgement names the export by its digest; the preimage stands for the digest. -/
structure Ack where
  transfer : Transfer
  digest : Exported
  height : Nat
  deriving DecidableEq, Repr

structure Cancel where
  intent : Intent
  height : Nat
  deriving DecidableEq, Repr

structure Row where
  role : Role
  intent : Intent
  reservation : Option Reservation
  exported : Option Exported
  ack : Option Ack
  cancel : Option Cancel
  capture : Option Nat
  deriving DecidableEq, Repr

/-- `validate_shape`. -/
def Row.valid (r : Row) : Bool :=
  r.intent.valid && (r.capture.isSome == (r.ack.isNone && r.cancel.isNone)) &&
  !(r.ack.isSome && r.cancel.isSome) &&
  (r.role != .source || r.reservation.isSome == r.exported.isSome) &&
  (r.role != .destination || (r.reservation.isSome && r.exported.isSome == r.ack.isSome)) &&
  r.cancel.all (fun c => c.intent == r.intent && c.height != 0 && r.exported.isNone) &&
  r.reservation.all (fun q => q.valid && q.intent == r.intent) &&
  r.exported.all (fun e => e.valid && some e.reservation == r.reservation) &&
  r.ack.all (fun a => r.exported.any (fun e => a.transfer == r.intent.id && a.height != 0 &&
    e.reservation.intent == r.intent))

/-- Records a foreign root can certify as an ordinary write. -/
inductive Record where
  | plain (e : Export)
  | intent (i : Intent)
  | reservation (r : Reservation)
  | exported (e : Exported)
  | ack (a : Ack)
  | cancel (c : Cancel)
  deriving DecidableEq, Repr

structure State where
  parts : Nat → Option Part
  /-- Installed worlds, for the world bound. -/
  worlds : List Nat
  rows : List Row
  /-- The reserved-transfer service is selected. -/
  captured : Bool
  /-- The original completion graph a new transfer would capture, when it can be captured. -/
  captureFor : Role → Option Nat
  /-- The captured graph is still executable under the running selection. -/
  captureLive : Role → Nat → Bool
  /-- Ordinary writes of the executing root (the execution witness). -/
  written : List Record

/-- Evidence accompanying a foreign record: bounded parts and the certified block's height. -/
structure Evidence where
  id : Nat
  bounded : Bool
  height : Nat
  deriving DecidableEq

structure Ctx where
  height : Nat
  genesis : Bool
  /-- The executing root is an independent global root. -/
  globalRoot : Bool
  inst : Nat
  kernel : Nat
  unitId : Nat → Nat → Nat → Nat
  /-- The peer's tracker certified this block and the record is in its ordinary-write root. -/
  certifies : Nat → Evidence → Record → Bool
  /-- Signed genesis and successor of a peer authenticate this tracker. -/
  peer : Nat → Option Peer

def State.row (f : State) (t : Transfer) : Option Row := f.rows.find? fun r => r.intent.id == t

/-- Insert or replace the row of its transfer. -/
def putRow (rs : List Row) (r : Row) : List Row :=
  if rs.any (fun x => x.intent.id == r.intent.id) then
    rs.map fun x => if x.intent.id = r.intent.id then r else x
  else rs ++ [r]

/-- Destination reservations still holding capacity. -/
def pendingIn (f : State) (w : Nat) (except : Option Transfer) : List Row :=
  f.rows.filter fun r => r.role == .destination && r.capture.isSome && r.intent.world == w &&
    some r.intent.id != except

/-- Source requests still holding export capacity. -/
def requestsOut (f : State) (w : Nat) (except : Option Transfer) : List Row :=
  f.rows.filter fun r => r.role == .source && r.capture.isSome && r.exported.isNone &&
    r.intent.world == w && some r.intent.id != except

def unknownTo (p : Part) (rs : List Row) : Nat :=
  (rs.filter fun r => (p.seq? r.intent.unit.id).isNone).length

/-- `check_capacity_after`. -/
def capacityOk (f : State) (p : Part) (except : Option Transfer) : Bool :=
  !f.captured ||
  (decide (p.imported.length + (pendingIn f p.world except).length ≤ maxReceipts) &&
   decide (p.units.length + (pendingIn f p.world except).length ≤ maxUnits) &&
   decide (p.known.length + unknownTo p (pendingIn f p.world except) ≤ maxReceipts) &&
   decide (p.exports.length + (requestsOut f p.world except).length ≤ maxReceipts))

/-- `ensure_unlocked`. -/
def unlocked (f : State) (w id : Nat) : Bool :=
  !f.rows.any fun r => r.role == .source && r.capture.isSome && r.exported.isNone &&
    r.intent.world == w && r.intent.unit.id == id

end Iroha.Isi.Game.Partition
