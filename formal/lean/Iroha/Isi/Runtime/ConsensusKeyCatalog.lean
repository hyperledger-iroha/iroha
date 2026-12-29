import Iroha.Isi.Runtime.ConsensusKeyReturn

/-! Catalog entries of the consensus-key lifecycle and of committee peer registration. -/

namespace Iroha.Isi.Runtime.ConsensusKeys

isi "consensus::RegisterConsensusKey" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for consensus_keys::RegisterConsensusKey {",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_can_manage_consensus_keys(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn prepare_consensus_key_registration(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn validate_consensus_key_record(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn commit_consensus_key_registration(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn upsert_consensus_key("]
  model := register
  characterization := [register_ok]
  effects := [register_within]
  authority := [register_authority]
  invariant := [register_sound, register_keeps_disabled]
  property := [register_window, register_returns_counterexample]

isi "consensus::RotateConsensusKey" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for consensus_keys::RotateConsensusKey {",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn load_prev_record_for_rotation(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_consensus_key_not_bound_to_retained_validator(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn validate_consensus_key_record(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn validate_rotation_pair(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn enforce_rotation_overlap(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_rotation_target_unique(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn apply_consensus_key_rotation("]
  model := rotate
  characterization := [rotate_ok]
  effects := [rotate_within]
  authority := [rotate_authority]
  invariant := [rotate_sound, rotate_keeps_disabled]
  property := [rotate_window, rotate_retires, rotate_old_dies, rotate_overlap_counterexample]

isi "consensus::DisableConsensusKey" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for consensus_keys::DisableConsensusKey {",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_consensus_key_not_bound_to_retained_validator("]
  model := disable
  characterization := [disable_ok]
  effects := [disable_within]
  authority := [disable_authority]
  invariant := [disable_sound, disable_keeps_disabled]
  property := [disable_kills]

isi "iroha.peer.committee.register_with_pop" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for iroha_data_model::isi::register::RegisterCommitteePeerWithPop {",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::pub(crate) fn register_peer_identity_with_pop(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::pub(crate) fn prepare_peer_identity_with_pop(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn prepare_peer_identity(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::pub(crate) fn commit_peer_identity_with_pop(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn consensus_key_ids_for_public_key(",
    "crates/iroha_core/src/state.rs::pub fn derive_committee_key_id("]
  model := registerCommittee
  characterization := [registerCommittee_ok]
  effects := [registerCommittee_within]
  authority := [registerCommittee_authority]
  invariant := [registerCommittee_sound]
  property := [registerCommittee_proved, committee_returns_counterexample]

end Iroha.Isi.Runtime.ConsensusKeys
