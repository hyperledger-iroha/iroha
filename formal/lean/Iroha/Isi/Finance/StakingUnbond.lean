import Iroha.Isi.Finance.StakingExit

/-! Scheduling moves exact principal from a bonded share to one pending request. It neither
moves ledger value nor releases the retained custody, and consults both the signed time delay
and the frozen evidence/penalty height interval. -/
namespace Iroha.Isi.Finance.Staking

def retained (s : State) (l : Ledger) (key : VKey) : Except Err AssetKey := do
  let (asset, held) ← get (s.custody key)
  check (held > 0)
  let sp ← get (l.spec asset.definition)
  check (sp.scale == some 9 && s.globalDefinition asset.definition)
  check (asset.scope == .global)
  return asset

def shareAt (s : State) (key : ShareKey) : Except Err Share := do
  let share ← get (s.shares.lookup key)
  check (share.key == key)
  return share

def canonicalPending (id : Nat) (u : Unbond) :=
  id == u.id && u.amount > 0 && validLots u.lots u.amount && u.slashThrough > 0 && u.liabilityRelease >= u.slashThrough

def liabilityHeight (s : State) (through : Nat) : Except Err Nat := do
  let p ← get (← policy s)
  bounded (through+p.horizon+p.delay)

structure UnbondRequest where
  key : ShareKey
  amount : Nat
  id : Nat
  atMs : Nat

def validatorKey (k : ShareKey) : VKey := (k.1,k.2.1)

structure ScheduleChanges where
  validator : Validator
  share : Share
  throughHeight : Nat
  liabilityRelease : Nat

def subQuantity (a b : Nat) := get (checkedSub a b) .arithmetic
def addQuantity (a b : Nat) := get (checkedAdd a b) .arithmetic

def selfAfterUnbond (v : Validator) (k : VKey) (staker : AccountId) (amount : Nat) : Except Err Nat :=
  if staker == k.2 || staker == v.stakeAccount then subQuantity v.selfStake amount else pure v.selfStake

/-- Reconcile every intermediate amount, including a partial lot's residual.
A representable total does not imply representable intermediate differences. -/
def remainingAfterLots (lots : Lots) (amount : Nat) : Option Nat :=
  lots.foldlM (init := amount) fun left lot =>
    if left == 0 then some 0
    else if lot.2 <= left then checkedSub left lot.2
    else (checkedSub lot.2 left).map fun _ => 0

/-- Oldest lots move first. The caller checks the exact requested amount. -/
def takeLots : Lots → Nat → Lots × Lots
  | [], _ => ([],[])
  | lots, 0 => ([],lots)
  | (h,q)::rest, n+1 =>
    if n+1 < q then ([(h,n+1)], (h,q-(n+1))::rest)
    else
      let (taken,kept) := takeLots rest (n+1-q)
      ((h,q)::taken,kept)

/-- Once the tenure is closed, any other account may return a complete position to its owner. -/
def closedRefund (s : State) (a : AccountId) (k : ShareKey) : Bool :=
  a != k.2.2 && (s.validators.lookup (validatorKey k)).any fun v =>
    (v.status matches .exited | .slashed _) && v.deactivation.any (· <= s.height)

def nominationFloor (s : State) (amount : Nat) : Except Err Unit := do
  if amount > 0 then check (amount >= (← admissionPolicy s).minNomination)

/-- A self bond that stays must meet the floors that admitted it. Zero always passes. -/
def selfFloor (s : State) (m : MoneyPolicy) (lane amount : Nat) : Except Err Unit := do
  if amount > 0 then
    if lane == 0 then check (amount >= (← admissionPolicy s).minSelf)
    check (amount >= m.minimum)

def remainingFloor (s : State) (m : MoneyPolicy) (k : ShareKey) (amount : Nat) : Except Err Unit :=
  if k.2.1 == k.2.2 then selfFloor s m k.1 amount else nominationFloor s amount

def afterSelfUnbond (s : State) (v : Validator) (k : ShareKey) (endHeight : Nat) :
    Except Err Validator := do
  if k.2.1 == k.2.2 && v.selfStake == 0 && v.electionExit.isNone then
    let stopped ← deactivate v endHeight (k.1 == 0)
    return {stopped with status := .exiting s.nowMs}
  return v

def prepareUnbond (s : State) (l : Ledger) (a : AccountId) (x : UnbondRequest) : Except Err ScheduleChanges := do
  check (x.amount > 0)
  let money ← s.monetary.read
  check (x.atMs-s.nowMs >= money.delayMs)
  check (x.atMs >= s.nowMs)
  check (x.atMs <= latestRelease s money)
  let key := validatorKey x.key
  let asset ← retained s l key
  let spec ← get (l.spec asset.definition)
  check (spec.admits x.amount) .spec
  let v ← valAt s key
  let endHeight ← eligibleHeight s key.1 s.height
  check (endHeight > 0) .arithmetic
  let through := endHeight-1
  let release ← liabilityHeight s through
  let share ← shareAt s x.key
  check ((share.pending.lookup x.id).isNone)
  check (share.pending.length < money.maxPending)
  check (share.bonded >= x.amount)
  check (!closedRefund s a x.key || share.bonded == x.amount)
  check (v.totalStake >= x.amount)
  let totalStake ← subQuantity v.totalStake x.amount
  let selfStake ← selfAfterUnbond v key x.key.2.2 x.amount
  let v ← afterSelfUnbond s {v with totalStake, selfStake} x.key endHeight
  frozen s v
  let bonded ← subQuantity share.bonded x.amount
  remainingFloor s money x.key bonded
  check (validLots share.lots share.bonded && remainingAfterLots share.lots x.amount == some 0)
  let (taken,kept) := takeLots share.lots x.amount
  let u : Unbond := ⟨x.id,x.amount,x.atMs,through,release,taken⟩
  let pending := (share.pending ++ [(x.id,u)]).mergeSort (fun a b => a.1 <= b.1)
  return ⟨v, {share with bonded, pending, lots := kept}, through, release⟩

def scheduleAfter (s : State) (x : UnbondRequest) (c : ScheduleChanges) : State :=
  {s with validators := updateRow s.validators (validatorKey x.key) c.validator
          shares := updateRow s.shares x.key c.share}

def scheduleUnbond (a : AccountId) (x : UnbondRequest) : Prog State Unit := do
  common x.key.1
  let w ← view
  let s ← readResult (lifecycle w.fam)
  require (a == x.key.2.2 || closedRefund s a x.key) .unauthorized
  let c ← readResult (prepareUnbond s w.ledger a x)
  setFam (scheduleAfter s x c)

theorem schedule_ok (a x) (w w' : World State) :
    (scheduleUnbond a x).run w = .ok ((),w') ↔ eligibleLane w.fam x.key.1 ∧
    ∃ s, lifecycle w.fam = .ok s ∧ (a = x.key.2.2 ∨ closedRefund s a x.key) ∧
    ∃ c, prepareUnbond s w.ledger a x = .ok c ∧
    w' = {w with fam := scheduleAfter s x c} := by
  isi_ok [scheduleUnbond, common_ok, eligibleLane, readResult_ok]

theorem schedule_within (a x) : (scheduleUnbond a x).Within Effects.tables := by
  unfold scheduleUnbond; effects [common_within, readResult_within]

theorem schedule_authority (a x) {w w' : World State}
    (h : (scheduleUnbond a x).run w = .ok ((),w')) :
    ∃ s, lifecycle w.fam = .ok s ∧ (a = x.key.2.2 ∨ closedRefund s a x.key) := by
  obtain ⟨_,s,hs,ha,_⟩ := (schedule_ok ..).mp h
  exact ⟨s,hs,ha⟩

theorem schedule_conservation (a x) {w w' : World State}
    (h : (scheduleUnbond a x).run w = .ok ((),w')) :
    w'.ledger = w.ledger := by
  obtain ⟨_,_,_,_,_,_,rfl⟩ := (schedule_ok ..).mp h
  rfl

isi "iroha.instruction.v1::staking::SchedulePublicLaneUnbond" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/staking.rs::impl Execute for SchedulePublicLaneUnbond",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn ensure_lane_allows_staking(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn ensure_canonical_staking_owner(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn ensure_staker_authority(",
    "crates/iroha_core/src/smartcontracts/isi/staking_delegation.rs::pub(in crate::smartcontracts::isi) fn closed_refund(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn ensure_bounded_release(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn meets_registration_minimum(",
    "crates/iroha_core/src/smartcontracts/isi/staking_delegation.rs::pub(super) fn check_self_floor(",
    "crates/iroha_core/src/smartcontracts/isi/staking_delegation.rs::pub(super) fn check_floor(",
    "crates/iroha_data_model/src/nexus/staking/lots.rs::pub fn take_bonded_lots(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn finalize_validator_lifecycle(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn retained_stake_context(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn assert_stake_amount_matches_spec(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn scheduled_validator_deactivation_height(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn unbond_liability_release_height(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn ensure_public_lane_validator_record_matches_key(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn ensure_public_lane_stake_share_matches_key(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn ensure_pq_opening_preserved(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn ensure_frozen_validator_binding_preserved(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn persist_share("]
  model := scheduleUnbond
  characterization := [schedule_ok]
  effects := [schedule_within]
  authority := [schedule_authority]
  conservation := [schedule_conservation]

end Iroha.Isi.Finance.Staking
