import Iroha.Isi.Game.Payout

/-! Records of game.rs, game_items.rs, game_resources.rs and nft_custody.rs. Hashes and byte
strings are naturals and lists; every hash, encoding and signature is a fixed function of its
preimage in `Crypto`. Heights, ticks, epochs, revisions and reference counts are naturals with the
Rust width checks stated in the handlers. -/

namespace Iroha.Isi.Game

abbrev Bytes := List Nat

/-- Unsupported algorithms stay distinct from both accepted signature suites. -/
inductive GameSuite where
  | ed25519 | mlDsa65 | other
  deriving DecidableEq, Repr, Inhabited

structure Key where
  id : Nat
  suite : GameSuite
  deriving DecidableEq, Repr, Inhabited

structure Sig where
  length : Nat
  id : Nat
  deriving DecidableEq, Repr, Inhabited

inductive Access where
  | anyone
  | invite (key : Key)
  deriving DecidableEq, Repr

inductive PayoutPolicy where
  | noPayout | equalWinnersOrRefund
  deriving DecidableEq, Repr

structure Manifest where
  version : Nat
  application : Nat
  profile : Nat
  parameters : Bytes
  minPlayers : Nat
  maxPlayers : Nat
  batchTicks : Nat
  maxTicks : Nat
  maxInput : Nat
  maxData : Nat
  access : Access
  payout : PayoutPolicy
  deriving DecidableEq, Repr

structure Participant where
  account : AccountId
  key : Key
  data : Bytes
  dnf : Option Nat
  deriving DecidableEq, Repr

structure Checkpoint where
  session : Nat
  epoch : Nat
  tick : Nat
  transcript : Nat
  root : Nat
  terminal : Bool
  deriving DecidableEq, Repr

structure SlotSig where
  slot : Nat
  sig : Sig
  deriving DecidableEq, Repr

structure SignedCheckpoint where
  body : Checkpoint
  sigs : List SlotSig
  replay : Bytes
  deriving DecidableEq, Repr

structure Frontier where
  session : Nat
  epoch : Nat
  start : Nat
  parent : Nat
  commitments : List Nat
  sigs : List SlotSig
  deriving DecidableEq, Repr

structure Batch where
  epoch : Nat
  start : Nat
  inputs : List Bytes
  dnf : List Nat
  deriving DecidableEq, Repr

structure Anchor where
  tick : Nat
  root : Nat
  deriving DecidableEq, Repr

structure Claim where
  slot : Nat
  amount : Nat
  remaining : Nat
  deriving DecidableEq, Repr

structure NftId where
  domain : Nat
  name : Nat
  deriving DecidableEq, Repr, Inhabited

structure ItemStake where
  slot : Nat
  nft : NftId
  custody : AccountId
  metadata : Nat
  recipient : Option AccountId
  claimed : Bool
  deriving DecidableEq, Repr

structure Resource where
  slot : Nat
  nft : NftId
  metadata : Nat
  role : Nat
  owner : AccountId
  custody : AccountId
  reservedAt : Nat
  releasedAt : Option Nat
  deriving DecidableEq, Repr

/-- `GameResourceReservationClauseV1` and the equal-shaped compiled requirement; the return policy
enum has one value. -/
structure Clause where
  nft : NftId
  metadata : Nat
  role : Nat
  deriving DecidableEq, Repr

structure Outcome where
  tick : Nat
  winners : List Nat
  result : Bytes
  deriving DecidableEq, Repr

inductive Phase where
  | lobby | playing | selecting | commit | reveal | proof | settled | cancelled
  deriving DecidableEq, Repr

def Phase.closed : Phase → Bool
  | .settled | .cancelled => true
  | _ => false

/-- The end of a phase: its last block height and, for a timed dispute phase, the block time in
milliseconds that must also pass. Time zero means that only the height counts. -/
structure Deadline where
  height : Nat
  time : Nat
  deriving DecidableEq, Repr

structure Session where
  id : Nat
  network : Nat
  manifest : Manifest
  profile : Nat
  manifestHash : Nat
  asset : AssetDefId
  stake : Nat
  payoutScale : Nat
  custody : AccountId
  liability : Nat
  claims : List Claim
  items : List ItemStake
  resources : List Resource
  players : List Participant
  rosterHash : Nat
  phase : Phase
  revision : Nat
  epoch : Nat
  deadline : Deadline
  checkpoint : Option SignedCheckpoint
  /-- Ledger-computed Stock state. The empty field on every other row projects to none. -/
  simulationState : Option Bytes
  pending : Option Frontier
  nextTick : Nat
  commitments : List (Option Nat)
  reveals : List (Option Bytes)
  anchors : List Anchor
  batches : List Batch
  disputeRoot : Nat
  verification : Option Nat
  terminalAt : Option Nat
  result : Option Outcome
  deriving DecidableEq, Repr

/-- The immutable admission projection bound by the roster hash and by the proof statement. -/
structure Admission where
  players : List (AccountId × Key × Bytes)
  wagers : List (Nat × NftId × Nat)
  resources : List (Nat × NftId × Nat × Nat)
  deriving DecidableEq, Repr

def Session.admission (s : Session) : Admission where
  players := s.players.map fun p => (p.account, p.key, p.data)
  wagers := s.items.map fun i => (i.slot, i.nft, i.metadata)
  resources := s.resources.map fun r => (r.slot, r.nft, r.metadata, r.role)

structure Statement where
  network : Nat
  session : Nat
  roster : Nat
  manifest : Nat
  dispute : Nat
  transcript : Nat
  outcome : Nat
  deriving DecidableEq, Repr

structure Proof where
  version : Nat
  profile : Nat
  statement : Statement
  payload : Bytes
  deriving DecidableEq, Repr

/-- A compiled execution profile: the descriptor bytes and the release qualification flag. -/
structure Profile where
  descriptor : Nat
  qualified : Bool
  deriving DecidableEq, Repr

structure Verification where
  profile : Nat
  statement : Nat
  proof : Nat
  height : Nat
  deriving DecidableEq, Repr

/-- The retained history an execution proof must explain. -/
structure History where
  checkpoint : Option Checkpoint
  anchors : List Anchor
  batches : List Batch
  players : List Participant
  epoch : Nat

/-- Slots still holding gameplay authority. -/
def Session.active (s : Session) : List Nat :=
  (List.range s.players.length).filter fun i => (s.players[i]?).any fun p => p.dnf.isNone

/-- Encoded-length facts of `GameAdmissionBodyV1::validate` that concern text and codec sizes. -/
structure Sizes where
  account : AccountId → Bool
  nft : NftId → Bool
  admission : Admission → Bool
  resourceSet : List Resource → Bool
  clause : Clause → Bool

/-- Profile-independent geometry. `Crypto.admitted` checks the exact signature suite. -/
def Admission.valid (z : Sizes) (a : Admission) : Bool :=
  decide (a.players.length ≤ 32) && decide (a.wagers.length ≤ 32) &&
  decide (a.resources.length ≤ 128) &&
  a.players.all (fun p => z.account p.1 && decide (p.2.2.length ≤ 4096)) &&
  decide (a.players.map (·.1)).Nodup && decide (a.players.map (·.2.1)).Nodup &&
  a.wagers.all (fun x => z.nft x.2.1 && decide (x.1 < a.players.length)) &&
  decide ((a.wagers.map (·.1)).Pairwise (· < ·)) &&
  a.resources.all (fun r => z.nft r.2.1 && decide (r.1 < a.players.length)) &&
  decide ((a.resources.map fun r => (r.1, r.2.2.2)).Pairwise
    (fun x y => x.1 < y.1 ∨ x.1 = y.1 ∧ x.2 < y.2)) &&
  a.resources.all (fun r => decide ((a.resources.filter fun x => x.1 == r.1).length ≤ 4)) &&
  decide (a.wagers.map (·.2.1) ++ a.resources.map (·.2.1)).Nodup &&
  z.admission a

/-- `game_resources::validate_record_geometry`. -/
def geometry (z : Sizes) (s : Session) : Bool :=
  decide (s.resources.length ≤ 128) && s.resources.all (fun r => z.nft r.nft) &&
  s.resources.all (fun r => z.account r.owner && z.account r.custody) &&
  s.resources.all (fun r => decide ((s.resources.filter fun x => x.slot == r.slot).length ≤ 4)) &&
  decide ((s.resources.map fun r => (r.slot, r.role)).Pairwise
    (fun x y => x.1 < y.1 ∨ x.1 = y.1 ∧ x.2 < y.2)) &&
  decide (s.resources.map (·.nft)).Nodup && decide (s.resources.map (·.custody)).Nodup &&
  s.resources.all (fun r => (s.players[r.slot]?).map (·.account) == some r.owner) &&
  s.resources.all (fun r => decide (0 < r.reservedAt) &&
    r.releasedAt.all (fun h => decide (r.reservedAt ≤ h)) &&
    s.resources.all fun x => x.releasedAt == r.releasedAt) &&
  s.resources.all (fun r => !(s.players.map (·.account)).contains r.custody) &&
  decide (s.players.length ≤ 32) && decide (s.players.map (·.account)).Nodup &&
  s.players.all (fun p => z.account p.account) && z.resourceSet s.resources

/-- `match_resource_requirements_v1`. -/
def clausesMatch (z : Sizes) (clauses required : List Clause) : Bool :=
  let ok := fun (xs : List Clause) => decide (xs.length ≤ 4) && xs.all (fun c => z.nft c.nft && z.clause c) &&
    decide ((xs.map (·.role)).Pairwise (· < ·)) && decide (xs.map (·.nft)).Nodup
  ok clauses && ok required && clauses == required

end Iroha.Isi.Game
