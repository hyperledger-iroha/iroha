import Iroha.Isi.Asset.UidState

/-! UID transfer preflight with ordered virtual balances, retained custody and the fixed
Jerusalem DST rule. The only writes prepared by this check are per-UID calendar rows. -/

namespace Iroha.Isi.Asset.Uid

def hourMs : Nat := 3600000
def dayMs : Nat := 86400000

/-- Gregorian civil year for a nonnegative day count since 1970-01-01. Shift the
origin to March, then decompose each Gregorian cycle of 146097 days. -/
def civilYear (day : Nat) : Nat :=
  let z := day + 719468
  let d := z % 146097
  let y := (d - d / 1460 + d / 36524 - d / 146096) / 365
  let marchDay := d - (365 * y + y / 4 - y / 100)
  z / 146097 * 400 + y + (if (5 * marchDay + 2) / 153 ≥ 10 then 1 else 0)

/-- Unix-day number of the last Sunday at or before the given date. -/
def lastSunday (day : Nat) := day - (day + 4) % 7

def jerusalemOffset (ms : Nat) : Option Nat := do
  let y := civilYear (ms / dayMs)
  guard (2013 ≤ y && y ≤ 9999)
  let z := y - 1
  let jan := 365 * z + z / 4 - z / 100 + z / 400 - 719162
  let leap := (y % 4 == 0 && (y % 100 != 0 || y % 400 == 0)).toNat
  let march := lastSunday (jan + 89 + leap)
  let october := lastSunday (jan + 303 + leap)
  let start := (march - 2) * dayMs
  let stop := (october - 1) * dayMs + 23 * hourMs
  return if start ≤ ms ∧ ms < stop then 3 else 2

def dayStart (c : Calendar) (ms : Nat) : Option Nat := do
  guard (civilYear (ms / dayMs) ≤ 9999)
  match c with
  | .utc => return ms / dayMs * dayMs
  | .jerusalem =>
    let offset ← jerusalemOffset ms
    let localDay := (ms + offset * hourMs) / dayMs
    guard (civilYear localDay ≤ 9999)
    let winter := localDay * dayMs - 2 * hourMs
    if (← jerusalemOffset winter) = 2 then return winter
    return localDay * dayMs - 3 * hourMs

/-- These landmarks check the spring and autumn 2024 changes and the pre-2013 refusal. -/
example : dayStart .jerusalem 1711670400000 = some 1711663200000 := by decide
example : dayStart .jerusalem 1729983600000 = some 1729976400000 := by decide
example : dayStart .jerusalem 0 = none := by decide

structure Usage where
  definition : AssetDefId
  uid : Nat
  calendar : Calendar
  day : Nat
  spend : Nat
  outgoing : Nat
  deriving DecidableEq

abbrev UsageKey := AssetDefId × Nat × Nat

def Usage.key (u : Usage) : UsageKey := (u.definition, u.uid, u.day)

structure ActivityState where
  /-- Exact seller index joined with the escrow map. A dangling index member becomes none. -/
  indexedEscrows : AccountId → List (Option Escrow)
  usage : UsageKey → Cell Usage
  encode : Usage → Bool

inductive Activity where | payment | linkedFi | retainedCustody deriving DecidableEq

structure Movement where
  source : AssetKey
  destination : AssetKey
  amount : Nat
  activity : Activity

def beneficialPolicy (s : State) (k : AssetKey) : Except Err (Option Policy) := do
  if let some p ← memberPolicy s k.definition k.account then return some p
  let some e := s.escrows.find? (fun e => e.definition == k.definition &&
    e.custody == k.account && e.remaining != 0) | return none
  memberPolicy s k.definition e.seller

def fromOption (m : Option α) (e : Err) : Except Err α :=
  match m with
  | none => .error e
  | some a => .ok a

def holdings (s : ActivityState) (p : Policy) (amount : AssetKey → Nat) : Except Err Nat :=
  p.members.foldlM (fun acc a => do
    let sub ← fromOption (checkedAdd acc (amount ⟨a, p.definition, .global⟩)) .arithmetic
    (s.indexedEscrows a).foldlM (fun n row => do
      let e ← fromOption row .policy
      if e.definition == p.definition && e.remaining != 0 then
        fromOption (checkedAdd n (amount ⟨e.custody, p.definition, .global⟩)) .arithmetic
      else return n) sub) 0

def checkCredit (s : State) (t : ActivityState) (l : Ledger)
    (k : AssetKey) (candidate : Nat) : Except Err Unit := do
  activeBeneficial s k
  let some p ← beneficialPolicy s k | return
  ensure (k.scope == .global)
  let some limit := p.holding | return
  let total ← holdings t p (put l.amount k candidate)
  if total > limit then ensure (total ≤ (← holdings t p l.amount))

def usageFor (s : ActivityState) (p : Policy) (day : Nat) : Except Err Usage := do
  let v ← readRow (s.usage (p.definition, p.uid, day)) (fun v =>
    v.spend ≤ v.outgoing && v.definition == p.definition && v.uid == p.uid &&
    v.calendar == p.calendar && v.day == day)
  return v.getD ⟨p.definition, p.uid, p.calendar, day, 0, 0⟩

def charge (s : State) (t : ActivityState) (ms : Nat) (m : Movement) (rows : List Usage) :
    Except Err (List Usage) := do
  if m.activity == .retainedCustody then return rows
  let some p ← memberPolicy s m.source.definition m.source.account | return rows
  let day ← fromOption (dayStart p.calendar ms) .policy
  let k : UsageKey := (p.definition, p.uid, day)
  let old ← match rows.find? (fun u => u.key == k) with
    | some u => pure u
    | none => usageFor t p day
  let outgoing ← fromOption (checkedAdd old.outgoing m.amount) .arithmetic
  ensure (p.outgoing.all (fun cap => outgoing ≤ cap))
  let spend ← if m.activity == .payment then do
    let n ← fromOption (checkedAdd old.spend m.amount) .arithmetic
    ensure (p.spend.all (fun cap => n ≤ cap))
    pure n
  else pure old.spend
  return { old with outgoing, spend } :: rows.filter (fun r => r.key != k)

structure Scratch where
  balances : AssetKey → Nat
  rows : List Usage

def precheckLeg (s : State) (t : ActivityState) (ms : Nat) (scratch : Scratch) (m : Movement) :
    Except Err Scratch := do
  let src ← beneficialPolicy s m.source
  let dst ← beneficialPolicy s m.destination
  if src.isSome || dst.isSome then
    ensure (m.source.definition == m.destination.definition && m.source.scope == .global &&
      m.destination.scope == .global)
  let ceiling ← match dst with
    | some p => match p.holding with
      | some limit => do pure (some (p, max limit (← holdings t p scratch.balances)))
      | none => pure none
    | none => pure none
  let fromBalance ← fromOption (checkedSub (scratch.balances m.source) m.amount) .arithmetic
  let debited := put scratch.balances m.source fromBalance
  let toBalance ← fromOption (checkedAdd (debited m.destination) m.amount) .arithmetic
  let balances := put debited m.destination toBalance
  if let some (p, bound) := ceiling then ensure ((← holdings t p balances) ≤ bound)
  return ⟨balances, ← charge s t ms m scratch.rows⟩

def prepareMovements (s : State) (t : ActivityState) (l : Ledger) (ms : Nat)
    (msList : List Movement) : Except Err (List Usage) := do
  let scratch ← msList.foldlM (precheckLeg s t ms) ⟨l.amount, []⟩
  ensure (scratch.rows.all t.encode) .malformed
  return scratch.rows

def applyUsage (t : ActivityState) (rows : List Usage) : ActivityState :=
  {t with usage := fun k => match rows.find? (fun u => u.key == k) with
    | some u => .stored u
    | none => t.usage k}

theorem retained_uncharged {m : Movement} (h : m.activity = .retainedCustody)
    (s : State) (t : ActivityState) (ms : Nat) (rows : List Usage) :
    charge s t ms m rows = .ok rows := by simp [charge, h, pure, Except.pure]

end Iroha.Isi.Asset.Uid
