import Iroha.Isi.Finance.BondState

/-! # Validation of registered terms, including exact coupon periods and end-of-month clamping -/
namespace Iroha.Isi.Finance.Bond

def daysFromCivil (year month day : Int) : Int :=
  let y := if month ≤ 2 then year-1 else year
  let era := y / 400
  let yoe := y % 400
  let mp := if month > 2 then month-3 else month+9
  let doy := (153*mp+2)/5 + day-1
  era*146097 + yoe*365 + yoe/4 - yoe/100 + doy - 719468

def civilFromDays (days : Int) : Int × Int × Int :=
  let z := days + 719468
  let era := z / 146097
  let doe := z % 146097
  let yoe := (doe - doe/1460 + doe/36524 - doe/146096)/365
  let y := yoe + era*400
  let doy := doe - (365*yoe + yoe/4 - yoe/100)
  let mp := (5*doy+2)/153
  let d := doy - (153*mp+2)/5+1
  let m := if mp < 10 then mp+3 else mp-9
  (if m ≤ 2 then y+1 else y, m, d)

def monthsBefore (ms months : Nat) : Option Nat := do
  let (y,m,d) := civilFromDays (Int.ofNat (ms / 86400000))
  let total := y*12 + m-1 - months
  let year := total / 12
  let month := total % 12 + 1
  let next := if month = 12 then daysFromCivil (year+1) 1 1 else daysFromCivil year (month+1) 1
  let days := daysFromCivil year month (min d (next - daysFromCivil year month 1))
  let ts := days.toNat * 86400000 + ms % 86400000
  if days < 0 || ts > maxU64 then none else some ts

/-- Starting at maturity, allow at most 399 dates above the issue date. The 400th
positive iteration in Rust fails before examining a further date. -/
def periods (step issue maturity : Nat) : Nat → Nat → List Nat → Option (List Nat)
  | 0, _, _ => none
  | fuel+1, count, dates => do
    let date ← monthsBefore maturity (step*count)
    if date ≤ issue then if date = issue then some dates else none
    else periods step issue maturity fuel (count+1) (date::dates)

def label (s : String) (maxBytes : Nat) : Bool :=
  !s.isEmpty && s.utf8ByteSize ≤ maxBytes && s.toList.all (fun c => 33 ≤ c.toNat && c.toNat ≤ 126)

def Terms.valid (t : Terms) : Bool := (show Option Unit from do
  let ids := t.identifiers
  guard (ids.isin.all (label · 12) && ids.cfi.all (label · 6) && ids.lei.all (label · 20) &&
    label ids.taxonomyVersion 32)
  guard (t.denomination != 0 && t.redemptionBps != 0)
  guard ([0,1,2,4,12].contains t.frequency && (t.frequency == 0) == (t.couponBps == 0))
  guard (t.issue < t.maturity && t.grace ≤ 366*86400000)
  if let some call := t.call then
    guard (call.priceBps != 0 && t.issue < call.firstDate && call.firstDate < t.maturity)
    let _ ← decimalRatio t.denomination call.priceBps 10000
  let count := t.schedule.length
  guard (0 < count && count ≤ 400)
  let dates ← if t.frequency == 0 then some [] else periods (12/t.frequency) t.issue t.maturity 400 0 []
  let coupon ← if t.frequency == 0 then pure none else
    some <$> decimalRatio t.denomination t.couponBps (10000*t.frequency)
  let redemption ← decimalRatio t.denomination t.redemptionBps 10000
  let mut n := 0
  let mut previous := 0
  for (f,i) in t.schedule.zipIdx do
    guard (f.index == i && f.recordDate ≤ f.paymentDate && t.issue ≤ f.recordDate &&
      f.paymentDate ≤ t.maturity)
    match f.kind with
    | .redemption => guard (i+1 == count && f.paymentDate == t.maturity && f.rate == redemption)
    | .coupon =>
      guard (i+1 != count && coupon == some f.rate && dates[n]? == some f.paymentDate)
      n := n+1
    guard (previous ≤ f.recordDate)
    previous := f.recordDate
  guard (n == dates.length)).isSome

end Iroha.Isi.Finance.Bond
