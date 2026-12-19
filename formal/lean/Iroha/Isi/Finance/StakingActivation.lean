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

theorem activate_within (a key) : (activate a key).Within Effects.tables := by
  unfold activate; effects [common_within, readResult_within]

theorem activate_authority (a key) {w w' : World State}
    (h : (activate a key).run w = .ok ((),w')) :
    w.fam.genesis = true ∨ a = key.2 := ((activate_ok ..).mp h).2.1

isi "iroha.staking.activate_public_lane_validator" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/staking.rs::impl Execute for ActivatePublicLaneValidator",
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

structure Rebind where
  key : VKey
  peer : Nat
  signature : Nat

def consent (s : State) (x : Rebind) (v : Validator) : Bool :=
  match v.status with
  | .awaitingReadiness epoch =>
    x.key.1 == 0 && x.peer == v.peer && v.electionExit.isNone && v.deactivation.isNone &&
      (s.cancellations epoch).any fun (first,cutoff,missed) =>
        first > 1 && first <= s.height && v.activation <= first && missed.contains v.peer &&
        s.verifyRenewal s.network x.key.2 v.peer v.activation cutoff x.signature
  | _ => s.verifyRebind s.network x.key.1 x.key.2 x.peer v.activation v.peer x.signature

def rebindAfter (s : State) (x : Rebind) (v : Validator) : Except Err State := do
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

isi "iroha.staking.rebind_public_lane_validator_peer" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/staking.rs::impl Execute for RebindPublicLaneValidatorPeer",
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
    "crates/iroha_data_model/src/isi/staking.rs::pub fn renew_readiness(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn ensure_validator_peer_registered(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn ensure_frozen_validator_binding_preserved("]
  model := rebind
  characterization := [rebind_ok]
  effects := [rebind_within]
  authority := [rebind_authority]

end Iroha.Isi.Finance.Staking
