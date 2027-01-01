import Iroha.Isi.Finance.StakingScheduleTables
import Iroha.Isi.Finance.StakingRewardsTables
import Iroha.Isi.Asset.NumericApply

/-! Read-side projections and mutable tables used by the public-lane validator lifecycle.
Numeric ids preserve equality (and iteration order where it is observed); the list tables
represent finite unique-key Rust maps in iteration order. -/
namespace Iroha.Isi.Finance.Staking
open Iroha.Isi.VotingUpgrade

structure Npos where
  xor : AssetDefId
  epochSeed : Nat
  maxValidators : Nat
  minSelf : Nat
  minNomination : Nat
  finality : Nat
  horizon : Nat
  lag : Nat
  delay : Nat
  epoch : Nat

def Npos.valid (p : Npos) : Bool :=
  p.xor.id != 0x5ecd1e80ac7d4d18b22772091a73fc13 &&
  p.epochSeed != 0 && committeeSize p.maxValidators && p.minSelf != 0 && p.minNomination != 0 &&
  p.finality != 0 && p.horizon != 0 && p.lag != 0 && p.delay != 0 && p.epoch != 0 &&
  p.horizon+p.delay <= u64max && 3*p.epoch <= u64max && p.horizon+p.delay <= 3*p.epoch

structure Pinned where
  hexLength : Nat
  version : Nat
  hashVersion : Nat
  count : Nat
  keys : List Nat
  blsNormal : Nat → Bool
  popLengths : List Nat
  setHash : Nat
  hash : List Nat → Nat
  quorum : Nat

def Pinned.valid (p : Pinned) : Bool :=
  p.hexLength > 0 && p.hexLength <= 65536 && p.hexLength % 2 == 0 &&
  p.version == 1 && p.hashVersion == 1 && p.count > 0 && p.count <= 128 &&
  p.keys.length == p.count && p.popLengths.length == p.count && p.setHash == p.hash p.keys &&
  decide (p.keys.Pairwise (· < ·)) && p.keys.all p.blsNormal && p.popLengths.all (· == 96) &&
  p.quorum == p.count - (p.count-1)/3

structure LaneRow where
  id : Lane
  space : Nat
  publicLane : Bool
  alias : String
  /-- The profile fields and non-reserved metadata compared by inherits_autoscale_profile_from. -/
  profile : List Nat
  managed : Option String
  created : Option String
  drain : Bool
  /-- Outer option is presence, inner option is successful canonical lower-case hex/Norito decoding. -/
  pin : Option (Option Pinned)

def LaneRow.reserved (r : LaneRow) := r.managed.isSome || r.created.isSome || r.drain || r.pin.isSome

structure Catalogs where
  lanes : List LaneRow
  derivedSpace : Lane → Option Nat
  /-- Data space catalog fault tolerance. -/
  fault : Nat → Option Nat
  publicElected : Bool
  restrictedElected : Bool
  autoscale : Bool
  minLane : Nat
  maxLane : Nat
  defaultLane : Lane
  defaultSpace : Nat
  maxValidators : Nat

def Catalogs.row (c : Catalogs) (id : Lane) := c.lanes.find? (·.id == id)
def Catalogs.elected (c : Catalogs) (r : LaneRow) :=
  if r.publicLane then c.publicElected else c.restrictedElected

def Catalogs.active (c : Catalogs) (h : Nat) (r : LaneRow) : Bool := Id.run do
  if c.derivedSpace r.id != some r.space then return false
  let some f := c.fault r.space | return false
  let inRange := c.minLane <= r.id && r.id < c.maxLane
  if !r.reserved then return !(c.autoscale && c.maxLane <= 8 && inRange)
  let some t := r.created.bind (fun x => (x.dropPrefix "+").toString.toNat?) | return false
  let some p := r.pin.join | return false
  let some b := c.row c.defaultLane | return false
  return r.space == c.defaultSpace && r.managed == some "true" && r.publicLane &&
    r.alias == "elastic-lane-" ++ toString r.id && t > 0 && t <= h && !r.drain &&
    p.valid && c.autoscale && inRange && f > 0 && 3*f+1 <= c.maxValidators &&
    p.count == 3*f+1 && b.publicLane && b.space == r.space && b.profile == r.profile

def Catalogs.owner (c : Catalogs) (h : Nat) (id : Lane) : Option Lane := do
  let r ← c.row id
  guard (c.active h r)
  if r.reserved then return id
  ((c.lanes.filter fun x => !x.reserved && x.space == r.space && c.active h x && c.elected x).map (·.id)).min?

inductive Status where
  | pending (atHeight : Nat)
  | active
  | exiting (atMs : Nat)
  | exited
  | slashed (slashId : Nat)
  | awaitingReadiness (targetEpoch : Nat)
  deriving DecidableEq, Inhabited

structure Validator where
  key : VKey
  peer : Nat
  stakeAccount : AccountId
  totalStake : Nat
  selfStake : Nat
  metadata : Nat
  status : Status
  activation : Nat
  electionExit : Option Nat
  deactivation : Option Nat
  deriving DecidableEq, Inhabited

/-- Ordered first-liable carrier heights and exact amounts in ledger units. -/
abbrev Lots := List (Nat × Nat)
def nanoXor : Nat := 10 ^ 19

def validLots (lots : Lots) (amount : Nat) :=
  lots.length <= 64 && decide ((lots.map Prod.fst).Pairwise (· < ·)) &&
  lots.all (fun (h,q) => h != 0 && q != 0 && q % nanoXor == 0) &&
  lots.foldlM (init := 0) (fun z lot => checkedAdd z lot.2) == some amount

structure Unbond where
  id : Nat
  amount : Nat
  releaseAt : Nat
  slashThrough : Nat
  liabilityRelease : Nat
  lots : Lots
  deriving DecidableEq, Inhabited

structure Share where
  key : ShareKey
  bonded : Nat
  pending : List (Nat × Unbond)
  metadata : Nat
  lots : Lots
  deriving DecidableEq, Inhabited

abbrev KeyId := Nat × Nat
structure ConsensusKey where
  id : KeyId
  publicKey : Nat
  expiry : Option Nat
  activation : Nat
  disabled : Bool
  pop : Option Nat
  pending : Bool
  replaces : Option KeyId
  deriving Inhabited

def ConsensusKey.live (k : ConsensusKey) (h : Nat) :=
  !k.disabled && k.activation <= h && k.expiry.all (h < ·)

/-- Outcome and verified seat indices of the transition at the same key as
`schedule.preparations`. Its committee and both proof lists are sorted and unique. -/
structure Readiness where
  outcome : Option (EpochDecision × Beacon)
  credentials : Bool
  threshold : List Nat
  pq : List Nat

/-- A signed contract keeps its limit, in billionths of XOR, throughout the tenure. -/
structure DelegationContract where
  limit : Option Nat
  commission : Nat
  deriving DecidableEq, Inhabited

structure State where
  height : Nat
  nowMs : Nat
  genesis : Bool
  emptyBlockHashes : Bool
  network : Nat
  catalogs : Catalogs
  schedule : Schedule
  monetary : MonetarySource
  /-- Absent or canonical-decoded original NPoS parameter. A decoder error is malformed. -/
  npos : Except Err (Option Npos)
  /-- Original committed parameters before any same-block change. -/
  parentNpos : Except Err (Option Npos)
  cadenceMs : Nat
  /-- Epoch length of the committed schedule. Every root has one, with or without an NPoS parameter. -/
  epochBlocks : Nat
  /-- Canonical metadata projection. Missing both fields closes nominations.
  A limit without commission or a malformed unsigned field fails decoding. -/
  terms : Nat → Except Err (Option DelegationContract)
  /-- Checked registration owner for direct and candidate admissions. An invalid
  binding yields none. A retained tenure continues to use its signed contract. -/
  commissionOnly : Option Bool
  validators : List (VKey × Validator)
  shares : List (ShareKey × Share)
  custody : VKey → Option (AssetKey × Nat)
  /-- The single stake reserve index is numeric.custody.stake. -/
  numeric : Iroha.Isi.Asset.Numeric.State
  rewards : Rewards
  keyIds : List KeyId
  keyLead : Nat
  blsBatchLimit : Nat
  allowedSuites : List Suite
  deriveKeyId : Nat → Nat → Nat
  signatory : AccountId → Option Nat
  /-- Signature over network, exact encoded registration and activation height. -/
  verifyRegistration : Nat → Nat → List Nat → Nat → Nat → Bool
  /-- Native peer-added events preserve their order in the event buffer. -/
  addedPeers : List Nat
  transferBinding : Nat → List Nat → Option (List UInt8)
  directTransferHash : Nat → List UInt8 → AccountId → AssetKey → AssetKey → Nat → Option Nat
  unbondHash : Unbond → Option Nat
  globalDefinition : AssetDefId → Bool
  peers : List Nat
  committed : List Nat
  /-- Current, activating and newly selected seats of the native boundary guard. -/
  boundarySeats : List Nat
  /-- Transition outcome present, and the preparation's seats. -/
  transitions : List (Bool × List Nat)
  indexByPk : Nat → List KeyId
  consensusKeys : KeyId → Option ConsensusKey
  obligations : List LaneCustody
  evidence : List (Nat × Bool)
  sccp : Liability
  accountHash : AccountId → Option Nat
  /-- Cryptographic verification of network/lane/validator/new-peer/height/old-peer consent. -/
  verifyRebind : Nat → Lane → AccountId → Nat → Nat → Nat → Nat → Bool
  readiness : Nat → Option Readiness
  /-- Committed block hashes at their one-based heights. -/
  cutoffHash : Nat → Option Nat
  verifyRenewal : Nat → AccountId → Nat → Nat → Nat → Nat → Bool

def bootstrap (s : State) := s.genesis && s.emptyBlockHashes

/-- A same-suite peer and a withdrawal never require an upgrade order. A foreign
peer has to match the order at the authenticated epoch of this network. -/
def authenticatedEpoch (s : State) (peer : Option Nat) : Except Err Epoch := do
  let (epoch,incumbent) ← s.schedule.current s.network
  check (epoch.first <= s.height && s.height <= epoch.last)
  if let some key := peer then
    let candidate ← get (s.schedule.suite key) .malformed
    if candidate != incumbent then
      let order ← get (← s.schedule.votingUpgrade) .policy
      check (order.admitsCandidate epoch.network epoch.index incumbent candidate)
  return epoch

/-- Successful admission of a foreign suite needs the current network's open
order and is always a move from BLS to ML-DSA. -/
theorem foreign_suite_requires_order {s : State} {peer epoch result incumbent candidate}
    (current : s.schedule.current s.network = .ok (epoch,incumbent))
    (key : s.schedule.suite peer = some candidate) (other : candidate ≠ incumbent)
    (admitted : authenticatedEpoch s (some peer) = .ok result) :
    ∃ order, s.schedule.votingUpgrade = .ok (some order) ∧ order.valid = true ∧
      order.network = epoch.network ∧ epoch.index ≤ order.selectionEpoch ∧
      incumbent = .bls ∧ candidate = .mlDsa := by
  simp [authenticatedEpoch, current, key, other, bind, Except.bind, check, get] at admitted
  split at admitted <;> simp_all
  cases hu : s.schedule.votingUpgrade with
  | error err => simp [hu] at admitted
  | ok o =>
    cases o with
    | none => simp [hu] at admitted
    | some order =>
      simp [hu] at admitted
      split at admitted <;> simp_all
      rename_i accepts
      obtain ⟨valid, network, openEpoch, source, target⟩ := (Order.admitsCandidate_iff ..).mp accepts
      obtain ⟨_, _, _, bls, mlDsa⟩ := (Order.valid_iff ..).mp valid
      exact ⟨valid, network, openEpoch, source.trans bls, target.trans mlDsa⟩

def checkPeerSuite (s : State) (lane peer : Nat) : Except Err Unit := do
  if lane == 0 && !bootstrap s then
    let _ ← authenticatedEpoch s (some peer)

def policy (s : State) : Except Err (Option Npos) := do
  let result ← s.npos
  check (result.all Npos.valid) .malformed
  return result

def admissionPolicy (s : State) : Except Err Npos := do
  let p ← get (← if s.genesis && s.emptyBlockHashes then s.npos else s.parentNpos)
  check p.valid .malformed
  return p

def delegationTerms (s : State) (metadata : Nat) : Except Err (Option DelegationContract) := do
  let terms ← s.terms metadata
  check (terms.all fun t =>
    match t.limit with
    | none => t.commission <= 10000
    | some n => n > 0 && n <= u64max && t.commission < 10000)
  return terms

def registrationTerms (s : State) (metadata : Nat) : Except Err Unit := do
  let some terms ← delegationTerms s metadata | return ()
  check (terms.limit.isNone == (← get s.commissionOnly))

def laneAllowed (s : State) (l : Lane) : Bool :=
  (s.catalogs.row l).any fun r => s.catalogs.active s.height r && s.catalogs.elected r

def owner (s : State) (l : Lane) := s.catalogs.owner s.height l == some l

def globalHold (s : State) (v : Validator) :=
  v.key.1 == 0 && (s.boundarySeats.contains v.peer || s.committed.contains v.peer ||
    s.transitions.any fun (done,seats) => !done && seats.contains v.peer)

def laneHold (s : State) (p : Option Npos) (v : Validator) :=
  s.obligations.any fun c => c.retains s.height (p.map (·.horizon) |>.getD 0)
    (p.map (·.delay) |>.getD 0) s.evidence s.accountHash ⟨v.key,v.activation⟩

def valAt (s : State) (key : VKey) : Except Err Validator := do
  let v ← get (s.validators.lookup key)
  check (key == v.key)
  check (v.stakeAccount == v.key.2)
  return v

def peerRegistered (s : State) (lane : Lane) (peer height : Nat) : Except Err Unit := do
  check (s.peers.contains peer)
  let req := if lane == 0 then 0 else 1 -- Validator and Committee key roles
  let ids := s.indexByPk peer
  check (ids.any fun i => i.1 == req && (s.consensusKeys i).any (·.live s.height))
  check (ids.any fun i => i.1 == req && (s.consensusKeys i).any fun k =>
    k.id == i && k.publicKey == peer && k.expiry.isNone && k.live height)
  check (lane != 0 || s.committed.isEmpty || s.committed.contains peer)

/-- Only the global validator table has a block between opening the PQ draw
and freezing the selected seats in the boundary guard. -/
def pqOpening (s : State) (v : Validator) : Option Epoch := do
  guard (v.key.1 == 0)
  let current ← s.schedule.readySlots s.height
  guard (current.epoch.beacon == .pqV1 && s.height + 1 <= u64max &&
    s.height + 1 == current.epoch.last)
  return current.epoch

/-- The original floor for this peer in the E+1 preparation survives policy changes. -/
def openingFloor (s : State) (e : Epoch) (peer : Nat) : Option Nat := do
  guard (e.index + 1 <= u64max)
  let p ← s.schedule.preparations (e.index + 1)
  guard (p.seats.keys.contains peer)
  return p.minSelf

def preservesOpening (s : State) (old v : Validator) : Bool :=
  (pqOpening s old).all fun e =>
    (old.deactivation.isSome || (v.peer == old.peer && v.activation == old.activation &&
      v.deactivation == old.deactivation)) &&
    (openingFloor s e old.peer).all fun floor =>
      decide (old.selfStake >= floor) == decide (v.selfStake >= floor)

theorem opening_binding {s old v e}
    (h : preservesOpening s old v) (ho : pqOpening s old = some e)
    (live : old.deactivation = none) :
    v.peer = old.peer ∧ v.activation = old.activation ∧ v.deactivation = none := by
  simp [preservesOpening, ho, live] at h
  exact ⟨h.1.1.1, h.1.1.2, h.1.2⟩

theorem opening_eligibility {s old v e floor}
    (h : preservesOpening s old v) (ho : pqOpening s old = some e)
    (hf : openingFloor s e old.peer = some floor) :
    old.selfStake >= floor ↔ v.selfStake >= floor := by
  simp [preservesOpening, ho, hf] at h
  exact h.2

def frozen (s : State) (v : Validator) : Except Err Unit := do
  let some old := s.validators.lookup v.key | return ()
  check (preservesOpening s old v)
  let changed := v.peer != old.peer || v.activation != old.activation
  check (!(globalHold s old && (changed || v.deactivation != old.deactivation)))
  let p ← policy s
  check (!(laneHold s p old && changed))

theorem frozen_preserves_opening {s old v}
    (h : frozen s v = .ok ()) (lookup : s.validators.lookup v.key = some old) :
    preservesOpening s old v := by
  by_cases ok : preservesOpening s old v
  · exact ok
  · simp [frozen, lookup, check, bind, Except.bind, ok] at h

def updateRow [BEq κ] (rows : List (κ × α)) (key : κ) (v : α) :=
  rows.map fun (k,old) => (k, if k == key then v else old)

def setValidator (s : State) (key : VKey) (v : Validator) :=
  {s with validators := updateRow s.validators key v}

def prune (s : State) : Except Err State := do
  let p ← policy s
  let rows ← s.validators.filterM fun (k,v) => do
    if k != v.key || !(v.status matches .exited | .slashed _) || globalHold s v ||
        !(v.deactivation.any (fun d => v.activation <= d && d <= s.height)) ||
        laneHold s p v || v.totalStake != 0 || v.selfStake != 0 ||
        s.shares.any (fun (sk,_) => sk.1 == k.1 && sk.2.1 == k.2) then
      return true
    s.sccp.blocked ⟨k,v.activation⟩ none
  return {s with validators := rows}

def lifecycle (s : State) : Except Err State := do
  let _ ← policy s
  let promoted ← s.validators.mapM fun (k,v) => do
    if k != v.key || !owner s k.1 then return (k,v)
    let .pending atHeight := v.status | return (k,v)
    if atHeight > s.height then return (k,v)
    check (atHeight == v.activation)
    check v.deactivation.isNone
    return (k,{v with status := .active})
  let p ← policy s
  let released := promoted.map fun (k,v) => Id.run do
    let .exiting atMs := v.status | return (k,v)
    if k == v.key && v.deactivation.any (· <= s.height) && !globalHold s v &&
        !laneHold s p v && atMs <= s.nowMs then return (k,{v with status := .exited})
    return (k,v)
  prune {s with validators := released}

end Iroha.Isi.Finance.Staking
