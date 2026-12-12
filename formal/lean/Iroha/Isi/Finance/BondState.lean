import Iroha.Core.Catalog

/-!
# Bond contract and servicing tables

Identifiers encode equality and the order of canonical keys. Time fields of a decoded record
and transaction are unsigned 64-bit milliseconds. Quantities count 10⁻²⁸ units.
The immutable registered schedule is separate from the effective schedule altered by a call.
Bond events and logs carry the committed transition and do not modify these tables.
-/
namespace Iroha.Isi.Finance.Bond

inductive Kind where | coupon | redemption deriving DecidableEq, Inhabited
inductive Life where | active | called | matured | defaulted deriving DecidableEq, Inhabited
inductive Status where
  | scheduled | recording | recorded | funded | closed | defaulted | cancelled
  deriving DecidableEq, Inhabited
inductive Phase where | holders | escrows deriving DecidableEq, Inhabited

structure Cursor where
  phase : Phase := .holders
  afterAsset : Option AssetKey := none
  afterEscrow : Option Nat := none
  deriving Inhabited

structure FlowTerms where
  index : Nat
  kind : Kind
  recordDate : Nat
  paymentDate : Nat
  rate : Nat
  deriving Inhabited

structure CallTerms where
  firstDate : Nat
  priceBps : Nat
  notice : Nat
  deriving Inhabited

structure Identifiers where
  isin : Option String
  cfi : Option String
  lei : Option String
  taxonomyVersion : String
  taxonomyDigest : Option Nat
  deriving Inhabited

structure Terms where
  issuer : AccountId
  agent : AccountId
  payment : AssetDefId
  denomination : Nat
  couponBps : Nat
  frequency : Nat
  dayCount : Fin 4
  issue : Nat
  maturity : Nat
  redemptionBps : Nat
  grace : Nat
  call : Option CallTerms
  schedule : List FlowTerms
  identifiers : Identifiers
  legalDigest : Nat
  deriving Inhabited

structure Flow where
  terms : FlowTerms
  status : Status := .scheduled
  recording : Option Cursor := none
  holders : Nat := 0
  claimed : Nat := 0
  entitled : Nat := 0
  due : Nat := 0
  funded : Nat := 0
  paid : Nat := 0
  recordedAt : Option Nat := none
  fundedAt : Option Nat := none
  closedAt : Option Nat := none
  evidence : Option Nat := none
  deriving Inhabited

structure Record where
  id : AssetDefId
  vault : AccountId
  terms : Terms
  life : Life := .active
  outstanding : Nat
  redeemed : Nat := 0
  retired : Nat := 0
  frozen : Bool := false
  flows : List Flow
  deriving Inhabited

structure Entitlement where
  units : Nat
  amount : Nat
  claimedAt : Option Nat := none
  deriving Inhabited

structure Escrow where
  id : Nat
  definition : AssetDefId
  custody : AccountId
  seller : AccountId
  deriving Inhabited

structure Agreement where
  active : Bool
  custody : AssetKey
  quantity : Nat
  deriving Inhabited

abbrev Entitlements := AssetDefId → Nat → AccountId → Option Entitlement

structure State where
  now : Nat
  /-- Values of the ordered bond table. Keys are the record identifiers. -/
  bonds : List Record
  vaults : AccountId → Option AssetDefId
  entitlements : Entitlements
  globalPolicy : AssetDefId → Bool
  owner : AssetDefId → AccountId
  /-- Domain-separated non-signing public key derivation. -/
  deriveVault : AssetDefId → AccountId
  /-- Members in B-tree AssetId order, after selecting this definition. -/
  assetIndex : AssetDefId → List AssetKey
  /-- Escrow records in B-tree EscrowId order. -/
  escrows : List Escrow
  gameCustody : AccountId → Option Nat
  amxCustody : Option AccountId
  repoByCounterparty : AccountId → List Nat
  repoByCustodian : AccountId → List Nat
  agreements : Nat → Option Agreement
  deriving Inhabited

def key (d : AssetDefId) (a : AccountId) : AssetKey := ⟨a,d,.global⟩
def maxU64 : Nat := 2^64-1
def maxU32 : Nat := 2^32-1

def State.load (s : State) (d : AssetDefId) := s.bonds.find? (·.id == d)

def State.store (s : State) (r : Record) : State :=
  {s with bonds := r :: s.bonds.filter (·.id != r.id)}

def State.putEnt (s : State) (d : AssetDefId) (i : Nat) (a : AccountId)
    (e : Option Entitlement) : State :=
  {s with entitlements := fun d' i' a' => if d' = d ∧ i' = i ∧ a' = a then e
    else s.entitlements d' i' a'}

def Record.servicing (r : Record) := r.life == .active || r.life == .called
def Flow.claimable (f : Flow) := f.status == .funded || f.status == .closed

def Record.setFlow (r : Record) (index : Nat) (f : Flow) :=
  {r with flows := r.flows.set index f}

def Record.mature (r : Record) : Record :=
  if r.servicing && r.flows.all (fun f => f.status == .closed || f.status == .cancelled)
  then {r with life := .matured} else r

def decimalRatio (n factor divisor : Nat) : Option Nat :=
  let v := n * factor
  if divisor != 0 && v % divisor == 0 && representable (v / divisor)
  then some (v / divisor) else none

def pay (units rate : Nat) (spec : NumericSpec) : Option Nat := do
  let product := units * rate
  let unit := 10 ^ maxScale
  if spec.scale.isNone && product % unit != 0 then none else
    let quantum := 10 ^ (maxScale - spec.scale.getD maxScale)
    let q := product / (unit * quantum) * quantum
    if representable q then some q else none

/-- Checked pure computations such as page aggregation take no ledger or table effect on failure. -/
def fromResult (r : Except Err α) : Prog σ α :=
  match r with | .ok a => pure a | .error e => fail e

theorem fromResult_ok {r : Except Err α} {w w' : World σ} {a : α} :
    (fromResult r).run w = .ok (a,w') ↔ r = .ok a ∧ w' = w := by
  cases r <;> simp [fromResult, eq_comm]

theorem fromResult_within (r : Except Err α) (c : Effects) : (fromResult (σ := σ) r).Within c := by
  cases r <;> unfold fromResult <;> effects

def guardE (b : Bool) (e : Err := .policy) : Except Err Unit := if b then .ok () else .error e
def need (v : Option α) (e : Err := .arithmetic) : Except Err α := v.elim (.error e) .ok

end Iroha.Isi.Finance.Bond
