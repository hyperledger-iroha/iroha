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

/-- One millisecond past the delay and one nominal epoch is refused. -/
theorem exit_beyond_bound_refused :
    (exitValidator ⟨5⟩ (1, ⟨5⟩) 30001).succeeds w0 = false := by decide +kernel

def unbondRequest : UnbondRequest := ⟨shareKey, 10 * Q, 1, 25000⟩

theorem schedule_succeeds : (scheduleUnbond ⟨7⟩ unbondRequest).succeeds w0 = true := by
  decide +kernel
witness "iroha.instruction.v1::staking::SchedulePublicLaneUnbond" := schedule_succeeds

/-- The world after scheduling, at height 60 and time 30000 (the request and liability heights passed). -/
def scheduled : World State :=
  match (scheduleUnbond ⟨7⟩ unbondRequest).run w0 with
  | .ok (_, v) => {v with fam := {v.fam with height := 60, nowMs := 30000}}
  | .error _ => w0

/-- A validator's own withdrawal obeys the same bound. What stays must meet the registration
minimum of 20 units: 60 bonded units can fall to 20 or to zero, but not to 10. -/
theorem self_unbond_bounds :
    let floor := world {state0 with
      monetary := {state0.monetary with prestate := some {money with minimum := 20 * Q}}}
    let run := fun amount atMs => (scheduleUnbond ⟨5⟩ ⟨ownKey, amount, 9, atMs⟩).succeeds floor
    run (60 * Q) 30000 = true ∧ run (60 * Q) 30001 = false ∧
      run (40 * Q) 30000 = true ∧ run (50 * Q) 30000 = false := by
  decide +kernel

/-- An unrelated account can return a closed validator's complete position, and only all of it. -/
theorem stranger_returns_closed_stake :
    let closed := world {state0 with validators :=
      [((1, ⟨5⟩), {validator5 with status := .exited, electionExit := some 15, deactivation := some 15})]}
    let run := fun w amount => (scheduleUnbond ⟨8⟩ ⟨shareKey, amount, 9, 30000⟩).succeeds w
    run closed (40 * Q) = true ∧ run closed (30 * Q) = false ∧ run w0 (40 * Q) = false := by
  decide +kernel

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

namespace Admission
open Iroha.Isi.VotingUpgrade

/-- Global height 20 falls in election epoch 2. A BLS committee can admit a fresh
ML-DSA candidate before its upgrade becomes effective. The original four voters stay put. -/
def epoch : Epoch := ⟨1,1,2,17,26,1,10,.installed 1 2,3,0,.retain⟩
def seats : Seats := ⟨[1,2,3,4],[1,2,3,4]⟩
def order : Order := ⟨1,2,.bls,.mlDsa⟩
def globalState (voting : Except Err (Option Order)) (e := epoch) (roster := seats) : State :=
  let context : Incumbent := ⟨1,1,e.generation,true,roster,e⟩
  let schedule := {state0.schedule with
    committedHeight := 19
    native := fun h => if h == 19 then some context else none
    readySlots := fun h => if h == 20 then some context else none
    generationHash := fun _ _ _ => some 10
    suite := fun peer => some (if peer < 100 then .bls else .mlDsa)
    keyBytes := fun peer => if peer < 100 then 48 else 1952
    popBytes := fun pop => if pop < 100 then 96 else 3309
    verifyPop := fun peer pop => peer == pop
    votingUpgrade := voting}
  {state0 with
    schedule
    allowedSuites := [.bls, .mlDsa]
    keyLead := 1
    catalogs := {cats with lanes := [{lane1 with id := 0}]}
    deriveKeyId := fun _ peer => peer}

def candidate : Candidate :=
  ⟨{registration with key := (0,⟨8⟩), peer := 100, plan := {registerPlan with pre := .registration 37}},
    37,100,0⟩

theorem upgrade_required_for_candidate :
    let accepts := fun voting => (registerCandidate ⟨8⟩ candidate).succeeds (world (globalState voting))
    accepts (.ok (some order)) = true ∧ accepts (.ok none) = false ∧
      accepts (.ok (some {order with selectionEpoch := 1})) = false ∧
      accepts (.ok (some {order with network := 9})) = false := by
  decide +kernel

theorem no_upgrade_read_for_incumbent_or_exit :
    let s := globalState (.error .malformed)
    (checkPeerSuite s 0 1).isOk = true ∧ (checkPeerSuite s 0 100).isOk = false ∧
      (eligibleHeight s 0 s.height).toOption = some 37 ∧
      (checkPeerSuite s 1 100).isOk = true := by
  decide +kernel

theorem recheck_already_active_peer :
    let v := {validator5 with key := (0,⟨5⟩), peer := 100, status := .active}
    let key := {key5 with id := (0,5), publicKey := 100}
    let allowed := fun voting =>
      let s := {globalState voting with
        peers := [100]
        indexByPk := fun _ => [key.id]
        consensusKeys := fun _ => some key}
      ((activateAfter s v.key v).isOk, (rebindAfter s ⟨v.key,100,0⟩ v).isOk)
    allowed (.ok (some order)) = (true,true) ∧ allowed (.ok none) = (false,false) := by
  decide +kernel

theorem key_lead_and_proof_shape :
    let s := globalState (.ok (some order))
    let late := {s with keyLead := 6}
    (candidateAdmission late candidate).isOk = false ∧
      (candidateAdmission late {candidate with activation := 47}).isOk = true ∧
      (candidateAdmission {s with allowedSuites := [.bls]} candidate).isOk = true ∧
      (candidateAdmission {s with schedule := {s.schedule with popBytes := fun _ => 96}} candidate).isOk = false := by
  decide +kernel

/-- An open order can admit an unlisted suite for a global candidate. A lane
committee still needs a listed suite. Test the key check independently of
the earlier eligibility check so that rejection cannot hide a missing guard. -/
theorem unlisted_candidate_needs_global_admission :
    let global := {globalState (.ok (some order)) with allowedSuites := [.bls]}
    let closed := {globalState (.ok none) with allowedSuites := [.bls]}
    let keys := [100,101,102,103]
    let incumbent := {globalState (.ok none) {epoch with beacon := .pqV1} ⟨keys,keys⟩ with
      allowedSuites := [.bls]}
    let localKey := {candidate with registration := {candidate.registration with key := (1,⟨8⟩)}}
    (registerCandidate ⟨8⟩ candidate).succeeds (world global) = true ∧
      (preparePeer global candidate 21).isOk = true ∧
      (preparePeer incumbent candidate 21).isOk = true ∧
      (preparePeer incumbent localKey 21).isOk = false ∧
      (preparePeer closed candidate 21).isOk = false ∧
      (candidateAdmission closed candidate).isOk = false ∧
      (preparePeer global localKey 21).isOk = false ∧
      (preparePeer {global with allowedSuites := [.bls,.mlDsa]} localKey 21).isOk = true := by
  decide +kernel

theorem pq_roster_requires_uniform_ml_dsa :
    let e := {epoch with beacon := .pqV1}
    let admits := fun keys => (checkPeerSuite (globalState (.ok none) e ⟨keys,keys⟩) 0 100).isOk
    admits [100,101,102,103] = true ∧ admits [1,2,3,4] = false ∧
      admits [1,101,102,103] = false := by
  decide +kernel

end Admission

def slashPlan : Plan := ⟨some 1, 25, stakeAsset, ⟨⟨91⟩, ⟨1⟩, .global⟩, 10 * Q, .slash 10 (100 * Q)⟩

theorem slash_succeeds : (slash ⟨5⟩ ⟨(1, ⟨5⟩), 1, 15, 10 * Q, slashPlan⟩).succeeds w0 = true := by
  decide +kernel
witness "iroha.instruction.v1::staking::SlashPublicLaneValidator" := slash_succeeds

/-- The same principal and monetary plan cannot substitute for the signed terms. -/
theorem missing_terms_refused : (bond ⟨7⟩ ⟨shareKey, 10 * Q, 0, bondPlan⟩).succeeds w0 = false := by
  decide +kernel

/-- The registration owner governs new contracts. Self-only registrations
have neither field. A broken binding cannot authorize delegation. -/
theorem registration_contract :
    let accepts := fun (owner : Option Bool) (terms : Option DelegationContract) =>
      let s := {state0 with commissionOnly := owner, terms := fun _ => .ok terms}
      (registrationTerms s 1).isOk
    accepts (some false) none = true ∧ accepts (some true) none = true ∧
      accepts (some false) (some ⟨some 100,0⟩) = true ∧
      accepts (some false) (some ⟨some 0,0⟩) = false ∧
      accepts (some false) (some ⟨some 100,10000⟩) = false ∧
      accepts (some false) (some ⟨none,500⟩) = false ∧
      accepts (some true) (some ⟨some 100,500⟩) = false ∧
      accepts (some true) (some ⟨none,10000⟩) = true ∧
      accepts none (some ⟨none,500⟩) = false := by
  decide +kernel

/-- Zero commission opts in. The nominator must sign the exact registered rate. -/
theorem nomination_commission :
    let accepts := fun (registered signed : Option Nat) =>
      let s := {state0 with
        commissionOnly := some true
        terms := fun m => .ok ((if m == 1 then registered else signed).map (DelegationContract.mk none))}
      (admitNomination s validator5 ⟨shareKey,10 * Q,2,bondPlan⟩).isOk
    accepts (some 0) (some 0) = true ∧ accepts (some 9999) (some 9999) = true ∧
      accepts none none = false ∧ accepts (some 0) (some 1) = false ∧
      accepts (some 10000) (some 10000) = true ∧ accepts (some 10001) (some 10001) = false := by
  decide +kernel

/-- Under the new registration owner, schedule a withdrawal on a retained
tenure and try to add ten nano-XOR with the supplied consent. -/
def topUpAfterScheduling (key : ShareKey) (limit : Nat) (signed : Option Nat) : Except Err Unit := do
  let s := {state0 with
    commissionOnly := some true
    terms := fun m => .ok (some ⟨if m == 1 then some limit else signed,500⟩)}
  let (_,w) ← (scheduleUnbond key.2.2 {unbondRequest with key := key}).run (world s)
  let v ← valAt w.fam validator5.key
  admitNomination w.fam v ⟨shareKey,10 * Q,2,bondPlan⟩

/-- Of 100 held, 40 remain delegated after either withdrawal. The inclusive
limit of 50 allows the additional ten only under exactly matching consent. -/
theorem nomination_capacity :
    (topUpAfterScheduling shareKey 50 (some 50)).isOk = true ∧
    (topUpAfterScheduling shareKey 49 (some 49)).isOk = false ∧
    (topUpAfterScheduling ownKey 50 (some 50)).isOk = true ∧
    (topUpAfterScheduling shareKey 50 (some 51)).isOk = false ∧
    (topUpAfterScheduling shareKey 50 none).isOk = false := by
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

/-- At height 30, the native window protects height 19 onward. The earlier
participant assignment at height 10 also keeps that exact amount distinct. -/
theorem compaction_keeps_protected_starts :
    let c : LaneCustody := ⟨1,1,100,10,4,[⟨0,1,42,10⟩],10,1,none⟩
    let s := {state0 with height := 30, obligations := [c], accountHash := fun _ => some 42}
    (compactLots s validator5 [(10,Q),(11,Q),(15,Q),(19,Q)]).toOption =
      some [(10,Q),(15,2*Q),(19,Q)] := by
  decide +kernel

end Iroha.Isi.Witness.Staking
