import Iroha.Isi.Finance.StakingLiability
import Iroha.Isi.VotingUpgrade

/-! Authenticated interval and monetary policy fields consumed by the staking scheduler. -/
namespace Iroha.Isi.Finance.Staking
open Iroha.Isi.VotingUpgrade

inductive EpochDecision where | genesis | retain | activate | cancel
  deriving DecidableEq, Inhabited

inductive Beacon where
  | bootstrap
  | installed (session transcript : Nat)
  | pqV1
  deriving DecidableEq, Inhabited

structure Epoch where
  version : Nat
  network : Nat
  index : Nat
  first : Nat
  last : Nat
  generation : Nat
  authorityId : Nat
  beacon : Beacon
  previous : Nat
  transition : Nat
  decision : EpochDecision
  deriving DecidableEq, Inhabited

def Epoch.valid (e : Epoch) : Bool :=
  (e.version == 1 || (e.version == 2 && e.decision == .activate && e.beacon != .pqV1 &&
    e.index >= 3)) &&
  e.network != 0 && e.authorityId != 0 && e.first > 0 && e.last >= e.first &&
  (match e.beacon with
    | .bootstrap => e.decision == .genesis
    | .installed session transcript => session != 0 && transcript != 0 && e.decision != .genesis
    | .pqV1 => true) &&
  match e.decision with
  | .genesis => e.index == 0 && e.generation == 0 && e.first == 1 && e.previous == 0 &&
    e.transition == 0
  | _ => e.index > 0 && e.first != 1 && e.previous != 0 &&
    ((e.decision == .retain) == (e.transition == 0))

structure Seats where
  keys : List Nat
  pops : List Nat
  deriving DecidableEq, Inhabited

structure Incumbent where
  /-- Entire signed context identity for comparing the State schedule to authenticated finality. -/
  contextId : Nat
  network : Nat
  generation : Nat
  npos : Bool
  seats : Seats
  epoch : Epoch
  deriving DecidableEq, Inhabited

structure Preparation where
  version : Nat
  network : Nat
  selectionEpoch : Nat
  selectionHeight : Nat
  anchor : Nat
  target : Nat
  first : Nat
  last : Nat
  generation : Nat
  previous : Nat
  seed : Nat
  xor : AssetDefId
  globalScope : Bool
  scale : Nat
  minSelf : Nat
  minNom : Nat
  maximum : Nat
  length : Nat
  seats : Seats

structure Schedule where
  committedHeight : Nat
  /-- At the adoption height, `current_authority` selects the verified adoption first.
  Otherwise this is the height of the portable checkpoint prefix, if any. -/
  checkpointPrefix : Option Nat
  /-- The selected checkpoint's validated schedule yields the boundary's next context
  when present and the current context otherwise. An adoption must match the applied
  network, chain, header and native execution tip. Any mismatch projects to `none`. -/
  checkpoint : Option Incumbent
  /-- The certified block verifier selects the same schedule context at other heights. -/
  native : Nat → Option Incumbent
  readySlots : Nat → Option Incumbent
  preparations : Nat → Option Preparation
  generationHash : Nat → Nat → List Nat → Option Nat
  epochHash : Epoch → Option Nat
  /-- Algorithm and encoded sizes of each peer key and possession proof. -/
  suite : Nat → Option Suite
  keyBytes : Nat → Nat
  popBytes : Nat → Nat
  verifyPop : Nat → Nat → Bool
  /-- Decoding the current governance order can fail. Only a foreign suite reads it. -/
  votingUpgrade : Except Err (Option Order)

def Schedule.possession (s : Schedule) (peer pop : Nat) : Bool :=
  (match s.suite peer with
    | some .bls => s.keyBytes peer == 48 && s.popBytes pop == 96
    | some .mlDsa => s.keyBytes peer == 1952 && s.popBytes pop == 3309
    | _ => false) && s.verifyPop peer pop

/-- Key identifiers preserve the lexicographic order of the original key bytes. -/
def Seats.valid (seats : Seats) (s : Schedule) : Bool :=
  committeeSize seats.keys.length && decide (seats.keys.Pairwise (· < ·)) &&
  seats.keys.length == seats.pops.length &&
  (seats.keys.zip seats.pops).all (fun (k,pop) =>
    s.suite k == seats.keys.head?.bind s.suite && s.possession k pop)

def Schedule.current (s : Schedule) (network : Nat) : Except Err (Epoch × Suite) := do
  let h := s.committedHeight
  let c ← get (if s.checkpointPrefix == some h then s.checkpoint else s.native h) .verification
  check (h+1 <= u64max) .arithmetic
  let ready ← get (s.readySlots (h+1))
  check (c.network == network && c == ready)
  let e := c.epoch
  check (c.seats.valid s && e.valid && e.network == c.network && e.generation == c.generation &&
    s.generationHash c.network c.generation c.seats.keys == some e.authorityId)
  let incumbent ← get (c.seats.keys.head?.bind s.suite)
  let length := e.last - e.first + 1
  check (!c.npos || length >= 3)
  if e.version == 2 || e.beacon == .pqV1 then
    check (c.npos && incumbent == .mlDsa)
  if e.beacon == .pqV1 && e.decision == .genesis then check (length >= 4)
  return (e,incumbent)

def Preparation.valid (p : Preparation) (s : Schedule) : Bool :=
  p.xor.id != 0x5ecd1e80ac7d4d18b22772091a73fc13 && p.globalScope && p.scale == 9 &&
  p.minSelf > 0 && p.minNom > 0 && p.minSelf % 10^19 == 0 && p.minNom % 10^19 == 0 &&
  committeeSize p.maximum && p.length >= 3 &&
  p.seats.valid s && (p.version == 1 || (p.version == 2 && p.selectionEpoch > 0 &&
    p.seats.keys.head?.bind s.suite == some .mlDsa)) &&
  p.network != 0 && p.anchor != 0 && p.selectionHeight > 0 &&
  p.generation != 0 && p.selectionEpoch+2 <= u64max && p.selectionEpoch+2 == p.target &&
  p.last >= p.first &&
  p.first > p.selectionHeight+1 && p.previous != 0 && p.seed != 0 &&
  p.seats.keys.length <= p.maximum && p.last-p.first+1 == p.length

structure MoneyPolicy where
  minimum : Nat
  maxShares : Nat
  maxPending : Nat
  delayMs : Nat
  bps : Nat
  asset : AssetDefId
  escrow : AccountId
  sink : AccountId
  deriving DecidableEq, Inhabited

structure MonetarySource where
  header : Nat
  prestate : Option MoneyPolicy
  overlay : Option MoneyPolicy
  rawParameter : Option Nat
  original : Option (Nat × MoneyPolicy × Nat)

def MonetarySource.read (m : MonetarySource) : Except Err MoneyPolicy := do
  let p ← match m.original with
    | none => get m.prestate
    | some (h, p, raw) => do
      check (m.header == h && m.overlay == some p && m.rawParameter == some raw)
      get m.overlay
  return p

end Iroha.Isi.Finance.Staking
