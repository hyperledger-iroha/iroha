import Iroha.Isi.Witness.StakingBase
import Iroha.Isi.Finance.StakingExit
import Iroha.Isi.Finance.StakingSlash

/-! Success witnesses of nine public-lane staking instructions on the fixture of `StakingBase`:
activation, exit, peer rebinding, bonding, unbond scheduling and finalization, validator registration
(direct and with candidate admission) and slashing. The fee-funded reward claim has a separate witness. -/

namespace Iroha.Isi.Witness.Staking
open Iroha.Isi.Finance.Staking

def w0 : World State := world state0

theorem activate_succeeds : (activate ⟨5⟩ (1, ⟨5⟩)).succeeds w0 = true := by decide +kernel
witness "iroha.staking.activate_public_lane_validator" := activate_succeeds

theorem exit_succeeds : (exitValidator ⟨5⟩ (1, ⟨5⟩) 30000).succeeds w0 = true := by decide +kernel
witness "iroha.staking.exit_public_lane_validator" := exit_succeeds

/-- A pending validator 6 (activating at 30) moves from peer 77 to the registered peer 88. -/
def validator6 : Validator := ⟨(1, ⟨6⟩), 77, ⟨6⟩, 100 * Q, 100 * Q, 0, .pending 30, 30, none, none⟩

theorem rebind_succeeds :
    (rebind ⟨6⟩ ⟨(1, ⟨6⟩), 88, 0⟩).succeeds
      (world {state0 with validators := [((1, ⟨5⟩), validator5), ((1, ⟨6⟩), validator6)]}) = true := by
  decide +kernel
witness "iroha.staking.rebind_public_lane_validator_peer" := rebind_succeeds

def bondPlan : Plan := ⟨some 1, 25, ⟨⟨7⟩, ⟨1⟩, .global⟩, ⟨⟨90⟩, ⟨1⟩, .global⟩, 10 * Q, .bond 10 77⟩

theorem bond_succeeds : (bond ⟨7⟩ ⟨shareKey, 10 * Q, 1, bondPlan⟩).succeeds w0 = true := by
  decide +kernel
witness "iroha.instruction.v1::staking::BondPublicLaneStake" := bond_succeeds

def unbondRequest : UnbondRequest := ⟨shareKey, 10 * Q, 1, 25000⟩

theorem schedule_succeeds : (scheduleUnbond ⟨7⟩ unbondRequest).succeeds w0 = true := by
  decide +kernel
witness "iroha.instruction.v1::staking::SchedulePublicLaneUnbond" := schedule_succeeds

/-- The world after scheduling, at height 60 and time 30000 (the request and liability heights passed). -/
def scheduled : World State :=
  match (scheduleUnbond ⟨7⟩ unbondRequest).run w0 with
  | .ok (_, v) => {v with fam := {v.fam with height := 60, nowMs := 30000}}
  | .error _ => w0

def finalizePlan : Plan := ⟨some 1, 65, stakeAsset, ⟨⟨7⟩, ⟨1⟩, .global⟩, 10 * Q, .unbond 10 1⟩

theorem finalize_succeeds : (finalizeUnbond ⟨7⟩ ⟨shareKey, 1, finalizePlan⟩).succeeds scheduled = true := by
  decide +kernel
witness "iroha.instruction.v1::staking::FinalizePublicLaneUnbond" := finalize_succeeds

def registerPlan : Plan := ⟨some 1, 25, ⟨⟨8⟩, ⟨1⟩, .global⟩, ⟨⟨90⟩, ⟨1⟩, .global⟩, 20 * Q, .registration 41⟩
def registration : Registration := ⟨(1, ⟨8⟩), 88, ⟨8⟩, 20 * Q, 0, registerPlan⟩

theorem register_succeeds : (registerValidator ⟨8⟩ registration).succeeds w0 = true := by
  decide +kernel
witness "iroha.instruction.v1::staking::RegisterPublicLaneValidator" := register_succeeds

theorem candidate_succeeds : (registerCandidate ⟨8⟩ ⟨registration, 41, 5, 0⟩).succeeds w0 = true := by
  decide +kernel
witness "iroha.staking.register_public_lane_candidate" := candidate_succeeds

def slashPlan : Plan := ⟨some 1, 25, stakeAsset, ⟨⟨91⟩, ⟨1⟩, .global⟩, 10 * Q, .slash 10 (100 * Q)⟩

theorem slash_succeeds : (slash ⟨5⟩ ⟨(1, ⟨5⟩), 1, 15, 10 * Q, slashPlan⟩).succeeds w0 = true := by
  decide +kernel
witness "iroha.instruction.v1::staking::SlashPublicLaneValidator" := slash_succeeds

/-- The same principal and monetary plan cannot substitute for the signed terms. -/
theorem missing_terms_refused : (bond ⟨7⟩ ⟨shareKey, 10 * Q, 0, bondPlan⟩).succeeds w0 = false := by
  decide +kernel

/-- Only the surviving lots liable at the original height can absorb a debit. -/
theorem slash_ignores_later_deposits :
    (match debitLots 10 (4 * Q) [(10, 2 * Q),(11, 7 * Q)] with
      | .ok result => result == ([(11,7 * Q)], 2 * Q)
      | .error _ => false) = true := by
  decide +kernel

/-- A and A+1 whole units fit. A+0.5 cannot be represented, even though the
adjacent losses on each side of that cumulative quotient are both 0.5. -/
theorem slash_cumulative_overflow :
    let unit := 10 ^ 28
    let a := 2 ^ 509 * unit
    let half := unit / 2
    let middle := cumulativeLoss (a + unit) (2 * a + unit) (2 * a + 2 * unit)
    middle = a + half ∧ representable a = true ∧ representable (a + unit) = true ∧
      representable half = true ∧ representable middle = false ∧
      validLots [(1,a),(2,half),(3,half)] (a + unit) = false ∧
      remainingAfterLots [(1,half)] (a + unit) = none := by
  decide +kernel

/-- Splitting five minor units across three equal positions must conserve the remainder. -/
theorem cumulative_rounding :
    (cumulativeLoss (5*Q) Q (3*Q), cumulativeLoss (5*Q) (2*Q) (3*Q),
     cumulativeLoss (5*Q) (3*Q) (3*Q)) = (Q,3*Q,5*Q) := by
  decide +kernel

theorem renewal_binds_cutoff :
    let v := {validator5 with key := (0,⟨5⟩), status := .awaitingReadiness 2}
    let s := {state0 with
      cancellations := fun e => if e == 2 then some (20,99,[77]) else none
      verifyRenewal := fun _ _ _ _ hash sig => hash == sig}
    consent s ⟨v.key,77,99⟩ v = true ∧ consent s ⟨v.key,77,98⟩ v = false := by
  decide +kernel

/-- At height 30, the native window protects height 19 onward. The earlier
participant assignment at height 10 also keeps that exact amount distinct. -/
theorem compaction_keeps_protected_starts :
    let c : LaneCustody := ⟨1,1,100,10,4,[⟨0,1,42,10⟩],10,1,none⟩
    let s := {state0 with height := 30, obligations := [c], accountHash := fun _ => some 42}
    (compactLots s validator5 [(10,Q),(11,Q),(15,Q),(19,Q)]).toOption =
      some [(10,Q),(15,2*Q),(19,Q)] := by
  decide +kernel

end Iroha.Isi.Witness.Staking
