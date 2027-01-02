import Iroha.Isi.SorafsMarket.Kernel

/-!
# SoraFS reserve: records and economics

`ReservePolicyV1::{validate, quote}`, `ReserveQuote::{ledger_projection, lifecycle_projection}`,
`ReserveAuthorityPolicyV1::validate` and `ReserveProviderAccountV1` arithmetic, computed exactly in
`10^-28` units. Digests are opaque functions; digest zero is `[0; 32]`.
-/

namespace Iroha.Isi.SorafsMarket.Reserve

inductive Tier where | a | b | c deriving DecidableEq, Repr
inductive Class where | hot | warm | cold deriving DecidableEq, Repr
inductive Duration where | monthly | quarterly | annual deriving DecidableEq, Repr
inductive Stage where | active | warning | grace | delinquent | default deriving DecidableEq, Repr

structure TierCfg where
  tier : Tier
  underwriting : Nat
  cap : Option Nat
  apr : Nat
  deriving DecidableEq, Repr

structure Economics where
  version : Nat
  rates : List (Class × Nat)
  monthly : Nat
  quarterly : Nat
  annual : Nat
  tiers : List TierCfg
  topUp : Nat
  deriving DecidableEq, Repr

/-- `validate_ratio`. -/
def ratioOk (v : Nat) : Bool := v != 0 && decide (v ≤ 1000000)

def Economics.valid (e : Economics) : Bool :=
  e.version == 1 && ratioOk e.topUp && e.rates.length == 3 && e.tiers.length == 3 &&
  e.rates.all (fun r => r.2 != 0) && decide (e.rates.map (·.1)).Nodup &&
  decide (e.tiers.map (·.tier)).Nodup &&
  e.tiers.all (fun t => ratioOk t.underwriting && t.cap.all ratioOk) &&
  ratioOk e.monthly && ratioOk e.quarterly && ratioOk e.annual

def Economics.factor (e : Economics) : Duration → Nat
  | .monthly => e.monthly | .quarterly => e.quarterly | .annual => e.annual

/-- `tier_configuration`. -/
def Economics.tierCfg (e : Economics) (t : Tier) : Option TierCfg :=
  if e.valid then e.tiers.find? (·.tier == t) else none

structure Terms where
  provider : Nat
  owner : AccountId
  tier : Tier
  cls : Class
  duration : Duration
  capacity : Nat
  deriving DecidableEq, Repr

structure Quote where
  monthlyRent : Nat
  requirement : Nat
  effectiveRent : Nat
  balance : Nat
  topUp : Nat
  cap : Option Nat
  apr : Nat
  deriving DecidableEq, Repr

/-- Optional basis-point cap. -/
def capOf (monthly : Nat) : Option Nat → Option (Option Nat)
  | none => some none
  | some b => (xratio monthly b 10000).map some

/-- `ReservePolicyV1::quote`. -/
def Economics.quote (e : Economics) (t : Terms) (bal : Nat) : Option Quote := do
  chk e.valid
  chk (t.capacity != 0)
  let rate ← (e.rates.find? (·.1 == t.cls)).map (·.2)
  let cfg ← e.tiers.find? (·.tier == t.tier)
  let base ← xmul rate t.capacity
  let monthly ← xratio base (max (e.factor t.duration) 1) 10000
  let req ← xratio monthly cfg.underwriting 10000
  let off ← xratio bal 10000 cfg.underwriting
  let eff ← xsub monthly (min off monthly)
  let top ← xratio req e.topUp 10000
  let cap ← capOf monthly cfg.cap
  some ⟨monthly, req, eff, bal, top, cap, cfg.apr⟩

/-- `capped_sub`. -/
def capped (a b : Nat) : Option Nat := if a < b then some 0 else xsub a b

/-- `prorated_interest`. -/
def interest (p apr days : Nat) : Option Nat :=
  if p == 0 || apr == 0 || days == 0 then some 0 else xratio p (apr * days) (10000 * 365)

def Quote.meetsUnderwriting (q : Quote) : Option Bool := do
  let s ← capped q.requirement q.balance
  let _ ← capped q.topUp q.balance
  some (s == 0)

def Quote.needsTopUp (q : Quote) : Option Bool := do
  let _ ← capped q.requirement q.balance
  let s ← capped q.topUp q.balance
  some (s != 0)

def Quote.draw (q : Quote) (days : Nat) : Nat :=
  if days == 0 then 0 else match q.cap with | none => 0 | some c => min q.effectiveRent c

def Quote.capLeft (q : Quote) (draw : Nat) : Option Nat :=
  match q.cap with | none => some 0 | some c => xsub c draw

/-- The stage computed by `lifecycle_projection`. -/
def Quote.stage (q : Quote) (days grace dflt : Nat) : Option Stage := do
  chk (grace < dflt)
  let short ← capped q.requirement q.balance
  let top ← capped q.topUp q.balance
  let _ ← q.capLeft (q.draw days)
  let uncovered ← capped q.effectiveRent (q.draw days)
  let i ← interest (q.draw days) q.apr (days - grace)
  let _ ← xadd uncovered i
  some (if days > dflt || (days > 0 && uncovered != 0) then .default
    else if days > grace then .delinquent
    else if days > 0 then .grace
    else if top != 0 || short != 0 then .warning
    else .active)

/-- `ReserveAuthorityPolicyV1`. -/
structure Policy where
  version : Nat
  revision : Nat
  predecessor : Option Nat
  econ : Economics
  asset : AssetDefId
  custody : AccountId
  treasury : AccountId
  ops : AccountId
  decider : AccountId
  grace : Nat
  dflt : Nat
  maxDebt : Nat
  maxMoves : Nat
  maxAppeals : Nat
  deriving DecidableEq, Repr

def Policy.valid (p : Policy) : Bool :=
  p.version == 1 && p.revision != 0 &&
  (if p.revision == 1 then p.predecessor.isNone else p.predecessor.any (· != 0)) &&
  p.econ.valid && p.custody != p.treasury && decide (p.grace < p.dflt) && p.maxDebt != 0 &&
  decide (1 ≤ p.maxMoves ∧ p.maxMoves ≤ 256) && decide (1 ≤ p.maxAppeals ∧ p.maxAppeals ≤ 16)

structure PolicyRec where
  policy : Policy
  digest : Nat
  by_ : AccountId
  at_ : Nat
  deriving DecidableEq, Repr

/-- The balance that backs every provider partition. -/
def Policy.custodyKey (p : Policy) : AssetKey := ⟨p.custody, p.asset, .global⟩
def Policy.treasuryKey (p : Policy) : AssetKey := ⟨p.treasury, p.asset, .global⟩
def Policy.ownerKey (p : Policy) (o : AccountId) : AssetKey := ⟨o, p.asset, .global⟩

/-- `ReserveProviderAccountV1`. -/
structure Account where
  terms : Terms
  digest : Nat
  revision : Nat
  balance : Nat
  principal : Nat
  accrued : Nat
  cap : Nat
  stage : Stage
  days : Nat
  moves : Nat
  appeals : Nat
  rentAt : Nat
  interestAt : Nat
  updatedAt : Nat
  deriving DecidableEq, Repr

/-- `validate_provider_record`. -/
def Account.valid (a : Account) (pid : Nat) : Bool :=
  a.terms.provider == pid && a.terms.capacity != 0 && a.digest != 0 && a.revision != 0 &&
  decide (a.principal ≤ a.cap) && decide (a.moves ≤ 256) && decide (a.appeals ≤ 16) &&
  a.rentAt != 0 && a.interestAt != 0 && a.updatedAt != 0 &&
  decide (a.rentAt ≤ a.updatedAt) && decide (a.interestAt ≤ a.updatedAt)

def Account.debt (a : Account) : Option Nat := xadd a.principal a.accrued

def month : Nat := 30 * 86400

/-- `rent_periods_due_at`. -/
def Account.periodsDue (a : Account) (now : Nat) : Option Nat :=
  if a.rentAt ≤ now then some ((now - a.rentAt) / month) else none

/-- `rent_days_past_due_at`. -/
def Account.daysDue (a : Account) (now : Nat) : Option Nat := do
  let _ ← a.periodsDue now
  let b ← addMax u64Max a.rentAt month
  some (min ((now - b) / 86400) u16Max)

/-- `ReserveProviderAccountV1::accrue_interest`. -/
def Account.accrue (a : Account) (apr now : Nat) : Option Account := do
  let e ← subNat now a.interestAt
  let days := e / 86400
  if days == 0 then some a else do
    chk (days ≤ u16Max)
    let anchor ← addMax u64Max a.interestAt (days * 86400)
    if a.principal == 0 then some { a with interestAt := anchor } else do
      let i ← interest a.principal apr days
      let t ← xadd a.accrued i
      some { a with accrued := t, interestAt := anchor }

/-- `advance_provider_revision`. -/
def Account.advance (a : Account) (now : Nat) : Option Account := do
  chk (a.updatedAt ≤ now)
  chk (a.rentAt ≤ now && a.interestAt ≤ now)
  let r ← addMax u64Max a.revision 1
  some { a with revision := r, updatedAt := now }

inductive MoveKind where | topUp | withdrawal deriving DecidableEq, Repr
inductive Status where | pending | approved | rejected deriving DecidableEq, Repr

structure Movement where
  id : Nat
  provider : Nat
  kind : MoveKind
  amount : Nat
  by_ : AccountId
  expected : Nat
  digest : Nat
  status : Status
  at_ : Nat
  decided : Option (AccountId × Nat × List UInt8)
  deriving DecidableEq

def Movement.valid (m : Movement) (id : Nat) : Bool :=
  m.id == id && m.id != 0 && m.amount != 0 && m.expected != 0 && m.digest != 0 && m.at_ != 0 &&
  (if m.status == .pending then m.decided.isNone else m.decided.isSome)

structure Appeal where
  id : Nat
  provider : Nat
  by_ : AccountId
  stage : Stage
  reason : List UInt8
  evidence : Option Nat
  expected : Nat
  status : Status
  at_ : Nat
  decided : Option (AccountId × Nat × List UInt8)
  deriving DecidableEq

def Appeal.valid (m : Appeal) (id : Nat) : Bool :=
  m.id == id && m.id != 0 && !m.reason.isEmpty && decide (m.reason.length ≤ 2048) &&
  m.expected != 0 && m.at_ != 0 &&
  (if m.status == .pending then m.decided.isNone else m.decided.isSome)

/-- Non-empty bounded reason text. -/
def reasonOk (r : List UInt8) : Bool := !r.isEmpty && decide (r.length ≤ 2048)

inductive Kind where
  | policy | registered | requested | approved | rejected | rent | lifecycle | drawn | repaid
  | appealed | accepted | refused
  deriving DecidableEq, Repr

/-- `ReservePersistedEventV1`. -/
structure Event where
  seq : Nat
  height : Nat
  index : Nat
  kind : Kind
  provider : Option Nat
  op : Option Nat
  digest : Nat
  revision : Nat
  stage : Option Stage
  by_ : AccountId
  atMs : Nat
  deriving DecidableEq, Repr

def Event.shape (e : Event) : Bool :=
  match e.kind with
  | .policy => e.provider.isNone && e.op.isNone && e.revision == 0 && e.stage.isNone
  | .registered => e.provider.isSome && e.op.isNone && e.revision == 1 && e.stage.isSome
  | .rent | .lifecycle | .drawn | .repaid =>
    e.provider.isSome && e.op.isNone && e.revision != 0 && e.stage.isSome
  | _ => e.provider.isSome && e.op.isSome && e.revision != 0 && e.stage.isSome

/-- `validate_persisted_event`. -/
def Event.valid (e : Event) (seq : Nat) : Bool :=
  e.seq != 0 && e.seq == seq && e.height != 0 && e.atMs != 0 && e.digest != 0 &&
  e.provider != some 0 && e.op != some 0 && e.shape

/-- `validate_event_successor`. -/
def Event.follows (p : Option Event) (e : Event) : Bool :=
  match p with
  | none => e.seq == 1 && e.index == 0
  | some p => p.seq + 1 == e.seq && (decide (p.height < e.height) && e.index == 0 ||
      p.height == e.height && p.index + 1 == e.index)

/-- `ReserveStateV1`. -/
structure Head where
  policy : PolicyRec
  seq : Nat
  height : Nat
  index : Nat
  deriving DecidableEq, Repr

/-- `ProviderCreditRecord` fields the reserve reads or writes (the credit family owns the rest). -/
structure Credit where
  bonded : Nat
  slashed : Nat
  required : Nat
  /-- `last_penalty_epoch`. -/
  penalty : Option Nat
  /-- Every other field of the record. -/
  rest : Nat
  deriving DecidableEq, Repr

structure State where
  /-- Digest of a policy (domain-separated canonical encoding). -/
  digest : Policy → Nat
  head : Option Head
  events : Table Nat Event
  providers : Table Nat Account
  movements : Table Nat Movement
  appeals : Table Nat Appeal
  /-- `provider_owners`. -/
  owners : Table Nat AccountId
  /-- `provider_credit_ledger`. -/
  credit : Table Nat Credit
  /-- `capacity_declarations`: the declared stake, or `none` when the payload does not decode. -/
  stake : Table Nat (Option Nat)
  /-- `capacity_declarations[..].committed_capacity_gib`. -/
  committed : Table Nat Nat
  /-- `HashOf` of a provider credit row. -/
  creditHash : Credit → Nat
  /-- `backs_privacy_pool`: whether the account is the reserve of a private pool, which only that pool
  can debit. `none` if the retained reserves are unreadable. -/
  poolReserve : AccountId → Option Bool

end Iroha.Isi.SorafsMarket.Reserve
