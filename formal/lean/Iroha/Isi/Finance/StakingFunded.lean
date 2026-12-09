import Iroha.Isi.Finance.StakingMovement

/-! Bond deposits and matured withdrawals. Signed quantities are exact numbers of 10^-28 units.
An unbond releases the greater of its original and its current evidence-plus-slashing fence. -/
namespace Iroha.Isi.Finance.Staking

inductive Precondition where
  | registration (activation : Nat)
  | bond (activation peer : Nat)
  | unbond (activation requestHash : Nat)
  | slash (activation exposure : Nat)
  deriving DecidableEq

structure Plan where
  /-- None is explicit genesis scope, some identifies a network. -/
  network : Option Nat
  expiry : Nat
  src : AssetKey
  dst : AssetKey
  amount : Nat
  pre : Precondition

def planContext (s : State) (net : Option Nat) (expiry : Nat) : Except Err Unit := do
  match net with
  | none =>
    check (s.genesis && s.emptyBlockHashes)
    check (s.height == 1 && expiry == 1)
  | some id =>
    check (id == s.network)
    let p ← get (← policy s)
    let latest ← bounded (s.height+p.epoch)
    check (s.height <= expiry && expiry <= latest)

def verifyPlan (s : State) (p : Plan) (src dst : AssetKey) (q : Nat) (f : Precondition) :
    Except Err Unit := do
  planContext s p.network p.expiry
  let shape := match p.pre with
    | .registration h | .bond h _ | .unbond h _ => h > 0
    | .slash h x => h > 0 && x >= p.amount
  check (p.expiry > 0 && p.amount > 0 && p.src.definition == p.dst.definition &&
    p.src.scope == p.dst.scope && shape && p.src == src && p.dst == dst && p.amount == q && p.pre == f)

def networkAsset (s : State) (l : Ledger) (d : AssetDefId) : Except Err Unit := do
  let n ← get (← policy s)
  check (d == n.xor)
  let sp ← get (l.spec d)
  check (sp.scale == some 9 && s.globalDefinition d)

def rewardId (s : State) (a : AccountId) := (s.rewardIdentityLength a).any (· <= 256)

def storeShare (s : State) (key : ShareKey) (sh : Share) : State :=
  let rows := s.shares.filter (·.1 != key)
  if sh.bonded == 0 && sh.pending.isEmpty then {s with shares := rows} else
    {s with shares := ((key,sh)::rows).mergeSort fun (k,_) (k',_) =>
      k.1 < k'.1 || (k.1 == k'.1 && (k.2.1.id < k'.2.1.id ||
        (k.2.1.id == k'.2.1.id && k.2.2.id <= k'.2.2.id)))}

structure BondRequest where
  key : ShareKey
  amount : Nat
  metadata : Nat
  plan : Plan

structure BondDelta where
  src : AssetKey
  dst : AssetKey
  validator : Validator
  share : Share

def bondDelta (s : State) (l : Ledger) (x : BondRequest) : Except Err BondDelta := do
  check (x.amount > 0)
  let m ← s.monetary.read
  networkAsset s l m.asset
  let src := (⟨x.key.2.2,m.asset,.global⟩ : AssetKey)
  let dst := (⟨m.escrow,m.asset,.global⟩ : AssetKey)
  let sp ← get (l.spec m.asset)
  check (sp.admits x.amount) .spec
  let k := validatorKey x.key
  let v ← valAt s k
  check (v.status matches .pending _ | .active)
  check (l.amount src >= x.amount) .arithmetic
  let totalStake ← addQuantity v.totalStake x.amount
  let selfStake ← if x.key.2.2 == k.2 || x.key.2.2 == v.stakeAccount then
    addQuantity v.selfStake x.amount else pure v.selfStake
  let v := {v with totalStake, selfStake}
  frozen s v
  let sh : Share ← match s.shares.lookup x.key with
    | some sh => do check (sh.key == x.key); pure sh
    | none => do
      check ((s.shares.filter fun (key,sh) => validatorKey key == k || validatorKey sh.key == k).length < m.maxShares)
      pure ⟨x.key,0,[],0⟩
  let bonded ← addQuantity sh.bonded x.amount
  verifyPlan s x.plan src dst x.amount (.bond v.activation v.peer)
  return ⟨src,dst,v,{sh with bonded, metadata := x.metadata}⟩

def bondAfter (s : State) (x : BondRequest) (b : BondDelta) :=
  storeShare (setValidator s (validatorKey x.key) b.validator) x.key b.share

def bond (a : AccountId) (x : BondRequest) : Prog State Unit := do
  common x.key.1
  require (a == x.key.2.2) .unauthorized
  let w ← view
  require (rewardId w.fam x.key.2.1) .malformed
  require (rewardId w.fam x.key.2.2) .malformed
  let s ← readResult (lifecycle w.fam)
  setFam s
  let b ← readResult (bondDelta s w.ledger x)
  transfer .deposit a (validatorKey x.key) b.src b.dst x.amount [x.key.2.2.id]
  modifyFam fun m => bondAfter m x b

theorem bond_ok (a x) (w w' : World State) :
    (bond a x).run w = .ok ((),w') ↔ eligibleLane w.fam x.key.1 ∧ a = x.key.2.2 ∧
    rewardId w.fam x.key.2.1 ∧ rewardId w.fam x.key.2.2 ∧ ∃ s b m,
      lifecycle w.fam = .ok s ∧ bondDelta s w.ledger x = .ok b ∧
      (transfer .deposit a (validatorKey x.key) b.src b.dst x.amount [x.key.2.2.id]).run
        {w with fam := s} = .ok ((),m) ∧ w' = {m with fam := bondAfter m.fam x b} := by
  isi_ok [bond, common_ok, eligibleLane, readResult_ok]
  grind

theorem bond_within (a x) : (bond a x).Within Effects.transfers := by
  unfold bond; effects [common_within,readResult_within,transfer_within]

theorem bond_authority (a x) {w w' : World State} (h : (bond a x).run w = .ok ((),w')) :
    a = x.key.2.2 := ((bond_ok ..).mp h).2.1

theorem bond_conservation (a x) {w w' : World State} (h : (bond a x).run w = .ok ((),w')) :
    w'.ledger.supply = w.ledger.supply := (bond_within ..).supply_eq rfl rfl rfl h

isi "iroha.instruction.v1::staking::BondPublicLaneStake" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/staking.rs::impl Execute for BondPublicLaneStake",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn stake_context(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn finalize_validator_lifecycle(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn ensure_frozen_validator_binding_preserved(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn persist_share(",
    "crates/iroha_core/src/smartcontracts/isi/staking_effects.rs::pub(super) fn verify_transfer_plan(",
    "crates/iroha_core/src/smartcontracts/isi/staking_effects.rs::pub(super) fn validate_plan_context(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn execute_staking_bond_transfer(",
    "crates/iroha_core/src/smartcontracts/isi/staking_custody.rs::pub fn prepare_stake_custody_credit(",
    "crates/iroha_core/src/smartcontracts/isi/staking_custody.rs::fn prepare_change("]
  model := bond
  characterization := [bond_ok]
  effects := [bond_within]
  authority := [bond_authority]
  conservation := [bond_conservation]

structure FinalizeRequest where
  key : ShareKey
  id : Nat
  plan : Plan

structure Withdrawal where
  share : Share
  src : AssetKey
  dst : AssetKey
  request : Unbond

def originalWithdrawal (s : State) (l : Ledger) (x : FinalizeRequest) : Except Err Withdrawal := do
  let k := validatorKey x.key
  let src ← retained s l k
  let dst := {src with account := x.key.2.2}
  let v ← valAt s k
  check (!globalHold s v)
  let p ← policy s
  check (!laneHold s p v)
  let sh ← shareAt s x.key
  let u ← get (sh.pending.lookup x.id)
  check (canonicalPending x.id u)
  check (!(← s.sccp.blocked ⟨k,v.activation⟩ (some u.slashThrough)))
  -- The preflight borrows the same original row before taking its owned copy.
  let sh ← shareAt s x.key
  let u ← get (sh.pending.lookup x.id)
  check (canonicalPending x.id u)
  let release ← liabilityHeight s u.slashThrough
  check (s.height >= max u.liabilityRelease release)
  check (s.nowMs >= u.releaseAt)
  let spec ← get (l.spec src.definition)
  check (spec.admits u.amount) .spec
  let digest ← get (s.unbondHash u) .malformed
  verifyPlan s x.plan src dst u.amount (.unbond v.activation digest)
  return ⟨sh,src,dst,u⟩

def withdrawal (s : State) (l : Ledger) (x : FinalizeRequest) : Except Err Withdrawal := do
  let c ← originalWithdrawal s l x
  return {c with share := {c.share with pending := c.share.pending.filter (·.1 != x.id)}}

def finalizeUnbond (a : AccountId) (x : FinalizeRequest) : Prog State Unit := do
  let w ← view
  require (owner w.fam x.key.1) .policy
  require (a == x.key.2.2) .unauthorized
  let s ← readResult (lifecycle w.fam)
  setFam s
  let u ← readResult (withdrawal s w.ledger x)
  transfer .withdrawal a (validatorKey x.key) u.src u.dst u.request.amount [x.key.2.2.id,x.id]
  let m ← view
  let s' ← readResult (prune (storeShare m.fam x.key u.share))
  setFam s'

theorem finalize_ok (a x) (w w' : World State) :
    (finalizeUnbond a x).run w = .ok ((),w') ↔ owner w.fam x.key.1 ∧ a = x.key.2.2 ∧
    ∃ s u m out, lifecycle w.fam = .ok s ∧ withdrawal s w.ledger x = .ok u ∧
    (transfer .withdrawal a (validatorKey x.key) u.src u.dst u.request.amount [x.key.2.2.id,x.id]).run
      {w with fam := s} = .ok ((),m) ∧ prune (storeShare m.fam x.key u.share) = .ok out ∧
    w' = {m with fam := out} := by
  isi_ok [finalizeUnbond,readResult_ok]
  grind

theorem finalize_within (a x) : (finalizeUnbond a x).Within Effects.transfers := by
  unfold finalizeUnbond; effects [readResult_within,transfer_within]

theorem finalize_authority (a x) {w w' : World State} (h : (finalizeUnbond a x).run w = .ok ((),w')) :
    a = x.key.2.2 := ((finalize_ok ..).mp h).2.1

theorem finalize_conservation (a x) {w w' : World State} (h : (finalizeUnbond a x).run w = .ok ((),w')) :
    w'.ledger.supply = w.ledger.supply := (finalize_within ..).supply_eq rfl rfl rfl h

isi "iroha.instruction.v1::staking::FinalizePublicLaneUnbond" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/staking.rs::impl Execute for FinalizePublicLaneUnbond",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn finalize_validator_lifecycle(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn retained_stake_context(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn original_unbond_liability(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn sccp_liability_release(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn unbond_liability_release_height(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::pub(crate) fn ensure_canonical_pending_unbond(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn persist_share(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn prune_zero_custody_exited_validators(",
    "crates/iroha_core/src/smartcontracts/isi/staking_effects.rs::pub(super) fn verify_transfer_plan(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn execute_staking_unbond_transfer(",
    "crates/iroha_core/src/smartcontracts/isi/staking_custody.rs::pub fn prepare_stake_custody_debit("]
  model := finalizeUnbond
  characterization := [finalize_ok]
  effects := [finalize_within]
  authority := [finalize_authority]
  conservation := [finalize_conservation]

end Iroha.Isi.Finance.Staking
