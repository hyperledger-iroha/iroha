import Iroha.Isi.Finance.StakingLiability

/-! Authenticated interval and monetary policy fields consumed by the staking scheduler. -/
namespace Iroha.Isi.Finance.Staking

inductive EpochDecision where | genesis | retain | activate | cancel
  deriving DecidableEq, Inhabited

structure Epoch where
  version : Nat
  network : Nat
  index : Nat
  first : Nat
  last : Nat
  generation : Nat
  authorityId : Nat
  beacon : Option (Nat × Nat)
  previous : Nat
  transition : Nat
  decision : EpochDecision
  deriving DecidableEq, Inhabited

def Epoch.valid (e : Epoch) : Bool :=
  e.version == 1 && e.network != 0 && e.authorityId != 0 && e.first > 0 && e.last >= e.first &&
  match e.decision with
  | .genesis => e.index == 0 && e.generation == 0 && e.first == 1 && e.previous == 0 &&
    e.transition == 0 && e.beacon.isNone
  | _ => e.index > 0 && e.first != 1 && e.previous != 0 &&
    ((e.decision == .retain) == (e.transition == 0)) &&
    e.beacon.any (fun (session,transcript) => session != 0 && transcript != 0)

structure Seats where
  keys : List Nat
  pops : List Nat
  deriving DecidableEq, Inhabited

structure Incumbent where
  /-- Entire signed context identity for comparing the State schedule to authenticated finality. -/
  contextId : Nat
  network : Nat
  generation : Nat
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
  checkpointPrefix : Option Nat
  /-- The certified block/portable checkpoint verifier, including canonical schedule proof.
  The value is the boundary's next context if present, otherwise its current context. -/
  checkpoint : Option Incumbent
  native : Nat → Option Incumbent
  readySlots : Nat → Option Incumbent
  preparations : Nat → Option Preparation
  generationHash : Nat → Nat → List Nat → Option Nat
  epochHash : Epoch → Option Nat
  blsNormal48 : Nat → Bool
  validPoP96 : Nat → Nat → Bool

def Schedule.current (s : Schedule) (network : Nat) : Except Err Epoch := do
  let h := s.committedHeight
  let c ← get (if s.checkpointPrefix == some h then s.checkpoint else s.native h) .verification
  check (h+1 <= u64max) .arithmetic
  let ready ← get (s.readySlots (h+1))
  check (c.network == network && c == ready)
  let e := c.epoch
  check (e.valid && e.network == c.network && e.generation == c.generation &&
    committeeSize c.seats.keys.length && decide (c.seats.keys.Pairwise (· < ·)) &&
    c.seats.keys.all s.blsNormal48 && s.generationHash c.network c.generation c.seats.keys == some e.authorityId)
  return e

def Preparation.valid (p : Preparation) (s : Schedule) : Bool :=
  p.xor.id != 0x5ecd1e80ac7d4d18b22772091a73fc13 && p.globalScope && p.scale == 9 &&
  p.minSelf > 0 && p.minNom > 0 && p.minSelf % 10^19 == 0 && p.minNom % 10^19 == 0 &&
  committeeSize p.maximum && p.length >= 3 &&
  committeeSize p.seats.keys.length && decide (p.seats.keys.Pairwise (· < ·)) &&
  p.seats.keys.all s.blsNormal48 && p.seats.keys.length == p.seats.pops.length &&
  (p.seats.keys.zip p.seats.pops).all (fun (k,pop) => s.validPoP96 k pop) &&
  p.version == 1 && p.network != 0 && p.anchor != 0 && p.selectionHeight > 0 &&
  p.generation != 0 && p.selectionEpoch+2 == p.target && p.last >= p.first &&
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
