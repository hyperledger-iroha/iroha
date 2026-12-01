import Iroha.Isi.Custody.Repo
import Iroha.Isi.Custody.SettlementConsent
import Iroha.Isi.Custody.SettlementPair

/-!
# Repo preconditions and the exact plans handed to the asset owner

These programs end at creation of the bilateral capability. They describe neither batch application
nor its asset-policy side effects. The digest and capability encoding functions represent only
domain-separated hashing and Norito canonical encoding.
-/

namespace Iroha.Isi.Custody.Repo
open Settlement (BusinessId DecodeConsent selectSource Leg)

structure Encoding where
  decode : DecodeConsent
  initiationHash : Terms → Nat
  maturityHash : Terms → Nat
  encodeOpening : BusinessId → Nat → Nat → Option (List UInt8)
  encodeClosing : Id → UInt64 → Option (List UInt8)

structure Plan where
  cash : Leg
  collateral : Leg
  nextRow : Agreement
  binding : List UInt8

def accounts (t : Terms) (l : Ledger) : Prog State Unit := do
  require (l.account t.initiator) .notFound
  require (l.account t.counterparty) .notFound
  match t.custodian with
  | none => pure ()
  | some c => require (l.account c) .notFound

def Opening.prepare (enc : Encoding) (a : AccountId) (t : Terms) (timeMs : Nat) : Prog State Plan := do
  let w ← view
  require (a == t.initiator) .unauthorized
  require (t.initiator != t.counterparty) .policy
  require (t.custodian != some t.initiator && t.custodian != some t.counterparty) .policy
  require (t.cashDef != t.collateralDef) .policy
  require (t.principal != 0) .policy
  require (t.collateral != 0) .policy
  require (t.haircutBps ≤ 10000) .policy
  accounts t w.ledger
  expectNone (w.fam.agreements t.id) .policy
  let now ← expect (blockTime timeMs) .arithmetic
  require (now < t.maturity) .policy
  let cs ← expect (w.ledger.spec t.cashDef) .notFound
  require (cs.admits t.principal) .spec
  let ks ← expect (w.ledger.spec t.collateralDef) .notFound
  require (ks.admits t.collateral) .spec
  let id : BusinessId := ⟨t.initiator, t.id⟩
  let ih := enc.initiationHash t
  let mh := enc.maturityHash t
  let cash ← expect (selectSource enc.decode w.authz a id ih t.counterparty t.cashDef) .unauthorized
  let coll ← expect (selectSource enc.decode w.authz a id mh (holder t) t.collateralDef) .unauthorized
  let binding ← expect (enc.encodeOpening id ih mh) .malformed
  return {
    binding := binding
    cash := ⟨cash, { cash with account := t.initiator }, t.principal⟩
    collateral := ⟨{ coll with account := t.initiator }, coll, t.collateral⟩
    nextRow := { toTerms := t, cashSource := cash, collateralSource := coll, initiated := now,
                 lastMargin := now, settled := none } }

/-- Rounded divisions drop digits toward zero. Exact multiplication has to fit *before*
the subsequent quantization, even when the rounded answer alone would fit. -/
def exactProduct (a b : Nat) : Option Nat :=
  let n := a * b
  let u := 10 ^ maxScale
  if n % u = 0 && representable (n / u) then some (n / u) else none

def quantize (n scale : Nat) : Option Nat :=
  let unit := 10 ^ (maxScale - scale)
  let value := (n / unit) * unit
  if scale ≤ maxScale && representable value then some value else none

def interest (principal : Nat) (rate : UInt16) (elapsed : Nat) (spec : NumericSpec) : Option Nat := do
  if rate == 0 || elapsed == 0 || principal == 0 then return 0
  let elapsed18 := elapsed * 10^18 / (86400000 * 360)
  let rateTime ← exactProduct (rate.toNat * 10^24) (elapsed18 * 10^10)
  let factor ← quantize rateTime 18
  let raw ← exactProduct principal factor
  let at28 ← quantize raw 28
  let rounded ← quantize at28 (spec.scale.getD 28)
  if spec.admits rounded then some rounded else none

def expectedCash (g : Agreement) (effective : UInt64) (spec : NumericSpec) : Option Nat := do
  if effective < g.initiated then none else
    let i ← interest g.principal g.rateBps (effective.toNat - g.initiated.toNat) spec
    checkedAdd g.principal i

def Closing.prepare (enc : Encoding) (a : AccountId) (id timeMs : Nat) : Prog State Plan := do
  let w ← view
  let g ← expect (w.fam.agreements id) .policy
  require g.settled.isNone .policy
  checkLots g
  require (participant g a) .unauthorized
  accounts g.toTerms w.ledger
  let now ← expect (blockTime timeMs) .arithmetic
  if now < g.maturity then
    require g.earlyRepayment .policy
    require (a == g.initiator) .unauthorized
  let endTime := min now g.maturity
  let spec ← expect (w.ledger.spec g.cashDef) .notFound
  let payment ← expect (expectedCash g endTime spec) .arithmetic
  require (spec.admits payment) .spec
  let binding ← expect (enc.encodeClosing id endTime) .malformed
  return {
    binding := binding
    cash := ⟨{ g.cashSource with account := g.initiator }, g.cashSource, payment⟩
    collateral := ⟨g.collateralSource, { g.collateralSource with account := g.initiator }, g.collateral⟩
    nextRow := { g with settled := some endTime } }

theorem accounts_ok {t : Terms} {l : Ledger} {w w' : World State} {u : Unit} :
    (accounts t l).run w = .ok (u, w') ↔ l.account t.initiator = true ∧
      l.account t.counterparty = true ∧ t.custodian.all l.account = true ∧ w' = w := by
  cases h : t.custodian <;> isi_ok [accounts, h, Option.all] <;> simp

/-- Repo initiation selects one exact consent for each foreign debit and stores the buckets
against which the unwind must later be priced. -/
theorem Opening.consent (enc : Encoding) (a : AccountId) (t : Terms) (tm : Nat)
    {w w' : World State} {plan : Plan} (h : (Opening.prepare enc a t tm).run w = .ok (plan, w')) :
    a = t.initiator ∧ w' = w ∧ w.fam.agreements t.id = none ∧
      plan.nextRow.toTerms = t ∧ plan.nextRow.settled = none ∧
      selectSource enc.decode w.authz a ⟨t.initiator,t.id⟩ (enc.initiationHash t)
        t.counterparty t.cashDef = some plan.cash.source ∧
      selectSource enc.decode w.authz a ⟨t.initiator,t.id⟩ (enc.maturityHash t)
        (holder t) t.collateralDef = some plan.collateral.destination := by
  simp only [Opening.prepare, bind_ok_iff, view_ok_iff, require_ok_iff, accounts_ok,
    expectNone_ok_iff, expect_ok_iff, pure_ok_iff, exists_and_left,
    exists_eq_left, and_assoc,
    beq_iff_eq] at h
  grind

theorem Closing.accepted_time {enc : Encoding} {a : AccountId} {id tm : Nat}
    {w w' : World State} {p : Plan} (h : (Closing.prepare enc a id tm).run w = .ok (p, w')) :
    ∃ g now, w.fam.agreements id = some g ∧ g.settled.isNone ∧ participant g a ∧
      blockTime tm = some now ∧ (now < g.maturity → g.earlyRepayment ∧ a = g.initiator) ∧
      p.nextRow = { g with settled := some (min now g.maturity) } ∧
      p.cash.destination = g.cashSource ∧ p.collateral.source = g.collateralSource ∧ w' = w := by
  simp only [Closing.prepare, bind_ok_iff, view_ok_iff, require_ok_iff, accounts_ok,
    checkLots_ok, expect_ok_iff, pure_ok_iff, ite_ok_iff, exists_and_left,
    exists_eq_left, and_assoc, true_and,
    beq_iff_eq] at h
  grind

end Iroha.Isi.Custody.Repo
