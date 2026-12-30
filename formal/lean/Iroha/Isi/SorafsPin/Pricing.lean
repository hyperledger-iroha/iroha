import Iroha.Isi.SorafsPin.Common

/-!
# SoraFS pricing schedule

`SetPricingSchedule`, the complete `PricingScheduleRecord::validate` and the fee arithmetic the pin
and capacity handlers use. Quantities are `10^-28` units; every rounded fee is a multiple of
`10^-9` (`XOR_QUANTITY_SCALE`). `checked_mul_div` on quantities uses exact intermediates.
-/

namespace Iroha.Isi.SorafsPin.Pricing

inductive Cls where
  | hot | warm | cold
  deriving DecidableEq, Repr

structure Tier where
  cls : Cls
  storage : Nat
  egress : Nat
  deriving DecidableEq

structure Schedule where
  version : Nat
  /-- `currency_code == "xor"`. -/
  xor : Bool
  default : Cls
  tiers : List Tier
  multiplierBps : Nat
  onboardBps : Nat
  onboardSecs : Nat
  windowSecs : Nat
  graceSecs : Nat
  alertBps : Nat
  loyaltyMonths : Nat
  loyaltyBps : Nat
  /-- `(minimum_commitment_gib_month, discount_bps)`. -/
  commitments : List (Nat × Nat)
  /-- The optional notes are canonical, control-free and bounded. -/
  notesOk : Bool

def u128Max : Nat := 340282366920938463463374607431768211455

/-- The commitment ladder: strictly increasing minimum, nondecreasing bounded discount. Returns the
last discount. -/
def ladder : Nat → Nat → List (Nat × Nat) → Option Nat
  | _, d, [] => some d
  | c, d, (c', d') :: rest =>
    if c' ≠ 0 ∧ c < c' ∧ d' ≠ 0 ∧ d' ≤ 10000 ∧ d ≤ d' then ladder c' d' rest else none

/-- `PricingScheduleRecord::validate`. -/
def Schedule.valid (s : Schedule) : Bool :=
  s.version == 1 && s.xor && decide (s.tiers.map Tier.cls = [.hot, .warm, .cold]) &&
  s.tiers.all (fun t => decide (t.storage ≠ 0) && decide (t.egress ≠ 0)) &&
  decide (s.multiplierBps ≠ 0) && decide (s.onboardBps ≠ 0) && decide (s.onboardBps ≤ 10000) &&
  decide (s.onboardSecs ≠ 0) && decide (s.windowSecs ≠ 0) &&
  decide (s.windowSecs + s.graceSecs ≤ u64Max) &&
  decide (s.alertBps ≠ 0) && decide (s.alertBps ≤ 10000) &&
  decide (s.loyaltyBps ≤ 10000) && (decide (s.loyaltyBps = 0) || decide (s.loyaltyMonths ≠ 0)) &&
  decide (s.commitments.length ≤ 64) &&
  (match ladder 0 0 s.commitments with
    | some last => decide (s.loyaltyBps + last ≤ 10000)
    | none => false) &&
  s.notesOk

/-- One `10^-9` XOR in quantity units. -/
@[irreducible] def nano : Nat := 10 ^ 19

def canonical (q : Nat) : Option Nat := if representable q then some q else none

/-- `value * m / d`, rounded half away from zero to nine digits. -/
def ratioNearest (v m d : Nat) : Option Nat :=
  if d = 0 then none else canonical ((2 * (v * m) + d * nano) / (2 * (d * nano)) * nano)

/-- `value * m / d`, truncated to nine digits. -/
def ratioDown (v m d : Nat) : Option Nat :=
  if d = 0 then none else canonical (v * m / (d * nano) * nano)

def month : Nat := 2592000
def gib : Nat := 1073741824

def Schedule.tier (s : Schedule) (c : Cls) : Option Tier := s.tiers.find? (fun t => t.cls == c)

/-- `storage_charge_validated`. -/
def Schedule.storageRaw (s : Schedule) (c : Cls) (g secs : Nat) : Option Nat :=
  if secs = 0 ∨ g = 0 then some 0 else do
    let t ← s.tier c
    if g * secs ≤ u128Max then ratioNearest t.storage (g * secs) month else none

/-- `storage_charge`. -/
def Schedule.storageCharge (s : Schedule) (c : Cls) (g secs : Nat) : Option Nat :=
  if s.valid then s.storageRaw c g secs else none

/-- `public_pin_fee`. -/
def Schedule.pinFee (s : Schedule) (c : Cls) (bytes replicas submitted retention : Nat) :
    Option Nat :=
  if s.valid = true ∧ replicas ≠ 0 ∧ submitted < retention ∧
      bytes + (gib - 1) ≤ u128Max ∧ max ((bytes + (gib - 1)) / gib) 1 * replicas ≤ u128Max then
    s.storageRaw c (max ((bytes + (gib - 1)) / gib) 1 * replicas)
      (max (retention - submitted) s.windowSecs)
  else none

/-- `egress_charge_bytes`. -/
def Schedule.egressCharge (s : Schedule) (c : Cls) (bytes : Nat) : Option Nat :=
  if s.valid = false then none else if bytes = 0 then some 0 else do
    let t ← s.tier c
    ratioDown t.egress bytes gib

/-- `required_collateral`. -/
def Schedule.collateral (s : Schedule) (c : Cls) (g onboarded now : Nat) : Option Nat :=
  if s.valid = false then none else do
    let monthly ← s.storageRaw c g month
    let base ← ratioNearest monthly s.multiplierBps 10000
    if onboarded ≤ now then
      ratioNearest base (if now - onboarded < s.onboardSecs then s.onboardBps else 10000) 10000
    else none

/-- `low_balance_threshold`. -/
def Schedule.lowBalance (s : Schedule) (expected : Nat) : Option Nat :=
  if s.valid then ratioNearest expected s.alertBps 10000 else none

structure State where
  schedule : Schedule

def permission : Perm := unitPerm "CanSetSorafsPricing"

/-- `SetPricingSchedule`. -/
def Set.exec (a : AccountId) (p : Schedule) : Prog State Unit := do
  requirePerm a permission
  require p.valid .malformed
  setFam ⟨p⟩

theorem Set.exec_ok_iff (a : AccountId) (p : Schedule) (w w' : World State) :
    (Set.exec a p).run w = .ok ((), w') ↔
      w.authz.holds a permission = true ∧ p.valid = true ∧ w' = { w with fam := ⟨p⟩ } := by
  isi_ok [Set.exec]

theorem Set.exec_within (a : AccountId) (p : Schedule) :
    (Set.exec a p).Within Effects.tables := by
  unfold Set.exec; effects

theorem Set.authority (a : AccountId) (p : Schedule) (w w' : World State)
    (h : (Set.exec a p).run w = .ok ((), w')) : w.authz.holds a permission = true :=
  ((Set.exec_ok_iff ..).1 h).1

theorem Set.unauthorized (a : AccountId) (p : Schedule) (w : World State)
    (h : w.authz.holds a permission = false) : (Set.exec a p).run w = .error .unauthorized := by
  simp [Set.exec, h]

theorem Set.installs_valid (a : AccountId) (p : Schedule) (w w' : World State)
    (h : (Set.exec a p).run w = .ok ((), w')) : w'.fam.schedule.valid = true := by
  obtain ⟨_, hp, rfl⟩ := (Set.exec_ok_iff ..).1 h
  exact hp

/-- Any finite sequence of successful schedule changes. -/
inductive Reachable (init : World State) : World State → Prop
  | refl : Reachable init init
  | step {w w' a p} : Reachable init w → (Set.exec a p).run w = .ok ((), w') → Reachable init w'

/-- Every reachable schedule is valid, so fee computation never meets an invalid price table. -/
theorem Reachable.valid {init w : World State} (hi : init.fam.schedule.valid = true)
    (h : Reachable init w) : w.fam.schedule.valid = true := by
  cases h with
  | refl => exact hi
  | step _ hs => exact Set.installs_valid _ _ _ _ hs

theorem Set.reachable_valid {a p} {init w w' : World State} (hi : init.fam.schedule.valid = true)
    (hr : Reachable init w) (h : (Set.exec a p).run w = .ok ((), w')) :
    w.fam.schedule.valid = true ∧ w'.fam.schedule.valid = true :=
  ⟨hr.valid hi, Set.installs_valid _ _ _ _ h⟩

/-- A valid schedule prices every storage class. -/
theorem Schedule.valid_tier {s : Schedule} (h : s.valid = true) (c : Cls) : (s.tier c).isSome := by
  simp only [Schedule.valid, Bool.and_eq_true, decide_eq_true_eq] at h
  have hm : s.tiers.map Tier.cls = [.hot, .warm, .cold] := by simp_all
  have hc : c ∈ s.tiers.map Tier.cls := by rw [hm]; cases c <;> simp
  obtain ⟨t, ht, rfl⟩ := List.mem_map.1 hc
  unfold Schedule.tier
  rw [List.find?_isSome]
  exact ⟨t, ht, by simp⟩

isi "iroha.instruction.v1::sorafs::SetPricingSchedule" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs.rs::impl Execute for iroha_data_model::isi::sorafs::SetPricingSchedule",
    "crates/iroha_core/src/smartcontracts/isi/sorafs.rs::pub(crate) fn has_sorafs_permission(",
    "crates/iroha_data_model/src/sorafs/pricing.rs::pub fn validate(&self) -> Result<(), PricingValidationError>"]
  model := Set.exec
  characterization := [Set.exec_ok_iff]
  effects := [Set.exec_within]
  authority := [Set.authority, Set.unauthorized]
  invariant := [Set.installs_valid, Set.reachable_valid]

end Iroha.Isi.SorafsPin.Pricing
