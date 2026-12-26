import Iroha.Isi.Finance.StakingFunded

/-! Validator registration, including the month roster, exited-tenure replacement, peer
binding, exact signed deposit, self share and delayed publication of prepared peer identity. -/
namespace Iroha.Isi.Finance.Staking

structure Registration where
  key : VKey
  peer : Nat
  stakeAccount : AccountId
  amount : Nat
  metadata : Nat
  plan : Plan

structure CandidateAdmission where
  activation : Nat
  prepared : Option ConsensusKey

/-- Original genesis may register the initial validators immediately. Every later
registration uses the earliest unfrozen election after its own key becomes ready. -/
def scheduledEligibility (s : State) (x : Registration) (ready : Nat) : Except Err Nat :=
  if bootstrap s then pure s.height else eligibleHeight s x.key.1 ready (some x.peer)

def capacity (s : State) (l : Ledger) (k : VKey) : Except Err Unit := do
  validateRewardsRegistry s l
  let some b ← s.rewards.active s.height | return ()
  let t ← earningMonth s.nowMs
  if s.catalogs.owner s.height b.lane != some k.1 then return ()
  let (period,ids) := (← s.rewards.service (b.coordinates,t)).getD (t,[])
  check (period == t)
  let keys := ((s.validators.map Prod.fst ++ s.rewards.originalChangedValidators).filter (·.1 == k.1)).eraseDups
  let roster ← keys.mapM (fun id => s.rewards.root b id.2)
  let id ← s.rewards.root b k.2
  check ((id :: (roster ++ ids)).eraseDups.length <= 4096)

def roleFor (lane : Lane) := if lane == 0 then 0 else 1

def registrationRows (s : State) (x : Registration) : Except Err Unit := do
  let replacing := (s.validators.lookup x.key).isSome
  let shares := s.shares.any fun (key,_) => validatorKey key == x.key
  if replacing then
    let old ← valAt s x.key
    check (old.status == .exited)
    check (old.deactivation.any fun d => old.activation <= d && d <= s.height)
    let p ← policy s
    check (!laneHold s p old)
    check (old.totalStake == 0 && old.selfStake == 0 && !shares)
    check (!(← s.sccp.blocked ⟨x.key,old.activation⟩ none))
  else check (!shares)
  let rows := s.validators.filter fun (k,v) => k == v.key && k.1 == x.key.1
  check ((rows.filter fun (k,_) => !replacing || k.2 != x.key.2).length < s.catalogs.maxValidators)
  check (!(rows.any fun (k,v) => k.2 != x.key.2 && v.peer == x.peer))

structure RegistrationEffect where
  validator : Validator
  src : AssetKey
  dst : AssetKey

def registrationDelta (s : State) (l : Ledger) (auth : Authz) (a : AccountId)
    (x : Registration) (ca : Option CandidateAdmission) : Except Err RegistrationEffect := do
  let h ← match ca with
    | some c => pure c.activation
    | none => scheduledEligibility s x s.height
  match ca.bind (·.prepared) with
  | some p => check (p.publicKey == x.peer && p.id.1 == roleFor x.key.1 && p.expiry.isNone && p.live h)
  | none => peerRegistered s x.key.1 x.peer h
  check (x.amount > 0)
  registrationTerms s x.metadata
  let m ← s.monetary.read
  networkAsset s l m.asset
  rewardIdentity s l x.stakeAccount
  if x.key.1 == 0 then check (x.amount >= (← admissionPolicy s).minSelf)
  let m ← s.monetary.read
  check (x.amount >= m.minimum)
  let sp ← get (l.spec m.asset)
  check (sp.admits x.amount) .spec
  registrationRows s x
  if ca.isNone && !bootstrap s then
    check (s.signatory a == some x.peer || auth.holds a ⟨"CanManagePeers",[]⟩) .unauthorized
  let v := (⟨x.key,x.peer,x.stakeAccount,x.amount,x.amount,x.metadata,.pending h,h,none,none⟩ : Validator)
  frozen s v
  let src := (⟨x.stakeAccount,m.asset,.global⟩ : AssetKey)
  let dst := {src with account := m.escrow}
  verifyPlan s x.plan src dst x.amount (.registration h)
  return ⟨v,src,dst⟩

def publishPeer (s : State) (ca : Option CandidateAdmission) : State := Id.run do
  let some p := ca.bind (·.prepared) | return s
  let old := s.indexByPk p.publicKey
  return {s with
    peers := s.peers ++ [p.publicKey]
    addedPeers := s.addedPeers ++ [p.publicKey]
    consensusKeys := Iroha.Isi.Asset.replace s.consensusKeys p.id (some p)
    keyIds := if s.keyIds.contains p.id then s.keyIds else s.keyIds ++ [p.id]
    indexByPk := Iroha.Isi.Asset.replace s.indexByPk p.publicKey (if old.contains p.id then old else old ++ [p.id])}

def publishRegistration (s : State) (x : Registration) (ca : Option CandidateAdmission)
    (r : RegistrationEffect) : State :=
  let rows := ((x.key,r.validator)::(s.validators.filter (·.1 != x.key))).mergeSort
    fun (k,_) (j,_) => k.1 < j.1 || (k.1 == j.1 && k.2.id <= j.2.id)
  let k : ShareKey := (x.key.1,x.key.2,x.stakeAccount)
  publishPeer (storeShare {s with validators := rows} k ⟨k,x.amount,[],0,[(r.validator.activation,x.amount)]⟩) ca

def registerWith (a : AccountId) (x : Registration) (ca : Option CandidateAdmission) : Prog State Unit := do
  common x.key.1
  let w ← view
  require (bootstrap w.fam || a == x.key.2) .unauthorized
  require (x.stakeAccount == x.key.2) .unauthorized
  let _ ← readResult (capacity w.fam w.ledger x.key)
  let s ← readResult (lifecycle w.fam)
  setFam s
  let r ← readResult (registrationDelta s w.ledger w.authz a x ca)
  transfer .deposit a x.key r.src r.dst x.amount [x.stakeAccount.id] (bootstrap w.fam)
  modifyFam fun m => publishRegistration m x ca r

def RegistrationGuards (a : AccountId) (x : Registration) (ca : Option CandidateAdmission)
    (w w' : World State) : Prop :=
  eligibleLane w.fam x.key.1 ∧ (bootstrap w.fam ∨ a = x.key.2) ∧ x.stakeAccount = x.key.2 ∧
  capacity w.fam w.ledger x.key = .ok () ∧ ∃ s r m,
    lifecycle w.fam = .ok s ∧ registrationDelta s w.ledger w.authz a x ca = .ok r ∧
    (transfer .deposit a x.key r.src r.dst x.amount [x.stakeAccount.id] (bootstrap w.fam)).run
      {w with fam := s} = .ok ((),m) ∧ w' = {m with fam := publishRegistration m.fam x ca r}

theorem registerWith_ok (a x ca) (w w' : World State) {u : Unit} :
    (registerWith a x ca).run w = .ok (u,w') ↔ RegistrationGuards a x ca w w' := by
  isi_ok [registerWith, RegistrationGuards, common_ok, eligibleLane, readResult_ok]
  grind

theorem registerWith_within (a x ca) : (registerWith a x ca).Within Effects.transfers := by
  unfold registerWith; effects [common_within, readResult_within, transfer_within]

def registerValidator (a : AccountId) (x : Registration) : Prog State Unit := registerWith a x none

theorem registerValidator_ok (a x) (w v : World State) :
    (registerValidator a x).run w = .ok ((),v) ↔ RegistrationGuards a x none w v := registerWith_ok ..

theorem registerValidator_within (a x) : (registerValidator a x).Within Effects.transfers := registerWith_within a x none

theorem registerValidator_authority (a x) {w v : World State}
    (h : (registerValidator a x).run w = .ok ((),v)) :
    (bootstrap w.fam ∨ a = x.key.2) ∧ x.stakeAccount = x.key.2 :=
  ⟨((registerValidator_ok ..).mp h).2.1,((registerValidator_ok ..).mp h).2.2.1⟩

theorem registrationDelta_identity {s : State} {l : Ledger} {z : Authz} {a : AccountId}
    {x : Registration} {ca : Option CandidateAdmission} {r : RegistrationEffect}
    (h : registrationDelta s l z a x ca = .ok r) : rewardIdentity s l x.stakeAccount = .ok () := by
  cases hr : rewardIdentity s l x.stakeAccount with
  | ok => rfl
  | error e =>
    simp only [registrationDelta, hr, bind, Except.bind] at h
    repeat' first | contradiction | split at h

/-- A validator registers only under the current owner of its reward identity. -/
theorem registerValidator_identity (a x) {w v : World State}
    (h : (registerValidator a x).run w = .ok ((),v)) :
    ∃ s, lifecycle w.fam = .ok s ∧ rewardIdentity s w.ledger x.key.2 = .ok () := by
  obtain ⟨_,_,same,_,s,_,_,hs,hd,_⟩ := (registerValidator_ok ..).mp h
  exact ⟨s,hs,same ▸ registrationDelta_identity hd⟩

theorem registerValidator_conservation (a x) {w v : World State}
    (h : (registerValidator a x).run w = .ok ((),v)) : v.ledger.supply = w.ledger.supply :=
  (registerValidator_within ..).supply_eq rfl rfl rfl h

isi "iroha.instruction.v1::staking::RegisterPublicLaneValidator" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/staking.rs::impl Execute for RegisterPublicLaneValidator",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn validator_eligibility_height(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn authenticated_staking_epoch(",
    "crates/iroha_core/src/state/validator_committee.rs::pub fn current_authority(",
    "crates/iroha_core/src/state/validator_committee.rs::pub(crate) fn voting_upgrade(",
    "crates/iroha_data_model/src/sumeragi/epoch/voting_upgrade.rs::pub fn admits_candidate(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn register_public_lane_validator(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn ensure_frozen_validator_binding_preserved(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn ensure_pq_opening_preserved(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn stake_context(",
    "crates/iroha_core/src/validation_fee_rewards/beneficiary.rs::pub fn ensure_current_owner(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn ensure_registration_minimum(",
    "crates/iroha_core/src/smartcontracts/isi/staking_delegation.rs::pub(super) fn admission_policy(",
    "crates/iroha_data_model/src/nexus/staking/delegation.rs::impl DelegationContract {",
    "crates/iroha_core/src/runtime/catalog/additions.rs::pub const STAKING_COMMISSION: Addition",
    "crates/iroha_core/src/runtime/catalog/single_rebind.rs::pub(crate) fn commission_only_registration(",
    "crates/iroha_core/src/runtime/catalog/single_rebind.rs::fn selected(",
    "crates/iroha_core/src/runtime/catalog/single_rebind.rs::fn checked_binding<'a>(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn ensure_peer_binding_authority(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn scheduled_validator_eligibility_height(",
    "crates/iroha_core/src/validation_fee_rewards/exposure.rs::pub fn ensure_validator_capacity(",
    "crates/iroha_core/src/smartcontracts/isi/staking_effects.rs::pub(super) fn verify_transfer_plan(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn execute_staking_bond_transfer("]
  model := registerValidator
  characterization := [registerValidator_ok]
  effects := [registerValidator_within]
  authority := [registerValidator_authority]
  conservation := [registerValidator_conservation]
  invariant := [registerValidator_identity]

end Iroha.Isi.Finance.Staking
