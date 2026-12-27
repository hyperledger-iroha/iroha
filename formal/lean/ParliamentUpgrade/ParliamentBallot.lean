import Std

/-! The anonymous Parliament jury decision in integer arithmetic. The caller supplies
the frozen body and risk tier and the counts of the accepted corpus. Theorems relate
the executable decision to the constitutional rules, including the two strict boundaries. -/

-- Rust: crates/iroha_data_model/src/governance/types.rs::fn parliament_quorum_seats_v1(
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/context.rs::fn is_binding_body(
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/outcome.rs::pub fn decide(
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot.rs::pub const MIN_SEALED_SEATS_V1:
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot.rs::pub const MAX_SEALED_SEATS_V1:
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot.rs::pub const MIN_TURNOUT_V1:

namespace ParliamentUpgrade.Parliament

/-- All eight public bodies share the same refusal from the ballot decision routine. -/
inductive Body | publicBody | policy | confirmation
  deriving DecidableEq, Repr

inductive Outcome | approved | rejected | noQuorum
  deriving DecidableEq, Repr

structure Tally where
  seats : Nat
  aye : Nat
  nay : Nat
  abstain : Nat
  deriving DecidableEq, Repr

def Tally.turnout (t : Tally) := t.aye + t.nay + t.abstain

/-- The quotient and remainder computation used on the sealed seat count. -/
def quorum (seats : Nat) := seats / 3 * 2 + seats % 3

/-- The computed quorum is the *least* integer reaching two thirds. -/
theorem quorum_le_iff (seats count : Nat) :
    quorum seats ≤ count ↔ 2 * seats ≤ 3 * count := by
  unfold quorum
  omega

/-- The Rust sum of three u32 choices always fits its widened u64 accumulator. -/
theorem widened_turnout_fits (t : Tally)
    (a : t.aye < 2^32) (n : t.nay < 2^32) (x : t.abstain < 2^32) :
    t.turnout < 2^64 := by
  unfold Tally.turnout
  omega

def validTally (body : Body) (t : Tally) : Bool :=
  decide (body ≠ .publicBody ∧ 3 ≤ t.seats ∧ t.seats ≤ 1000 ∧ t.turnout ≤ t.seats)

def narrowMargin (t : Tally) : Bool :=
  decide (100 * (t.aye - t.nay) < 5 * (t.aye + t.nay))

def decideBallot (body : Body) (emergency : Bool) (t : Tally) : Option (Outcome × Bool) :=
  if !validTally body t then none
  else if t.turnout < max (quorum t.seats) 3 then some (.noQuorum, false)
  else if t.aye > t.nay ∧ (body = .policy ∧ emergency = true → t.aye ≥ quorum t.seats) then
    some (.approved, narrowMargin t)
  else some (.rejected, false)

/-- The turnout floor and affirmative-vote threshold are expressed here without
rounding or division, independently of the executable branch on the computed quorum. -/
def ApprovalRule (body : Body) (emergency : Bool) (t : Tally) : Prop :=
  body ≠ .publicBody ∧ 3 ≤ t.seats ∧ t.seats ≤ 1000 ∧ t.turnout ≤ t.seats ∧
  3 ≤ t.turnout ∧ 2 * t.seats ≤ 3 * t.turnout ∧ t.nay < t.aye ∧
  (body = .policy ∧ emergency = true → 2 * t.seats ≤ 3 * t.aye)

theorem approval_iff (body emergency t narrow) :
    decideBallot body emergency t = some (.approved, narrow) ↔
      ApprovalRule body emergency t ∧ narrowMargin t = narrow := by
  have h := quorum_le_iff t.seats t.turnout
  have a := quorum_le_iff t.seats t.aye
  grind [decideBallot, validTally, ApprovalRule]

theorem no_quorum_iff (body emergency t) :
    decideBallot body emergency t = some (.noQuorum, false) ↔
      validTally body t = true ∧ (t.turnout < 3 ∨ 3 * t.turnout < 2 * t.seats) := by
  have h := quorum_le_iff t.seats t.turnout
  grind [decideBallot]

theorem rejected_iff (body emergency t) :
    decideBallot body emergency t = some (.rejected, false) ↔
      validTally body t = true ∧ 3 ≤ t.turnout ∧ 2 * t.seats ≤ 3 * t.turnout ∧
        (t.aye ≤ t.nay ∨ (body = .policy ∧ emergency = true ∧ 3 * t.aye < 2 * t.seats)) := by
  have h := quorum_le_iff t.seats t.turnout
  have a := quorum_le_iff t.seats t.aye
  grind [decideBallot]

theorem invalid_iff (body emergency t) :
    decideBallot body emergency t = none ↔ validTally body t = false := by
  grind [decideBallot]

/-- On approval the checked subtraction is exact, and the margin calculations fit u64. -/
theorem approval_arithmetic_safe {body emergency t narrow}
    (h : decideBallot body emergency t = some (.approved, narrow)) :
    t.nay + (t.aye - t.nay) = t.aye ∧
    100 * (t.aye - t.nay) < 2^64 ∧ 5 * (t.aye + t.nay) < 2^64 := by
  have a := ((approval_iff ..).mp h).1
  unfold ApprovalRule Tally.turnout at a
  omega

/-- A narrow emergency Policy approval is impossible under the frozen seat cap
and two-thirds affirmative requirement, even if other seats abstain. -/
theorem emergency_policy_never_narrow (t : Tally) :
    decideBallot .policy true t ≠ some (.approved, true) := by
  intro h
  obtain ⟨rule, margin⟩ := (approval_iff ..).mp h
  simp [ApprovalRule, Tally.turnout] at rule
  simp [narrowMargin] at margin
  omega

/-- A unanimous full jury always clears both decision rules for every permitted size. -/
theorem unanimous_approves (body : Body) (emergency : Bool) (seats : Nat)
    (binding : body ≠ .publicBody) (lo : 3 ≤ seats) (hi : seats ≤ 1000) :
    decideBallot body emergency ⟨seats, seats, 0, 0⟩ = some (.approved, false) := by
  rw [approval_iff]
  simp [ApprovalRule, Tally.turnout, narrowMargin, binding, lo, hi]
  omega

end ParliamentUpgrade.Parliament
