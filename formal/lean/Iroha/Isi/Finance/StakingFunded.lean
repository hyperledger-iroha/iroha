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
  check (p.expiry > 0 && p.amount > 0 && p.amount % nanoXor == 0 && p.src.definition == p.dst.definition &&
    p.src.scope == .global && p.dst.scope == .global && shape &&
    p.src == src && p.dst == dst && p.amount == q && p.pre == f)

def networkAsset (s : State) (l : Ledger) (d : AssetDefId) : Except Err Unit := do
  let n ← get (← policy s)
  check (d == n.xor)
  let sp ← get (l.spec d)
  check (sp.scale == some 9 && s.globalDefinition d)

def validateRewardsRegistry (s : State) (l : Ledger) : Except Err Unit := do
  let r := s.rewards
  let _ ← Oracle.Fee.active r.feeCodec r.feeState l (fun d => !s.globalDefinition d) s.height.toUInt64
  return ()

/-- `validation_fee_rewards::ensure_current_owner`. Recovery binds an identity to its successor for
good, so rewards of new stake under the old identity could never be claimed by its signer. An
account without a recovery record passes. -/
def rewardIdentity (s : State) (l : Ledger) (a : AccountId) : Except Err Unit := do
  validateRewardsRegistry s l
  let some b ← s.rewards.retained | return ()
  let original ← s.rewards.root b a
  if (← s.rewards.revisions (b.coordinates,original)).isNone then return ()
  let v ← s.rewards.authenticatedOwner b original
  check (v.account == a)

theorem stake_bind_ok {x : Except Err α} {f : α → Except Err β} {b : β} (h : (x >>= f) = .ok b) :
    ∃ a, x = .ok a ∧ f a = .ok b := by
  cases x with
  | error e => cases h
  | ok a => exact ⟨a,rfl,h⟩

/-- Once rewards have a recorded owner, only that owner passes. -/
theorem rewardIdentity_owner {s : State} {l : Ledger} {a original : AccountId} {b : Binding} {n : Nat}
    (h : rewardIdentity s l a = .ok ()) (policy : s.rewards.retained = .ok (some b))
    (root : s.rewards.root b a = .ok original)
    (recorded : s.rewards.revisions (b.coordinates,original) = .ok (some n)) :
    ∃ v, s.rewards.authenticatedOwner b original = .ok v ∧ v.account = a := by
  unfold rewardIdentity at h
  obtain ⟨_,_,h⟩ := stake_bind_ok h
  simp only [policy,root,recorded,Except.bind,bind,Option.isNone_some,Bool.false_eq_true,if_false] at h
  cases hv : s.rewards.authenticatedOwner b original with
  | error e => simp [hv,pure,Except.pure] at h
  | ok v => exact ⟨v,rfl,by simpa [hv,check,pure,Except.pure] using h⟩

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

/-- Check exact consent before consulting custody. Only a bounded contract
needs the held balance. Subtract active and pending self stake to leave
every nomination, including pending withdrawals, charged against its limit. -/
def admitNomination (s : State) (v : Validator) (x : BondRequest) : Except Err Unit := do
  let terms ← get (← delegationTerms s v.metadata)
  check ((← delegationTerms s x.metadata) == some terms)
  let some limit := terms.limit | return ()
  let (_,held) ← get (s.custody v.key)
  let delegated ← subQuantity held v.selfStake
  let own := s.shares.lookup (v.key.1,v.key.2,v.key.2)
  let pending := (own.map Share.pending).getD []
  let delegated ← pending.foldlM (init := delegated) fun z (_,u) => subQuantity z u.amount
  check ((← addQuantity delegated x.amount) <= limit * nanoXor)

/-- Changing the owner of new registrations alone cannot change admission
against an existing tenure. -/
theorem admitNomination_retains_contract (s : State) (v : Validator) (x : BondRequest)
    (selection : Option Bool) :
    admitNomination {s with commissionOnly := selection} v x = admitNomination s v x := by
  rfl

/-- Each retained assignment separates adjacent mature starts when it includes the
earlier start alone. Coalesce the newest remaining run of at least two starts. -/
def compactLots (s : State) (v : Validator) (lots : Lots) : Except Err Lots := do
  let p ← admissionPolicy s
  let through := s.height - p.horizon - p.delay - 1
  let mature := lots.takeWhile (·.1 <= through)
  let (newest,_) :: _ :: _ := mature.reverse | return lots
  let some (oldest,_) := lots.head? | return lots
  let tenure : Tenure := ⟨v.key,v.activation⟩
  let starts := mature.map Prod.fst
  let gaps := starts.zip (starts.drop 1)
  let protect := fun (gs : List (Nat × Nat)) (cut : Nat) =>
    gs.filter fun (a,b) => cut < a || b <= cut
  let gaps := s.obligations.foldl (init := gaps) fun gs c =>
    if oldest <= c.createdAt && c.createdAt < newest &&
       c.retains s.height p.horizon p.delay s.evidence s.accountHash tenure
    then protect gs c.createdAt else gs
  let gaps ← s.sccp.generations.foldlM (init := gaps) fun gs (id,g) => do
    if gs.isEmpty || !g.members.contains (some tenure) then return gs
    check (id == g.number && g.valid s.sccp.keyValid s.sccp.committeeHash) .malformed
    if g.height < oldest || g.height >= newest then return gs
    if g.liable s.sccp.currentGeneration s.sccp.clock then return protect gs g.height
    if ← s.sccp.pending g tenure then return protect gs g.height
    return gs
  let (left,last) :: previous := gaps.reverse | return lots
  let first := previous.foldl (init := left) fun start (a,b) => if b == start then a else start
  let merge := mature.filter fun (h,_) => first <= h && h <= last
  let amount ← merge.foldlM (init := 0) fun z (_,q) => addQuantity z q
  return lots.takeWhile (·.1 < first) ++ (last,amount) :: lots.dropWhile (·.1 <= last)

def depositLots (s : State) (v : Validator) (sh : Share) (amount : Nat) : Except Err Lots := do
  let first ← if s.genesis && s.emptyBlockHashes then pure s.height else bounded (s.height+1)
  let start := max first v.activation
  check (validLots sh.lots sh.bonded && start > 0 && amount > 0 && amount % nanoXor == 0)
  let lots ← if sh.lots.length >= 64 && (sh.lots.lookup start).isNone then
      compactLots s v sh.lots else pure sh.lots
  let added ← addQuantity ((lots.lookup start).getD 0) amount
  let rest := lots.filter (·.1 != start)
  check (rest.length < 64)
  return ((start,added)::rest).mergeSort (fun a b => a.1 <= b.1)

def bondDelta (s : State) (l : Ledger) (x : BondRequest) : Except Err BondDelta := do
  check (x.amount > 0)
  let m ← s.monetary.read
  networkAsset s l m.asset
  rewardIdentity s l x.key.2.2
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
      let count := (s.shares.filter fun (key,sh) => validatorKey key == k || validatorKey sh.key == k).length
      let reserve := x.key.2.2 != k.2 && (s.shares.lookup (k.1,k.2,k.2)).isNone
      check (count + reserve.toNat < min m.maxShares 256)
      pure ⟨x.key,0,[],0,[]⟩
  let bonded ← addQuantity sh.bonded x.amount
  if x.key.2.2 != k.2 then
    nominationFloor s bonded
    admitNomination s v x
  let lots ← depositLots s v sh x.amount
  verifyPlan s x.plan src dst x.amount (.bond v.activation v.peer)
  return ⟨src,dst,v,{sh with bonded, lots, metadata := x.metadata}⟩

def bondAfter (s : State) (x : BondRequest) (b : BondDelta) :=
  storeShare (setValidator s (validatorKey x.key) b.validator) x.key b.share

def bond (a : AccountId) (x : BondRequest) : Prog State Unit := do
  common x.key.1
  require (a == x.key.2.2) .unauthorized
  let w ← view
  let s ← readResult (lifecycle w.fam)
  setFam s
  let b ← readResult (bondDelta s w.ledger x)
  transfer .deposit a (validatorKey x.key) b.src b.dst x.amount [x.key.2.2.id]
  modifyFam fun m => bondAfter m x b

theorem bond_ok (a x) (w w' : World State) :
    (bond a x).run w = .ok ((),w') ↔ eligibleLane w.fam x.key.1 ∧ a = x.key.2.2 ∧
    ∃ s b m,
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

theorem bondDelta_identity {s : State} {l : Ledger} {x : BondRequest} {b : BondDelta}
    (h : bondDelta s l x = .ok b) : rewardIdentity s l x.key.2.2 = .ok () := by
  unfold bondDelta at h
  iterate 3 obtain ⟨_,_,h⟩ := stake_bind_ok h
  obtain ⟨⟨⟩,hr,_⟩ := stake_bind_ok h
  exact hr

/-- An account adds stake only while it owns its reward identity: if that identity has a recorded
owner, the owner is the signer. -/
theorem bond_identity (a x) {w w' : World State} (h : (bond a x).run w = .ok ((),w')) :
    ∃ s, lifecycle w.fam = .ok s ∧ rewardIdentity s w.ledger a = .ok () ∧
      ∀ b original n, s.rewards.retained = .ok (some b) → s.rewards.root b a = .ok original →
        s.rewards.revisions (b.coordinates,original) = .ok (some n) →
        ∃ v, s.rewards.authenticatedOwner b original = .ok v ∧ v.account = a := by
  obtain ⟨_,rfl,s,_,_,hs,hd,_⟩ := (bond_ok ..).mp h
  have current := bondDelta_identity hd
  exact ⟨s,hs,current,fun _ _ _ policy root recorded => rewardIdentity_owner current policy root recorded⟩

isi "iroha.instruction.v1::staking::BondPublicLaneStake" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/staking.rs::impl Execute for BondPublicLaneStake",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn stake_context(",
    "crates/iroha_core/src/validation_fee_rewards/beneficiary.rs::pub fn ensure_current_owner(",
    "crates/iroha_core/src/validation_fee_rewards/beneficiary.rs::pub(super) fn owner_in_world(",
    "crates/iroha_core/src/validation_fee.rs::pub(crate) fn retained_payout_custody_binding(",
    "crates/iroha_core/src/smartcontracts/isi/staking_delegation.rs::pub(super) fn ensure_accepts_bonds(",
    "crates/iroha_core/src/smartcontracts/isi/staking_delegation.rs::pub(super) fn check_new_share_capacity(",
    "crates/iroha_core/src/smartcontracts/isi/staking_delegation.rs::pub(super) fn check_floor(",
    "crates/iroha_core/src/smartcontracts/isi/staking_delegation.rs::pub(super) fn check_minimum(",
    "crates/iroha_core/src/smartcontracts/isi/staking_delegation.rs::pub(super) fn admit(",
    "crates/iroha_core/src/smartcontracts/isi/staking_delegation.rs::pub(super) fn registered_terms(",
    "crates/iroha_core/src/smartcontracts/isi/staking_delegation.rs::pub(super) fn check_capacity(",
    "crates/iroha_data_model/src/nexus/staking/delegation.rs::impl DelegationContract {",
    "crates/iroha_core/src/smartcontracts/isi/staking_delegation.rs::pub(super) fn deposit(",
    "crates/iroha_core/src/smartcontracts/isi/staking_delegation.rs::fn compact_mature_lots(",
    "crates/iroha_core/src/sumeragi/lanes/custody.rs::pub(crate) fn retained_stake_cuts(",
    "crates/iroha_core/src/sumeragi/lanes/custody.rs::fn retains_stake(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/liability.rs::pub(crate) fn scan_stake_cuts<'a>(",
    "crates/iroha_data_model/src/nexus/staking/lots.rs::pub fn add_bonded_lot(",
    "crates/iroha_data_model/src/nexus/staking/lots.rs::pub fn coalesce_bonded_lots(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn finalize_validator_lifecycle(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn ensure_pq_opening_preserved(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn ensure_frozen_validator_binding_preserved(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn persist_share(",
    "crates/iroha_core/src/smartcontracts/isi/staking_effects.rs::pub(super) fn verify_transfer_plan(",
    "crates/iroha_data_model/src/nexus/staking.rs::pub fn has_canonical_shape(&self)",
    "crates/iroha_core/src/smartcontracts/isi/staking_effects.rs::pub(super) fn validate_plan_context(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn execute_staking_bond_transfer(",
    "crates/iroha_core/src/smartcontracts/isi/staking_custody.rs::pub fn prepare_stake_custody_credit(",
    "crates/iroha_core/src/smartcontracts/isi/staking_custody.rs::fn prepare_change("]
  model := bond
  characterization := [bond_ok]
  effects := [bond_within]
  authority := [bond_authority]
  conservation := [bond_conservation]
  invariant := [bond_identity]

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
  check (x.key.2.2 != k.2 || !globalHold s v)
  let p ← policy s
  check (x.key.2.2 != k.2 || !laneHold s p v)
  let sh ← shareAt s x.key
  let u ← get (sh.pending.lookup x.id)
  check (canonicalPending x.id u)
  let (first,_) ← get u.lots.head? .malformed
  check (x.key.2.2 == k.2 || !(s.obligations.any fun c =>
    first <= c.createdAt && c.createdAt <= u.slashThrough &&
    c.retains s.height (p.map (·.horizon) |>.getD 0) (p.map (·.delay) |>.getD 0)
      s.evidence s.accountHash ⟨k,v.activation⟩))
  check (first >= v.activation) .malformed
  check (!(← s.sccp.blocked ⟨k,v.activation⟩ (some (first,u.slashThrough))))
  -- The preflight and transfer borrow the same original request. Only a
  -- successful transfer publishes the filtered pending map via storeShare.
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
  let s ← readResult (lifecycle w.fam)
  require (a == x.key.2.2 || operatorRefund s a x.key) .unauthorized
  setFam s
  let u ← readResult (withdrawal s w.ledger x)
  transfer .withdrawal a (validatorKey x.key) u.src u.dst u.request.amount [x.key.2.2.id,x.id]
  let m ← view
  let s' ← readResult (prune (storeShare m.fam x.key u.share))
  setFam s'

theorem finalize_ok (a x) (w w' : World State) :
    (finalizeUnbond a x).run w = .ok ((),w') ↔ owner w.fam x.key.1 ∧
    ∃ s, lifecycle w.fam = .ok s ∧ (a = x.key.2.2 ∨ operatorRefund s a x.key) ∧
    ∃ u m out, withdrawal s w.ledger x = .ok u ∧
    (transfer .withdrawal a (validatorKey x.key) u.src u.dst u.request.amount [x.key.2.2.id,x.id]).run
      {w with fam := s} = .ok ((),m) ∧ prune (storeShare m.fam x.key u.share) = .ok out ∧
    w' = {m with fam := out} := by
  isi_ok [finalizeUnbond,readResult_ok]
  grind

theorem finalize_within (a x) : (finalizeUnbond a x).Within Effects.transfers := by
  unfold finalizeUnbond; effects [readResult_within,transfer_within]

theorem finalize_authority (a x) {w w' : World State} (h : (finalizeUnbond a x).run w = .ok ((),w')) :
    ∃ s, lifecycle w.fam = .ok s ∧ (a = x.key.2.2 ∨ operatorRefund s a x.key) := by
  obtain ⟨_,s,hs,ha,_⟩ := (finalize_ok ..).mp h
  exact ⟨s,hs,ha⟩

theorem finalize_conservation (a x) {w w' : World State} (h : (finalizeUnbond a x).run w = .ok ((),w')) :
    w'.ledger.supply = w.ledger.supply := (finalize_within ..).supply_eq rfl rfl rfl h

isi "iroha.instruction.v1::staking::FinalizePublicLaneUnbond" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/staking.rs::impl Execute for FinalizePublicLaneUnbond",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn finalize_validator_lifecycle(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn retained_stake_context(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn original_unbond_liability(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn sccp_liability_release(",
    "crates/iroha_core/src/sumeragi/lanes/custody.rs::pub(crate) fn retains_nomination(",
    "crates/iroha_core/src/smartcontracts/isi/staking_delegation.rs::pub(in crate::smartcontracts::isi) fn operator_refund(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn unbond_liability_release_height(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::pub(crate) fn ensure_canonical_pending_unbond(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn prune_zero_custody_exited_validators(",
    "crates/iroha_core/src/smartcontracts/isi/staking_effects.rs::pub(super) fn verify_transfer_plan(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn execute_staking_unbond_transfer(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl norito::NoritoSchema for StakingUnbondBindingRef",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl norito::core::SerializePayload for StakingUnbondBindingRef",
    "crates/iroha_core/src/smartcontracts/isi/staking_custody.rs::pub fn prepare_stake_custody_debit("]
  model := finalizeUnbond
  characterization := [finalize_ok]
  effects := [finalize_within]
  authority := [finalize_authority]
  conservation := [finalize_conservation]

end Iroha.Isi.Finance.Staking
