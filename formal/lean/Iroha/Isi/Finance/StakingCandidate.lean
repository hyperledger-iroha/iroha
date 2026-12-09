import Iroha.Isi.Finance.StakingRegistration

/-! Candidate admission binds peer consent to the exact registration and unfrozen tenure. -/
namespace Iroha.Isi.Finance.Staking

structure Candidate where
  registration : Registration
  activation : Nat
  pop : Nat
  signature : Nat

def Precondition.fields : Precondition → List Nat
  | .registration h => [0,h]
  | .bond h peer => [1,h,peer]
  | .unbond h hash => [2,h,hash]
  | .slash h n => [3,h,n]

def registrationFields (x : Registration) :=
  let p := x.plan
  [x.key.1,x.key.2.id,x.peer,x.stakeAccount.id,x.amount,x.metadata,
    if p.network.isSome then 1 else 0,p.network.getD 0,p.expiry] ++
    Iroha.Isi.Asset.Numeric.tokenKey p.src ++ Iroha.Isi.Asset.Numeric.tokenKey p.dst ++ [p.amount] ++ p.pre.fields

def preparePeer (s : State) (x : Candidate) (atHeight : Nat) : Except Err ConsensusKey := do
  let peer := x.registration.peer
  check (s.blsBatchLimit > 0)
  check (s.blsNormal peer && s.verifyPop peer x.pop) .verification
  let expected := if s.genesis then s.height else sat64 (s.height+s.keyLead)
  check (s.height <= atHeight && atHeight == expected)
  let role := roleFor x.registration.key.1
  let id : KeyId := (role,s.deriveKeyId role peer)
  check ((s.indexByPk peer).all (· == id))
  check ((s.consensusKeys id).all (·.publicKey == peer))
  check (atHeight >= sat64 (s.height+s.keyLead) || (s.genesis && atHeight == s.height))
  check (s.allowedBls && s.verifyPop peer x.pop) .verification
  return ⟨id,peer,none,atHeight,false,some x.pop,atHeight > s.height,none⟩

def candidateAdmission (s : State) (x : Candidate) : Except Err CandidateAdmission := do
  let r := x.registration
  let _ ← get (← policy s)
  let registered := s.peers.contains r.peer
  let ready ← if registered || s.genesis then pure s.height else bounded (s.height+s.keyLead)
  let h ← if bootstrap s then pure s.height else eligibleHeight s r.key.1 ready
  check (h == x.activation)
  check (s.verifyPop r.peer x.pop) .verification
  check (s.verifyRegistration r.peer s.network (registrationFields r) h x.signature) .verification
  if registered then
    peerRegistered s r.key.1 r.peer h
    check (s.keyIds.any fun id => (s.consensusKeys id).any fun key =>
      key.id == id && id.1 == roleFor r.key.1 && key.publicKey == r.peer &&
      key.pop == some x.pop && key.expiry.isNone && key.live s.height && key.live h)
    return ⟨h,none⟩
  let p ← preparePeer s x ready
  return ⟨h,some p⟩

def registerCandidate (a : AccountId) (x : Candidate) : Prog State Unit := do
  let r := x.registration
  common r.key.1
  require (a == r.key.2) .unauthorized
  require (r.stakeAccount == r.key.2) .unauthorized
  let w ← view
  let ca ← readResult (candidateAdmission w.fam x)
  registerWith a r (some ca)

theorem registerCandidate_ok (a x) (w w' : World State) :
    (registerCandidate a x).run w = .ok ((),w') ↔ eligibleLane w.fam x.registration.key.1 ∧
    a = x.registration.key.2 ∧ x.registration.stakeAccount = x.registration.key.2 ∧
    ∃ ca, candidateAdmission w.fam x = .ok ca ∧ RegistrationGuards a x.registration (some ca) w w' := by
  isi_ok [registerCandidate, eligibleLane, common_ok, readResult_ok, registerWith_ok]

theorem registerCandidate_within (a x) : (registerCandidate a x).Within Effects.transfers := by
  unfold registerCandidate; effects [common_within,readResult_within,registerWith_within]

theorem registerCandidate_authority (a x) {w v : World State}
    (h : (registerCandidate a x).run w = .ok ((),v)) : a = x.registration.key.2 :=
  ((registerCandidate_ok ..).mp h).2.1

theorem registerCandidate_conservation (a x) {w v : World State}
    (h : (registerCandidate a x).run w = .ok ((),v)) : v.ledger.supply = w.ledger.supply :=
  (registerCandidate_within ..).supply_eq rfl rfl rfl h

isi "iroha.staking.register_public_lane_candidate" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/staking.rs::impl Execute for RegisterPublicLaneCandidate",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn register_public_lane_validator(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::pub(crate) fn prepare_peer_identity_with_pop(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn validate_consensus_key_record(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::pub(crate) fn commit_peer_identity_with_pop(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn upsert_consensus_key(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn validator_eligibility_height(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn ensure_validator_peer_registered("]
  model := registerCandidate
  characterization := [registerCandidate_ok]
  effects := [registerCandidate_within]
  authority := [registerCandidate_authority]
  conservation := [registerCandidate_conservation]

end Iroha.Isi.Finance.Staking
