import Iroha.Isi.Finance.StakingState

/-! Activation and peer binding. The whole-table lifecycle pass precedes the target lookup.
Status counters and log/telemetry messages are observational. -/
namespace Iroha.Isi.Finance.Staking

def readResult (x : Except Err α) : Prog σ α :=
  match x with | .ok a => pure a | .error e => fail e

theorem readResult_ok (x : Except Err α) (a : α) (w w' : World σ) :
    (readResult x).run w = .ok (a,w') ↔ x = .ok a ∧ w' = w := by
  cases x <;> simp [readResult, eq_comm]

theorem readResult_within (x : Except Err α) (c : Effects) :
    (readResult (σ := σ) x).Within c := by cases x <;> unfold readResult <;> effects

def common (l : Lane) : Prog State Unit := do
  let w ← view
  let r ← expect (w.fam.catalogs.row l) .policy
  require (w.fam.catalogs.active w.fam.height r) .policy
  require (w.fam.catalogs.elected r) .policy
  require (owner w.fam l) .policy

theorem common_ok (l : Lane) (w w' : World State) {u : Unit} :
    (common l).run w = .ok (u,w') ↔
      (∃ r, w.fam.catalogs.row l = some r ∧ w.fam.catalogs.active w.fam.height r ∧
        w.fam.catalogs.elected r) ∧ owner w.fam l ∧ w' = w := by
  isi_ok [common]
  grind

theorem common_within (l : Lane) (c : Effects) : (common l).Within c := by unfold common; effects

/-- The model retains the idempotent already-active branch. -/
def activateAfter (s : State) (key : VKey) (v : Validator) : Except Err State := do
  checkPeerSuite s key.1 v.peer
  peerRegistered s key.1 v.peer v.activation
  match v.status with
  | .pending atHeight =>
    check (s.height >= atHeight)
    check (v.activation == atHeight)
    check v.deactivation.isNone
    return setValidator s key {v with status := .active}
  | .active => return s
  | _ => throw .policy

def activate (a : AccountId) (key : VKey) : Prog State Unit := do
  common key.1
  let w ← view
  require (w.fam.genesis || a == key.2) .unauthorized
  let s ← readResult (lifecycle w.fam)
  let v ← readResult (valAt s key)
  let out ← readResult (activateAfter s key v)
  setFam out

def eligibleLane (s : State) (l : Lane) : Prop :=
  (∃ r, s.catalogs.row l = some r ∧ s.catalogs.active s.height r ∧ s.catalogs.elected r) ∧ owner s l

theorem activate_ok (a key) (w w' : World State) :
    (activate a key).run w = .ok ((),w') ↔ eligibleLane w.fam key.1 ∧
      (w.fam.genesis = true ∨ a = key.2) ∧ ∃ s v out, lifecycle w.fam = .ok s ∧
      valAt s key = .ok v ∧ activateAfter s key v = .ok out ∧ w' = {w with fam := out} := by
  isi_ok [activate, common_ok, eligibleLane, readResult_ok]

theorem exceptBindOk (c : Except Err α) (f : α → Except Err β) (b : β) :
    (c >>= f) = .ok b ↔ ∃ a, c = .ok a ∧ f a = .ok b := by
  cases c <;> simp [Bind.bind, Except.bind]

/-- Rechecking the incumbent suite also applies to an already active validator. -/
theorem activate_suite {a key} {w w' : World State}
    (h : (activate a key).run w = .ok ((),w')) :
    ∃ s v, lifecycle w.fam = .ok s ∧ valAt s key = .ok v ∧ checkPeerSuite s key.1 v.peer = .ok () := by
  obtain ⟨_, _, s, v, out, hs, hv, done, _⟩ := (activate_ok ..).mp h
  simp only [activateAfter, exceptBindOk] at done
  exact ⟨s, v, hs, hv, done.choose_spec.1⟩

theorem activate_within (a key) : (activate a key).Within Effects.tables := by
  unfold activate; effects [common_within, readResult_within]

theorem activate_authority (a key) {w w' : World State}
    (h : (activate a key).run w = .ok ((),w')) :
    w.fam.genesis = true ∨ a = key.2 := ((activate_ok ..).mp h).2.1

isi "iroha.staking.activate_public_lane_validator" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/staking.rs::impl Execute for ActivatePublicLaneValidator",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn ensure_staking_peer_suite(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn authenticated_staking_epoch(",
    "crates/iroha_core/src/state/validator_committee.rs::pub fn current_authority(",
    "crates/iroha_core/src/state/validator_committee.rs::pub(crate) fn voting_upgrade(",
    "crates/iroha_data_model/src/sumeragi/epoch/voting_upgrade.rs::pub fn admits_candidate(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn ensure_lane_allows_staking(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn ensure_canonical_staking_owner(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn ensure_validator_authority(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn finalize_validator_lifecycle(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn finalize_pending_activations(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::pub(crate) fn promote_pending_validator(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn finalize_released_exits(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn prune_zero_custody_exited_validators(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn ensure_validator_peer_registered(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn ensure_public_lane_validator_record_matches_key(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/liability.rs::pub fn release_blocker<'a>(",
    "crates/iroha_core/src/sumeragi/lanes/custody.rs::pub fn retains_registration_with_parameters("]
  model := activate
  characterization := [activate_ok]
  effects := [activate_within]
  authority := [activate_authority]
  invariant := [activate_suite]

structure Rebind where
  key : VKey
  peer : Nat
  signature : Nat

/-- A PQ cancellation challenges every seat, even when there is no threshold
transcript. The signed outcome chooses which proof list counts. -/
def Readiness.missed (r : Readiness) (committee : List Nat) (peer : Nat) : Bool :=
  r.outcome.any fun (decision, beacon) =>
    decision == .cancel && (committee.findIdx? (· == peer)).any fun index =>
      if beacon == .pqV1 then !r.pq.contains index
      else r.credentials && !r.threshold.contains index

def renewalHash (s : State) (v : Validator) (epoch : Nat) : Option Nat := do
  let p ← s.schedule.preparations epoch
  let r ← s.readiness epoch
  guard (v.key.1 == 0 && v.electionExit.isNone && v.deactivation.isNone &&
    p.target == epoch && v.activation <= p.first && r.missed p.seats.keys v.peer)
  guard (1 < p.first && p.first <= s.height)
  s.cutoffHash (p.first - 1)

def consent (s : State) (x : Rebind) (v : Validator) : Bool :=
  match v.status with
  | .awaitingReadiness epoch =>
    x.peer == v.peer && (renewalHash s v epoch).any fun cutoff =>
      s.verifyRenewal s.network x.key.2 v.peer v.activation cutoff x.signature
  | _ => s.verifyRebind s.network x.key.1 x.key.2 x.peer v.activation v.peer x.signature

theorem renewal_requires_missed_readiness {s x v epoch}
    (h : consent s x v) (status : v.status = .awaitingReadiness epoch) :
    x.peer = v.peer ∧ ∃ p r hash, s.schedule.preparations epoch = some p ∧
      s.readiness epoch = some r ∧ p.target = epoch ∧ r.missed p.seats.keys v.peer ∧
      s.cutoffHash (p.first - 1) = some hash ∧
      s.verifyRenewal s.network x.key.2 v.peer v.activation hash x.signature := by
  simp only [consent, status, Bool.and_eq_true, beq_iff_eq, Option.any_eq_true] at h
  obtain ⟨same,hash,found,sig⟩ := h
  simp only [renewalHash, Option.bind_eq_bind, Option.bind_eq_some_iff] at found
  obtain ⟨p,hp,r,hr,_,hg,_,_,hc⟩ := found
  simp [guard] at hg
  obtain ⟨_,_,_,target,_,missed⟩ := hg
  exact ⟨same,p,r,hash,hp,hr,target,missed,hc,sig⟩

def rebindAfter (s : State) (x : Rebind) (v : Validator) : Except Err State := do
  checkPeerSuite s x.key.1 x.peer
  if v.peer == x.peer then
    check (consent s x v) .verification
    return if v.status matches .awaitingReadiness _ then
      setValidator s x.key {v with status := .active} else s
  check (s.genesis || sat64 (s.height + 1) < v.activation)
  check (v.status matches .pending _)
  peerRegistered s x.key.1 x.peer v.activation
  check (!(s.validators.any fun (k,r) => k == r.key && k.1 == x.key.1 &&
    k.2 != x.key.2 && r.peer == x.peer))
  check (consent s x v) .verification
  let replacement := {v with peer := x.peer}
  frozen s replacement
  return setValidator s x.key replacement

def rebind (a : AccountId) (x : Rebind) : Prog State Unit := do
  common x.key.1
  require (a == x.key.2) .unauthorized
  let w ← view
  let s ← readResult (lifecycle w.fam)
  let v ← readResult (valAt s x.key)
  let out ← readResult (rebindAfter s x v)
  setFam out

theorem rebind_ok (a x) (w w' : World State) :
    (rebind a x).run w = .ok ((),w') ↔ eligibleLane w.fam x.key.1 ∧ a = x.key.2 ∧
      ∃ s v out, lifecycle w.fam = .ok s ∧ valAt s x.key = .ok v ∧
      rebindAfter s x v = .ok out ∧ w' = {w with fam := out} := by
  isi_ok [rebind, common_ok, eligibleLane, readResult_ok]

theorem rebind_within (a x) : (rebind a x).Within Effects.tables := by
  unfold rebind; effects [common_within, readResult_within]

theorem rebind_authority (a x) {w w' : World State}
    (h : (rebind a x).run w = .ok ((),w')) : a = x.key.2 := ((rebind_ok ..).mp h).2.1

/-- Even a same-peer renewal rechecks the signing suite. The owner and peer must
authenticate a cancellation against the original cutoff to restore eligibility. -/
theorem rebind_suite_and_renewal {a x} {w w' : World State}
    (h : (rebind a x).run w = .ok ((),w')) :
    ∃ s v, lifecycle w.fam = .ok s ∧ valAt s x.key = .ok v ∧ checkPeerSuite s x.key.1 x.peer = .ok () ∧
    ∀ epoch, v.status = .awaitingReadiness epoch →
      x.peer = v.peer ∧ ∃ p r hash, s.schedule.preparations epoch = some p ∧
        s.readiness epoch = some r ∧ p.target = epoch ∧ r.missed p.seats.keys v.peer ∧
        s.cutoffHash (p.first - 1) = some hash ∧
        s.verifyRenewal s.network x.key.2 v.peer v.activation hash x.signature := by
  obtain ⟨_, _, s, v, out, hs, hv, done, _⟩ := (rebind_ok ..).mp h
  simp only [rebindAfter, exceptBindOk] at done
  obtain ⟨_, suite, rest⟩ := done
  refine ⟨s, v, hs, hv, suite, ?_⟩
  intro epoch status
  apply renewal_requires_missed_readiness _ status
  split at rest
  · simp only [exceptBindOk] at rest
    simpa [check] using rest.choose_spec.1
  · simp [status, exceptBindOk, check] at rest

isi "iroha.staking.rebind_public_lane_validator_peer" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/staking.rs::impl Execute for RebindPublicLaneValidatorPeer",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn ensure_staking_peer_suite(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn authenticated_staking_epoch(",
    "crates/iroha_core/src/state/validator_committee.rs::pub fn current_authority(",
    "crates/iroha_core/src/state/validator_committee.rs::pub(crate) fn voting_upgrade(",
    "crates/iroha_data_model/src/sumeragi/epoch/voting_upgrade.rs::pub fn admits_candidate(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn ensure_lane_allows_staking(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn ensure_canonical_staking_owner(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn ensure_validator_authority(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn finalize_validator_lifecycle(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn finalize_pending_activations(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn finalize_released_exits(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn prune_zero_custody_exited_validators(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn verify_rebind_peer_consent(",
    "crates/iroha_core/src/state/validator_committee.rs::pub(crate) fn readiness_cutoff_height(",
    "crates/iroha_core/src/sumeragi/epoch_election.rs::pub(crate) fn missed_readiness(",
    "crates/iroha_core/src/sumeragi/epoch_election.rs::fn missing_seat_proof(",
    "crates/iroha_data_model/src/isi/staking.rs::pub fn renew_readiness(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn ensure_validator_peer_registered(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn ensure_pq_opening_preserved(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn ensure_frozen_validator_binding_preserved("]
  model := rebind
  characterization := [rebind_ok]
  effects := [rebind_within]
  authority := [rebind_authority]
  invariant := [rebind_suite_and_renewal]

end Iroha.Isi.Finance.Staking
