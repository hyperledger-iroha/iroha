import Iroha.Isi.Custody.SettlementFxPolicy

/-! The settlement quote must use the latest retained event and remain exact in the destination
specification. Native rate construction is partial; the model exposes that outcome separately
from ordinary rejection. -/
namespace Iroha.Isi.Custody.Settlement.Fx

structure Observation where
  mantissa : Int
  scale : UInt32

structure Evidence where
  feed : Nat
  version : UInt64
  slot : Nat
  requestHash : Nat
  eventHash : Nat
  deriving DecidableEq

structure Event where
  feed : Nat
  version : UInt64
  slot : Nat
  requestHash : Nat
  /-- Only Success contains an oracle value. The other event data is included in its hash. -/
  success : Option Observation
  payload : Nat

structure Oracle where
  history : Nat → List (Event × UInt64)
  hash : Event → Nat

def observe (state : State) (oracle : Oracle) (now : UInt64) (p : Policy) (e : Evidence) :
    Option (Observation × UInt64) := do
  let f ← state.feeds p.feedId
  guard (e.feed == p.feedId && e.version == f.2)
  let (event, atMs) ← (oracle.history p.feedId).getLast?
  guard (event.feed == e.feed && event.version == e.version && event.slot == e.slot &&
    event.requestHash == e.requestHash && oracle.hash event == e.eventHash)
  guard (atMs ≤ now)
  guard (now.toNat - atMs.toNat ≤ p.maxOracleAge.toNat)
  let rate ← event.success
  guard (rate.mantissa > 0)
  return (rate,atMs)

inductive Quote where
  | rejected
  | constructorFailure
  | exact (amount : Nat)
  deriving DecidableEq

/-- `Numeric::try_new` succeeds for a positive i128 mantissa when removing the available
trailing decimal zeroes lowers the scale into the canonical range. The i128 width already fits
the 512-bit numeric domain. -/
def canonicalRate (r : Observation) : Bool :=
  r.mantissa.toNat % 10^(r.scale.toNat - maxScale) == 0

def quote (source : Nat) (spec : NumericSpec) (r : Observation) : Quote :=
  if r.mantissa ≤ 0 then .rejected else
  if !canonicalRate r then .constructorFailure else
  let num := source * r.mantissa.toNat
  let denom := 10 ^ r.scale.toNat
  let dst := num / denom
  if num % denom = 0 && representable dst && spec.admits dst && dst != 0 then .exact dst else .rejected

theorem quote_exact {src spec r dst} (h : quote src spec r = .exact dst) :
    dst * 10 ^ r.scale.toNat = src * r.mantissa.toNat ∧ 0 < dst ∧ spec.admits dst := by
  unfold quote at h
  split at h <;> try contradiction
  split at h <;> try contradiction
  dsimp only at h
  split at h <;> try contradiction
  rename_i hc
  cases h
  simp only [Bool.and_eq_true, decide_eq_true_eq, bne_iff_ne] at hc
  exact ⟨Nat.div_mul_cancel (Nat.dvd_of_mod_eq_zero hc.1.1.1), Nat.pos_of_ne_zero hc.2, hc.1.2⟩

/-- Symbolic distinction between a refused price and a partial constructor. Oracle aggregation
requires scale agreement while `canonicalRate` additionally constrains its representability. -/
theorem constructorFailure_of_unrepresentable {r : Observation} (pos : 0 < r.mantissa)
    (bad : canonicalRate r = false) (src : Nat) (spec : NumericSpec) :
    quote src spec r = .constructorFailure := by
  simp [quote, Int.not_le_of_gt pos, bad]

/-- Within the quote model, a retained positive observation can fail the partial constructor
without returning either of the two ordinary deterministic quote results. -/
theorem ordinary_outcome_counterexample {r : Observation} (pos : 0 < r.mantissa)
    (bad : canonicalRate r = false) (src : Nat) (spec : NumericSpec) :
    ¬ (quote src spec r = .rejected ∨ ∃ dst, quote src spec r = .exact dst) := by
  rw [constructorFailure_of_unrepresentable pos bad]
  simp

def windowBase (p : Policy) (now : UInt64) : UInt64 :=
  (now.toNat - now.toNat % p.windowMs.toNat).toUInt64

def previousUsage (registry : Registry) (p : Policy) (now : UInt64) : Usage :=
  let start := windowBase p now
  ((registry.usage p.policyId).filter (fun u => u.windowStart == start)).getD ⟨start,0,0,0⟩

def usage (r : Registry) (p : Policy) (now : UInt64) (src dst : Nat) : Option Usage :=
  let u := previousUsage r p now
  if src ≤ p.maxSource ∧ dst ≤ p.maxDestination then
    if u.settlements.toNat + 1 < 2^64 then
      match checkedAdd u.sourceAmount src, checkedAdd u.destinationAmount dst with
      | some source, some destination =>
        if u.settlements + 1 ≤ p.maxCount ∧ source ≤ p.maxWindowSource ∧ destination ≤ p.maxWindowDestination then
          some {u with settlements := u.settlements + 1,sourceAmount := source,destinationAmount := destination}
        else none
      | _,_ => none
    else none
  else none

theorem usage_bounded {r p tm src dst next} (h : usage r p tm src dst = some next) :
    next.settlements ≤ p.maxCount ∧ next.sourceAmount ≤ p.maxWindowSource ∧
      next.destinationAmount ≤ p.maxWindowDestination ∧
      next.sourceAmount = (previousUsage r p tm).sourceAmount + src ∧
      next.destinationAmount = (previousUsage r p tm).destinationAmount + dst := by
  unfold usage at h
  dsimp only at h
  split at h <;> try contradiction
  split at h <;> try contradiction
  split at h <;> try contradiction
  rename_i source dstAmount hs hd
  split at h <;> try contradiction
  rename_i limits
  cases h
  exact ⟨limits.1,limits.2.1,limits.2.2,(checkedAdd_eq_some.mp hs).2,(checkedAdd_eq_some.mp hd).2⟩

end Iroha.Isi.Custody.Settlement.Fx
