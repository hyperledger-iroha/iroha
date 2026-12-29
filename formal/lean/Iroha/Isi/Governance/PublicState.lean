import Iroha.Isi.Governance.Movement

/-!
# State of the public governance instructions

Citizens, standalone referenda, conviction locks and their slash ledger. Referendum selectors
are opaque numbers; `selectorValid` and `alias` are the pure string functions
`is_valid_governance_selector_v1` and `decode_governance_proposal_selector_alias_v1`.
`world.governance_lock_expiry_index` is derived from the lock table by `put_governance_locks`
and is therefore not a separate component.
-/

namespace Iroha.Isi.Governance.Public

abbrev RefId := Nat

/-- Frozen public conviction policy (`PlainConvictionPolicyV1`). -/
structure Policy where
  asset : AssetDefId
  /-- `asset_scale`, at most 28. -/
  scale : Nat
  bondEscrow : AccountId
  slashReceiver : AccountId
  minimumBond : Nat
  step : Nat
  maxConviction : Nat
  minimumTurnout : Nat
  num : Nat
  den : Nat
  deriving DecidableEq

/-- `GovernanceLockCustody`. -/
structure Custody where
  escrowed : Bool
  asset : AssetDefId
  bondEscrow : AccountId
  slashReceiver : AccountId
  deriving DecidableEq

/-- `GovernanceLockRecord`. -/
structure Lock where
  owner : AccountId
  amount : Nat
  slashed : Nat
  expiry : Nat
  direction : Nat
  duration : Nat
  custody : Custody
  deriving DecidableEq

inductive Status where | proposed | open | closed
  deriving DecidableEq

/-- `GovernanceReferendumRecord`: mode, frozen context and decided result (the three tallies and
the recorded approval). -/
structure Referendum where
  plain : Bool
  policy : Option Policy
  result : Option (Nat × Nat × Nat × Bool)
  status : Status
  hStart : Nat
  hEnd : Nat
  deriving DecidableEq

/-- `GovernanceReferendumRecord::is_closed_at`. -/
def Referendum.closedAt (f : Referendum) (height : Nat) : Bool :=
  match f.status, f.plain with
  | .closed, _ => true
  | _, true => decide (f.hEnd < height)
  | .open, false => f.hEnd + 1 == height
  | .proposed, false => false

/-- `GovernanceSlashEntry`. -/
structure Slash where
  total : Nat
  restituted : Nat
  /-- `GovernanceSlashReason`, an opaque tag. -/
  reason : Nat
  height : Nat
  deriving DecidableEq

/-- `CitizenshipRecord`. -/
structure Citizen where
  amount : Nat
  bondedHeight : Nat
  deriving DecidableEq

/-- `CitizenReferendumV1`; the details digest is opaque. -/
structure CitizenRow where
  proposer : AccountId
  title : List Char
  question : List Char
  details : Option Nat
  createdAt : Nat
  deriving DecidableEq

/-- `state_transaction.gov`, the fields these handlers read. -/
structure Config where
  citizenAsset : AssetDefId
  citizenEscrow : AccountId
  bondAmount : Nat
  plainEnabled : Bool
  maxCitizens : Nat
  /-- `min_enactment_delay`. -/
  delay : Nat := 0
  /-- `window_span`. -/
  span : Nat := 0
  /-- Policy template. Referendum creation reads the selected asset's fixed scale
  from the ledger, independently of the template's scale. -/
  voting : Option Policy := none

/-- What `governance_proposals` says about an aliased standalone selector. -/
structure TypedRow where
  /-- The row is stored under its own fingerprint. -/
  fingerprintOk : Bool
  /-- A bound operator equals the retained proposer. -/
  operatorOk : Bool

structure State (P : Type) where
  height : Nat
  /-- `is_initial_genesis_context`. -/
  genesis : Bool
  cfg : Config
  citizens : Table AccountId Citizen
  /-- The disjunction of the baseline member reference count's bond flag and
  `parliament_anonymous_tables::retains_citizenship_bond` in the same transaction.
  The projection assumes an exact live-attempt index and the corresponding frozen
  candidates and sealed assignments. A standing SCCP pause seat alone retains no bond. -/
  retained : AccountId → Bool
  locks : Table (RefId × AccountId) Lock
  referenda : RefId → Option Referendum
  slashes : RefId × AccountId → Option Slash
  /-- `sorafs_authority::active`: `none` when the selected services are unsupported. -/
  sorafsActive : Option Bool
  sorafsProposals : Nat → Bool
  typedRows : Nat → Option TypedRow
  /-- `is_trigger_execution_active`. -/
  inTrigger : Bool
  /-- `current_tx_hash.is_some()`. -/
  signed : Bool
  /-- `governance_ballot_entrypoint_binding`: the exact instruction and whether it was consumed. -/
  entry : Option (Nat × Bool)
  /-- `validate_fastpq_governance_lock`: source-profile capacity for one more lock row. -/
  fastpq : Bool
  /-- Asset-family tables behind the movement boundary. -/
  pol : P
  /-- The root selects one complete citizen referendum implementation. -/
  selected : Bool := false
  /-- The two roles fixed by the keyless implementation, absent under the original one. -/
  keylessRoles : Option (AccountId × AccountId) := none
  /-- Account class is protocol and the world holds no controller for the account. -/
  protocolRole : AccountId → Bool := fun _ => false
  /-- `world.citizen_referenda`. -/
  citizenRows : RefId → Option CitizenRow := fun _ => none
  /-- `world.citizen_referendum_proposers`. -/
  proposers : AccountId → Option RefId := fun _ => none
  /-- `world.elections` holds the selector. -/
  elections : RefId → Bool := fun _ => false

/-- `citizen_referendum::open_referendum_of` finds none: the account created no citizen referendum,
or this block finds its latest one closed. A missing record counts as open. -/
def previousClosed (s : State P) (a : AccountId) : Bool :=
  match s.proposers a with
  | none => true
  | some r => (s.referenda r).any (·.closedAt s.height)

variable {P : Type}

def slot : Slot (State P) P := ⟨State.pol, fun s p => { s with pol := p }⟩

/-- Pure string functions. -/
structure Names where
  selectorValid : RefId → Bool
  alias : RefId → Option Nat

/-- `typed_proposal_for_standalone_referendum(..)? .is_some()`; `none` is an error. -/
def typed (n : Names) (s : State P) (r : RefId) : Option Bool :=
  match n.alias r with
  | none => some false
  | some id =>
    match s.sorafsActive with
    | none => none
    | some act =>
      if act && s.sorafsProposals id then none else
      match s.typedRows id with
      | none => some false
      | some row => if row.fingerprintOk && row.operatorOk then some true else none

/-! ## Conviction arithmetic -/

/-- `PlainConvictionPolicyV1::units`: a canonical quantity of `10^-28` units in whole smallest
asset units. The mantissa is the canonical quantity without trailing zeros, so the only failures
are a fractional unit and the `u128` domain. -/
def Policy.units (p : Policy) (q : Nat) : Option Nat :=
  if p.scale ≤ 28 ∧ q % 10 ^ (28 - p.scale) = 0 ∧ q / 10 ^ (28 - p.scale) ≤ u128Max
  then some (q / 10 ^ (28 - p.scale)) else none

/-- `PlainConvictionPolicyV1::validate`. -/
def Policy.valid (p : Policy) : Bool :=
  decide (p.scale ≤ 28 ∧ p.step ≠ 0 ∧ p.maxConviction ≠ 0 ∧ p.den ≠ 0 ∧ p.num ≠ 0 ∧ p.num ≤ p.den) &&
  (p.units p.minimumBond).isSome

/-- The Newton iteration of `integer_sqrt`, with the decreasing root as fuel. -/
def sqrtFrom (v : Nat) : Nat → Nat → Nat
  | 0, r => r
  | f + 1, r =>
    let next := (r + v / r) / 2
    if next ≥ r then r else sqrtFrom v f next

def isqrt (v : Nat) : Nat := if v = 0 then 0 else sqrtFrom v v v

/-- `conviction_weight_from_units_v1` behind `PlainConvictionPolicyV1::weight`. -/
def Policy.weight (p : Policy) (q duration : Nat) : Option Nat :=
  if p.valid then
    match p.units q with
    | none => none
    | some u =>
      let w := isqrt u * min (duration / p.step + 1) p.maxConviction
      if w ≤ u128Max then some w else none
  else none

/-- `PlainConvictionPolicyV1::decide`: exact category shares, no rounding. -/
def Policy.decide (p : Policy) (a r b : Nat) : Option (Nat × Nat × Nat × Bool) :=
  if p.valid ∧ a + r ≤ u128Max ∧ a + r + b ≤ u128Max then
    some (a, r, b, a + r + b ≥ p.minimumTurnout && a + r ≠ 0 && a * p.den ≥ (a + r) * p.num)
  else none

/-- `GovernanceReferendumRecord::validate_context`. -/
def Referendum.valid (r : Referendum) : Bool :=
  match r.plain, r.policy, r.result, r.status with
  | true, some p, none, .proposed => p.valid
  | true, some p, none, .open => p.valid
  | true, some p, some d, .closed => p.decide d.1 d.2.1 d.2.2.1 == some d
  | false, none, none, _ => true
  | _, _, _, _ => false

/-- `plain_policy`. -/
def Referendum.plainPolicy (r : Referendum) : Option Policy :=
  if r.valid && r.plain then r.policy else none

/-- `GovernanceLockRecord::validate_plain_context`. -/
def Lock.valid (k : Lock) (p : Policy) : Bool :=
  p.valid && (p.units k.amount).isSome && (p.units k.slashed).isSome &&
  (checkedAdd k.amount k.slashed).isSome && (p.units (k.amount + k.slashed)).isSome &&
  decide (p.minimumBond ≤ k.amount + k.slashed) &&
  k.custody.escrowed && k.custody.asset == p.asset && k.custody.bondEscrow == p.bondEscrow &&
  k.custody.slashReceiver == p.slashReceiver && decide (p.step ≤ k.duration) &&
  decide (k.duration ≤ k.expiry) &&
  (k.amount == 0 || (k.owner != p.bondEscrow && k.owner != p.slashReceiver))

/-- The custody balance of a bond. -/
def Custody.escrow (c : Custody) : AssetKey := ⟨c.bondEscrow, c.asset, .global⟩
def Custody.receiver (c : Custody) : AssetKey := ⟨c.slashReceiver, c.asset, .global⟩

end Iroha.Isi.Governance.Public
