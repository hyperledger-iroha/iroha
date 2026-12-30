import Iroha.Isi.SorafsPin.PinOrders

/-!
# Capacity declarations, fee ledgers and provider credit: tables and pure accounting

The pin registry state is read by declaration admission, so it is embedded. `reserve` is the reserve
family's owner-funded provider account. Metadata strings are the decoded values they carry.
-/

namespace Iroha.Isi.SorafsPin.Capacity
open Pricing

structure Decl where
  payload : Nat
  registered : Nat
  /-- Retained `sorafs.owner_account_id`. -/
  ownerMeta : AccountId
  deriving DecidableEq

structure FeeLedger where
  declared : Nat := 0
  utilised : Nat := 0
  storageFee : Nat := 0
  egressFee : Nat := 0
  accrued : Nat := 0
  expected : Nat := 0
  lastStart : Nat := 0
  lastEnd : Nat := 0
  nonce : Nat := 0
  updated : Nat := 0
  penalty : Nat := 0
  penaltyEvents : Nat := 0
  deriving DecidableEq

structure Credit where
  /-- The embedded provider identity matches the key. -/
  keyOk : Bool
  available : Nat
  bonded : Nat
  required : Nat
  expected : Nat
  onboarded : Nat
  lastSettlement : Nat
  lowSince : Option Nat
  slashed : Nat
  strikes : Nat
  lastPenalty : Option Nat
  deriving DecidableEq

structure Reserve where
  owner : AccountId
  capacity : Nat
  balance : Nat
  debt : Nat

/-- `governance.sorafs_telemetry` and `governance.sorafs_penalty`. -/
structure Config where
  requireSubmitter : Bool
  submitters : List AccountId
  perProvider : Nat → Option (List AccountId)
  requireNonce : Bool
  maxGap : Nat
  rejectZero : Bool
  utilFloor : Nat
  uptimeFloor : Nat
  porFloor : Nat
  strikeThreshold : Nat
  bondBps : Nat
  cooldownWindows : Nat
  maxPdp : Nat
  maxPotr : Nat

structure State where
  /-- Pins, orders, owners and the capacity rows read by placement. -/
  pin : Pin.State
  cfg : Config
  /-- The signer on the same provider-ingest row projected by `pin.completion`.
  The independent meter check reads it even if that row is currently invalid. -/
  completionSigner : Nat → Option AccountId
  decls : Nat → Option Decl
  ledgers : Nat → Option FeeLedger
  credit : Nat → Option Credit
  reservePolicy : Bool
  reserve : Nat → Option Reserve
  /-- Spendable native custody balance and the sum of provider partitions. -/
  custodySpendable : Nat
  custodyReserved : Nat

def State.ledger (s : State) (p : Nat) : FeeLedger := (s.ledgers p).getD {}

structure Report where
  provider : Nat
  nonce : Nat
  declared : Nat
  effective : Nat
  utilised : Nat
  windowStart : Nat
  windowEnd : Nat
  uptimeBps : Nat
  porBps : Nat
  egressBytes : Nat
  pdpChallenges : Nat
  pdpFailures : Nat
  potrWindows : Nat
  potrBreaches : Nat

/-- The three fees of one window: storage, egress, expected settlement. -/
structure Fees where
  storage : Nat
  egress : Nat
  expected : Nat

def fees (p : Schedule) (c : Cls) (r : Report) : Option Fees := do
  let raw ← p.storageCharge c r.utilised (r.windowEnd - r.windowStart)
  let storage ← ratioNearest raw (min r.uptimeBps 10000 * min r.porBps 10000) 100000000
  let egress ← p.egressCharge c r.egressBytes
  let exp ← p.storageCharge c r.utilised p.windowSecs
  let expected ← canonical (exp + egress)
  return ⟨storage, egress, expected⟩

/-- `CapacityFeeLedgerEntry::accrue`. -/
def FeeLedger.accrue (l : FeeLedger) (r : Report) (f : Fees) : Option FeeLedger :=
  if r.windowStart < r.windowEnd ∧ (r.nonce = 0 ∨ r.nonce ≠ l.nonce) ∧
    (l.lastEnd = 0 ∨ (l.lastEnd < r.windowEnd ∧ l.lastEnd ≤ r.windowStart)) ∧
    representable (l.storageFee + l.egressFee) = true ∧ l.storageFee + l.egressFee = l.accrued ∧
    l.declared + r.declared ≤ u128Max ∧ l.utilised + r.utilised ≤ u128Max ∧
    l.utilised + r.utilised ≤ l.declared + r.declared ∧
    representable (l.storageFee + f.storage) = true ∧ representable (l.egressFee + f.egress) = true ∧
    representable (f.storage + f.egress) = true ∧
    representable (l.accrued + (f.storage + f.egress)) = true then
    some { l with
      declared := l.declared + r.declared, utilised := l.utilised + r.utilised,
      storageFee := l.storageFee + f.storage, egressFee := l.egressFee + f.egress,
      accrued := l.accrued + (f.storage + f.egress), expected := f.expected,
      lastStart := r.windowStart, lastEnd := r.windowEnd, nonce := r.nonce, updated := r.windowEnd }
  else none

/-- `CapacityFeeLedgerEntry::apply_penalty`. -/
def FeeLedger.punish (l : FeeLedger) (q epoch : Nat) : Option FeeLedger :=
  if q = 0 then some l else
  if l.updated ≤ epoch ∧ representable (l.penalty + q) = true ∧ l.penaltyEvents + 1 ≤ u64Max then
    some { l with penalty := l.penalty + q, penaltyEvents := l.penaltyEvents + 1, updated := epoch }
  else none

/-- `ProviderCreditRecord::apply_charge`. -/
def Credit.charge (c : Credit) (q epoch : Nat) : Option Credit :=
  if c.lastSettlement < epoch ∧ q ≤ c.available ∧ representable (c.available - q) = true then
    some { c with available := c.available - q, lastSettlement := epoch }
  else none

/-- `track_low_balance`. -/
def Credit.track (c : Credit) (threshold epoch : Nat) : Credit :=
  { c with lowSince := if c.available ≤ threshold then
      (match c.lowSince with | none => some epoch | some e => some e) else none }

/-- `ProviderCreditRecord::apply_penalty` for a nonzero amount. -/
def Credit.punish (c : Credit) (q epoch : Nat) : Option Credit :=
  if c.lastPenalty.all (fun e => decide (e < epoch)) = true ∧ q ≤ c.bonded ∧
      representable (c.bonded - q) = true ∧ representable (c.slashed + q) = true then
    some { c with bonded := c.bonded - q, slashed := c.slashed + q, lastPenalty := some epoch,
                  strikes := 0 }
  else none

/-- `checked_mul_div_round_u128(utilised, 10_000, declared)`. -/
def utilisationBps (r : Report) : Nat :=
  if r.declared = 0 then 10000 else
  let n := r.utilised * 10000
  n / r.declared + (if r.declared - r.declared / 2 ≤ n % r.declared then 1 else 0)

def Config.proofFailure (g : Config) (r : Report) : Bool :=
  decide (g.maxPdp < r.pdpFailures) || decide (g.maxPotr < r.potrBreaches)

def Config.underDelivered (g : Config) (r : Report) : Bool :=
  decide (utilisationBps r < min g.utilFloor 10000) ||
  decide (r.uptimeBps < min g.uptimeFloor 10000) || decide (r.porBps < min g.porFloor 10000)

/-- Strike update. -/
def strike (g : Config) (r : Report) (c : Credit) : Option Credit :=
  if g.proofFailure r then some { c with strikes := g.strikeThreshold }
  else if g.underDelivered r then
    (if c.strikes + 1 ≤ u32Max then some { c with strikes := c.strikes + 1 } else none)
  else some { c with strikes := 0 }

def cooldownSecs (g : Config) (p : Schedule) : Nat :=
  if p.windowSecs * g.cooldownWindows ≤ u64Max then p.windowSecs * g.cooldownWindows else u64Max

/-- Whether the last penalty is still cooling down; `none` when it lies in the future. -/
def cooling (g : Config) (p : Schedule) (r : Report) (c : Credit) : Option Bool :=
  match c.lastPenalty with
  | none => some false
  | some e => if e ≤ r.windowEnd then
      some (decide (0 < cooldownSecs g p) && decide (r.windowEnd - e < cooldownSecs g p)) else none

/-- Strikes, cooldown and slashing of one window. -/
def penalize (g : Config) (p : Schedule) (r : Report) (c : Credit) (l : FeeLedger) :
    Option (Credit × FeeLedger) :=
  if g.bondBps = 0 ∨ g.strikeThreshold = 0 then some (c, l) else do
    let c' ← strike g r c
    let within ← cooling g p r c'
    if g.strikeThreshold ≤ c'.strikes ∧ within = false then
      let raw ← ratioNearest c'.bonded g.bondBps 10000
      let q := min raw c'.bonded
      if q = 0 then some ({ c' with strikes := 0 }, l) else
        let c'' ← c'.punish q r.windowEnd
        let l' ← l.punish q r.windowEnd
        some (c'', l')
    else some (c', l)

/-- Charge, collateral, low-balance and penalty update of one window. -/
def settleCredit (g : Config) (p : Schedule) (k : Cls) (r : Report) (f : Fees) (c : Credit)
    (l : FeeLedger) : Option (Credit × FeeLedger) := do
  let debit ← canonical (f.storage + f.egress)
  let c1 ← c.charge debit r.windowEnd
  let required ← p.collateral k r.utilised c1.onboarded r.windowEnd
  let threshold ← p.lowBalance f.expected
  penalize g p r ({ c1 with required := required, expected := f.expected }.track threshold r.windowEnd) l

theorem strike_custody {g r c c'} (h : strike g r c = some c') :
    c'.bonded = c.bonded ∧ c'.slashed = c.slashed := by
  unfold strike at h
  split at h
  · cases h; exact ⟨rfl, rfl⟩
  · split at h
    · split at h
      · cases h; exact ⟨rfl, rfl⟩
      · cases h
    · cases h; exact ⟨rfl, rfl⟩

/-- Slashing moves the bond into the slashed lien: the locked custody commitment is unchanged. -/
theorem penalize_custody {g p r c l c' l'} (h : penalize g p r c l = some (c', l')) :
    c'.bonded + c'.slashed = c.bonded + c.slashed ∧ c'.slashed ≥ c.slashed := by
  unfold penalize at h
  split at h
  · cases h; exact ⟨rfl, Nat.le_refl _⟩
  · simp only [Option.bind_eq_bind, Option.bind_eq_some_iff] at h
    obtain ⟨x, hx, b, _, h⟩ := h
    obtain ⟨h1, h2⟩ := strike_custody hx
    split at h
    · simp only [Option.bind_eq_some_iff] at h
      obtain ⟨raw, _, h⟩ := h
      split at h
      · cases h; exact ⟨by simp [h1, h2], by simp [h2]⟩
      · simp only [Option.bind_eq_some_iff] at h
        obtain ⟨y, hy, z, _, h⟩ := h
        cases h
        unfold Credit.punish at hy
        split at hy
        · rename_i hc
          cases hy
          simp only
          omega
        · cases hy
    · cases h; exact ⟨by rw [h1, h2], by rw [h2]; exact Nat.le_refl _⟩

theorem settleCredit_custody {g p k r f c l c' l'}
    (h : settleCredit g p k r f c l = some (c', l')) :
    c'.bonded + c'.slashed = c.bonded + c.slashed ∧ c'.slashed ≥ c.slashed := by
  simp only [settleCredit, Option.bind_eq_bind, Option.bind_eq_some_iff] at h
  obtain ⟨d, _, c1, hc, q, _, t, _, h⟩ := h
  have := penalize_custody h
  unfold Credit.charge at hc
  split at hc
  · cases hc; exact this
  · cases hc

theorem penalize_ledger {g p r c l c' l'} (h : penalize g p r c l = some (c', l')) :
    l'.accrued = l.accrued ∧ l'.storageFee = l.storageFee ∧ l'.egressFee = l.egressFee ∧
    l'.lastEnd = l.lastEnd ∧ l'.lastStart = l.lastStart ∧ l'.declared = l.declared ∧
    l'.utilised = l.utilised ∧ l'.nonce = l.nonce ∧ l.penalty ≤ l'.penalty := by
  unfold penalize at h
  split at h
  · cases h; exact ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, Nat.le_refl _⟩
  · simp only [Option.bind_eq_bind, Option.bind_eq_some_iff] at h
    obtain ⟨x, hx, b, _, h⟩ := h
    split at h
    · simp only [Option.bind_eq_some_iff] at h
      obtain ⟨raw, _, h⟩ := h
      split at h
      · cases h; exact ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, Nat.le_refl _⟩
      · simp only [Option.bind_eq_some_iff] at h
        obtain ⟨y, _, z, hz, h⟩ := h
        cases h
        unfold FeeLedger.punish at hz
        split at hz
        · cases hz; exact ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, Nat.le_refl _⟩
        · split at hz
          · cases hz; exact ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, Nat.le_add_right _ _⟩
          · cases hz
    · cases h; exact ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, Nat.le_refl _⟩

end Iroha.Isi.SorafsPin.Capacity
