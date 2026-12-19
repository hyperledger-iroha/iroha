import Iroha.Isi.Asset.ControlsSettle
import Iroha.Isi.Registry.MetadataFeePolicy

/-! The ISI's retail-payment observation. The signed-assessment comparison and fee payment
belong to transaction finalization. Registry validation checks retained versions, pricing constraints, hashes and certificates
before selecting the effective entry by enactment height and activation time. -/
namespace Iroha.Isi.Asset.Payment

structure Leg where
  source : AssetKey
  destination : AccountId
  amount : Nat
  deriving DecidableEq

structure State where
  exemptions : List Leg
  assessed : Bool
  /-- Checked canonical parameter identity and JSON decoder result. -/
  registry : Except Err (Option Iroha.Isi.Registry.Metadata.Retail.Registry)
  classifiers : Iroha.Isi.Registry.Metadata.Retail.Classifiers
  height : Nat
  now : Nat
  observed : List (AssetKey × AccountId × Nat)

def State.activePolicy (s : State) : Except Err (Option Iroha.Isi.Registry.Metadata.Retail.Policy) := do
  let some r ← s.registry | return none
  check (r.valid s.classifiers)
  return r.effective s.height s.now

def State.policyAt (s : State) : Except Err (Option AssetDefId) := do
  return (← s.activePolicy).map (·.asset)

def record (s : State) (leg : Leg) : Except Err State := do
  if s.exemptions.contains leg then return {s with exemptions := s.exemptions.erase leg}
  let some d ← s.policyAt | return s
  if leg.source.definition != d || leg.amount == 0 then return s
  if leg.source.account == leg.destination && !s.assessed then return s
  check s.assessed
  let cents := leg.amount / Maintenance.minorUnit
  check (leg.amount % Maintenance.minorUnit == 0 && cents < 2^64) .arithmetic
  return {s with observed := s.observed ++ [(leg.source,leg.destination,cents)]}

def exec (leg : Leg) : Prog State Unit := do
  let w ← view
  let s ← readResult (record w.fam leg)
  setFam s

theorem exec_ok (leg : Leg) (w w' : World State) :
    (exec leg).run w = .ok ((),w') ↔ ∃ s, record w.fam leg = .ok s ∧ w' = {w with fam := s} := by
  isi_ok [exec, readResult_ok]

theorem exec_within (leg : Leg) : (exec leg).Within Effects.tables := by
  unfold exec
  effects [readResult_within]

theorem no_balance_write (h : (exec leg).run w = .ok ((),w')) : w'.ledger = w.ledger := by
  obtain ⟨_,_,rfl⟩ := (exec_ok ..).mp h
  rfl

/-- Fee arithmetic at quote/finalization. An assessment counts only non-self legs.
For enrolled wallets, subtraction removes previously billed overage. -/
def fee (enrolled : Bool) (used included overage institutionRate : Nat)
    (payer : AccountId) (destinations : List AccountId) : Except Err Nat := do
  let count := (destinations.filter (· != payer)).length
  if enrolled then check (used + count < 2^64) .arithmetic
  let q := if enrolled then ((used + count - included) - (used - included)) * overage
           else institutionRate * count
  check (q < 2^64) .arithmetic
  return q

theorem included_free (used included overage flat : Nat) (payer : AccountId) (legs : List AccountId)
    (hi : used + (legs.filter (· != payer)).length ≤ included) (hb : included < 2^64) :
    fee true used included overage flat payer legs = .ok 0 := by
  have hc := Nat.lt_of_le_of_lt hi hb
  simp [fee, check, hc, Nat.sub_eq_zero_of_le hi, Bind.bind, Except.bind, Pure.pure, Except.pure]

end Iroha.Isi.Asset.Payment
