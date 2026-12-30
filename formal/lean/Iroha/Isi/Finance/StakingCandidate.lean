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

/-- Only a global validator candidate may use an unlisted suite. The authenticated
epoch admits the incumbent suite or the target of an open voting order. This is a
local check for this registration and does not change the committed list. -/
def candidateSuiteAllowed (s : State) (lane : Lane) (peer : Nat) (suite : VotingUpgrade.Suite) : Bool :=
  s.allowedSuites.contains suite ||
    (roleFor lane == 0 && (authenticatedEpoch s (some peer)).isOk)

theorem unlisted_candidate_requires_epoch (s : State) (lane : Lane) (peer : Nat) (suite : VotingUpgrade.Suite)
    (unlisted : s.allowedSuites.contains suite = false) :
    candidateSuiteAllowed s lane peer suite = true ↔
      lane = 0 ∧ (authenticatedEpoch s (some peer)).isOk = true := by
  rw [candidateSuiteAllowed, unlisted]
  by_cases h : lane = 0 <;> simp [roleFor, h]

def preparePeer (s : State) (x : Candidate) (atHeight : Nat) : Except Err ConsensusKey := do
  let peer := x.registration.peer
  let suite ← get (s.schedule.suite peer) .malformed
  check (suite != .bls || s.blsBatchLimit > 0)
  check (s.schedule.possession peer x.pop) .verification
  let expected := if s.genesis then s.height else sat64 (s.height+s.keyLead)
  check (s.height <= atHeight && atHeight == expected)
  let role := roleFor x.registration.key.1
  let id : KeyId := (role,s.deriveKeyId role peer)
  check ((s.indexByPk peer).all (· == id))
  check ((s.consensusKeys id).all (·.publicKey == peer))
  check (atHeight >= sat64 (s.height+s.keyLead) || (s.genesis && atHeight == s.height))
  check (candidateSuiteAllowed s x.registration.key.1 peer suite &&
    s.schedule.possession peer x.pop) .verification
  return ⟨id,peer,none,atHeight,false,some x.pop,atHeight > s.height,none⟩

def candidateAdmission (s : State) (x : Candidate) : Except Err CandidateAdmission := do
  let r := x.registration
  let _ ← get (← policy s)
  let registered := s.peers.contains r.peer
  let ready ← if registered || s.genesis then pure s.height else bounded (s.height+s.keyLead)
  let h ← scheduledEligibility s r ready
  check (h == x.activation)
  check (s.schedule.possession r.peer x.pop) .verification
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

/-- Consent to a specific registration cannot by itself authorize a foreign
signing suite. Successful admission also requires an open order for that epoch. -/
theorem registerCandidate_foreign_suite {w v : World State} {a x epoch incumbent candidate}
    (accepted : (registerCandidate a x).run w = .ok ((),v))
    (global : x.registration.key.1 = 0) (later : bootstrap w.fam = false)
    (current : w.fam.schedule.current w.fam.network = .ok (epoch,incumbent))
    (key : w.fam.schedule.suite x.registration.peer = some candidate) (other : candidate ≠ incumbent) :
    ∃ order, w.fam.schedule.votingUpgrade = .ok (some order) ∧ order.valid = true ∧
      order.network = epoch.network ∧ epoch.index ≤ order.selectionEpoch ∧
      incumbent = .bls ∧ candidate = .mlDsa := by
  obtain ⟨_, _, _, _, admission, _⟩ := (registerCandidate_ok ..).mp accepted
  have hs : ∃ ready h, scheduledEligibility w.fam x.registration ready = .ok h := by
    simp only [candidateAdmission, exceptBindOk] at admission
    obtain ⟨_, _, _, _, rest⟩ := admission
    split at rest <;> simp only [exceptBindOk] at rest <;>
      obtain ⟨ready, _, h, scheduled, _⟩ := rest <;> exact ⟨ready, h, scheduled⟩
  obtain ⟨_, _, scheduled⟩ := hs
  simp only [scheduledEligibility, later, Bool.false_eq_true, ↓reduceIte, eligibleHeight,
    global, bne_self_eq_false, exceptBindOk] at scheduled
  obtain ⟨_, _, _, _, _, _, _, admitted, _⟩ := scheduled
  exact foreign_suite_requires_order current key other admitted

isi "iroha.staking.register_public_lane_candidate" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/staking.rs::impl Execute for RegisterPublicLaneCandidate",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn scheduled_validator_eligibility_height(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn authenticated_staking_epoch(",
    "crates/iroha_core/src/state/validator_committee.rs::pub fn current_authority(",
    "crates/iroha_core/src/state/validator_committee.rs::pub(crate) fn voting_upgrade(",
    "crates/iroha_data_model/src/sumeragi/epoch/voting_upgrade.rs::pub fn admits_candidate(",
    "crates/iroha_crypto/src/consensus_signatures.rs::pub fn consensus_pop_verify(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn register_public_lane_validator(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn ensure_frozen_validator_binding_preserved(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn ensure_pq_opening_preserved(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::pub(crate) fn prepare_staking_peer_identity_with_pop(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn staking_admitted_algorithm(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::pub(super) fn staking_admits_peer(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn prepare_peer_identity(",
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
  property := [registerCandidate_foreign_suite]

end Iroha.Isi.Finance.Staking
