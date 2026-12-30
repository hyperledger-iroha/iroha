import Iroha.Isi.Asset.Checked

/-! Honiara month boundaries, the weighted-balance integral, cap on catch-up work, pro-rated
maintenance, and permanent waiver of unpaid maintenance. Amounts in this module are SBD cents. -/
namespace Iroha.Isi.Asset.Maintenance

def dayMs : Nat := 86400000
def offsetMs : Nat := 39600000

/-- March-based ordinal; subtract the Unix epoch after scaling to milliseconds. -/
def monthOrdinal (year month : Nat) :=
  let y := if month ≤ 2 then year - 1 else year
  let era := y / 400
  let yoe := y % 400
  let mp := if month ≤ 2 then month + 9 else month - 3
  era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + (153 * mp + 2) / 5

/-- First day of the indexed Gregorian month, counted from January 1970, in ordinal ms. -/
def boundary (i : Nat) := monthOrdinal (1970 + i / 12) (1 + i % 12) * dayMs

/-- Binary search of the remaining valid year range for the first boundary after the instant.
The interval initially spans fewer than 2^17 months. -/
def findStop (later : Nat → Bool) : Nat → Nat → Nat → Nat
  | 0, _, hi => hi
  | fuel+1, lo, hi =>
    if hi ≤ lo + 1 then hi else
      let m := (lo + hi) / 2
      if later m then findStop later fuel lo m else findStop later fuel m hi

theorem findStop_later (test : Nat → Bool) (fuel lo hi) (h : test hi = true) :
    test (findStop test fuel lo hi) = true := by
  induction fuel generalizing lo hi with
  | zero => exact h
  | succ n ih =>
    rw [findStop]
    split
    · exact h
    · dsimp only
      split
      · exact ih _ _ (by assumption)
      · exact ih _ _ h

def epoch := 719468 * dayMs + offsetMs

/-- Select the interval around `t` and convert its endpoints to unsigned epoch milliseconds. -/
def selectBounds (base t limit : Nat) (points : Nat → Nat) : Except Err (Nat × Nat) :=
  let later := fun i => decide (base + t < points i)
  if later limit then
    let hi := findStop later 17 0 limit
    if base ≤ points (hi-1) then .ok (points (hi-1)-base,points hi-base)
    else .error .arithmetic
  else .error .arithmetic

theorem selectBounds_later (base t limit lo hi : Nat) (points : Nat → Nat)
    (h : selectBounds base t limit points = .ok (lo,hi)) : t < hi := by
  unfold selectBounds at h
  dsimp only at h
  split at h
  · rename_i hl
    split at h
    · cases h
      have proved := findStop_later (fun i => decide (base + t < points i)) 17 0 limit hl
      exact Nat.lt_sub_iff_add_lt'.2 (of_decide_eq_true proved)
    · cases h
  · cases h

/-- Honiara has a fixed +11 hour offset. The final representable end boundary is
December 1 of year 9999. -/
def bounds (t : Nat) := selectBounds epoch t ((9999 - 1970) * 12 + 11) boundary

theorem bounds_exclusive (t lo hi : Nat) (h : bounds t = .ok (lo,hi)) : t < hi :=
  selectBounds_later _ _ _ _ _ _ h

structure Policy where
  effective : Nat
  revision : Nat
  definition : AssetDefId
  treasury : AccountId
  included : Nat
  overage : Nat
  tiers : List (Nat × Nat)
  policyHash : Nat

def validSchedule (p : Policy) : Bool :=
  p.included > 0 && p.overage > 0 && p.tiers.length ≤ 32 &&
  (p.tiers.head?.map Prod.fst == some 0) && p.tiers.all (fun t => t.2 > 0) &&
  (p.tiers.zip p.tiers.tail).all (fun (a,b) => a.1 < b.1 && a.2 ≤ b.2)

structure Receipt where
  start : Nat
  effective : Nat
  revision : Nat
  scheduled : Nat
  collected : Nat
  waived : Nat
  deriving Repr, BEq

structure Wallet where
  account : AccountId
  start : Nat
  stop : Nat
  activeFrom : Nat
  last : Nat
  weighted : Nat
  active : Nat
  balance : Nat
  payments : Nat
  enrolled : Nat
  closed : Option Nat
  lastMaintenance : Option Receipt

def price (w : Wallet) (p : Policy) : Except Err Nat := do
  check (validSchedule p)
  let rate ← if w.active == 0 then pure 0 else do
    let t ← lookup (p.tiers.reverse.find? (fun t => t.1 * w.active ≤ w.weighted)) .policy
    pure t.2
  check (w.start < w.stop) .arithmetic
  let duration := w.stop - w.start
  let scheduled := (rate * w.active + duration - 1) / duration
  check (scheduled < 2^64) .arithmetic
  return scheduled

def assess (w : Wallet) (atTime : Nat) (p : Policy) (available : Bool) : Except Err Receipt := do
  let scheduled ← price w p
  let collected := if available then min scheduled w.balance else 0
  return ⟨w.start,atTime,p.revision,scheduled,collected,scheduled - collected⟩

/-- Look ahead at most twelve monthly boundaries before doing any arithmetic on the wallet. -/
def catchUp : Nat → Nat → Nat → Except Err Unit
  | 0, now, stop => check (now < stop)
  | fuel+1, now, stop => do
    if now < stop then return
    let (_,next) ← bounds stop
    catchUp fuel now next

def integrate (w : Wallet) (to : Nat) : Except Err Wallet := do
  check (w.last ≤ to) .arithmetic
  let elapsed := to - w.last
  if w.closed.isSome then return {w with last := to}
  let weighted := w.weighted + w.balance * elapsed
  let active := w.active + elapsed
  check (weighted < 2^128) .arithmetic
  check (active < 2^64) .arithmetic
  return {w with last := to, weighted, active}

def monthCharge (policies : List Policy) (w : Wallet) (to : Nat) (available : Bool) :
    Except Err (Wallet × List Receipt) := do
  if w.active == 0 then pure (w,[]) else do
      let p ← lookup (policies.reverse.find? (fun p => p.effective ≤ w.activeFrom)) .policy
      let r ← assess w to p available
      pure ({w with balance := w.balance - r.collected, lastMaintenance := some r},[r])

structure MonthStep where
  wallet : Wallet
  receipts : List Receipt
  done : Bool

def rollover (w : Wallet) (start stop : Nat) : Wallet :=
  {w with start,stop,activeFrom := start,weighted := 0,active := 0,payments := 0}

def finishMonthUsing (calendar : Nat → Except Err (Nat × Nat)) (now to : Nat) (w : Wallet) (rs : List Receipt) : Except Err MonthStep := do
  let (start,stop) ← calendar to
  let next := rollover w start stop
  if w.closed.isSome then
    let (start,stop) ← calendar now
    pure ⟨{next with start,stop,activeFrom := start,last := now},rs,true⟩
  else pure ⟨next,rs,now == to⟩

abbrev finishMonth := finishMonthUsing bounds

def stepMonth (ps : List Policy) (now : Nat) (av : Bool) (w : Wallet) : Except Err MonthStep := do
  let to := min now w.stop
  let i ← integrate w to
  if to < i.stop then pure ⟨i,[],true⟩ else do
    let (m,rs) ← monthCharge ps i to av
    finishMonth now to m rs

def projectLoop (policies : List Policy) (now : Nat) (available : Bool) :
    Nat → Wallet → Except Err (Wallet × List Receipt)
  | 0, _ => .error .policy
  | fuel+1, w => do
    let step ← stepMonth policies now available w
    if step.done then pure (step.wallet,step.receipts) else do
      let (v,rs) ← projectLoop policies now available fuel step.wallet
      pure (v,step.receipts ++ rs)

def project (policies : List Policy) (w : Wallet) (now : Nat) (available : Bool) :
    Except Err (Wallet × List Receipt) := do
  check (w.last ≤ now)
  if w.closed.isNone then catchUp 12 now w.stop
  projectLoop policies now available 13 w

/-- Inactive closed accounts can advance their accrual cursor without adding any balance-time. -/
theorem integrate_closed (w : Wallet) (t : Nat) (hc : w.closed.isSome) (h : w.last ≤ t) :
    integrate w t = .ok {w with last := t} := by simp [integrate,check,h,hc]; rfl

/-- Liquid funds cap collection. The unrecovered part of the scheduled amount is waived. -/
theorem assess_accounting (w : Wallet) (time : Nat) (p : Policy) (available : Bool) (r : Receipt)
    (h : assess w time p available = .ok r) :
    r.collected ≤ w.balance ∧ r.collected + r.waived = r.scheduled ∧
      (available = false → r.collected = 0) := by
  cases hp : price w p with
  | error e => simp [assess, hp, Bind.bind, Except.bind] at h
  | ok price =>
    simp [assess, hp, Bind.bind, Except.bind, Pure.pure, Except.pure] at h
    subst r
    cases available <;> simp <;> omega

end Iroha.Isi.Asset.Maintenance
