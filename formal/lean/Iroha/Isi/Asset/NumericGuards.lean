import Iroha.Isi.Asset.Payment
import Iroha.Isi.Asset.RetailDayState
import Iroha.Isi.Asset.UidActivity

/-! Balance prechecks common to ordinary transfers, checked fee movements, and supply changes.
External custody rows are projections of the indicated indexes. In particular, the SoraFS
policy/journal reader and retained fee-policy registry supply already decoded rows. -/
namespace Iroha.Isi.Asset.Numeric

deriving instance DecidableEq for Controls.Limit, Controls.Usage, Controls.Record

structure Delta where
  beforeSource : Nat
  afterSource : Nat
  beforeDestination : Nat
  afterDestination : Nat
  deriving DecidableEq

structure Plan where
  source : AssetKey
  destination : AssetKey
  amount : Nat
  delta : Delta
  controlBefore : Option Controls.Record
  controlAfter : Option Controls.Record
  retail : Option RetailDay.UsageUpdate
  activity : Uid.Activity := .payment
  monetary : Option RetailDay.Purpose := none

def activeRecord (s : Maintenance.State) (l : Ledger) (k : AssetKey) :
    Except Err (Option Controls.Record) := do
  check (l.account k.account) .notFound
  return (← Controls.decodeStore (s.controls.raw k.account)).find? (·.definition == k.definition)

def bucket (w : Controls.Window) (ms : UInt64) : Except Err UInt64 := do
  let day := ms.toNat / Maintenance.dayMs
  check (Uid.civilYear day ≤ 9999)
  let start ← match w with
    | .day => pure day
    | .week => do
      let offset := (day + 3) % 7
      check (offset ≤ day)
      pure (day - offset)
    | .month =>
      let ordinal := (day + 719468) * Maintenance.dayMs
      let stop := Maintenance.findStop (fun i => decide (ordinal < Maintenance.boundary i))
        17 0 ((10000-1970)*12)
      pure (Maintenance.boundary (stop-1) / Maintenance.dayMs - 719468)
  return (start * Maintenance.dayMs).toUInt64

def outbound (ms : UInt64) (q : Nat) (r : Option Controls.Record) :
    Except Err (Option Controls.Record) := do
  let some r := r | return none
  check (!r.blacklisted)
  let usages ← r.limits.filterMapM fun lim => do
    let some cap := lim.cap | return none
    let start ← bucket lim.window ms
    let prev := r.usages.find? (fun u => u.window == lim.window && u.start == start)
    let spent ← lookup (checkedAdd ((prev.map Controls.Usage.spent).getD 0) q) .arithmetic
    check (spent ≤ cap)
    return some (⟨lim.window,start,spent⟩ : Controls.Usage)
  return some {r with usages, updated := some ms}

def holding (s : Maintenance.State) (l : Ledger) (k : AssetKey) (next : Nat) : Except Err Unit := do
  let r ← activeRecord s l k
  check (Maintenance.creditFits s k next (r.bind Controls.Record.holding))

structure Bond where
  servicing : Bool
  frozen : Bool
  /-- Cashflows in index order. First component is Recording, second the Scheduled record date. -/
  flows : List (Bool × Option Nat)

def bondMovable (b : Option Bond) (now : Nat) : Bool := b.all fun r =>
  !r.flows.any Prod.fst && !r.frozen &&
    !(r.servicing && (r.flows.findSome? Prod.snd).any (· ≤ now))

structure Challenge where
  id : Nat × Nat × Nat
  settled : Bool
  definition : AssetDefId
  custody : AccountId
  amount : Nat
  deriving DecidableEq

structure Funding where
  reward : AssetKey
  treasury : AssetKey
  reservedXor : Nat
  pendingSbd : Nat

structure Custody where
  bonds : AssetDefId → Option Bond
  vaults : AccountId → Bool
  games : AccountId → Option Nat
  sessions : Nat → Option AssetDefId
  amx : Option AccountId
  escrows : List (AssetDefId × AccountId)
  vpn : List (AssetDefId × AccountId)
  sccpRoutes : List AccountId
  /-- Escrow addresses derived from the decoded FX registry using the canonical network hash. -/
  fxAccounts : Except Err (List AccountId)
  soraReserve : Except Err (Option (AssetDefId × AccountId))
  kagemushaIndex : AssetKey → Except Err (Option (Nat × Nat))
  kagemushaRegistrations : Nat × Nat → Except Err (Option AssetKey)
  stake : AssetKey → Option Nat
  funding : Except Err (Option Funding)
  challenges : List (Nat × Except Err Challenge)
  challengeKey : Nat × Nat × Nat → Nat
  /-- Re-read through the challenge record validator at the canonical key. -/
  challengeRows : Nat × Nat × Nat → Except Err (Option Challenge)

def nativeEscrow (c : Custody) (k : AssetKey) : Bool :=
  c.amx == some k.account || (c.games k.account).bind c.sessions == some k.definition ||
    c.escrows.contains (k.definition,k.account) || c.vpn.contains (k.definition,k.account)

def noNative (c : Custody) (k : AssetKey) : Except Err Unit := do
  check (!nativeEscrow c k)
  check (!c.vaults k.account)

def noFx (c : Custody) (k : AssetKey) : Except Err Unit := do
  check (!(← c.fxAccounts).contains k.account)

def noSora (c : Custody) (k : AssetKey) : Except Err Unit := do
  check ((← c.soraReserve) != some (k.definition,k.account))

def noKagemusha (c : Custody) (k : AssetKey) : Except Err Unit := do
  let some index ← c.kagemushaIndex k | return
  let actual ← lookup (← c.kagemushaRegistrations index)
  check (actual == k)
  throw .policy

def reserveFloor (c : Custody) (l : Ledger) (k : AssetKey) (after : Nat) : Except Err Unit := do
  let f ← c.funding
  let minor := (f.map fun f => if k == f.reward then f.reservedXor
    else if k == f.treasury then f.pendingSbd else 0).getD 0
  let fees ← if minor == 0 then pure 0 else do
    let s ← lookup (l.spec k.definition)
    let scale ← lookup s.scale .spec
    let quantity := minor * 10 ^ (maxScale - scale)
    check (representable quantity) .arithmetic
    pure quantity
  let total ← lookup (checkedAdd ((c.stake k).getD 0) fees) .arithmetic
  check (total ≤ after)

def moderation (c : Custody) (k : AssetKey) (after : Nat) : Except Err Unit := do
  let mut total := 0
  for (key,raw) in c.challenges do
    let r ← raw
    check (c.challengeKey r.id == key)
    let r' ← lookup (← c.challengeRows r.id)
    check (r == r')
    if !r.settled && r.definition == k.definition && r.custody == k.account then
      total ← lookup (checkedAdd total r.amount) .arithmetic
  check (total ≤ after)

def delta (s : Maintenance.State) (c : Custody) (l : Ledger) (src dst : AssetKey) (q : Nat) :
    Except Err Delta := do
  check (src.definition == dst.definition)
  if q != 0 then
    check ((← activeRecord s l src).all Controls.Record.outgoing)
    check ((← activeRecord s l dst).all Controls.Record.incoming)
  let sp ← lookup (l.spec src.definition)
  check (sp.admits q) .spec
  let original ← lookup (l.bal src)
  check (sp.admits original) .spec
  let debited ← lookup (checkedSub original q) .arithmetic
  check (l.account dst.account) .notFound
  let base := if src == dst then debited else l.amount dst
  check (sp.admits base) .spec
  let credited ← lookup (checkedAdd base q) .arithmetic
  check (sp.admits credited) .spec
  reserveFloor c l src (if src == dst then credited else debited)
  holding s l dst credited
  return ⟨original, debited, base, credited⟩

inductive Mintability where
  | infinitely | never | once | limited (tokensBeyondFirst : Nat)
  deriving DecidableEq

def consume : Mintability → Except Err Mintability
  | .infinitely => .ok .infinitely
  | .never => .error .policy
  | .once | .limited 0 => .ok .never
  | .limited (n+1) => .ok (.limited n)

def remaining : Mintability → Option Nat
  | .infinitely => none
  | .never => some 0
  | .once => some 1
  | .limited n => some (n+1)

theorem mintability_consumed {b b' : Mintability} {n : Nat}
    (h : consume b = .ok b') (hn : remaining b = some n) :
    ∃ m, remaining b' = some m ∧ n = m+1 := by
  cases b with
  | limited k => cases k <;> cases h <;> cases hn <;> exact ⟨_,rfl,rfl⟩
  | once => cases h; cases hn; exact ⟨0,rfl,rfl⟩
  | infinitely => cases hn
  | never => cases h

inductive Mode where | transparent | convertible | shielded deriving DecidableEq
structure Privacy where
  mode : Mode
  /-- Previous and new mode, effective height, optional conversion window. -/
  pending : Option (Mode × Mode × Nat × Option Nat)

def transparent (p : Privacy) (height : Nat) : Bool := Id.run do
  let some (prev,next,atHeight,window) := p.pending | return p.mode != .shielded
  let valid := prev == p.mode && atHeight != 0 &&
    ((prev == .convertible && next == .shielded && window.any (fun n => n > 0 && n ≤ atHeight)) ||
     (prev == .shielded && next == .convertible && window.isNone))
  if valid && atHeight ≤ height then return next != .shielded
  return p.mode != .shielded

end Iroha.Isi.Asset.Numeric
