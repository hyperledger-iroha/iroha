import Iroha.Isi.PrivateSwap.Reachable

/-! Wire bindings of the five private-swap instructions. Each cites the family invariant over every
reachable state (`Iroha.Isi.PrivateSwap.Reachable`). -/

namespace Iroha.Isi.PrivateSwap

isi "iroha.private_swap.register_pool.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/private_swap.rs::impl Execute for RegisterPrivateSwapPoolV1",
    "crates/iroha_core/src/smartcontracts/isi/private_swap.rs::fn consume_carrier<",
    "crates/iroha_core/src/state/private_swap_execution.rs::pub(crate) fn consume_private_swap_carrier_binding_v1(",
    "crates/iroha_core/src/private_swap/carrier.rs::pub(crate) fn consume(",
    "crates/iroha_core/src/state/private_swap_execution.rs::fn priced_execution_context_v1(",
    "crates/iroha_core/src/state/private_swap_execution.rs::pub(crate) fn apply_private_swap_pool_registration_v1(",
    "crates/iroha_core/src/private_swap/planner.rs::pub fn plan_private_swap_pool_registration_v1(",
    "crates/iroha_core/src/private_swap/planner.rs::fn note_binding_is_governed_v1(",
    "crates/iroha_core/src/private_swap/planner.rs::pub(crate) fn ladder_config_is_admitted_v1(",
    "crates/iroha_core/src/state.rs::fn ensure_private_settlement_admitted_v1("]
  model := registerPool
  characterization := [registerPool_ok]
  effects := [registerPool_effects]
  authority := [registerPool_owner]
  invariant := [registerPool_frame, reachable_pool]

isi "iroha.private_swap.update_pool.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/private_swap.rs::impl Execute for UpdatePrivateSwapPoolV1",
    "crates/iroha_core/src/smartcontracts/isi/private_swap.rs::fn consume_carrier<",
    "crates/iroha_core/src/state/private_swap_execution.rs::pub(crate) fn consume_private_swap_carrier_binding_v1(",
    "crates/iroha_core/src/private_swap/carrier.rs::pub(crate) fn consume(",
    "crates/iroha_core/src/state/private_swap_execution.rs::fn priced_execution_context_v1(",
    "crates/iroha_core/src/state/private_swap_execution.rs::pub(crate) fn apply_private_swap_pool_update_v1(",
    "crates/iroha_core/src/private_swap/planner.rs::pub fn plan_private_swap_pool_update_v1(",
    "crates/iroha_core/src/state.rs::fn ensure_private_settlement_continuation_v1("]
  model := updatePool
  characterization := [updatePool_ok]
  effects := [updatePool_effects]
  authority := [updatePool_owner]
  invariant := [updatePool_refused_while_held, updatePool_one_successor, reachable_update]

isi "iroha.private_swap.register_priced_prepare.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/private_swap.rs::impl Execute for RegisterPricedSettlementPrepareV1",
    "crates/iroha_core/src/smartcontracts/isi/private_swap.rs::fn consume_carrier<",
    "crates/iroha_core/src/state/private_swap_execution.rs::pub(crate) fn consume_private_swap_carrier_binding_v1(",
    "crates/iroha_core/src/private_swap/carrier.rs::pub(crate) fn consume(",
    "crates/iroha_core/src/state/private_swap_execution.rs::fn priced_execution_context_v1(",
    "crates/iroha_core/src/state/private_swap_execution.rs::pub(crate) fn apply_priced_prepare_registration_v1(",
    "crates/iroha_core/src/state/private_swap_execution.rs::fn plan_priced_registration_with_linked_proof_system_v1(",
    "crates/iroha_core/src/private_swap/planner.rs::pub fn plan_priced_prepare_registration_v1(",
    "crates/iroha_core/src/private_swap/planner.rs::pub fn plan_priced_prepare_registration_with_proof_system_v1<",
    "crates/iroha_core/src/private_swap/planner.rs::pub(crate) fn check_priced_manifest_gates_v1<",
    "crates/iroha_core/src/private_swap/planner.rs::pub(crate) fn check_priced_head_gates_v1(",
    "crates/iroha_core/src/private_swap/planner.rs::fn check_priced_note_registration_v1(",
    "crates/iroha_core/src/private_settlement/global_state.rs::pub(crate) fn pool_registration_has_capacity_v1(",
    "crates/iroha_data_model/src/nexus/private_settlement.rs::pub const fn private_settlement_anchor_in_window_v1(",
    "crates/iroha_core/src/private_swap/planner.rs::fn plan_note_legs_v1(",
    "crates/iroha_core/src/private_swap/planner.rs::pub(crate) fn plan_note_leg_v1(",
    "crates/iroha_core/src/private_settlement/state.rs::impl PrivateSettlementPoolStateExtV1 for PrivateSettlementPoolStateV1",
    "crates/iroha_core_privacy/src/privacy_engines/proof_managed_accumulator.rs::pub fn append_proof_managed_commitments_v1(",
    "crates/iroha_core/src/private_swap/planner.rs::pub fn priced_staged_lock_records_v1(",
    "crates/iroha_core/src/private_swap/planner.rs::pub(crate) fn exact_priced_lock_keys_v1(",
    "crates/iroha_core/src/private_swap/planner.rs::fn expected_head_lock_v1(",
    "crates/iroha_core/src/state.rs::fn ensure_private_settlement_admitted_v1("]
  model := registerPrepare
  characterization := [registerPrepare_ok]
  effects := [registerPrepare_effects]
  authority := [registerPrepare_sponsor]
  invariant := [registerPrepare_no_settlement, reachable_prepare]

isi "iroha.private_swap.record_priced_commit.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/private_swap.rs::impl Execute for RecordPricedSettlementCommitV1",
    "crates/iroha_core/src/smartcontracts/isi/private_swap.rs::fn consume_carrier<",
    "crates/iroha_core/src/state/private_swap_execution.rs::pub(crate) fn consume_private_swap_carrier_binding_v1(",
    "crates/iroha_core/src/private_swap/carrier.rs::pub(crate) fn consume(",
    "crates/iroha_core/src/state/private_swap_execution.rs::fn priced_execution_context_v1(",
    "crates/iroha_core/src/state/private_swap_execution.rs::pub(crate) fn apply_priced_commit_record_v1(",
    "crates/iroha_core/src/state/private_swap_execution.rs::fn release_priced_locks_v1(",
    "crates/iroha_core/src/private_swap/planner.rs::pub fn plan_priced_commit_record_v1(",
    "crates/iroha_core/src/private_swap/planner.rs::fn plan_note_legs_v1(",
    "crates/iroha_core/src/private_swap/planner.rs::pub(crate) fn plan_note_leg_v1(",
    "crates/iroha_core/src/private_settlement/state.rs::impl PrivateSettlementPoolStateExtV1 for PrivateSettlementPoolStateV1",
    "crates/iroha_core_privacy/src/privacy_engines/proof_managed_accumulator.rs::pub fn append_proof_managed_commitments_v1(",
    "crates/iroha_core/src/private_swap/planner.rs::pub fn priced_staged_lock_records_v1(",
    "crates/iroha_core/src/private_swap/planner.rs::pub(crate) fn exact_priced_lock_keys_v1(",
    "crates/iroha_core/src/private_swap/planner.rs::fn expected_head_lock_v1(",
    "crates/iroha_core/src/state.rs::fn ensure_private_settlement_continuation_v1("]
  model := recordCommit
  characterization := [recordCommit_ok]
  effects := [recordCommit_effects]
  authority := [recordCommit_permissionless]
  invariant := [recordCommit_within_expiry, recordCommit_receipt_log, reachable_commit]

isi "iroha.private_swap.release_expired.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/private_swap.rs::impl Execute for ReleaseExpiredPricedSettlementV1",
    "crates/iroha_core/src/smartcontracts/isi/private_swap.rs::fn consume_carrier<",
    "crates/iroha_core/src/state/private_swap_execution.rs::pub(crate) fn consume_private_swap_carrier_binding_v1(",
    "crates/iroha_core/src/private_swap/carrier.rs::pub(crate) fn consume(",
    "crates/iroha_core/src/state/private_swap_execution.rs::fn priced_execution_context_v1(",
    "crates/iroha_core/src/state/private_swap_execution.rs::pub(crate) fn apply_priced_release_v1(",
    "crates/iroha_core/src/state/private_swap_execution.rs::fn release_priced_locks_v1(",
    "crates/iroha_core/src/private_swap/planner.rs::pub fn plan_priced_release_v1(",
    "crates/iroha_core/src/private_swap/planner.rs::pub fn priced_staged_lock_records_v1(",
    "crates/iroha_core/src/private_swap/planner.rs::pub(crate) fn exact_priced_lock_keys_v1(",
    "crates/iroha_core/src/private_swap/planner.rs::fn expected_head_lock_v1(",
    "crates/iroha_core/src/state.rs::fn ensure_private_settlement_continuation_v1("]
  model := releaseExpired
  characterization := [releaseExpired_ok]
  effects := [releaseExpired_effects]
  authority := [releaseExpired_permissionless]
  invariant := [releaseExpired_after_expiry, releaseExpired_moves_nothing, reachable_release]

end Iroha.Isi.PrivateSwap
