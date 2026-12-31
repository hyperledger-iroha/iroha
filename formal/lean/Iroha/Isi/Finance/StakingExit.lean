import Iroha.Isi.Finance.StakingActivation

/-! Election timing and validator exit. Global Sumeragi uses authenticated interval boundaries.
A participant lane uses the committed epoch length. All overflow checks use the u64 ceiling. -/
namespace Iroha.Isi.Finance.Staking

def bounded (n : Nat) : Except Err Nat := do
  check (n <= u64max) .arithmetic
  return n

def eligibleHeight (s : State) (lane ready : Nat) (peer : Option Nat := none) : Except Err Nat := do
  let p ← get (← policy s)
  let len := p.epoch
  if lane != 0 then
    let endHeight ← bounded (((ready-1)/len + 1)*len)
    let first ← bounded (endHeight+len+1)
    if ready < endHeight then return first
    return ← bounded (first+len)
  let sched := s.schedule
  let c ← authenticatedEpoch s peer
  check (ready >= s.height)
  let nextEpoch ← bounded (c.index+1)
  let futureEpoch ← bounded (nextEpoch+1)
  let next := sched.preparations nextEpoch
  let future := sched.preparations futureEpoch
  if let some n := next then
    check (n.valid sched && c.valid &&
      (c.beacon != .pqV1 || (n.version == 1 && n.seats.keys.head?.bind sched.suite == some .mlDsa)) &&
      n.network == c.network && n.selectionEpoch+1 == c.index &&
      n.selectionHeight+1 == c.first && c.last+1 == n.first && c.generation+1 == n.generation &&
      sched.epochHash c == some n.previous)
  if let some f := future then
    check (f.valid sched)
    check (s.height == c.last && f.network == c.network && f.selectionHeight == c.last &&
      f.selectionEpoch == c.index && f.target == futureEpoch)
  let nlast ← match next, future with
    | some n, _ => pure n.last
    | none, some f => do check (f.first > 0); pure (f.first-1)
    | none, none => bounded (c.last+len)
  let flast ← match future with
    | some f => do check (nlast+1 == f.first); pure f.last
    | none => bounded (nlast+len)
  check (c.first > 0 && c.first <= c.last && c.last < nlast && nlast < flast &&
    ready >= c.first && len > 0)
  if ready < c.last then return ← bounded (nlast+1)
  let skipped := if ready < nlast then 0 else if ready < flast then 1 else (ready-flast)/len + 2
  bounded (flast+1+skipped*len)

def deactivate (v : Validator) (boundary : Nat) (retain : Bool) : Except Err Validator := do
  let v := {v with electionExit := v.electionExit.orElse (fun _ => some (max boundary v.activation))}
  if retain then return v
  if let some d := v.deactivation then
    check (d >= v.activation)
    return v
  let d := if v.status matches .pending _ then max boundary v.activation else boundary
  check (d >= v.activation)
  return {v with deactivation := some d}

def begunExit (s : State) (release : Nat) (v : Validator) : Except Err Validator := do
  match v.status with
    | .pending _ | .active | .awaitingReadiness _ | .slashed _ => pure {v with status := .exiting release}
    | .exiting atMs => do check (s.nowMs >= atMs); pure v
    | .exited => pure v

def exitAfter (s : State) (key : VKey) (release : Nat) (v : Validator) (boundary : Nat) :
    Except Err State := do
  let v ← begunExit s release v
  if v.status == .exited then return s
  let v ← deactivate v boundary (v.key.1 == 0)
  frozen s v
  prune (setValidator s key v)

/-- A committed release cannot be moved earlier. One nominal epoch past the unbonding delay
leaves room for inclusion and bounds how long a request can hold a finite registry slot. -/
def latestRelease (s : State) (m : MoneyPolicy) : Nat :=
  sat64 (s.nowMs + m.delayMs + s.epochBlocks * s.cadenceMs)

def exitValidator (a : AccountId) (key : VKey) (release : Nat) : Prog State Unit := do
  common key.1
  require (a == key.2) .unauthorized
  let w ← view
  require (release >= w.fam.nowMs) .policy
  let money ← readResult w.fam.monetary.read
  require (release <= latestRelease w.fam money) .policy
  let v ← readResult (valAt w.fam key)
  let boundary ← readResult (eligibleHeight w.fam key.1 w.fam.height)
  let out ← readResult (exitAfter w.fam key release v boundary)
  setFam out

theorem exit_ok (a key release) (w w' : World State) :
    (exitValidator a key release).run w = .ok ((),w') ↔ eligibleLane w.fam key.1 ∧
    a = key.2 ∧ w.fam.nowMs <= release ∧ ∃ money, w.fam.monetary.read = .ok money ∧
    release <= latestRelease w.fam money ∧ ∃ v boundary out, valAt w.fam key = .ok v ∧
    eligibleHeight w.fam key.1 w.fam.height = .ok boundary ∧
    exitAfter w.fam key release v boundary = .ok out ∧ w' = {w with fam := out} := by
  isi_ok [exitValidator, common_ok, eligibleLane, readResult_ok]

theorem exit_within (a key release) : (exitValidator a key release).Within Effects.tables := by
  unfold exitValidator; effects [common_within, readResult_within]

theorem exit_authority (a key release) {w w' : World State}
    (h : (exitValidator a key release).run w = .ok ((),w')) : a = key.2 :=
  ((exit_ok ..).mp h).2.1

/-- No accepted exit can hold its registry slot beyond the committed bound. -/
theorem exit_release_bounded (a key release) {w w' : World State}
    (h : (exitValidator a key release).run w = .ok ((),w')) :
    ∃ money, w.fam.monetary.read = .ok money ∧ w.fam.nowMs <= release ∧
      release <= latestRelease w.fam money := by
  obtain ⟨_,_,now,money,hm,hr,_⟩ := (exit_ok ..).mp h
  exact ⟨money,hm,now,hr⟩

isi "iroha.staking.exit_public_lane_validator" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/staking.rs::impl Execute for ExitPublicLaneValidator",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn authenticated_staking_epoch(",
    "crates/iroha_core/src/state/validator_committee.rs::pub fn current_authority(",
    "crates/iroha_data_model/src/sumeragi/epoch.rs::pub fn validate(&self) -> Result<(), String>",
    "crates/iroha_data_model/src/sumeragi/epoch.rs::pub fn validate_committee(",
    "crates/iroha_data_model/src/sumeragi/epoch/generation.rs::fn validate_roster<'a, I>(",
    "crates/iroha_data_model/src/sumeragi/epoch/generation.rs::fn validator_key(",
    "crates/iroha_data_model/src/sumeragi/epoch/authorization.rs::pub fn validate(&self) -> Result<(), ValidatorEpochAuthorizationErrorV1>",
    "crates/iroha_data_model/src/sumeragi/epoch/authorization.rs::fn validate_against_roster<'a, I>(",
    "crates/iroha_data_model/src/nexus/committee.rs::impl ValidatorCommitteePreparationV1 {",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn ensure_lane_allows_staking(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn ensure_canonical_staking_owner(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn ensure_validator_authority(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn ensure_bounded_release(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn ensure_public_lane_validator_record_matches_key(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn scheduled_validator_deactivation_height(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn validator_eligibility_height(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn next_unfrozen_election_height(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn global_eligibility_from_intervals(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn schedule_validator_deactivation(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn ensure_pq_opening_preserved(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn ensure_frozen_validator_binding_preserved(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn prune_zero_custody_exited_validators("]
  model := exitValidator
  characterization := [exit_ok]
  effects := [exit_within]
  authority := [exit_authority]
  invariant := [exit_release_bounded]

end Iroha.Isi.Finance.Staking
