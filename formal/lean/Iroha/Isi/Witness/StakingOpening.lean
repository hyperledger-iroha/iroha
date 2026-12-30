import Iroha.Isi.Witness.Staking

/-! PQ opening, discretionary slashing and same-peer renewal on the global validator table.
Epoch 1 ends at height 21. Peer 77 is seat 2 in the preparation for epoch 2. -/
namespace Iroha.Isi.Witness.Staking
open Iroha.Isi.Finance.Staking

private def globalValidator := {validator5 with key := (0,⟨5⟩), status := .active}

private def pqEpoch : Epoch := ⟨1, 1, 1, 12, 21, 1, 42, .pqV1, 8, 0, .retain⟩

private def nextPreparation (floor : Nat) : Preparation :=
  ⟨1, 1, 0, 11, 7, 2, 22, 31, 2, 9, 1, ⟨1⟩, true, 9, floor, Q, 4, 10,
    ⟨[11,22,77,99], [1,2,3,4]⟩⟩

private def openingState (floor : Nat) : State :=
  let c : Incumbent := ⟨5, 1, 1, true, ⟨[11,22,33,99], [1,2,5,4]⟩, pqEpoch⟩
  let sched := {state0.schedule with
    committedHeight := 19
    native := fun h => if h == 19 then some c else none
    readySlots := fun h => if 12 <= h && h <= 21 then some c else none
    preparations := fun e => if e == 2 then some (nextPreparation floor) else none
    generationHash := fun _ _ _ => some 42
    epochHash := fun _ => some 9
    suite := fun _ => some .mlDsa
    keyBytes := fun _ => 1952
    popBytes := fun _ => 3309}
  {state0 with
    catalogs := {cats with lanes := [{lane1 with id := 0}], defaultLane := 0}
    schedule := sched
    validators := [(globalValidator.key,globalValidator)]
    shares := state0.shares.map fun (k,sh) =>
      let key := (0,k.2)
      (key,{sh with key})
    custody := fun k => if k == globalValidator.key then some (stakeAsset,100 * Q) else none}

/-- A pending candidate has no current seat to protect its binding. Only the
PQ opening block prevents a change before publication. -/
theorem pq_opening_freezes_pending :
    let v := {globalValidator with peer := 88, status := .pending 32, activation := 32}
    let s := {openingState Q with validators := [(v.key,v)]}
    let changed := {v with peer := 89}
    (frozen {s with height := 19} changed).toOption.isSome = true ∧
      (frozen s changed).toOption.isSome = false ∧
      (frozen s {v with activation := 33}).toOption.isSome = false ∧
      (frozen s {v with deactivation := some 40}).toOption.isSome = false ∧
      (frozen {s with height := 21} changed).toOption.isSome = true := by
  decide +kernel

theorem pq_opening_scope :
    let s := openingState (60 * Q)
    let v := globalValidator
    let change := {v with peer := 88}
    let other := {v with peer := 88, selfStake := Q}
    let threshold := {pqEpoch with beacon := .installed 1 2}
    let c : Incumbent := ⟨5,1,1,true,⟨[11,22,33,99],[1,2,5,4]⟩,threshold⟩
    preservesOpening s validator5 {validator5 with peer := 88} = true ∧
      preservesOpening {s with schedule := state0.schedule} v change = true ∧
      preservesOpening {s with schedule := {s.schedule with readySlots := fun _ => some c}}
        v change = true ∧
      preservesOpening s other {other with selfStake := 60 * Q} = true ∧
      preservesOpening s {v with deactivation := some 19} change = true ∧
      openingFloor s {pqEpoch with index := u64max} v.peer = none := by
  decide +kernel

/-- The original floor is inclusive. Crossing it in either direction is forbidden,
even though the current policy's minimum self stake is only one unit. -/
theorem pq_opening_holds_prepared_floor :
    let s := openingState (60 * Q)
    let v := globalValidator
    let below := {v with selfStake := 59 * Q}
    (frozen s below).toOption.isSome = false ∧
      (frozen s {v with selfStake := 61 * Q}).toOption.isSome = true ∧
      (frozen {s with validators := [(v.key,below)]} v).toOption.isSome = false ∧
      preservesOpening s {v with deactivation := some 19} below = false := by
  decide +kernel

/-- The signed slash debits 10 of the 60 self-stake units first. -/
theorem submitted_slash_holds_prepared_floor :
    let debit := slash ⟨5⟩ ⟨globalValidator.key, 1, 15, 10 * Q, slashPlan⟩
    debit.succeeds (world (openingState (50 * Q))) = true ∧
      debit.succeeds (world (openingState (51 * Q))) = false := by
  decide +kernel

private def cancelled : Readiness := ⟨some (.cancel,.pqV1), false, [], []⟩

theorem renewal_binds_cutoff :
    let v := {globalValidator with status := .awaitingReadiness 2}
    let s := {openingState Q with
      height := 22
      readiness := fun e => if e == 2 then some cancelled else none
      cutoffHash := fun h => if h == 21 then some 99 else none
      verifyRenewal := fun _ _ _ _ hash sig => hash == sig}
    consent s ⟨v.key,77,99⟩ v = true ∧ consent s ⟨v.key,77,98⟩ v = false ∧
      consent {s with height := 21} ⟨v.key,77,99⟩ v = false ∧
      consent {s with cutoffHash := fun _ => none} ⟨v.key,77,99⟩ v = false ∧
      consent s ⟨v.key,77,99⟩ {v with activation := 23} = false := by
  decide +kernel

theorem cancellation_selects_readiness_list :
    let seats := (nextPreparation Q).seats.keys
    let threshold := {cancelled with outcome := some (.cancel,.installed 1 2)}
    cancelled.missed seats 77 = true ∧ cancelled.missed seats 88 = false ∧
      {cancelled with outcome := none}.missed seats 77 = false ∧
      {cancelled with outcome := some (.retain,.pqV1)}.missed seats 77 = false ∧
      {cancelled with threshold := [2]}.missed seats 77 = true ∧
      {cancelled with pq := [2]}.missed seats 77 = false ∧
      threshold.missed seats 77 = false ∧
      {threshold with credentials := true, pq := [2]}.missed seats 77 = true ∧
      {threshold with credentials := true, threshold := [2]}.missed seats 77 = false := by
  decide +kernel

end Iroha.Isi.Witness.Staking
