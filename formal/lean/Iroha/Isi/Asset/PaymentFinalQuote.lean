import Iroha.Isi.Asset.NumericState

/-! Transaction-finalization quote over the ordered observed payment legs. The approved registry
is validated before selection by finalized enactment height and calendar time. Optional canonical
hash results model the typed account-state, payment intent and native receipt encodings. -/
namespace Iroha.Isi.Asset.PaymentFinal
abbrev Policy := Iroha.Isi.Registry.Metadata.Retail.Policy
abbrev Payments := List (AccountId × Nat)

structure Assessment where
  account : AccountId
  enrolled : Bool
  period : Nat
  revision : Nat
  used : Nat
  qualifying : Nat
  fee : Nat
  commitment : Nat
  intent : Nat
  expires : Nat
  deriving DecidableEq

structure Context where
  assessment : Option Assessment
  markerPending : Bool
  sourceTransaction : Option Nat
  commitment : AccountId → Nat → Nat → Nat → Bool → Option Nat
  intent : AccountId → AssetDefId → Payments → Option Nat
  receiptId : AccountId → Nat → Nat → Option Nat

/-- The signed transaction or authenticated deferred marker supplies the assessment.
The native binding uses the same block clock as finalization. -/
def bindSigned (c : Context) (now : Nat) (a : Assessment) : Except Err Context := do
  check (now < a.expires && a.expires ≤ min (2^64-1) (now+60000))
  check c.assessment.isNone .alreadyExists
  return {c with assessment := some a}

theorem bind_live {c now a c'} (h : bindSigned c now a = .ok c') :
    now < a.expires ∧ a.expires ≤ now+60000 ∧ c.assessment = none ∧ c'.assessment = some a := by
  simp only [bindSigned,check,Bind.bind,Except.bind,Pure.pure,Except.pure] at h
  repeat first | split at h | contradiction
  all_goals simp_all <;> grind

def projectedPolicy (p : Policy) : Maintenance.Policy :=
  ⟨p.effective.toNat,p.version.toNat,p.asset,p.treasury,p.included.toNat,p.overage.toNat,
    p.tiers.map (fun (x,y) => (x.toNat,y.toNat)),p.digest⟩

def status (w : Numeric.W) (a : AccountId) : Except Err (Option Maintenance.Wallet) := do
  let m := w.fam.maintenance
  let some recd ← m.wallets a | return none
  let reg ← lookup (← w.fam.payment.registry) .policy
  let head ← lookup reg.prices.getLast? .policy
  let k := m.amx.paymentAsset a head.asset
  let isReserve ← Maintenance.reserved k (m.reserve k)
  let available := !isReserve && recd.balance != 0 && w.ledger.account a &&
    (Controls.decodeStore (m.controls.raw a)).toOption.any (fun store =>
      let row := Controls.current store k.definition
      row.outgoing && !row.blacklisted)
  let (after,_) ← Maintenance.project (reg.prices.map projectedPolicy) recd m.now available
  return some after

def cents (n : Nat) : Except Err Nat := do
  check (n % Maintenance.minorUnit == 0 && n / Maintenance.minorUnit < 2^64) .arithmetic
  return n / Maintenance.minorUnit

def quote (c : Context) (w : Numeric.W) (a : AccountId) (d : AssetDefId) (legs : Payments) :
    Except Err Assessment := do
  let m := w.fam.maintenance
  check (w.ledger.account a) .notFound
  let p ← lookup (← w.fam.payment.activePolicy) .policy
  check (p.asset == d)
  check (!legs.isEmpty && legs.length ≤ 1000 && legs.all (fun e => e.2 != 0))
  let account ← status w a
  let (start,stop) ← Maintenance.bounds m.now
  check (!m.amx.pendingPayment a start)
  let used := (account.map (·.payments)).getD 0
  let qualifying := (legs.filter (fun (dst,_) => dst != a)).length
  let rate ← if account.isSome then pure 0 else cents p.fee
  let fee ← Payment.fee account.isSome used p.included.toNat p.overage.toNat rate a (legs.map Prod.fst)
  let hash ← lookup p.computedDigest .malformed
  let commitment ← lookup (c.commitment ((account.map (·.account)).getD a)
    ((account.map (·.start)).getD start) used hash account.isSome) .malformed
  let intent ← lookup (c.intent a d legs) .malformed
  check (m.now + 60000 < 2^64) .arithmetic
  return ⟨a,account.isSome,start,p.version.toNat,used,qualifying,fee,commitment,intent,min (m.now+60000) stop⟩

/-- Expiration is checked when the signed assessment is bound. The final comparison checks
the other nine fields, including the ordered payment-intent hash. -/
def matchesQuote (signed current : Assessment) : Bool :=
  {signed with expires := current.expires} == current

structure Charge where
  source : AssetKey
  policy : Policy
  assessment : Assessment
  tx : Nat
  id : Nat

def assess (c : Context) (w : Numeric.W) : Except Err (Option Charge) := do
  check (!c.markerPending)
  check w.fam.payment.exemptions.isEmpty
  let observed := w.fam.payment.observed
  let some (source,_) := observed.head? | return none
  let signed ← lookup c.assessment .policy
  check (observed.all (fun (s,_) => s == source))
  let expected ← quote c w source.account source.definition (observed.map Prod.snd)
  check (matchesQuote signed expected)
  let policy ← lookup (← w.fam.payment.activePolicy) .policy
  let tx ← lookup c.sourceTransaction .policy
  let id ← lookup (c.receiptId source.account signed.period tx) .malformed
  return some ⟨source,policy,signed,tx,id⟩

theorem observed_required {c w x} (ok : assess c w = .ok (some x)) :
    c.markerPending = false ∧ w.fam.payment.exemptions = [] ∧
    w.fam.payment.observed ≠ [] ∧ c.assessment = some x.assessment := by
  unfold assess at ok
  simp only [Bind.bind,Except.bind] at ok
  repeat first | split at ok | contradiction
  all_goals simp_all [check,lookup,Option.elim,Pure.pure,Except.pure] <;> grind

end Iroha.Isi.Asset.PaymentFinal
