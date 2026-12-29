//! Modeling block transitions.
//!
//! Operations on blocks:
//!
//! 1. Static analysis of the block. This is a _fallible_ operation
//! 2. Execution of transactions and time triggers. This is an _infallible_ operation. If there are errors during
//!    transaction execution, they are recorded in the block.
//! 3. Voting
//! 4. Pre-commit signatures check
//! 5. Apply & commit
//!
//! Operations 1 + 2 form a process we call _validation_.
//!
//! Block lifecycle stages:
//!
//! 1. Block is created by the node ([`NewBlock`]). Such blocks are assumed to be valid and do not
//!    require static validation to transform to [`ValidBlock`].
//! 2. Block is received/deserialized from disk (as [`SignedBlock`]). Such blocks require static
//!    validation before execution to transition to [`ValidBlock`].
//! 3. Block is valid ([`ValidBlock`]). It is always created in pair with [`crate::state::StateBlock`]
//!    containing the applied state changes from the block. Transaction errors are written to the
//!    block.
//! 4. Voting block ([`VotingBlock`]). Valid block might not have sufficient signatures to be committed.
//!    Voting block is a wrappper around [`ValidBlock`] and its [`crate::state::StateBlock`] intended to
//!    collect the signatures in order to transition to [`CommittedBlock`]
//! 5. Block is committed ([`CommittedBlock`]). Created from [`ValidBlock`], ensuring the
//!    signatures meet the conditions for commit (e.g. quorum across Set A + Set B validators).
//!
//! ### Scenario: this node creates a block
//!
//! Flow: [`BlockBuilder::new`], [`BlockBuilder::chain`], [`BlockBuilder::sign`],
//! [`NewBlock::validate_and_record_transactions`] (infallible), [`VotingBlock::new`], [`ValidBlock::commit`]
//!
//! ### Scenario: receive a created block
//!
//! Flow: Having [`SignedBlock`], [`ValidBlock::validate_keep_voting_block`], [`VotingBlock::new`],
//! [`ValidBlock::commit`]
//!
//! ### Scenario: receive a block via block sync
//!
//! Flow: Having [`SignedBlock`], [`ValidBlock::commit_keep_voting_block`]
//!
//! ### Scenario: genesis (init or receive), replay kura blocks
//!
//! Flow: Having [`SignedBlock`], [`ValidBlock::validate`], [`ValidBlock::commit`]
//!
//! ### Scenario: plain block execution
//!
//! Flow: Having [`SignedBlock`], [`ValidBlock::validate_unchecked`] (infallible),
//! [`ValidBlock::commit_unchecked`] (infallible)
use core::fmt;
#[cfg(feature = "bls")]
use std::sync::LazyLock;
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet, HashSet},
    hint::black_box,
    str::FromStr,
    sync::atomic::{AtomicUsize, Ordering as AtomicOrdering},
    time::Duration,
};

use iroha_crypto::{Hash, HashOf, KeyPair, MerkleTree, PublicKey};
#[cfg(test)]
use iroha_data_model::block::consensus::NativeAmxAttestationBodyV2;
#[cfg(test)]
use iroha_data_model::consensus::ValidatorSetCheckpoint;
#[cfg(feature = "bls")]
use iroha_data_model::metadata::Metadata;
use iroha_data_model::{
    ChainId,
    account::{AccountController, AccountId, rekey::AccountAlias},
    asset::{AssetDefinitionAlias, AssetDefinitionId, AssetId},
    block::{
        consensus::{
            LaneBlockCommitment, LaneBlockProposalV1, LaneSettlementReceipt,
            NativeAmxAttestationQcV2, NativeAmxLegRecordV2, NativeAmxPhase, NativeAmxReceipt,
        },
        *,
    },
    confidential::ConfidentialFeatureDigest,
    consensus::{
        ConsensusKeyRole, NposConsensusEffects, PreviousRosterEvidence,
        VALIDATOR_SET_HASH_VERSION_V1, VrfEpochRecord, VrfParticipantRecord,
    },
    da::{
        commitment::{DaCommitmentBundle, DaProofPolicyBundle},
        pin_intent::DaPinIntentBundle,
    },
    events::prelude::*,
    isi::{InstructionBox, RemoveKeyValueBox, SetKeyValueBox, transfer::TransferBox},
    merge::{MAX_MERGE_EXECUTION_BATCH_BYTES, MAX_MERGE_EXECUTION_ENTRYPOINTS},
    nexus::{
        AssetHandle, AxtHandleFragment, AxtHandleReplayKey, AxtPolicyEntry, AxtProofEnvelope,
        AxtRejectReason, DataSpaceCatalog, DataSpaceId, LaneConfig, LaneId, LaneRelayEnvelope,
        ProofBlob,
    },
    peer::PeerId,
    transaction::{
        Executable, SignedTransaction, TransactionEntrypoint,
        error::{TransactionLimitError, TransactionRejectionReason},
        signed::TransactionResultInner,
    },
};
#[cfg(test)]
use iroha_primitives::numeric::Numeric;
use iroha_primitives::{numeric::Quantity, small::SmallVec};
#[cfg(feature = "telemetry")]
use iroha_telemetry::metrics::NexusLaneTeuBuckets;
#[cfg(feature = "telemetry")]
use ivm::ProgramMetadata;
use mv::storage::StorageReadOnly;
use norito::codec::Encode;
#[cfg(feature = "bls")]
use norito::json::Value as JsonValue;
use sha2::Digest as _;

fn ensure_confidential_features_match(
    expected: Option<ConfidentialFeatureDigest>,
    actual: Option<ConfidentialFeatureDigest>,
) -> Result<(), BlockValidationError> {
    if actual == expected {
        Ok(())
    } else {
        Err(BlockValidationError::ConfidentialFeaturesMismatch { expected, actual })
    }
}

#[cfg(feature = "bls")]
fn bls_pop_from_metadata(
    metadata: &Metadata,
    key: &iroha_data_model::name::Name,
) -> Option<Vec<u8>> {
    let json = metadata.get(key)?;
    let val: JsonValue = norito::json::from_str(json.get()).ok()?;
    match val {
        JsonValue::String(s) => hex::decode(s).ok(),
        _ => None,
    }
}

#[cfg(feature = "bls")]
fn bls_small_pop_from_metadata(
    metadata: &Metadata,
    key: &iroha_data_model::name::Name,
) -> Option<Vec<u8>> {
    bls_pop_from_metadata(metadata, key)
}

#[cfg(test)]
fn checked_keypair() -> KeyPair {
    KeyPair::try_random().expect("block fixture key generation should succeed")
}

#[cfg(test)]
fn checked_keypair_with_algorithm(algorithm: iroha_crypto::Algorithm) -> KeyPair {
    KeyPair::try_random_with_algorithm(algorithm)
        .expect("block fixture key generation for requested algorithm should succeed")
}

#[cfg(test)]
mod checked_keypair_tests {
    #[test]
    fn checked_keypair_helpers_preserve_requested_algorithms() {
        assert_eq!(
            super::checked_keypair().algorithm(),
            iroha_crypto::Algorithm::default()
        );
        for algorithm in [
            iroha_crypto::Algorithm::Ed25519,
            iroha_crypto::Algorithm::BlsNormal,
        ] {
            assert_eq!(
                super::checked_keypair_with_algorithm(algorithm).algorithm(),
                algorithm
            );
        }
    }
}

/// Convert overlay build errors into transaction rejection reasons with stable labels.
fn map_overlay_error(
    err: &crate::pipeline::overlay::OverlayBuildError,
) -> TransactionRejectionReason {
    match err {
        crate::pipeline::overlay::OverlayBuildError::HeaderPolicy(e) => {
            TransactionRejectionReason::Validation(iroha_data_model::ValidationFail::IvmAdmission(
                e.clone(),
            ))
        }
        crate::pipeline::overlay::OverlayBuildError::AxtReject(ctx) => {
            TransactionRejectionReason::Validation(iroha_data_model::ValidationFail::AxtReject(
                ctx.clone(),
            ))
        }
        crate::pipeline::overlay::OverlayBuildError::InvalidAxtPolicySnapshot(error) => {
            TransactionRejectionReason::Validation(iroha_data_model::ValidationFail::InternalError(
                format!("invalid AXT policy snapshot: {error}"),
            ))
        }
        crate::pipeline::overlay::OverlayBuildError::AmxBudgetViolation(violation) => {
            let message = crate::pipeline::overlay::amx_timeout_message(violation);
            TransactionRejectionReason::Validation(iroha_data_model::ValidationFail::NotPermitted(
                format!(
                    "{message} code={}",
                    iroha_data_model::errors::CanonicalErrorKind::AMX_TIMEOUT_CODE
                ),
            ))
        }
        crate::pipeline::overlay::OverlayBuildError::IvmRun(ivm::VMError::AmxBudgetExceeded {
            dataspace,
            stage,
            elapsed_ms,
            budget_ms,
        }) => TransactionRejectionReason::Validation(
            iroha_data_model::ValidationFail::NotPermitted(format!(
                "{} code={}",
                crate::pipeline::overlay::amx_timeout_message(
                    &crate::smartcontracts::ivm::host::AmxBudgetViolation {
                        dataspace: *dataspace,
                        stage: *stage,
                        elapsed_ms: u32::try_from((*elapsed_ms).min(u64::from(u32::MAX)))
                            .expect("elapsed_ms clamped to u32::MAX"),
                        budget_ms: u32::try_from((*budget_ms).min(u64::from(u32::MAX)))
                            .expect("budget_ms clamped to u32::MAX"),
                    }
                ),
                iroha_data_model::errors::CanonicalErrorKind::AMX_TIMEOUT_CODE
            )),
        ),
        other => TransactionRejectionReason::Validation(
            iroha_data_model::ValidationFail::NotPermitted(other.to_string()),
        ),
    }
}

/// Return whether an executable is built through the VM overlay scheduler and
/// therefore needs access capture, state-dependent retry, and live rebuild.
#[must_use]
const fn uses_live_vm_overlay_scheduler(executable: &Executable) -> bool {
    matches!(
        executable,
        Executable::ContractCall(_) | Executable::Ivm(_) | Executable::IvmProved(_)
    )
}

/// Return whether the executable must run once against the scheduler's live state.
#[must_use]
const fn uses_live_batch_scheduler(executable: &Executable) -> bool {
    matches!(executable, Executable::Batch(_))
}

fn missing_authority_requires_rejection(
    state_tx: &crate::state::StateTransaction<'_, '_>,
    tx: &SignedTransaction,
    authority: &AccountId,
    overlay_instruction_count: usize,
    is_genesis: bool,
) -> bool {
    overlay_instruction_count > 0
        && !is_genesis
        && state_tx.world.accounts.get(authority).is_none()
        && !crate::tx::allows_unregistered_authority(tx.instructions(), authority)
}

fn validate_block_transaction_admission(
    state_tx: &mut crate::state::StateTransaction<'_, '_>,
    tx: &SignedTransaction,
    routing: crate::queue::RoutingDecision,
) -> Result<crate::tx::StatefulAdmission, TransactionRejectionReason> {
    state_tx.bind_privacy_transaction_intent_v1(None);
    let privacy_intent_binding = crate::privacy::signed_privacy_transaction_intent_binding_v1(tx)
        .map_err(TransactionRejectionReason::Validation)?;
    state_tx.bind_privacy_transaction_intent_v1(privacy_intent_binding);
    StateBlock::validate_stateful_admission(tx, state_tx, Some(routing))
}

fn commit_stateful_admission_sequence(
    state_tx: &mut crate::state::StateTransaction<'_, '_>,
    admission: &crate::tx::StatefulAdmission,
) -> Result<(), TransactionRejectionReason> {
    crate::validation_fee::commit_validation_fee_credit(
        state_tx,
        admission.validation_fee_credit.as_ref(),
    )?;
    if let Some(seq) = admission.sequence_to_commit {
        state_tx
            .world
            .tx_sequences
            .insert(admission.authority.clone(), seq);
    }
    Ok(())
}

#[cfg(test)]
mod overlay_error_tests {
    use iroha_data_model::{
        ValidationFail,
        nexus::{
            AxtPolicySnapshotValidationError, AxtRejectContext, AxtRejectReason, DataSpaceId,
            LaneId,
        },
        transaction::{ExecutableBatchItem, IvmBytecode, IvmProved},
    };

    use super::*;

    #[test]
    fn map_overlay_error_preserves_axt_context() {
        let ctx = AxtRejectContext {
            reason: AxtRejectReason::Manifest,
            dataspace: Some(DataSpaceId::new(7)),
            lane: Some(LaneId::new(3)),
            snapshot_version: Some(42),
            detail: "manifest mismatch".to_string(),
            next_min_handle_era: None,
            next_min_sub_nonce: None,
        };
        let mapped = map_overlay_error(&crate::pipeline::overlay::OverlayBuildError::AxtReject(
            ctx.clone(),
        ));
        match mapped {
            TransactionRejectionReason::Validation(ValidationFail::AxtReject(seen)) => {
                assert_eq!(seen.reason, ctx.reason);
                assert_eq!(seen.dataspace, ctx.dataspace);
                assert_eq!(seen.lane, ctx.lane);
                assert_eq!(seen.snapshot_version, ctx.snapshot_version);
                assert!(seen.detail.contains("manifest"));
            }
            other => panic!("unexpected mapping: {other:?}"),
        }
    }

    #[test]
    fn map_overlay_error_classifies_invalid_axt_snapshot_as_internal() {
        let mapped = map_overlay_error(
            &crate::pipeline::overlay::OverlayBuildError::InvalidAxtPolicySnapshot(
                AxtPolicySnapshotValidationError::VersionMismatch {
                    expected: 7,
                    actual: 8,
                },
            ),
        );

        assert!(matches!(
            mapped,
            TransactionRejectionReason::Validation(ValidationFail::InternalError(message))
                if message == "invalid AXT policy snapshot: policy snapshot version mismatch: expected 7, found 8"
        ));
    }

    #[test]
    fn ivm_proved_uses_live_overlay_scheduler_path() {
        let proved = Executable::IvmProved(IvmProved {
            bytecode: IvmBytecode::from_compiled(Vec::new()),
            overlay: Vec::<InstructionBox>::new().into(),
            events_commitment: Hash::new(b"events"),
            gas_policy_commitment: Hash::new(b"gas-policy"),
        });
        assert!(uses_live_vm_overlay_scheduler(&proved));

        let instructions = Executable::Instructions(Vec::<InstructionBox>::new().into());
        assert!(!uses_live_vm_overlay_scheduler(&instructions));
    }

    #[test]
    fn mixed_batch_uses_live_scheduler_barrier_path() {
        let batch = Executable::Batch(
            vec![ExecutableBatchItem::Instruction(InstructionBox::from(
                iroha_data_model::isi::Log::new(
                    iroha_data_model::level::Level::INFO,
                    "live batch".to_owned(),
                ),
            ))]
            .into(),
        );
        assert!(uses_live_batch_scheduler(&batch));

        let instructions = Executable::Instructions(Vec::<InstructionBox>::new().into());
        assert!(!uses_live_batch_scheduler(&instructions));
    }
}

#[cfg(feature = "telemetry")]
const PIPELINE_LAYER_WIDTH_THRESHOLDS: [u64; 8] = [1, 2, 4, 8, 16, 32, 64, 128];
const EMPTY_CONFIDENTIAL_FEATURE_DIGEST: ConfidentialFeatureDigest =
    iroha_data_model::confidential::DEFAULT_CONFIDENTIAL_FEATURE_DIGEST;
#[cfg(feature = "telemetry")]
use settlement_router::haircut::LiquidityProfile;
use settlement_router::{XorQuantity, policy::BufferStatus};
use thiserror::Error;

#[cfg(test)]
pub(crate) use self::event::EventProducer;
pub(crate) use self::event::WithEvents;
pub use self::{chained::Chained, commit::CommittedBlock, new::NewBlock, valid::ValidBlock};
#[cfg(feature = "telemetry")]
use crate::telemetry::{
    DataspacePipelineSummary, DataspaceTeuGaugeUpdate, LanePipelineSummary, LaneTeuGaugeUpdate,
    SchedulerLayerWidthBuckets,
};
use crate::{
    da::{
        DaCommitmentValidationError, DaPinIntentValidationError, DaShardCursorError,
        receipts::DaReceiptCursorError,
    },
    fees::SwapEvidence,
};

#[derive(Default, Clone, Copy)]
struct DetachedFallbackReasons {
    fee_postprocessing: u64,
    user_executor: u64,
    durable_state: u64,
    unsupported_instruction: u64,
    rejected_eval: u64,
    overlay_error: u64,
}

impl DetachedFallbackReasons {
    fn add(&mut self, reason: DetachedFallbackReason) {
        match reason {
            DetachedFallbackReason::FeePostprocessing => {
                self.fee_postprocessing = self.fee_postprocessing.saturating_add(1);
            }
            DetachedFallbackReason::UserExecutor => {
                self.user_executor = self.user_executor.saturating_add(1);
            }
            DetachedFallbackReason::DurableState => {
                self.durable_state = self.durable_state.saturating_add(1);
            }
            DetachedFallbackReason::UnsupportedInstruction => {
                self.unsupported_instruction = self.unsupported_instruction.saturating_add(1);
            }
            DetachedFallbackReason::RejectedEval => {
                self.rejected_eval = self.rejected_eval.saturating_add(1);
            }
            DetachedFallbackReason::OverlayError => {
                self.overlay_error = self.overlay_error.saturating_add(1);
            }
        }
    }

    fn merge(self, other: Self) -> Self {
        Self {
            fee_postprocessing: self
                .fee_postprocessing
                .saturating_add(other.fee_postprocessing),
            user_executor: self.user_executor.saturating_add(other.user_executor),
            durable_state: self.durable_state.saturating_add(other.durable_state),
            unsupported_instruction: self
                .unsupported_instruction
                .saturating_add(other.unsupported_instruction),
            rejected_eval: self.rejected_eval.saturating_add(other.rejected_eval),
            overlay_error: self.overlay_error.saturating_add(other.overlay_error),
        }
    }
}

#[derive(Clone, Copy)]
enum DetachedFallbackReason {
    FeePostprocessing,
    UserExecutor,
    DurableState,
    UnsupportedInstruction,
    RejectedEval,
    OverlayError,
}

fn transaction_requires_fee_postprocessing(
    pipeline_cfg: &iroha_config::parameters::actual::Pipeline,
    nexus_cfg: &iroha_config::parameters::actual::Nexus,
) -> bool {
    if !pipeline_cfg.gas.accepted_assets.is_empty() {
        return true;
    }
    if nexus_cfg.enabled {
        let fees = &nexus_cfg.fees;
        if !fees.base_fee.is_zero()
            || !fees.per_byte_fee.is_zero()
            || !fees.per_instruction_fee.is_zero()
            || !fees.per_gas_unit_fee.is_zero()
        {
            return true;
        }
    }
    false
}

#[derive(Default)]
struct LaneSummary {
    tx_vertices: u64,
    tx_edges: u64,
    overlay_count: u64,
    overlay_instr_total: u64,
    overlay_bytes_total: u64,
    rbc_chunks: u64,
    rbc_bytes_total: u64,
    layer_widths: Vec<u64>,
    peak_layer_width: u64,
    detached_prepared: u64,
    detached_merged: u64,
    detached_fallback: u64,
    detached_fallback_reasons: DetachedFallbackReasons,
    quarantine_executed: u64,
}

fn set_pipeline_status_snapshots(lane_summaries: &BTreeMap<LaneId, LaneSummary>) {
    let lane_activity_snapshot: Vec<crate::sumeragi::status::LaneActivitySnapshot> = lane_summaries
        .iter()
        .map(
            |(lane_id, summary)| crate::sumeragi::status::LaneActivitySnapshot {
                lane_id: lane_id.as_u32(),
                tx_vertices: summary.tx_vertices,
                tx_edges: summary.tx_edges,
                overlay_count: summary.overlay_count,
                overlay_instr_total: summary.overlay_instr_total,
                overlay_bytes_total: summary.overlay_bytes_total,
                rbc_chunks: summary.rbc_chunks,
                rbc_bytes_total: summary.rbc_bytes_total,
                detached_prepared: summary.detached_prepared,
                detached_merged: summary.detached_merged,
                detached_fallback: summary.detached_fallback,
                detached_fallback_fee_postprocessing: summary
                    .detached_fallback_reasons
                    .fee_postprocessing,
                detached_fallback_user_executor: summary.detached_fallback_reasons.user_executor,
                detached_fallback_durable_state: summary.detached_fallback_reasons.durable_state,
                detached_fallback_unsupported_instruction: summary
                    .detached_fallback_reasons
                    .unsupported_instruction,
                detached_fallback_rejected_eval: summary.detached_fallback_reasons.rejected_eval,
                detached_fallback_overlay_error: summary.detached_fallback_reasons.overlay_error,
                quarantine_executed: summary.quarantine_executed,
            },
        )
        .collect();
    let detached_fallback_reasons_total = lane_summaries
        .values()
        .fold(DetachedFallbackReasons::default(), |acc, summary| {
            acc.merge(summary.detached_fallback_reasons)
        });
    let pipeline_execution_snapshot = crate::sumeragi::status::PipelineExecutionSnapshot {
        tx_vertices_total: lane_summaries.values().map(|s| s.tx_vertices).sum(),
        tx_edges_total: lane_summaries.values().map(|s| s.tx_edges).sum(),
        overlay_count_total: lane_summaries.values().map(|s| s.overlay_count).sum(),
        overlay_instr_total: lane_summaries.values().map(|s| s.overlay_instr_total).sum(),
        overlay_bytes_total: lane_summaries.values().map(|s| s.overlay_bytes_total).sum(),
        rbc_chunks_total: lane_summaries.values().map(|s| s.rbc_chunks).sum(),
        rbc_bytes_total: lane_summaries.values().map(|s| s.rbc_bytes_total).sum(),
        detached_prepared_total: lane_summaries.values().map(|s| s.detached_prepared).sum(),
        detached_merged_total: lane_summaries.values().map(|s| s.detached_merged).sum(),
        detached_fallback_total: lane_summaries.values().map(|s| s.detached_fallback).sum(),
        detached_fallback_fee_postprocessing_total: detached_fallback_reasons_total
            .fee_postprocessing,
        detached_fallback_user_executor_total: detached_fallback_reasons_total.user_executor,
        detached_fallback_durable_state_total: detached_fallback_reasons_total.durable_state,
        detached_fallback_unsupported_instruction_total: detached_fallback_reasons_total
            .unsupported_instruction,
        detached_fallback_rejected_eval_total: detached_fallback_reasons_total.rejected_eval,
        detached_fallback_overlay_error_total: detached_fallback_reasons_total.overlay_error,
        quarantine_executed_total: lane_summaries.values().map(|s| s.quarantine_executed).sum(),
    };
    crate::sumeragi::status::set_lane_activity_snapshot(lane_activity_snapshot);
    crate::sumeragi::status::set_pipeline_execution_snapshot(pipeline_execution_snapshot);
}

#[derive(Default)]
struct LaneSettlementBuilder {
    tx_count: u64,
    total_local_amount: Quantity,
    total_xor_due: Quantity,
    total_xor_after_haircut: Quantity,
    total_xor_variance: Quantity,
    swap_evidence: Option<SwapEvidence>,
    receipts: Vec<LaneSettlementReceipt>,
    nexus_fee_receipts: Vec<crate::settlement::PendingNexusFeeReceipt>,
    native_amx_receipts: Vec<NativeAmxReceipt>,
    buffer_snapshot: Option<SettlementBufferSnapshot>,
    source_counts: BTreeMap<AssetDefinitionId, u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LanePayloadCoordinate {
    lane_incarnation: Hash,
    lane_block_height: u64,
    lane_block_descriptor_hash: Hash,
}

/// Consensus-critical authority surface used by native AMX validation.
pub(crate) trait NativeAmxAuthorityContext {
    fn route_active_at_height(
        &self,
        lane_id: LaneId,
        dataspace_id: DataSpaceId,
        height: u64,
    ) -> bool;
    fn lane_incarnation_at_height(&self, lane_id: LaneId, height: u64) -> Option<Hash>;
    fn authoritative_lane_peer_ids_at_height(&self, lane_id: LaneId, height: u64) -> Vec<PeerId>;
    fn consensus_pop_matches_authority(
        &self,
        lane_id: LaneId,
        peer: &PeerId,
        height: u64,
        presented_pop: &[u8],
    ) -> bool;
    fn native_amx_participant_predecessor_is_current(&self, proposal: &LaneBlockProposalV1)
    -> bool;
}

fn consensus_pop_matches_lane_authority(
    nexus: &iroha_config::parameters::actual::Nexus,
    world: &impl WorldReadOnly,
    lane_id: LaneId,
    peer: &PeerId,
    height: u64,
    presented_pop: &[u8],
) -> bool {
    let Some(lane) = nexus
        .lane_catalog
        .lanes()
        .iter()
        .find(|lane| lane.id == lane_id)
    else {
        return false;
    };
    if lane.claims_autoscale_managed() {
        return crate::state::autoscale_lane_pinned_committee_with_pops(lane).is_some_and(
            |committee| {
                committee.into_iter().any(|(pinned_peer, pinned_pop)| {
                    pinned_peer == *peer && pinned_pop == presented_pop
                })
            },
        );
    }
    crate::state::live_consensus_key_pop_for_peer(world, peer, height)
        .is_none_or(|live_pop| live_pop == presented_pop)
}

impl<T: StateReadOnly> NativeAmxAuthorityContext for T {
    fn route_active_at_height(
        &self,
        lane_id: LaneId,
        dataspace_id: DataSpaceId,
        height: u64,
    ) -> bool {
        crate::state::nexus_active_lane_dataspace_at_height(lane_id, self.nexus(), height)
            == Some(dataspace_id)
    }

    fn lane_incarnation_at_height(&self, lane_id: LaneId, height: u64) -> Option<Hash> {
        StateReadOnly::lane_incarnation_at_height(self, lane_id, height)
    }

    fn authoritative_lane_peer_ids_at_height(&self, lane_id: LaneId, height: u64) -> Vec<PeerId> {
        StateReadOnly::authoritative_lane_peer_ids_at_height(self, lane_id, height)
    }

    fn consensus_pop_matches_authority(
        &self,
        lane_id: LaneId,
        peer: &PeerId,
        height: u64,
        presented_pop: &[u8],
    ) -> bool {
        consensus_pop_matches_lane_authority(
            self.nexus(),
            self.world(),
            lane_id,
            peer,
            height,
            presented_pop,
        )
    }

    fn native_amx_participant_predecessor_is_current(
        &self,
        proposal: &LaneBlockProposalV1,
    ) -> bool {
        crate::state::State::native_amx_participant_predecessor_is_current_for_snapshot(
            self, proposal,
        )
    }
}

fn native_amx_coordinator_proposal_from_ownership(
    ownership: &iroha_data_model::block::consensus::SumeragiLanePayloadOwnership,
) -> Result<iroha_data_model::block::consensus::LaneBlockProposalV1, String> {
    ownership
        .validate_replay_material()
        .map_err(|err| format!("invalid native AMX coordinator ownership: {err}"))?;
    let descriptor_hash = ownership
        .lane_block_descriptor_hash
        .ok_or_else(|| "native AMX coordinator ownership is missing descriptor hash".to_owned())?;
    let descriptor = iroha_data_model::block::consensus::LaneBlockDescriptorV1 {
        lane_id: ownership.lane_id,
        dataspace_id: ownership.dataspace_id,
        lane_incarnation: ownership.lane_incarnation,
        proposal_height: ownership.proposal_height,
        previous_lane_block_height: ownership.previous_lane_block_height,
        previous_lane_block_descriptor_hash: ownership.previous_lane_block_descriptor_hash,
        lane_block_height: ownership.lane_block_height,
        lane_block_view: ownership.lane_block_view,
        subject_hash: ownership.subject_hash,
        payload_ownership_hash: ownership.payload_ownership_hash,
        rbc_instance_hash: ownership.rbc_instance_hash,
        accepted_candidate_indices: ownership.accepted_candidate_indices.clone(),
        accepted_transaction_hashes: ownership.accepted_transaction_hashes.clone(),
        validator_set_hash_version: VALIDATOR_SET_HASH_VERSION_V1,
        validator_set_hash: HashOf::new(&ownership.lane_block_descriptor_validator_set),
        validator_set: ownership.lane_block_descriptor_validator_set.clone(),
        validator_count: ownership.lane_block_descriptor_validator_count,
        min_quorum: ownership.lane_block_descriptor_min_quorum,
        qc_mode_tag: ownership.qc_mode_tag.clone(),
        descriptor_hash,
    };
    let mut proposal = iroha_data_model::block::consensus::LaneBlockProposalV1 {
        descriptor,
        proposal_hash: Hash::prehashed([0; Hash::LENGTH]),
        payload_block_hint: None,
    };
    proposal.proposal_hash = proposal.computed_proposal_hash();
    crate::lane_consensus::validate_lane_block_proposal(&proposal)
        .map_err(|_| "native AMX coordinator proposal replay is malformed".to_owned())?;
    Ok(proposal)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ExpectedNativeAmxV2Context {
    round: iroha_data_model::block::consensus_v2::ConsensusRound,
    epoch: u64,
}

/// Recover the single signed v2 context from a producer-authenticated receipt.
pub(crate) fn expected_native_amx_v2_context_from_receipt(
    receipt: &NativeAmxReceipt,
    expected_epoch: u64,
) -> Result<ExpectedNativeAmxV2Context, String> {
    let first_leg = receipt
        .legs
        .first()
        .ok_or_else(|| "native AMX v2 receipt has no participant context".to_owned())?;
    let context = ExpectedNativeAmxV2Context {
        round: first_leg.prepare_qc.body.round,
        epoch: first_leg.prepare_qc.body.epoch,
    };
    if context.round.height != receipt.authority_context_height {
        return Err(
            "native AMX v2 round height differs from the receipt authority height".to_owned(),
        );
    }
    if context.epoch != expected_epoch {
        return Err("native AMX v2 epoch differs from its autonomous payload".to_owned());
    }
    Ok(context)
}

/// Validate a native AMX receipt against its exact route, coordinator proposal, and authority.
pub(crate) fn validate_native_amx_receipt_against_plan(
    receipt: &NativeAmxReceipt,
    coordinator_proposal: &iroha_data_model::block::consensus::LaneBlockProposalV1,
    entrypoint_hash: HashOf<TransactionEntrypoint>,
    plan: &crate::queue::RoutingPlan,
    expected_source_id: [u8; iroha_crypto::Hash::LENGTH],
    expected_chain_id_hash: Hash,
    dataspace_catalog: &DataSpaceCatalog,
    authority: &impl NativeAmxAuthorityContext,
    expected_v2_context: Option<ExpectedNativeAmxV2Context>,
) -> Result<(), String> {
    validate_native_amx_receipt_against_plan_with_predecessor_policy(
        receipt,
        coordinator_proposal,
        entrypoint_hash,
        plan,
        expected_source_id,
        expected_chain_id_hash,
        dataspace_catalog,
        authority,
        expected_v2_context,
        true,
    )
}

/// Revalidate a certified Native AMX receipt for historical diagnostics.
///
/// Every signed identity, route, incarnation, proposal, settlement, committee,
/// proof of possession, aggregate signature, and leg ordering check is
/// identical to admission. Only the requirement that each participant extend
/// the *currently latest* durable predecessor is relaxed, because a later
/// carrier may already have advanced the route.
pub(crate) fn validate_historical_native_amx_receipt_against_plan(
    receipt: &NativeAmxReceipt,
    coordinator_proposal: &iroha_data_model::block::consensus::LaneBlockProposalV1,
    entrypoint_hash: HashOf<TransactionEntrypoint>,
    plan: &crate::queue::RoutingPlan,
    expected_source_id: [u8; iroha_crypto::Hash::LENGTH],
    expected_chain_id_hash: Hash,
    dataspace_catalog: &DataSpaceCatalog,
    authority: &impl NativeAmxAuthorityContext,
    expected_v2_context: Option<ExpectedNativeAmxV2Context>,
) -> Result<(), String> {
    validate_native_amx_receipt_against_plan_with_predecessor_policy(
        receipt,
        coordinator_proposal,
        entrypoint_hash,
        plan,
        expected_source_id,
        expected_chain_id_hash,
        dataspace_catalog,
        authority,
        expected_v2_context,
        false,
    )
}

fn validate_native_amx_receipt_against_plan_with_predecessor_policy(
    receipt: &NativeAmxReceipt,
    coordinator_proposal: &iroha_data_model::block::consensus::LaneBlockProposalV1,
    entrypoint_hash: HashOf<TransactionEntrypoint>,
    plan: &crate::queue::RoutingPlan,
    expected_source_id: [u8; iroha_crypto::Hash::LENGTH],
    expected_chain_id_hash: Hash,
    dataspace_catalog: &DataSpaceCatalog,
    authority: &impl NativeAmxAuthorityContext,
    expected_v2_context: Option<ExpectedNativeAmxV2Context>,
    require_current_predecessor: bool,
) -> Result<(), String> {
    let Some(expected_v2_context) = expected_v2_context else {
        return Err("native AMX v2 receipt requires an authenticated height context".to_owned());
    };
    if receipt.version != 2 {
        return Err(format!(
            "unsupported native AMX receipt version {}",
            receipt.version
        ));
    }
    if receipt.source_id != expected_source_id {
        return Err("native AMX receipt source transaction mismatch".to_owned());
    }
    if receipt.chain_id_hash != expected_chain_id_hash {
        return Err("native AMX receipt chain identity mismatch".to_owned());
    }
    let coordinator = plan.coordinator_route();
    if receipt.lane_id != coordinator.lane_id || receipt.dataspace_id != coordinator.dataspace_id {
        return Err("native AMX receipt coordinator route mismatch".to_owned());
    }
    if receipt.authority_context_height == 0
        || receipt.lane_block_height == 0
        || receipt
            .lane_incarnation
            .as_ref()
            .iter()
            .all(|byte| *byte == 0)
        || receipt
            .coordinator_proposal_hash
            .as_ref()
            .iter()
            .all(|byte| *byte == 0)
    {
        return Err("native AMX receipt has invalid coordinator session coordinates".to_owned());
    }
    if !authority.route_active_at_height(
        receipt.lane_id,
        receipt.dataspace_id,
        receipt.authority_context_height,
    ) || authority.lane_incarnation_at_height(receipt.lane_id, receipt.authority_context_height)
        != Some(receipt.lane_incarnation)
    {
        return Err("native AMX receipt coordinator route or incarnation is stale".to_owned());
    }
    if receipt.plan_digest != plan.digest() {
        return Err("native AMX receipt plan digest mismatch".to_owned());
    }
    let crate::queue::RoutingPlan::NativeAmx(native_plan) = plan else {
        return Err("native AMX receipt attached to single-route plan".to_owned());
    };
    if !crate::native_amx::native_amx_participant_leg_count_within_limit(receipt.legs.len()) {
        return Err("native AMX receipt exceeds the participant-leg cap".to_owned());
    }
    crate::lane_consensus::validate_lane_block_proposal(coordinator_proposal)
        .map_err(|_| "native AMX coordinator proposal is malformed".to_owned())?;
    let descriptor = &coordinator_proposal.descriptor;
    if descriptor.lane_id != receipt.lane_id
        || descriptor.dataspace_id != receipt.dataspace_id
        || descriptor.lane_incarnation != receipt.lane_incarnation
        || descriptor.proposal_height != receipt.authority_context_height
        || descriptor.lane_block_height != receipt.lane_block_height
        || descriptor.lane_block_view != receipt.lane_block_view
        || coordinator_proposal.proposal_hash != receipt.coordinator_proposal_hash
        || descriptor
            .accepted_transaction_hashes
            .iter()
            .filter(|hash| **hash == Hash::from(entrypoint_hash))
            .count()
            != 1
    {
        return Err(
            "native AMX receipt does not bind the exact coordinator lane proposal".to_owned(),
        );
    }
    if expected_v2_context.round.height != receipt.authority_context_height {
        return Err("native AMX receipt authority height differs from its v2 context".to_owned());
    }

    let expected_participants = native_plan
        .participants
        .iter()
        .map(|leg| {
            let incarnation = authority
                .lane_incarnation_at_height(
                    leg.route.lane_id,
                    receipt.authority_context_height,
                )
                .ok_or_else(|| {
                    format!(
                        "native AMX participant lane {} has no active incarnation at authority height {}",
                        leg.route.lane_id.as_u32(),
                        receipt.authority_context_height
                    )
                })?;
            if !authority.route_active_at_height(
                leg.route.lane_id,
                leg.route.dataspace_id,
                receipt.authority_context_height,
            ) {
                return Err(format!(
                    "native AMX participant lane {} route is inactive at authority height {}",
                    leg.route.lane_id.as_u32(),
                    receipt.authority_context_height
                ));
            }
            Ok((leg.route.lane_id, leg.route.dataspace_id, incarnation))
        })
        .collect::<Result<Vec<_>, String>>()?;
    if receipt.legs.len() != expected_participants.len() {
        return Err("native AMX receipt participant legs are missing or extra".to_owned());
    }
    let mut seen_participants = BTreeSet::new();
    for leg in &receipt.legs {
        crate::native_amx::native_amx_participant_application_role(receipt, leg).map_err(
            |reason| format!("native AMX participant application role is invalid: {reason}"),
        )?;
        let participant = (
            leg.lane_id,
            leg.dataspace_id,
            leg.prepare_qc.body.participant_lane_incarnation,
        );
        if !expected_participants.contains(&participant) {
            return Err(format!(
                "native AMX receipt has unexpected participant lane {} dataspace {}",
                leg.lane_id.as_u32(),
                leg.dataspace_id.as_u64()
            ));
        }
        if !seen_participants.insert(participant) {
            return Err(format!(
                "native AMX receipt duplicates participant lane {} dataspace {}",
                leg.lane_id.as_u32(),
                leg.dataspace_id.as_u64()
            ));
        }
        let authoritative_validators = {
            let mut validators = authority.authoritative_lane_peer_ids_at_height(
                leg.lane_id,
                receipt.authority_context_height,
            );
            validators.sort();
            validators.dedup();
            validators.retain(|peer| {
                peer.public_key().try_algorithm().ok() == Some(iroha_crypto::Algorithm::BlsNormal)
            });
            validators
        };
        if authoritative_validators.is_empty()
            || authoritative_validators.len() > crate::native_amx::MAX_NATIVE_AMX_VALIDATORS
        {
            return Err(format!(
                "native AMX participant lane {} has an empty or oversized authoritative BLS committee at height {}",
                leg.lane_id.as_u32(),
                receipt.authority_context_height,
            ));
        }
        validate_native_amx_attestation_qc(
            receipt,
            leg,
            &leg.prepare_qc,
            NativeAmxPhase::Prepare,
            entrypoint_hash,
            expected_chain_id_hash,
            dataspace_catalog,
            authority,
            Some(expected_v2_context),
            Some(&authoritative_validators),
        )?;
        validate_native_amx_attestation_qc(
            receipt,
            leg,
            &leg.commit_qc,
            NativeAmxPhase::Commit,
            entrypoint_hash,
            expected_chain_id_hash,
            dataspace_catalog,
            authority,
            Some(expected_v2_context),
            Some(&authoritative_validators),
        )?;
        crate::native_amx::NativeAmxCommitRequestV2 {
            request: crate::native_amx::NativeAmxAttestationRequestV2 {
                body: leg.commit_qc.body,
                plan_legs: plan.legs(),
                coordinator_proposal: coordinator_proposal.clone(),
                participant_proposal: leg.participant_proposal.clone(),
                participant_settlement: leg.participant_settlement.clone(),
            },
            prepare_qc: leg.prepare_qc.clone(),
        }
        .validate_shape()
        .map_err(|error| format!("native AMX participant phase certificates disagree: {error}"))?;
        if require_current_predecessor
            && !authority.native_amx_participant_predecessor_is_current(&leg.participant_proposal)
        {
            return Err(format!(
                "native AMX participant lane {} dataspace {} does not extend the exact durable predecessor",
                leg.lane_id.as_u32(),
                leg.dataspace_id.as_u64(),
            ));
        }
    }
    if seen_participants != expected_participants.iter().copied().collect() {
        return Err("native AMX receipt is missing participant leg".to_owned());
    }
    if receipt
        .legs
        .iter()
        .map(|leg| {
            (
                leg.lane_id,
                leg.dataspace_id,
                leg.prepare_qc.body.participant_lane_incarnation,
            )
        })
        .ne(expected_participants.iter().copied())
    {
        return Err("native AMX receipt participant legs are reordered".to_owned());
    }
    Ok(())
}

#[cfg_attr(not(test), allow(dead_code))]
fn validate_native_amx_attestation_qc(
    receipt: &NativeAmxReceipt,
    leg: &NativeAmxLegRecordV2,
    qc: &NativeAmxAttestationQcV2,
    expected_phase: NativeAmxPhase,
    entrypoint_hash: HashOf<TransactionEntrypoint>,
    expected_chain_id_hash: Hash,
    dataspace_catalog: &DataSpaceCatalog,
    authority: &impl NativeAmxAuthorityContext,
    expected_v2_context: Option<ExpectedNativeAmxV2Context>,
    authoritative_validator_set: Option<&[PeerId]>,
) -> Result<(), String> {
    let body = &qc.body;
    if let Some(expected) = expected_v2_context
        && (body.round != expected.round || body.epoch != expected.epoch)
    {
        return Err(format!(
            "native AMX attestation context mismatch: expected round {:?} epoch {}, got round {:?} epoch {}",
            expected.round, expected.epoch, body.round, body.epoch
        ));
    }
    if qc.validator_set().is_empty()
        || qc.validator_set().len() > crate::native_amx::MAX_NATIVE_AMX_VALIDATORS
        || qc.validator_set().windows(2).any(|pair| pair[0] >= pair[1])
        || qc.signers_bitmap.len() > crate::native_amx::MAX_NATIVE_AMX_VALIDATORS.div_ceil(8)
        || qc.bls_aggregate_signature.len() != crate::native_amx::NATIVE_AMX_BLS_PROOF_BYTES
    {
        return Err(
            "native AMX attestation exceeds or violates a protocol resource cap".to_owned(),
        );
    }
    if body.chain_id_hash != expected_chain_id_hash || body.chain_id_hash != receipt.chain_id_hash {
        return Err("native AMX attestation chain identity mismatch".to_owned());
    }
    if body.source_id != receipt.source_id {
        return Err("native AMX attestation source transaction mismatch".to_owned());
    }
    if body.tx_entrypoint_hash != entrypoint_hash {
        return Err("native AMX attestation entrypoint hash mismatch".to_owned());
    }
    if body.plan_digest != receipt.plan_digest {
        return Err("native AMX attestation plan digest mismatch".to_owned());
    }
    if body.phase != expected_phase {
        return Err("native AMX attestation phase mismatch".to_owned());
    }
    if body.coordinator_lane_id != receipt.lane_id
        || body.coordinator_dataspace_id != receipt.dataspace_id
        || body.coordinator_lane_incarnation != receipt.lane_incarnation
    {
        return Err("native AMX attestation coordinator route/incarnation mismatch".to_owned());
    }
    if body.participant_lane_id != leg.lane_id || body.participant_dataspace_id != leg.dataspace_id
    {
        return Err("native AMX attestation participant route mismatch".to_owned());
    }
    let participant_descriptor = &leg.participant_proposal.descriptor;
    let participant_settlement_hash =
        iroha_data_model::nexus::compute_settlement_hash(&leg.participant_settlement)
            .map_err(|_| "native AMX participant settlement cannot be hashed".to_owned())?;
    if participant_descriptor.lane_id != leg.lane_id
        || participant_descriptor.dataspace_id != leg.dataspace_id
        || participant_descriptor.lane_incarnation != body.participant_lane_incarnation
        || participant_descriptor.proposal_height != body.authority_context_height
        || participant_descriptor.previous_lane_block_height
            != body.participant_previous_block_height
        || participant_descriptor.previous_lane_block_descriptor_hash
            != body.participant_previous_block_descriptor_hash
        || participant_descriptor.lane_block_height != body.participant_lane_block_height
        || participant_descriptor.lane_block_view != body.participant_lane_block_view
        || leg.participant_proposal.proposal_hash != body.participant_proposal_hash
        || participant_settlement_hash != leg.participant_settlement_hash
        || Hash::from(participant_settlement_hash) != body.participant_settlement_commitment
    {
        return Err("native AMX attestation participant finality mismatch".to_owned());
    }
    if body.round.height != receipt.authority_context_height
        || body.authority_context_height != receipt.authority_context_height
        || body.planned_coordinator_block_height != receipt.lane_block_height
        || body.coordinator_lane_block_view != receipt.lane_block_view
        || body.coordinator_proposal_hash != receipt.coordinator_proposal_hash
    {
        return Err("native AMX attestation coordinator session mismatch".to_owned());
    }
    let Some(expected_participant_incarnation) =
        authority.lane_incarnation_at_height(leg.lane_id, body.authority_context_height)
    else {
        return Err("native AMX attestation participant lane has no active incarnation".to_owned());
    };
    if body.participant_lane_incarnation != expected_participant_incarnation {
        return Err("native AMX attestation participant route/incarnation mismatch".to_owned());
    }
    let Ok(body_validator_count) = usize::try_from(body.participant_validator_count) else {
        return Err("native AMX attestation participant validator count is invalid".to_owned());
    };
    let Ok(body_min_quorum) = usize::try_from(body.participant_min_quorum) else {
        return Err("native AMX attestation participant quorum is invalid".to_owned());
    };
    if body_validator_count != qc.validator_set().len()
        || body_validator_count == 0
        || body_validator_count > crate::native_amx::MAX_NATIVE_AMX_VALIDATORS
        || body_min_quorum == 0
        || body_min_quorum > body_validator_count
        || body.participant_validator_set_hash != qc.validator_set_hash
    {
        return Err(
            "native AMX attestation signed participant committee context mismatch".to_owned(),
        );
    }
    if qc.validator_set_hash_version != VALIDATOR_SET_HASH_VERSION_V1 {
        return Err(format!(
            "native AMX attestation validator-set hash version mismatch: {}",
            qc.validator_set_hash_version
        ));
    }
    if qc.validator_set_hash != qc.computed_validator_set_hash() {
        return Err("native AMX attestation validator-set hash mismatch".to_owned());
    }
    if body.participant_validator_set_hash != qc.computed_validator_set_hash() {
        return Err(
            "native AMX attestation body does not bind the authoritative participant committee"
                .to_owned(),
        );
    }
    if authoritative_validator_set.is_some_and(|expected| qc.validator_set() != expected) {
        return Err(
            "native AMX attestation validator set is not the authoritative height committee"
                .to_owned(),
        );
    }
    let Some(dataspace) = dataspace_catalog
        .entries()
        .iter()
        .find(|entry| entry.id == leg.dataspace_id)
    else {
        return Err(format!(
            "native AMX attestation participant dataspace {} is unknown",
            leg.dataspace_id.as_u64()
        ));
    };
    let minimum_committee = usize::try_from(
        dataspace
            .fault_tolerance
            .saturating_mul(3)
            .saturating_add(1),
    )
    .unwrap_or(usize::MAX);
    if qc.validator_set().len() < minimum_committee {
        return Err(format!(
            "native AMX attestation validator set too small: expected at least {minimum_committee}, got {}",
            qc.validator_set().len()
        ));
    }

    let expected_bitmap_len = qc.validator_set().len().div_ceil(8);
    if qc.signers_bitmap.len() != expected_bitmap_len {
        return Err(format!(
            "native AMX attestation signer bitmap length mismatch: expected {expected_bitmap_len}, got {}",
            qc.signers_bitmap.len()
        ));
    }
    for (validator, pop) in qc.validators_with_pops() {
        if pop.len() != crate::native_amx::NATIVE_AMX_BLS_PROOF_BYTES
            || !crate::sumeragi::is_bls_normal_public_key(validator.public_key())
            || iroha_crypto::bls_normal_pop_verify(validator.public_key(), pop).is_err()
            || !authority.consensus_pop_matches_authority(
                leg.lane_id,
                validator,
                body.authority_context_height,
                pop,
            )
        {
            return Err(
                "native AMX attestation validator has invalid historical BLS proof-of-possession"
                    .to_owned(),
            );
        }
    }
    let mut signer_count = 0usize;
    let mut signer_keys = Vec::new();
    let mut signer_pops = Vec::new();
    for (byte_index, byte) in qc.signers_bitmap.iter().copied().enumerate() {
        if byte == 0 {
            continue;
        }
        let base = byte_index * 8;
        for bit in 0..8 {
            if byte & (1_u8 << bit) == 0 {
                continue;
            }
            let signer_index = base + bit;
            let Some((signer, signer_pop)) = qc.validators_with_pops().nth(signer_index) else {
                return Err(format!(
                    "native AMX attestation signer index {signer_index} exceeds validator set size {}",
                    qc.validator_set().len()
                ));
            };
            signer_count = signer_count.saturating_add(1);
            if !crate::sumeragi::is_bls_normal_public_key(signer.public_key()) {
                return Err("native AMX attestation signer is not a BLS normal key".to_owned());
            }
            signer_keys.push(signer.public_key());
            signer_pops.push(signer_pop.to_vec());
        }
    }
    let required_quorum =
        crate::sumeragi::network_topology::commit_quorum_from_len(qc.validator_set().len()).max(1);
    if body_min_quorum != required_quorum {
        return Err("native AMX attestation signed quorum policy mismatch".to_owned());
    }
    if signer_count < required_quorum {
        return Err(format!(
            "native AMX attestation quorum not met: expected {required_quorum}, got {signer_count}"
        ));
    }
    if qc.bls_aggregate_signature.is_empty() {
        return Err("native AMX attestation aggregate signature missing".to_owned());
    }
    let signer_pop_refs = signer_pops.iter().map(Vec::as_slice).collect::<Vec<_>>();
    iroha_crypto::bls_normal_verify_preaggregated_same_message(
        &body.signature_preimage(),
        &qc.bls_aggregate_signature,
        &signer_keys,
        &signer_pop_refs,
    )
    .map_err(|_| "native AMX attestation aggregate signature invalid".to_owned())?;
    Ok(())
}

fn lane_relay_envelopes_for_block(
    block_header: &BlockHeader,
    da_commitment_hash: Option<HashOf<DaCommitmentBundle>>,
    lane_settlement_commitments: &[LaneBlockCommitment],
    lane_summaries: &BTreeMap<LaneId, LaneSummary>,
    lane_payload_coordinates: &BTreeMap<(LaneId, DataSpaceId), LanePayloadCoordinate>,
) -> Result<Vec<LaneRelayEnvelope>, BlockValidationError> {
    lane_settlement_commitments
        .iter()
        .map(|commitment| {
            let rbc_bytes_total = lane_summaries
                .get(&commitment.lane_id)
                .map_or(0, |summary| summary.rbc_bytes_total);

            let coordinate = lane_payload_coordinates
                .get(&(commitment.lane_id, commitment.dataspace_id))
                .ok_or_else(|| {
                    BlockValidationError::ExecutionContextInvalid(format!(
                        "settled lane {} dataspace {} has no exact lane payload ownership",
                        commitment.lane_id.as_u32(),
                        commitment.dataspace_id.as_u64()
                    ))
                })?;
            LaneRelayEnvelope::new(
                *block_header,
                None,
                da_commitment_hash,
                commitment.clone(),
                rbc_bytes_total,
            )
            .map_err(|err| {
                BlockValidationError::ExecutionContextInvalid(format!(
                    "settled lane relay envelope is invalid: {err}"
                ))
            })
            .map(|envelope| {
                envelope
                    .with_lane_block_descriptor_hash(Some(coordinate.lane_block_descriptor_hash))
            })
        })
        .collect()
}

fn attach_manifest_roots_to_relays(
    envelopes: &mut [LaneRelayEnvelope],
    manifest_roots: &BTreeMap<DataSpaceId, [u8; 32]>,
) {
    for envelope in envelopes {
        envelope.manifest_root = manifest_roots.get(&envelope.dataspace_id).copied();
    }
}

#[cfg_attr(not(feature = "telemetry"), allow(dead_code))]
#[derive(Clone, Debug)]
struct LaneSettlementBufferConfig {
    account_id: AccountId,
    asset_definition_id: AssetDefinitionId,
    capacity: XorQuantity,
}

#[cfg_attr(not(feature = "telemetry"), allow(dead_code))]
#[derive(Clone)]
pub(crate) struct SettlementBufferSnapshot {
    config: LaneSettlementBufferConfig,
    remaining: XorQuantity,
    status: BufferStatus,
}

#[cfg_attr(not(feature = "telemetry"), allow(dead_code))]
impl SettlementBufferSnapshot {
    pub(crate) fn remaining(&self) -> &XorQuantity {
        &self.remaining
    }

    pub(crate) fn capacity(&self) -> &XorQuantity {
        &self.config.capacity
    }

    pub(crate) fn status(&self) -> BufferStatus {
        self.status
    }
}

fn parse_lane_settlement_buffer_config(
    world: &impl WorldReadOnly,
    dataspace_catalog: &DataSpaceCatalog,
    lane: &LaneConfig,
    now_ms: u64,
) -> Result<Option<LaneSettlementBufferConfig>, String> {
    let account_raw = lane.metadata.get("settlement.buffer_account");
    let asset_raw = lane.metadata.get("settlement.buffer_asset");
    let capacity_raw = lane.metadata.get("settlement.buffer_capacity");

    let (account_raw, asset_raw, capacity_raw) = match (account_raw, asset_raw, capacity_raw) {
        (Some(account), Some(asset), Some(capacity)) => (account, asset, capacity),
        (None, None, None) => return Ok(None),
        _ => {
            return Err(format!(
                "lane `{}` must define settlement.buffer_account, settlement.buffer_asset, and settlement.buffer_capacity together",
                lane.alias
            ));
        }
    };

    let account_id =
        parse_account_literal_with_world(world, dataspace_catalog, account_raw, now_ms)
            .ok_or_else(|| format!("invalid settlement buffer account `{account_raw}`"))?;
    let asset_definition_id = AssetDefinitionId::parse_address_literal(asset_raw)
        .map_err(|error| format!("invalid settlement buffer asset `{asset_raw}`: {error}"))?;
    let capacity = capacity_raw.parse::<XorQuantity>().map_err(|error| {
        format!("invalid exact settlement buffer capacity `{capacity_raw}`: {error}")
    })?;
    if capacity.to_string() != capacity_raw.as_str() {
        return Err(format!(
            "settlement buffer capacity `{capacity_raw}` is not canonical; expected `{capacity}`"
        ));
    }
    if capacity.is_zero() {
        return Err("settlement buffer capacity must be positive".to_owned());
    }

    Ok(Some(LaneSettlementBufferConfig {
        account_id,
        asset_definition_id,
        capacity,
    }))
}

fn compute_settlement_buffer_snapshot(
    state_block: &StateBlock,
    lane_id: LaneId,
) -> Result<Option<SettlementBufferSnapshot>, String> {
    let lane = lane_metadata_by_id(state_block, lane_id)
        .ok_or_else(|| format!("unknown settlement lane {}", lane_id.as_u32()))?;
    let config = parse_lane_settlement_buffer_config(
        &state_block.world,
        &state_block.nexus.dataspace_catalog,
        lane,
        u64::try_from(state_block._curr_block.creation_time().as_millis()).unwrap_or(u64::MAX),
    )?;
    let Some(config) = config else {
        return Ok(None);
    };
    let asset_id = AssetId::new(
        config.asset_definition_id.clone(),
        config.account_id.clone(),
    );
    let assets = state_block.world.assets();
    let remaining = assets.get(&asset_id).map_or_else(
        || Ok(XorQuantity::zero()),
        |value| {
            XorQuantity::try_from_quantity(value.as_ref().clone()).map_err(|error| {
                format!(
                    "settlement buffer asset `{asset_id}` violates the XOR quantity domain: {error}"
                )
            })
        },
    )?;

    let status = state_block
        .settlement_engine()
        .evaluate_buffer(&remaining, &config.capacity)
        .map_err(|error| format!("invalid settlement buffer policy: {error}"))?;

    Ok(Some(SettlementBufferSnapshot {
        config,
        remaining,
        status,
    }))
}

fn lane_metadata_by_id<'state>(
    state_block: &'state StateBlock<'state>,
    lane_id: LaneId,
) -> Option<&'state LaneConfig> {
    state_block
        .nexus
        .lane_catalog
        .lanes()
        .iter()
        .find(|lane| lane.id == lane_id)
}

#[cfg(feature = "telemetry")]
fn liquidity_profile_label(profile: LiquidityProfile) -> &'static str {
    match profile {
        LiquidityProfile::Tier1 => "tier1-deep",
        LiquidityProfile::Tier2 => "tier2-medium",
        LiquidityProfile::Tier3 => "tier3-thin",
    }
}

#[cfg(feature = "telemetry")]
fn record_lane_settlement_metrics(
    telemetry: &crate::telemetry::StateTelemetry,
    lane_id: LaneId,
    dataspace_id: DataSpaceId,
    builder: &LaneSettlementBuilder,
) {
    let xor_due_micro =
        crate::settlement::quantity_to_micro_units_saturating_for_telemetry(&builder.total_xor_due);
    let xor_variance_micro = crate::settlement::quantity_to_micro_units_saturating_for_telemetry(
        &builder.total_xor_variance,
    );
    let swapline = builder
        .swap_evidence
        .as_ref()
        .map(|e| (liquidity_profile_label(e.liquidity_profile), xor_due_micro));
    let haircut_bps = builder.swap_evidence.as_ref().map_or(0, |e| e.epsilon_bps);
    telemetry.record_lane_settlement_snapshot_metrics(
        lane_id,
        dataspace_id,
        xor_due_micro,
        xor_variance_micro,
        haircut_bps,
        swapline,
        builder.buffer_snapshot.as_ref(),
    );
    let lane_label = lane_id.as_u32().to_string();
    let dataspace_label = dataspace_id.as_u64().to_string();
    telemetry.inc_settlement_haircut_total(
        lane_label.as_str(),
        dataspace_label.as_str(),
        xor_variance_micro,
    );
    for (asset_id, count) in &builder.source_counts {
        if *count == 0 {
            continue;
        }
        let asset_label = asset_id.to_string();
        telemetry.inc_settlement_conversion_total(
            lane_label.as_str(),
            dataspace_label.as_str(),
            asset_label.as_str(),
            *count,
        );
    }
}
use std::sync::Arc;

#[cfg(feature = "telemetry")]
use crate::queue::{LaneSchedulingLimits, QueueLimits};
use crate::{
    executor::{
        charge_fees_for_applied_overlay_with_encoded_len, charge_fees_for_rejected_live_batch,
    },
    kura::{
        PipelineDagSnapshot, PipelineRecoverySidecar, PipelineSidecarEnqueueResult,
        PipelineTxSnapshot,
    },
    pipeline::{
        gpu::{self, AccessTriplet},
        overlay::TxOverlay,
        smallset::sort_dedup_u32_in_place,
    },
    prelude::*,
    queue::{
        evaluate_policy_plan_with_nexus_and_world_at_block_height, resolve_routing_decision,
        routing_ledger,
    },
    smartcontracts::isi::triggers::{set::SetReadOnly, specialized::LoadedActionTrait},
    state::{
        State, StateBlock, StatelessValidationContext, WorldReadOnly,
        compute_confidential_feature_digest,
    },
    sumeragi::{VotingBlock, network_topology::Topology, status},
    tx::{
        AcceptTransactionFail, LaneAssignment, SignatureRejectionCode, SignatureVerificationFail,
        enforce_fraud_policy,
    },
};
type CommittedBlockEval = Result<CommittedBlock, (Box<ValidBlock>, Box<BlockValidationError>)>;
type WithCommittedBlockEvents = WithEvents<CommittedBlockEval>;

struct PreparedBlockTransaction {
    metadata: crate::tx::PreparedTransactionMetadata,
}

const QUARANTINE_METADATA_KEY: &str = "quarantine";

/// Classify a transaction from its authenticated metadata.
///
/// Only the exact Norito JSON boolean `true` opts into the quarantine lane.
/// Missing values, `false`, and string or numeric lookalikes remain in the
/// normal lane.
fn is_quarantine_transaction(tx: &SignedTransaction) -> bool {
    let Ok(key) = iroha_data_model::name::Name::from_str(QUARANTINE_METADATA_KEY) else {
        return false;
    };
    tx.metadata()
        .get(&key)
        .and_then(|value| value.clone().try_into_any_norito::<bool>().ok())
        .unwrap_or(false)
}

#[derive(Clone)]
struct AccessIds {
    reads: SmallVec<[u32; 8]>,
    writes: SmallVec<[u32; 8]>,
}

struct AccessDependencyTracker {
    last_writer: Vec<Option<usize>>,
    open_readers: Vec<SmallVec<[usize; 4]>>,
}

impl AccessDependencyTracker {
    fn new(key_count: usize) -> Self {
        Self {
            last_writer: vec![None; key_count],
            open_readers: vec![SmallVec::new(); key_count],
        }
    }

    fn parents(&mut self, idx: usize, access: &AccessIds) -> SmallVec<[usize; 8]> {
        let mut parents = SmallVec::new();
        for &key in access.reads.iter() {
            if let Some(writer) = self.last_writer[key as usize] {
                parents.push(writer);
            }
            self.open_readers[key as usize].push(idx);
        }
        for &key in access.writes.iter() {
            let key = key as usize;
            if let Some(writer) = self.last_writer[key] {
                parents.push(writer);
            }
            parents.extend(std::mem::take(&mut self.open_readers[key]));
            self.last_writer[key] = Some(idx);
        }
        parents.sort_unstable();
        dedup_sorted_usize_smallvec(&mut parents);
        parents
    }
}

fn union_access_dependencies(dsu: &mut DisjointSet, access_ids: &[AccessIds], key_count: usize) {
    let mut dependencies = AccessDependencyTracker::new(key_count);
    for (idx, access) in access_ids.iter().enumerate() {
        for parent in dependencies.parents(idx, access) {
            dsu.union(idx, parent);
        }
    }
}

const GLOBAL_WILDCARD_KEY: &str = "*";
const STATE_KEY_PREFIX: &str = "state:";
const STATE_WILDCARD_SUFFIX: &str = "[*]";

fn state_wildcard_base(key: &str) -> Option<&str> {
    let rest = key.strip_prefix(STATE_KEY_PREFIX)?;
    if rest == "*" {
        return Some("*");
    }
    rest.strip_suffix(STATE_WILDCARD_SUFFIX)
}

fn state_map_entry_base(key: &str) -> Option<&str> {
    let rest = key.strip_prefix(STATE_KEY_PREFIX)?;
    let (base, _) = rest.split_once('/')?;
    if base.is_empty() {
        return None;
    }
    Some(base)
}

fn state_wildcard_key(base: &str) -> String {
    if base == "*" {
        format!("{STATE_KEY_PREFIX}*")
    } else {
        format!("{STATE_KEY_PREFIX}{base}{STATE_WILDCARD_SUFFIX}")
    }
}

fn union_from_sorted_triplets(
    dsu: &mut DisjointSet,
    triplets: &[crate::pipeline::gpu::AccessTriplet],
) {
    use iroha_primitives::small::SmallVec;

    let mut cur_key: Option<u32> = None;
    let mut last_writer: Option<usize> = None;
    let mut open_readers: SmallVec<[usize; 8]> = SmallVec::new();
    for entry in triplets {
        if cur_key != Some(entry.key) {
            cur_key = Some(entry.key);
            last_writer = None;
            open_readers.0.clear();
        }

        if entry.flag == 0 {
            if let Some(writer) = last_writer {
                dsu.union(entry.tx_index, writer);
            }
            open_readers.push(entry.tx_index);
        } else {
            if let Some(writer) = last_writer {
                dsu.union(entry.tx_index, writer);
            }
            for &reader in open_readers.iter() {
                dsu.union(entry.tx_index, reader);
            }
            open_readers.0.clear();
            last_writer = Some(entry.tx_index);
        }
    }
}

#[allow(clippy::explicit_iter_loop)]
fn intern_access(access: &[crate::pipeline::access::AccessSet]) -> (usize, Vec<AccessIds>) {
    use std::collections::{BTreeMap, BTreeSet};

    let mut wildcard_bases: BTreeSet<String> = BTreeSet::new();
    let mut global_present = false;
    for aset in access.iter() {
        for key in aset.read_keys.iter().chain(aset.write_keys.iter()) {
            if key == GLOBAL_WILDCARD_KEY {
                global_present = true;
            }
            if let Some(base) = state_wildcard_base(key) {
                wildcard_bases.insert(base.to_string());
            }
        }
    }

    let mut wildcard_keys: BTreeMap<String, String> = BTreeMap::new();
    for base in &wildcard_bases {
        wildcard_keys.insert(base.clone(), state_wildcard_key(base));
    }

    let mut map: BTreeMap<&str, u32> = BTreeMap::new();
    // Assign stable IDs by iterating lexicographically over all keys
    for aset in access.iter() {
        for k in aset.read_keys.iter() {
            map.entry(k.as_str()).or_insert(u32::MAX);
        }
        for k in aset.write_keys.iter() {
            map.entry(k.as_str()).or_insert(u32::MAX);
        }
    }
    for k in wildcard_keys.values() {
        map.entry(k.as_str()).or_insert(u32::MAX);
    }
    if global_present {
        map.entry(GLOBAL_WILDCARD_KEY).or_insert(u32::MAX);
    }

    let mut next: u32 = 0;
    for value in map.values_mut() {
        *value = next;
        next = next.saturating_add(1);
    }

    let key_count = next as usize;
    let mut out: Vec<AccessIds> = Vec::with_capacity(access.len());
    for aset in access.iter() {
        let mut reads: SmallVec<[u32; 8]> = SmallVec::new();
        let mut writes: SmallVec<[u32; 8]> = SmallVec::new();
        let has_global = aset.read_keys.contains(GLOBAL_WILDCARD_KEY)
            || aset.write_keys.contains(GLOBAL_WILDCARD_KEY);
        let add_state_wildcard = |key: &str, reads: &mut SmallVec<[u32; 8]>| {
            if let Some(base) = state_map_entry_base(key) {
                if let Some(wildcard_key) = wildcard_keys.get(base) {
                    reads.push(*map.get(wildcard_key.as_str()).expect("key interned"));
                }
            }
            if wildcard_bases.contains("*") && key.starts_with(STATE_KEY_PREFIX) {
                if state_wildcard_base(key) == Some("*") {
                    return;
                }
                if let Some(wildcard_key) = wildcard_keys.get("*") {
                    reads.push(*map.get(wildcard_key.as_str()).expect("key interned"));
                }
            }
        };
        for key in aset.read_keys.iter() {
            if state_wildcard_base(key).is_some() {
                writes.push(*map.get(key.as_str()).expect("all keys interned"));
            } else {
                reads.push(*map.get(key.as_str()).expect("all keys interned"));
            }
            add_state_wildcard(key, &mut reads);
        }
        for key in aset.write_keys.iter() {
            writes.push(*map.get(key.as_str()).expect("all keys interned"));
            add_state_wildcard(key, &mut reads);
        }
        if has_global {
            writes.push(*map.get(GLOBAL_WILDCARD_KEY).expect("all keys interned"));
        } else if global_present {
            reads.push(*map.get(GLOBAL_WILDCARD_KEY).expect("all keys interned"));
        }
        let len_reads = sort_dedup_u32_in_place(reads.0.as_mut_slice());
        reads.0.truncate(len_reads);
        let len_writes = sort_dedup_u32_in_place(writes.0.as_mut_slice());
        writes.0.truncate(len_writes);
        out.push(AccessIds { reads, writes });
    }

    (key_count, out)
}

#[allow(clippy::explicit_iter_loop)]
fn dag_fingerprint(
    key_count: usize,
    access_ids: &[AccessIds],
    call_hashes: &[HashOf<TransactionEntrypoint>],
) -> [u8; 32] {
    use sha2::{Digest, Sha256};

    let mut h = Sha256::new();
    h.update((key_count as u64).to_le_bytes());
    for aset in access_ids.iter() {
        h.update((aset.reads.len() as u64).to_le_bytes());
        for &r in aset.reads.iter() {
            h.update(r.to_le_bytes());
        }
        h.update((aset.writes.len() as u64).to_le_bytes());
        for &w in aset.writes.iter() {
            h.update(w.to_le_bytes());
        }
    }
    for hash in call_hashes.iter() {
        h.update(hash.as_ref());
    }

    h.finalize().into()
}

fn expected_pipeline_dag_fingerprint(
    height: u64,
    block_hash: HashOf<BlockHeader>,
    call_hashes: &[HashOf<TransactionEntrypoint>],
    sidecar: &PipelineRecoverySidecar,
) -> Option<[u8; 32]> {
    if sidecar.height != height {
        iroha_logger::debug!(
            height,
            sidecar_height = sidecar.height,
            "pipeline sidecar height mismatch; ignoring expected DAG fingerprint"
        );
        return None;
    }
    if sidecar.block_hash != block_hash {
        iroha_logger::debug!(
            height,
            expected = %block_hash,
            actual = %sidecar.block_hash,
            "pipeline sidecar block hash mismatch; ignoring expected DAG fingerprint"
        );
        return None;
    }
    let matches_block = sidecar.txs.len() == call_hashes.len()
        && sidecar
            .txs
            .iter()
            .zip(call_hashes.iter())
            .all(|(tx, hash)| tx.hash == *hash);
    if !matches_block {
        iroha_logger::debug!(
            height,
            sidecar_txs = sidecar.txs.len(),
            block_txs = call_hashes.len(),
            "pipeline sidecar does not match block transactions; ignoring expected DAG fingerprint"
        );
        return None;
    }
    Some(sidecar.dag.fingerprint)
}

fn conflict_rate_bps(vertices: u64, edges: u64) -> u64 {
    if vertices < 2 {
        return 0;
    }
    let max_edges = u128::from(vertices) * u128::from(vertices - 1) / 2;
    if max_edges == 0 {
        return 0;
    }
    let bps = u128::from(edges).saturating_mul(10_000) / max_edges;
    u64::try_from(bps).unwrap_or(u64::MAX)
}

pub(crate) fn parse_account_literal_with_world(
    world: &impl WorldReadOnly,
    dataspace_catalog: &DataSpaceCatalog,
    input: &str,
    now_ms: u64,
) -> Option<AccountId> {
    let literal = input.trim();
    if literal.is_empty() {
        return None;
    }

    AccountId::parse_encoded(literal)
        .ok()
        .map(iroha_data_model::account::ParsedAccountId::into_account_id)
        .or_else(|| {
            let alias = AccountAlias::from_literal(literal, dataspace_catalog).ok()?;
            resolve_account_alias_in_world(world, dataspace_catalog, &alias, now_ms)
        })
}

pub(crate) fn resolve_account_alias_in_world(
    world: &impl WorldReadOnly,
    dataspace_catalog: &DataSpaceCatalog,
    alias: &AccountAlias,
    now_ms: u64,
) -> Option<AccountId> {
    crate::sns::resolve_active_account_alias(world, dataspace_catalog, alias, now_ms)
}

pub(crate) fn parse_asset_definition_literal_with_world(
    world: &impl WorldReadOnly,
    input: &str,
    now_ms: u64,
) -> Option<AssetDefinitionId> {
    let literal = input.trim();
    if literal.is_empty() {
        return None;
    }

    AssetDefinitionId::parse_address_literal(literal)
        .ok()
        .or_else(|| {
            AssetDefinitionAlias::from_str(literal)
                .ok()
                .and_then(|alias| world.asset_definition_id_by_alias_at(&alias, now_ms))
        })
}

fn parse_account_from_access_key(
    world: &impl WorldReadOnly,
    dataspace_catalog: &DataSpaceCatalog,
    key: &str,
    now_ms: u64,
) -> Option<AccountId> {
    if let Some(rest) = key.strip_prefix("account:") {
        parse_account_literal_with_world(world, dataspace_catalog, rest, now_ms)
    } else if let Some(rest) = key.strip_prefix("account.detail:") {
        let (account_raw, _) = rest.split_once(':')?;
        parse_account_literal_with_world(world, dataspace_catalog, account_raw, now_ms)
    } else {
        None
    }
}

fn warm_overlay_chunk(overlay: &TxOverlay, chunk_size: usize) -> usize {
    let chunk = chunk_size.max(1);
    let mut warmed = 0usize;
    for instr in overlay.instructions().take(chunk) {
        let _ = black_box(instr.id());
        warmed = warmed.saturating_add(1);
    }
    warmed
}

enum DetachedMetadataTarget {
    Account(AccountId),
    Nft(iroha_data_model::nft::NftId),
}

fn detached_metadata_target(instruction: &InstructionBox) -> Option<DetachedMetadataTarget> {
    if let Some(set) = instruction.as_any().downcast_ref::<SetKeyValueBox>() {
        return match set {
            SetKeyValueBox::Account(set) => {
                Some(DetachedMetadataTarget::Account(set.object.clone()))
            }
            SetKeyValueBox::Nft(set) => Some(DetachedMetadataTarget::Nft(set.object.clone())),
            _ => None,
        };
    }
    if let Some(remove) = instruction.as_any().downcast_ref::<RemoveKeyValueBox>() {
        return match remove {
            RemoveKeyValueBox::Account(remove) => {
                Some(DetachedMetadataTarget::Account(remove.object.clone()))
            }
            RemoveKeyValueBox::Nft(remove) => {
                Some(DetachedMetadataTarget::Nft(remove.object.clone()))
            }
            _ => None,
        };
    }
    if let Some(set) = instruction
        .as_any()
        .downcast_ref::<iroha_data_model::isi::SetKeyValue<iroha_data_model::account::Account>>()
    {
        return Some(DetachedMetadataTarget::Account(set.object.clone()));
    }
    if let Some(set) = instruction
        .as_any()
        .downcast_ref::<iroha_data_model::isi::SetKeyValue<iroha_data_model::nft::Nft>>()
    {
        return Some(DetachedMetadataTarget::Nft(set.object.clone()));
    }
    if let Some(remove) = instruction
        .as_any()
        .downcast_ref::<iroha_data_model::isi::RemoveKeyValue<iroha_data_model::account::Account>>()
    {
        return Some(DetachedMetadataTarget::Account(remove.object.clone()));
    }
    instruction
        .as_any()
        .downcast_ref::<iroha_data_model::isi::RemoveKeyValue<iroha_data_model::nft::Nft>>()
        .map(|remove| DetachedMetadataTarget::Nft(remove.object.clone()))
}

fn detached_metadata_rejection(
    delta: &crate::state::DetachedStateTransactionDelta,
    world: &crate::state::WorldBlock<'_>,
    authority: &AccountId,
    target: DetachedMetadataTarget,
    now_ms: u64,
) -> Option<TransactionRejectionReason> {
    let (allowed, denied) = match target {
        DetachedMetadataTarget::Account(account_id) => (
            delta.can_modify_account_metadata(world, authority, &account_id, now_ms),
            "Can't set value to the metadata of another account",
        ),
        DetachedMetadataTarget::Nft(nft_id) => (
            delta.can_modify_nft_metadata(world, authority, &nft_id),
            "Can't modify NFT from domain owned by another account",
        ),
    };
    match allowed {
        Ok(true) => None,
        Ok(false) => Some(TransactionRejectionReason::Validation(
            iroha_data_model::ValidationFail::NotPermitted(denied.to_owned()),
        )),
        Err(error) => Some(TransactionRejectionReason::Validation(error)),
    }
}

fn is_detached_asset_transfer(instruction: &InstructionBox) -> bool {
    instruction
        .as_any()
        .downcast_ref::<TransferBox>()
        .is_some_and(|transfer| matches!(transfer, TransferBox::Asset(_)))
        || instruction.as_any().is::<iroha_data_model::isi::Transfer<
            iroha_data_model::asset::Asset,
            Quantity,
            iroha_data_model::account::Account,
        >>()
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct PrefetchStats {
    account_loaded: bool,
    tx_sequence_loaded: bool,
    permissions_touched: usize,
    roles_touched: usize,
}

fn prefetch_account_stores(state_block: &StateBlock<'_>, account_id: &AccountId) -> PrefetchStats {
    let mut stats = PrefetchStats::default();
    if let Some(account) = state_block.world.accounts.get(account_id) {
        let _ = black_box(account);
        stats.account_loaded = true;
    }

    if let Some(seq) = state_block.world.tx_sequences.get(account_id) {
        let _ = black_box(seq);
        stats.tx_sequence_loaded = true;
    }

    if let Some(perms) = state_block.world.account_permissions.get(account_id) {
        for perm in perms {
            let _ = black_box(perm);
            stats.permissions_touched = stats.permissions_touched.saturating_add(1);
        }
    }

    for (role, ()) in state_block.world.account_roles.iter() {
        if role.account == *account_id {
            let _ = black_box(role);
            stats.roles_touched = stats.roles_touched.saturating_add(1);
        }
    }
    stats
}

#[cfg(test)]
mod prefetch_tests {
    use iroha_data_model::{
        Registrable,
        account::{
            Account, AccountAlias, AccountAliasDomain, AccountDetails, AccountDomainSelector,
            AccountValue,
        },
        asset::AssetDefinitionId,
        block::BlockHeader,
        domain::{Domain, DomainId},
        isi::{InstructionBox, Log},
        name::Name,
        nexus::{DataSpaceCatalog, DataSpaceId, DataSpaceMetadata, LaneConfig},
        role::RoleId,
    };
    use iroha_logger::Level;
    use iroha_test_samples::ALICE_ID;
    use nonzero_ext::nonzero;

    use super::*;
    use crate::{
        kura::Kura,
        query::store::LiveQueryStore,
        role::RoleIdWithOwner,
        state::{State, World},
    };

    fn install_alias_record(
        world: &mut World,
        alias: AccountAlias,
        account_id: &AccountId,
        catalog: &DataSpaceCatalog,
    ) {
        let selector = crate::sns::selector_for_account_alias(&alias, catalog)
            .expect("test SNS selector should be valid");
        let address = iroha_data_model::account::AccountAddress::from_account_id(account_id)
            .expect("test account address should be valid");
        let lease = iroha_data_model::sns::NameRecordV1::new(
            selector.clone(),
            account_id.clone(),
            vec![iroha_data_model::sns::NameControllerV1::account(&address)],
            0,
            0,
            u64::MAX,
            u64::MAX,
            u64::MAX,
            iroha_data_model::metadata::Metadata::default(),
        );
        world.smart_contract_state_mut_for_testing().insert(
            crate::sns::record_storage_key(&selector),
            norito::codec::Encode::encode(&lease),
        );
        world
            .account_aliases
            .insert(alias.clone(), account_id.clone());
        world.account_rekey_records.insert(
            alias.clone(),
            iroha_data_model::account::rekey::AccountRekeyRecord::new(alias, account_id.clone()),
        );
    }

    #[test]
    fn parse_account_key_variants() {
        let alice = (*ALICE_ID).clone();
        let wonderland: DomainId =
            DomainId::try_new("wonderland", "universal").expect("wonderland domain");
        let mut world = World::new();
        let selector =
            AccountDomainSelector::from_domain(&wonderland).expect("selector from domain");
        world.domain_selectors.insert(selector, wonderland);
        let world_view = world.view();
        let detail_key = format!("account.detail:{alice}:quota");
        let expected = alice.clone();

        assert_eq!(
            parse_account_from_access_key(
                &world_view,
                &DataSpaceCatalog::default(),
                &format!("account:{alice}"),
                0,
            ),
            Some(expected.clone())
        );
        assert_eq!(
            parse_account_from_access_key(
                &world_view,
                &DataSpaceCatalog::default(),
                &detail_key,
                0,
            ),
            Some(expected.clone())
        );
        assert_eq!(expected.subject_id(), alice.subject_id());
        assert!(
            parse_account_from_access_key(
                &world_view,
                &DataSpaceCatalog::default(),
                "asset:coin#wonderland",
                0,
            )
            .is_none()
        );
    }

    #[test]
    fn parse_account_literal_rejects_i105_with_domain_suffix() {
        let alice = (*ALICE_ID).clone();
        let wonderland: DomainId =
            DomainId::try_new("wonderland", "universal").expect("wonderland domain");
        let domain = Domain::new(wonderland.clone()).build(&alice);
        let account = Account::new(alice.clone()).build(&alice);
        let world = World::with([domain], [account], []);
        let world_view = world.view();

        let i105 = alice.canonical_i105().expect("i105 encoding");
        let literal = format!("{i105}@{wonderland}");
        assert_eq!(
            parse_account_literal_with_world(
                &world_view,
                &DataSpaceCatalog::default(),
                &literal,
                0,
            ),
            None
        );
    }

    #[test]
    fn parse_account_literal_accepts_encoded_without_selector_registry() {
        let alice = (*ALICE_ID).clone();
        let wonderland: DomainId =
            DomainId::try_new("wonderland", "universal").expect("wonderland domain");
        let domain = Domain::new(wonderland.clone()).build(&alice);
        let account = Account::new(alice.clone()).build(&alice);
        let mut world = World::with([domain], [account], []);
        // Parsing should not depend on selector-index state.
        world.domain_selectors = Default::default();
        let world_view = world.view();

        let i105 = alice.canonical_i105().expect("i105 encoding");
        assert_eq!(
            parse_account_literal_with_world(&world_view, &DataSpaceCatalog::default(), &i105, 0,),
            Some(alice)
        );
    }

    #[test]
    fn parse_account_literal_accepts_canonical_i105_without_domain_materialization() {
        let account = (*ALICE_ID).clone();
        let alpha: DomainId = DomainId::try_new("alpha", "universal").expect("alpha domain");
        let world = World::with(
            [Domain::new(alpha).build(&account)],
            [Account::new(account.clone()).build(&account)],
            [],
        );
        let world_view = world.view();

        let encoded = account
            .canonical_i105()
            .expect("canonical I105 account literal");
        assert_eq!(
            parse_account_literal_with_world(
                &world_view,
                &DataSpaceCatalog::default(),
                &encoded,
                0,
            ),
            Some(account),
            "canonical I105 account ids must remain valid without domain-linked account materialization"
        );
    }

    #[test]
    fn parse_account_literal_resolves_on_chain_alias_literals() {
        let domain_id: DomainId = DomainId::try_new("ivm", "universal").expect("domain");
        let account_id = (*ALICE_ID).clone();
        let alias = AccountAlias::new(
            Name::from_str("gas").expect("alias name"),
            Some(AccountAliasDomain::new(domain_id.name().clone())),
            DataSpaceId::UNIVERSAL,
        );
        let mut world = World::with(
            [Domain::new(domain_id.clone()).build(&account_id)],
            [Account::new(account_id.clone()).build(&account_id)],
            [],
        );
        install_alias_record(&mut world, alias, &account_id, &DataSpaceCatalog::default());
        let world_view = world.view();

        assert_eq!(
            parse_account_literal_with_world(
                &world_view,
                &DataSpaceCatalog::default(),
                "gas@ivm.universal",
                0,
            ),
            Some(account_id),
            "account selectors must resolve active on-chain aliases to canonical account ids"
        );
    }

    #[test]
    fn parse_account_literal_resolves_aliases_in_non_default_dataspaces() {
        let account_id = (*ALICE_ID).clone();
        let alias = AccountAlias::domainless(
            Name::from_str("treasury").expect("alias name"),
            DataSpaceId::new(7),
        );
        let catalog = DataSpaceCatalog::new(vec![
            DataSpaceMetadata::default(),
            DataSpaceMetadata {
                id: DataSpaceId::new(7),
                alias: "retail".to_owned(),
                description: None,
                fault_tolerance: 1,
            },
        ])
        .expect("dataspace catalog");
        let mut world = World::with(
            [],
            [Account::new(account_id.clone()).build(&account_id)],
            [],
        );
        install_alias_record(&mut world, alias, &account_id, &catalog);
        let kura = Kura::blank_kura_for_testing();
        let query = LiveQueryStore::start_test();
        let state = State::new_for_testing(world, kura, query);
        state.nexus.write().dataspace_catalog = catalog;
        let state_view = state.view();
        let world_view = state_view.world();

        assert_eq!(
            parse_account_literal_with_world(
                world_view,
                &state_view.nexus.dataspace_catalog,
                "treasury@retail",
                0,
            ),
            Some(account_id.clone()),
            "account selectors must resolve aliases in non-default dataspaces"
        );
    }

    #[test]
    fn parse_lane_settlement_buffer_config_resolves_account() {
        let alice = (*ALICE_ID).clone();
        let wonderland: DomainId =
            DomainId::try_new("wonderland", "universal").expect("wonderland domain");
        let mut world = World::new();
        let selector =
            AccountDomainSelector::from_domain(&wonderland).expect("selector from domain");
        world.domain_selectors.insert(selector, wonderland);
        let world_view = world.view();
        let mut lane = LaneConfig::default();
        lane.metadata
            .insert("settlement.buffer_account".to_owned(), alice.to_string());
        let expected_asset_definition_id = AssetDefinitionId::new(
            DomainId::try_new("wonderland", "universal").expect("domain"),
            "xor".parse().expect("asset name"),
        );
        lane.metadata.insert(
            "settlement.buffer_asset".to_owned(),
            expected_asset_definition_id.to_string(),
        );
        lane.metadata
            .insert("settlement.buffer_capacity".to_owned(), "1000".to_owned());

        let parsed = parse_lane_settlement_buffer_config(
            &world_view,
            &DataSpaceCatalog::default(),
            &lane,
            0,
        )
        .expect("valid config")
        .expect("config present");
        let expected = alice.clone();
        assert_eq!(parsed.account_id, expected);
        assert_eq!(parsed.account_id.subject_id(), alice.subject_id());
        assert_eq!(parsed.asset_definition_id, expected_asset_definition_id);
        assert_eq!(parsed.capacity, "1000".parse().expect("XOR quantity"));

        lane.metadata
            .remove("settlement.buffer_capacity")
            .expect("capacity present");
        lane.metadata.insert(
            "settlement.buffer_capacity_micro".to_owned(),
            "1000000000".to_owned(),
        );
        let retired = parse_lane_settlement_buffer_config(
            &world_view,
            &DataSpaceCatalog::default(),
            &lane,
            0,
        )
        .expect_err("retired fixed-unit key must not be accepted");
        assert!(retired.contains("must define"));

        lane.metadata
            .remove("settlement.buffer_capacity_micro")
            .expect("retired key present");
        for (value, expected) in [
            ("1000.0", "not canonical"),
            ("0", "must be positive"),
            ("0.0000000001", "scale 10 exceeds maximum 9"),
            (" 1000", "not canonical"),
        ] {
            lane.metadata
                .insert("settlement.buffer_capacity".to_owned(), value.to_owned());
            let error = parse_lane_settlement_buffer_config(
                &world_view,
                &DataSpaceCatalog::default(),
                &lane,
                0,
            )
            .expect_err("invalid capacity must fail closed");
            assert!(
                error.contains(expected),
                "expected `{expected}` in `{error}` for `{value}`"
            );
        }
    }

    #[test]
    fn warm_overlay_chunk_respectschunk_size() {
        let instrs = vec![
            InstructionBox::from(Log::new(Level::INFO, "a".to_owned())),
            InstructionBox::from(Log::new(Level::INFO, "b".to_owned())),
            InstructionBox::from(Log::new(Level::INFO, "c".to_owned())),
        ];
        let overlay = TxOverlay::from_instructions(instrs);
        assert_eq!(warm_overlay_chunk(&overlay, 2), 2);
        assert_eq!(warm_overlay_chunk(&overlay, 10), 3);
    }

    #[test]
    fn prefetch_account_reports_hits() {
        let alice = (*ALICE_ID).clone();
        let mut world = World::new();
        world
            .accounts
            .insert(alice.clone(), AccountValue::new(AccountDetails::default()));
        world.tx_sequences.insert(alice.clone(), 7);
        let role_id = RoleId {
            name: Name::from_str("auditor").expect("valid name"),
        };
        world
            .account_roles
            .insert(RoleIdWithOwner::new(alice.clone(), role_id), ());
        let kura = Kura::blank_kura_for_testing();
        let query_handle = LiveQueryStore::start_test();
        let state = State::new_for_testing(world, kura, query_handle);
        let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
        let state_block = state.block(header);

        let prefetch_stats = prefetch_account_stores(&state_block, &alice);
        assert!(prefetch_stats.account_loaded);
        assert!(prefetch_stats.tx_sequence_loaded);
        assert_eq!(prefetch_stats.roles_touched, 1);
        // No permissions were inserted above.
        assert_eq!(prefetch_stats.permissions_touched, 0);
    }
}

#[cfg(test)]
mod pipeline_recovery_tests {
    use super::*;

    #[test]
    fn expected_pipeline_dag_fingerprint_requires_matching_block_hash() {
        let height = 1;
        let block_hash = HashOf::<BlockHeader>::from_untyped_unchecked(Hash::prehashed([0x11; 32]));
        let other_hash = HashOf::<BlockHeader>::from_untyped_unchecked(Hash::prehashed([0x22; 32]));
        let call_hash =
            HashOf::<TransactionEntrypoint>::from_untyped_unchecked(Hash::prehashed([0x33; 32]));
        let dag = PipelineDagSnapshot {
            fingerprint: [0x44; 32],
            key_count: 1,
        };
        let txs = vec![PipelineTxSnapshot::compact(call_hash, 0, 0)];

        let sidecar_mismatch = PipelineRecoverySidecar::new(height, other_hash, dag, txs.clone());
        assert!(
            expected_pipeline_dag_fingerprint(height, block_hash, &[call_hash], &sidecar_mismatch)
                .is_none(),
            "sidecars anchored to a different block hash should be ignored"
        );

        let sidecar_match = PipelineRecoverySidecar::new(height, block_hash, dag, txs);
        assert_eq!(
            expected_pipeline_dag_fingerprint(height, block_hash, &[call_hash], &sidecar_match),
            Some(dag.fingerprint),
            "matching v1 sidecars should provide expected fingerprint"
        );
    }
}

#[derive(Debug)]
struct DisjointSet {
    parent: Vec<usize>,
    rank: Vec<u8>,
}

impl DisjointSet {
    fn new(size: usize) -> Self {
        Self {
            parent: (0..size).collect(),
            rank: vec![0; size],
        }
    }

    fn find(&mut self, x: usize) -> usize {
        if self.parent[x] != x {
            let root = self.find(self.parent[x]);
            self.parent[x] = root;
        }
        self.parent[x]
    }

    fn union(&mut self, a: usize, b: usize) {
        let mut ra = self.find(a);
        let mut rb = self.find(b);
        if ra == rb {
            return;
        }
        if self.rank[ra] < self.rank[rb] {
            core::mem::swap(&mut ra, &mut rb);
        }
        self.parent[rb] = ra;
        if self.rank[ra] == self.rank[rb] {
            self.rank[ra] = self.rank[ra].saturating_add(1);
        }
    }
}

#[allow(clippy::too_many_lines)]
fn build_csr(access_ids: &[AccessIds], key_count: usize) -> (Vec<usize>, Vec<usize>, Vec<usize>) {
    let n = access_ids.len();
    let mut outdeg = vec![0usize; n];
    // Pass 1: count edges
    {
        let mut dependencies = AccessDependencyTracker::new(key_count);
        for (idx, aset) in access_ids.iter().enumerate() {
            for parent in dependencies.parents(idx, aset) {
                if parent != idx {
                    outdeg[parent] = outdeg[parent].saturating_add(1);
                }
            }
        }
    }

    let mut row_offsets = vec![0usize; n + 1];
    for i in 0..n {
        row_offsets[i + 1] = row_offsets[i] + outdeg[i];
    }
    let edge_count = row_offsets[n];
    let mut cols = vec![0usize; edge_count];
    let mut indeg = vec![0usize; n];

    // Pass 2: fill columns
    {
        let mut dependencies = AccessDependencyTracker::new(key_count);
        let mut cursor = row_offsets.clone();
        for (idx, aset) in access_ids.iter().enumerate() {
            for parent in dependencies.parents(idx, aset) {
                if parent != idx {
                    let pos = cursor[parent];
                    cols[pos] = idx;
                    cursor[parent] = pos + 1;
                    indeg[idx] += 1;
                }
            }
        }
    }

    (row_offsets, cols, indeg)
}

fn component_iteration_order(
    components: &[Vec<usize>],
    call_hashes: &[iroha_crypto::HashOf<
        iroha_data_model::transaction::signed::TransactionEntrypoint,
    >],
) -> Vec<usize> {
    use core::cmp::Ordering;

    let mut indices: Vec<usize> = (0..components.len()).collect();
    let mut keys: Vec<
        Option<(
            iroha_crypto::HashOf<iroha_data_model::transaction::signed::TransactionEntrypoint>,
            usize,
        )>,
    > = Vec::with_capacity(indices.len());
    for component in components {
        let key = component
            .iter()
            .copied()
            .map(|idx| (call_hashes[idx], idx))
            .min_by(std::cmp::Ord::cmp);
        keys.push(key);
    }

    indices.sort_unstable_by(|&a, &b| match (&keys[a], &keys[b]) {
        (Some(ka), Some(kb)) => ka.cmp(kb),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    });

    indices
}

fn activate_component(
    component: &[usize],
    row_offsets: &[usize],
    cols: &[usize],
    in_component: &mut [bool],
    local_indeg: &mut [usize],
) -> Option<()> {
    for &idx in component {
        debug_assert!(
            idx < in_component.len(),
            "component vertex index out of bounds"
        );
        in_component[idx] = true;
        local_indeg[idx] = 0;
    }
    for &idx in component {
        for &child in &cols[row_offsets[idx]..row_offsets[idx + 1]] {
            debug_assert!(child < in_component.len(), "CSR edge index out of bounds");
            if !in_component[child] {
                return None;
            }
            local_indeg[child] = local_indeg[child].saturating_add(1);
        }
    }
    Some(())
}

fn deactivate_component(component: &[usize], in_component: &mut [bool], local_indeg: &mut [usize]) {
    for &idx in component {
        in_component[idx] = false;
        local_indeg[idx] = 0;
    }
}

fn collect_ready_nodes(component: &[usize], local_indeg: &[usize], ready: &mut Vec<usize>) {
    ready.clear();
    ready.extend(
        component
            .iter()
            .copied()
            .filter(|&idx| local_indeg[idx] == 0),
    );
}

fn schedule_components_ready_heap(
    components: &[Vec<usize>],
    row_offsets: &[usize],
    cols: &[usize],
    call_hashes: &[iroha_crypto::HashOf<
        iroha_data_model::transaction::signed::TransactionEntrypoint,
    >],
) -> Option<Vec<usize>> {
    use std::{cmp::Reverse, collections::BinaryHeap};

    let n = call_hashes.len();
    debug_assert_eq!(
        row_offsets.len(),
        n.saturating_add(1),
        "CSR row offsets must track all vertices"
    );

    if n == 0 {
        return Some(Vec::new());
    }

    let mut order = Vec::with_capacity(n);
    let mut in_component = vec![false; n];
    let mut local_indeg = vec![0usize; n];
    let mut heap: BinaryHeap<
        Reverse<(
            iroha_crypto::HashOf<iroha_data_model::transaction::signed::TransactionEntrypoint>,
            usize,
        )>,
    > = BinaryHeap::with_capacity(n);

    let ordered_components = component_iteration_order(components, call_hashes);
    for &component_idx in &ordered_components {
        let component = &components[component_idx];
        if component.is_empty() {
            continue;
        }

        activate_component(
            component,
            row_offsets,
            cols,
            &mut in_component,
            &mut local_indeg,
        )?;

        heap.clear();
        for &idx in component {
            if local_indeg[idx] == 0 {
                heap.push(Reverse((call_hashes[idx], idx)));
            }
        }

        let prior_len = order.len();
        while let Some(Reverse((_hash, node))) = heap.pop() {
            order.push(node);
            let start = row_offsets[node];
            let end = row_offsets[node + 1];
            for &child in &cols[start..end] {
                if in_component[child] {
                    let deg = local_indeg[child].saturating_sub(1);
                    local_indeg[child] = deg;
                    if deg == 0 {
                        heap.push(Reverse((call_hashes[child], child)));
                    }
                } else {
                    return None;
                }
            }
        }

        if order.len() - prior_len != component.len() {
            return None;
        }

        deactivate_component(component, &mut in_component, &mut local_indeg);
    }

    Some(order)
}

fn schedule_components_wave(
    components: &[Vec<usize>],
    row_offsets: &[usize],
    cols: &[usize],
    call_hashes: &[iroha_crypto::HashOf<
        iroha_data_model::transaction::signed::TransactionEntrypoint,
    >],
) -> Option<Vec<usize>> {
    let n = call_hashes.len();
    debug_assert_eq!(
        row_offsets.len(),
        n.saturating_add(1),
        "CSR row offsets must track all vertices"
    );

    if n == 0 {
        return Some(Vec::new());
    }

    let mut order = Vec::with_capacity(n);
    let mut in_component = vec![false; n];
    let mut local_indeg = vec![0usize; n];
    let mut ready_frontier: Vec<usize> = Vec::new();
    let mut current_layer: Vec<usize> = Vec::new();

    let ordered_components = component_iteration_order(components, call_hashes);
    for &component_idx in &ordered_components {
        let component = &components[component_idx];
        if component.is_empty() {
            continue;
        }

        activate_component(
            component,
            row_offsets,
            cols,
            &mut in_component,
            &mut local_indeg,
        )?;

        collect_ready_nodes(component, &local_indeg, &mut ready_frontier);

        let prior_len = order.len();
        while !ready_frontier.is_empty() {
            ready_frontier.sort_unstable_by(|&a, &b| {
                call_hashes[a].cmp(&call_hashes[b]).then_with(|| a.cmp(&b))
            });
            current_layer.clear();
            current_layer.extend(ready_frontier.iter().copied());
            ready_frontier.clear();
            for &node in &current_layer {
                order.push(node);
                let start = row_offsets[node];
                let end = row_offsets[node + 1];
                for &child in &cols[start..end] {
                    if in_component[child] {
                        let deg = local_indeg[child].saturating_sub(1);
                        local_indeg[child] = deg;
                        if deg == 0 {
                            ready_frontier.push(child);
                        }
                    } else {
                        return None;
                    }
                }
            }
        }

        if order.len() - prior_len != component.len() {
            return None;
        }

        deactivate_component(component, &mut in_component, &mut local_indeg);
    }

    Some(order)
}

fn conflict_free_component_layers(
    components: &[Vec<usize>],
    row_offsets: &[usize],
    cols: &[usize],
    call_hashes: &[iroha_crypto::HashOf<
        iroha_data_model::transaction::signed::TransactionEntrypoint,
    >],
) -> Option<Vec<Vec<usize>>> {
    let n = call_hashes.len();
    debug_assert_eq!(
        row_offsets.len(),
        n.saturating_add(1),
        "CSR row offsets must track all vertices"
    );

    if n == 0 {
        return Some(Vec::new());
    }

    let mut in_component = vec![false; n];
    let mut local_indeg = vec![0usize; n];
    let mut ready_frontier: Vec<usize> = Vec::new();
    let mut current_layer: Vec<usize> = Vec::new();
    let mut per_comp_layers: Vec<Vec<Vec<usize>>> = Vec::with_capacity(components.len());
    let mut max_depth = 0usize;

    let ordered_components = component_iteration_order(components, call_hashes);
    for &component_idx in &ordered_components {
        let component = &components[component_idx];
        if component.is_empty() {
            per_comp_layers.push(Vec::new());
            continue;
        }

        activate_component(
            component,
            row_offsets,
            cols,
            &mut in_component,
            &mut local_indeg,
        )?;

        collect_ready_nodes(component, &local_indeg, &mut ready_frontier);

        let mut seen = 0usize;
        let mut comp_layers: Vec<Vec<usize>> = Vec::new();
        while !ready_frontier.is_empty() {
            ready_frontier.sort_unstable_by(|&a, &b| {
                call_hashes[a].cmp(&call_hashes[b]).then_with(|| a.cmp(&b))
            });
            current_layer.clear();
            current_layer.extend(ready_frontier.iter().copied());
            ready_frontier.clear();
            let mut wave = Vec::with_capacity(current_layer.len());
            for &node in &current_layer {
                seen = seen.saturating_add(1);
                wave.push(node);
                let start = row_offsets[node];
                let end = row_offsets[node + 1];
                for &child in &cols[start..end] {
                    if !in_component[child] {
                        return None;
                    }
                    let deg = local_indeg[child].saturating_sub(1);
                    local_indeg[child] = deg;
                    if deg == 0 {
                        ready_frontier.push(child);
                    }
                }
            }
            comp_layers.push(wave);
        }

        if seen != component.len() {
            return None;
        }

        max_depth = max_depth.max(comp_layers.len());
        per_comp_layers.push(comp_layers);
        deactivate_component(component, &mut in_component, &mut local_indeg);
    }

    let mut layers: Vec<Vec<usize>> = Vec::with_capacity(max_depth);
    for depth in 0..max_depth {
        let mut wave: Vec<usize> = Vec::new();
        for comp_layers in &per_comp_layers {
            if let Some(layer) = comp_layers.get(depth) {
                wave.extend_from_slice(layer);
            }
        }
        if !wave.is_empty() {
            wave.sort_unstable_by(|&a, &b| {
                call_hashes[a].cmp(&call_hashes[b]).then_with(|| a.cmp(&b))
            });
            layers.push(wave);
        }
    }

    Some(layers)
}

fn schedule_ready_heap_global(
    row_offsets: &[usize],
    cols: &[usize],
    indeg: &[usize],
    call_hashes: &[iroha_crypto::HashOf<
        iroha_data_model::transaction::signed::TransactionEntrypoint,
    >],
) -> Vec<usize> {
    use std::{cmp::Reverse, collections::BinaryHeap};

    let n = indeg.len();
    debug_assert_eq!(
        row_offsets.len(),
        n.saturating_add(1),
        "CSR row offsets must track all vertices"
    );

    let mut indeg_s = indeg.to_vec();
    let mut heap: BinaryHeap<
        Reverse<(
            iroha_crypto::HashOf<iroha_data_model::transaction::signed::TransactionEntrypoint>,
            usize,
        )>,
    > = BinaryHeap::with_capacity(n);
    for i in 0..n {
        if indeg_s[i] == 0 {
            heap.push(Reverse((call_hashes[i], i)));
        }
    }
    let mut order = Vec::with_capacity(n);
    while let Some(Reverse((_hash, node))) = heap.pop() {
        order.push(node);
        let start = row_offsets[node];
        let end = row_offsets[node + 1];
        for &child in &cols[start..end] {
            indeg_s[child] = indeg_s[child].saturating_sub(1);
            if indeg_s[child] == 0 {
                heap.push(Reverse((call_hashes[child], child)));
            }
        }
    }
    order
}

fn schedule_wave_global(
    row_offsets: &[usize],
    cols: &[usize],
    indeg: &[usize],
    call_hashes: &[iroha_crypto::HashOf<
        iroha_data_model::transaction::signed::TransactionEntrypoint,
    >],
) -> Vec<usize> {
    let n = indeg.len();
    debug_assert_eq!(
        row_offsets.len(),
        n.saturating_add(1),
        "CSR row offsets must track all vertices"
    );

    let mut indeg_s = indeg.to_vec();
    let mut ready_frontier: Vec<usize> = Vec::with_capacity(n);
    for (i, indegree) in indeg_s.iter().enumerate() {
        if *indegree == 0 {
            ready_frontier.push(i);
        }
    }
    let mut order = Vec::with_capacity(n);
    let mut current_layer: Vec<usize> = Vec::new();
    while !ready_frontier.is_empty() {
        ready_frontier
            .sort_unstable_by(|&a, &b| call_hashes[a].cmp(&call_hashes[b]).then_with(|| a.cmp(&b)));
        current_layer.clear();
        current_layer.extend(ready_frontier.iter().copied());
        ready_frontier.clear();
        for &node in &current_layer {
            order.push(node);
            let start = row_offsets[node];
            let end = row_offsets[node + 1];
            for &child in &cols[start..end] {
                indeg_s[child] = indeg_s[child].saturating_sub(1);
                if indeg_s[child] == 0 {
                    ready_frontier.push(child);
                }
            }
        }
    }
    order
}

impl Clone for DisjointSet {
    fn clone(&self) -> Self {
        Self {
            parent: self.parent.clone(),
            rank: self.rank.clone(),
        }
    }
}

/// Structured context for AXT envelope validation failures.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AxtEnvelopeValidationDetails {
    /// Human-readable message describing the failure.
    pub message: String,
    /// Categorised reason label for the rejection.
    pub reason: AxtRejectReason,
    /// Policy snapshot version active during validation, when block results were present.
    pub snapshot_version: Option<u64>,
    /// Dataspace associated with the rejection (if known).
    pub dataspace: Option<DataSpaceId>,
    /// Lane associated with the rejection (if known).
    pub lane: Option<LaneId>,
    /// Minimum handle era hinted by the policy for refresh guidance.
    pub next_min_handle_era: Option<u64>,
    /// Minimum sub-nonce hinted by the policy for refresh guidance.
    pub next_min_sub_nonce: Option<u64>,
}

impl fmt::Display for AxtEnvelopeValidationDetails {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} (reason={}, lane={:?}, dsid={:?}",
            self.message,
            self.reason.label(),
            self.lane,
            self.dataspace
        )?;
        if let Some(snapshot_version) = self.snapshot_version {
            write!(f, ", snapshot_version={snapshot_version}")?;
        }
        if let Some(hint) = self.next_min_handle_era {
            write!(f, ", next_min_handle_era={hint}")?;
        }
        if let Some(hint) = self.next_min_sub_nonce {
            write!(f, ", next_min_sub_nonce={hint}")?;
        }
        write!(f, ")")
    }
}

/// Errors occurred on block validation
#[derive(Debug, displaydoc::Display, PartialEq, Eq, Error)]
pub enum BlockValidationError {
    /// Block has committed transactions
    HasCommittedTransactions,
    /// Block contained no committed overlays
    EmptyBlock,
    /// Block contains duplicate transactions
    DuplicateTransactions,
    /// SCCP commitment root mismatch. Expected: {expected:?}, actual: {actual:?}
    SccpCommitmentRootMismatch {
        /// Root recomputed from committed SCCP message records.
        expected: Option<[u8; 32]>,
        /// Root advertised in the block header.
        actual: Option<[u8; 32]>,
    },
    /// SCCP committed block has fewer transaction results than external entrypoints. External entrypoints: {external_entrypoints}, results: {results}
    SccpTransactionResultCountMismatch {
        /// Number of external entrypoints in the block payload.
        external_entrypoints: usize,
        /// Number of committed transaction results attached to the block.
        results: usize,
    },
    /// SCCP committed block contains an invalid successful outbound record instruction. Entrypoint index: {tx_index}, instruction index: {instruction_index}, reason: {reason}
    SccpInvalidOutboundRecord {
        /// External entrypoint index in the block payload.
        tx_index: usize,
        /// Instruction index inside the executable.
        instruction_index: usize,
        /// Human-readable validation reason.
        reason: &'static str,
    },
    /// SCCP committed block contains duplicate successful outbound message. Source profile: {source_profile:?}, target profile: {target_profile:?}, message id: {message_id:?}
    SccpDuplicateOutboundMessage {
        /// Exact SCCP source profile committed by the duplicate record.
        source_profile: iroha_data_model::bridge::SccpNetworkV1,
        /// Exact SCCP target profile committed by the duplicate record.
        target_profile: iroha_data_model::bridge::SccpNetworkV1,
        /// SCCP message identifier derived from the exact lane and canonical payload.
        message_id: [u8; 32],
    },
    /// SCCP committed block contains too many successful outbound messages. Actual: {actual}, maximum: {max}
    SccpTooManyOutboundMessages {
        /// Successful outbound messages reconstructed from committed results.
        actual: usize,
        /// Fixed first-release per-block maximum.
        max: usize,
    },
    /// Mismatch between the actual and expected hashes of the previous block. Expected: {expected:?}, actual: {actual:?}
    PrevBlockHashMismatch {
        /// Expected value
        expected: Option<HashOf<BlockHeader>>,
        /// Actual value
        actual: Option<HashOf<BlockHeader>>,
    },
    /// Mismatch between the actual and expected height of the previous block. Expected: {expected}, actual: {actual}
    PrevBlockHeightMismatch {
        /// Expected value
        expected: usize,
        /// Actual value
        actual: usize,
    },
    /// The merkle root does not match the computed one.
    MerkleRootMismatch,
    /// Execution context invalid: {0}
    ExecutionContextInvalid(String),
    /// Certified merge sidecar `{entry_hash}` is not available locally yet
    MissingCertifiedMergeSidecar {
        /// Canonical hash of the full merge entry required by this block.
        entry_hash: HashOf<iroha_data_model::merge::MergeLedgerEntry>,
    },
    /// Committed fragment count mismatch. Expected: {expected}, actual: {actual}
    CommittedFragmentCountMismatch {
        /// Count recomputed while executing the block.
        expected: u64,
        /// Count advertised in the received block result.
        actual: u64,
    },
    /// Cannot accept a transaction
    TransactionAccept(#[from] AcceptTransactionFail),
    /// Mismatch between the actual and expected topology. Expected: {expected:?}, actual: {actual:?}
    TopologyMismatch {
        /// Expected value
        expected: Vec<PeerId>,
        /// Actual value
        actual: Vec<PeerId>,
    },
    /// Error during block signatures check
    SignatureVerification(#[from] SignatureVerificationError),
    /// Invalid genesis block: {0}
    InvalidGenesis(#[from] InvalidGenesisError),
    /// Block's creation time is earlier than that of the previous block
    BlockInThePast,
    /// Block's creation time is later than the current node local time
    BlockInTheFuture,
    /// Sumeragi v2 block creation time is not the canonical logical time. Expected: {expected_ms} ms, actual: {actual_ms} ms
    NonCanonicalV2BlockTime {
        /// Deterministic timestamp derived from the parent, cadence, and transactions.
        expected_ms: u64,
        /// Timestamp committed by the proposed block.
        actual_ms: u64,
    },
    /// Sumeragi v2 logical block time exceeded the canonical u64-millisecond range
    V2BlockTimeOverflow,
    /// Sumeragi v2 snapshot bootstrap parent geometry is invalid: {0}
    SnapshotBootstrapParentInvalid(String),
    /// Sumeragi v2 finality authority does not bind this block and execution: {0}
    V2FinalityAuthorityInvalid(String),
    /// Some transaction in the block is created after the block itself
    TransactionInTheFuture,
    /// Block confidential feature digest mismatch. Expected: {expected:?}, actual: {actual:?}
    ConfidentialFeaturesMismatch {
        /// Digest expected by the local node.
        expected: Option<ConfidentialFeatureDigest>,
        /// Digest committed in the incoming block.
        actual: Option<ConfidentialFeatureDigest>,
    },
    /// Proof policy hash mismatch. Expected: {expected:?}, actual: {actual:?}
    ProofPolicyHashMismatch {
        /// Hash derived from the local lane catalog.
        expected: HashOf<DaProofPolicyBundle>,
        /// Hash embedded in the incoming header.
        actual: Option<HashOf<DaProofPolicyBundle>>,
    },
    /// DA proof-policy sidecar hash does not match the signed header. Expected: {expected:?}, actual: {actual:?}
    DaProofPolicySidecarHashMismatch {
        /// Hash derived from the embedded policy sidecar.
        expected: Option<HashOf<DaProofPolicyBundle>>,
        /// Hash embedded in the incoming header.
        actual: Option<HashOf<DaProofPolicyBundle>>,
    },
    /// DA proof-policy sidecar differs from the active policy snapshot.
    DaProofPolicyBundleMismatch,
    /// DA commitment hash mismatch. Expected: {expected:?}, actual: {actual:?}
    DaCommitmentHashMismatch {
        /// Hash derived from the embedded DA commitment bundle.
        expected: Option<HashOf<DaCommitmentBundle>>,
        /// Hash embedded in the incoming header.
        actual: Option<HashOf<DaCommitmentBundle>>,
    },
    /// An empty DA commitment sidecar must be represented as `None`.
    NonCanonicalEmptyDaCommitmentBundle,
    /// DA pin-intent hash mismatch. Expected: {expected:?}, actual: {actual:?}
    DaPinIntentHashMismatch {
        /// Hash derived from the embedded DA pin-intent bundle.
        expected: Option<HashOf<DaPinIntentBundle>>,
        /// Hash embedded in the incoming header.
        actual: Option<HashOf<DaPinIntentBundle>>,
    },
    /// An empty DA pin-intent sidecar must be represented as `None`.
    NonCanonicalEmptyDaPinIntentBundle,
    /// Previous-roster evidence is invalid: {0}
    PreviousRosterEvidenceInvalid(String),
    /// DA commitment bundle failed validation: {0}
    DaCommitmentBundle(#[from] DaCommitmentValidationError),
    /// DA pin-intent bundle failed validation: {0}
    DaPinIntentBundle(#[from] DaPinIntentValidationError),
    /// DA receipt cursor gate failed: {0}
    DaReceiptCursor(#[from] DaReceiptCursorError),
    /// DA shard cursor gate failed: {0}
    DaShardCursor(#[from] DaShardCursorError),
    /// AXT envelope export contained invalid or inconsistent fragments: {0}
    AxtEnvelopeValidationFailed(AxtEnvelopeValidationDetails),
    /// NPoS consensus effects are invalid: {0}
    NposEffectsInvalid(String),
}

impl From<crate::state::DaIndexHydrationError> for BlockValidationError {
    fn from(error: crate::state::DaIndexHydrationError) -> Self {
        match error {
            crate::state::DaIndexHydrationError::ShardCursor(error) => Self::DaShardCursor(error),
            crate::state::DaIndexHydrationError::ReceiptCursor(error) => {
                Self::DaReceiptCursor(error)
            }
        }
    }
}

/// Error during signature verification
#[derive(Debug, displaydoc::Display, Clone, Copy, PartialEq, Eq, Error)]
pub enum SignatureVerificationError {
    /// The block doesn't have enough valid signatures to be committed (`{votes_count}` out of `{min_votes_for_commit}`)
    NotEnoughSignatures {
        /// Current number of signatures
        votes_count: usize,
        /// Minimal required number of signatures
        min_votes_for_commit: usize,
    },
    /// Multiple signatures were provided for the same signer index (`{signer}`)
    DuplicateSignature {
        /// Signer index that appeared more than once
        signer: usize,
    },
    /// Block signatory doesn't correspond to any in topology
    UnknownSignatory,
    /// Block signature doesn't correspond to block payload
    UnknownSignature,
    /// Missing proof-of-possession for validator consensus key
    MissingPop,
    /// The block doesn't have proxy tail signature
    ProxyTailMissing,
    /// The block doesn't have leader signature
    LeaderMissing,
    /// Block signer does not have an active consensus key for this height/role
    InactiveConsensusKey,
    /// Miscellaneous
    Other,
}

/// Errors occurred on genesis block validation
#[derive(Debug, Copy, Clone, displaydoc::Display, PartialEq, Eq, Error)]
pub enum InvalidGenesisError {
    /// Genesis block must be signed with genesis private key and not signed by any peer
    InvalidSignature,
    /// Genesis authority must use a single-key account controller
    GenesisAuthorityNotSingleKey,
    /// Genesis transaction must be authorized by genesis account
    UnexpectedAuthority,
    /// Genesis transactions must not contain errors
    ContainsErrors,
    /// Genesis transaction must contain instructions
    NotInstructions,
    /// Genesis block must have 1 to 16 transactions (executor upgrade, parameters, ordinary instructions, IVM trigger registrations, initial topology)
    BadTransactionsAmount,
    /// Genesis block header must start the chain (height 1, no previous hash)
    InvalidHeader,
    /// Genesis Merkle root does not match the committed transactions
    MerkleRootMismatch,
    /// Genesis result Merkle root does not match recorded results
    ResultMerkleMismatch,
    /// Genesis transactions must share a single chain id
    ChainIdMismatch,
    /// Genesis DA commitment hash does not match embedded bundle
    DaCommitmentMismatch,
    /// Genesis DA proof-policy hash does not match a valid embedded policy bundle
    DaProofPolicyMismatch,
    /// Genesis DA pin intent hash does not match embedded bundle
    DaPinIntentMismatch,
}

/// Validate the structural correctness of a genesis block before submitting it to the pipeline.
///
/// # Errors
///
/// Returns [`InvalidGenesisError`] when the block violates any of the required genesis invariants,
/// such as signature mismatch, invalid authorities, or malformed transactions.
#[allow(clippy::too_many_lines)]
pub fn check_genesis_block(
    block: &SignedBlock,
    genesis_account: &iroha_data_model::account::AccountId,
    expected_chain_id: &ChainId,
) -> Result<(), InvalidGenesisError> {
    const MAX_GENESIS_TRANSACTIONS: usize = 16;

    if !block.has_results() {
        return Err(InvalidGenesisError::ContainsErrors);
    }

    if block.results().any(|result| result.as_ref().is_err()) {
        return Err(InvalidGenesisError::ContainsErrors);
    }

    let signatures = block.signatures().collect::<Vec<_>>();
    let [signature] = signatures.as_slice() else {
        return Err(InvalidGenesisError::InvalidSignature);
    };
    let genesis_signatory = genesis_account
        .try_signatory()
        .ok_or(InvalidGenesisError::GenesisAuthorityNotSingleKey)?;
    signature
        .signature()
        .verify_hash(genesis_signatory, block.hash())
        .map_err(|_| InvalidGenesisError::InvalidSignature)?;

    if block.header().height().get() != 1 || block.header().prev_block_hash().is_some() {
        return Err(InvalidGenesisError::InvalidHeader);
    }

    let transactions: Vec<_> = block.external_transactions().collect();
    let external_entrypoints: Vec<_> = block.external_entrypoints_cloned().collect();
    if transactions.is_empty() || transactions.len() > MAX_GENESIS_TRANSACTIONS {
        return Err(InvalidGenesisError::BadTransactionsAmount);
    }
    if external_entrypoints.len() != transactions.len()
        || external_entrypoints.iter().any(|entrypoint| {
            !matches!(
                entrypoint,
                iroha_data_model::transaction::TransactionEntrypoint::External(_)
            )
        })
    {
        return Err(InvalidGenesisError::BadTransactionsAmount);
    }
    let mut chain_id: Option<ChainId> = None;
    let expected_merkle_root = block
        .external_entrypoints_cloned()
        .map(|entrypoint| entrypoint.hash())
        .collect::<MerkleTree<_>>()
        .root();
    if block.header().merkle_root() != expected_merkle_root {
        return Err(InvalidGenesisError::MerkleRootMismatch);
    }
    let expected_result_root = block.result_hashes().collect::<MerkleTree<_>>().root();
    if block.header().result_merkle_root() != expected_result_root {
        return Err(InvalidGenesisError::ResultMerkleMismatch);
    }
    match (
        block.header().da_proof_policies_hash(),
        block.da_proof_policies(),
    ) {
        (Some(hash), Some(bundle))
            if hash == HashOf::new(bundle)
                && crate::da::validate_committed_proof_policy_bundle(bundle).is_ok() => {}
        _ => return Err(InvalidGenesisError::DaProofPolicyMismatch),
    }
    match (block.header().da_commitments_hash(), block.da_commitments()) {
        (None, None) => {}
        (Some(hash), Some(bundle)) => {
            if bundle.merkle_commitment() != Some(hash) {
                return Err(InvalidGenesisError::DaCommitmentMismatch);
            }
        }
        _ => return Err(InvalidGenesisError::DaCommitmentMismatch),
    }
    match (block.header().da_pin_intents_hash(), block.da_pin_intents()) {
        (None, None) => {}
        (Some(hash), Some(bundle)) => {
            let expected = bundle.merkle_commitment();
            if expected != Some(hash) {
                return Err(InvalidGenesisError::DaPinIntentMismatch);
            }
        }
        _ => return Err(InvalidGenesisError::DaPinIntentMismatch),
    }

    for transaction in transactions {
        let tx_chain = transaction.chain();
        let seen = chain_id.get_or_insert_with(|| tx_chain.clone());
        if seen != tx_chain || tx_chain != expected_chain_id {
            return Err(InvalidGenesisError::ChainIdMismatch);
        }
        if transaction.authority() != genesis_account {
            return Err(InvalidGenesisError::UnexpectedAuthority);
        }
        let iroha_data_model::transaction::Executable::Instructions(_isi) =
            transaction.instructions()
        else {
            return Err(InvalidGenesisError::NotInstructions);
        };
    }
    Ok(())
}

/// Builder for blocks
#[derive(Debug, Clone)]
pub struct BlockBuilder<B>(B);

fn signed_block_entrypoints_are_canonical(block: &SignedBlock) -> bool {
    let mut previous = None;
    for entrypoint in block.external_entrypoints_cloned() {
        let hash = entrypoint.hash();
        if previous.is_some_and(|previous| previous > hash) {
            return false;
        }
        previous = Some(hash);
    }
    true
}

#[cfg(any(test, feature = "iroha-core-tests"))]
fn default_test_execution_context(
    transactions: &[AcceptedTransaction<'static>],
    header: &BlockHeader,
    validator: PeerId,
) -> BlockExecutionContextBundle {
    const STATIC_LANE_INCARNATION_DOMAIN: &[u8] = b"iroha:nexus:lane-incarnation:static:v1\0";

    let external = transactions
        .iter()
        .map(|tx| {
            ExternalExecutionContext::new(
                tx.hash_as_entrypoint(),
                LaneId::SINGLE,
                DataSpaceId::UNIVERSAL,
            )
        })
        .collect::<Vec<_>>();
    let chain_id = transactions.iter().find_map(|tx| match tx.entrypoint() {
        TransactionEntrypoint::External(tx) => Some(tx.chain()),
        TransactionEntrypoint::SealedCommitment(commitment) => Some(&commitment.payload().chain_id),
        TransactionEntrypoint::SealedReveal(reveal) => Some(reveal.signed_transaction().chain()),
        TransactionEntrypoint::PrivateKaigi(_) | TransactionEntrypoint::Time(_) => None,
    });
    let Some(chain_id) = chain_id else {
        return BlockExecutionContextBundle::new(external);
    };

    let catalog = iroha_data_model::nexus::LaneCatalog::default();
    let lane = catalog
        .lanes()
        .first()
        .expect("default test catalog contains lane zero");
    let catalog_hash = iroha_data_model::nexus::LaneLifecycleParameterV1::catalog_hash(&catalog);
    let incarnation_preimage = (chain_id.clone(), catalog_hash, lane.id, lane.clone()).encode();
    let lane_incarnation = Hash::new_from_chunks(&[
        STATIC_LANE_INCARNATION_DOMAIN,
        incarnation_preimage.as_slice(),
    ]);
    let candidate_indices = (0..transactions.len())
        .map(|idx| u64::try_from(idx).expect("test transaction index fits u64"))
        .collect::<Vec<_>>();
    let candidate_hashes = transactions
        .iter()
        .map(|tx| Hash::from(tx.hash_as_entrypoint()))
        .collect::<Vec<_>>();
    let validator_set = vec![validator];
    let mut ownership = iroha_data_model::block::consensus::SumeragiLanePayloadOwnership {
        proposal_height: header.height().get(),
        proposal_view: header.view_change_index(),
        lane_id: LaneId::SINGLE,
        dataspace_id: DataSpaceId::UNIVERSAL,
        lane_incarnation,
        lane_block_height: 1,
        lane_block_view: header.view_change_index(),
        subject_hash: Hash::new(b"block-builder test lane subject placeholder"),
        qc_mode_tag: LaneRelayEnvelope::lane_qc_mode_tag_for(
            LaneId::SINGLE,
            DataSpaceId::UNIVERSAL,
            "block-builder-test",
        ),
        accepted_candidate_indices: candidate_indices,
        accepted_transaction_hashes: candidate_hashes,
        previous_lane_block_height: 0,
        previous_lane_block_descriptor_hash: None,
        lane_block_descriptor_hash: Some(Hash::new(
            b"block-builder test lane descriptor placeholder",
        )),
        lane_block_descriptor_validator_set: validator_set,
        lane_block_descriptor_validator_count: 1,
        lane_block_descriptor_min_quorum: 1,
        payload_ownership_hash: Hash::new(b"block-builder test ownership placeholder"),
        rbc_instance_hash: Hash::new(b"block-builder test RBC placeholder"),
    };
    let replay_hashes = ownership
        .compute_replay_hashes()
        .expect("default test lane payload ownership must be complete");
    ownership.subject_hash = replay_hashes.subject_hash;
    ownership.payload_ownership_hash = replay_hashes.payload_ownership_hash;
    ownership.rbc_instance_hash = replay_hashes.rbc_instance_hash;
    ownership.lane_block_descriptor_hash = Some(replay_hashes.lane_block_descriptor_hash);

    BlockExecutionContextBundle::new(external).with_lane_payload_ownerships(vec![ownership])
}

/// Return whether lane ownership was synthesized by the state-free block-builder test helper.
///
/// The helper can validate transaction routing, but it cannot bind the latest applied Kura lane
/// frontier. Its ownership is therefore validation scaffolding, not a durable lane artifact.
#[cfg(any(test, feature = "iroha-core-tests"))]
pub(crate) fn is_default_test_execution_context_ownership(
    ownership: &iroha_data_model::block::consensus::SumeragiLanePayloadOwnership,
) -> bool {
    ownership.lane_id == LaneId::SINGLE
        && ownership.dataspace_id == DataSpaceId::UNIVERSAL
        && ownership.qc_mode_tag
            == LaneRelayEnvelope::lane_qc_mode_tag_for(
                LaneId::SINGLE,
                DataSpaceId::UNIVERSAL,
                "block-builder-test",
            )
}

mod pending {
    use iroha_primitives::time::TimeSource;
    use nonzero_ext::nonzero;

    use super::*;

    /// First stage in the life-cycle of a [`Block`].
    /// In the beginning the block is assumed to be verified and to contain only accepted transactions.
    /// Additionally the block must retain events emitted during the execution of on-chain logic during
    /// the previous round, which might then be processed by the trigger system.
    #[derive(Debug, Clone)]
    pub struct Pending {
        /// Collection of transactions which have been accepted.
        transactions: Vec<AcceptedTransaction<'static>>,
        time_source: TimeSource,
    }

    impl BlockBuilder<Pending> {
        const TIME_PADDING: Duration = Duration::from_millis(1);

        /// Create [`Self`]
        #[inline]
        pub fn new(transactions: Vec<AcceptedTransaction<'static>>) -> Self {
            Self::new_with_time_source(transactions, TimeSource::new_system())
        }

        /// Create with provided [`TimeSource`] to use for block creation time.
        pub fn new_with_time_source(
            transactions: Vec<AcceptedTransaction<'static>>,
            time_source: TimeSource,
        ) -> Self {
            // Empty blocks can be built for tests, but validation rejects them unless they carry
            // entrypoints (external transactions or time triggers) or deterministic artifacts
            // such as DA bundles; consensus should not emit them.
            let mut transactions: Vec<_> = transactions
                .into_iter()
                .enumerate()
                .map(|(idx, tx)| (tx.hash_as_entrypoint(), idx, tx))
                .collect();
            // Canonicalize payload order by (call_hash, original index) so scheduler tie-breaks
            // remain stable regardless of submission order.
            transactions.sort_unstable_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

            Self(Pending {
                transactions: transactions.into_iter().map(|(_, _, tx)| tx).collect(),
                time_source,
            })
        }

        /// Create [`Self`] while preserving the provided transaction order.
        ///
        /// This bypasses call-hash canonicalisation and is intended for
        /// test harnesses that require strict FIFO semantics.
        #[cfg(test)]
        #[inline]
        pub(crate) fn new_preserve_order(transactions: Vec<AcceptedTransaction<'static>>) -> Self {
            Self::new_preserve_order_with_time_source(transactions, TimeSource::new_system())
        }

        /// Create with provided [`TimeSource`] while preserving transaction order.
        #[cfg(test)]
        pub(crate) fn new_preserve_order_with_time_source(
            transactions: Vec<AcceptedTransaction<'static>>,
            time_source: TimeSource,
        ) -> Self {
            Self(Pending {
                transactions,
                time_source,
            })
        }

        fn make_header(
            &self,
            prev_block: Option<&SignedBlock>,
            view_change_index: u64,
        ) -> BlockHeader {
            let prev_block_time =
                prev_block.map_or(Duration::ZERO, |block| block.header().creation_time());

            let latest_txn_time = self
                .0
                .transactions
                .iter()
                .map(crate::tx::AcceptedTransaction::creation_time)
                .max()
                // No transactions present; validation still rejects empty payloads.
                .unwrap_or(Duration::ZERO);

            let now = self.0.time_source.get_unix_time();

            // NOTE: Lower time bound must always be upheld for a valid block
            // If the clock has drifted too far this block will be rejected
            let creation_time = [
                now,
                latest_txn_time.saturating_add(Self::TIME_PADDING),
                prev_block_time.saturating_add(Self::TIME_PADDING),
            ]
            .into_iter()
            .max()
            .unwrap();

            let height = prev_block.map(|block| block.header().height()).map_or_else(
                || nonzero!(1_u64),
                |height| {
                    height
                        .checked_add(1)
                        .expect("INTERNAL BUG: Blockchain height exceeds usize::MAX")
                },
            );
            let prev_block_hash = prev_block.map(SignedBlock::hash);
            let merkle_root = self
                .0
                .transactions
                .iter()
                .map(crate::tx::AcceptedTransaction::hash_as_entrypoint)
                .collect::<MerkleTree<_>>()
                .root();
            let creation_time_ms = creation_time.as_millis().try_into().unwrap_or(u64::MAX);
            BlockHeader::new(
                height,
                prev_block_hash,
                merkle_root,
                None,
                creation_time_ms,
                view_change_index,
            )
        }

        /// Chain the block with existing blockchain.
        ///
        /// Upon executing this method current timestamp is stored in the block header.
        pub fn chain(
            self,
            view_change_index: u64,
            latest_block: Option<&SignedBlock>,
        ) -> BlockBuilder<Chained> {
            let mut header = self.make_header(latest_block, view_change_index);
            if header.confidential_features().is_none() {
                header.set_confidential_features(Some(EMPTY_CONFIDENTIAL_FEATURE_DIGEST));
            }
            BlockBuilder(Chained {
                header,
                transactions: self.0.transactions,
                da_commitments: None,
                da_proof_policies: None,
                da_pin_intents: None,
                previous_roster_evidence: None,
                npos_consensus_effects: None,
                execution_context: None,
            })
        }

        /// Chain the block to a known parent hash when the parent body is unavailable.
        pub fn chain_with_parent_hash(
            self,
            view_change_index: u64,
            parent_height: u64,
            parent_hash: HashOf<BlockHeader>,
        ) -> BlockBuilder<Chained> {
            let mut header = self.make_header(None, view_change_index);
            header.set_height(
                core::num::NonZeroU64::new(parent_height.saturating_add(1))
                    .expect("parent height plus one is non-zero"),
            );
            header.set_prev_block_hash(Some(parent_hash));
            if header.confidential_features().is_none() {
                header.set_confidential_features(Some(EMPTY_CONFIDENTIAL_FEATURE_DIGEST));
            }
            BlockBuilder(Chained {
                header,
                transactions: self.0.transactions,
                da_commitments: None,
                da_proof_policies: None,
                da_pin_intents: None,
                previous_roster_evidence: None,
                npos_consensus_effects: None,
                execution_context: None,
            })
        }
    }
}

mod chained {
    use iroha_crypto::SignatureOf;
    use new::NewBlock;

    use super::*;

    /// When a `Pending` block is chained with the blockchain it becomes [`Chained`] block.
    #[derive(Debug, Clone)]
    pub struct Chained {
        pub(super) header: BlockHeader,
        pub(super) transactions: Vec<AcceptedTransaction<'static>>,
        pub(super) da_commitments: Option<DaCommitmentBundle>,
        pub(super) da_proof_policies: Option<DaProofPolicyBundle>,
        pub(super) da_pin_intents: Option<DaPinIntentBundle>,
        pub(super) previous_roster_evidence: Option<PreviousRosterEvidence>,
        pub(super) npos_consensus_effects: Option<NposConsensusEffects>,
        pub(super) execution_context: Option<BlockExecutionContextBundle>,
    }

    impl BlockBuilder<Chained> {
        /// Creation time that will be embedded in the block header.
        #[inline]
        #[must_use]
        pub fn creation_time(&self) -> Duration {
            self.0.header.creation_time()
        }

        /// Header context selected for this proposal before payload/result roots are finalized.
        ///
        /// Certified merge execution strips those roots and binds the remaining height, parent,
        /// ledger-time, and view fields, so callers may use this clone to select an exact pending
        /// merge sidecar without introducing a header-hash cycle.
        #[inline]
        #[must_use]
        pub(crate) fn carrier_context_header(&self) -> BlockHeader {
            self.0.header.clone()
        }

        /// Bind this proposal to the exact ledger timestamp certified by a merge batch.
        ///
        /// Height, parent, and view are selected by the active global round and must already
        /// match. Only the timestamp may be adopted from the pre-executed merge application
        /// context; payload roots are deliberately excluded from that context.
        pub(crate) fn bind_certified_merge_application_context(
            mut self,
            application: &BlockHeader,
        ) -> Result<Self, &'static str> {
            if application.merkle_root().is_some()
                || application.result_merkle_root().is_some()
                || application.creation_time().is_zero()
                || application.height() != self.0.header.height()
                || application.prev_block_hash() != self.0.header.prev_block_hash()
                || application.view_change_index() != self.0.header.view_change_index()
            {
                return Err(
                    "certified merge application context differs from the active global round",
                );
            }
            self.0.header.creation_time_ms = u64::try_from(application.creation_time().as_millis())
                .map_err(|_| "certified merge application timestamp exceeds u64")?;
            Ok(self)
        }

        /// Attach a DA commitment bundle and update the header hash accordingly.
        #[must_use]
        pub fn with_da_commitments(mut self, commitments: Option<DaCommitmentBundle>) -> Self {
            let hash = commitments
                .as_ref()
                .and_then(DaCommitmentBundle::merkle_commitment);
            self.0.header.set_da_commitments_hash(hash);
            self.0.da_commitments = commitments;
            self
        }

        /// Attach a DA proof policy bundle and update the header hash accordingly.
        #[must_use]
        pub fn with_da_proof_policies(mut self, policies: Option<DaProofPolicyBundle>) -> Self {
            let hash = policies.as_ref().map(HashOf::new);
            self.0.header.set_da_proof_policies_hash(hash);
            self.0.da_proof_policies = policies;
            self
        }

        /// Attach a DA pin intent bundle and update the header hash accordingly.
        #[must_use]
        pub fn with_da_pin_intents(mut self, intents: Option<DaPinIntentBundle>) -> Self {
            let hash = intents
                .as_ref()
                .and_then(DaPinIntentBundle::merkle_commitment);
            self.0.header.set_da_pin_intents_hash(hash);
            self.0.da_pin_intents = intents;
            self
        }

        /// Attach previous-height roster evidence and update the header hash accordingly.
        #[must_use]
        pub fn with_previous_roster_evidence(
            mut self,
            evidence: Option<PreviousRosterEvidence>,
        ) -> Self {
            let hash = evidence.as_ref().map(HashOf::new);
            self.0.header.set_prev_roster_evidence_hash(hash);
            self.0.previous_roster_evidence = evidence;
            self
        }

        /// Attach deterministic `NPoS` effects and update the header hash accordingly.
        #[must_use]
        pub fn with_npos_consensus_effects(
            mut self,
            effects: Option<NposConsensusEffects>,
        ) -> Self {
            let effects = effects.filter(|bundle| !bundle.is_empty());
            let hash = effects.as_ref().map(HashOf::new);
            self.0.header.set_npos_effects_hash(hash);
            self.0.npos_consensus_effects = effects;
            self
        }

        /// Attach durable execution context and update the header hash accordingly.
        #[must_use]
        pub fn with_execution_context(
            mut self,
            context: Option<BlockExecutionContextBundle>,
        ) -> Self {
            let context = context.filter(|bundle| !bundle.is_empty());
            let hash = context.as_ref().map(HashOf::new);
            self.0.header.set_execution_context_hash(hash);
            self.0.execution_context = context;
            self
        }

        /// Attach an SCCP commitment root to the block header.
        #[must_use]
        pub fn with_sccp_commitment_root(mut self, root: Option<[u8; 32]>) -> Self {
            self.0.header.set_sccp_commitment_root(root);
            self
        }

        /// Attach the confidential feature digest that this block commits to.
        #[must_use]
        pub fn with_confidential_features(
            mut self,
            digest: Option<ConfidentialFeatureDigest>,
        ) -> Self {
            self.0.header.set_confidential_features(digest);
            self
        }

        /// Fallibly sign this block and get [`NewBlock`] using the provided validator index.
        ///
        /// # Errors
        ///
        /// Returns [`iroha_crypto::Error::Signing`] when the signing backend
        /// rejects the private key or block-header payload.
        pub fn try_sign_with_index(
            self,
            private_key: &PrivateKey,
            signatory_idx: u64,
        ) -> Result<WithEvents<NewBlock>, iroha_crypto::Error> {
            let mut builder = self;
            if builder.0.da_proof_policies.is_none()
                && builder.0.header.da_proof_policies_hash().is_none()
            {
                let default_policies = crate::da::proof_policy_bundle(
                    &iroha_config::parameters::actual::LaneConfig::default(),
                );
                builder = builder.with_da_proof_policies(Some(default_policies));
            }
            #[cfg(any(test, feature = "iroha-core-tests"))]
            if builder.0.execution_context.is_none() && !builder.0.transactions.is_empty() {
                let validator =
                    PeerId::new(iroha_crypto::PublicKey::from_private_key(private_key)?);
                let context = default_test_execution_context(
                    &builder.0.transactions,
                    &builder.0.header,
                    validator,
                );
                builder = builder.with_execution_context(Some(context));
            }
            let signature = BlockSignature::new(
                signatory_idx,
                SignatureOf::try_from_hash(private_key, builder.0.header.hash())?,
            );

            Ok(WithEvents::new(NewBlock {
                signature,
                header: builder.0.header,
                transactions: builder.0.transactions,
                da_commitments: builder.0.da_commitments,
                da_proof_policies: builder.0.da_proof_policies,
                da_pin_intents: builder.0.da_pin_intents,
                previous_roster_evidence: builder.0.previous_roster_evidence,
                npos_consensus_effects: builder.0.npos_consensus_effects,
                execution_context: builder.0.execution_context,
            }))
        }

        /// Sign this block and get [`NewBlock`] using the provided validator index.
        pub fn sign_with_index(
            self,
            private_key: &PrivateKey,
            signatory_idx: u64,
        ) -> WithEvents<NewBlock> {
            self.try_sign_with_index(private_key, signatory_idx)
                .expect("block signing should succeed for a valid private key and header hash")
        }

        /// Fallibly sign this block and get [`NewBlock`] using validator index 0.
        ///
        /// # Errors
        ///
        /// Returns [`iroha_crypto::Error::Signing`] when the signing backend
        /// rejects the private key or block-header payload.
        pub fn try_sign(
            self,
            private_key: &PrivateKey,
        ) -> Result<WithEvents<NewBlock>, iroha_crypto::Error> {
            self.try_sign_with_index(private_key, 0)
        }

        /// Sign this block and get [`NewBlock`] using validator index 0.
        pub fn sign(self, private_key: &PrivateKey) -> WithEvents<NewBlock> {
            self.try_sign(private_key)
                .expect("block signing should succeed for a valid private key and header hash")
        }
    }
}

mod new {
    use super::*;
    use crate::state::StateBlock;

    /// First stage in the life-cycle of a block.
    ///
    /// Transactions in this block are not categorized.
    #[derive(Debug, Clone)]
    pub struct NewBlock {
        pub(super) signature: BlockSignature,
        pub(super) header: BlockHeader,
        pub(super) transactions: Vec<AcceptedTransaction<'static>>,
        pub(super) da_commitments: Option<DaCommitmentBundle>,
        pub(super) da_proof_policies: Option<DaProofPolicyBundle>,
        pub(super) da_pin_intents: Option<DaPinIntentBundle>,
        pub(super) previous_roster_evidence: Option<PreviousRosterEvidence>,
        pub(super) npos_consensus_effects: Option<NposConsensusEffects>,
        pub(super) execution_context: Option<BlockExecutionContextBundle>,
    }

    impl NewBlock {
        /// Transition to [`ValidBlock`]. Skips static checks and only applies state changes.
        pub fn validate_and_record_transactions(
            self,
            state_block: &mut StateBlock<'_>,
        ) -> WithEvents<ValidBlock> {
            // Future pipeline overlap: the scheduler can pre-validate on a snapshot pinned at
            // height N-1 while proposing block N. For now we keep the simple path to preserve
            // deterministic behaviour; see specs/new_pipeline.md for the staged rollout.
            ValidBlock::validate_unchecked(self.into(), state_block)
        }

        /// Block signature
        pub fn signature(&self) -> &BlockSignature {
            &self.signature
        }

        /// Block header
        pub fn header(&self) -> BlockHeader {
            self.header
        }

        /// Block transactions
        pub fn transactions(&self) -> &[AcceptedTransaction<'_>] {
            &self.transactions
        }

        /// DA commitments embedded in this block, if any.
        pub fn da_commitments(&self) -> Option<&DaCommitmentBundle> {
            self.da_commitments.as_ref()
        }

        /// DA proof policies embedded in this block, if any.
        pub fn da_proof_policies(&self) -> Option<&DaProofPolicyBundle> {
            self.da_proof_policies.as_ref()
        }

        /// DA pin intents embedded in this block, if any.
        pub fn da_pin_intents(&self) -> Option<&DaPinIntentBundle> {
            self.da_pin_intents.as_ref()
        }

        /// Previous-height roster evidence embedded in this block, if any.
        pub fn previous_roster_evidence(&self) -> Option<&PreviousRosterEvidence> {
            self.previous_roster_evidence.as_ref()
        }

        /// `NPoS` consensus effects embedded in this block, if any.
        pub fn npos_consensus_effects(&self) -> Option<&NposConsensusEffects> {
            self.npos_consensus_effects.as_ref()
        }

        #[cfg(test)]
        #[allow(dead_code)]
        pub(crate) fn update_header(self, header: &BlockHeader, private_key: &PrivateKey) -> Self {
            let signature = BlockSignature::new(
                0,
                iroha_crypto::SignatureOf::try_from_hash(private_key, header.hash())
                    .expect("test block signing should succeed"),
            );

            Self {
                signature,
                header: *header,
                transactions: self.transactions,
                da_commitments: self.da_commitments,
                da_proof_policies: self.da_proof_policies,
                da_pin_intents: self.da_pin_intents,
                previous_roster_evidence: self.previous_roster_evidence,
                npos_consensus_effects: self.npos_consensus_effects,
                execution_context: self.execution_context,
            }
        }
    }

    impl From<NewBlock> for SignedBlock {
        fn from(block: NewBlock) -> Self {
            let mut external_entrypoints = Vec::with_capacity(block.transactions.len());
            for accepted in block.transactions {
                external_entrypoints.push(accepted.into_entrypoint());
            }
            SignedBlock::presigned_with_payload(
                block.signature,
                BlockPayload {
                    header: block.header,
                    // `external_entrypoints` is the canonical V1 payload store; keeping the
                    // skipped legacy cache here doubles pending block transaction memory.
                    transactions: Vec::new(),
                    external_entrypoints,
                    execution_context: block.execution_context,
                    da_commitments: block.da_commitments,
                    da_proof_policies: block.da_proof_policies,
                    da_pin_intents: block.da_pin_intents,
                    previous_roster_evidence: block.previous_roster_evidence,
                    npos_consensus_effects: block.npos_consensus_effects,
                },
            )
        }
    }

    #[cfg(test)]
    mod tests {
        use std::{borrow::Cow, time::Duration};

        use iroha_data_model::{ChainId, isi::Log, transaction::TransactionBuilder};
        use iroha_logger::Level;
        use iroha_primitives::time::TimeSource;
        use iroha_test_samples::gen_account_in;

        use super::*;
        use crate::{block::BlockBuilder, tx::AcceptedTransaction};

        fn signed_log_transaction(
            chain: &ChainId,
            authority: &AccountId,
            keypair: &KeyPair,
            message: &str,
        ) -> SignedTransaction {
            TransactionBuilder::new(
                chain.clone(),
                authority.clone(),
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions([Log::new(Level::INFO, message.to_owned())])
            .sign(keypair.private_key())
        }

        #[test]
        fn into_signed_block_preserves_external_transactions_without_legacy_cache() {
            let chain: ChainId = "new-block-conversion".parse().expect("valid chain id");
            let (authority, keypair) = gen_account_in("wonderland");

            let tx1 = signed_log_transaction(&chain, &authority, &keypair, "first");
            let tx2 = signed_log_transaction(&chain, &authority, &keypair, "second");

            let mut expected = vec![
                (tx1.hash_as_entrypoint(), 0usize, tx1.clone()),
                (tx2.hash_as_entrypoint(), 1usize, tx2.clone()),
            ];
            expected.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
            let expected: Vec<_> = expected.into_iter().map(|(_, _, tx)| tx).collect();
            let accepted = vec![
                AcceptedTransaction::new_unchecked(Cow::Owned(tx1)),
                AcceptedTransaction::new_unchecked(Cow::Owned(tx2)),
            ];

            let (_handle, time_source) = TimeSource::new_mock(Duration::from_secs(1));
            let builder = BlockBuilder::new_with_time_source(accepted, time_source);
            let block_signer = crate::block::checked_keypair();

            let new_block = builder
                .chain(0, None)
                .sign(block_signer.private_key())
                .unpack(|_| {});

            let signed_block: SignedBlock = new_block.into();
            assert!(
                signed_block.transactions_vec().is_empty(),
                "new blocks should not retain the skipped legacy transaction cache"
            );
            assert_eq!(
                signed_block.external_transactions().collect::<Vec<_>>(),
                expected.iter().collect::<Vec<_>>()
            );
        }

        #[test]
        fn block_builder_sign_with_index_sets_signature_index() {
            let chain: ChainId = "new-block-sign-index".parse().expect("valid chain id");
            let (authority, keypair) = gen_account_in("wonderland");
            let tx = signed_log_transaction(&chain, &authority, &keypair, "signed");

            let accepted = vec![AcceptedTransaction::new_unchecked(Cow::Owned(tx))];
            let builder = BlockBuilder::new(accepted);
            let signer = crate::block::checked_keypair();
            let signatory_idx = 7_u64;

            let new_block = builder
                .chain(0, None)
                .sign_with_index(signer.private_key(), signatory_idx)
                .unpack(|_| {});

            assert_eq!(new_block.signature().index(), signatory_idx);
        }

        #[test]
        fn block_builder_try_sign_with_index_sets_verifiable_signature() {
            let chain: ChainId = "new-block-try-sign-index".parse().expect("valid chain id");
            let (authority, keypair) = gen_account_in("wonderland");
            let tx = signed_log_transaction(&chain, &authority, &keypair, "try-signed");

            let accepted = vec![AcceptedTransaction::new_unchecked(Cow::Owned(tx))];
            let builder = BlockBuilder::new(accepted);
            let signer = crate::block::checked_keypair();
            let signatory_idx = 11_u64;

            let new_block = builder
                .chain(0, None)
                .try_sign_with_index(signer.private_key(), signatory_idx)
                .expect("fallible block signing succeeds")
                .unpack(|_| {});

            assert_eq!(new_block.signature().index(), signatory_idx);
            new_block
                .signature()
                .signature()
                .verify_hash(signer.public_key(), new_block.header().hash())
                .expect("fallibly signed block signature verifies");
        }

        #[test]
        fn preserve_order_builder_keeps_submission_sequence() {
            let chain: ChainId = "new-block-conversion".parse().expect("valid chain id");
            let (authority, keypair) = gen_account_in("wonderland");

            let tx1 = signed_log_transaction(&chain, &authority, &keypair, "first");
            let tx2 = signed_log_transaction(&chain, &authority, &keypair, "second");

            let expected = vec![tx1.clone(), tx2.clone()];
            let accepted = vec![
                AcceptedTransaction::new_unchecked(Cow::Owned(tx1)),
                AcceptedTransaction::new_unchecked(Cow::Owned(tx2)),
            ];

            let (_handle, time_source) = TimeSource::new_mock(Duration::from_secs(1));
            let builder = BlockBuilder::new_preserve_order_with_time_source(accepted, time_source);
            let block_signer = crate::block::checked_keypair();

            let new_block = builder
                .chain(0, None)
                .sign(block_signer.private_key())
                .unpack(|_| {});

            let signed_block: SignedBlock = new_block.into();
            assert!(
                signed_block.transactions_vec().is_empty(),
                "new blocks should not retain the skipped legacy transaction cache"
            );
            assert_eq!(
                signed_block.external_transactions().collect::<Vec<_>>(),
                expected.iter().collect::<Vec<_>>()
            );
        }
    }
}

pub(crate) mod valid {
    use std::{num::NonZeroUsize, time::Instant};

    use commit::CommittedBlock;
    #[cfg(test)]
    use iroha_data_model::nexus::AxtPolicySnapshot;
    #[cfg(test)]
    use iroha_data_model::soracloud::{
        SoraRuntimeReceiptV1, SoraServiceHandlerClassV1, SoraServiceHealthStatusV1,
        SoraServiceMailboxMessageV1, SoraServiceRuntimeStateV1,
    };
    use iroha_data_model::{
        ChainId,
        events::pipeline::PipelineEventBox,
        nexus::{GroupBinding, HandleBudget, HandleSubject},
    };
    use iroha_logger::warn;
    use iroha_primitives::time::TimeSource;

    use super::{
        event::{map_block_err_to_reason, map_sig_err_to_reason},
        *,
    };
    use crate::{
        smartcontracts::ivm::cache::IvmCache,
        state::{
            StateBlock, StateReadOnlyWithTransactions, StateTransaction,
            storage_transactions::TransactionsReadOnly,
        },
        sumeragi::network_topology::Role,
    };
    #[cfg(test)]
    use crate::{
        soracloud_runtime::{
            SoracloudOrderedMailboxExecutionRequest, SoracloudOrderedMailboxExecutionResult,
            SoracloudRuntimeExecutionError,
        },
        state::StateReadOnly,
    };

    #[inline]
    fn bind_transaction_context(
        state_tx: &mut StateTransaction<'_, '_>,
        metadata: &crate::tx::PreparedTransactionMetadata,
        routing: crate::queue::RoutingDecision,
    ) {
        state_tx.current_lane_id = Some(routing.lane_id);
        state_tx.current_dataspace_id = Some(routing.dataspace_id);
        state_tx.world.current_dataspace_id = Some(routing.dataspace_id);
        state_tx.tx_call_hash = Some(iroha_crypto::Hash::from(metadata.entrypoint_hash));
        state_tx.current_tx_hash = Some(metadata.signed_hash);
    }

    #[allow(clippy::too_many_arguments)]
    fn prepare_stateful_admission(
        state_tx: &mut StateTransaction<'_, '_>,
        tx: &SignedTransaction,
        authority: &AccountId,
        metadata: &crate::tx::PreparedTransactionMetadata,
        routing: crate::queue::RoutingDecision,
        instruction_count: usize,
        is_genesis: bool,
    ) -> Result<crate::tx::StatefulAdmission, (TransactionRejectionReason, &'static str)> {
        bind_transaction_context(state_tx, metadata, routing);
        if missing_authority_requires_rejection(
            state_tx,
            tx,
            authority,
            instruction_count,
            is_genesis,
        ) {
            return Err((
                TransactionRejectionReason::AccountDoesNotExist(
                    iroha_data_model::query::error::FindError::Account(authority.clone()),
                ),
                "reject(no-authority)",
            ));
        }
        validate_block_transaction_admission(state_tx, tx, routing)
            .map_err(|reason| (reason, "reject(admission)"))
    }

    #[cfg(feature = "telemetry")]
    #[inline]
    fn observe_default_pipeline_stage(
        state_block: &StateBlock<'_>,
        stage: &'static str,
        started: Instant,
    ) -> (LaneId, f64) {
        let lane = state_block.nexus.routing_policy.default_lane;
        let elapsed_ms = started.elapsed().as_secs_f64() * 1_000.0;
        state_block
            .metrics()
            .observe_pipeline_stage_ms(lane, stage, elapsed_ms);
        (lane, elapsed_ms)
    }

    fn reject_overlay_with_fees(
        state_block_mut: &mut StateBlock<'_>,
        tx: &iroha_data_model::transaction::SignedTransaction,
        authority: &AccountId,
        overlay: &crate::pipeline::overlay::TxOverlay,
        metadata: &crate::tx::PreparedTransactionMetadata,
        routing: crate::queue::RoutingDecision,
        rejection: TransactionRejectionReason,
    ) -> TransactionResultInner {
        if matches!(
            rejection,
            TransactionRejectionReason::Validation(
                iroha_data_model::ValidationFail::InternalError(_)
            )
        ) {
            return Err(rejection);
        }

        let mut fee_tx = state_block_mut.transaction();
        fee_tx.current_lane_id = Some(routing.lane_id);
        fee_tx.current_dataspace_id = Some(routing.dataspace_id);
        fee_tx.world.current_dataspace_id = Some(routing.dataspace_id);
        fee_tx.tx_call_hash = Some(iroha_crypto::Hash::from(tx.hash_as_entrypoint()));
        fee_tx.current_tx_hash = Some(tx.hash());

        charge_fees_for_applied_overlay_with_encoded_len(
            &mut fee_tx,
            authority,
            tx,
            overlay,
            metadata.encoded_len,
        )
        .map_err(TransactionRejectionReason::Validation)?;
        fee_tx.apply();
        Err(rejection)
    }

    fn overlay_limit_rejection(
        overlay: &TxOverlay,
        max_instructions: usize,
        max_bytes: u64,
    ) -> Option<TransactionRejectionReason> {
        let instruction_count = overlay.instruction_count();
        if max_instructions > 0 && instruction_count > max_instructions {
            return Some(TransactionRejectionReason::Validation(
                iroha_data_model::ValidationFail::NotPermitted(format!(
                    "overlay exceeds max instructions: {instruction_count} > {max_instructions}"
                )),
            ));
        }
        let byte_size = overlay.byte_size() as u64;
        (max_bytes > 0 && byte_size > max_bytes).then(|| {
            TransactionRejectionReason::Validation(iroha_data_model::ValidationFail::NotPermitted(
                format!("overlay exceeds max bytes: {byte_size} > {max_bytes}"),
            ))
        })
    }

    fn record_pure_access_reads(
        state_block: &StateBlock<'_>,
        access: Option<&crate::pipeline::access::AccessSet>,
    ) {
        let Some(access) = access else { return };
        for key in access
            .read_keys
            .iter()
            .filter(|key| !access.write_keys.contains(*key))
        {
            crate::sumeragi::witness::record_read_from_access_key(state_block, key);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_signed_overlay_transaction(
        state_block: &mut StateBlock<'_>,
        tx: &SignedTransaction,
        authority: &AccountId,
        metadata: &crate::tx::PreparedTransactionMetadata,
        overlay: &TxOverlay,
        routing: crate::queue::RoutingDecision,
        chunk_size: usize,
        is_genesis: bool,
    ) -> TransactionResultInner {
        let mut state_tx = state_block.transaction();
        bind_transaction_context(&mut state_tx, metadata, routing);
        let bootstrap = crate::executor::ContractDeploymentSelfBootstrapAuthorization::derive(
            &state_tx.world,
            authority,
            tx,
        );
        if missing_authority_requires_rejection(
            &state_tx,
            tx,
            authority,
            overlay.instruction_count(),
            is_genesis,
        ) {
            return Err(TransactionRejectionReason::AccountDoesNotExist(
                iroha_data_model::query::error::FindError::Account(authority.clone()),
            ));
        }
        let admission = validate_block_transaction_admission(&mut state_tx, tx, routing)?;
        if let Err(error) = overlay.apply_signed_transaction_with_chunk(
            &mut state_tx,
            authority,
            chunk_size,
            bootstrap.as_ref(),
        ) {
            let rejection = TransactionRejectionReason::Validation(error);
            drop(state_tx);
            return reject_overlay_with_fees(
                state_block,
                tx,
                authority,
                overlay,
                metadata,
                routing,
                rejection,
            );
        }
        charge_fees_for_applied_overlay_with_encoded_len(
            &mut state_tx,
            authority,
            tx,
            overlay,
            metadata.encoded_len,
        )
        .map_err(TransactionRejectionReason::Validation)?;
        let trigger_sequence = match state_tx.execute_data_triggers_dfs(authority) {
            Ok(sequence) => sequence,
            Err(rejection) => {
                drop(state_tx);
                return reject_overlay_with_fees(
                    state_block,
                    tx,
                    authority,
                    overlay,
                    metadata,
                    routing,
                    rejection,
                );
            }
        };
        commit_stateful_admission_sequence(&mut state_tx, &admission)?;
        state_tx.apply();
        Ok(trigger_sequence)
    }

    fn charge_rejected_live_batch_fees(
        state_block_mut: &mut StateBlock<'_>,
        tx: &iroha_data_model::transaction::SignedTransaction,
        authority: &AccountId,
        gas_used: u64,
        lane_id: LaneId,
        dataspace_id: DataSpaceId,
        rejection_reason: &TransactionRejectionReason,
    ) -> Result<(), TransactionRejectionReason> {
        if !rejected_live_batch_gas_is_accountable(gas_used, rejection_reason) {
            return Ok(());
        }

        let mut fee_tx = state_block_mut.transaction();
        fee_tx.current_lane_id = Some(lane_id);
        fee_tx.current_dataspace_id = Some(dataspace_id);
        fee_tx.world.current_dataspace_id = Some(dataspace_id);
        fee_tx.tx_call_hash = Some(iroha_crypto::Hash::from(tx.hash_as_entrypoint()));
        fee_tx.current_tx_hash = Some(tx.hash());

        charge_fees_for_rejected_live_batch(&mut fee_tx, authority, tx, gas_used)
            .map_err(TransactionRejectionReason::Validation)?;
        fee_tx.apply();
        Ok(())
    }

    fn rejected_live_batch_gas_is_accountable(
        gas_used: u64,
        rejection_reason: &TransactionRejectionReason,
    ) -> bool {
        gas_used > 0
            && !matches!(
                rejection_reason,
                TransactionRejectionReason::Validation(
                    iroha_data_model::ValidationFail::InternalError(_)
                )
            )
    }

    fn account_rejected_live_batch_gas(
        state_block_mut: &mut StateBlock<'_>,
        gas_used: u64,
        rejection_reason: &TransactionRejectionReason,
    ) {
        if rejected_live_batch_gas_is_accountable(gas_used, rejection_reason) {
            state_block_mut.gas_used_in_block =
                state_block_mut.gas_used_in_block.saturating_add(gas_used);
        }
    }

    /// Block that was validated and accepted.
    #[derive(Debug, Clone)]
    pub struct ValidBlock {
        block: SignedBlock,
        signatures_verified: bool,
    }

    /// Timing breakdown for block validation stages.
    #[derive(Debug, Clone, Copy, Default)]
    #[allow(clippy::struct_field_names)]
    pub struct ValidationTimings {
        /// Elapsed milliseconds for stateless checks.
        pub(crate) stateless_ms: u64,
        /// Elapsed milliseconds spent in state-dependent stateless checks.
        pub(crate) stateless_state_dependent_ms: u64,
        /// Elapsed milliseconds spent in snapshot-based stateless checks.
        pub(crate) stateless_snapshot_ms: u64,
        /// Elapsed milliseconds for execution/stateful checks.
        pub(crate) execution_ms: u64,
        /// Elapsed milliseconds spent ensuring DA indexes are hydrated.
        pub(crate) execution_da_indexes_ms: u64,
        /// Elapsed milliseconds spent creating the state block.
        pub(crate) execution_state_block_ms: u64,
        /// Elapsed milliseconds spent executing transactions.
        pub(crate) execution_tx_ms: u64,
        /// Elapsed milliseconds spent in signature micro-batching for stateless pre-pass.
        pub(crate) execution_tx_signature_batch_ms: u64,
        /// Elapsed milliseconds spent in stateless transaction validation.
        pub(crate) execution_tx_stateless_ms: u64,
        /// Elapsed milliseconds spent deriving access sets.
        pub(crate) execution_tx_access_ms: u64,
        /// Elapsed milliseconds spent building overlays.
        pub(crate) execution_tx_overlay_ms: u64,
        /// Elapsed milliseconds spent building the conflict graph/DAG.
        pub(crate) execution_tx_dag_ms: u64,
        /// Elapsed milliseconds spent scheduling the transaction order.
        pub(crate) execution_tx_schedule_ms: u64,
        /// Elapsed milliseconds spent applying overlays and finalizing results.
        pub(crate) execution_tx_apply_ms: u64,
        /// Elapsed milliseconds spent preparing apply accounting before layer execution.
        pub(crate) execution_tx_apply_setup_ms: u64,
        /// Elapsed milliseconds spent building conflict-free apply layers.
        pub(crate) execution_tx_apply_layer_build_ms: u64,
        /// Elapsed milliseconds spent executing time triggers.
        pub(crate) execution_tx_time_triggers_ms: u64,
        /// Elapsed milliseconds spent finalizing block results after time triggers.
        pub(crate) execution_tx_finalize_ms: u64,
        /// Elapsed milliseconds spent submitting FASTPQ transcript digest work.
        pub(crate) execution_tx_finalize_digest_submit_ms: u64,
        /// Elapsed milliseconds spent preparing FASTPQ entry dataspace records.
        pub(crate) execution_tx_finalize_dataspaces_ms: u64,
        /// Elapsed milliseconds spent computing and storing the transaction set hash.
        pub(crate) execution_tx_finalize_tx_set_ms: u64,
        /// Elapsed milliseconds spent finalizing and draining FASTPQ transfer transcripts.
        pub(crate) execution_tx_finalize_transcripts_ms: u64,
        /// Elapsed milliseconds spent draining AXT state for block results.
        pub(crate) execution_tx_finalize_axt_ms: u64,
        /// Elapsed milliseconds spent publishing transaction results into the block.
        pub(crate) execution_tx_finalize_set_results_ms: u64,
        /// Elapsed finalization milliseconds not attributed to a narrower sub-stage.
        pub(crate) execution_tx_finalize_other_ms: u64,
        /// Elapsed milliseconds spent preparing apply layers (validation + setup).
        pub(crate) execution_tx_apply_prep_ms: u64,
        /// Elapsed milliseconds spent executing detached overlays.
        pub(crate) execution_tx_apply_detached_ms: u64,
        /// Elapsed milliseconds spent merging detached deltas (excluding fallback).
        pub(crate) execution_tx_apply_merge_ms: u64,
        /// Elapsed milliseconds spent in sequential fallback during apply.
        pub(crate) execution_tx_apply_fallback_ms: u64,
        /// Elapsed milliseconds spent applying quarantine transactions.
        pub(crate) execution_tx_apply_quarantine_ms: u64,
        /// Elapsed milliseconds spent in the sequential apply path (when parallel apply is off).
        pub(crate) execution_tx_apply_sequential_ms: u64,
        /// Elapsed milliseconds spent materializing transaction results after apply.
        pub(crate) execution_tx_apply_results_ms: u64,
        /// Elapsed apply milliseconds not attributed to a narrower apply sub-stage.
        pub(crate) execution_tx_apply_other_ms: u64,
        /// Elapsed milliseconds spent validating AXT envelopes.
        pub(crate) execution_axt_ms: u64,
        /// Elapsed milliseconds spent validating DA shard cursors.
        pub(crate) execution_da_cursor_ms: u64,
        /// Elapsed milliseconds spent checking genesis transaction invariants.
        pub(crate) execution_genesis_clean_ms: u64,
        /// Total elapsed milliseconds for validation.
        pub(crate) total_ms: u64,
    }

    impl ValidationTimings {
        /// Create an empty timing snapshot.
        #[cfg(test)]
        pub(crate) fn new() -> Self {
            Self::default()
        }
    }

    type Error = (Box<SignedBlock>, Box<BlockValidationError>);

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum SccpRootValidation {
        Enforce,
        #[cfg(test)]
        Defer,
    }

    #[cfg(test)]
    fn collect_ready_soracloud_mailbox_messages(
        state_transaction: &StateTransaction<'_, '_>,
    ) -> Vec<SoraServiceMailboxMessageV1> {
        let execution_sequence =
            crate::smartcontracts::isi::soracloud::next_soracloud_audit_sequence(state_transaction);
        let consumed: BTreeSet<Hash> = state_transaction
            .world
            .soracloud_runtime_receipts
            .iter()
            .filter_map(|(_receipt_id, receipt)| receipt.mailbox_message_id)
            .collect();
        let mut messages: Vec<_> = state_transaction
            .world
            .soracloud_mailbox_messages
            .iter()
            .filter_map(|(message_id, message)| {
                if consumed.contains(message_id) {
                    return None;
                }
                if message.available_after_sequence > execution_sequence {
                    return None;
                }
                if let Some(expires_at) = message.expires_at_sequence
                    && expires_at <= execution_sequence
                {
                    return None;
                }
                Some(message.clone())
            })
            .collect();
        messages.sort_unstable_by(|left, right| {
            left.available_after_sequence
                .cmp(&right.available_after_sequence)
                .then_with(|| left.enqueue_sequence.cmp(&right.enqueue_sequence))
                .then_with(|| left.message_id.cmp(&right.message_id))
        });
        messages
    }

    #[cfg(test)]
    fn authoritative_pending_mailbox_messages(
        state_transaction: &StateTransaction<'_, '_>,
        service_name: &iroha_data_model::name::Name,
    ) -> u32 {
        let consumed: BTreeSet<Hash> = state_transaction
            .world
            .soracloud_runtime_receipts
            .iter()
            .filter_map(|(_receipt_id, receipt)| receipt.mailbox_message_id)
            .collect();
        u32::try_from(
            state_transaction
                .world
                .soracloud_mailbox_messages
                .iter()
                .filter(|(message_id, message)| {
                    !consumed.contains(message_id) && message.to_service == *service_name
                })
                .count(),
        )
        .unwrap_or(u32::MAX)
    }

    #[cfg(test)]
    fn synthetic_mailbox_runtime_failure(
        request: SoracloudOrderedMailboxExecutionRequest,
        error: SoracloudRuntimeExecutionError,
    ) -> SoracloudOrderedMailboxExecutionResult {
        let outcome_label = error.kind.label();
        let result_commitment = Hash::new(
            format!(
                "soracloud:runtime-failure:{}:{}:{}:{}:{}",
                request.mailbox_message.message_id,
                request.deployment.service_name,
                request.deployment.current_service_version,
                request.mailbox_message.to_handler,
                outcome_label,
            )
            .as_bytes(),
        );
        let receipt_id = Hash::new(
            format!(
                "soracloud:runtime-failure-receipt:{}:{}:{}:{}:{}",
                request.mailbox_message.message_id,
                request.deployment.service_name,
                request.deployment.current_service_version,
                request.execution_sequence,
                outcome_label,
            )
            .as_bytes(),
        );
        let mut runtime_state = request.runtime_state.unwrap_or(SoraServiceRuntimeStateV1 {
            schema_version: iroha_data_model::soracloud::SORA_SERVICE_RUNTIME_STATE_VERSION_V1,
            service_name: request.deployment.service_name.clone(),
            active_service_version: request.deployment.current_service_version.clone(),
            health_status: SoraServiceHealthStatusV1::Degraded,
            load_factor_bps: 0,
            materialized_bundle_hash: request.bundle.container.bundle_hash,
            rollout_handle: request
                .deployment
                .active_rollout
                .as_ref()
                .map(|rollout| rollout.rollout_handle.clone()),
            pending_mailbox_message_count: request.authoritative_pending_mailbox_messages,
            last_receipt_id: None,
        });
        runtime_state.health_status = SoraServiceHealthStatusV1::Degraded;
        runtime_state.pending_mailbox_message_count = request
            .authoritative_pending_mailbox_messages
            .saturating_sub(1);

        SoracloudOrderedMailboxExecutionResult {
            state_mutations: Vec::new(),
            outbound_mailbox_messages: Vec::new(),
            response_bytes: Vec::new(),
            content_type: None,
            runtime_state: Some(runtime_state),
            runtime_receipt: iroha_data_model::soracloud::SoraRuntimeReceiptV1 {
                schema_version: iroha_data_model::soracloud::SORA_RUNTIME_RECEIPT_VERSION_V1,
                receipt_id,
                service_name: request.deployment.service_name,
                service_version: request.deployment.current_service_version,
                handler_name: request.mailbox_message.to_handler.clone(),
                handler_class: request
                    .handler
                    .as_ref()
                    .map(|handler| handler.class)
                    .unwrap_or(iroha_data_model::soracloud::SoraServiceHandlerClassV1::Update),
                request_commitment: request.mailbox_message.payload_commitment,
                result_commitment,
                certified_by: iroha_data_model::soracloud::SoraCertifiedResponsePolicyV1::None,
                emitted_sequence: request.execution_sequence,
                mailbox_message_id: Some(request.mailbox_message.message_id),
                journal_artifact_hash: None,
                checkpoint_artifact_hash: None,
                placement_id: None,
                selected_validator_account_id: None,
                selected_peer_id: None,
            },
        }
    }

    #[cfg(test)]
    fn validate_mailbox_runtime_receipt(
        request: &SoracloudOrderedMailboxExecutionRequest,
        receipt: &SoraRuntimeReceiptV1,
    ) -> Result<(), String> {
        let deployment = &request.deployment;
        let mailbox_message = &request.mailbox_message;
        let expected_handler_class = request
            .handler
            .as_ref()
            .map(|handler| handler.class)
            .unwrap_or(SoraServiceHandlerClassV1::Update);
        if receipt.service_name.as_ref() != deployment.service_name.as_ref() {
            return Err(format!(
                "receipt service `{}` does not match request service `{}`",
                receipt.service_name.as_ref(),
                deployment.service_name.as_ref()
            ));
        }
        if receipt.service_version.as_str() != deployment.current_service_version.as_str() {
            return Err(format!(
                "receipt service version `{}` does not match request version `{}`",
                receipt.service_version.as_str(),
                deployment.current_service_version.as_str()
            ));
        }
        if receipt.handler_name.as_ref() != mailbox_message.to_handler.as_ref() {
            return Err(format!(
                "receipt handler `{}` does not match mailbox handler `{}`",
                receipt.handler_name.as_ref(),
                mailbox_message.to_handler.as_ref()
            ));
        }
        if receipt.handler_class != expected_handler_class {
            return Err(format!(
                "receipt handler class `{:?}` does not match expected `{:?}`",
                receipt.handler_class, expected_handler_class
            ));
        }
        if receipt.mailbox_message_id.as_ref() != Some(&mailbox_message.message_id) {
            return Err(format!(
                "receipt mailbox message id `{:?}` does not match request mailbox message `{}`",
                &receipt.mailbox_message_id, &mailbox_message.message_id
            ));
        }
        if receipt.request_commitment != mailbox_message.payload_commitment {
            return Err(format!(
                "receipt request commitment `{}` does not match mailbox commitment `{}`",
                &receipt.request_commitment, &mailbox_message.payload_commitment
            ));
        }
        if receipt.emitted_sequence != request.execution_sequence {
            return Err(format!(
                "receipt emitted sequence `{}` does not match request execution sequence `{}`",
                receipt.emitted_sequence, request.execution_sequence
            ));
        }
        Ok(())
    }

    /// Test-only harness for legacy block-time mailbox execution.
    ///
    /// Production replay must not depend on a local Soracloud runtime. Runtime
    /// effects must be persisted through explicit Soracloud ISIs in committed
    /// transactions so Kura replay reconstructs the same WSV on every peer.
    #[cfg(test)]
    fn execute_soracloud_mailbox_runtime(state_block: &mut StateBlock<'_>) {
        let Some(runtime) = state_block.soracloud_runtime.clone() else {
            return;
        };
        let mut state_transaction = state_block.transaction();
        let ready_messages = collect_ready_soracloud_mailbox_messages(&state_transaction);
        if ready_messages.is_empty() {
            return;
        }

        let mut failed = false;
        for message in ready_messages {
            let (deployment, bundle) =
                match crate::smartcontracts::isi::soracloud::load_active_bundle(
                    &state_transaction,
                    &message.to_service,
                ) {
                    Ok(context) => context,
                    Err(error) => {
                        warn!(
                            ?error,
                            message_id = %message.message_id,
                            service = %message.to_service,
                            "skipping Soracloud mailbox execution because the active bundle context is missing"
                        );
                        continue;
                    }
                };
            let handler = bundle
                .service
                .handlers
                .iter()
                .find(|handler| handler.handler_name == message.to_handler)
                .cloned();
            let request = SoracloudOrderedMailboxExecutionRequest {
                observed_height: state_transaction.block_height(),
                observed_block_hash: StateReadOnly::latest_block_hash(&state_transaction)
                    .map(Hash::from),
                execution_sequence:
                    crate::smartcontracts::isi::soracloud::next_soracloud_audit_sequence(
                        &state_transaction,
                    ),
                deployment,
                bundle,
                handler,
                mailbox_message: message.clone(),
                runtime_state: state_transaction
                    .world
                    .soracloud_service_runtime
                    .get(&message.to_service)
                    .cloned(),
                authoritative_pending_mailbox_messages: authoritative_pending_mailbox_messages(
                    &state_transaction,
                    &message.to_service,
                ),
            };
            let result = match runtime.execute_ordered_mailbox(request.clone()) {
                Ok(result) => result,
                Err(error) => synthetic_mailbox_runtime_failure(request.clone(), error),
            };
            let SoracloudOrderedMailboxExecutionResult {
                state_mutations,
                outbound_mailbox_messages,
                response_bytes: _response_bytes,
                content_type: _content_type,
                runtime_state,
                runtime_receipt,
            } = result;
            if let Err(error) = validate_mailbox_runtime_receipt(&request, &runtime_receipt) {
                warn!(
                    error = %error,
                    message_id = %message.message_id,
                    "Soracloud mailbox execution returned a receipt that does not match the execution request"
                );
                failed = true;
                break;
            }

            for mutation in state_mutations {
                let binding_name: iroha_data_model::name::Name = match mutation.binding_name.parse()
                {
                    Ok(binding_name) => binding_name,
                    Err(error) => {
                        warn!(
                            ?error,
                            message_id = %message.message_id,
                            binding_name = %mutation.binding_name,
                            "Soracloud mailbox execution returned an invalid binding name"
                        );
                        failed = true;
                        break;
                    }
                };
                if let Err(error) =
                    crate::smartcontracts::isi::soracloud::apply_soracloud_state_mutation(
                        &mut state_transaction,
                        &request.deployment.service_name,
                        &binding_name,
                        &mutation.state_key,
                        mutation.operation,
                        mutation.payload,
                        mutation.encryption,
                        None,
                        None,
                        None,
                        runtime_receipt.receipt_id,
                        request.execution_sequence,
                    )
                {
                    warn!(
                        ?error,
                        message_id = %message.message_id,
                        binding_name = %binding_name,
                        state_key = %mutation.state_key,
                        "failed to persist Soracloud service-state mutation returned by mailbox execution"
                    );
                    failed = true;
                    break;
                }
            }
            if failed {
                break;
            }

            for outbound in outbound_mailbox_messages {
                if let Err(error) =
                    crate::smartcontracts::isi::soracloud::write_soracloud_mailbox_message(
                        &mut state_transaction,
                        outbound,
                    )
                {
                    warn!(
                        ?error,
                        message_id = %message.message_id,
                        "failed to persist outbound Soracloud mailbox message"
                    );
                    failed = true;
                    break;
                }
            }
            if failed {
                break;
            }
            if let Some(runtime_state) = runtime_state
                && let Err(error) =
                    crate::smartcontracts::isi::soracloud::write_soracloud_runtime_state(
                        &mut state_transaction,
                        runtime_state,
                    )
            {
                warn!(
                    ?error,
                    message_id = %message.message_id,
                    "failed to persist Soracloud runtime-state write-back"
                );
                failed = true;
                break;
            }
            if let Err(error) =
                crate::smartcontracts::isi::soracloud::write_soracloud_runtime_receipt(
                    &mut state_transaction,
                    runtime_receipt,
                )
            {
                warn!(
                    ?error,
                    message_id = %message.message_id,
                    "failed to persist Soracloud runtime receipt"
                );
                failed = true;
                break;
            }
        }

        if !failed {
            state_transaction.apply();
        }
    }

    #[cfg(feature = "telemetry")]
    type MetricsRef<'a> = Option<&'a crate::telemetry::StateTelemetry>;
    #[cfg(not(feature = "telemetry"))]
    type MetricsRef<'a> = ();

    #[derive(Debug)]
    struct StaticValidationData {
        expected_block_height: usize,
        max_clock_drift: Duration,
        tx_params: iroha_data_model::parameter::TransactionParameters,
        crypto_cfg: Arc<iroha_config::parameters::actual::Crypto>,
        pipeline_cfg: iroha_config::parameters::actual::Pipeline,
        pipeline_parallelism: crate::state::PipelineParallelism,
        aggregate_lane: LaneId,
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub(crate) struct SumeragiV2ValidationContext {
        context_id: iroha_data_model::block::consensus_v2::HeightContextId,
        height: u64,
        epoch: u64,
        consensus_mode: iroha_data_model::block::consensus_v2::ConsensusMode,
        view_zero_leader: iroha_data_model::block::consensus_v2::ValidatorIndex,
        snapshot_bootstrap: Option<iroha_data_model::block::consensus_v2::SnapshotBootstrapAnchor>,
        authenticated_height_context:
            Option<Arc<iroha_data_model::block::consensus_v2::HeightContext>>,
    }

    impl SumeragiV2ValidationContext {
        /// Freeze the exact authenticated height context required to validate
        /// context-bound body attachments and their weighted signer quorum.
        pub(crate) fn from_height_context(
            context: &iroha_data_model::block::consensus_v2::HeightContext,
        ) -> Self {
            Self {
                context_id: context.id(),
                height: context.height,
                epoch: context.epoch,
                consensus_mode: context.mode,
                view_zero_leader: context.leader(0),
                snapshot_bootstrap: context.snapshot_bootstrap,
                authenticated_height_context: Some(Arc::new(context.clone())),
            }
        }

        #[cfg(test)]
        fn for_body_without_context_bound_attachments(block: &SignedBlock) -> Self {
            Self {
                context_id: iroha_data_model::block::consensus_v2::HeightContextId(
                    HashOf::from_untyped_unchecked(Hash::new(b"v2-block-validation-test-context")),
                ),
                height: block.header().height().get(),
                epoch: 0,
                consensus_mode: iroha_data_model::block::consensus_v2::ConsensusMode::Permissioned,
                view_zero_leader: 0,
                snapshot_bootstrap: None,
                authenticated_height_context: None,
            }
        }

        fn authenticated_height_context(
            &self,
        ) -> Option<&iroha_data_model::block::consensus_v2::HeightContext> {
            self.authenticated_height_context.as_deref()
        }
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    enum ConsensusValidationProfile {
        LegacyLive,
        SignedGenesis {
            consensus_mode: iroha_data_model::block::consensus_v2::ConsensusMode,
        },
        #[cfg(test)]
        Replay,
        SumeragiV2 {
            block_cadence: Duration,
            context: SumeragiV2ValidationContext,
        },
    }

    impl ConsensusValidationProfile {
        const fn replay_compatibility(&self) -> bool {
            #[cfg(test)]
            {
                return matches!(self, Self::Replay);
            }
            #[cfg(not(test))]
            {
                false
            }
        }

        const fn requires_previous_roster_evidence(&self) -> bool {
            match self {
                #[cfg(test)]
                Self::Replay => false,
                Self::SumeragiV2 { .. } => false,
                Self::LegacyLive | Self::SignedGenesis { .. } => true,
            }
        }

        const fn require_execution_context(&self) -> bool {
            match self {
                #[cfg(test)]
                Self::Replay => false,
                Self::LegacyLive | Self::SignedGenesis { .. } | Self::SumeragiV2 { .. } => true,
            }
        }

        const fn validate_execution_routes(&self) -> bool {
            match self {
                #[cfg(test)]
                Self::Replay => false,
                Self::LegacyLive | Self::SignedGenesis { .. } | Self::SumeragiV2 { .. } => true,
            }
        }

        /// Return whether validation may publish best-effort pipeline recovery metadata.
        ///
        /// Signed genesis validation executes against a disposable state overlay before
        /// consensus. It must not mutate Kura or invalidate the startup replay binding that
        /// protects the still-empty canonical store.
        const fn persist_pipeline_recovery_sidecar(&self) -> bool {
            !matches!(self, Self::SignedGenesis { .. })
        }

        const fn enforce_local_wall_clock(&self) -> bool {
            !matches!(self, Self::SumeragiV2 { .. })
        }

        const fn v2_block_cadence(&self) -> Option<Duration> {
            match self {
                Self::SumeragiV2 { block_cadence, .. } => Some(*block_cadence),
                Self::LegacyLive | Self::SignedGenesis { .. } => None,
                #[cfg(test)]
                Self::Replay => None,
            }
        }

        const fn snapshot_bootstrap(
            &self,
        ) -> Option<iroha_data_model::block::consensus_v2::SnapshotBootstrapAnchor> {
            match self {
                Self::SumeragiV2 { context, .. } => context.snapshot_bootstrap,
                Self::LegacyLive | Self::SignedGenesis { .. } => None,
                #[cfg(test)]
                Self::Replay => None,
            }
        }

        const fn v2_context(&self) -> Option<&SumeragiV2ValidationContext> {
            match self {
                Self::SumeragiV2 { context, .. } => Some(context),
                Self::LegacyLive | Self::SignedGenesis { .. } => None,
                #[cfg(test)]
                Self::Replay => None,
            }
        }

        const fn authoritative_consensus_mode(
            &self,
        ) -> Option<iroha_data_model::block::consensus_v2::ConsensusMode> {
            match self {
                Self::SignedGenesis { consensus_mode } => Some(*consensus_mode),
                Self::SumeragiV2 { context, .. } => Some(context.consensus_mode),
                // Legacy validation has no authenticated NPoS height context.
                Self::LegacyLive => {
                    Some(iroha_data_model::block::consensus_v2::ConsensusMode::Permissioned)
                }
                #[cfg(test)]
                Self::Replay => None,
            }
        }
    }

    #[allow(clippy::too_many_lines)]
    pub fn validate_axt_envelopes(
        block: &SignedBlock,
        state_block: &StateBlock<'_>,
    ) -> Result<(), BlockValidationError> {
        let snapshot = block.axt_policy_snapshot().cloned().ok_or_else(|| {
            BlockValidationError::AxtEnvelopeValidationFailed(AxtEnvelopeValidationDetails {
                message: "block result is missing its required AXT policy snapshot".to_owned(),
                reason: AxtRejectReason::MissingPolicy,
                snapshot_version: None,
                dataspace: None,
                lane: None,
                next_min_handle_era: None,
                next_min_sub_nonce: None,
            })
        })?;
        let snapshot_version = snapshot.version;
        let make_axt_error_with =
            |reason: AxtRejectReason,
             message: &str,
             dataspace: Option<DataSpaceId>,
             lane: Option<LaneId>,
             next_min_handle_era: Option<u64>,
             next_min_sub_nonce: Option<u64>| {
                BlockValidationError::AxtEnvelopeValidationFailed(AxtEnvelopeValidationDetails {
                    message: message.to_owned(),
                    reason,
                    snapshot_version: Some(snapshot_version),
                    dataspace,
                    lane,
                    next_min_handle_era,
                    next_min_sub_nonce,
                })
            };
        snapshot.validate().map_err(|error| {
            make_axt_error_with(
                AxtRejectReason::PolicyDenied,
                &format!("invalid AXT policy snapshot: {error}"),
                None,
                None,
                None,
                None,
            )
        })?;
        let axt_timing = state_block.nexus.axt;
        let policies: BTreeMap<_, _> = snapshot
            .entries
            .iter()
            .map(|binding| (binding.dsid, binding.policy))
            .collect();
        let snapshot_slot = snapshot
            .entries
            .iter()
            .map(|entry| entry.policy.current_slot)
            .filter(|slot| *slot > 0)
            .max()
            .unwrap_or(0);
        let retention_slots = state_block.nexus.axt.replay_retention_slots.get();
        let mut seen: BTreeSet<AxtHandleReplayKey> = BTreeSet::new();

        if let Some(envelopes) = block.axt_envelopes() {
            #[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
            struct HandleBudgetKey {
                binding: [u8; 32],
                handle_era: u64,
                target_lane: LaneId,
                manifest_root: [u8; 32],
                scope: Vec<String>,
                subject: HandleSubject,
                group_binding: GroupBinding,
                expiry_slot: u64,
                budget: HandleBudget,
                max_clock_skew_ms: Option<u32>,
            }

            struct HandleAccumulator {
                total: Quantity,
                per_dsid: BTreeMap<DataSpaceId, Quantity>,
            }

            impl HandleAccumulator {
                fn new() -> Self {
                    Self {
                        total: Quantity::zero(),
                        per_dsid: BTreeMap::new(),
                    }
                }

                fn apply(
                    &mut self,
                    dsid: DataSpaceId,
                    amount: &Quantity,
                    budget: &HandleBudget,
                ) -> Result<(), String> {
                    self.total = self
                        .total
                        .checked_add(amount)
                        .map_err(|error| format!("handle budget overflow: {error}"))?;
                    let entry = self.per_dsid.entry(dsid).or_insert_with(Quantity::zero);
                    *entry = entry
                        .checked_add(amount)
                        .map_err(|error| format!("per-dataspace budget overflow: {error}"))?;
                    if &self.total > &budget.remaining {
                        return Err("handle budget exceeded".to_owned());
                    }
                    if let Some(per_use) = budget.per_use.as_ref()
                        && &*entry > per_use
                    {
                        return Err("per-use budget exceeded".to_owned());
                    }
                    Ok(())
                }
            }

            let validate_proof = |proof: &ProofBlob,
                                  dsid: DataSpaceId,
                                  policy: &AxtPolicyEntry,
                                  policy_slot: u64,
                                  min_expiry_slot: Option<u64>|
             -> Result<(), BlockValidationError> {
                let make_proof_error = |reason, message: &str| {
                    make_axt_error_with(
                        reason,
                        message,
                        Some(dsid),
                        Some(policy.target_lane),
                        None,
                        None,
                    )
                };
                let reject_proof_if = |condition, reason, message: &str| {
                    if condition {
                        Err(make_proof_error(reason, message))
                    } else {
                        Ok(())
                    }
                };
                reject_proof_if(
                    proof.payload.is_empty(),
                    AxtRejectReason::Proof,
                    "empty proof payload",
                )?;
                reject_proof_if(
                    policy.manifest_root.iter().all(|byte| *byte == 0),
                    AxtRejectReason::Manifest,
                    "policy manifest root is zeroed",
                )?;
                let envelope =
                    ivm::codec::decode_canonical_norito::<AxtProofEnvelope>(&proof.payload)
                        .map_err(|err| {
                            make_proof_error(
                                AxtRejectReason::Proof,
                                &format!("proof payload is not an AXT proof envelope: {err}"),
                            )
                        })?;
                reject_proof_if(
                    envelope.dsid != dsid || envelope.manifest_root != policy.manifest_root,
                    AxtRejectReason::Manifest,
                    "proof does not match policy manifest root",
                )?;
                if let Some(expiry_slot) = proof.expiry_slot {
                    reject_proof_if(
                        expiry_slot == 0,
                        AxtRejectReason::Proof,
                        "proof expiry slot is zero",
                    )?;
                    let expiry_deadline = ivm::axt::expiry_slot_with_skew(
                        expiry_slot,
                        axt_timing.slot_length_ms,
                        axt_timing.max_clock_skew_ms,
                        None,
                    );
                    reject_proof_if(
                        policy_slot > 0 && policy_slot > expiry_deadline,
                        AxtRejectReason::Expiry,
                        "proof expired relative to policy slot",
                    )?;
                    if let Some(min_expiry) = min_expiry_slot {
                        reject_proof_if(
                            min_expiry > expiry_slot,
                            AxtRejectReason::Expiry,
                            "proof expires before handle",
                        )?;
                    }
                }
                fastpq_prover::verify_axt_proof_envelope(&envelope).map_err(|err| {
                    make_proof_error(
                        AxtRejectReason::Proof,
                        &format!("FASTPQ verification failed: {err}"),
                    )
                })?;
                Ok(())
            };

            let handle_budget_key =
                |handle: &AssetHandle| -> Result<HandleBudgetKey, BlockValidationError> {
                    if handle.manifest_view_root.len() != 32 {
                        return Err(make_axt_error_with(
                            AxtRejectReason::Manifest,
                            "handle manifest root must be 32 bytes",
                            None,
                            None,
                            None,
                            None,
                        ));
                    }
                    let mut manifest_root = [0u8; 32];
                    manifest_root.copy_from_slice(&handle.manifest_view_root);
                    Ok(HandleBudgetKey {
                        binding: *handle.axt_binding.as_bytes(),
                        handle_era: handle.handle_era,
                        target_lane: handle.target_lane,
                        manifest_root,
                        scope: handle.scope.clone(),
                        subject: handle.subject.clone(),
                        group_binding: handle.group_binding.clone(),
                        expiry_slot: handle.expiry_slot,
                        budget: handle.budget.clone(),
                        max_clock_skew_ms: handle.max_clock_skew_ms,
                    })
                };

            for envelope in envelopes {
                let envelope_lane = envelope.lane;
                let make_env_error = |reason, message: &str, dsid| {
                    make_axt_error_with(reason, message, dsid, Some(envelope_lane), None, None)
                };
                let make_env_policy_error =
                    |reason, message: &str, dsid, next_min_handle_era, next_min_sub_nonce| {
                        make_axt_error_with(
                            reason,
                            message,
                            dsid,
                            Some(envelope_lane),
                            next_min_handle_era,
                            next_min_sub_nonce,
                        )
                    };
                let reject_env_if = |condition, reason, message: &str, dsid| {
                    if condition {
                        Err(make_env_error(reason, message, dsid))
                    } else {
                        Ok(())
                    }
                };
                let expected_commit_height = block.header().height().get();
                if envelope.commit_height != expected_commit_height {
                    return Err(make_env_error(
                        AxtRejectReason::Descriptor,
                        &format!(
                            "envelope commit height {} does not match block height {expected_commit_height}",
                            envelope.commit_height
                        ),
                        None,
                    ));
                }
                if let Err(err) = iroha_data_model::nexus::validate_descriptor(&envelope.descriptor)
                {
                    return Err(make_env_error(
                        AxtRejectReason::Descriptor,
                        &format!("invalid descriptor: {err}"),
                        None,
                    ));
                }
                let expected_binding = envelope.descriptor.binding().map_err(|err| {
                    make_env_error(
                        AxtRejectReason::Descriptor,
                        &format!("failed to compute descriptor binding: {err}"),
                        None,
                    )
                })?;
                reject_env_if(
                    expected_binding != envelope.binding,
                    AxtRejectReason::Descriptor,
                    "descriptor binding does not match envelope binding",
                    None,
                )?;
                let expected_dsids: BTreeSet<_> =
                    envelope.descriptor.dsids.iter().copied().collect();
                let mut touch_specs: BTreeMap<DataSpaceId, &iroha_data_model::nexus::AxtTouchSpec> =
                    BTreeMap::new();
                for spec in &envelope.descriptor.touches {
                    touch_specs.insert(spec.dsid, spec);
                }
                reject_env_if(
                    envelope
                        .touches
                        .windows(2)
                        .any(|pair| pair[0].dsid >= pair[1].dsid),
                    AxtRejectReason::Descriptor,
                    "touch fragments are not strictly ordered by dataspace",
                    None,
                )?;
                let mut touch_dsids: BTreeSet<DataSpaceId> = BTreeSet::new();
                for touch in &envelope.touches {
                    reject_env_if(
                        ivm::axt::validate_model_touch_manifest(&touch.manifest).is_err(),
                        AxtRejectReason::Descriptor,
                        "touch manifest paths are not canonical",
                        Some(touch.dsid),
                    )?;
                    reject_env_if(
                        !expected_dsids.contains(&touch.dsid),
                        AxtRejectReason::Descriptor,
                        "touch references undeclared dataspace",
                        Some(touch.dsid),
                    )?;
                    reject_env_if(
                        !touch_dsids.insert(touch.dsid),
                        AxtRejectReason::Descriptor,
                        "duplicate touch manifest for dataspace",
                        Some(touch.dsid),
                    )?;
                    if let Some(spec) = touch_specs.get(&touch.dsid) {
                        reject_env_if(
                            (!spec.read.is_empty() || !spec.write.is_empty())
                                && touch.manifest.read.is_empty()
                                && touch.manifest.write.is_empty(),
                            AxtRejectReason::Descriptor,
                            "missing touch manifest for dataspace",
                            Some(touch.dsid),
                        )?;
                        reject_env_if(
                            !touch.manifest.read.iter().all(|entry| {
                                spec.read.iter().any(|prefix| entry.starts_with(prefix))
                            }),
                            AxtRejectReason::Descriptor,
                            "touch manifest read entry outside descriptor",
                            Some(touch.dsid),
                        )?;
                        reject_env_if(
                            !touch.manifest.write.iter().all(|entry| {
                                spec.write.iter().any(|prefix| entry.starts_with(prefix))
                            }),
                            AxtRejectReason::Descriptor,
                            "touch manifest write entry outside descriptor",
                            Some(touch.dsid),
                        )?;
                    } else if !touch.manifest.read.is_empty() || !touch.manifest.write.is_empty() {
                        return Err(make_env_error(
                            AxtRejectReason::Descriptor,
                            "touch manifest provided without descriptor spec",
                            Some(touch.dsid),
                        ));
                    }
                }
                for spec in &envelope.descriptor.touches {
                    reject_env_if(
                        (!spec.read.is_empty() || !spec.write.is_empty())
                            && !touch_dsids.contains(&spec.dsid),
                        AxtRejectReason::Descriptor,
                        "missing touch manifest for dataspace",
                        Some(spec.dsid),
                    )?;
                }
                let mut proofs_by_ds: BTreeMap<DataSpaceId, ProofBlob> = BTreeMap::new();
                reject_env_if(
                    envelope
                        .proofs
                        .windows(2)
                        .any(|pair| pair[0].dsid >= pair[1].dsid),
                    AxtRejectReason::Proof,
                    "proof fragments are not strictly ordered by dataspace",
                    None,
                )?;
                for proof in &envelope.proofs {
                    reject_env_if(
                        !expected_dsids.contains(&proof.dsid),
                        AxtRejectReason::Descriptor,
                        "proof references undeclared dataspace",
                        Some(proof.dsid),
                    )?;
                    let policy = policies.get(&proof.dsid).ok_or_else(|| {
                        make_env_error(
                            AxtRejectReason::MissingPolicy,
                            "no policy for dataspace",
                            Some(proof.dsid),
                        )
                    })?;
                    validate_proof(&proof.proof, proof.dsid, policy, policy.current_slot, None)?;
                    reject_env_if(
                        proofs_by_ds
                            .insert(proof.dsid, proof.proof.clone())
                            .is_some(),
                        AxtRejectReason::Proof,
                        "duplicate proof for dataspace",
                        Some(proof.dsid),
                    )?;
                }

                let mut dataspace_proofs_present: BTreeSet<DataSpaceId> =
                    proofs_by_ds.keys().copied().collect();
                let mut accumulators: BTreeMap<HandleBudgetKey, HandleAccumulator> =
                    BTreeMap::new();

                reject_env_if(
                    envelope.handles.windows(2).any(|pair| {
                        let key = |fragment: &AxtHandleFragment| {
                            (
                                *fragment.handle.axt_binding.as_bytes(),
                                fragment.handle.handle_era,
                                fragment.handle.sub_nonce,
                                fragment.intent.asset_dsid,
                                fragment.amount.clone(),
                            )
                        };
                        key(&pair[0]) >= key(&pair[1])
                    }),
                    AxtRejectReason::Duplicate,
                    "handle fragments are not strictly ordered by producer key",
                    None,
                )?;
                for fragment in &envelope.handles {
                    let binding = fragment.handle.axt_binding;
                    reject_env_if(
                        binding.as_bytes() != envelope.binding.as_bytes(),
                        AxtRejectReason::Descriptor,
                        "handle binding does not match envelope binding",
                        None,
                    )?;
                    let policy = policies.get(&fragment.intent.asset_dsid).ok_or_else(|| {
                        make_env_error(
                            AxtRejectReason::MissingPolicy,
                            "no policy for dataspace",
                            Some(fragment.intent.asset_dsid),
                        )
                    })?;
                    let fragment_dsid = fragment.intent.asset_dsid;
                    let make_fragment_error = |reason, message: &str| {
                        make_env_error(reason, message, Some(fragment_dsid))
                    };
                    let make_fragment_policy_error = |reason, message: &str| {
                        make_env_policy_error(
                            reason,
                            message,
                            Some(fragment_dsid),
                            Some(policy.min_handle_era),
                            Some(policy.min_sub_nonce),
                        )
                    };
                    let reject_fragment_if = |condition, reason, message: &str| {
                        if condition {
                            Err(make_fragment_error(reason, message))
                        } else {
                            Ok(())
                        }
                    };
                    let reject_fragment_policy_if = |condition, reason, message: &str| {
                        if condition {
                            Err(make_fragment_policy_error(reason, message))
                        } else {
                            Ok(())
                        }
                    };
                    reject_fragment_if(
                        !expected_dsids.contains(&fragment.intent.asset_dsid),
                        AxtRejectReason::Descriptor,
                        "handle references undeclared dataspace",
                    )?;
                    let policy_slot = policy.current_slot;
                    let record_slot = if policy_slot > 0 {
                        policy_slot
                    } else {
                        snapshot_slot
                    };
                    reject_fragment_policy_if(
                        fragment.handle.handle_era == 0,
                        AxtRejectReason::HandleEra,
                        "handle era is zero",
                    )?;
                    reject_fragment_policy_if(
                        fragment.handle.sub_nonce == 0,
                        AxtRejectReason::SubNonce,
                        "handle sub-nonce is zero",
                    )?;
                    reject_fragment_if(
                        fragment.handle.expiry_slot == 0,
                        AxtRejectReason::Expiry,
                        "handle expiry slot is zero",
                    )?;
                    reject_fragment_if(
                        fragment.handle.scope.is_empty(),
                        AxtRejectReason::PolicyDenied,
                        "handle scope is empty",
                    )?;
                    reject_fragment_if(
                        fragment
                            .handle
                            .scope
                            .iter()
                            .all(|scope| scope != &fragment.intent.op.kind),
                        AxtRejectReason::PolicyDenied,
                        "handle scope does not permit intent kind",
                    )?;
                    reject_fragment_if(
                        fragment.handle.subject.account != fragment.intent.op.from,
                        AxtRejectReason::PolicyDenied,
                        "handle subject does not match intent sender",
                    )?;
                    reject_fragment_if(
                        fragment
                            .handle
                            .group_binding
                            .composability_group_id
                            .is_empty(),
                        AxtRejectReason::PolicyDenied,
                        "handle composability group id is empty",
                    )?;
                    reject_fragment_if(
                        policy.target_lane != fragment.handle.target_lane,
                        AxtRejectReason::Lane,
                        "handle target lane does not match policy",
                    )?;
                    reject_fragment_if(
                        policy.manifest_root.iter().all(|byte| *byte == 0),
                        AxtRejectReason::Manifest,
                        "policy manifest root is zeroed",
                    )?;
                    reject_fragment_if(
                        fragment
                            .handle
                            .manifest_view_root
                            .iter()
                            .all(|byte| *byte == 0),
                        AxtRejectReason::Manifest,
                        "handle manifest root is zeroed",
                    )?;
                    reject_fragment_if(
                        policy.manifest_root != fragment.handle.manifest_view_root,
                        AxtRejectReason::Manifest,
                        "handle manifest root does not match policy",
                    )?;
                    reject_fragment_policy_if(
                        fragment.handle.handle_era < policy.min_handle_era,
                        AxtRejectReason::HandleEra,
                        "handle era below policy minimum",
                    )?;
                    reject_fragment_policy_if(
                        fragment.handle.sub_nonce < policy.min_sub_nonce,
                        AxtRejectReason::SubNonce,
                        "handle sub-nonce below policy minimum",
                    )?;
                    let requested_skew_ms = fragment
                        .handle
                        .max_clock_skew_ms
                        .map_or(axt_timing.max_clock_skew_ms, u64::from);
                    reject_fragment_if(
                        requested_skew_ms > axt_timing.max_clock_skew_ms,
                        AxtRejectReason::Expiry,
                        "handle max_clock_skew_ms exceeds configured bound",
                    )?;
                    let expiry_slot = ivm::axt::expiry_slot_with_skew(
                        fragment.handle.expiry_slot,
                        axt_timing.slot_length_ms,
                        axt_timing.max_clock_skew_ms,
                        fragment.handle.max_clock_skew_ms,
                    );
                    reject_fragment_if(
                        policy_slot > 0 && policy_slot > expiry_slot,
                        AxtRejectReason::Expiry,
                        "handle expired relative to policy slot",
                    )?;

                    let replay_key = AxtHandleReplayKey::from_handle(&fragment.handle);
                    if let Some(entry) = state_block.world.axt_replay_ledger().get(&replay_key)
                        && !entry.is_expired(record_slot, retention_slots)
                    {
                        return Err(make_fragment_policy_error(
                            AxtRejectReason::ReplayCache,
                            "handle replayed in persisted ledger",
                        ));
                    }

                    let proof = fragment
                        .proof
                        .clone()
                        .or_else(|| proofs_by_ds.get(&fragment.intent.asset_dsid).cloned())
                        .ok_or_else(|| {
                            make_fragment_error(
                                AxtRejectReason::Proof,
                                "missing proof for dataspace",
                            )
                        })?;
                    validate_proof(
                        &proof,
                        fragment.intent.asset_dsid,
                        policy,
                        policy_slot,
                        Some(fragment.handle.expiry_slot),
                    )?;
                    dataspace_proofs_present.insert(fragment.intent.asset_dsid);

                    let resolved_amount = ivm::axt::resolve_handle_amount_components(
                        fragment.intent.asset_dsid,
                        fragment.intent.op.amount.as_ref(),
                        Some(proof.payload.as_slice()),
                    )
                    .map_err(|error| {
                        let (reason, message) = match error {
                            ivm::axt::HandleAmountResolutionError::MissingAmount => {
                                (
                                    AxtRejectReason::Budget,
                                    "intent amount is absent and no committed proof amount was provided",
                                )
                            }
                            ivm::axt::HandleAmountResolutionError::InvalidProofEnvelope => {
                                (
                                    AxtRejectReason::Proof,
                                    "proof payload is not a canonical AXT proof envelope",
                                )
                            }
                            ivm::axt::HandleAmountResolutionError::Mismatch => {
                                (
                                    AxtRejectReason::Budget,
                                    "intent amount does not match proof committed amount",
                                )
                            }
                            ivm::axt::HandleAmountResolutionError::ZeroAmount => {
                                (AxtRejectReason::Budget, "handle amount must be non-zero")
                            }
                            ivm::axt::HandleAmountResolutionError::InvalidProofScalar => {
                                (
                                    AxtRejectReason::Proof,
                                    "handle amount is not exactly representable by the V1 proof statement",
                                )
                            }
                            ivm::axt::HandleAmountResolutionError::CommitmentMismatch => {
                                (
                                    AxtRejectReason::Proof,
                                    "proof amount commitment does not bind its canonical statement",
                                )
                            }
                        };
                        make_fragment_error(reason, message)
                    })?;

                    if fragment.intent.op.amount.is_some() {
                        reject_fragment_if(
                            fragment.amount.as_ref() != Some(&resolved_amount.amount),
                            AxtRejectReason::Budget,
                            "handle fragment amount does not match the resolved intent amount",
                        )?;
                    } else if fragment.amount.is_some() {
                        return Err(make_fragment_error(
                            AxtRejectReason::Budget,
                            "hidden handle amount must be redacted in fragment",
                        ));
                    }
                    reject_fragment_if(
                        fragment.amount_commitment != resolved_amount.amount_commitment,
                        AxtRejectReason::Budget,
                        "handle amount commitment does not match the resolved proof statement",
                    )?;

                    let budget_key = handle_budget_key(&fragment.handle)?;
                    let budget = budget_key.budget.clone();
                    accumulators
                        .entry(budget_key)
                        .or_insert_with(HandleAccumulator::new)
                        .apply(fragment_dsid, &resolved_amount.amount, &budget)
                        .map_err(|msg| make_fragment_error(AxtRejectReason::Budget, &msg))?;

                    reject_fragment_if(
                        ivm::axt::validate_model_asset_handle(&fragment.handle).is_err(),
                        AxtRejectReason::PolicyDenied,
                        "handle fields are not canonical or usable",
                    )?;
                    reject_fragment_if(
                        ivm::axt::validate_model_remote_spend_intent(&fragment.intent).is_err(),
                        AxtRejectReason::PolicyDenied,
                        "remote spend intent fields are not canonical or usable",
                    )?;
                    reject_fragment_if(
                        !seen.insert(replay_key),
                        AxtRejectReason::ReplayCache,
                        "duplicate handle usage in block",
                    )?;
                }

                for dsid in &expected_dsids {
                    reject_env_if(
                        !dataspace_proofs_present.contains(dsid),
                        AxtRejectReason::Proof,
                        "proof missing for dataspace",
                        Some(*dsid),
                    )?;
                }
            }
        }
        Ok(())
    }

    /// Counts of signatures attached to a block.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct SignatureTally {
        /// Total signatures present on the block (all roles).
        pub present: usize,
        /// Deduplicated signatures from commit-eligible roles (leader, validators, set-B, proxy tail).
        pub counted: usize,
        /// Signatures contributed by set-B validators (role `SetBValidator`).
        pub set_b_signatures: usize,
    }

    /// Build a signature tally for the given block under the provided topology.
    pub fn commit_signature_tally(block: &SignedBlock, topology: &Topology) -> SignatureTally {
        let mut counted = BTreeSet::new();
        let commit_roles: &[Role] = &[
            Role::Leader,
            Role::ProxyTail,
            Role::ValidatingPeer,
            Role::SetBValidator,
        ];
        for signature in topology.filter_signatures_by_roles(commit_roles, block.signatures()) {
            if let Ok(idx) = usize::try_from(signature.index()) {
                counted.insert(idx);
            }
        }

        let set_b_signatures = topology
            .filter_signatures_by_roles(&[Role::SetBValidator], block.signatures())
            .count();

        SignatureTally {
            present: block.signatures().count(),
            counted: counted.len(),
            set_b_signatures,
        }
    }

    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    struct AutonomousMergeCarrierContent {
        ordinary_entrypoints: usize,
        external_contexts: usize,
        autonomous_lane_payloads: usize,
        lane_payload_ownerships: usize,
        has_da: bool,
        has_npos: bool,
        has_axt_envelopes: bool,
        axt_snapshot_mismatch: bool,
        has_native_participant_frontiers: bool,
    }

    impl ValidBlock {
        fn validate_autonomous_merge_carrier_content(
            content: AutonomousMergeCarrierContent,
        ) -> Result<(), BlockValidationError> {
            if content != AutonomousMergeCarrierContent::default() {
                return Err(Self::execution_context_error(
                    "certified merge execution carrier contains an incompatible ordinary, DA, NPoS, AXT, Native, or lane-payload effect",
                ));
            }
            Ok(())
        }

        fn new_unverified(block: SignedBlock) -> Self {
            Self {
                block,
                signatures_verified: false,
            }
        }

        #[cfg(test)]
        pub(crate) fn new_unverified_for_tests(block: SignedBlock) -> Self {
            Self::new_unverified(block)
        }

        fn new_signatures_verified(block: SignedBlock) -> Self {
            Self {
                block,
                signatures_verified: true,
            }
        }

        #[cfg(test)]
        pub(crate) fn committed_from_replay_signed_block(block: SignedBlock) -> CommittedBlock {
            Self::new_signatures_verified(block)
                .commit_unchecked()
                .unpack(|_| {})
        }

        #[cfg(test)]
        fn mark_signatures_verified(&mut self) {
            self.signatures_verified = true;
        }

        fn clear_signatures_verified(&mut self) {
            self.signatures_verified = false;
        }

        #[cfg(test)]
        fn signatures_verified_for_tests(&self) -> bool {
            self.signatures_verified
        }

        fn verify_unique_signers(block: &SignedBlock) -> Result<(), SignatureVerificationError> {
            let mut seen = BTreeSet::new();
            for signature in block.signatures() {
                let signer = usize::try_from(signature.index())
                    .map_err(|_| SignatureVerificationError::UnknownSignatory)?;
                if !seen.insert(signer) {
                    return Err(SignatureVerificationError::DuplicateSignature { signer });
                }
            }
            Ok(())
        }

        fn is_bls_normal_public_key(public_key: &PublicKey) -> bool {
            crate::sumeragi::is_bls_normal_public_key(public_key)
        }

        fn verify_leader_signature(
            block: &SignedBlock,
            topology: &Topology,
        ) -> Result<(), SignatureVerificationError> {
            use SignatureVerificationError::{LeaderMissing, UnknownSignature};

            // Enforce BLS-normal for leader
            if !Self::is_bls_normal_public_key(topology.leader().public_key()) {
                return Err(LeaderMissing);
            }

            let Some(signature) = topology
                .filter_signatures_by_roles(&[Role::Leader], block.signatures())
                .next()
            else {
                return Err(LeaderMissing);
            };

            signature
                .signature()
                .verify_hash(topology.leader().public_key(), block.hash())
                .map_err(|_err| UnknownSignature)?;

            Ok(())
        }

        fn verify_validator_signatures(
            block: &SignedBlock,
            topology: &Topology,
        ) -> Result<(), SignatureVerificationError> {
            // Enforce BLS-normal for validator roles in Set A + Set B (including proxy tail).
            let valid_roles: &[Role] =
                &[Role::ValidatingPeer, Role::SetBValidator, Role::ProxyTail];

            topology
                .filter_signatures_by_roles(valid_roles, block.signatures())
                .try_for_each(|signature| {
                    use SignatureVerificationError::{UnknownSignatory, UnknownSignature};

                    let signatory =
                        usize::try_from(signature.index()).map_err(|_err| UnknownSignatory)?;
                    let signatory: &PeerId =
                        topology.as_ref().get(signatory).ok_or(UnknownSignatory)?;
                    if !Self::is_bls_normal_public_key(signatory.public_key()) {
                        return Err(UnknownSignature);
                    }

                    signature
                        .signature()
                        .verify_hash(signatory.public_key(), block.hash())
                        .map_err(|_err| UnknownSignature)?;

                    Ok(())
                })?;

            Ok(())
        }

        fn verify_no_undefined_signatures(
            block: &SignedBlock,
            topology: &Topology,
        ) -> Result<(), SignatureVerificationError> {
            if topology
                .filter_signatures_by_roles(&[Role::Undefined], block.signatures())
                .next()
                .is_some()
            {
                return Err(SignatureVerificationError::UnknownSignatory);
            }

            Ok(())
        }

        fn verify_signer_set(
            topology: &Topology,
            signers: &BTreeSet<crate::sumeragi::consensus::ValidatorIndex>,
            allow_quorum_bypass: bool,
        ) -> Result<(), SignatureVerificationError> {
            let roster_len = topology.as_ref().len();
            if roster_len <= 1 {
                return Ok(());
            }

            let min_votes_for_commit = topology.min_votes_for_commit();

            let mut seen = BTreeSet::new();
            for signer in signers {
                let signer = usize::try_from(*signer)
                    .map_err(|_| SignatureVerificationError::UnknownSignatory)?;
                if signer >= roster_len {
                    return Err(SignatureVerificationError::UnknownSignatory);
                }
                if !seen.insert(signer) {
                    return Err(SignatureVerificationError::DuplicateSignature { signer });
                }
            }

            let votes_count = signers.len();
            if votes_count < min_votes_for_commit && !allow_quorum_bypass {
                return Err(SignatureVerificationError::NotEnoughSignatures {
                    votes_count,
                    min_votes_for_commit,
                });
            }

            Ok(())
        }

        /// Verify every signature present on the block against the provided topology.
        ///
        /// This only checks signatures that exist on the block; it does not require a particular
        /// role to be present and accepts partial signature sets as long as each entry is valid.
        fn verify_signatures_against_topology(
            block: &SignedBlock,
            topology: &Topology,
        ) -> Result<(), SignatureVerificationError> {
            let hash = block.hash();
            for signature in block.signatures() {
                let signatory = usize::try_from(signature.index())
                    .map_err(|_| SignatureVerificationError::UnknownSignatory)?;
                let peer = topology
                    .as_ref()
                    .get(signatory)
                    .ok_or(SignatureVerificationError::UnknownSignatory)?;
                let role = topology.role(peer);
                match role {
                    Role::Leader | Role::ValidatingPeer | Role::ProxyTail | Role::SetBValidator => {
                        if !Self::is_bls_normal_public_key(peer.public_key()) {
                            return Err(SignatureVerificationError::UnknownSignature);
                        }
                        signature
                            .signature()
                            .verify_hash(peer.public_key(), hash)
                            .map_err(|_| SignatureVerificationError::UnknownSignature)?;
                    }
                    Role::Undefined => return Err(SignatureVerificationError::UnknownSignatory),
                }
            }
            Ok(())
        }

        #[cfg(test)]
        fn verify_signatures_against_topology_with_pops(
            block: &SignedBlock,
            topology: &Topology,
            pops: &BTreeMap<PublicKey, Vec<u8>>,
        ) -> Result<(), SignatureVerificationError> {
            let hash = block.hash();
            let mut bls_normal_signatures: Vec<&[u8]> = Vec::new();
            let mut bls_normal_public_keys: Vec<&PublicKey> = Vec::new();
            let mut bls_normal_pops: Vec<&[u8]> = Vec::new();
            for signature in block.signatures() {
                let signatory = usize::try_from(signature.index())
                    .map_err(|_| SignatureVerificationError::UnknownSignatory)?;
                let peer = topology
                    .as_ref()
                    .get(signatory)
                    .ok_or(SignatureVerificationError::UnknownSignatory)?;
                let role = topology.role(peer);
                match role {
                    Role::Leader | Role::ValidatingPeer | Role::ProxyTail | Role::SetBValidator => {
                        if !Self::is_bls_normal_public_key(peer.public_key()) {
                            return Err(SignatureVerificationError::UnknownSignature);
                        }
                        let pop = pops
                            .get(peer.public_key())
                            .ok_or(SignatureVerificationError::MissingPop)?;
                        let signature_payload = signature.signature().payload();
                        iroha_crypto::Signature::try_from_bytes(signature_payload)
                            .map_err(|_| SignatureVerificationError::UnknownSignature)?;
                        bls_normal_signatures.push(signature_payload);
                        bls_normal_public_keys.push(peer.public_key());
                        bls_normal_pops.push(pop.as_slice());
                    }
                    Role::Undefined => return Err(SignatureVerificationError::UnknownSignatory),
                }
            }
            if !bls_normal_signatures.is_empty() {
                iroha_crypto::bls_normal_verify_aggregate_same_message_fast(
                    hash.as_ref(),
                    &bls_normal_signatures,
                    &bls_normal_public_keys,
                    &bls_normal_pops,
                )
                .map_err(|_| SignatureVerificationError::UnknownSignature)?;
            }
            Ok(())
        }

        /// Validate the signature set for the block against the provided topology and key registry.
        ///
        /// Unlike [`Self::is_commit`], this accepts partial signature sets and only enforces that
        /// each present signature is unique, maps to a known validator role, and uses a live
        /// consensus key.
        #[cfg(test)]
        pub(crate) fn validate_signatures_subset_world(
            block: &SignedBlock,
            topology: &Topology,
            world: &impl WorldReadOnly,
        ) -> Result<(), SignatureVerificationError> {
            if block.header().is_genesis() {
                return Ok(());
            }
            Self::validate_signatures_subset_world_exact(block, topology, world)
        }

        /// Verify the exact stored signature indices and payloads, including at genesis.
        ///
        /// Certificate-bound replay uses this after authenticating the canonical block wire;
        /// signer-index recovery would change the certified payload and is therefore forbidden.
        #[cfg(test)]
        pub(crate) fn validate_signatures_subset_world_exact(
            block: &SignedBlock,
            topology: &Topology,
            world: &impl WorldReadOnly,
        ) -> Result<(), SignatureVerificationError> {
            Self::verify_unique_signers(block)?;
            let params = world.parameters();
            let sumeragi = params.sumeragi();
            let height = block.header().height().get();
            if world.consensus_keys().is_empty() {
                Self::verify_signatures_against_topology(block, topology)?;
                return Self::enforce_consensus_key_lifecycle_world(block, topology, world);
            }
            let pops = Self::collect_validator_pops(
                world,
                height,
                sumeragi.key_overlap_grace_blocks,
                sumeragi.key_expiry_grace_blocks,
            )?;
            Self::verify_signatures_against_topology_with_pops(block, topology, &pops)?;
            Self::enforce_consensus_key_lifecycle_world(block, topology, world)
        }

        /// Verify exact stored signature indices against a frozen v2 artifact authority.
        ///
        /// Replay must not derive signature authority from mutable WSV key registries. The
        /// artifact's roster and roster-aligned PoPs are the only authority for this check.
        pub(crate) fn validate_signatures_subset_v2_artifact_exact(
            block: &SignedBlock,
            artifact: &consensus_v2::finality::V2FinalityArtifact,
        ) -> Result<(), SignatureVerificationError> {
            Self::verify_unique_signers(block)?;
            consensus_v2::finality::verify_validator_power_roster_pops(
                &artifact.height_context.roster,
                &artifact.validator_set_pops,
            )
            .map_err(|_| SignatureVerificationError::MissingPop)?;
            let hash = block.hash();
            for signature in block.signatures() {
                let signer = usize::try_from(signature.index())
                    .map_err(|_| SignatureVerificationError::UnknownSignatory)?;
                let validator = artifact
                    .height_context
                    .roster
                    .get(signer)
                    .ok_or(SignatureVerificationError::UnknownSignatory)?;
                if !Self::is_bls_normal_public_key(validator.validator.public_key()) {
                    return Err(SignatureVerificationError::UnknownSignature);
                }
                signature
                    .signature()
                    .verify_hash(validator.validator.public_key(), hash)
                    .map_err(|_| SignatureVerificationError::UnknownSignature)?;
            }
            Ok(())
        }

        #[cfg(test)]
        pub(crate) fn validate_signatures_subset(
            block: &SignedBlock,
            topology: &Topology,
            state: &impl StateReadOnly,
        ) -> Result<(), SignatureVerificationError> {
            Self::validate_signatures_subset_world(block, topology, state.world())
        }

        #[cfg(test)]
        fn collect_validator_pops(
            world: &impl WorldReadOnly,
            height: u64,
            overlap_grace_blocks: u64,
            expiry_grace_blocks: u64,
        ) -> Result<BTreeMap<PublicKey, Vec<u8>>, SignatureVerificationError> {
            let mut pops: BTreeMap<PublicKey, Vec<u8>> = BTreeMap::new();
            for (id, record) in world.consensus_keys().iter() {
                if id.role != ConsensusKeyRole::Validator {
                    continue;
                }
                if !record.is_live_at(height, overlap_grace_blocks, expiry_grace_blocks) {
                    continue;
                }
                if Self::is_bls_normal_public_key(&record.public_key) {
                    let Some(pop) = record.pop.as_ref() else {
                        return Err(SignatureVerificationError::MissingPop);
                    };
                    if let Some(existing) = pops.get(&record.public_key) {
                        if existing.as_slice() != pop.as_slice() {
                            return Err(SignatureVerificationError::Other);
                        }
                        continue;
                    }
                    pops.insert(record.public_key.clone(), pop.clone());
                }
            }
            Ok(pops)
        }

        pub(crate) fn enforce_consensus_key_lifecycle_world(
            block: &SignedBlock,
            topology: &Topology,
            world: &impl WorldReadOnly,
        ) -> Result<(), SignatureVerificationError> {
            if block.header().is_genesis() {
                return Ok(());
            }
            // Skip enforcement until consensus keys are explicitly registered. Once any
            // registry entries exist, validators must present a live key for signing.
            if world.consensus_keys().is_empty() {
                return Ok(());
            }
            let params = world.parameters();
            let sumeragi = params.sumeragi();
            let overlap = sumeragi.key_overlap_grace_blocks;
            let expiry_grace = sumeragi.key_expiry_grace_blocks;
            let height = block.header().height().get();
            for signature in topology.filter_signatures_by_roles(
                &[
                    Role::ValidatingPeer,
                    Role::SetBValidator,
                    Role::Leader,
                    Role::ProxyTail,
                ],
                block.signatures(),
            ) {
                let signatory = usize::try_from(signature.index())
                    .map_err(|_| SignatureVerificationError::UnknownSignatory)?;
                let signatory = topology
                    .as_ref()
                    .get(signatory)
                    .ok_or(SignatureVerificationError::UnknownSignatory)?;
                let pk = signatory.public_key();
                let pk_label = pk.to_string();
                let mut found_index_record = false;
                let mut live = world
                    .consensus_keys_by_pk()
                    .get(&pk_label)
                    .is_some_and(|ids| {
                        ids.iter().any(|id| {
                            world.consensus_keys().get(id).is_some_and(|rec| {
                                found_index_record = true;
                                rec.id.role == ConsensusKeyRole::Validator
                                    && rec.is_live_at(height, overlap, expiry_grace)
                            })
                        })
                    });
                if !live && !found_index_record {
                    // Fallback when the pk index is stale or missing for this peer.
                    live = world.consensus_keys().iter().any(|(id, rec)| {
                        id.role == ConsensusKeyRole::Validator
                            && rec.public_key == *pk
                            && rec.is_live_at(height, overlap, expiry_grace)
                    });
                }
                if !live {
                    return Err(SignatureVerificationError::InactiveConsensusKey);
                }
            }
            Ok(())
        }

        pub(crate) fn enforce_consensus_key_lifecycle(
            block: &SignedBlock,
            topology: &Topology,
            state: &impl StateReadOnly,
        ) -> Result<(), SignatureVerificationError> {
            Self::enforce_consensus_key_lifecycle_world(block, topology, state.world())
        }

        fn ensure_genesis_transactions_clean(
            block: &SignedBlock,
            genesis_account: &AccountId,
            expected_chain_id: &ChainId,
        ) -> Result<(), BlockValidationError> {
            if block.header().is_genesis() {
                if !block.has_results() {
                    iroha_logger::error!(
                        "Invalid genesis block rejected during validation: execution results missing"
                    );
                    return Err(BlockValidationError::InvalidGenesis(
                        InvalidGenesisError::ContainsErrors,
                    ));
                }
                if let Err(err) = check_genesis_block(block, genesis_account, expected_chain_id) {
                    iroha_logger::error!(
                        error = %err,
                        "Invalid genesis block rejected during validation"
                    );
                    return Err(BlockValidationError::InvalidGenesis(err));
                }
            }
            Ok(())
        }

        fn validate_inner(
            mut block: SignedBlock,
            topology: &Topology,
            expected_chain_id: &ChainId,
            genesis_account: &AccountId,
            time_source: &TimeSource,
            state_block: &mut StateBlock<'_>,
            mut send_events: Option<&mut dyn FnMut(PipelineEventBox)>,
        ) -> WithEvents<Result<ValidBlock, Error>> {
            let validation = (|| {
                Self::validate_static(
                    &block,
                    topology,
                    expected_chain_id,
                    genesis_account,
                    state_block,
                    false,
                    time_source,
                )?;
                Self::validate_staged_merge_reference(&block, state_block)?;
                let exec_witness_guard = (!state_block.replay_compatibility)
                    .then(crate::sumeragi::witness::exec_witness_guard);
                Self::validate_and_record_transactions(&mut block, state_block, None, true)?;
                validate_axt_envelopes(&block, state_block)?;
                Self::validate_staged_merge_execution_authorization(&block, state_block)?;
                if !state_block.replay_compatibility {
                    state_block.capture_exec_witness();
                }
                drop(exec_witness_guard);
                if block.is_empty() {
                    return Err(BlockValidationError::EmptyBlock);
                }
                Self::ensure_genesis_transactions_clean(&block, genesis_account, expected_chain_id)
            })();
            match validation {
                Ok(()) => WithEvents::new(Ok(Self::new_signatures_verified(block))),
                Err(error) => {
                    if let Some(send_events) = send_events.as_deref_mut() {
                        send_events(PipelineEventBox::from(BlockEvent {
                            header: block.header(),
                            status: BlockStatus::Rejected(map_block_err_to_reason(&error)),
                        }));
                    }
                    WithEvents::new(Err((Box::new(block), Box::new(error))))
                }
            }
        }

        /// Validate the given block, apply resulting state changes,
        /// and record any transaction errors back into the block.
        pub fn validate(
            block: SignedBlock,
            topology: &Topology,
            expected_chain_id: &ChainId,
            genesis_account: &AccountId,
            time_source: &TimeSource,
            state_block: &mut StateBlock<'_>,
        ) -> WithEvents<Result<ValidBlock, Error>> {
            Self::validate_inner(
                block,
                topology,
                expected_chain_id,
                genesis_account,
                time_source,
                state_block,
                None,
            )
        }

        /// Validate the given block and emit a rejection event on failure using the provided callback.
        pub fn validate_with_events<F: Fn(PipelineEventBox)>(
            block: SignedBlock,
            topology: &Topology,
            expected_chain_id: &ChainId,
            genesis_account: &AccountId,
            time_source: &TimeSource,
            state_block: &mut StateBlock<'_>,
            send_events: F,
        ) -> WithEvents<Result<ValidBlock, Error>> {
            let mut send_events = send_events;
            Self::validate_inner(
                block,
                topology,
                expected_chain_id,
                genesis_account,
                time_source,
                state_block,
                Some(&mut send_events),
            )
        }

        /// Same as [`Self::validate`] but:
        /// * Block will be validated (statically checked) with read-only state
        /// * If block is valid, voting block will be released,
        ///   and transactions will be validated (executed) with write state
        #[allow(clippy::too_many_arguments)]
        pub fn validate_keep_voting_block<'state>(
            block: SignedBlock,
            topology: &Topology,
            expected_chain_id: &ChainId,
            genesis_account: &AccountId,
            time_source: &TimeSource,
            state: &'state State,
            voting_block: &mut Option<VotingBlock>,
            soft_fork: bool,
        ) -> WithEvents<Result<(ValidBlock, StateBlock<'state>), Error>> {
            Self::validate_keep_voting_block_inner(
                block,
                topology,
                expected_chain_id,
                genesis_account,
                time_source,
                state,
                voting_block,
                soft_fork,
                None,
                false,
                ConsensusValidationProfile::LegacyLive,
                false,
                None,
            )
            .unbox_state_block()
        }

        /// Validate signed genesis against its authenticated consensus mode without committing it.
        ///
        /// The mode must come from the canonical signed genesis handshake metadata. It is threaded
        /// explicitly because the pre-execution world cannot yet contain genesis parameters.
        #[allow(clippy::too_many_arguments)]
        pub fn validate_signed_genesis_keep_voting_block<'state>(
            block: SignedBlock,
            topology: &Topology,
            expected_chain_id: &ChainId,
            genesis_account: &AccountId,
            time_source: &TimeSource,
            state: &'state State,
            voting_block: &mut Option<VotingBlock>,
            consensus_mode: iroha_data_model::block::consensus_v2::ConsensusMode,
        ) -> WithEvents<Result<(ValidBlock, StateBlock<'state>), Error>> {
            Self::validate_keep_voting_block_inner(
                block,
                topology,
                expected_chain_id,
                genesis_account,
                time_source,
                state,
                voting_block,
                false,
                None,
                false,
                ConsensusValidationProfile::SignedGenesis { consensus_mode },
                false,
                None,
            )
            .unbox_state_block()
        }

        /// Test-only replay validation entrypoint for exact recovery fixtures.
        #[cfg(test)]
        #[allow(clippy::too_many_arguments)]
        pub(crate) fn validate_keep_voting_block_for_replay<'state>(
            block: SignedBlock,
            topology: &Topology,
            expected_chain_id: &ChainId,
            genesis_account: &AccountId,
            time_source: &TimeSource,
            state: &'state State,
            voting_block: &mut Option<VotingBlock>,
            soft_fork: bool,
            skip_block_signatures: bool,
        ) -> WithEvents<Result<(ValidBlock, StateBlock<'state>), Error>> {
            Self::validate_keep_voting_block_inner(
                block,
                topology,
                expected_chain_id,
                genesis_account,
                time_source,
                state,
                voting_block,
                soft_fork,
                None,
                skip_block_signatures,
                ConsensusValidationProfile::Replay,
                false,
                None,
            )
            .unbox_state_block()
        }

        /// Validate a Sumeragi v2 proposal body after the exact-body store has
        /// authenticated its immutable origin-view block signature.
        ///
        /// A certified later leader may re-propose an unchanged locked body,
        /// so its embedded block signature need not belong to the current
        /// proposal leader. This path skips only that already-checked block
        /// signature set. It also permits a genuinely empty heartbeat body,
        /// which v2 uses when bounded lane assembly has no available work.
        /// Legacy in-block previous-roster evidence may be absent because the
        /// authenticated height context and its parent CommitQC are the v2
        /// reconfiguration proof; malformed evidence is still rejected when
        /// a body carries it.
        /// Non-genesis transaction signatures, stateless checks, state-dependent
        /// invariants, and deterministic execution all remain mandatory. Genesis
        /// retains its single authority block signature over the ordered intents.
        #[allow(clippy::too_many_arguments)]
        pub(crate) fn validate_sumeragi_v2_candidate_keep_voting_block<'state>(
            block: SignedBlock,
            topology: &Topology,
            expected_chain_id: &ChainId,
            genesis_account: &AccountId,
            time_source: &TimeSource,
            block_cadence: Duration,
            validation_context: SumeragiV2ValidationContext,
            state: &'state State,
            voting_block: &mut Option<VotingBlock>,
        ) -> WithEvents<Result<(ValidBlock, StateBlock<'state>), Error>> {
            Self::validate_keep_voting_block_inner(
                block,
                topology,
                expected_chain_id,
                genesis_account,
                time_source,
                state,
                voting_block,
                false,
                None,
                true,
                ConsensusValidationProfile::SumeragiV2 {
                    block_cadence,
                    context: validation_context,
                },
                true,
                None,
            )
            .unbox_state_block()
        }

        /// Execute a previously validated commit candidate while preserving current-tip checks.
        ///
        /// Callers must only use this after independently verifying that local validation roots
        /// and commit-certificate roots agree for the same block. The path still checks
        /// non-genesis transaction signatures, state-dependent block invariants,
        /// transaction limits, duplicate detection, and execution-context alignment.
        /// It skips only the block signature set authenticated by the commit certificate.
        #[cfg(test)]
        #[allow(clippy::too_many_arguments)]
        pub(crate) fn validate_prevalidated_commit_keep_voting_block_with_events_and_timing<
            'state,
            F: FnMut(PipelineEventBox),
        >(
            block: SignedBlock,
            topology: &Topology,
            expected_chain_id: &ChainId,
            genesis_account: &AccountId,
            time_source: &TimeSource,
            state: &'state State,
            voting_block: &mut Option<VotingBlock>,
            timings: &mut ValidationTimings,
            mut send_events: F,
        ) -> WithEvents<Result<(ValidBlock, StateBlock<'state>), Error>> {
            Self::validate_keep_voting_block_inner(
                block,
                topology,
                expected_chain_id,
                genesis_account,
                time_source,
                state,
                voting_block,
                false,
                Some(timings),
                true,
                ConsensusValidationProfile::LegacyLive,
                false,
                Some(&mut send_events),
            )
            .unbox_state_block()
        }

        fn validate_sccp_commitment_root(block: &SignedBlock) -> Result<(), BlockValidationError> {
            crate::bridge::validate_sccp_commitment_root_for_signed_block(block).map_err(|error| {
                match error {
                    crate::bridge::SccpCommittedBlockValidationError::MissingTransactionResults {
                        actual,
                    } => BlockValidationError::SccpCommitmentRootMismatch {
                        expected: None,
                        actual: Some(actual),
                    },
                    crate::bridge::SccpCommittedBlockValidationError::TransactionResultCountMismatch {
                        external_entrypoints,
                        results,
                    } => BlockValidationError::SccpTransactionResultCountMismatch {
                        external_entrypoints,
                        results,
                    },
                    crate::bridge::SccpCommittedBlockValidationError::InvalidRecordInstruction(
                        error,
                    ) => BlockValidationError::SccpInvalidOutboundRecord {
                        tx_index: error.tx_index(),
                        instruction_index: error.instruction_index(),
                        reason: error.reason(),
                    },
                    crate::bridge::SccpCommittedBlockValidationError::DuplicateOutboundMessage(
                        key,
                    ) => BlockValidationError::SccpDuplicateOutboundMessage {
                        source_profile: key.lane.source,
                        target_profile: key.lane.target,
                        message_id: key.message_id,
                    },
                    crate::bridge::SccpCommittedBlockValidationError::TooManyOutboundMessages {
                        actual,
                        max,
                    } => BlockValidationError::SccpTooManyOutboundMessages { actual, max },
                    crate::bridge::SccpCommittedBlockValidationError::CommitmentRootMismatch {
                        expected,
                        actual,
                    } => BlockValidationError::SccpCommitmentRootMismatch { expected, actual },
                }
            })
        }

        #[cfg(test)]
        pub(crate) fn sccp_commitment_root_after_execution(
            mut block: SignedBlock,
            state_block: &mut StateBlock<'_>,
        ) -> Result<Option<[u8; 32]>, BlockValidationError> {
            assert!(
                block.header().is_genesis() || signed_block_entrypoints_are_canonical(&block),
                "SCCP root probe block payload is not in canonical transaction entrypoint order"
            );
            Self::validate_staged_merge_reference(&block, state_block)?;
            let exec_witness_guard = (!state_block.replay_compatibility)
                .then(crate::sumeragi::witness::exec_witness_guard);
            Self::validate_and_record_transactions_with_prepared(
                &mut block,
                state_block,
                None,
                false,
                None,
                SccpRootValidation::Defer,
                true,
            )?;
            let _ = crate::sumeragi::witness::drain_exec_witness();
            drop(exec_witness_guard);
            let messages = crate::bridge::collect_sccp_messages_from_signed_block(&block);
            let root = crate::bridge::sccp_commitment_root_from_messages(&messages);
            block.set_sccp_commitment_root(root);
            Self::validate_sccp_commitment_root(&block)?;
            Ok(root)
        }

        fn state_block_for_execution<'state>(
            block: &SignedBlock,
            state: &'state State,
            soft_fork: bool,
        ) -> Result<Box<StateBlock<'state>>, BlockValidationError> {
            let merge_reference = block
                .execution_context()
                .and_then(|bundle| bundle.merge_entry.as_ref());
            if let Some(reference) = merge_reference {
                if soft_fork {
                    return Err(Self::execution_context_error(
                        "soft-fork replacement cannot safely apply a certified merge entry",
                    ));
                }
                return state
                    .block_with_certified_merge_reference(block.header(), reference)
                    .map(Box::new)
                    .map_err(|error| match error {
                        crate::state::MergeLedgerCommitError::MissingCertifiedMergeSidecar {
                            entry_hash,
                        } => BlockValidationError::MissingCertifiedMergeSidecar { entry_hash },
                        other => Self::execution_context_error(format!(
                            "certified merge entry could not be staged: {other}"
                        )),
                    });
            }
            Ok(Box::new(if soft_fork {
                state.block_and_revert(block.header())
            } else {
                state.block(block.header())
            }))
        }

        fn validate_staged_merge_reference(
            block: &SignedBlock,
            state_block: &StateBlock<'_>,
        ) -> Result<(), BlockValidationError> {
            let reference = block
                .execution_context()
                .and_then(|bundle| bundle.merge_entry.as_ref());
            let staged = state_block.staged_merge_entry();
            let entry = match (reference, staged) {
                (None, None) => return Ok(()),
                (Some(reference), Some(entry)) if reference.matches_entry(entry) => entry,
                (Some(_), None) => {
                    return Err(Self::execution_context_error(
                        "certified merge reference was not staged on the execution overlay",
                    ));
                }
                (None, Some(_)) => {
                    return Err(Self::execution_context_error(
                        "execution overlay contains an unreferenced certified merge entry",
                    ));
                }
                (Some(_), Some(_)) => {
                    return Err(Self::execution_context_error(
                        "staged certified merge entry differs from the block reference",
                    ));
                }
            };
            let Some(batch) = entry.execution_batch.as_ref() else {
                return Ok(());
            };
            let merge_entrypoints = batch
                .lanes
                .iter()
                .flat_map(|execution| execution.entrypoint_hashes.iter().copied())
                .collect::<BTreeSet<_>>();
            if block
                .external_entrypoints_cloned()
                .map(|entrypoint| Hash::from(entrypoint.hash()))
                .any(|hash| merge_entrypoints.contains(&hash))
            {
                return Err(Self::execution_context_error(
                    "ordinary block entrypoint duplicates a certified merge-batch entrypoint",
                ));
            }
            Ok(())
        }

        fn validate_staged_merge_execution_authorization(
            block: &SignedBlock,
            state_block: &StateBlock<'_>,
        ) -> Result<(), BlockValidationError> {
            if state_block
                .staged_merge_entry()
                .is_some_and(|entry| entry.execution_batch.is_some())
            {
                let context = block.execution_context().ok_or_else(|| {
                    Self::execution_context_error(
                        "certified merge execution carrier lacks execution context",
                    )
                })?;
                let axt_snapshot_matches = block
                    .axt_policy_snapshot()
                    .is_none_or(|snapshot| snapshot == &state_block.axt_policy_snapshot());
                let native_participant_frontiers =
                    State::native_amx_participant_frontier_markers(block).map_err(|error| {
                        Self::execution_context_error(format!(
                            "certified merge execution carrier has invalid Native participant controls: {error}"
                        ))
                    })?;
                Self::validate_autonomous_merge_carrier_content(AutonomousMergeCarrierContent {
                    ordinary_entrypoints: block.external_entrypoint_count(),
                    external_contexts: context.external.len(),
                    autonomous_lane_payloads: context.autonomous_lane_payloads.len(),
                    lane_payload_ownerships: context.lane_payload_ownerships.len(),
                    has_da: block.da_commitments().is_some()
                        || block.da_proof_policies().is_some()
                        || block.da_pin_intents().is_some(),
                    has_npos: block.npos_consensus_effects().is_some(),
                    has_axt_envelopes: block
                        .axt_envelopes()
                        .is_some_and(|envelopes| !envelopes.is_empty()),
                    axt_snapshot_mismatch: !axt_snapshot_matches,
                    has_native_participant_frontiers: !native_participant_frontiers.is_empty(),
                })?;
            }
            state_block
                .validate_staged_merge_execution_authorization()
                .map_err(|error| {
                    Self::execution_context_error(format!(
                        "certified merge execution authorization is invalid after block effects: {error}"
                    ))
                })
        }

        #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
        fn validate_keep_voting_block_inner<'state>(
            mut block: SignedBlock,
            topology: &Topology,
            expected_chain_id: &ChainId,
            genesis_account: &AccountId,
            time_source: &TimeSource,
            state: &'state State,
            voting_block: &mut Option<VotingBlock>,
            soft_fork: bool,
            timings: Option<&mut ValidationTimings>,
            skip_block_signatures: bool,
            validation_profile: ConsensusValidationProfile,
            allow_empty_block: bool,
            mut send_events: Option<&mut dyn FnMut(PipelineEventBox)>,
        ) -> WithEvents<Result<(ValidBlock, Box<StateBlock<'state>>), Error>> {
            let replay_compatibility = validation_profile.replay_compatibility();
            let total_start = Instant::now();
            let stateless_start = Instant::now();
            let to_ms = |duration: Duration| -> u64 {
                u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
            };
            let mut timings = timings;
            let mut emit_rejection = |block: &SignedBlock, error: &BlockValidationError| {
                if let Some(send_events) = send_events.as_deref_mut() {
                    let ev = PipelineEventBox::from(BlockEvent {
                        header: block.header(),
                        status: BlockStatus::Rejected(map_block_err_to_reason(error)),
                    });
                    send_events(ev);
                }
            };
            let record_timings =
                |timings: &mut Option<&mut ValidationTimings>,
                 stateless_elapsed: Duration,
                 execution_start: Option<Instant>| {
                    if let Some(timings) = timings.as_deref_mut() {
                        timings.stateless_ms = to_ms(stateless_elapsed);
                        timings.execution_ms =
                            execution_start.map_or(0, |start| to_ms(start.elapsed()));
                        timings.total_ms = to_ms(total_start.elapsed());
                    }
                };
            let static_state_start = Instant::now();
            let static_data = {
                let view = state.query_view();
                match Self::validate_static_state_dependent(
                    &block,
                    topology,
                    expected_chain_id,
                    genesis_account,
                    &view,
                    soft_fork,
                    time_source,
                    skip_block_signatures,
                    validation_profile.clone(),
                ) {
                    Ok(data) => {
                        if let Some(timings) = timings.as_deref_mut() {
                            timings.stateless_state_dependent_ms =
                                to_ms(static_state_start.elapsed());
                        }
                        data
                    }
                    Err(error) => {
                        let stateless_elapsed = stateless_start.elapsed();
                        if let Some(timings) = timings.as_deref_mut() {
                            timings.stateless_state_dependent_ms =
                                to_ms(static_state_start.elapsed());
                        }
                        record_timings(&mut timings, stateless_elapsed, None);
                        emit_rejection(&block, &error);
                        return WithEvents::new(Err((Box::new(block), Box::new(error))));
                    }
                }
            };
            let prepared_txs = Self::prepare_external_transactions(&block);
            let committed_heights = {
                let transactions_view = state.transactions.view();
                Self::committed_heights_for_prepared_transactions(&prepared_txs, &transactions_view)
            };
            let cache_cap = static_data.pipeline_cfg.stateless_cache_cap;
            let cache_enabled = cache_cap > 0 && !block.header().is_genesis();
            let max_clock_drift_ms = static_data.max_clock_drift.as_millis();
            let cache_context = if cache_enabled {
                Some(StatelessValidationContext::new(
                    expected_chain_id.clone(),
                    u64::try_from(max_clock_drift_ms).unwrap_or(u64::MAX),
                    static_data.tx_params,
                    static_data.crypto_cfg.allowed_signing.clone(),
                ))
            } else {
                None
            };
            #[cfg(feature = "telemetry")]
            let metrics = Some(&state.telemetry);
            #[cfg(not(feature = "telemetry"))]
            let metrics = ();
            let static_snapshot_start = Instant::now();
            if let Err(error) = Self::validate_static_with_snapshot(
                &block,
                expected_chain_id,
                genesis_account,
                &static_data,
                &committed_heights,
                &prepared_txs,
                metrics,
            ) {
                let stateless_elapsed = stateless_start.elapsed();
                if let Some(timings) = timings.as_deref_mut() {
                    timings.stateless_snapshot_ms = to_ms(static_snapshot_start.elapsed());
                }
                record_timings(&mut timings, stateless_elapsed, None);
                emit_rejection(&block, &error);
                return WithEvents::new(Err((Box::new(block), Box::new(error))));
            }
            if let Err(error) = Self::validate_npos_effects_with_state(
                &block,
                state,
                validation_profile.authoritative_consensus_mode(),
                validation_profile
                    .v2_context()
                    .and_then(SumeragiV2ValidationContext::authenticated_height_context),
            ) {
                let stateless_elapsed = stateless_start.elapsed();
                record_timings(&mut timings, stateless_elapsed, None);
                emit_rejection(&block, &error);
                return WithEvents::new(Err((Box::new(block), Box::new(error))));
            }
            if let Some(context) = cache_context {
                let mut cache = state.stateless_validation_cache().lock();
                cache.set_cap(cache_cap);
                cache.ensure_context(context);
                for (tx, prepared) in Self::collect_external_signed_transactions(&block)
                    .into_iter()
                    .zip(prepared_txs.iter())
                {
                    let expires_at_ms = tx
                        .time_to_live()
                        .and_then(|ttl| tx.creation_time().checked_add(ttl))
                        .map(|expires_at| expires_at.as_millis());
                    let not_before_ms = tx
                        .creation_time()
                        .as_millis()
                        .saturating_sub(max_clock_drift_ms);
                    cache.insert_ok(prepared.metadata.signed_hash, expires_at_ms, not_before_ms);
                }
            }
            if let Some(timings) = timings.as_deref_mut() {
                timings.stateless_snapshot_ms = to_ms(static_snapshot_start.elapsed());
            }
            let stateless_elapsed = stateless_start.elapsed();
            let execution_start = Instant::now();
            // Release block writer before creating new one
            let _ = voting_block.take();
            let da_indexes_start = Instant::now();
            if let Err(error) = state.ensure_da_indexes_hydrated() {
                if let Some(timings) = timings.as_deref_mut() {
                    timings.execution_da_indexes_ms = to_ms(da_indexes_start.elapsed());
                }
                record_timings(&mut timings, stateless_elapsed, Some(execution_start));
                let error = BlockValidationError::from(error);
                emit_rejection(&block, &error);
                return WithEvents::new(Err((Box::new(block), Box::new(error))));
            }
            if let Some(timings) = timings.as_deref_mut() {
                timings.execution_da_indexes_ms = to_ms(da_indexes_start.elapsed());
            }
            let state_block_start = Instant::now();
            let mut state_block = match Self::state_block_for_execution(&block, state, soft_fork) {
                Ok(state_block) => state_block,
                Err(error) => {
                    record_timings(&mut timings, stateless_elapsed, Some(execution_start));
                    if !matches!(
                        error,
                        BlockValidationError::MissingCertifiedMergeSidecar { .. }
                    ) {
                        emit_rejection(&block, &error);
                    }
                    return WithEvents::new(Err((Box::new(block), Box::new(error))));
                }
            };
            state_block.replay_compatibility = replay_compatibility;
            if let Some(timings) = timings.as_deref_mut() {
                timings.execution_state_block_ms = to_ms(state_block_start.elapsed());
            }
            if let Err(error) = Self::validate_staged_merge_reference(&block, &state_block) {
                drop(state_block);
                record_timings(&mut timings, stateless_elapsed, Some(execution_start));
                emit_rejection(&block, &error);
                return WithEvents::new(Err((Box::new(block), Box::new(error))));
            }
            let exec_witness_guard =
                (!replay_compatibility).then(crate::sumeragi::witness::exec_witness_guard);
            let tx_start = Instant::now();
            let advertised_committed_fragments = block.committed_fragment_count();
            let persist_pipeline_recovery_sidecar =
                validation_profile.persist_pipeline_recovery_sidecar();
            if let Err(error) = Self::validate_and_record_transactions_with_prepared(
                &mut block,
                &mut state_block,
                timings.as_deref_mut(),
                true,
                Some(&prepared_txs),
                SccpRootValidation::Enforce,
                persist_pipeline_recovery_sidecar,
            ) {
                drop(state_block);
                record_timings(&mut timings, stateless_elapsed, Some(execution_start));
                emit_rejection(&block, &error);
                return WithEvents::new(Err((Box::new(block), Box::new(error))));
            }
            if let Err(error) = Self::finalize_committed_fragment_count(
                &mut block,
                &state_block,
                advertised_committed_fragments,
            ) {
                drop(state_block);
                record_timings(&mut timings, stateless_elapsed, Some(execution_start));
                emit_rejection(&block, &error);
                return WithEvents::new(Err((Box::new(block), Box::new(error))));
            }
            if let Some(timings) = timings.as_deref_mut() {
                timings.execution_tx_ms = to_ms(tx_start.elapsed());
            }
            let axt_start = Instant::now();
            if let Err(error) = validate_axt_envelopes(&block, &state_block) {
                drop(state_block);
                if let Some(timings) = timings.as_deref_mut() {
                    timings.execution_axt_ms = to_ms(axt_start.elapsed());
                }
                record_timings(&mut timings, stateless_elapsed, Some(execution_start));
                emit_rejection(&block, &error);
                return WithEvents::new(Err((Box::new(block), Box::new(error))));
            }
            if let Some(timings) = timings.as_deref_mut() {
                timings.execution_axt_ms = to_ms(axt_start.elapsed());
            }
            let da_cursor_start = Instant::now();
            if let Err(error) = state_block.validate_da_shard_cursors(&block) {
                drop(state_block);
                if let Some(timings) = timings.as_deref_mut() {
                    timings.execution_da_cursor_ms = to_ms(da_cursor_start.elapsed());
                }
                record_timings(&mut timings, stateless_elapsed, Some(execution_start));
                emit_rejection(&block, &error);
                return WithEvents::new(Err((Box::new(block), Box::new(error))));
            }
            if let Some(timings) = timings.as_deref_mut() {
                timings.execution_da_cursor_ms = to_ms(da_cursor_start.elapsed());
            }
            if let Err(error) = Self::validate_sccp_commitment_root(&block) {
                drop(state_block);
                record_timings(&mut timings, stateless_elapsed, Some(execution_start));
                emit_rejection(&block, &error);
                return WithEvents::new(Err((Box::new(block), Box::new(error))));
            }
            if let Err(error) =
                Self::validate_staged_merge_execution_authorization(&block, &state_block)
            {
                drop(state_block);
                record_timings(&mut timings, stateless_elapsed, Some(execution_start));
                emit_rejection(&block, &error);
                return WithEvents::new(Err((Box::new(block), Box::new(error))));
            }
            if !replay_compatibility {
                state_block.capture_exec_witness();
            }
            drop(exec_witness_guard);
            if block.is_empty() && !allow_empty_block {
                let error = BlockValidationError::EmptyBlock;
                drop(state_block);
                record_timings(&mut timings, stateless_elapsed, Some(execution_start));
                emit_rejection(&block, &error);
                return WithEvents::new(Err((Box::new(block), Box::new(error))));
            }
            let genesis_clean_start = Instant::now();
            if let Err(error) =
                Self::ensure_genesis_transactions_clean(&block, genesis_account, expected_chain_id)
            {
                drop(state_block);
                if let Some(timings) = timings.as_deref_mut() {
                    timings.execution_genesis_clean_ms = to_ms(genesis_clean_start.elapsed());
                }
                record_timings(&mut timings, stateless_elapsed, Some(execution_start));
                emit_rejection(&block, &error);
                return WithEvents::new(Err((Box::new(block), Box::new(error))));
            }
            if let Some(timings) = timings.as_deref_mut() {
                timings.execution_genesis_clean_ms = to_ms(genesis_clean_start.elapsed());
            }
            record_timings(&mut timings, stateless_elapsed, Some(execution_start));
            WithEvents::new(Ok((
                ValidBlock::new_signatures_verified(block),
                state_block,
            )))
        }

        /// Like [`Self::validate_keep_voting_block`], but emits a rejection block event on failure.
        #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
        pub fn validate_keep_voting_block_with_events<'state, F: FnMut(PipelineEventBox)>(
            block: SignedBlock,
            topology: &Topology,
            expected_chain_id: &ChainId,
            genesis_account: &AccountId,
            time_source: &TimeSource,
            state: &'state State,
            voting_block: &mut Option<VotingBlock>,
            soft_fork: bool,
            mut send_events: F,
        ) -> WithEvents<Result<(ValidBlock, StateBlock<'state>), Error>> {
            Self::validate_keep_voting_block_inner(
                block,
                topology,
                expected_chain_id,
                genesis_account,
                time_source,
                state,
                voting_block,
                soft_fork,
                None,
                false,
                ConsensusValidationProfile::LegacyLive,
                false,
                Some(&mut send_events),
            )
            .unbox_state_block()
        }

        /// Like [`Self::validate_keep_voting_block_with_events`], but records timing breakdowns.
        #[cfg(test)]
        #[allow(clippy::too_many_arguments)]
        pub(crate) fn validate_keep_voting_block_with_events_and_timing<
            'state,
            F: FnMut(PipelineEventBox),
        >(
            block: SignedBlock,
            topology: &Topology,
            expected_chain_id: &ChainId,
            genesis_account: &AccountId,
            time_source: &TimeSource,
            state: &'state State,
            voting_block: &mut Option<VotingBlock>,
            soft_fork: bool,
            timings: &mut ValidationTimings,
            mut send_events: F,
        ) -> WithEvents<Result<(ValidBlock, StateBlock<'state>), Error>> {
            Self::validate_keep_voting_block_inner(
                block,
                topology,
                expected_chain_id,
                genesis_account,
                time_source,
                state,
                voting_block,
                soft_fork,
                Some(timings),
                false,
                ConsensusValidationProfile::LegacyLive,
                false,
                Some(&mut send_events),
            )
            .unbox_state_block()
        }

        /// All static checks that require a state snapshot.
        fn canonical_v2_block_time(
            block: &SignedBlock,
            prev_block: &SignedBlock,
            block_cadence: Duration,
        ) -> Result<Duration, BlockValidationError> {
            Self::canonical_v2_block_time_from_parent_time(
                block,
                prev_block.header().creation_time(),
                block_cadence,
            )
        }

        fn canonical_v2_block_time_from_parent_time(
            block: &SignedBlock,
            parent_creation_time: Duration,
            block_cadence: Duration,
        ) -> Result<Duration, BlockValidationError> {
            let mut expected = parent_creation_time
                .checked_add(block_cadence)
                .ok_or(BlockValidationError::V2BlockTimeOverflow)?;
            for transaction in block.external_transactions() {
                let transaction_floor = transaction
                    .creation_time()
                    .checked_add(Duration::from_millis(1))
                    .ok_or(BlockValidationError::V2BlockTimeOverflow)?;
                expected = expected.max(transaction_floor);
            }
            let expected_ms = u64::try_from(expected.as_millis())
                .map_err(|_| BlockValidationError::V2BlockTimeOverflow)?;
            Ok(Duration::from_millis(expected_ms))
        }

        #[allow(
            clippy::too_many_arguments,
            clippy::too_many_lines,
            clippy::explicit_iter_loop,
            clippy::collapsible_else_if
        )]
        fn validate_static_state_dependent(
            block: &SignedBlock,
            topology: &Topology,
            chain_id: &ChainId,
            genesis_account: &AccountId,
            state: &impl StateReadOnly,
            soft_fork: bool,
            time_source: &TimeSource,
            skip_block_signatures: bool,
            validation_profile: ConsensusValidationProfile,
        ) -> Result<StaticValidationData, BlockValidationError> {
            let require_previous_roster_evidence =
                validation_profile.requires_previous_roster_evidence();
            let state_height = state.block_hashes().len();
            let expected_block_height = if soft_fork {
                state_height
            } else {
                state_height
                    .checked_add(1)
                    .expect("INTERNAL BUG: Block height exceeds usize::MAX")
            };
            let actual_height = block
                .header()
                .height()
                .get()
                .try_into()
                .expect("INTERNAL BUG: Block height exceeds usize::MAX");

            if expected_block_height != actual_height {
                let state_latest_hash = state.block_hashes().iter().nth_back(0).copied();
                let state_prev_hash = state.block_hashes().iter().nth_back(1).copied();
                iroha_logger::warn!(
                    expected_height = expected_block_height,
                    actual_height,
                    state_height,
                    block_prev_hash = ?block.header().prev_block_hash(),
                    block_hash = ?block.hash(),
                    state_latest_hash = ?state_latest_hash,
                    state_prev_hash = ?state_prev_hash,
                    "prev block height mismatch during static validation"
                );
                return Err(BlockValidationError::PrevBlockHeightMismatch {
                    expected: expected_block_height,
                    actual: actual_height,
                });
            }

            let params = state.world().parameters();
            let max_clock_drift = params.sumeragi().max_clock_drift();
            let tx_params = params.transaction();

            if validation_profile.enforce_local_wall_clock() {
                let now = time_source.now();
                let block_creation_time = block.header().creation_time();
                if block_creation_time.saturating_sub(now) > max_clock_drift {
                    return Err(BlockValidationError::BlockInTheFuture);
                }
            }

            let expected_prev_block_hash = if soft_fork {
                state.block_hashes().iter().nth_back(1).copied()
            } else {
                state.block_hashes().iter().nth_back(0).copied()
            };
            let actual_prev_block_hash = block.header().prev_block_hash();

            if expected_prev_block_hash != actual_prev_block_hash {
                return Err(BlockValidationError::PrevBlockHashMismatch {
                    expected: expected_prev_block_hash,
                    actual: actual_prev_block_hash,
                });
            }
            Self::validate_previous_roster_evidence(
                block,
                block.header().height().get(),
                actual_prev_block_hash,
                require_previous_roster_evidence,
            )?;
            Self::validate_npos_effects_header(block)?;
            Self::validate_da_sidecar_hashes(block)?;
            Self::validate_da_pin_intent_bundle(block, state)?;
            Self::validate_execution_context_with_state(
                block,
                topology,
                chain_id,
                state,
                validation_profile.clone(),
            )?;

            let block_height = block.header().height().get();
            let nexus = state.nexus();
            let expected_policy_bundle =
                crate::da::active_proof_policy_bundle_at_height(nexus, block_height);
            let expected_policy_hash = HashOf::new(&expected_policy_bundle);
            if block.header().da_proof_policies_hash() != Some(expected_policy_hash) {
                return Err(BlockValidationError::ProofPolicyHashMismatch {
                    expected: expected_policy_hash,
                    actual: block.header().da_proof_policies_hash(),
                });
            }
            if block.da_proof_policies() != Some(&expected_policy_bundle) {
                return Err(BlockValidationError::DaProofPolicyBundleMismatch);
            }

            let computed_digest = compute_confidential_feature_digest(
                state.world(),
                state.zk(),
                state.sccp_registry(),
                block_height,
            );
            let expected_digest = if computed_digest.is_empty() {
                None
            } else {
                Some(computed_digest)
            };
            let actual_digest = block.header().confidential_features();
            ensure_confidential_features_match(expected_digest, actual_digest)?;

            if block.header().is_genesis() {
                if block.has_results() {
                    check_genesis_block(block, genesis_account, chain_id)?;
                }
            } else {
                let prev_block = if soft_fork {
                    state.prev_block()
                } else {
                    state.latest_block()
                };

                if let Some(prev_block) = prev_block {
                    if validation_profile.snapshot_bootstrap().is_some() {
                        return Err(BlockValidationError::SnapshotBootstrapParentInvalid(
                            "snapshot bootstrap parent unexpectedly has a locally available full body"
                                .to_owned(),
                        ));
                    }
                    let prev_block_time = prev_block.header().creation_time();

                    if let Some(block_cadence) = validation_profile.v2_block_cadence() {
                        let expected =
                            Self::canonical_v2_block_time(block, &prev_block, block_cadence)?;
                        let actual = block.header().creation_time();
                        if actual != expected {
                            return Err(BlockValidationError::NonCanonicalV2BlockTime {
                                expected_ms: u64::try_from(expected.as_millis())
                                    .map_err(|_| BlockValidationError::V2BlockTimeOverflow)?,
                                actual_ms: u64::try_from(actual.as_millis())
                                    .map_err(|_| BlockValidationError::V2BlockTimeOverflow)?,
                            });
                        }
                    }

                    if block.header().creation_time() <= prev_block_time {
                        return Err(BlockValidationError::BlockInThePast);
                    }
                } else if let Some(anchor) = validation_profile.snapshot_bootstrap() {
                    let cadence = validation_profile
                        .v2_block_cadence()
                        .expect("snapshot bootstrap exists only in a v2 validation profile");
                    if anchor.snapshot_height.checked_add(1) != Some(block.header().height().get())
                        || state_height
                            != usize::try_from(anchor.snapshot_height).unwrap_or(usize::MAX)
                        || actual_prev_block_hash != Some(anchor.snapshot_block_hash)
                    {
                        return Err(BlockValidationError::SnapshotBootstrapParentInvalid(
                            "snapshot anchor height, state height, or parent hash differs from the active block"
                                .to_owned(),
                        ));
                    }
                    let parent_time = Duration::from_millis(anchor.snapshot_block_creation_time_ms);
                    let expected = Self::canonical_v2_block_time_from_parent_time(
                        block,
                        parent_time,
                        cadence,
                    )?;
                    let actual = block.header().creation_time();
                    if actual != expected {
                        return Err(BlockValidationError::NonCanonicalV2BlockTime {
                            expected_ms: u64::try_from(expected.as_millis())
                                .map_err(|_| BlockValidationError::V2BlockTimeOverflow)?,
                            actual_ms: u64::try_from(actual.as_millis())
                                .map_err(|_| BlockValidationError::V2BlockTimeOverflow)?,
                        });
                    }
                    if actual <= parent_time {
                        return Err(BlockValidationError::BlockInThePast);
                    }
                } else {
                    return Err(BlockValidationError::PrevBlockHashMismatch {
                        expected: expected_prev_block_hash,
                        actual: actual_prev_block_hash,
                    });
                }

                if !skip_block_signatures {
                    Self::verify_leader_signature(block, topology)?;
                    // Enforce BLS-normal for validator signatures (Set A + Set B).
                    Self::verify_validator_signatures(block, topology)?;
                    Self::verify_no_undefined_signatures(block, topology)?;
                    Self::verify_unique_signers(block)?;
                    Self::enforce_consensus_key_lifecycle(block, topology, state)?;
                }
            }

            let crypto_cfg = state.crypto();
            let pipeline_cfg = state.pipeline().clone();
            let pipeline_parallelism = crate::state::PipelineParallelism::new(&pipeline_cfg);
            let aggregate_lane = nexus.routing_policy.default_lane;

            Ok(StaticValidationData {
                expected_block_height,
                max_clock_drift,
                tx_params,
                crypto_cfg,
                pipeline_cfg,
                pipeline_parallelism,
                aggregate_lane,
            })
        }

        fn npos_effects_error(message: impl Into<String>) -> BlockValidationError {
            BlockValidationError::NposEffectsInvalid(message.into())
        }

        fn validate_da_sidecar_hashes(block: &SignedBlock) -> Result<(), BlockValidationError> {
            let expected_policies = block.da_proof_policies().map(HashOf::new);
            let actual_policies = block.header().da_proof_policies_hash();
            if expected_policies.is_none() || actual_policies != expected_policies {
                return Err(BlockValidationError::DaProofPolicySidecarHashMismatch {
                    expected: expected_policies,
                    actual: actual_policies,
                });
            }

            if block
                .da_commitments()
                .is_some_and(DaCommitmentBundle::is_empty)
            {
                return Err(BlockValidationError::NonCanonicalEmptyDaCommitmentBundle);
            }
            let expected_commitments = block
                .da_commitments()
                .and_then(DaCommitmentBundle::merkle_commitment);
            let actual_commitments = block.header().da_commitments_hash();
            if actual_commitments != expected_commitments {
                return Err(BlockValidationError::DaCommitmentHashMismatch {
                    expected: expected_commitments,
                    actual: actual_commitments,
                });
            }

            if block
                .da_pin_intents()
                .is_some_and(DaPinIntentBundle::is_empty)
            {
                return Err(BlockValidationError::NonCanonicalEmptyDaPinIntentBundle);
            }
            let expected_pin_intents = block
                .da_pin_intents()
                .and_then(DaPinIntentBundle::merkle_commitment);
            let actual_pin_intents = block.header().da_pin_intents_hash();
            if actual_pin_intents != expected_pin_intents {
                return Err(BlockValidationError::DaPinIntentHashMismatch {
                    expected: expected_pin_intents,
                    actual: actual_pin_intents,
                });
            }

            Ok(())
        }

        fn validate_da_pin_intent_bundle(
            block: &SignedBlock,
            state: &impl StateReadOnly,
        ) -> Result<(), BlockValidationError> {
            let Some(bundle) = block.da_pin_intents() else {
                return Ok(());
            };

            let world = state.world();
            crate::da::validate_pin_intent_bundle_against_nexus_at_height(
                bundle,
                state.nexus(),
                block.header().height().get(),
                |account| world.accounts().get(account).is_some(),
            )?;
            for intent in &bundle.intents {
                if world
                    .da_pin_intents_by_lane_epoch()
                    .get(&(intent.lane_id, intent.epoch, intent.sequence))
                    .is_some()
                {
                    return Err(BlockValidationError::DaPinIntentBundle(
                        DaPinIntentValidationError::DuplicateIntent {
                            lane: intent.lane_id,
                            epoch: intent.epoch,
                            sequence: intent.sequence,
                        },
                    ));
                }
                if world
                    .da_pin_intents_by_manifest()
                    .get(&intent.manifest_hash)
                    .is_some()
                {
                    return Err(BlockValidationError::DaPinIntentBundle(
                        DaPinIntentValidationError::DuplicateManifest {
                            lane: intent.lane_id,
                            epoch: intent.epoch,
                            sequence: intent.sequence,
                        },
                    ));
                }
                if world
                    .da_pin_intents_by_ticket()
                    .get(&intent.storage_ticket)
                    .is_some()
                {
                    return Err(BlockValidationError::DaPinIntentBundle(
                        DaPinIntentValidationError::DuplicateStorageTicket {
                            lane: intent.lane_id,
                            epoch: intent.epoch,
                            sequence: intent.sequence,
                        },
                    ));
                }
            }

            Ok(())
        }

        fn validate_npos_effects_header(block: &SignedBlock) -> Result<(), BlockValidationError> {
            match (
                block.header().npos_effects_hash(),
                block.npos_consensus_effects(),
            ) {
                (None, None) => Ok(()),
                (Some(_), None) => Err(Self::npos_effects_error(
                    "header references NPoS effects but payload is missing",
                )),
                (None, Some(_)) => Err(Self::npos_effects_error(
                    "payload includes NPoS effects but header hash is absent",
                )),
                (Some(expected), Some(effects)) => {
                    let actual = HashOf::new(effects);
                    if actual != expected {
                        return Err(Self::npos_effects_error("NPoS effects hash mismatch"));
                    }
                    Ok(())
                }
            }
        }

        fn vrf_epoch_record_extends_existing(
            existing: &VrfEpochRecord,
            proposed: &VrfEpochRecord,
        ) -> bool {
            if existing == proposed {
                return true;
            }

            existing.epoch == proposed.epoch
                && existing.seed == proposed.seed
                && existing.epoch_length == proposed.epoch_length
                && existing.commit_deadline_offset == proposed.commit_deadline_offset
                && existing.reveal_deadline_offset == proposed.reveal_deadline_offset
                && existing.roster_len == proposed.roster_len
                && (!existing.finalized || proposed.finalized)
                && proposed.updated_at_height >= existing.updated_at_height
                && (!existing.penalties_applied || proposed.penalties_applied)
                && existing
                    .penalties_applied_at_height
                    .is_none_or(|height| proposed.penalties_applied_at_height == Some(height))
                && Self::vrf_participants_extend_existing(
                    &existing.participants,
                    &proposed.participants,
                )
                && Self::vrf_late_reveals_extend_existing(existing, proposed)
                && existing
                    .committed_no_reveal
                    .iter()
                    .all(|signer| proposed.committed_no_reveal.contains(signer))
                && existing
                    .no_participation
                    .iter()
                    .all(|signer| proposed.no_participation.contains(signer))
                && existing
                    .validator_election
                    .as_ref()
                    .is_none_or(|election| proposed.validator_election.as_ref() == Some(election))
        }

        fn vrf_participants_extend_existing(
            existing: &[VrfParticipantRecord],
            proposed: &[VrfParticipantRecord],
        ) -> bool {
            let proposed_by_signer: BTreeMap<_, _> = proposed
                .iter()
                .map(|participant| (participant.signer, participant))
                .collect();
            proposed_by_signer.len() == proposed.len()
                && existing.iter().all(|old| {
                    proposed_by_signer.get(&old.signer).is_some_and(|new| {
                        old.commitment
                            .is_none_or(|commitment| new.commitment == Some(commitment))
                            && old.reveal.is_none_or(|reveal| new.reveal == Some(reveal))
                            && old
                                .commit_proof
                                .as_ref()
                                .is_none_or(|proof| new.commit_proof.as_ref() == Some(proof))
                            && old
                                .reveal_proof
                                .as_ref()
                                .is_none_or(|proof| new.reveal_proof.as_ref() == Some(proof))
                            && new.last_updated_height >= old.last_updated_height
                    })
                })
        }

        fn vrf_late_reveals_extend_existing(
            existing: &VrfEpochRecord,
            proposed: &VrfEpochRecord,
        ) -> bool {
            let proposed_by_signer: BTreeMap<_, _> = proposed
                .late_reveals
                .iter()
                .map(|reveal| (reveal.signer, reveal))
                .collect();
            proposed_by_signer.len() == proposed.late_reveals.len()
                && existing
                    .late_reveals
                    .iter()
                    .all(|reveal| proposed_by_signer.get(&reveal.signer) == Some(&reveal))
        }

        fn validate_npos_effects_with_state(
            block: &SignedBlock,
            state: &State,
            authoritative_mode: Option<iroha_data_model::block::consensus_v2::ConsensusMode>,
            authenticated_height_context: Option<
                &iroha_data_model::block::consensus_v2::HeightContext,
            >,
        ) -> Result<(), BlockValidationError> {
            Self::validate_npos_effects_header(block)?;

            let block_height = block.header().height().get();
            let actual_effects = block.npos_consensus_effects();
            if block.header().is_genesis() {
                return if actual_effects.is_none() {
                    Ok(())
                } else {
                    Err(Self::npos_effects_error(
                        "genesis must not carry NPoS effects without committed pre-block state",
                    ))
                };
            }
            if authoritative_mode
                == Some(iroha_data_model::block::consensus_v2::ConsensusMode::Permissioned)
            {
                return if actual_effects.is_none() {
                    Ok(())
                } else {
                    Err(Self::npos_effects_error(
                        "permissioned consensus blocks must not carry NPoS effects",
                    ))
                };
            }
            if authoritative_mode
                == Some(iroha_data_model::block::consensus_v2::ConsensusMode::Npos)
            {
                let context = authenticated_height_context.ok_or_else(|| {
                    Self::npos_effects_error(
                        "NPoS candidate validation requires its authenticated height context",
                    )
                })?;
                if context.mode != iroha_data_model::block::consensus_v2::ConsensusMode::Npos
                    || context.height != block_height
                {
                    return Err(Self::npos_effects_error(
                        "NPoS candidate differs from its authenticated height context",
                    ));
                }
                crate::sumeragi::v2_npos::validate_candidate_records(
                    context,
                    state,
                    actual_effects,
                )
                .map_err(|error| {
                    Self::npos_effects_error(format!(
                        "invalid authenticated NPoS VRF effects: {error}"
                    ))
                })?;
            }
            let admission_keys = if let Some(effects) = actual_effects {
                crate::sumeragi::evidence::validate_v2_evidence_admissions(
                    state,
                    block_height,
                    &effects.v2_evidence_admissions,
                )
                .map_err(|err| {
                    Self::npos_effects_error(format!(
                        "invalid Sumeragi v2 evidence admissions: {err}"
                    ))
                })?
            } else {
                Vec::new()
            };
            if let Some(effects) = actual_effects {
                let mut sorted_actions = effects.penalty_actions.clone();
                sorted_actions.sort();
                sorted_actions.dedup();
                if sorted_actions != effects.penalty_actions {
                    return Err(Self::npos_effects_error(
                        "NPoS penalty actions are not canonical",
                    ));
                }
                crate::sumeragi::evidence::validate_v2_admission_penalty_separation(
                    &admission_keys,
                    &effects.penalty_actions,
                )
                .map_err(|err| Self::npos_effects_error(err.to_string()))?;

                let mut seen_epochs = BTreeSet::new();
                for record in &effects.vrf_epoch_seals {
                    if !seen_epochs.insert(record.epoch) {
                        return Err(Self::npos_effects_error(
                            "duplicate VRF epoch seal in NPoS effects",
                        ));
                    }
                    if record.penalties_applied_at_height.is_some() && !record.penalties_applied {
                        return Err(Self::npos_effects_error(
                            "VRF epoch seal has applied height without applied marker",
                        ));
                    }
                    if !record.finalized
                        && (!record.committed_no_reveal.is_empty()
                            || !record.no_participation.is_empty())
                    {
                        return Err(Self::npos_effects_error(
                            "unfinalized VRF epoch seal includes penalty offenders",
                        ));
                    }

                    let mut offenders = record
                        .committed_no_reveal
                        .iter()
                        .chain(record.no_participation.iter())
                        .copied()
                        .collect::<Vec<_>>();
                    offenders.sort();
                    offenders.dedup();
                    if offenders.len()
                        != record.committed_no_reveal.len() + record.no_participation.len()
                    {
                        return Err(Self::npos_effects_error(
                            "VRF epoch seal contains duplicate offender indices",
                        ));
                    }
                    if offenders.iter().any(|signer| *signer >= record.roster_len) {
                        return Err(Self::npos_effects_error(
                            "VRF epoch seal contains offender outside roster",
                        ));
                    }

                    let world = state.world_view();
                    if let Some(existing) = world.vrf_epochs().get(&record.epoch)
                        && !Self::vrf_epoch_record_extends_existing(&existing, record)
                    {
                        return Err(Self::npos_effects_error(
                            "VRF epoch seal conflicts with pre-block state",
                        ));
                    }
                }
            }

            let applier = crate::sumeragi::penalties::PenaltyApplier::from_parts(
                state,
                #[cfg(feature = "telemetry")]
                Some(state.metrics()),
                #[cfg(not(feature = "telemetry"))]
                None,
            );
            let expected_actions =
                applier
                    .derive_npos_penalty_actions(block_height)
                    .map_err(|err| {
                        Self::npos_effects_error(format!("failed to derive NPoS effects: {err}"))
                    })?;
            let actual_actions = actual_effects
                .map(|effects| effects.penalty_actions.as_slice())
                .unwrap_or(&[]);
            if expected_actions.as_slice() != actual_actions {
                return Err(Self::npos_effects_error(
                    "NPoS penalty actions do not match pre-block state",
                ));
            }

            Ok(())
        }

        fn validate_previous_roster_evidence(
            block: &SignedBlock,
            block_height: u64,
            prev_block_hash: Option<HashOf<BlockHeader>>,
            require_after_height_two: bool,
        ) -> Result<(), BlockValidationError> {
            let embedded = block.previous_roster_evidence();
            let header_hash = block.header().prev_roster_evidence_hash();

            match (header_hash, embedded) {
                (None, None) => {}
                (Some(_), None) => {
                    return Err(BlockValidationError::PreviousRosterEvidenceInvalid(
                        "header references previous-roster evidence but payload is missing"
                            .to_owned(),
                    ));
                }
                (None, Some(_)) => {
                    return Err(BlockValidationError::PreviousRosterEvidenceInvalid(
                        "payload includes previous-roster evidence but header hash is absent"
                            .to_owned(),
                    ));
                }
                (Some(hash), Some(evidence)) => {
                    if HashOf::new(evidence) != hash {
                        return Err(BlockValidationError::PreviousRosterEvidenceInvalid(
                            "previous-roster evidence hash mismatch".to_owned(),
                        ));
                    }
                }
            }

            if require_after_height_two && block_height > 2 && embedded.is_none() {
                return Err(BlockValidationError::PreviousRosterEvidenceInvalid(
                    "missing required previous-roster evidence for height > 2".to_owned(),
                ));
            }

            let Some(evidence) = embedded else {
                return Ok(());
            };

            let expected_prev_height = block_height.saturating_sub(1);
            if evidence.height != expected_prev_height {
                return Err(BlockValidationError::PreviousRosterEvidenceInvalid(
                    format!(
                        "previous-roster evidence height mismatch: expected {expected_prev_height}, got {}",
                        evidence.height
                    ),
                ));
            }
            if Some(evidence.block_hash) != prev_block_hash {
                return Err(BlockValidationError::PreviousRosterEvidenceInvalid(
                    "previous-roster evidence block hash does not match header parent hash"
                        .to_owned(),
                ));
            }

            let checkpoint = &evidence.validator_checkpoint;
            if checkpoint.height != evidence.height || checkpoint.block_hash != evidence.block_hash
            {
                return Err(BlockValidationError::PreviousRosterEvidenceInvalid(
                    "previous-roster evidence checkpoint metadata mismatch".to_owned(),
                ));
            }

            if checkpoint.validator_set_hash_version != VALIDATOR_SET_HASH_VERSION_V1 {
                return Err(BlockValidationError::PreviousRosterEvidenceInvalid(
                    format!(
                        "unsupported validator-set hash version in previous-roster evidence: {}",
                        checkpoint.validator_set_hash_version
                    ),
                ));
            }
            if checkpoint.validator_set_hash != HashOf::new(&checkpoint.validator_set) {
                return Err(BlockValidationError::PreviousRosterEvidenceInvalid(
                    "previous-roster evidence checkpoint validator-set hash mismatch".to_owned(),
                ));
            }
            if let Some(stake_snapshot) = evidence.stake_snapshot.as_ref()
                && !stake_snapshot.matches_roster(&checkpoint.validator_set)
            {
                return Err(BlockValidationError::PreviousRosterEvidenceInvalid(
                    "previous-roster evidence stake snapshot does not match validator set"
                        .to_owned(),
                ));
            }

            Ok(())
        }

        fn execution_context_error(message: impl Into<String>) -> BlockValidationError {
            BlockValidationError::ExecutionContextInvalid(message.into())
        }

        fn validate_execution_context_header(
            block: &SignedBlock,
        ) -> Result<Option<&BlockExecutionContextBundle>, BlockValidationError> {
            match (
                block.header().execution_context_hash(),
                block.execution_context(),
            ) {
                (None, None) => Ok(None),
                (Some(_), None) => Err(Self::execution_context_error(
                    "header references execution context but payload is missing",
                )),
                (None, Some(_)) => Err(Self::execution_context_error(
                    "payload includes execution context but header hash is absent",
                )),
                (Some(expected), Some(bundle)) => {
                    if !bundle.has_current_version() {
                        return Err(Self::execution_context_error(format!(
                            "unsupported block execution-context bundle version {}",
                            bundle.version
                        )));
                    }
                    let actual = HashOf::new(bundle);
                    if actual != expected {
                        return Err(Self::execution_context_error(
                            "execution context hash mismatch",
                        ));
                    }
                    Ok(Some(bundle))
                }
            }
        }

        fn validate_execution_context_alignment(
            block: &SignedBlock,
            bundle: &BlockExecutionContextBundle,
        ) -> Result<(), BlockValidationError> {
            let expected_len = block.external_entrypoint_count();
            if bundle.external.len() != expected_len {
                return Err(Self::execution_context_error(format!(
                    "execution context length mismatch: expected {expected_len}, got {}",
                    bundle.external.len()
                )));
            }

            for (idx, (entrypoint, context)) in block
                .external_entrypoints_cloned()
                .zip(bundle.external.iter())
                .enumerate()
            {
                let expected = entrypoint.hash();
                if context.entrypoint_hash != expected {
                    return Err(Self::execution_context_error(format!(
                        "execution context entrypoint hash mismatch at index {idx}"
                    )));
                }
            }

            Ok(())
        }

        fn validate_execution_context_merge_reference(
            block: &SignedBlock,
            chain_id: &ChainId,
            _state: &impl StateReadOnly,
            bundle: &BlockExecutionContextBundle,
            validation_profile: &ConsensusValidationProfile,
        ) -> Result<(), BlockValidationError> {
            const MAX_MERGE_ENTRY_BYTES: u64 = 16 * 1024 * 1024;
            const MAX_MERGE_REFERENCE_BYTES: usize = 2 * 1024 * 1024;
            const MAX_MERGE_VALIDATORS: usize = 4_096;
            const BLS_NORMAL_SIGNATURE_BYTES: usize = 96;

            let Some(reference) = bundle.merge_entry.as_ref() else {
                return Ok(());
            };
            Self::validate_merge_reference_execution_projection(reference)?;
            if block.header().is_genesis() {
                return Err(Self::execution_context_error(
                    "genesis block cannot carry a certified merge entry",
                ));
            }
            if reference.version != 1 {
                return Err(Self::execution_context_error(format!(
                    "unsupported certified merge reference version {}",
                    reference.version
                )));
            }
            if reference.encoded_len == 0 || reference.encoded_len > MAX_MERGE_ENTRY_BYTES {
                return Err(Self::execution_context_error(format!(
                    "certified merge sidecar length {} is outside 1..={MAX_MERGE_ENTRY_BYTES}",
                    reference.encoded_len
                )));
            }
            if reference.encode().len() > MAX_MERGE_REFERENCE_BYTES {
                return Err(Self::execution_context_error(
                    "certified merge reference exceeds its hard byte cap",
                ));
            }
            let qc = &reference.merge_qc;
            if reference.epoch_id != qc.epoch_id {
                return Err(Self::execution_context_error(
                    "certified merge reference epoch differs from its QC",
                ));
            }
            if qc.carrier_height != block.header().height().get()
                || Some(qc.carrier_parent_hash) != block.header().prev_block_hash()
                || qc.view != block.header().view_change_index()
            {
                return Err(Self::execution_context_error(
                    "certified merge QC is bound to a different carrier height, parent, or view",
                ));
            }
            if qc.chain_id_digest != crate::merge::merge_chain_id_digest(chain_id) {
                return Err(Self::execution_context_error(
                    "certified merge reference is bound to another chain",
                ));
            }
            if qc.validator_set_hash_version != VALIDATOR_SET_HASH_VERSION_V1
                || qc.validator_set.is_empty()
                || qc.validator_set.len() > MAX_MERGE_VALIDATORS
                || qc.validator_set_hash != HashOf::new(&qc.validator_set)
                || qc.aggregate_signature.len() != BLS_NORMAL_SIGNATURE_BYTES
            {
                return Err(Self::execution_context_error(
                    "certified merge reference has malformed committee or signature metadata",
                ));
            }
            let mut unique_validators = BTreeSet::new();
            if qc.validator_set.iter().any(|validator| {
                !unique_validators.insert(validator)
                    || !crate::sumeragi::is_bls_normal_public_key(validator.public_key())
            }) {
                return Err(Self::execution_context_error(
                    "certified merge reference committee is duplicated or contains a non-BLS key",
                ));
            }
            let roster_len = qc.validator_set.len();
            let expected_bitmap_len = roster_len.div_ceil(8);
            if qc.signers_bitmap.len() != expected_bitmap_len {
                return Err(Self::execution_context_error(
                    "certified merge reference has a non-canonical signer bitmap length",
                ));
            }
            if roster_len % 8 != 0 {
                let used_bits = roster_len % 8;
                let padding_mask = !((1_u8 << used_bits) - 1);
                if qc.signers_bitmap[expected_bitmap_len - 1] & padding_mask != 0 {
                    return Err(Self::execution_context_error(
                        "certified merge reference signer bitmap has non-zero padding",
                    ));
                }
            }
            let signers = qc
                .signers_bitmap
                .iter()
                .copied()
                .enumerate()
                .flat_map(|(byte_index, byte)| {
                    (0_u8..8).filter_map(move |bit| {
                        (byte & (1_u8 << bit) != 0).then_some(byte_index * 8 + usize::from(bit))
                    })
                })
                .collect::<Vec<_>>();
            let signer_count = signers.len();
            let required = crate::sumeragi::network_topology::commit_quorum_from_len(roster_len);
            if signer_count < required
                || qc.signer_proofs.len() != signer_count
                || qc
                    .signer_proofs
                    .iter()
                    .zip(signers.iter().copied())
                    .any(|(proof, signer)| {
                        usize::try_from(proof.signer).ok() != Some(signer)
                            || proof.proof_of_possession.len() != BLS_NORMAL_SIGNATURE_BYTES
                    })
            {
                return Err(Self::execution_context_error(
                    "certified merge reference lacks exact quorum proof material",
                ));
            }
            if let Some(validation_context) = validation_profile.v2_context() {
                let height_context = validation_context
                    .authenticated_height_context()
                    .ok_or_else(|| {
                        Self::execution_context_error(
                            "certified merge reference requires the authenticated Sumeragi v2 height context",
                        )
                    })?;
                if height_context.id() != validation_context.context_id
                    || height_context.height != block.header().height().get()
                {
                    return Err(Self::execution_context_error(
                        "certified merge reference differs from its authenticated Sumeragi v2 height context",
                    ));
                }
                if qc.validator_set.len() != height_context.roster.len()
                    || qc
                        .validator_set
                        .iter()
                        .zip(&height_context.roster)
                        .any(|(validator, frozen)| validator != &frozen.validator)
                {
                    return Err(Self::execution_context_error(
                        "certified merge reference committee differs from the authenticated Sumeragi v2 roster",
                    ));
                }
                let signer_indices = signers
                    .iter()
                    .copied()
                    .map(|signer| {
                        iroha_data_model::block::consensus_v2::ValidatorIndex::try_from(signer)
                            .map_err(|_| {
                                Self::execution_context_error(
                                    "certified merge reference signer index exceeds the Sumeragi v2 range",
                                )
                            })
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                height_context
                    .validate_signers(&signer_indices)
                    .map_err(|error| {
                        Self::execution_context_error(format!(
                            "certified merge reference fails authenticated Sumeragi v2 dual quorum: {error}"
                        ))
                    })?;
            }
            Ok(())
        }

        fn validate_merge_reference_execution_projection(
            reference: &CertifiedMergeLedgerReference,
        ) -> Result<(), BlockValidationError> {
            let has_batch_hash = reference.execution_batch_hash.is_some();
            if [
                reference.entrypoint_count.is_some(),
                reference.entrypoint_merkle_root.is_some(),
                reference.result_merkle_root.is_some(),
                reference.base_state_height.is_some(),
                reference.base_state_hash.is_some(),
            ]
            .into_iter()
            .any(|present| present != has_batch_hash)
            {
                return Err(Self::execution_context_error(
                    "certified merge reference has a partial execution-batch binding",
                ));
            }
            if let Some(entrypoint_count) = reference.entrypoint_count
                && !(1..=u64::try_from(MAX_MERGE_EXECUTION_ENTRYPOINTS).unwrap_or(u64::MAX))
                    .contains(&entrypoint_count)
            {
                return Err(Self::execution_context_error(format!(
                    "certified merge reference entrypoint count {entrypoint_count} is outside 1..={MAX_MERGE_EXECUTION_ENTRYPOINTS}",
                )));
            }
            Ok(())
        }

        fn execution_context_lane_descriptor_validator_set(
            topology: &Topology,
            state: &impl StateReadOnly,
            proposal_height: u64,
            lane_id: LaneId,
        ) -> Result<Vec<PeerId>, String> {
            let use_shared_lane_domain_committee = !state.nexus().enabled
                || crate::queue::routable_lane_ids_for_nexus_at_height(
                    state.nexus(),
                    proposal_height,
                )
                .len()
                    <= 1;
            let validators = if use_shared_lane_domain_committee {
                let topology_peers: &[PeerId] = topology.as_ref();
                if state.world().consensus_keys().is_empty() {
                    topology_peers.to_vec()
                } else {
                    topology_peers
                        .iter()
                        .filter(|peer| {
                            crate::state::peer_has_live_consensus_key(
                                state.world(),
                                peer,
                                proposal_height,
                            )
                        })
                        .cloned()
                        .collect()
                }
            } else {
                state.authoritative_lane_peer_ids_at_height(lane_id, proposal_height)
            };
            Self::execution_context_canonical_lane_descriptor_validators(lane_id, validators)
        }

        fn execution_context_canonical_lane_descriptor_validators(
            lane_id: LaneId,
            mut validators: Vec<PeerId>,
        ) -> Result<Vec<PeerId>, String> {
            if validators.is_empty() {
                return Err(format!(
                    "has no lane block descriptor validators for lane {}",
                    lane_id.as_u32()
                ));
            }
            validators.sort();
            for pair in validators.windows(2) {
                if pair[0] == pair[1] {
                    return Err(format!(
                        "has duplicate lane block descriptor validator for lane {}",
                        lane_id.as_u32()
                    ));
                }
            }
            Ok(validators)
        }

        fn execution_context_replay_material_error(
            ownership_idx: usize,
            error_message: impl AsRef<str>,
        ) -> BlockValidationError {
            let error_message = error_message.as_ref();
            let message = if error_message == "descriptor hash mismatch" {
                "lane block descriptor hash mismatch"
            } else {
                error_message
            };
            Self::execution_context_error(format!(
                "lane payload ownership {ownership_idx} {message}"
            ))
        }

        fn validate_execution_context_lane_payload_ownerships(
            block: &SignedBlock,
            topology: &Topology,
            state: &impl StateReadOnly,
            bundle: &BlockExecutionContextBundle,
        ) -> Result<(), BlockValidationError> {
            let proposal_height = block.header().height().get();
            let proposal_view = block.header().view_change_index();
            let mut covered_indices = BTreeSet::new();
            let mut seen_lane_payloads = BTreeSet::new();
            let mut seen_slots = BTreeSet::new();
            let mut seen_descriptor_hashes = BTreeSet::new();
            let mut seen_payload_ownership_hashes = BTreeSet::new();
            let mut seen_rbc_instance_hashes = BTreeSet::new();

            for (ownership_idx, ownership) in bundle.lane_payload_ownerships.iter().enumerate() {
                if ownership.proposal_height != proposal_height {
                    return Err(Self::execution_context_error(format!(
                        "lane payload ownership {ownership_idx} height mismatch: expected {proposal_height}, got {}",
                        ownership.proposal_height
                    )));
                }
                if ownership.proposal_view != proposal_view {
                    return Err(Self::execution_context_error(format!(
                        "lane payload ownership {ownership_idx} view mismatch: expected {proposal_view}, got {}",
                        ownership.proposal_view
                    )));
                }
                if ownership.lane_block_height == 0 {
                    return Err(Self::execution_context_error(format!(
                        "lane payload ownership {ownership_idx} has zero lane-local height",
                    )));
                }
                if ownership.lane_block_view != 0 {
                    return Err(Self::execution_context_error(format!(
                        "lane payload ownership {ownership_idx} must originate at lane-local view zero, got {}",
                        ownership.lane_block_view
                    )));
                }
                let expected_dataspace = crate::state::consensus_lane_dataspace_at_height(
                    ownership.lane_id,
                    state.nexus(),
                    proposal_height,
                );
                if expected_dataspace != Some(ownership.dataspace_id) {
                    return Err(Self::execution_context_error(format!(
                        "lane payload ownership {ownership_idx} does not target the active proposal-height lane route"
                    )));
                }
                let expected_incarnation = StateReadOnly::lane_incarnation_at_height(
                    state,
                    ownership.lane_id,
                    proposal_height,
                );
                if expected_incarnation != Some(ownership.lane_incarnation) {
                    return Err(Self::execution_context_error(format!(
                        "lane payload ownership {ownership_idx} does not bind the active proposal-height lane incarnation"
                    )));
                }
                if ownership.accepted_candidate_indices.is_empty() {
                    return Err(Self::execution_context_error(format!(
                        "lane payload ownership {ownership_idx} has no accepted entrypoint indices"
                    )));
                }
                if ownership.qc_mode_tag.trim().is_empty() {
                    return Err(Self::execution_context_error(format!(
                        "lane payload ownership {ownership_idx} has blank QC mode tag"
                    )));
                }
                let Some(lane_block_descriptor_hash) = ownership.lane_block_descriptor_hash else {
                    return Err(Self::execution_context_error(format!(
                        "lane payload ownership {ownership_idx} has no lane block descriptor hash"
                    )));
                };
                if !seen_lane_payloads.insert((ownership.lane_id, ownership.dataspace_id)) {
                    return Err(Self::execution_context_error(format!(
                        "duplicate lane payload ownership for lane {} dataspace {}",
                        ownership.lane_id.as_u32(),
                        ownership.dataspace_id.as_u64()
                    )));
                }

                let slot = (
                    ownership.lane_id,
                    ownership.dataspace_id,
                    ownership.lane_block_height,
                    ownership.lane_block_view,
                );
                if !seen_slots.insert(slot) {
                    return Err(Self::execution_context_error(format!(
                        "duplicate lane payload ownership slot for lane {} dataspace {} lane-height {} lane-view {}",
                        ownership.lane_id.as_u32(),
                        ownership.dataspace_id.as_u64(),
                        ownership.lane_block_height,
                        ownership.lane_block_view
                    )));
                }
                if ownership.payload_ownership_hash == ownership.rbc_instance_hash {
                    return Err(Self::execution_context_error(format!(
                        "lane payload ownership {ownership_idx} reuses its RBC instance hash"
                    )));
                }
                if lane_block_descriptor_hash == ownership.subject_hash
                    || lane_block_descriptor_hash == ownership.payload_ownership_hash
                    || lane_block_descriptor_hash == ownership.rbc_instance_hash
                {
                    return Err(Self::execution_context_error(format!(
                        "lane payload ownership {ownership_idx} reuses its lane block descriptor hash"
                    )));
                }
                if !seen_descriptor_hashes.insert(lane_block_descriptor_hash) {
                    return Err(Self::execution_context_error(format!(
                        "duplicate lane block descriptor hash at ownership {ownership_idx}"
                    )));
                }
                if !seen_payload_ownership_hashes.insert(ownership.payload_ownership_hash) {
                    return Err(Self::execution_context_error(format!(
                        "duplicate lane payload ownership hash at ownership {ownership_idx}"
                    )));
                }
                if !seen_rbc_instance_hashes.insert(ownership.rbc_instance_hash) {
                    return Err(Self::execution_context_error(format!(
                        "duplicate lane RBC instance hash at ownership {ownership_idx}"
                    )));
                }

                let mut local_indices = BTreeSet::new();
                let mut candidate_hashes =
                    Vec::with_capacity(ownership.accepted_candidate_indices.len());
                for raw_index in &ownership.accepted_candidate_indices {
                    let index = usize::try_from(*raw_index).map_err(|_| {
                        Self::execution_context_error(format!(
                            "lane payload ownership {ownership_idx} entrypoint index {raw_index} overflows usize"
                        ))
                    })?;
                    let Some(context) = bundle.external.get(index) else {
                        return Err(Self::execution_context_error(format!(
                            "lane payload ownership {ownership_idx} entrypoint index {index} is out of bounds for {} execution contexts",
                            bundle.external.len()
                        )));
                    };
                    if !local_indices.insert(index) {
                        return Err(Self::execution_context_error(format!(
                            "lane payload ownership {ownership_idx} repeats entrypoint index {index}"
                        )));
                    }
                    if !covered_indices.insert(index) {
                        return Err(Self::execution_context_error(format!(
                            "lane payload ownership entrypoint index {index} is covered more than once"
                        )));
                    }
                    candidate_hashes.push(Hash::from(context.entrypoint_hash));
                    if context.lane_id != ownership.lane_id
                        || context.dataspace_id != ownership.dataspace_id
                    {
                        return Err(Self::execution_context_error(format!(
                            "lane payload ownership {ownership_idx} route mismatch at entrypoint index {index}: context lane {} dataspace {}, ownership lane {} dataspace {}",
                            context.lane_id.as_u32(),
                            context.dataspace_id.as_u64(),
                            ownership.lane_id.as_u32(),
                            ownership.dataspace_id.as_u64(),
                        )));
                    }
                }
                if ownership.accepted_transaction_hashes != candidate_hashes {
                    return Err(Self::execution_context_error(format!(
                        "lane payload ownership {ownership_idx} accepted transaction hashes mismatch"
                    )));
                }

                let validator_set = Self::execution_context_lane_descriptor_validator_set(
                    topology,
                    state,
                    proposal_height,
                    ownership.lane_id,
                )
                .map_err(|message| {
                    Self::execution_context_error(format!(
                        "lane payload ownership {ownership_idx} {message}"
                    ))
                })?;
                let validator_count = u32::try_from(validator_set.len()).map_err(|_| {
                    Self::execution_context_error(format!(
                        "lane payload ownership {ownership_idx} validator count overflows u32"
                    ))
                })?;
                let min_quorum = u32::try_from(
                    crate::sumeragi::network_topology::commit_quorum_from_len(validator_set.len()),
                )
                .map_err(|_| {
                    Self::execution_context_error(format!(
                        "lane payload ownership {ownership_idx} quorum overflows u32"
                    ))
                })?;
                let previous_lane_block_height =
                    ownership.lane_block_height.checked_sub(1).ok_or_else(|| {
                        Self::execution_context_error(format!(
                            "lane payload ownership {ownership_idx} has zero lane block height"
                        ))
                    })?;
                if ownership.previous_lane_block_height != previous_lane_block_height {
                    return Err(Self::execution_context_error(format!(
                        "lane payload ownership {ownership_idx} previous lane block height mismatch"
                    )));
                }
                if previous_lane_block_height == 0 {
                    if ownership.previous_lane_block_descriptor_hash.is_some() {
                        return Err(Self::execution_context_error(format!(
                            "lane payload ownership {ownership_idx} height-one predecessor descriptor must be absent"
                        )));
                    }
                } else if ownership.previous_lane_block_descriptor_hash.is_none() {
                    return Err(Self::execution_context_error(format!(
                        "lane payload ownership {ownership_idx} is missing its non-genesis predecessor descriptor hash"
                    )));
                }
                if ownership.lane_block_descriptor_validator_set != validator_set {
                    return Err(Self::execution_context_error(format!(
                        "lane payload ownership {ownership_idx} lane block descriptor validator set mismatch"
                    )));
                }
                if ownership.lane_block_descriptor_validator_count != validator_count {
                    return Err(Self::execution_context_error(format!(
                        "lane payload ownership {ownership_idx} lane block descriptor validator count mismatch"
                    )));
                }
                if ownership.lane_block_descriptor_min_quorum != min_quorum {
                    return Err(Self::execution_context_error(format!(
                        "lane payload ownership {ownership_idx} lane block descriptor quorum mismatch"
                    )));
                }
                if let Err(error) = ownership.validate_replay_material() {
                    return Err(Self::execution_context_replay_material_error(
                        ownership_idx,
                        error.to_string(),
                    ));
                }
            }

            if covered_indices.len() != bundle.external.len() {
                let missing = (0..bundle.external.len())
                    .find(|index| !covered_indices.contains(index))
                    .expect("coverage length mismatch implies a missing index");
                return Err(Self::execution_context_error(format!(
                    "lane payload ownerships do not cover execution context index {missing}"
                )));
            }

            Ok(())
        }

        fn validate_execution_context_lane_payload_artifacts(
            block: &SignedBlock,
            state: &impl StateReadOnly,
            bundle: &BlockExecutionContextBundle,
        ) -> Result<(), BlockValidationError> {
            let proposal_height = block.header().height().get();
            let proposal_hash = block.hash();
            for (ownership_idx, ownership) in bundle.lane_payload_ownerships.iter().enumerate() {
                #[cfg(any(test, feature = "iroha-core-tests"))]
                if is_default_test_execution_context_ownership(ownership) {
                    continue;
                }
                if ownership.lane_block_height == 0 {
                    return Err(Self::execution_context_error(format!(
                        "lane payload ownership {ownership_idx} lane block height must be non-zero"
                    )));
                }
                if let Some(existing) = state
                    .kura()
                    .read_lane_block_artifact(ownership.lane_id, ownership.lane_block_height)
                {
                    if existing.ownership.dataspace_id != ownership.dataspace_id {
                        return Err(Self::execution_context_error(format!(
                            "lane payload ownership {ownership_idx} conflicts with stored lane artifact dataspace: expected {}, got {}",
                            existing.ownership.dataspace_id.as_u64(),
                            ownership.dataspace_id.as_u64()
                        )));
                    }
                    if existing.ownership.proposal_height < proposal_height
                        && existing.proposal_block_hash != proposal_hash
                    {
                        return Err(Self::execution_context_error(format!(
                            "lane payload ownership {ownership_idx} reuses committed lane artifact for lane {} dataspace {} lane-height {} from proposal height {}",
                            ownership.lane_id.as_u32(),
                            ownership.dataspace_id.as_u64(),
                            ownership.lane_block_height,
                            existing.ownership.proposal_height,
                        )));
                    }
                    if existing.proposal_block_hash == proposal_hash
                        && existing.ownership != *ownership
                    {
                        return Err(Self::execution_context_error(format!(
                            "lane payload ownership {ownership_idx} does not match stored lane artifact for this proposal"
                        )));
                    }
                }

                if ownership.lane_block_height == 1 {
                    if ownership.previous_lane_block_height != 0
                        || ownership.previous_lane_block_descriptor_hash.is_some()
                    {
                        return Err(Self::execution_context_error(format!(
                            "lane payload ownership {ownership_idx} has a non-canonical height-one predecessor"
                        )));
                    }
                    continue;
                }

                let previous_height = ownership.lane_block_height - 1;
                let Some(declared_predecessor_hash) = ownership.previous_lane_block_descriptor_hash
                else {
                    return Err(Self::execution_context_error(format!(
                        "lane payload ownership {ownership_idx} is missing its non-genesis predecessor descriptor hash"
                    )));
                };
                let Some(predecessor_receipt) = state
                    .kura()
                    .read_lane_block_application_receipt(ownership.lane_id, previous_height)
                else {
                    return Err(Self::execution_context_error(format!(
                        "lane payload ownership {ownership_idx} has no canonical predecessor application receipt for lane {} lane-height {previous_height}",
                        ownership.lane_id.as_u32()
                    )));
                };
                let predecessor = &predecessor_receipt.proposal.descriptor;
                if predecessor.lane_id != ownership.lane_id
                    || predecessor.dataspace_id != ownership.dataspace_id
                    || predecessor.lane_incarnation != ownership.lane_incarnation
                    || predecessor.lane_block_height != previous_height
                    || predecessor.proposal_height >= proposal_height
                    || predecessor.descriptor_hash != declared_predecessor_hash
                    || !state
                        .kura()
                        .lane_block_application_receipt_available(&predecessor_receipt.proposal)
                {
                    return Err(Self::execution_context_error(format!(
                        "lane payload ownership {ownership_idx} does not extend the exact applied canonical predecessor for lane {} dataspace {} incarnation {} lane-height {previous_height}",
                        ownership.lane_id.as_u32(),
                        ownership.dataspace_id.as_u64(),
                        ownership.lane_incarnation,
                    )));
                }
            }
            Ok(())
        }

        fn validate_autonomous_lane_payload_envelope_budget(
            envelopes: &[AutonomousLanePayloadEnvelopeV1],
        ) -> Result<(), BlockValidationError> {
            if envelopes.len() > MAX_MERGE_EXECUTION_ENTRYPOINTS {
                return Err(Self::execution_context_error(format!(
                    "autonomous lane payload envelope count {} exceeds hard limit {MAX_MERGE_EXECUTION_ENTRYPOINTS}",
                    envelopes.len()
                )));
            }
            let mut aggregate_bytes = 0_usize;
            for (index, envelope) in envelopes.iter().enumerate() {
                let envelope_bytes = norito::encode_canonical(envelope).map_err(|error| {
                    Self::execution_context_error(format!(
                        "failed to canonically encode autonomous lane payload envelope {index}: {error}"
                    ))
                })?;
                aggregate_bytes = aggregate_bytes
                    .checked_add(envelope_bytes.len())
                    .ok_or_else(|| {
                        Self::execution_context_error(
                            "autonomous lane payload envelope byte count overflow",
                        )
                    })?;
                if aggregate_bytes > MAX_MERGE_EXECUTION_BATCH_BYTES {
                    return Err(Self::execution_context_error(format!(
                        "autonomous lane payload envelopes exceed aggregate byte limit {MAX_MERGE_EXECUTION_BATCH_BYTES} at index {index}"
                    )));
                }
            }
            Ok(())
        }

        fn autonomous_lane_validation_context(
            block: &SignedBlock,
            chain_id: &ChainId,
            state: &impl StateReadOnly,
            validation_profile: ConsensusValidationProfile,
        ) -> Result<SumeragiV2ValidationContext, BlockValidationError> {
            if let Some(context) = validation_profile.v2_context() {
                return Ok(context.clone());
            }
            #[cfg(not(test))]
            let _ = (block, chain_id, state);
            #[cfg(test)]
            if matches!(validation_profile, ConsensusValidationProfile::Replay) {
                let height = block.header().height().get();
                let Some((canonical_header, finality)) = state
                    .kura()
                    .v2_finality_artifact_with_header(height)
                    .map_err(|error| {
                        Self::execution_context_error(format!(
                            "autonomous lane replay could not authenticate v2 finality at height {height}: {error}"
                        ))
                    })?
                else {
                    return Err(Self::execution_context_error(format!(
                        "autonomous lane replay requires authenticated v2 finality at height {height}"
                    )));
                };
                if canonical_header != block.header()
                    || finality.height != height
                    || finality.block_hash != block.hash()
                    || finality.height_context.chain_id != *chain_id
                {
                    return Err(Self::execution_context_error(
                        "autonomous lane replay finality differs from the exact canonical carrier",
                    ));
                }
                return Ok(SumeragiV2ValidationContext::from_height_context(
                    &finality.height_context,
                ));
            }
            Err(Self::execution_context_error(
                "autonomous lane payload envelopes require a Sumeragi v2 height context",
            ))
        }

        fn autonomous_lane_artifact_has_hash_only_snapshot_anchor(
            state: &impl StateReadOnly,
            artifact: &crate::kura::LaneBlockArtifact,
        ) -> bool {
            let proposal_height = artifact.ownership.proposal_height;
            if proposal_height == 0
                || proposal_height > u64::try_from(state.height()).unwrap_or(u64::MAX)
            {
                return false;
            }
            let Some(proposal_height) = usize::try_from(proposal_height)
                .ok()
                .and_then(NonZeroUsize::new)
            else {
                return false;
            };
            let expected_hash = state
                .kura()
                .get_block_hash(proposal_height)
                .or_else(|| state.kura().get_durable_block_hash(proposal_height));
            expected_hash == Some(artifact.proposal_block_hash)
                && state.kura().is_hash_only_block_height(proposal_height)
        }

        fn autonomous_lane_predecessor_is_current_or_snapshot_anchored(
            state: &impl StateReadOnly,
            proposal: &LaneBlockProposalV1,
        ) -> bool {
            let descriptor = &proposal.descriptor;
            let previous_height = descriptor.previous_lane_block_height;
            let predecessor_shape_is_canonical = if descriptor.lane_block_height == 1 {
                previous_height == 0 && descriptor.previous_lane_block_descriptor_hash.is_none()
            } else {
                previous_height != 0
                    && previous_height.checked_add(1) == Some(descriptor.lane_block_height)
                    && descriptor.previous_lane_block_descriptor_hash.is_some()
            };
            if !predecessor_shape_is_canonical {
                return false;
            }

            if state
                .kura()
                .latest_certified_lane_block_artifact_matching(descriptor.lane_id, |artifact| {
                    let persisted = &artifact.proposal.descriptor;
                    persisted.dataspace_id == descriptor.dataspace_id
                        && persisted.lane_incarnation == descriptor.lane_incarnation
                        && persisted.proposal_height <= descriptor.proposal_height
                })
                .is_some_and(|artifact| {
                    artifact.proposal.descriptor.lane_block_height > previous_height
                })
            {
                return false;
            }
            if crate::state::State::native_amx_participant_predecessor_is_current_for_snapshot(
                state, proposal,
            ) {
                return true;
            }
            if descriptor.lane_block_height == 1 {
                return false;
            }
            let Some(previous_descriptor_hash) = descriptor.previous_lane_block_descriptor_hash
            else {
                return false;
            };
            if state
                .kura()
                .latest_native_amx_participant_application_receipt_matching(
                    descriptor.lane_id,
                    descriptor.dataspace_id,
                    descriptor.lane_incarnation,
                    |receipt| {
                        receipt.participant_proposal.descriptor.proposal_height
                            <= descriptor.proposal_height
                    },
                )
                .is_some_and(|receipt| {
                    receipt.participant_proposal.descriptor.lane_block_height >= previous_height
                })
            {
                return false;
            }

            state
                .kura()
                .read_lane_block_artifact(descriptor.lane_id, previous_height)
                .is_some_and(|artifact| {
                    let ownership = &artifact.ownership;
                    ownership.dataspace_id == descriptor.dataspace_id
                        && ownership.lane_incarnation == descriptor.lane_incarnation
                        && ownership.lane_block_height == previous_height
                        && ownership.proposal_height < descriptor.proposal_height
                        && ownership.lane_block_descriptor_hash == Some(previous_descriptor_hash)
                        && Self::autonomous_lane_artifact_has_hash_only_snapshot_anchor(
                            state, &artifact,
                        )
                })
        }

        fn validate_autonomous_lane_payload_slot(
            block: &SignedBlock,
            state: &impl StateReadOnly,
            payload: &crate::lane_consensus::LaneExecutablePayloadV1,
            expected_chain_id_hash: Hash,
            expected_epoch: u64,
        ) -> Result<bool, BlockValidationError> {
            let descriptor = &payload.origin_proposal.descriptor;
            let lane_block_height = descriptor.lane_block_height;
            let slot_error = |reason: &str| {
                Self::execution_context_error(format!(
                    "autonomous lane payload for lane {} dataspace {} incarnation {} lane-height {lane_block_height} {reason}",
                    descriptor.lane_id.as_u32(),
                    descriptor.dataspace_id.as_u64(),
                    descriptor.lane_incarnation,
                ))
            };
            let mut exact_current_slot = false;

            if let Some(artifact) = state.kura().read_autonomous_lane_block_artifact(
                descriptor.lane_id,
                lane_block_height,
                expected_chain_id_hash,
                expected_epoch,
            ) {
                let mut persisted = artifact.executable_payload;
                if let Some(hint) = persisted.origin_proposal.payload_block_hint {
                    if hint.proposal_height != block.header().height().get()
                        || hint.proposal_view != block.header().view_change_index()
                        || hint.proposal_block_hash != block.hash()
                    {
                        return Err(slot_error(
                            "conflicts with the previously authenticated global carrier",
                        ));
                    }
                    persisted.origin_proposal.payload_block_hint = None;
                }
                if persisted != *payload {
                    return Err(slot_error(
                        "conflicts with the durable autonomous payload at the same slot",
                    ));
                }
                exact_current_slot = true;
            }

            if let Some(certified) = state
                .kura()
                .read_certified_lane_block_artifact(descriptor.lane_id, lane_block_height)
            {
                if certified.proposal.descriptor.dataspace_id != descriptor.dataspace_id
                    || certified.proposal.descriptor.lane_incarnation != descriptor.lane_incarnation
                    || !payload.matches_proposal_static(&certified.proposal)
                    || certified.proposal.payload_block_hint.is_some_and(|hint| {
                        hint.proposal_height != block.header().height().get()
                            || hint.proposal_view != block.header().view_change_index()
                            || hint.proposal_block_hash != block.hash()
                    })
                {
                    return Err(slot_error(
                        "conflicts with the durable certificate at the same slot",
                    ));
                }
                exact_current_slot = true;
            }

            if let Some(certified) = state.kura().latest_certified_lane_block_artifact_matching(
                descriptor.lane_id,
                |artifact| {
                    let persisted = &artifact.proposal.descriptor;
                    persisted.dataspace_id == descriptor.dataspace_id
                        && persisted.lane_incarnation == descriptor.lane_incarnation
                        && persisted.proposal_height <= descriptor.proposal_height
                },
            ) {
                let certified_height = certified.proposal.descriptor.lane_block_height;
                if certified_height > lane_block_height {
                    return Err(slot_error(
                        "is stale relative to a higher durable certified lane slot",
                    ));
                }
                if certified_height == lane_block_height {
                    if !payload.matches_proposal_static(&certified.proposal) {
                        return Err(slot_error(
                            "conflicts with the durable certificate at the same slot",
                        ));
                    }
                    if certified.proposal.payload_block_hint.is_some_and(|hint| {
                        hint.proposal_height != block.header().height().get()
                            || hint.proposal_view != block.header().view_change_index()
                            || hint.proposal_block_hash != block.hash()
                    }) {
                        return Err(slot_error(
                            "certificate is bound to a different global carrier",
                        ));
                    }
                    exact_current_slot = true;
                }
            }

            if let Some(artifact) = state
                .kura()
                .read_lane_block_artifact(descriptor.lane_id, lane_block_height)
            {
                let artifact_proposal =
                    native_amx_coordinator_proposal_from_ownership(&artifact.ownership)
                        .map_err(|error| slot_error(&error))?;
                if artifact.ownership.dataspace_id != descriptor.dataspace_id
                    || artifact.ownership.lane_incarnation != descriptor.lane_incarnation
                    || artifact.proposal_block_hash != block.hash()
                    || artifact.ownership.proposal_view != block.header().view_change_index()
                    || !payload.matches_proposal_static(&artifact_proposal)
                {
                    return Err(slot_error(
                        "conflicts with the canonical carrier artifact at the same slot",
                    ));
                }
                exact_current_slot = true;
            }

            if let Some(artifact) =
                state
                    .kura()
                    .latest_lane_block_artifact_matching(descriptor.lane_id, |artifact| {
                        artifact.ownership.dataspace_id == descriptor.dataspace_id
                            && artifact.ownership.lane_incarnation == descriptor.lane_incarnation
                            && artifact.ownership.proposal_height <= descriptor.proposal_height
                    })
            {
                let artifact_height = artifact.ownership.lane_block_height;
                if artifact_height > lane_block_height {
                    return Err(slot_error(
                        "is stale relative to a higher canonical lane artifact",
                    ));
                }
                if artifact_height == lane_block_height {
                    let artifact_proposal =
                        native_amx_coordinator_proposal_from_ownership(&artifact.ownership)
                            .map_err(|error| slot_error(&error))?;
                    if artifact.proposal_block_hash != block.hash()
                        || artifact.ownership.proposal_view != block.header().view_change_index()
                        || !payload.matches_proposal_static(&artifact_proposal)
                    {
                        return Err(slot_error(
                            "conflicts with the canonical carrier artifact at the same slot",
                        ));
                    }
                    exact_current_slot = true;
                }
            }

            if state
                .kura()
                .latest_native_amx_participant_application_receipt_matching(
                    descriptor.lane_id,
                    descriptor.dataspace_id,
                    descriptor.lane_incarnation,
                    |receipt| {
                        receipt.participant_proposal.descriptor.proposal_height
                            <= descriptor.proposal_height
                    },
                )
                .is_some_and(|receipt| {
                    receipt.participant_proposal.descriptor.lane_block_height >= lane_block_height
                })
            {
                return Err(slot_error(
                    "conflicts with an applied Native AMX participant slot",
                ));
            }

            Ok(exact_current_slot)
        }

        #[allow(clippy::too_many_lines)]
        fn validate_execution_context_autonomous_lane_payloads(
            block: &SignedBlock,
            topology: &Topology,
            chain_id: &ChainId,
            state: &impl StateReadOnly,
            bundle: &BlockExecutionContextBundle,
            validation_profile: ConsensusValidationProfile,
        ) -> Result<(), BlockValidationError> {
            let envelopes = &bundle.autonomous_lane_payloads;
            Self::validate_autonomous_lane_payload_envelope_budget(envelopes)?;
            if envelopes.is_empty() {
                return Ok(());
            }
            if block.header().is_genesis() {
                return Err(Self::execution_context_error(
                    "genesis cannot carry autonomous lane payload envelopes",
                ));
            }
            let v2_context = Self::autonomous_lane_validation_context(
                block,
                chain_id,
                state,
                validation_profile,
            )?;
            let proposal_height = block.header().height().get();
            if v2_context.height != proposal_height {
                return Err(Self::execution_context_error(format!(
                    "autonomous lane payload height context mismatch: expected {proposal_height}, got {}",
                    v2_context.height
                )));
            }
            let expected_chain_id_hash = Hash::new(chain_id.clone().into_inner().as_bytes());
            let base_mode_tag = match v2_context.consensus_mode {
                iroha_data_model::block::consensus_v2::ConsensusMode::Permissioned => {
                    iroha_data_model::block::consensus_v2::PERMISSIONED_TAG
                }
                iroha_data_model::block::consensus_v2::ConsensusMode::Npos => {
                    iroha_data_model::block::consensus_v2::NPOS_TAG
                }
            };
            let context_mode_tag = format!(
                "{base_mode_tag}::height-context:{}::epoch:{}",
                hex::encode(v2_context.context_id.0.as_ref()),
                v2_context.epoch
            );
            let external_entrypoint_hashes = block
                .external_entrypoints_cloned()
                .map(|entrypoint| Hash::from(entrypoint.hash()))
                .collect::<BTreeSet<_>>();
            let mut merge_entrypoint_hashes = BTreeSet::new();
            let mut merge_signed_transaction_hashes = BTreeSet::new();
            let mut merge_reservation_digests = BTreeSet::new();
            if let Some(reference) = bundle.merge_entry.as_ref() {
                let Some(entry) = state
                    .kura()
                    .merge_entry_by_hash(reference.entry_hash)
                    .map_err(|error| {
                        Self::execution_context_error(format!(
                            "autonomous lane payload could not resolve certified merge sidecar {}: {error}",
                            reference.entry_hash
                        ))
                    })?
                else {
                    return Err(BlockValidationError::MissingCertifiedMergeSidecar {
                        entry_hash: reference.entry_hash,
                    });
                };
                if !reference.matches_entry(&entry) {
                    return Err(Self::execution_context_error(
                        "autonomous lane payload merge sidecar differs from the block reference",
                    ));
                }
                if let Some(batch) = entry.execution_batch.as_ref() {
                    merge_entrypoint_hashes.extend(
                        batch
                            .lanes
                            .iter()
                            .flat_map(|execution| execution.entrypoint_hashes.iter().copied()),
                    );
                }
                for (transaction_hash, reservation) in
                    crate::state::certified_merge_queue_reservations(&entry).map_err(|error| {
                        Self::execution_context_error(format!(
                            "autonomous lane payload merge reservations are invalid: {error}"
                        ))
                    })?
                {
                    if !merge_signed_transaction_hashes.insert(transaction_hash)
                        || !merge_reservation_digests.insert(reservation.digest())
                    {
                        return Err(Self::execution_context_error(
                            "certified merge batch repeats a transaction or reservation identity",
                        ));
                    }
                }
            }

            let mut previous_order = None;
            let mut seen_routes = BTreeSet::new();
            let mut seen_slots = BTreeSet::new();
            let mut seen_proposals = BTreeSet::new();
            let mut seen_descriptors = BTreeSet::new();
            let mut seen_payloads = BTreeSet::new();
            let mut seen_reservations = BTreeSet::new();
            let mut seen_signed_transactions = BTreeSet::new();
            let mut seen_entrypoints = BTreeSet::new();
            let mut total_entrypoints = 0_usize;

            for (index, envelope) in envelopes.iter().enumerate() {
                let payload = crate::lane_consensus::decode_autonomous_lane_payload_envelope(
                    envelope,
                    expected_chain_id_hash,
                    v2_context.epoch,
                )
                .map_err(|error| {
                    Self::execution_context_error(format!(
                        "autonomous lane payload envelope {index} is invalid: {error}"
                    ))
                })?;
                let proposal = &payload.origin_proposal;
                let descriptor = &proposal.descriptor;
                let order = (
                    descriptor.lane_id,
                    descriptor.dataspace_id,
                    descriptor.lane_incarnation,
                    descriptor.proposal_height,
                    descriptor.lane_block_height,
                    descriptor.lane_block_view,
                    proposal.proposal_hash,
                );
                if previous_order
                    .as_ref()
                    .is_some_and(|previous| order <= *previous)
                {
                    return Err(Self::execution_context_error(format!(
                        "autonomous lane payload envelope {index} is not in strict canonical lane/dataspace/incarnation/height/view/proposal order"
                    )));
                }
                previous_order = Some(order);

                if descriptor.proposal_height != proposal_height {
                    return Err(Self::execution_context_error(format!(
                        "autonomous lane payload envelope {index} height mismatch: expected {proposal_height}, got {}",
                        descriptor.proposal_height
                    )));
                }
                if descriptor.lane_block_view != 0 {
                    return Err(Self::execution_context_error(format!(
                        "autonomous lane payload envelope {index} must originate at lane-local view zero, got {}",
                        descriptor.lane_block_view
                    )));
                }
                if crate::state::consensus_lane_dataspace_at_height(
                    descriptor.lane_id,
                    state.nexus(),
                    proposal_height,
                ) != Some(descriptor.dataspace_id)
                {
                    return Err(Self::execution_context_error(format!(
                        "autonomous lane payload envelope {index} does not target the active proposal-height lane route"
                    )));
                }
                if StateReadOnly::lane_incarnation_at_height(
                    state,
                    descriptor.lane_id,
                    proposal_height,
                ) != Some(descriptor.lane_incarnation)
                {
                    return Err(Self::execution_context_error(format!(
                        "autonomous lane payload envelope {index} does not bind the active proposal-height lane incarnation"
                    )));
                }

                let validator_set = Self::execution_context_lane_descriptor_validator_set(
                    topology,
                    state,
                    proposal_height,
                    descriptor.lane_id,
                )
                .map_err(|message| {
                    Self::execution_context_error(format!(
                        "autonomous lane payload envelope {index} {message}"
                    ))
                })?;
                let validator_count = u32::try_from(validator_set.len()).map_err(|_| {
                    Self::execution_context_error(format!(
                        "autonomous lane payload envelope {index} validator count overflows u32"
                    ))
                })?;
                let min_quorum = u32::try_from(
                    crate::sumeragi::network_topology::commit_quorum_from_len(validator_set.len()),
                )
                .map_err(|_| {
                    Self::execution_context_error(format!(
                        "autonomous lane payload envelope {index} quorum overflows u32"
                    ))
                })?;
                let expected_qc_mode_tag = LaneRelayEnvelope::lane_qc_mode_tag_for(
                    descriptor.lane_id,
                    descriptor.dataspace_id,
                    &context_mode_tag,
                );
                if descriptor.validator_set_hash_version != VALIDATOR_SET_HASH_VERSION_V1
                    || descriptor.validator_set != validator_set
                    || descriptor.validator_set_hash != HashOf::new(&validator_set)
                    || descriptor.validator_count != validator_count
                    || descriptor.min_quorum != min_quorum
                    || descriptor.qc_mode_tag != expected_qc_mode_tag
                {
                    return Err(Self::execution_context_error(format!(
                        "autonomous lane payload envelope {index} descriptor committee, quorum, or consensus tag differs from the authoritative height context"
                    )));
                }
                let exact_current_slot = Self::validate_autonomous_lane_payload_slot(
                    block,
                    state,
                    &payload,
                    expected_chain_id_hash,
                    v2_context.epoch,
                )?;
                if !exact_current_slot
                    && !Self::autonomous_lane_predecessor_is_current_or_snapshot_anchored(
                        state, proposal,
                    )
                {
                    return Err(Self::execution_context_error(format!(
                        "autonomous lane payload envelope {index} does not extend the exact latest applied or snapshot-anchored lane predecessor"
                    )));
                }

                let expected_producer = crate::lane_consensus::deterministic_lane_author(
                    &validator_set,
                    descriptor.lane_block_height,
                );
                if expected_producer != Some(&payload.producer) {
                    return Err(Self::execution_context_error(format!(
                        "autonomous lane payload envelope {index} producer is not the deterministic lane author"
                    )));
                }
                let (reservation_owner_hash, proposal_identity_hash) =
                    crate::sumeragi::lane_planner::autonomous_lane_reservation_identity_hashes_for_proposal(
                        expected_chain_id_hash,
                        v2_context.context_id,
                        v2_context.epoch,
                        proposal,
                        &payload.producer,
                    )
                    .map_err(|error| {
                        Self::execution_context_error(format!(
                            "autonomous lane payload envelope {index} has no canonical reservation identity: {error}"
                        ))
                    })?;
                if payload.reservation_keys.iter().any(|reservation| {
                    reservation.reservation_owner_hash != reservation_owner_hash
                        || reservation.proposal_identity_hash != proposal_identity_hash
                }) {
                    return Err(Self::execution_context_error(format!(
                        "autonomous lane payload envelope {index} reservation owner or slot identity is not canonical"
                    )));
                }

                if !seen_routes.insert((
                    descriptor.lane_id,
                    descriptor.dataspace_id,
                    descriptor.lane_incarnation,
                )) || !seen_slots.insert((
                    descriptor.lane_id,
                    descriptor.dataspace_id,
                    descriptor.lane_incarnation,
                    descriptor.lane_block_height,
                    descriptor.lane_block_view,
                )) || !seen_proposals.insert(proposal.proposal_hash)
                    || !seen_descriptors.insert(descriptor.descriptor_hash)
                    || !seen_payloads.insert(payload.payload_hash)
                {
                    return Err(Self::execution_context_error(format!(
                        "autonomous lane payload envelope {index} duplicates a route, slot, proposal, descriptor, or payload identity"
                    )));
                }

                total_entrypoints = total_entrypoints
                    .checked_add(payload.entrypoints.len())
                    .ok_or_else(|| {
                        Self::execution_context_error(
                            "autonomous lane payload entrypoint count overflow",
                        )
                    })?;
                if total_entrypoints > MAX_MERGE_EXECUTION_ENTRYPOINTS {
                    return Err(Self::execution_context_error(format!(
                        "autonomous lane payload entrypoint count exceeds hard limit {MAX_MERGE_EXECUTION_ENTRYPOINTS} at envelope {index}"
                    )));
                }
                for ((entrypoint_hash, reservation), entrypoint) in payload
                    .entrypoint_hashes
                    .iter()
                    .zip(&payload.reservation_keys)
                    .zip(&payload.entrypoints)
                {
                    if external_entrypoint_hashes.contains(entrypoint_hash) {
                        return Err(Self::execution_context_error(format!(
                            "autonomous lane payload envelope {index} entrypoint is also present in the global carrier; anchors must be control-only"
                        )));
                    }
                    if merge_entrypoint_hashes.contains(entrypoint_hash)
                        || merge_signed_transaction_hashes
                            .contains(&reservation.signed_transaction_hash)
                        || merge_reservation_digests.contains(&reservation.digest())
                    {
                        return Err(Self::execution_context_error(format!(
                            "autonomous lane payload envelope {index} overlaps the staged certified merge batch; anchors must be control-only"
                        )));
                    }
                    if !seen_entrypoints.insert(*entrypoint_hash)
                        || !seen_signed_transactions.insert(reservation.signed_transaction_hash)
                        || !seen_reservations.insert(reservation.digest())
                        || Hash::from(entrypoint.hash()) != *entrypoint_hash
                    {
                        return Err(Self::execution_context_error(format!(
                            "autonomous lane payload envelope {index} repeats or corrupts an entrypoint, transaction, or reservation identity"
                        )));
                    }
                }
            }
            Ok(())
        }

        fn validate_execution_context_with_state(
            block: &SignedBlock,
            topology: &Topology,
            chain_id: &ChainId,
            state: &impl StateReadOnly,
            validation_profile: ConsensusValidationProfile,
        ) -> Result<(), BlockValidationError> {
            let bundle = Self::validate_execution_context_header(block)?;
            let context_required = validation_profile.require_execution_context()
                && !block.header().is_genesis()
                && block.external_entrypoint_count() != 0;
            let Some(bundle) = bundle else {
                return if context_required {
                    Err(Self::execution_context_error(
                        "missing execution context for external entrypoints",
                    ))
                } else {
                    Ok(())
                };
            };

            Self::validate_execution_context_alignment(block, bundle)?;
            Self::validate_execution_context_merge_reference(
                block,
                chain_id,
                state,
                bundle,
                &validation_profile,
            )?;
            Self::validate_execution_context_lane_payload_ownerships(
                block, topology, state, bundle,
            )?;
            Self::validate_execution_context_lane_payload_artifacts(block, state, bundle)?;
            Self::validate_execution_context_autonomous_lane_payloads(
                block,
                topology,
                chain_id,
                state,
                bundle,
                validation_profile.clone(),
            )?;
            if !validation_profile.validate_execution_routes() || block.header().is_genesis() {
                return Ok(());
            }

            let expected_native_amx_context = validation_profile
                .v2_context()
                .map(|context| {
                    if context.height != block.header().height().get() {
                        return Err(Self::execution_context_error(format!(
                            "Sumeragi v2 height-context mismatch: expected body height {}, got {}",
                            context.height,
                            block.header().height().get()
                        )));
                    }
                    Ok(ExpectedNativeAmxV2Context {
                        round: iroha_data_model::block::consensus_v2::ConsensusRound {
                            context_id: context.context_id,
                            height: context.height,
                            // The immutable block header commits the creation
                            // view. A later locked re-proposal keeps these exact
                            // bytes and therefore keeps this origin view.
                            view: block.header().view_change_index(),
                        },
                        epoch: context.epoch,
                    })
                })
                .transpose()?;
            let nexus = state.nexus();
            for (idx, (entrypoint, context)) in block
                .external_entrypoints_cloned()
                .zip(bundle.external.iter())
                .enumerate()
            {
                let committed_decision =
                    crate::queue::RoutingDecision::new(context.lane_id, context.dataspace_id);
                resolve_routing_decision(
                    committed_decision,
                    &nexus.lane_catalog,
                    &nexus.dataspace_catalog,
                )
                .map_err(|err| {
                    Self::execution_context_error(format!(
                        "execution context route cannot be resolved at index {idx}: {err}"
                    ))
                })?;

                let accepted = crate::tx::AcceptedTransaction::new_unchecked_entrypoint(
                    Cow::Owned(entrypoint.clone()),
                );
                let routing_ledger_time_ms =
                    u64::try_from(block.header().creation_time().as_millis()).unwrap_or(u64::MAX);
                let routing_authority_height = context
                    .native_amx_receipt
                    .as_ref()
                    .map_or(block.header().height().get(), |receipt| {
                        receipt.authority_context_height
                    });
                let plan = evaluate_policy_plan_with_nexus_and_world_at_block_height(
                    nexus,
                    &accepted,
                    state.world(),
                    routing_ledger_time_ms,
                    routing_authority_height,
                )
                .map_err(|err| {
                    Self::execution_context_error(format!(
                        "execution context routing cannot be resolved at index {idx}: {err}"
                    ))
                })?;
                let decision = plan.coordinator_route();
                let derived_decision =
                    crate::queue::RoutingDecision::new(decision.lane_id, decision.dataspace_id);
                if derived_decision != committed_decision {
                    return Err(Self::execution_context_error(format!(
                        "execution context routing mismatch at index {idx}: expected lane {} dataspace {}, got lane {} dataspace {}",
                        decision.lane_id.as_u32(),
                        decision.dataspace_id.as_u64(),
                        context.lane_id.as_u32(),
                        context.dataspace_id.as_u64(),
                    )));
                }
                if context.routing_plan_digest != plan.digest() {
                    return Err(Self::execution_context_error(format!(
                        "execution context routing plan digest mismatch at index {idx}: expected {}, got {}",
                        plan.digest(),
                        context.routing_plan_digest,
                    )));
                }
                let expected_legs = crate::queue::execution_context_legs_for_routing_plan(&plan);
                if context.routing_plan_legs != expected_legs {
                    return Err(Self::execution_context_error(format!(
                        "execution context routing plan legs mismatch at index {idx}"
                    )));
                }
                match (&plan, context.native_amx_receipt.as_ref()) {
                    (crate::queue::RoutingPlan::NativeAmx(_), Some(receipt)) => {
                        let Some(source_tx) = Self::signed_transaction_from_entrypoint(&entrypoint)
                        else {
                            return Err(Self::execution_context_error(format!(
                                "native AMX receipt at index {idx} is not attached to a signed transaction"
                            )));
                        };
                        let mut expected_source_id = [0u8; iroha_crypto::Hash::LENGTH];
                        expected_source_id.copy_from_slice(source_tx.hash().as_ref());
                        let expected_chain_id_hash =
                            Hash::new(chain_id.clone().into_inner().as_bytes());
                        let entrypoint_untyped = Hash::from(context.entrypoint_hash);
                        let mut matching_ownerships =
                            bundle.lane_payload_ownerships.iter().filter(|ownership| {
                                ownership.lane_id == context.lane_id
                                    && ownership.dataspace_id == context.dataspace_id
                                    && ownership.proposal_height == receipt.authority_context_height
                                    && ownership
                                        .accepted_transaction_hashes
                                        .iter()
                                        .any(|hash| *hash == entrypoint_untyped)
                            });
                        let Some(coordinator_ownership) = matching_ownerships.next() else {
                            return Err(Self::execution_context_error(format!(
                                "native AMX receipt at index {idx} has no coordinator lane ownership"
                            )));
                        };
                        if matching_ownerships.next().is_some() {
                            return Err(Self::execution_context_error(format!(
                                "native AMX receipt at index {idx} matches multiple coordinator lane ownerships"
                            )));
                        }
                        let coordinator_proposal =
                            native_amx_coordinator_proposal_from_ownership(coordinator_ownership)
                                .map_err(|err| {
                                Self::execution_context_error(format!(
                                    "native AMX coordinator ownership invalid at index {idx}: {err}"
                                ))
                            })?;
                        validate_native_amx_receipt_against_plan(
                            receipt,
                            &coordinator_proposal,
                            context.entrypoint_hash,
                            &plan,
                            expected_source_id,
                            expected_chain_id_hash,
                            &nexus.dataspace_catalog,
                            state,
                            expected_native_amx_context,
                        )
                        .map_err(|err| {
                            Self::execution_context_error(format!(
                                "native AMX receipt invalid at index {idx}: {err}"
                            ))
                        })?;
                    }
                    (crate::queue::RoutingPlan::NativeAmx(_), None) => {
                        return Err(Self::execution_context_error(format!(
                            "native AMX receipt missing at index {idx}"
                        )));
                    }
                    (_, Some(_)) => {
                        return Err(Self::execution_context_error(format!(
                            "native AMX receipt attached to single-route context at index {idx}"
                        )));
                    }
                    (_, None) => {}
                }
            }

            Self::validate_native_amx_participant_groups(bundle)?;

            Ok(())
        }

        pub(super) fn validate_native_amx_participant_groups(
            bundle: &BlockExecutionContextBundle,
        ) -> Result<(), BlockValidationError> {
            type ParticipantGroup = (
                LaneBlockProposalV1,
                LaneBlockCommitment,
                HashOf<LaneBlockCommitment>,
                Vec<(u64, Hash, [u8; Hash::LENGTH])>,
            );

            // Single-route ownership replay was already validated and has no AMX group.
            if bundle
                .external
                .iter()
                .all(|context| context.native_amx_receipt.is_none())
            {
                return Ok(());
            }

            let coordinator_proposals = bundle
                .lane_payload_ownerships
                .iter()
                .map(native_amx_coordinator_proposal_from_ownership)
                .collect::<std::result::Result<Vec<_>, _>>()
                .map_err(|error| {
                    Self::execution_context_error(format!(
                        "native AMX executable coordinator inventory is invalid: {error}"
                    ))
                })?;
            let mut groups = BTreeMap::<(LaneId, DataSpaceId, Hash, u64), ParticipantGroup>::new();
            for (index, context) in bundle.external.iter().enumerate() {
                let Some(receipt) = context.native_amx_receipt.as_ref() else {
                    continue;
                };
                let entrypoint_index = u64::try_from(index).map_err(|_| {
                    Self::execution_context_error(
                        "native AMX participant entrypoint index exceeds the canonical u64 range",
                    )
                })?;
                let entrypoint_hash = Hash::from(context.entrypoint_hash);
                for leg in &receipt.legs {
                    // The coordinator proposal was authenticated with executable ownership;
                    // group only remote participant controls here.
                    match crate::native_amx::native_amx_participant_application_role(receipt, leg) {
                        Ok(crate::native_amx::NativeAmxParticipantApplicationRole::Coordinator) => {
                            continue;
                        }
                        Ok(
                            crate::native_amx::NativeAmxParticipantApplicationRole::SeparateParticipant,
                        ) => {}
                        Err(error) => {
                            return Err(Self::execution_context_error(format!(
                                "native AMX participant application identity is invalid at index {index}: {error}"
                            )));
                        }
                    }
                    let descriptor = &leg.participant_proposal.descriptor;
                    let key = (
                        descriptor.lane_id,
                        descriptor.dataspace_id,
                        descriptor.lane_incarnation,
                        descriptor.lane_block_height,
                    );
                    if let Some((proposal, settlement, settlement_hash, members)) =
                        groups.get_mut(&key)
                    {
                        if proposal != &leg.participant_proposal
                            || settlement != &leg.participant_settlement
                            || *settlement_hash != leg.participant_settlement_hash
                        {
                            return Err(Self::execution_context_error(format!(
                                "native AMX participant lane {} dataspace {} height {} carries conflicting grouped control evidence",
                                descriptor.lane_id.as_u32(),
                                descriptor.dataspace_id.as_u64(),
                                descriptor.lane_block_height,
                            )));
                        }
                        if members.iter().any(|(member_index, _, source_id)| {
                            *member_index == entrypoint_index || *source_id == receipt.source_id
                        }) {
                            return Err(Self::execution_context_error(format!(
                                "native AMX participant lane {} dataspace {} height {} repeats a grouped block member",
                                descriptor.lane_id.as_u32(),
                                descriptor.dataspace_id.as_u64(),
                                descriptor.lane_block_height,
                            )));
                        }
                        members.push((entrypoint_index, entrypoint_hash, receipt.source_id));
                    } else {
                        groups.insert(
                            key,
                            (
                                leg.participant_proposal.clone(),
                                leg.participant_settlement.clone(),
                                leg.participant_settlement_hash,
                                vec![(entrypoint_index, entrypoint_hash, receipt.source_id)],
                            ),
                        );
                    }
                }
            }

            for (
                (lane_id, dataspace_id, _, lane_block_height),
                (proposal, settlement, _, mut members),
            ) in groups
            {
                members.sort_by_key(|(index, _, _)| *index);
                let member_indices = members
                    .iter()
                    .map(|(index, _, _)| *index)
                    .collect::<Vec<_>>();
                let member_hashes = members.iter().map(|(_, hash, _)| *hash).collect::<Vec<_>>();
                let member_sources = members
                    .iter()
                    .map(|(_, _, source_id)| *source_id)
                    .collect::<Vec<_>>();
                let settlement_sources = settlement
                    .receipts
                    .iter()
                    .map(|receipt| receipt.source_id)
                    .collect::<Vec<_>>();
                let proposal_members_are_exact = member_indices
                    == proposal.descriptor.accepted_candidate_indices
                    && member_hashes == proposal.descriptor.accepted_transaction_hashes;
                let proposal_is_executable_anchor = coordinator_proposals
                    .iter()
                    .any(|coordinator| coordinator == &proposal);
                if member_sources != settlement_sources
                    || (!proposal_members_are_exact && !proposal_is_executable_anchor)
                {
                    return Err(Self::execution_context_error(format!(
                        "native AMX participant lane {} dataspace {} height {} does not exactly cover its grouped block members or match an executable coordinator anchor",
                        lane_id.as_u32(),
                        dataspace_id.as_u64(),
                        lane_block_height,
                    )));
                }
            }
            Ok(())
        }

        fn valid_embedded_execution_context(
            block: &SignedBlock,
        ) -> Option<&BlockExecutionContextBundle> {
            let bundle = match Self::validate_execution_context_header(block) {
                Ok(Some(bundle)) => bundle,
                Ok(None) => return None,
                Err(error) => {
                    warn!(%error, "ignoring invalid embedded execution context during unchecked execution");
                    return None;
                }
            };
            if let Err(error) = Self::validate_execution_context_alignment(block, bundle) {
                warn!(%error, "ignoring misaligned embedded execution context during unchecked execution");
                return None;
            }
            Some(bundle)
        }

        fn embedded_routing_decisions_for_signed_transactions(
            block: &SignedBlock,
            tx_count: usize,
        ) -> Option<Vec<crate::queue::RoutingDecision>> {
            let bundle = Self::valid_embedded_execution_context(block)?;
            let decisions = block
                .external_entrypoints_cloned()
                .zip(bundle.external.iter())
                .filter_map(|(entrypoint, context)| {
                    matches!(entrypoint, TransactionEntrypoint::External(_)).then(|| {
                        crate::queue::RoutingDecision::new(context.lane_id, context.dataspace_id)
                    })
                })
                .collect::<Vec<_>>();
            (decisions.len() == tx_count).then_some(decisions)
        }

        fn embedded_routing_decisions_for_entrypoints(
            block: &SignedBlock,
            entrypoint_count: usize,
        ) -> Option<Vec<crate::queue::RoutingDecision>> {
            let bundle = Self::valid_embedded_execution_context(block)?;
            let decisions = bundle
                .external
                .iter()
                .map(|context| {
                    crate::queue::RoutingDecision::new(context.lane_id, context.dataspace_id)
                })
                .collect::<Vec<_>>();
            (decisions.len() == entrypoint_count).then_some(decisions)
        }

        fn committed_heights_for_prepared_transactions(
            prepared_txs: &[PreparedBlockTransaction],
            transactions: &impl TransactionsReadOnly,
        ) -> Vec<Option<NonZeroUsize>> {
            prepared_txs
                .iter()
                .map(|prepared| transactions.get(&prepared.metadata.signed_hash))
                .collect()
        }

        fn signed_transaction_from_entrypoint(
            entrypoint: &TransactionEntrypoint,
        ) -> Option<&SignedTransaction> {
            match entrypoint {
                TransactionEntrypoint::External(tx) => Some(tx),
                TransactionEntrypoint::SealedReveal(reveal) => Some(reveal.signed_transaction()),
                TransactionEntrypoint::SealedCommitment(_)
                | TransactionEntrypoint::PrivateKaigi(_)
                | TransactionEntrypoint::Time(_) => None,
            }
        }

        fn collect_external_signed_transactions(block: &SignedBlock) -> Vec<&SignedTransaction> {
            if let Some(entries) = block.external_entrypoints_slice() {
                entries
                    .iter()
                    .filter_map(Self::signed_transaction_from_entrypoint)
                    .collect()
            } else {
                block.transactions_vec().iter().collect()
            }
        }

        pub(crate) fn sequential_entrypoints_for_live_execution(
            block: &SignedBlock,
        ) -> Option<Vec<TransactionEntrypoint>> {
            if let Some(entrypoints) = block.external_entrypoints_slice() {
                let needs_sequential = entrypoints
                    .iter()
                    .any(|entrypoint| !matches!(entrypoint, TransactionEntrypoint::External(_)));
                return needs_sequential.then(|| entrypoints.to_vec());
            }

            None
        }

        fn prepare_external_transactions(block: &SignedBlock) -> Vec<PreparedBlockTransaction> {
            Self::collect_external_signed_transactions(block)
                .into_iter()
                .map(|tx| PreparedBlockTransaction {
                    metadata: crate::tx::AcceptedTransaction::prepare_signed_metadata(tx),
                })
                .collect()
        }

        #[cfg(feature = "bls")]
        #[allow(clippy::too_many_lines)]
        fn precheck_bls_transaction_signatures(
            signed_txs: &[&SignedTransaction],
            prepared_txs: &[PreparedBlockTransaction],
            cap: usize,
            prechecked_signature_results: &mut [Option<Result<(), SignatureVerificationFail>>],
            metrics: MetricsRef<'_>,
            lane_id: LaneId,
        ) {
            #[derive(Clone)]
            struct BlsItem {
                idx: usize,
                pk: iroha_crypto::PublicKey,
                pk_bytes: Vec<u8>,
                pop: Option<Vec<u8>>,
                msg: [u8; 32],
                sig: Vec<u8>,
            }

            static BLS_POP_KEY: LazyLock<iroha_data_model::name::Name> =
                LazyLock::new(|| "bls_pop".parse().expect("valid metadata key"));
            static BLS_POP_SMALL_KEY: LazyLock<iroha_data_model::name::Name> =
                LazyLock::new(|| "bls_pop_small".parse().expect("valid metadata key"));

            let mut all_normal_have_pop = true;
            let mut all_small_have_pop = true;
            let mut items_normal: Vec<BlsItem> = Vec::new();
            let mut items_small: Vec<BlsItem> = Vec::new();
            for (idx, (tx, prepared)) in signed_txs.iter().zip(prepared_txs.iter()).enumerate() {
                let AccountController::Single(signatory) = tx.authority().controller() else {
                    continue;
                };
                let Ok((algorithm, pk_bytes)) = signatory.try_to_bytes() else {
                    continue;
                };
                let small = match algorithm {
                    iroha_crypto::Algorithm::BlsNormal => false,
                    iroha_crypto::Algorithm::BlsSmall => true,
                    _ => continue,
                };
                let h = prepared.metadata.payload_hash;
                let mut msg = [0_u8; 32];
                msg.copy_from_slice(h.as_ref());
                let sig = tx.signature().payload().payload().to_vec();
                let mut pop = None;
                if small {
                    if let Some(pop_bytes) =
                        bls_small_pop_from_metadata(tx.metadata(), &BLS_POP_SMALL_KEY)
                    {
                        if iroha_crypto::bls_small_pop_verify(signatory, &pop_bytes).is_ok() {
                            pop = Some(pop_bytes);
                        } else {
                            all_small_have_pop = false;
                        }
                    } else {
                        all_small_have_pop = false;
                    }
                } else if let Some(pop_bytes) = bls_pop_from_metadata(tx.metadata(), &BLS_POP_KEY) {
                    if iroha_crypto::bls_normal_pop_verify(signatory, &pop_bytes).is_ok() {
                        pop = Some(pop_bytes);
                    } else {
                        all_normal_have_pop = false;
                    }
                } else {
                    all_normal_have_pop = false;
                }
                let item = BlsItem {
                    idx,
                    pk: signatory.clone(),
                    pk_bytes: pk_bytes.to_vec(),
                    pop,
                    msg,
                    sig,
                };
                if small {
                    items_small.push(item);
                } else {
                    items_normal.push(item);
                }
            }

            #[cfg(feature = "telemetry")]
            let mut same_msg_agg = 0_u64;
            #[cfg(feature = "telemetry")]
            let mut multi_msg_agg = 0_u64;
            #[cfg(feature = "telemetry")]
            let mut deterministic = 0_u64;

            #[cfg(feature = "telemetry")]
            let record_result = |same_message: bool, success: bool| {
                if let Some(metrics) = metrics {
                    metrics.inc_pipeline_sig_bls_result(lane_id, same_message, success);
                }
            };

            let mut verify_set = |items: &[BlsItem], small: bool| {
                if items.is_empty() {
                    return;
                }
                let mut groups: BTreeMap<[u8; 32], Vec<&BlsItem>> = BTreeMap::new();
                for item in items {
                    groups.entry(item.msg).or_default().push(item);
                }
                let mut singletons: Vec<&BlsItem> = Vec::new();
                for group in groups.values() {
                    if group.len() == 1 {
                        singletons.push(group[0]);
                        continue;
                    }
                    let Some(pops) = group
                        .iter()
                        .map(|item| item.pop.as_ref().map(Vec::as_slice))
                        .collect::<Option<Vec<_>>>()
                    else {
                        return;
                    };
                    let msg = group[0].msg.as_slice();
                    let sigs: Vec<&[u8]> = group.iter().map(|item| item.sig.as_slice()).collect();
                    let pks: Vec<&iroha_crypto::PublicKey> =
                        group.iter().map(|item| &item.pk).collect();
                    let ok = if small {
                        iroha_crypto::bls_small_verify_aggregate_same_message(
                            msg, &sigs, &pks, &pops,
                        )
                        .is_ok()
                    } else {
                        iroha_crypto::bls_normal_verify_aggregate_same_message(
                            msg, &sigs, &pks, &pops,
                        )
                        .is_ok()
                    };
                    #[cfg(feature = "telemetry")]
                    {
                        same_msg_agg = same_msg_agg.saturating_add(1);
                        record_result(true, ok);
                    }
                    if ok {
                        for item in group {
                            prechecked_signature_results[item.idx] = Some(Ok(()));
                        }
                    } else {
                        for item in group {
                            prechecked_signature_results[item.idx] = Some(
                                crate::tx::AcceptedTransaction::signature_verification_result(
                                    signed_txs[item.idx],
                                ),
                            );
                        }
                    }
                }
                if !singletons.is_empty() {
                    let msgs: Vec<&[u8]> =
                        singletons.iter().map(|item| item.msg.as_slice()).collect();
                    let sigs: Vec<&[u8]> =
                        singletons.iter().map(|item| item.sig.as_slice()).collect();
                    let pks: Vec<&[u8]> = singletons
                        .iter()
                        .map(|item| item.pk_bytes.as_slice())
                        .collect();
                    let ok = if small {
                        iroha_crypto::bls_small_verify_aggregate_multi_message(&msgs, &sigs, &pks)
                            .is_ok()
                    } else {
                        iroha_crypto::bls_normal_verify_aggregate_multi_message(&msgs, &sigs, &pks)
                            .is_ok()
                    };
                    #[cfg(feature = "telemetry")]
                    {
                        multi_msg_agg = multi_msg_agg.saturating_add(1);
                        record_result(false, ok);
                    }
                    if ok {
                        for item in singletons {
                            prechecked_signature_results[item.idx] = Some(Ok(()));
                        }
                    } else {
                        for item in singletons {
                            prechecked_signature_results[item.idx] = Some(
                                crate::tx::AcceptedTransaction::signature_verification_result(
                                    signed_txs[item.idx],
                                ),
                            );
                        }
                    }
                }
            };

            if cap > 0 {
                if all_normal_have_pop {
                    for chunk in items_normal.chunks(cap) {
                        verify_set(chunk, false);
                    }
                } else {
                    #[cfg(feature = "telemetry")]
                    {
                        deterministic = deterministic
                            .saturating_add(u64::try_from(items_normal.len()).unwrap_or(u64::MAX));
                    }
                }
                if all_small_have_pop {
                    for chunk in items_small.chunks(cap) {
                        verify_set(chunk, true);
                    }
                } else {
                    #[cfg(feature = "telemetry")]
                    {
                        deterministic = deterministic
                            .saturating_add(u64::try_from(items_small.len()).unwrap_or(u64::MAX));
                    }
                }
            } else {
                #[cfg(feature = "telemetry")]
                {
                    let item_count = items_normal.len().saturating_add(items_small.len());
                    deterministic =
                        deterministic.saturating_add(u64::try_from(item_count).unwrap_or(u64::MAX));
                }
            }

            #[cfg(feature = "telemetry")]
            if let Some(metrics) = metrics {
                metrics.set_pipeline_sig_bls_counts(
                    lane_id,
                    same_msg_agg,
                    multi_msg_agg,
                    deterministic,
                );
            }
            #[cfg(not(feature = "telemetry"))]
            let _ = (metrics, lane_id);
        }

        /// Static checks that do not require holding a state view.
        #[allow(
            clippy::too_many_arguments,
            clippy::too_many_lines,
            clippy::explicit_iter_loop,
            clippy::collapsible_else_if,
            clippy::items_after_statements,
            clippy::option_if_let_else,
            clippy::manual_flatten
        )]
        fn validate_static_with_snapshot(
            block: &SignedBlock,
            chain_id: &ChainId,
            genesis_account: &AccountId,
            static_data: &StaticValidationData,
            committed_heights: &[Option<NonZeroUsize>],
            prepared_txs: &[PreparedBlockTransaction],
            _metrics: MetricsRef<'_>,
        ) -> Result<(), BlockValidationError> {
            let _ = static_data.aggregate_lane;

            let max_clock_drift = static_data.max_clock_drift;
            let tx_params = static_data.tx_params;
            let expected_block_height = static_data.expected_block_height;
            let pipeline_cfg = &static_data.pipeline_cfg;
            let crypto_cfg = &static_data.crypto_cfg;
            let block_creation_time = block.header().creation_time();
            debug_assert_eq!(
                committed_heights.len(),
                prepared_txs.len(),
                "committed-height snapshot must align with block transaction list",
            );
            if committed_heights.len() != prepared_txs.len() {
                return Err(BlockValidationError::MerkleRootMismatch);
            }
            let signed_txs = Self::collect_external_signed_transactions(block);
            debug_assert_eq!(
                signed_txs.len(),
                prepared_txs.len(),
                "prepared metadata must align with signed block transactions",
            );
            if signed_txs.len() != prepared_txs.len() {
                return Err(BlockValidationError::MerkleRootMismatch);
            }
            let is_genesis_block = block.header().is_genesis();
            let mut prechecked_signature_results: Vec<
                Option<Result<(), SignatureVerificationFail>>,
            > = vec![None; prepared_txs.len()];
            // Genesis authenticates ordered intents once with its authority signature.
            #[cfg(feature = "bls")]
            if !is_genesis_block {
                Self::precheck_bls_transaction_signatures(
                    &signed_txs,
                    prepared_txs,
                    pipeline_cfg.signature_batch_max_bls,
                    &mut prechecked_signature_results,
                    _metrics,
                    static_data.aggregate_lane,
                );
            }
            let mut seen_hashes: HashSet<HashOf<SignedTransaction>> =
                HashSet::with_capacity(signed_txs.len());
            let mut seen_sealed_commitments =
                HashSet::with_capacity(block.external_entrypoint_count());

            for ((tx, prepared), committed_height) in signed_txs
                .iter()
                .copied()
                .zip(prepared_txs.iter())
                .zip(committed_heights.iter())
            {
                let tx_hash = prepared.metadata.signed_hash;
                // In case of soft-fork transaction is check if it was added at the same height as candidate block.
                if committed_height
                    .as_ref()
                    .is_some_and(|height| height.get() < expected_block_height)
                {
                    return Err(BlockValidationError::HasCommittedTransactions);
                }

                if !seen_hashes.insert(tx_hash) {
                    iroha_logger::error!(
                        %tx_hash,
                        height = %block.header().height(),
                        "duplicate transaction detected during block validation"
                    );
                    return Err(BlockValidationError::DuplicateTransactions);
                }

                if tx.creation_time() >= block_creation_time {
                    return Err(BlockValidationError::TransactionInTheFuture);
                }
            }
            let mut entrypoint_hashes = Vec::with_capacity(block.external_entrypoint_count());
            let mut prepared_signed_idx = 0usize;
            if let Some(external_entrypoints) = block.external_entrypoints_slice() {
                for entrypoint in external_entrypoints {
                    match entrypoint {
                        TransactionEntrypoint::External(_) => {
                            let prepared = prepared_txs
                                .get(prepared_signed_idx)
                                .ok_or(BlockValidationError::MerkleRootMismatch)?;
                            entrypoint_hashes.push(prepared.metadata.entrypoint_hash);
                            prepared_signed_idx = prepared_signed_idx.saturating_add(1);
                        }
                        TransactionEntrypoint::SealedReveal(_) => {
                            let _prepared = prepared_txs
                                .get(prepared_signed_idx)
                                .ok_or(BlockValidationError::MerkleRootMismatch)?;
                            entrypoint_hashes.push(entrypoint.hash());
                            prepared_signed_idx = prepared_signed_idx.saturating_add(1);
                        }
                        TransactionEntrypoint::SealedCommitment(commitment) => {
                            crate::tx::validate_sealed_commitment_stateless(
                                commitment, chain_id, tx_params,
                            )
                            .map_err(BlockValidationError::TransactionAccept)?;
                            if commitment.payload().reveal_after_height
                                <= u64::try_from(expected_block_height).unwrap_or(u64::MAX)
                            {
                                return Err(BlockValidationError::TransactionAccept(
                                    AcceptTransactionFail::TransactionLimit(TransactionLimitError {
                                        reason: "sealed transaction reveal_after_height must be greater than commit height".into(),
                                    }),
                                ));
                            }
                            if !seen_sealed_commitments.insert(*commitment.commitment()) {
                                return Err(BlockValidationError::DuplicateTransactions);
                            }
                            entrypoint_hashes.push(entrypoint.hash());
                        }
                        TransactionEntrypoint::PrivateKaigi(_) => {
                            entrypoint_hashes.push(entrypoint.hash());
                        }
                        TransactionEntrypoint::Time(_) => {
                            return Err(BlockValidationError::TransactionAccept(
                                AcceptTransactionFail::TransactionLimit(TransactionLimitError {
                                    reason: "time entrypoints cannot be embedded as external block entrypoints".into(),
                                }),
                            ));
                        }
                    }
                }
                debug_assert_eq!(
                    prepared_signed_idx,
                    prepared_txs.len(),
                    "signed entrypoint preparation must align with external entries",
                );
            } else {
                entrypoint_hashes.extend(
                    prepared_txs
                        .iter()
                        .map(|prepared| prepared.metadata.entrypoint_hash),
                );
            }

            use rayon::prelude::*;

            let mut ed25519_prechecked = vec![false; prepared_txs.len()];
            let ed25519_batch_cap = pipeline_cfg.signature_batch_max_ed25519;
            if !is_genesis_block && ed25519_batch_cap > 0 {
                struct Ed25519BatchItem {
                    idx: usize,
                }

                fn verify_ed25519_batch_slices<'a>(
                    messages: &[&'a [u8]],
                    signatures: &[&'a [u8]],
                    public_keys: &[iroha_crypto::Ed25519ParsedPublicKey],
                    scratch: &mut iroha_crypto::Ed25519BatchScratch<'a>,
                ) -> Result<(), iroha_crypto::Error> {
                    iroha_crypto::ed25519_verify_batch_preparsed_deterministic_with_scratch(
                        messages,
                        signatures,
                        public_keys,
                        [0; 32],
                        scratch,
                    )
                }

                let mut items = Vec::with_capacity(prepared_txs.len());
                let mut messages = Vec::with_capacity(prepared_txs.len());
                let mut signatures = Vec::with_capacity(prepared_txs.len());
                let mut public_keys = Vec::with_capacity(prepared_txs.len());
                let mut scratch = iroha_crypto::Ed25519BatchScratch::default();
                for (idx, (tx, prepared)) in signed_txs
                    .iter()
                    .copied()
                    .zip(prepared_txs.iter())
                    .enumerate()
                {
                    let signature = tx.signature().payload().payload();
                    if ed25519_prechecked[idx] {
                        continue;
                    }
                    if signature.len() != crate::tx::ED25519_SIGNATURE_LENGTH {
                        continue;
                    }
                    let Some(public_key) = prepared.metadata.single_ed25519_key else {
                        continue;
                    };
                    items.push(Ed25519BatchItem { idx });
                    messages.push(prepared.metadata.payload_hash.as_ref().as_slice());
                    signatures.push(signature);
                    public_keys.push(public_key);
                }

                let signature_error = |tx: &SignedTransaction, detail: String| {
                    BlockValidationError::TransactionAccept(
                        AcceptTransactionFail::SignatureVerification(
                            SignatureVerificationFail::new(
                                tx.signature().clone(),
                                SignatureRejectionCode::InvalidSignature,
                                detail,
                            ),
                        ),
                    )
                };

                for range_start in (0..items.len()).step_by(ed25519_batch_cap) {
                    let range_end = range_start
                        .saturating_add(ed25519_batch_cap)
                        .min(items.len());
                    let messages = &messages[range_start..range_end];
                    let signatures = &signatures[range_start..range_end];
                    let public_keys = &public_keys[range_start..range_end];
                    if let Err(err) =
                        verify_ed25519_batch_slices(messages, signatures, public_keys, &mut scratch)
                    {
                        if let Some((relative_idx, detail)) =
                            iroha_crypto::ed25519_first_bad_preparsed_deterministic_with_scratch(
                                messages,
                                signatures,
                                public_keys,
                                [0; 32],
                                &mut scratch,
                            )
                        {
                            let idx = items[range_start + relative_idx].idx;
                            return Err(signature_error(signed_txs[idx], detail));
                        }
                        let idx = items.get(range_start).map_or(0, |item| item.idx);
                        return Err(signature_error(signed_txs[idx], err.to_string()));
                    }
                    for item in &items[range_start..range_end] {
                        ed25519_prechecked[item.idx] = true;
                    }
                }
            }
            let validate_tx = |(idx, (tx, prepared)): (
                usize,
                (&SignedTransaction, &PreparedBlockTransaction),
            )|
             -> Option<BlockValidationError> {
                let prechecked_signature_result = prechecked_signature_results
                    .get(idx)
                    .and_then(|result| result.as_ref().cloned());
                if is_genesis_block {
                    if let Some(Err(fail)) = prechecked_signature_result {
                        return Some(BlockValidationError::TransactionAccept(
                            AcceptTransactionFail::SignatureVerification(fail),
                        ));
                    }
                    return AcceptedTransaction::validate_genesis_with_now(
                        tx,
                        chain_id,
                        max_clock_drift,
                        genesis_account,
                        crypto_cfg.as_ref(),
                        block_creation_time,
                    )
                    .err()
                    .map(BlockValidationError::TransactionAccept);
                }

                let stateless = if let Some(prechecked_signature_result) =
                    prechecked_signature_result
                {
                    AcceptedTransaction::validate_with_now_with_signature_result_and_prepared_metadata(
                            tx,
                            chain_id,
                            max_clock_drift,
                            tx_params,
                            crypto_cfg.as_ref(),
                            block_creation_time,
                            Some(prechecked_signature_result),
                            &prepared.metadata,
                        )
                } else if ed25519_prechecked[idx] {
                    AcceptedTransaction::validate_with_now_after_single_ed25519_precheck_and_prepared_metadata(
                            tx,
                            chain_id,
                            max_clock_drift,
                            tx_params,
                            crypto_cfg.as_ref(),
                            block_creation_time,
                            &prepared.metadata,
                        )
                } else {
                    AcceptedTransaction::validate_with_now_and_prepared_metadata(
                        tx,
                        chain_id,
                        max_clock_drift,
                        tx_params,
                        crypto_cfg.as_ref(),
                        block_creation_time,
                        &prepared.metadata,
                    )
                };
                stateless.err().map(BlockValidationError::TransactionAccept)
            };

            let static_pool = static_data.pipeline_parallelism.pool();
            let use_parallel = static_pool.is_some() && prepared_txs.len() > 1;
            let tx_errors: Vec<Option<BlockValidationError>> = if use_parallel {
                static_pool
                    .as_ref()
                    .expect("parallel validation requires a configured pipeline pool")
                    .install(|| {
                        signed_txs
                            .par_iter()
                            .copied()
                            .zip(prepared_txs.par_iter())
                            .enumerate()
                            .map(validate_tx)
                            .collect()
                    })
            } else {
                signed_txs
                    .iter()
                    .copied()
                    .zip(prepared_txs.iter())
                    .enumerate()
                    .map(validate_tx)
                    .collect()
            };
            for maybe_err in tx_errors {
                if let Some(err) = maybe_err {
                    return Err(err);
                }
            }

            let expected_merkle_root = if let Some(pool) = static_pool.as_ref() {
                pool.install(|| {
                    let merkle_tree: MerkleTree<TransactionEntrypoint> =
                        MerkleTree::from_typed_leaves_parallel(entrypoint_hashes);
                    merkle_tree.root()
                })
            } else {
                let merkle_tree: MerkleTree<TransactionEntrypoint> =
                    entrypoint_hashes.into_iter().collect();
                merkle_tree.root()
            };
            let actual_merkle_root = block.header().merkle_root();

            if expected_merkle_root != actual_merkle_root {
                return Err(BlockValidationError::MerkleRootMismatch);
            }

            Ok(())
        }

        /// All static checks of the block.
        #[allow(
            clippy::too_many_arguments,
            clippy::too_many_lines,
            clippy::explicit_iter_loop,
            clippy::collapsible_else_if
        )]
        fn validate_static(
            block: &SignedBlock,
            topology: &Topology,
            chain_id: &ChainId,
            genesis_account: &AccountId,
            state: &StateBlock<'_>,
            soft_fork: bool,
            time_source: &TimeSource,
        ) -> Result<(), BlockValidationError> {
            let static_data = Self::validate_static_state_dependent(
                block,
                topology,
                chain_id,
                genesis_account,
                state,
                soft_fork,
                time_source,
                false,
                ConsensusValidationProfile::LegacyLive,
            )?;
            let prepared_txs = Self::prepare_external_transactions(block);
            let committed_heights = Self::committed_heights_for_prepared_transactions(
                &prepared_txs,
                state.transactions(),
            );
            let cache_cap = static_data.pipeline_cfg.stateless_cache_cap;
            let cache_enabled = cache_cap > 0 && !block.header().is_genesis();
            let max_clock_drift_ms = static_data.max_clock_drift.as_millis();
            let cache_context = if cache_enabled {
                Some(StatelessValidationContext::new(
                    chain_id.clone(),
                    u64::try_from(max_clock_drift_ms).unwrap_or(u64::MAX),
                    static_data.tx_params,
                    static_data.crypto_cfg.allowed_signing.clone(),
                ))
            } else {
                None
            };
            #[cfg(feature = "telemetry")]
            let metrics = Some(state.metrics());
            #[cfg(not(feature = "telemetry"))]
            let metrics = ();
            Self::validate_static_with_snapshot(
                block,
                chain_id,
                genesis_account,
                &static_data,
                &committed_heights,
                &prepared_txs,
                metrics,
            )?;
            if let Some(context) = cache_context {
                let mut cache = state.stateless_validation_cache().lock();
                cache.set_cap(cache_cap);
                cache.ensure_context(context);
                for (tx, prepared) in Self::collect_external_signed_transactions(block)
                    .into_iter()
                    .zip(prepared_txs.iter())
                {
                    let expires_at_ms = tx
                        .time_to_live()
                        .and_then(|ttl| tx.creation_time().checked_add(ttl))
                        .map(|expires_at| expires_at.as_millis());
                    let not_before_ms = tx
                        .creation_time()
                        .as_millis()
                        .saturating_sub(max_clock_drift_ms);
                    cache.insert_ok(prepared.metadata.signed_hash, expires_at_ms, not_before_ms);
                }
            }
            Ok(())
        }

        /// Drain transaction-scoped settlement evidence, bind every record to the
        /// transaction's exact route and lane-payload coordinate, and publish the
        /// resulting commitments. Both the DAG and live-sequential execution paths
        /// must pass through this function so neither path can silently strand
        /// consensus evidence in `StateBlock`.
        #[allow(clippy::too_many_lines)]
        fn finalize_lane_settlement_evidence(
            block: &SignedBlock,
            state_block: &mut StateBlock<'_>,
            routed_transactions: &[(HashOf<SignedTransaction>, crate::queue::RoutingDecision)],
            lane_summaries: &BTreeMap<LaneId, LaneSummary>,
        ) -> Result<Vec<LaneBlockCommitment>, BlockValidationError> {
            let mut native_amx_receipts_by_hash = BTreeMap::new();
            if let Some(bundle) = block.execution_context() {
                for (entrypoint, context) in block
                    .external_entrypoints_cloned()
                    .zip(bundle.external.iter())
                {
                    let Some(receipt) = context.native_amx_receipt.clone() else {
                        continue;
                    };
                    let Some(signed) = Self::signed_transaction_from_entrypoint(&entrypoint) else {
                        return Err(Self::execution_context_error(
                            "native AMX receipt is attached to an entrypoint without a signed transaction",
                        ));
                    };
                    let tx_hash = signed.hash();
                    if native_amx_receipts_by_hash
                        .insert(tx_hash, receipt)
                        .is_some()
                    {
                        return Err(Self::execution_context_error(format!(
                            "duplicate native AMX receipt for routed transaction {tx_hash}"
                        )));
                    }
                }
            }

            let mut lane_payload_coordinates = BTreeMap::new();
            if let Some(bundle) = block.execution_context() {
                for (ownership_idx, ownership) in bundle.lane_payload_ownerships.iter().enumerate()
                {
                    let lane_block_descriptor_hash = ownership
                        .lane_block_descriptor_hash
                        .ok_or_else(|| {
                            Self::execution_context_error(format!(
                                "lane payload ownership {ownership_idx} has no descriptor hash during settlement finalization"
                            ))
                        })?;
                    let previous = lane_payload_coordinates.insert(
                        (ownership.lane_id, ownership.dataspace_id),
                        LanePayloadCoordinate {
                            lane_incarnation: ownership.lane_incarnation,
                            lane_block_height: ownership.lane_block_height,
                            lane_block_descriptor_hash,
                        },
                    );
                    if previous.is_some() {
                        return Err(Self::execution_context_error(format!(
                            "duplicate exact lane payload ownership for lane {} dataspace {} during settlement finalization",
                            ownership.lane_id.as_u32(),
                            ownership.dataspace_id.as_u64()
                        )));
                    }
                }
            }

            let mut pending_settlements = state_block.drain_settlement_records();
            let mut pending_nexus_fee_receipts = state_block.drain_nexus_fee_records();
            let mut seen_transactions = BTreeSet::new();
            for (tx_hash, _) in routed_transactions {
                if !seen_transactions.insert(*tx_hash) {
                    return Err(Self::execution_context_error(format!(
                        "duplicate routed transaction {tx_hash} is not canonical"
                    )));
                }
            }
            let nexus_fee_receipts_active = state_block.nexus.fees.settlement_mode
                == iroha_config::parameters::actual::NexusFeeSettlementMode::LaneRelayBurn;
            let mut lane_settlement_builders: BTreeMap<
                (LaneId, DataSpaceId),
                LaneSettlementBuilder,
            > = BTreeMap::new();
            for (tx_hash, decision) in routed_transactions {
                let mut counted_settlement_tx = false;
                if let Some(record) = pending_settlements.remove(tx_hash) {
                    lane_payload_coordinates
                        .get(&(decision.lane_id, decision.dataspace_id))
                        .ok_or_else(|| {
                            Self::execution_context_error(format!(
                                "settled lane {} dataspace {} has no exact lane payload ownership",
                                decision.lane_id.as_u32(),
                                decision.dataspace_id.as_u64()
                            ))
                        })?;
                    let builder = lane_settlement_builders
                        .entry((decision.lane_id, decision.dataspace_id))
                        .or_default();
                    builder.tx_count = builder.tx_count.saturating_add(1);
                    counted_settlement_tx = true;
                    builder.total_local_amount = builder
                        .total_local_amount
                        .try_add(&record.local_amount)
                        .map_err(|error| {
                            Self::execution_context_error(format!(
                                "lane settlement local total overflow: {error}"
                            ))
                        })?;
                    builder.total_xor_due = builder
                        .total_xor_due
                        .try_add(&record.xor_due)
                        .map_err(|error| {
                            Self::execution_context_error(format!(
                                "lane settlement XOR due total overflow: {error}"
                            ))
                        })?;
                    builder.total_xor_after_haircut = builder
                        .total_xor_after_haircut
                        .try_add(&record.xor_after_haircut)
                        .map_err(|error| {
                            Self::execution_context_error(format!(
                                "lane settlement post-haircut total overflow: {error}"
                            ))
                        })?;
                    builder.total_xor_variance = builder
                        .total_xor_variance
                        .try_add(&record.xor_variance)
                        .map_err(|error| {
                            Self::execution_context_error(format!(
                                "lane settlement variance total overflow: {error}"
                            ))
                        })?;
                    builder
                        .source_counts
                        .entry(record.asset_definition_id.clone())
                        .and_modify(|count| *count = count.saturating_add(1))
                        .or_insert(1);
                    let evidence = SwapEvidence {
                        epsilon_bps: record.epsilon_bps,
                        twap_window_seconds: record.twap_window_seconds,
                        liquidity_profile: record.liquidity_profile,
                        twap_local_per_xor: record.twap_local_per_xor.clone(),
                        volatility_bucket: record.volatility_bucket,
                    };
                    if builder
                        .swap_evidence
                        .as_ref()
                        .is_some_and(|existing| existing != &evidence)
                    {
                        return Err(Self::execution_context_error(format!(
                            "lane {} dataspace {} produced inconsistent settlement swap metadata",
                            decision.lane_id.as_u32(),
                            decision.dataspace_id.as_u64()
                        )));
                    }
                    builder.swap_evidence.get_or_insert(evidence);
                    builder.receipts.push(record.into_lane_receipt());
                }

                if let Some(record) = pending_nexus_fee_receipts.remove(tx_hash) {
                    if !nexus_fee_receipts_active {
                        iroha_logger::warn!(
                            height = block.header().height().get(),
                            tx = %tx_hash,
                            "dropping staged Nexus fee receipt before fee receipt activation height"
                        );
                    } else {
                        lane_payload_coordinates
                            .get(&(decision.lane_id, decision.dataspace_id))
                            .ok_or_else(|| {
                                Self::execution_context_error(format!(
                                    "fee-settled lane {} dataspace {} has no exact lane payload ownership",
                                    decision.lane_id.as_u32(),
                                    decision.dataspace_id.as_u64()
                                ))
                            })?;
                        let builder = lane_settlement_builders
                            .entry((decision.lane_id, decision.dataspace_id))
                            .or_default();
                        if !counted_settlement_tx {
                            builder.tx_count = builder.tx_count.saturating_add(1);
                            counted_settlement_tx = true;
                        }
                        builder.nexus_fee_receipts.push(record);
                    }
                }

                if let Some(receipt) = native_amx_receipts_by_hash.remove(tx_hash) {
                    let coordinate = lane_payload_coordinates
                        .get(&(decision.lane_id, decision.dataspace_id))
                        .ok_or_else(|| {
                            Self::execution_context_error(format!(
                                "native AMX lane {} dataspace {} has no exact lane payload ownership",
                                decision.lane_id.as_u32(),
                                decision.dataspace_id.as_u64()
                            ))
                        })?;
                    if receipt.lane_incarnation != coordinate.lane_incarnation
                        || receipt.lane_block_height != coordinate.lane_block_height
                    {
                        return Err(Self::execution_context_error(format!(
                            "native AMX receipt coordinates do not match exact lane payload ownership for lane {} dataspace {}",
                            decision.lane_id.as_u32(),
                            decision.dataspace_id.as_u64()
                        )));
                    }
                    let builder = lane_settlement_builders
                        .entry((decision.lane_id, decision.dataspace_id))
                        .or_default();
                    if !counted_settlement_tx {
                        builder.tx_count = builder.tx_count.saturating_add(1);
                    }
                    builder.native_amx_receipts.push(receipt);
                }
            }

            if !pending_settlements.is_empty()
                || !pending_nexus_fee_receipts.is_empty()
                || !native_amx_receipts_by_hash.is_empty()
            {
                return Err(Self::execution_context_error(format!(
                    "unbound settlement evidence remains after lane routing (settlement={}, nexus_fee={}, native_amx={})",
                    pending_settlements.len(),
                    pending_nexus_fee_receipts.len(),
                    native_amx_receipts_by_hash.len()
                )));
            }

            for ((lane_id, _), builder) in &mut lane_settlement_builders {
                if builder.buffer_snapshot.is_none() {
                    builder.buffer_snapshot =
                        compute_settlement_buffer_snapshot(state_block, *lane_id)
                            .map_err(Self::execution_context_error)?;
                }
                if let Some(snapshot) = &builder.buffer_snapshot
                    && let Some(metadata) = lane_metadata_by_id(state_block, *lane_id)
                {
                    match snapshot.status {
                        BufferStatus::Normal => {}
                        BufferStatus::Alert => iroha_logger::warn!(
                            lane = %metadata.alias,
                            "settlement buffer for lane {} dipped below the alert threshold (<{}%)",
                            metadata.alias,
                            state_block.settlement_engine().buffer_policy().alert
                        ),
                        BufferStatus::Throttle => iroha_logger::warn!(
                            lane = %metadata.alias,
                            "settlement buffer for lane {} entered throttle state (<{}%); reduce subsidised inclusion",
                            metadata.alias,
                            state_block.settlement_engine().buffer_policy().throttle
                        ),
                        BufferStatus::XorOnly => iroha_logger::warn!(
                            lane = %metadata.alias,
                            "settlement buffer for lane {} entered XOR-only state (<{}%); force XOR-denominated inclusion",
                            metadata.alias,
                            state_block.settlement_engine().buffer_policy().xor_only
                        ),
                        BufferStatus::Halt => iroha_logger::error!(
                            lane = %metadata.alias,
                            "settlement buffer for lane {} hit the halt threshold (<{}%); pause settlement until refilled",
                            metadata.alias,
                            state_block.settlement_engine().buffer_policy().halt
                        ),
                    }
                }
            }

            let lane_settlement_commitments = lane_settlement_builders
                .into_iter()
                .map(|((lane_id, dataspace_id), builder)| {
                    #[cfg(feature = "telemetry")]
                    record_lane_settlement_metrics(
                        state_block.metrics(),
                        lane_id,
                        dataspace_id,
                        &builder,
                    );
                    let coordinate = lane_payload_coordinates
                        .get(&(lane_id, dataspace_id))
                        .ok_or_else(|| {
                            Self::execution_context_error(format!(
                                "settled lane {} dataspace {} has no exact lane payload ownership during commitment finalization",
                                lane_id.as_u32(),
                                dataspace_id.as_u64()
                            ))
                        })?;
                    Ok(LaneBlockCommitment {
                        block_height: coordinate.lane_block_height,
                        lane_id,
                        lane_incarnation: coordinate.lane_incarnation,
                        dataspace_id,
                        tx_count: builder.tx_count,
                        total_local_amount: builder.total_local_amount,
                        total_xor_due: builder.total_xor_due,
                        total_xor_after_haircut: builder.total_xor_after_haircut,
                        total_xor_variance: builder.total_xor_variance,
                        swap_metadata: builder
                            .swap_evidence
                            .map(SwapEvidence::into_lane_metadata),
                        receipts: builder.receipts,
                        nexus_fee_receipts: builder
                            .nexus_fee_receipts
                            .into_iter()
                            .map(|receipt| {
                                receipt.into_lane_receipt(
                                    coordinate.lane_block_height,
                                    lane_id,
                                    dataspace_id,
                                )
                            })
                            .collect(),
                        native_amx_receipts: builder.native_amx_receipts,
                    })
                })
                .collect::<Result<Vec<_>, BlockValidationError>>()?;

            if !lane_settlement_commitments.is_empty() {
                crate::sumeragi::status::set_lane_settlement_commitments(
                    lane_settlement_commitments.clone(),
                );
                let block_header = block.header();
                let manifest_roots = state_block
                    .axt_policy_snapshot()
                    .entries
                    .iter()
                    .filter_map(|entry| {
                        (!entry.policy.manifest_root.iter().all(|byte| *byte == 0))
                            .then_some((entry.dsid, entry.policy.manifest_root))
                    })
                    .collect::<BTreeMap<_, _>>();
                let mut lane_relay_envelopes = lane_relay_envelopes_for_block(
                    &block_header,
                    block_header.da_commitments_hash(),
                    &lane_settlement_commitments,
                    lane_summaries,
                    &lane_payload_coordinates,
                )?;
                attach_manifest_roots_to_relays(&mut lane_relay_envelopes, &manifest_roots);
                crate::sumeragi::status::set_lane_relay_envelopes(lane_relay_envelopes);
            }

            Ok(lane_settlement_commitments)
        }

        fn validate_and_record_entrypoints_sequential(
            block: &mut SignedBlock,
            state_block: &mut StateBlock<'_>,
            mut timings: Option<&mut ValidationTimings>,
            entrypoints: Vec<TransactionEntrypoint>,
            sccp_root_validation: SccpRootValidation,
        ) -> Result<(), BlockValidationError> {
            let to_ms = |duration: Duration| -> u64 {
                u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
            };
            let start = timings.as_ref().map(|_| Instant::now());
            let n = entrypoints.len();
            let routing_ledger_time_ms =
                u64::try_from(block.header().creation_time().as_millis()).unwrap_or(u64::MAX);
            #[allow(clippy::disallowed_types)]
            let tx_hashes: std::collections::HashSet<_> = entrypoints
                .iter()
                .map(|entrypoint| {
                    HashOf::<SignedTransaction>::from_untyped_unchecked(iroha_crypto::Hash::from(
                        entrypoint.hash(),
                    ))
                })
                .collect();
            let height_u64 = block.header().height().get();
            let height_usize = height_u64.try_into().expect("block height fits usize");
            let block_height =
                std::num::NonZeroUsize::new(height_usize).expect("block height greater than zero");
            state_block
                .transactions
                .insert_block(tx_hashes, block_height);

            let embedded_routing = Self::embedded_routing_decisions_for_entrypoints(block, n);
            let (routing_decisions, routing_errors) = if let Some(decisions) = embedded_routing {
                (decisions, vec![None; n])
            } else {
                let mut decisions = Vec::with_capacity(n);
                let mut errors = Vec::with_capacity(n);
                for entrypoint in &entrypoints {
                    let accepted = crate::tx::AcceptedTransaction::new_unchecked_entrypoint(
                        Cow::Borrowed(entrypoint),
                    );
                    match evaluate_policy_plan_with_nexus_and_world_at_block_height(
                        &state_block.nexus,
                        &accepted,
                        &state_block.world,
                        routing_ledger_time_ms,
                        height_u64,
                    ) {
                        Ok(plan) => {
                            decisions.push(plan.coordinator_route());
                            errors.push(None);
                        }
                        Err(err) => {
                            decisions.push(crate::queue::RoutingDecision::default());
                            errors.push(Some(err));
                        }
                    }
                }
                (decisions, errors)
            };

            let transaction_event_hashes: Vec<_> = entrypoints
                .iter()
                .map(Self::signed_transaction_from_entrypoint)
                .map(|tx| tx.map(SignedTransaction::hash))
                .collect();
            let mut execution_order: Vec<usize> = (0..n).collect();
            let reveal_positions: Vec<usize> = execution_order
                .iter()
                .copied()
                .filter(|idx| matches!(entrypoints[*idx], TransactionEntrypoint::SealedReveal(_)))
                .collect();
            if reveal_positions.len() > 1 {
                let mut sorted_reveals = reveal_positions.clone();
                sorted_reveals.sort_by_key(|idx| match &entrypoints[*idx] {
                    TransactionEntrypoint::SealedReveal(reveal) => {
                        crate::tx::sealed_reveal_execution_key(state_block, reveal)
                    }
                    _ => unreachable!("filtered to sealed reveals"),
                });
                for (slot, sorted_idx) in reveal_positions.into_iter().zip(sorted_reveals) {
                    execution_order[slot] = sorted_idx;
                }
            }

            let mut ivm_cache = IvmCache::with_prepared_contract_cache(
                state_block.pipeline.cache_size,
                state_block.pipeline_ivm_prepared_cache.clone(),
            );
            let mut hashes: Vec<Option<HashOf<TransactionEntrypoint>>> = vec![None; n];
            let mut results: Vec<Option<TransactionResultInner>> = vec![None; n];
            for idx in execution_order {
                let entrypoint = entrypoints[idx].clone();
                let entrypoint_hash = entrypoint.hash();
                let accepted = crate::tx::AcceptedTransaction::new_unchecked_entrypoint(
                    Cow::Owned(entrypoint),
                );
                let (hash, result) = if let Some(err) = routing_errors[idx].as_ref() {
                    (
                        entrypoint_hash,
                        Err(TransactionRejectionReason::Validation(
                            iroha_data_model::ValidationFail::NotPermitted(format!(
                                "transaction routing could not be resolved: {err}"
                            )),
                        )),
                    )
                } else {
                    state_block.validate_transaction_with_entrypoint_index_and_routing_context(
                        accepted,
                        &mut ivm_cache,
                        idx,
                        routing_decisions[idx],
                    )
                };
                hashes[idx] = Some(hash);
                results[idx] = Some(result);
            }

            let mut ordered_hashes = Vec::with_capacity(n);
            let mut ordered_results = Vec::with_capacity(n);
            for idx in 0..n {
                ordered_hashes.push(hashes[idx].unwrap_or_else(|| entrypoints[idx].hash()));
                ordered_results.push(results[idx].take().unwrap_or_else(|| {
                    Err(TransactionRejectionReason::Validation(
                        iroha_data_model::ValidationFail::InternalError(format!(
                            "missing transaction result for idx {idx}"
                        )),
                    ))
                }));
            }

            let mut lane_summaries: BTreeMap<LaneId, LaneSummary> = BTreeMap::new();
            let mut routed_transactions = Vec::new();
            for (entrypoint, decision) in entrypoints.iter().zip(&routing_decisions) {
                let summary = lane_summaries.entry(decision.lane_id).or_default();
                summary.tx_vertices = summary.tx_vertices.saturating_add(1);
                if let Some(tx) = Self::signed_transaction_from_entrypoint(entrypoint) {
                    let metadata = crate::tx::AcceptedTransaction::prepare_signed_metadata(tx);
                    summary.rbc_bytes_total = summary
                        .rbc_bytes_total
                        .saturating_add(metadata.encoded_len as u64);
                    routed_transactions.push((tx.hash(), *decision));
                }
            }
            Self::finalize_lane_settlement_evidence(
                block,
                state_block,
                &routed_transactions,
                &lane_summaries,
            )?;

            Self::execute_deterministic_pipeline_triggers(
                block,
                state_block,
                &transaction_event_hashes,
                &ordered_results,
                &routing_decisions,
            )?;

            let (time_trgs, mut time_hashes, mut time_results) =
                state_block.execute_time_triggers(&block.header());
            #[cfg(test)]
            execute_soracloud_mailbox_runtime(state_block);
            let pruned_sealed_commitments =
                crate::tx::prune_expired_sealed_commitments(state_block);
            if pruned_sealed_commitments > 0 {
                iroha_logger::debug!(
                    count = pruned_sealed_commitments,
                    "pruned expired sealed transaction commitments"
                );
            }
            let fastpq_digest_batch = state_block.submit_transfer_transcript_digest_batch();
            let mut fastpq_entry_dataspaces = std::collections::BTreeMap::new();
            for (idx, entry_hash) in ordered_hashes.iter().enumerate() {
                fastpq_entry_dataspaces.insert(
                    iroha_crypto::Hash::from(*entry_hash),
                    routing_decisions[idx].dataspace_id,
                );
            }
            for entry_hash in &time_hashes {
                fastpq_entry_dataspaces.insert(
                    iroha_crypto::Hash::from(*entry_hash),
                    DataSpaceId::UNIVERSAL,
                );
            }
            ordered_hashes.append(&mut time_hashes);
            ordered_results.append(&mut time_results);

            let mut tx_set_hashes = ordered_hashes.clone();
            tx_set_hashes.sort_unstable();
            let tx_set_hash =
                crate::fastpq::tx_set_hash_from_ordered_hashes(tx_set_hashes.iter().copied());
            state_block.set_fastpq_tx_set_hash(tx_set_hash);
            state_block.set_fastpq_entry_dataspaces(fastpq_entry_dataspaces);

            let fastpq_transcripts =
                state_block.drain_transfer_transcripts_with_pending(fastpq_digest_batch);
            let axt_envelopes = state_block.drain_axt_envelopes();
            let batch_transfer_outcomes = state_block.drain_batch_transfer_outcomes();
            let axt_policy_snapshot = state_block.axt_policy_snapshot();
            let trigger_completions = state_block.world.trigger_completions();
            block
                .set_transaction_results_with_transcripts(
                    time_trgs,
                    ordered_hashes.as_slice(),
                    ordered_results,
                    fastpq_transcripts,
                    axt_envelopes,
                    axt_policy_snapshot,
                )
                .map_err(|_| BlockValidationError::MerkleRootMismatch)?;
            block.set_trigger_completions(trigger_completions);
            block
                .set_batch_transfer_outcomes(batch_transfer_outcomes)
                .map_err(|_| BlockValidationError::MerkleRootMismatch)?;
            if sccp_root_validation == SccpRootValidation::Enforce {
                Self::validate_sccp_commitment_root(block)?;
            }
            if let (Some(timings), Some(start)) = (timings.as_deref_mut(), start) {
                let elapsed = to_ms(start.elapsed());
                timings.execution_tx_apply_ms = elapsed;
                timings.execution_tx_apply_sequential_ms = elapsed;
            }
            Ok(())
        }

        fn execute_deterministic_pipeline_triggers(
            block: &SignedBlock,
            state_block: &mut StateBlock<'_>,
            transaction_event_hashes: &[Option<HashOf<SignedTransaction>>],
            ordered_results: &[TransactionResultInner],
            routing_decisions: &[crate::queue::RoutingDecision],
        ) -> Result<(), BlockValidationError> {
            debug_assert_eq!(transaction_event_hashes.len(), ordered_results.len());
            debug_assert_eq!(routing_decisions.len(), ordered_results.len());

            let mut deterministic_pipeline_events =
                Vec::with_capacity(transaction_event_hashes.len().saturating_add(1));
            for (idx, maybe_hash) in transaction_event_hashes.iter().copied().enumerate() {
                let Some(hash) = maybe_hash else {
                    continue;
                };
                let status = match &ordered_results[idx] {
                    Ok(_) => TransactionStatus::Approved,
                    Err(reason) => TransactionStatus::Rejected(Box::new(reason.clone())),
                };
                deterministic_pipeline_events.push(PipelineEventBox::from(TransactionEvent {
                    hash,
                    block_height: Some(block.header().height()),
                    lane_id: routing_decisions[idx].lane_id,
                    dataspace_id: routing_decisions[idx].dataspace_id,
                    status,
                }));
            }
            deterministic_pipeline_events.push(PipelineEventBox::from(BlockEvent {
                header: block.header(),
                status: BlockStatus::Approved,
            }));

            let mut transaction = state_block.transaction();
            transaction
                .execute_pipeline_triggers(deterministic_pipeline_events)
                .map_err(|reason| {
                    BlockValidationError::ExecutionContextInvalid(format!(
                        "pipeline trigger execution failed: {reason}"
                    ))
                })?;
            transaction.apply();
            Ok(())
        }

        /// Validate each transaction in the block, apply resulting state changes,
        /// and record results back into the block.
        ///
        /// Must be called with a **block that is _assumed_ to be valid**.
        /// When `skip_stateless_checks` is true, signature/limit validation is skipped under the
        /// assumption that the static snapshot validation already passed.
        fn validate_and_record_transactions(
            block: &mut SignedBlock,
            state_block: &mut StateBlock<'_>,
            timings: Option<&mut ValidationTimings>,
            skip_stateless_checks: bool,
        ) -> Result<(), BlockValidationError> {
            let advertised_committed_fragments = block.committed_fragment_count();
            Self::validate_and_record_transactions_with_prepared(
                block,
                state_block,
                timings,
                skip_stateless_checks,
                None,
                SccpRootValidation::Enforce,
                true,
            )?;
            Self::finalize_committed_fragment_count(
                block,
                state_block,
                advertised_committed_fragments,
            )
        }

        fn finalize_committed_fragment_count(
            block: &mut SignedBlock,
            state_block: &StateBlock<'_>,
            advertised_committed_fragments: Option<u64>,
        ) -> Result<(), BlockValidationError> {
            let ordinary = u64::try_from(state_block.committed_fragment_count()).map_err(|_| {
                Self::execution_context_error(
                    "ordinary committed fragment count exceeds the canonical u64 range",
                )
            })?;
            let expected = ordinary;
            if let Some(actual) = advertised_committed_fragments.filter(|count| *count != 0)
                && actual != expected
            {
                return Err(BlockValidationError::CommittedFragmentCountMismatch {
                    expected,
                    actual,
                });
            }
            block.set_committed_fragment_count(expected);
            Ok(())
        }

        #[allow(
            clippy::too_many_lines,
            clippy::explicit_iter_loop,
            clippy::option_if_let_else,
            clippy::manual_flatten,
            clippy::option_as_ref_cloned,
            clippy::needless_option_as_deref
        )]
        fn validate_and_record_transactions_with_prepared(
            block: &mut SignedBlock,
            state_block: &mut StateBlock<'_>,
            timings: Option<&mut ValidationTimings>,
            skip_stateless_checks: bool,
            prepared_txs: Option<&[PreparedBlockTransaction]>,
            sccp_root_validation: SccpRootValidation,
            persist_pipeline_recovery_sidecar: bool,
        ) -> Result<(), BlockValidationError> {
            use rayon::prelude::*;

            use crate::pipeline::{
                access::{
                    AccessSetSource, derive_for_prepared_overlay_with_source,
                    derive_for_transaction_with_source,
                },
                overlay::{
                    DurableStateReadSnapshot, PreparedTxOverlay, TxOverlay, VmAccessFence,
                    build_prepared_overlay_for_transaction_with_accounts_zk,
                },
            };

            let to_ms = |duration: Duration| -> u64 {
                u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
            };
            let mut timings = timings;
            if block.has_results() {
                if let Some(snapshot) = block.axt_policy_snapshot() {
                    state_block
                        .install_axt_policy_snapshot(snapshot)
                        .map_err(|error| {
                            BlockValidationError::AxtEnvelopeValidationFailed(
                                AxtEnvelopeValidationDetails {
                                    message: format!("invalid AXT policy snapshot: {error}"),
                                    reason: AxtRejectReason::PolicyDenied,
                                    snapshot_version: Some(snapshot.version),
                                    dataspace: None,
                                    lane: None,
                                    next_min_handle_era: None,
                                    next_min_sub_nonce: None,
                                },
                            )
                        })?;
                }
            }

            let height = block.header().height().get();

            // Kura replay checks committed results and roots instead of a fresh witness window.
            if !state_block.replay_compatibility {
                crate::sumeragi::witness::start_block();
            }

            let sequential_entrypoints = Self::sequential_entrypoints_for_live_execution(block);
            if let Some(entrypoints) = sequential_entrypoints {
                Self::validate_and_record_entrypoints_sequential(
                    block,
                    state_block,
                    timings,
                    entrypoints,
                    sccp_root_validation,
                )?;
                return Ok(());
            }

            // Prepare scheduling: collect transactions, their access sets, and hashes
            let txs = Self::collect_external_signed_transactions(block);
            let local_prepared_txs;
            let prepared_txs = match prepared_txs {
                Some(prepared) if prepared.len() == txs.len() => prepared,
                _ => {
                    local_prepared_txs = Self::prepare_external_transactions(block);
                    &local_prepared_txs
                }
            };
            debug_assert_eq!(
                prepared_txs.len(),
                txs.len(),
                "prepared metadata must align with external transactions"
            );
            #[allow(clippy::disallowed_types)]
            let tx_hashes: std::collections::HashSet<_> = prepared_txs
                .iter()
                .map(|prepared| prepared.metadata.signed_hash)
                .collect();
            let height_u64 = block.header().height().get();
            let height_usize = height_u64.try_into().expect("block height fits usize");
            let block_height =
                std::num::NonZeroUsize::new(height_usize).expect("block height greater than zero");
            state_block
                .transactions
                .insert_block(tx_hashes, block_height);
            // Strategy controlled by configuration (no env reliance)
            let dynamic_prepass = state_block.pipeline.dynamic_prepass;
            // Load worker bound from config once to reuse across stages
            let workers = state_block.pipeline_worker_threads();
            let pool = state_block.pipeline_thread_pool();
            let map_stateless_fail = |fail: AcceptTransactionFail| -> TransactionRejectionReason {
                match fail {
                    AcceptTransactionFail::TransactionLimit(err) => {
                        TransactionRejectionReason::LimitCheck(err)
                    }
                    AcceptTransactionFail::SignatureVerification(sig_fail) => {
                        TransactionRejectionReason::Validation(
                            iroha_data_model::ValidationFail::NotPermitted(format!(
                                "signature verification failed: {}",
                                sig_fail.detail
                            )),
                        )
                    }
                    AcceptTransactionFail::UnexpectedGenesisAccountSignature => {
                        TransactionRejectionReason::Validation(
                            iroha_data_model::ValidationFail::NotPermitted(
                                "unexpected genesis account signature".to_owned(),
                            ),
                        )
                    }
                    AcceptTransactionFail::ChainIdMismatch(mismatch) => {
                        TransactionRejectionReason::Validation(
                            iroha_data_model::ValidationFail::NotPermitted(format!(
                                "chain id mismatch: expected {} got {}",
                                mismatch.expected, mismatch.actual
                            )),
                        )
                    }
                    AcceptTransactionFail::TransactionInTheFuture => {
                        TransactionRejectionReason::Validation(
                            iroha_data_model::ValidationFail::NotPermitted(
                                "transaction creation time is in the future".to_owned(),
                            ),
                        )
                    }
                    AcceptTransactionFail::TransactionExpired {
                        expires_at_ms,
                        now_ms,
                    } => TransactionRejectionReason::Validation(
                        iroha_data_model::ValidationFail::NotPermitted(format!(
                            "transaction expired: expires_at_ms={expires_at_ms} now_ms={now_ms}"
                        )),
                    ),
                    AcceptTransactionFail::NetworkTimeUnhealthy { reason } => {
                        TransactionRejectionReason::Validation(
                            iroha_data_model::ValidationFail::NotPermitted(format!(
                                "network time service unhealthy: {reason}"
                            )),
                        )
                    }
                }
            };

            let params_snapshot = state_block.world.parameters();
            let max_clock_drift = params_snapshot.sumeragi().max_clock_drift();
            let tx_params = params_snapshot.transaction();
            let crypto_cfg = Arc::clone(&state_block.crypto);
            let chain_id = state_block.chain_id.clone();
            let block_creation_time = block.header().creation_time();
            let routing_ledger_time_ms =
                u64::try_from(block_creation_time.as_millis()).unwrap_or(u64::MAX);
            let is_genesis_block = block.header().is_genesis();
            let debug_trace_scheduler_inputs = state_block.pipeline.debug_trace_scheduler_inputs;
            let debug_trace_tx_eval = state_block.pipeline.debug_trace_tx_eval;
            let trace_tx_eval = |outcome: &str,
                                 hash: HashOf<TransactionEntrypoint>,
                                 tx: &SignedTransaction,
                                 authority: &AccountId| {
                if debug_trace_tx_eval {
                    eprintln!(
                        "[core-eval] {outcome} hash={} ts={} auth={}",
                        hash,
                        tx.creation_time().as_millis(),
                        authority,
                    );
                }
            };
            #[cfg(feature = "telemetry")]
            let fraud_telemetry: Option<&crate::telemetry::StateTelemetry> =
                Some(state_block.telemetry);
            #[cfg(not(feature = "telemetry"))]
            let fraud_telemetry: Option<&()> = None;
            let dataspace_catalog = state_block.nexus.dataspace_catalog.clone();
            let fraud_cfg = &state_block.fraud_monitoring;
            let cache_cap = state_block.pipeline.stateless_cache_cap;
            let cache_enabled = cache_cap > 0 && !is_genesis_block;
            let max_clock_drift_ms = max_clock_drift.as_millis();
            let cache_context = if cache_enabled {
                Some(crate::state::StatelessValidationContext::new(
                    chain_id.clone(),
                    u64::try_from(max_clock_drift_ms).unwrap_or(u64::MAX),
                    tx_params,
                    crypto_cfg.allowed_signing.clone(),
                ))
            } else {
                None
            };
            if let Some(cache_context) = cache_context.as_ref() {
                let mut cache = state_block.stateless_validation_cache().lock();
                cache.set_cap(cache_cap);
                cache.ensure_context(cache_context.clone());
            }
            let embedded_routing =
                Self::embedded_routing_decisions_for_signed_transactions(block, txs.len());
            let (routing_decisions, routing_errors) = if let Some(decisions) = embedded_routing {
                (decisions, vec![None; txs.len()])
            } else {
                let evaluate_route = |tx: &&SignedTransaction| {
                    let accepted =
                        crate::tx::AcceptedTransaction::new_unchecked(Cow::Borrowed(*tx));
                    evaluate_policy_plan_with_nexus_and_world_at_block_height(
                        &state_block.nexus,
                        &accepted,
                        &state_block.world,
                        routing_ledger_time_ms,
                        height,
                    )
                    .map(|plan| plan.coordinator_route())
                };
                let routing_results: Vec<_> = if workers > 1 {
                    if let Some(pool) = pool.as_ref() {
                        pool.install(|| txs.par_iter().map(evaluate_route).collect())
                    } else {
                        txs.par_iter().map(evaluate_route).collect()
                    }
                } else {
                    txs.iter().map(evaluate_route).collect()
                };
                let mut routing_decisions = Vec::with_capacity(routing_results.len());
                let mut routing_errors = Vec::with_capacity(routing_results.len());
                for routing in routing_results {
                    match routing {
                        Ok(decision) => {
                            routing_decisions.push(decision);
                            routing_errors.push(None);
                        }
                        Err(err) => {
                            routing_decisions.push(crate::queue::RoutingDecision::default());
                            routing_errors.push(Some(err));
                        }
                    }
                }
                (routing_decisions, routing_errors)
            };
            let mut prechecked_signature_results: Vec<
                Option<Result<(), crate::tx::SignatureVerificationFail>>,
            > = vec![None; txs.len()];
            let malformed_signature = |tx: &SignedTransaction, detail: &str| {
                Err(crate::tx::SignatureVerificationFail::new(
                    tx.signature().clone(),
                    crate::tx::SignatureRejectionCode::MalformedSignature,
                    detail.to_string(),
                ))
            };

            // Static genesis admission already validated its authenticated intents.
            let sig_batch_start = if skip_stateless_checks || is_genesis_block {
                None
            } else {
                timings.as_ref().map(|_| Instant::now())
            };
            if !skip_stateless_checks && !is_genesis_block {
                // Ed25519 deterministic micro-batching for stateless pre-pass.
                {
                    fn flush_ed25519_precheck_batch<'a>(
                        txs: &[&SignedTransaction],
                        prechecked_signature_results: &mut [Option<
                            Result<(), crate::tx::SignatureVerificationFail>,
                        >],
                        item_indices: &mut Vec<usize>,
                        messages: &mut Vec<&'a [u8]>,
                        signatures: &mut Vec<&'a [u8]>,
                        public_keys: &mut Vec<iroha_crypto::Ed25519ParsedPublicKey>,
                        scratch: &mut iroha_crypto::Ed25519BatchScratch<'a>,
                    ) {
                        if item_indices.is_empty() {
                            return;
                        }
                        if iroha_crypto::ed25519_verify_batch_preparsed_deterministic_with_scratch(
                            messages,
                            signatures,
                            public_keys,
                            [0; 32],
                            scratch,
                        )
                        .is_ok()
                        {
                            for idx in item_indices.iter().copied() {
                                prechecked_signature_results[idx] = Some(Ok(()));
                            }
                        } else {
                            for idx in item_indices.iter().copied() {
                                prechecked_signature_results[idx] = Some(
                                    crate::tx::AcceptedTransaction::signature_verification_result(
                                        txs[idx],
                                    ),
                                );
                            }
                        }
                        item_indices.clear();
                        messages.clear();
                        signatures.clear();
                        public_keys.clear();
                    }

                    let cap = if state_block.pipeline.signature_batch_max_ed25519 > 0 {
                        state_block.pipeline.signature_batch_max_ed25519
                    } else {
                        state_block.pipeline.signature_batch_max
                    };
                    let chunk_capacity = cap.max(1).min(txs.len().max(1));
                    let mut item_indices = Vec::with_capacity(chunk_capacity);
                    let mut messages = Vec::with_capacity(chunk_capacity);
                    let mut signatures = Vec::with_capacity(chunk_capacity);
                    let mut public_keys = Vec::with_capacity(chunk_capacity);
                    let mut scratch = iroha_crypto::Ed25519BatchScratch::default();
                    for (idx, (tx, prepared)) in txs.iter().zip(prepared_txs.iter()).enumerate() {
                        let AccountController::Single(signatory) = tx.authority().controller()
                        else {
                            continue;
                        };
                        let Ok((iroha_crypto::Algorithm::Ed25519, pk_bytes)) =
                            signatory.try_to_bytes()
                        else {
                            continue;
                        };
                        let sig_bytes = tx.signature().payload().payload();
                        if sig_bytes.len() != 64 {
                            prechecked_signature_results[idx] =
                                Some(malformed_signature(tx, "bad signature or key length"));
                            continue;
                        }
                        let Some(public_key) = prepared.metadata.single_ed25519_key else {
                            if pk_bytes.len() != 32 {
                                prechecked_signature_results[idx] =
                                    Some(malformed_signature(tx, "bad signature or key length"));
                            }
                            continue;
                        };
                        if cap == 0 {
                            continue;
                        }
                        item_indices.push(idx);
                        messages.push(prepared.metadata.payload_hash.as_ref().as_slice());
                        signatures.push(sig_bytes);
                        public_keys.push(public_key);
                        if item_indices.len() == cap {
                            flush_ed25519_precheck_batch(
                                &txs,
                                &mut prechecked_signature_results,
                                &mut item_indices,
                                &mut messages,
                                &mut signatures,
                                &mut public_keys,
                                &mut scratch,
                            );
                        }
                    }
                    flush_ed25519_precheck_batch(
                        &txs,
                        &mut prechecked_signature_results,
                        &mut item_indices,
                        &mut messages,
                        &mut signatures,
                        &mut public_keys,
                        &mut scratch,
                    );
                }

                // Secp256k1 and PQC use the same deterministic batching discipline.
                {
                    #[derive(Clone, Copy)]
                    enum BatchKind {
                        Secp256k1,
                        Pqc,
                    }

                    #[derive(Clone)]
                    enum BatchSignature {
                        Secp256k1([u8; 64]),
                        Pqc(Vec<u8>),
                    }

                    impl BatchSignature {
                        fn as_slice(&self) -> &[u8] {
                            match self {
                                Self::Secp256k1(signature) => signature,
                                Self::Pqc(signature) => signature,
                            }
                        }
                    }

                    #[derive(Clone)]
                    struct BatchItem {
                        idx: usize,
                        pk: Vec<u8>,
                        msg: [u8; 32],
                        sig: BatchSignature,
                    }

                    fn verify_batch(kind: BatchKind, items: &[&BatchItem]) -> bool {
                        let mut tuples: Vec<Vec<u8>> = items
                            .iter()
                            .map(|item| {
                                let signature = item.sig.as_slice();
                                let mut tuple =
                                    Vec::with_capacity(item.pk.len() + 32 + signature.len());
                                tuple.extend_from_slice(&item.pk);
                                tuple.extend_from_slice(&item.msg);
                                tuple.extend_from_slice(signature);
                                tuple
                            })
                            .collect();
                        tuples.sort_unstable();
                        let mut hasher = sha2::Sha256::new();
                        hasher.update(match kind {
                            BatchKind::Secp256k1 => b"iroha:ecc_batch:v1:secp256k1".as_slice(),
                            BatchKind::Pqc => b"iroha:pqc_batch:v1:dilithium3".as_slice(),
                        });
                        for tuple in &tuples {
                            hasher.update(tuple);
                        }
                        let mut seed = [0u8; 32];
                        seed.copy_from_slice(&hasher.finalize());
                        let messages: Vec<&[u8]> =
                            items.iter().map(|item| item.msg.as_slice()).collect();
                        let signatures: Vec<&[u8]> =
                            items.iter().map(|item| item.sig.as_slice()).collect();
                        let public_keys: Vec<&[u8]> =
                            items.iter().map(|item| item.pk.as_slice()).collect();
                        match kind {
                            BatchKind::Secp256k1 => {
                                iroha_crypto::secp256k1_verify_batch_deterministic(
                                    &messages,
                                    &signatures,
                                    &public_keys,
                                    seed,
                                )
                                .is_ok()
                            }
                            BatchKind::Pqc => iroha_crypto::pqc_verify_batch_deterministic(
                                &messages,
                                &signatures,
                                &public_keys,
                                seed,
                            )
                            .is_ok(),
                        }
                    }

                    fn record_batches(
                        kind: BatchKind,
                        items: &[BatchItem],
                        cap: usize,
                        txs: &[&SignedTransaction],
                        results: &mut [Option<Result<(), crate::tx::SignatureVerificationFail>>],
                    ) {
                        if cap == 0 {
                            return;
                        }
                        for batch in items.chunks(cap) {
                            let refs: Vec<_> = batch.iter().collect();
                            if verify_batch(kind, &refs) {
                                for item in batch {
                                    results[item.idx] = Some(Ok(()));
                                }
                            } else {
                                for item in batch {
                                    results[item.idx] = Some(
                                        crate::tx::AcceptedTransaction::signature_verification_result(
                                            txs[item.idx],
                                        ),
                                    );
                                }
                            }
                        }
                    }

                    let mut secp256k1_items = Vec::new();
                    let mut pqc_items = Vec::new();
                    for (idx, tx) in txs.iter().enumerate() {
                        let AccountController::Single(signatory) = tx.authority().controller()
                        else {
                            continue;
                        };
                        let Ok((algorithm, pk_bytes)) = signatory.try_to_bytes() else {
                            continue;
                        };
                        let payload_hash = prepared_txs[idx].metadata.payload_hash;
                        let mut msg = [0u8; 32];
                        msg.copy_from_slice(payload_hash.as_ref());
                        let signature = tx.signature().payload().payload();
                        let (items, sig) = match algorithm {
                            iroha_crypto::Algorithm::Secp256k1 => {
                                let Ok(sig) = <[u8; 64]>::try_from(signature) else {
                                    prechecked_signature_results[idx] = Some(malformed_signature(
                                        tx,
                                        "bad secp256k1 signature length",
                                    ));
                                    continue;
                                };
                                (&mut secp256k1_items, BatchSignature::Secp256k1(sig))
                            }
                            iroha_crypto::Algorithm::MlDsa => {
                                (&mut pqc_items, BatchSignature::Pqc(signature.to_vec()))
                            }
                            _ => continue,
                        };
                        items.push(BatchItem {
                            idx,
                            pk: pk_bytes.to_vec(),
                            msg,
                            sig,
                        });
                    }
                    record_batches(
                        BatchKind::Secp256k1,
                        &secp256k1_items,
                        state_block.pipeline.signature_batch_max_secp256k1,
                        &txs,
                        &mut prechecked_signature_results,
                    );
                    record_batches(
                        BatchKind::Pqc,
                        &pqc_items,
                        state_block.pipeline.signature_batch_max_pqc,
                        &txs,
                        &mut prechecked_signature_results,
                    );
                }

                // BLS deterministic batching for stateless pre-pass.
                #[cfg(feature = "bls")]
                Self::precheck_bls_transaction_signatures(
                    &txs,
                    prepared_txs,
                    state_block.pipeline.signature_batch_max_bls,
                    &mut prechecked_signature_results,
                    Default::default(),
                    state_block.nexus.routing_policy.default_lane,
                );
            }
            if let Some(timings) = timings.as_deref_mut() {
                if let Some(start) = sig_batch_start {
                    timings.execution_tx_signature_batch_ms = to_ms(start.elapsed());
                } else if skip_stateless_checks || is_genesis_block {
                    timings.execution_tx_signature_batch_ms = 0;
                }
            }

            let stateless_start = timings.as_ref().map(|_| Instant::now());
            #[cfg(feature = "telemetry")]
            let t_stateless_start = Instant::now();
            let mut stateless_rejections: Vec<Option<TransactionRejectionReason>> = {
                let validate_tx = |(idx, tx): (usize, &&SignedTransaction)| {
                    if let Some(err) = routing_errors[idx].as_ref() {
                        return Some(TransactionRejectionReason::Validation(
                            iroha_data_model::ValidationFail::NotPermitted(format!(
                                "transaction routing could not be resolved: {err}"
                            )),
                        ));
                    }
                    if !skip_stateless_checks && tx.creation_time() >= block_creation_time {
                        return Some(TransactionRejectionReason::Validation(
                            iroha_data_model::ValidationFail::NotPermitted(format!(
                                "transaction creation time {} is not earlier than block creation time {}",
                                tx.creation_time().as_millis(),
                                block_creation_time.as_millis()
                            )),
                        ));
                    }
                    if is_genesis_block {
                        return None;
                    }
                    let routing_decision = routing_decisions[idx];
                    let lane_assignment = LaneAssignment {
                        lane_id: routing_decision.lane_id,
                        dataspace_id: routing_decision.dataspace_id,
                        dataspace_catalog: &dataspace_catalog,
                    };
                    if let Err(reason) = enforce_fraud_policy(
                        fraud_cfg,
                        tx.metadata(),
                        fraud_telemetry,
                        &lane_assignment,
                    ) {
                        return Some(reason);
                    }
                    if skip_stateless_checks {
                        return None;
                    }
                    let prechecked_signature_result = prechecked_signature_results
                        .get(idx)
                        .and_then(|result| result.as_ref().cloned());
                    let stateless = AcceptedTransaction::validate_with_now_with_signature_result_and_prepared_metadata(
                            tx,
                            &chain_id,
                            max_clock_drift,
                            tx_params,
                            crypto_cfg.as_ref(),
                            block_creation_time,
                            prechecked_signature_result,
                            &prepared_txs[idx].metadata,
                        );
                    match stateless {
                        Ok(()) => None,
                        Err(fail) => Some(map_stateless_fail(fail)),
                    }
                };
                if workers > 1 {
                    if let Some(pool) = pool.as_ref() {
                        pool.install(|| txs.par_iter().enumerate().map(validate_tx).collect())
                    } else {
                        txs.par_iter().enumerate().map(validate_tx).collect()
                    }
                } else {
                    txs.iter().enumerate().map(validate_tx).collect()
                }
            };
            #[cfg(feature = "telemetry")]
            observe_default_pipeline_stage(state_block, "stateless", t_stateless_start);
            if let Some(cache_context) = cache_context {
                let mut cache = state_block.stateless_validation_cache().lock();
                cache.set_cap(cache_cap);
                cache.ensure_context(cache_context);
                for (idx, tx) in txs.iter().enumerate() {
                    if stateless_rejections[idx].is_some() {
                        continue;
                    }
                    let expires_at_ms = tx
                        .time_to_live()
                        .and_then(|ttl| tx.creation_time().checked_add(ttl))
                        .map(|expires_at| expires_at.as_millis());
                    let not_before_ms = tx
                        .creation_time()
                        .as_millis()
                        .saturating_sub(max_clock_drift_ms);
                    cache.insert_ok(
                        prepared_txs[idx].metadata.signed_hash,
                        expires_at_ms,
                        not_before_ms,
                    );
                }
            }
            if let (Some(timings), Some(start)) = (timings.as_deref_mut(), stateless_start) {
                timings.execution_tx_stateless_ms = to_ms(start.elapsed());
            }
            let call_hashes: Vec<_> = prepared_txs
                .iter()
                .map(|prepared| prepared.metadata.entrypoint_hash)
                .collect();
            if debug_trace_scheduler_inputs {
                let input_hashes: Vec<_> = call_hashes.clone();
                eprintln!("[scheduler-input] call_hashes={input_hashes:?}");
            }

            // Quarantine classification is canonical over the signed transaction metadata.
            let q_cap = state_block.pipeline.quarantine_max_txs_per_block;
            let q_cycle_cap = state_block.pipeline.quarantine_tx_max_cycles;
            let upper_cycle_cap = state_block.pipeline.ivm_max_cycles_upper_bound;
            let mut is_quarantine: Vec<bool> = vec![false; txs.len()];
            let mut quarantine_candidates: Vec<usize> = Vec::new();
            let mut quarantine_allowed: std::collections::BTreeSet<usize> =
                std::collections::BTreeSet::new();
            let mut quarantine_overflow: std::collections::BTreeSet<usize> =
                std::collections::BTreeSet::new();
            for (i, tx) in txs.iter().enumerate() {
                if is_quarantine_transaction(tx) {
                    is_quarantine[i] = true;
                    quarantine_candidates.push(i);
                }
            }
            quarantine_candidates.sort_by_key(|&i| (call_hashes[i], i));
            if q_cap > 0 {
                for &i in quarantine_candidates.iter().take(q_cap) {
                    quarantine_allowed.insert(i);
                }
                for &i in quarantine_candidates.iter().skip(q_cap) {
                    quarantine_overflow.insert(i);
                }
            } else {
                // A zero cap disables the lane and rejects explicitly classified transactions.
                for &i in &quarantine_candidates {
                    quarantine_overflow.insert(i);
                }
            }
            #[cfg(feature = "telemetry")]
            {
                let aggregate_lane = state_block.nexus.routing_policy.default_lane;
                state_block.metrics().set_pipeline_quarantine_classified(
                    aggregate_lane,
                    quarantine_candidates.len() as u64,
                );
                state_block.metrics().set_pipeline_quarantine_overflow(
                    aggregate_lane,
                    quarantine_overflow.len() as u64,
                );
            }

            // Snapshot accounts for overlay building (prepass) — reused across txs
            let accounts_snapshot = state_block.accounts_snapshot();
            let overlay_cache_count = workers.max(1);
            let overlay_caches: Vec<_> = (0..overlay_cache_count)
                .map(|_| {
                    parking_lot::Mutex::new(IvmCache::with_prepared_contract_cache(
                        state_block.pipeline.cache_size,
                        state_block.pipeline_ivm_prepared_cache.clone(),
                    ))
                })
                .collect();
            // Preserve cache affinity for state-dependent live retries.
            let overlay_cache_indices: Vec<_> =
                (0..txs.len()).map(|_| AtomicUsize::new(0)).collect();
            // Parallel overlay construction from configuration
            let build_parallel = state_block.pipeline.parallel_overlay;
            let overlay_start = timings.as_ref().map(|_| Instant::now());
            // Quarantine overlays are built sequentially with per-transaction caps below.
            #[cfg(feature = "telemetry")]
            let t_overlay_start = Instant::now();
            #[derive(Clone)]
            struct PreparedBlockOverlay {
                overlay: Arc<TxOverlay>,
                access_log: Option<ivm::host::AccessLog>,
                durable_state_reads: Option<DurableStateReadSnapshot>,
                access_fence: VmAccessFence,
                force_live_rebuild: bool,
                prepared_argument_record: Option<ivm::PreparedArgumentRecord>,
                prepared_contract: Option<ivm::PreparedContract>,
                cache_idx: usize,
            }

            #[derive(Clone)]
            enum PreparedBlockExecution {
                Overlay(PreparedBlockOverlay),
                /// Mixed batches remain live and are never detached or rebuilt.
                // TODO: Route classified batches through quarantine once that lane can preserve
                // the global live-state barrier without rebuilding or replaying the batch.
                LiveBatch,
            }

            let capture_vm_access_log = |tx: &SignedTransaction| {
                dynamic_prepass || uses_live_vm_overlay_scheduler(tx.instructions())
            };
            let wrap_prepared_overlay = |tx: Option<&SignedTransaction>,
                                         prepared: PreparedTxOverlay,
                                         cache_idx| {
                let durable_state_reads = tx.and_then(|tx| {
                    DurableStateReadSnapshot::capture(tx, prepared.access_log.as_ref(), state_block)
                });
                PreparedBlockExecution::Overlay(PreparedBlockOverlay {
                    overlay: Arc::new(prepared.overlay),
                    access_log: prepared.access_log,
                    durable_state_reads,
                    access_fence: prepared.access_fence,
                    force_live_rebuild: prepared.force_live_rebuild,
                    prepared_argument_record: prepared.prepared_argument_record,
                    prepared_contract: prepared.prepared_contract,
                    cache_idx,
                })
            };

            let mut prepared_overlays: Vec<
                Result<PreparedBlockExecution, crate::pipeline::overlay::OverlayBuildError>,
            > = vec![Err(crate::pipeline::overlay::OverlayBuildError::IvmHeaderParse); txs.len()];
            // Normal lane overlays
            if build_parallel && workers > 1 {
                let mut prepare_parallel = || {
                    prepared_overlays
                        .par_iter_mut()
                        .enumerate()
                        .for_each(|(i, slot)| {
                            let tx = txs[i];
                            if uses_live_batch_scheduler(tx.instructions()) {
                                if stateless_rejections[i].is_none() {
                                    *slot = Ok(PreparedBlockExecution::LiveBatch);
                                }
                                return;
                            }
                            if !is_quarantine[i] && stateless_rejections[i].is_none() {
                                let metadata = crate::pipeline::overlay::resolve_streaming_metadata(
                                    state_block,
                                    tx.authority(),
                                );
                                let cache_idx = rayon::current_thread_index().unwrap_or(i)
                                    % overlay_caches.len();
                                overlay_cache_indices[i].store(cache_idx, AtomicOrdering::Relaxed);
                                #[cfg(feature = "telemetry")]
                                let cache_wait_start = Instant::now();
                                let mut ivm_cache = overlay_caches[cache_idx].lock();
                                #[cfg(feature = "telemetry")]
                                observe_default_pipeline_stage(
                                    state_block,
                                    "overlay_cache_wait",
                                    cache_wait_start,
                                );
                                *slot = build_prepared_overlay_for_transaction_with_accounts_zk(
                                    tx,
                                    Arc::clone(&accounts_snapshot),
                                    state_block,
                                    state_block.zk().halo2.enabled
                                        || state_block.zk().stark.enabled,
                                    &block.header(),
                                    metadata,
                                    &mut ivm_cache,
                                    capture_vm_access_log(tx),
                                    None,
                                )
                                .map(|prepared| {
                                    wrap_prepared_overlay(Some(tx), prepared, cache_idx)
                                });
                            }
                        })
                };
                if let Some(pool) = pool.as_ref() {
                    pool.install(prepare_parallel);
                } else {
                    prepare_parallel();
                }
            } else {
                for (i, tx) in txs.iter().enumerate() {
                    if uses_live_batch_scheduler(tx.instructions()) {
                        if stateless_rejections[i].is_none() {
                            prepared_overlays[i] = Ok(PreparedBlockExecution::LiveBatch);
                        }
                        continue;
                    }
                    if !is_quarantine[i] && stateless_rejections[i].is_none() {
                        let metadata = crate::pipeline::overlay::resolve_streaming_metadata(
                            state_block,
                            tx.authority(),
                        );
                        #[cfg(feature = "telemetry")]
                        let cache_wait_start = Instant::now();
                        let mut ivm_cache = overlay_caches[0].lock();
                        #[cfg(feature = "telemetry")]
                        observe_default_pipeline_stage(
                            state_block,
                            "overlay_cache_wait",
                            cache_wait_start,
                        );
                        prepared_overlays[i] =
                            build_prepared_overlay_for_transaction_with_accounts_zk(
                                tx,
                                Arc::clone(&accounts_snapshot),
                                state_block,
                                state_block.zk().halo2.enabled || state_block.zk().stark.enabled,
                                &block.header(),
                                metadata,
                                &mut ivm_cache,
                                capture_vm_access_log(tx),
                                None,
                            )
                            .map(|prepared| wrap_prepared_overlay(Some(tx), prepared, 0));
                    }
                }
            }
            // Quarantine lane overlays (caps): build only for allowed; mark overflow as error
            for (i, tx) in txs.iter().enumerate() {
                if uses_live_batch_scheduler(tx.instructions()) {
                    continue;
                }
                if is_quarantine[i] {
                    if quarantine_overflow.contains(&i) {
                        prepared_overlays[i] =
                            Err(crate::pipeline::overlay::OverlayBuildError::QuarantineOverflow);
                    } else if quarantine_allowed.contains(&i) && stateless_rejections[i].is_none() {
                        let metadata = crate::pipeline::overlay::resolve_streaming_metadata(
                            state_block,
                            tx.authority(),
                        );
                        #[cfg(feature = "telemetry")]
                        let cache_wait_start = Instant::now();
                        let mut ivm_cache = overlay_caches[0].lock();
                        #[cfg(feature = "telemetry")]
                        observe_default_pipeline_stage(
                            state_block,
                            "overlay_cache_wait",
                            cache_wait_start,
                        );
                        prepared_overlays[i] =
                            crate::pipeline::overlay::build_overlay_for_transaction_quarantine(
                                tx,
                                Arc::clone(&accounts_snapshot),
                                state_block,
                                q_cycle_cap,
                                upper_cycle_cap,
                                metadata,
                                &mut ivm_cache,
                                None,
                            )
                            .map(|prepared| wrap_prepared_overlay(None, prepared, 0));
                    }
                }
            }
            #[cfg(feature = "telemetry")]
            observe_default_pipeline_stage(state_block, "overlays", t_overlay_start);
            if let (Some(timings), Some(start)) = (timings.as_deref_mut(), overlay_start) {
                timings.execution_tx_overlay_ms = to_ms(start.elapsed());
            }

            let fee_postprocessing_required: Vec<bool> = txs
                .iter()
                .map(|_| {
                    transaction_requires_fee_postprocessing(
                        &state_block.pipeline,
                        &state_block.nexus,
                    )
                })
                .collect();
            let data_triggers_enabled =
                state_block
                    .world
                    .triggers
                    .data_triggers()
                    .iter()
                    .any(|(_, action)| {
                        !action.repeats.is_depleted()
                            && crate::smartcontracts::isi::triggers::trigger_is_enabled(
                                action.metadata(),
                            )
                    });

            #[cfg(feature = "telemetry")]
            let t_access_start = Instant::now();
            let access_start = timings.as_ref().map(|_| Instant::now());
            let derive_access = |(idx, tx): (usize, &&SignedTransaction)| {
                if stateless_rejections[idx].is_some() {
                    return (crate::pipeline::access::AccessSet::new(), None);
                }
                let (mut set, mut source) = match &prepared_overlays[idx] {
                    Ok(PreparedBlockExecution::Overlay(prepared)) => {
                        derive_for_prepared_overlay_with_source(
                            tx,
                            &*state_block,
                            prepared.overlay.as_ref(),
                            prepared.prepared_contract.as_ref(),
                            prepared.access_log.as_ref(),
                            dynamic_prepass,
                        )
                    }
                    Ok(PreparedBlockExecution::LiveBatch) => (
                        crate::pipeline::access::AccessSet::global(),
                        Some(AccessSetSource::ConservativeFallback),
                    ),
                    Err(_) => derive_for_transaction_with_source(
                        tx,
                        Some(&*state_block),
                        crate::pipeline::access::IvmStrategy::Conservative,
                    ),
                };
                if let Ok(PreparedBlockExecution::Overlay(prepared)) = &prepared_overlays[idx]
                    && !matches!(
                        source,
                        Some(AccessSetSource::ManifestHints | AccessSetSource::EntrypointHints)
                    )
                    && let Some(fence_key) = prepared.access_fence.scheduler_write_key()
                {
                    set.add_write(fence_key.to_owned());
                    source = Some(AccessSetSource::ConservativeFallback);
                }
                (set, source)
            };
            let derived: Vec<_> = if workers > 1 {
                if let Some(pool) = pool.as_ref() {
                    pool.install(|| txs.par_iter().enumerate().map(derive_access).collect())
                } else {
                    txs.par_iter().enumerate().map(derive_access).collect()
                }
            } else {
                txs.iter().enumerate().map(derive_access).collect()
            };
            let mut access_sources: Vec<Option<AccessSetSource>> =
                Vec::with_capacity(derived.len());
            let mut access: Vec<crate::pipeline::access::AccessSet> =
                Vec::with_capacity(derived.len());
            for (set, source) in derived {
                access.push(set);
                access_sources.push(source);
            }
            for (idx, set) in access.iter_mut().enumerate() {
                if fee_postprocessing_required[idx] {
                    set.add_write(GLOBAL_WILDCARD_KEY.to_owned());
                }
            }
            let mut access_set_sources = status::AccessSetSourceSummary::default();
            for source in access_sources.into_iter().flatten() {
                match source {
                    AccessSetSource::ManifestHints => {
                        access_set_sources.manifest_hints =
                            access_set_sources.manifest_hints.saturating_add(1);
                    }
                    AccessSetSource::EntrypointHints => {
                        access_set_sources.entrypoint_hints =
                            access_set_sources.entrypoint_hints.saturating_add(1);
                    }
                    AccessSetSource::PrepassMerge => {
                        access_set_sources.prepass_merge =
                            access_set_sources.prepass_merge.saturating_add(1);
                    }
                    AccessSetSource::ConservativeFallback => {
                        access_set_sources.conservative_fallback =
                            access_set_sources.conservative_fallback.saturating_add(1);
                    }
                }
            }
            status::set_access_set_source_summary(access_set_sources);
            #[cfg(feature = "telemetry")]
            {
                let telemetry = state_block.metrics();
                telemetry.inc_pipeline_access_set_source(
                    AccessSetSource::ManifestHints,
                    access_set_sources.manifest_hints,
                );
                telemetry.inc_pipeline_access_set_source(
                    AccessSetSource::EntrypointHints,
                    access_set_sources.entrypoint_hints,
                );
                telemetry.inc_pipeline_access_set_source(
                    AccessSetSource::PrepassMerge,
                    access_set_sources.prepass_merge,
                );
                telemetry.inc_pipeline_access_set_source(
                    AccessSetSource::ConservativeFallback,
                    access_set_sources.conservative_fallback,
                );
            }
            #[cfg(feature = "telemetry")]
            observe_default_pipeline_stage(state_block, "access", t_access_start);
            if let (Some(timings), Some(start)) = (timings.as_deref_mut(), access_start) {
                timings.execution_tx_access_ms = to_ms(start.elapsed());
            }

            let overlays: Vec<
                Option<Result<Arc<TxOverlay>, crate::pipeline::overlay::OverlayBuildError>>,
            > = prepared_overlays
                .iter()
                .map(|result| match result {
                    Ok(PreparedBlockExecution::Overlay(prepared)) => {
                        Some(Ok(Arc::clone(&prepared.overlay)))
                    }
                    Ok(PreparedBlockExecution::LiveBatch) => None,
                    Err(err) => Some(Err(err.clone())),
                })
                .collect();

            // Rebuild snapshot-prepared VM overlays when durable reads are stale or opaque;
            // quarantined VMs follow the same live-state rule because they lack an access log.
            let overlay_rebuild_header = block.header();
            let overlay_for_live_state = |state_ro: &StateBlock<'_>,
                                          idx: usize|
             -> Result<
                Arc<TxOverlay>,
                crate::pipeline::overlay::OverlayBuildError,
            > {
                let tx = txs[idx];
                let is_vm = uses_live_vm_overlay_scheduler(tx.instructions());
                let (stale_durable_read, force_live_rebuild, cache_idx, prepared_argument_record) =
                    match prepared_overlays[idx].as_ref() {
                        Ok(PreparedBlockExecution::Overlay(prepared)) => (
                            prepared
                                .durable_state_reads
                                .as_ref()
                                .is_some_and(|snapshot| !snapshot.is_current(state_ro)),
                            prepared.force_live_rebuild,
                            prepared.cache_idx,
                            prepared.prepared_argument_record.clone(),
                        ),
                        Ok(PreparedBlockExecution::LiveBatch) => {
                            return Err(crate::pipeline::overlay::OverlayBuildError::ContractCall(
                                "mixed batch reached the overlay rebuild path".to_owned(),
                            ));
                        }
                        Err(err) if is_vm && err.may_change_with_live_state() => (
                            false,
                            true,
                            overlay_cache_indices[idx].load(AtomicOrdering::Relaxed),
                            None,
                        ),
                        Err(err) => return Err(err.clone()),
                    };
                let rebuild_quarantined_vm = is_quarantine[idx] && is_vm;
                if !stale_durable_read && !force_live_rebuild && !rebuild_quarantined_vm {
                    return match prepared_overlays[idx].as_ref() {
                        Ok(PreparedBlockExecution::Overlay(prepared)) => {
                            Ok(Arc::clone(&prepared.overlay))
                        }
                        Ok(PreparedBlockExecution::LiveBatch) => {
                            Err(crate::pipeline::overlay::OverlayBuildError::ContractCall(
                                "mixed batch reached the overlay reuse path".to_owned(),
                            ))
                        }
                        Err(err) => Err(err.clone()),
                    };
                }

                let accounts = state_ro.accounts_snapshot();
                let metadata =
                    crate::pipeline::overlay::resolve_streaming_metadata(state_ro, tx.authority());
                // Reuse worker-local prepared artifacts during selective retries.
                let mut ivm_cache = overlay_caches[cache_idx].lock();
                let rebuilt = if rebuild_quarantined_vm {
                    crate::pipeline::overlay::build_overlay_for_transaction_quarantine(
                        tx,
                        accounts,
                        state_ro,
                        q_cycle_cap,
                        upper_cycle_cap,
                        metadata,
                        &mut ivm_cache,
                        prepared_argument_record,
                    )
                    .map(|prepared| prepared.overlay)
                } else {
                    build_prepared_overlay_for_transaction_with_accounts_zk(
                        tx,
                        accounts,
                        state_ro,
                        state_ro.zk().halo2.enabled || state_ro.zk().stark.enabled,
                        &overlay_rebuild_header,
                        metadata,
                        &mut ivm_cache,
                        false,
                        prepared_argument_record,
                    )
                    .map(|prepared| prepared.overlay)
                }?;
                Ok(Arc::new(rebuilt))
            };

            // Intern access keys and partition admitted transactions into DAG components.
            let n = txs.len();
            let dag_start = timings.as_ref().map(|_| Instant::now());
            #[cfg(feature = "telemetry")]
            let t_dag_start = Instant::now();
            // Intern keys per block and convert access sets to ID vectors
            let (key_count, access_ids) = intern_access(&access);

            // Compute a DAG fingerprint for recovery/idempotence checks (stable across peers)
            let dag_fp = dag_fingerprint(key_count, &access_ids, &call_hashes);

            let block_hash = block.hash();
            let expected_dag_fp = state_block
                .kura()
                .read_pipeline_metadata_for_block(height, block_hash)
                .and_then(|sidecar| {
                    expected_pipeline_dag_fingerprint(height, block_hash, &call_hashes, &sidecar)
                });

            // Compare with expected fingerprint when present; warn on mismatch (non-forking).
            if let Some(exp) = expected_dag_fp
                && exp != dag_fp
            {
                let expected_hex = hex::encode(exp);
                let actual_hex = hex::encode(dag_fp);
                iroha_logger::warn!(
                    height,
                    expected=%expected_hex,
                    actual=%actual_hex,
                    "pipeline DAG fingerprint mismatch; continuing with recomputed schedule"
                );
                // Emit a pipeline warning event for subscribers
                state_block.world.push_pipeline_warning(
                    block.header(),
                    "dag_fingerprint_mismatch",
                    &format!(
                        "DAG fingerprint mismatch: expected {expected_hex} != actual {actual_hex}"
                    ),
                );
            }

            // Persist a compact Norito recovery sidecar best-effort.
            #[allow(unused)]
            if persist_pipeline_recovery_sidecar {
                let txs_sidecar: Vec<PipelineTxSnapshot> = prepared_txs
                    .iter()
                    .zip(access.iter())
                    .map(|(prepared, aset)| {
                        PipelineTxSnapshot::compact(
                            prepared.metadata.entrypoint_hash,
                            aset.read_keys.len(),
                            aset.write_keys.len(),
                        )
                    })
                    .collect();

                let dag_snapshot = u32::try_from(key_count).map_or_else(
                    |_| {
                        iroha_logger::warn!(key_count, "pipeline key_count exceeds u32 range");
                        PipelineDagSnapshot {
                            fingerprint: dag_fp,
                            key_count: u32::MAX,
                        }
                    },
                    |count| PipelineDagSnapshot {
                        fingerprint: dag_fp,
                        key_count: count,
                    },
                );

                let mut sidecar =
                    PipelineRecoverySidecar::new(height, block_hash, dag_snapshot, txs_sidecar);
                #[cfg(feature = "zk-preverify")]
                {
                    let proofs = crate::zk::collect_trace_proofs_for_height(height);
                    if !proofs.is_empty() {
                        iroha_logger::debug!(
                            height,
                            count = proofs.len(),
                            "attaching {} trace proof digests to pipeline sidecar",
                            proofs.len()
                        );
                        sidecar.proofs = proofs;
                    }
                }
                match state_block.kura().enqueue_pipeline_metadata(sidecar) {
                    PipelineSidecarEnqueueResult::Enqueued { .. } => {}
                    PipelineSidecarEnqueueResult::RejectedQueueFull { cap } => {
                        iroha_logger::warn!(
                            height,
                            cap,
                            "pipeline recovery sidecar queue is full; skipping best-effort sidecar"
                        );
                    }
                    PipelineSidecarEnqueueResult::RejectedPruneRecovery => {
                        iroha_logger::warn!(
                            height,
                            "pipeline recovery sidecar rejected while Kura is actively pruning or requires prune recovery restart"
                        );
                    }
                }
            }

            // DSF prepass: union adjacent conflicting read/write relations to find independent components
            let mut dsu = DisjointSet::new(n);
            if state_block.pipeline.gpu_key_bucket {
                let mut triplets: Vec<AccessTriplet> = Vec::with_capacity(
                    access_ids
                        .iter()
                        .map(|a| a.reads.len() + a.writes.len())
                        .sum(),
                );
                for (idx, aset) in access_ids.iter().enumerate() {
                    for &k in aset.reads.iter() {
                        triplets.push(AccessTriplet {
                            key: k,
                            tx_index: idx,
                            flag: 0,
                        });
                    }
                    for &k in aset.writes.iter() {
                        triplets.push(AccessTriplet {
                            key: k,
                            tx_index: idx,
                            flag: 1,
                        });
                    }
                }
                gpu::sort_triplets_gpu_or_cpu(&mut triplets);
                union_from_sorted_triplets(&mut dsu, &triplets);
            } else {
                union_access_dependencies(&mut dsu, &access_ids, key_count);
            }
            // Bucket tx indices by component root and sort components deterministically by min (call_hash, idx)
            let mut comps: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
            let mut dsu_copy = dsu.clone();
            for i in 0..n {
                let r = dsu_copy.find(i);
                comps.entry(r).or_default().push(i);
            }
            let mut components: Vec<Vec<usize>> = comps.into_values().collect();
            for comp in components.iter_mut() {
                comp.sort_unstable();
            }
            components.sort_by(|a, b| {
                let min_a = a.iter().map(|&i| (call_hashes[i], i)).min().unwrap();
                let min_b = b.iter().map(|&i| (call_hashes[i], i)).min().unwrap();
                min_a.cmp(&min_b)
            });

            let (row_offsets, cols, indeg) = build_csr(&access_ids, key_count);
            #[cfg(feature = "telemetry")]
            observe_default_pipeline_stage(state_block, "dag", t_dag_start);
            if let (Some(timings), Some(start)) = (timings.as_deref_mut(), dag_start) {
                timings.execution_tx_dag_ms = to_ms(start.elapsed());
            }

            // Deterministic Kahn scheduling uses either wave sort or a ready heap.
            let use_ready_heap = state_block.pipeline.ready_queue_heap;

            #[cfg(feature = "telemetry")]
            let t_sched_start = Instant::now();
            let schedule_start = timings.as_ref().map(|_| Instant::now());
            let order = if crate::pipeline::force_fifo_scheduler() {
                (0..n).collect()
            } else if use_ready_heap {
                schedule_components_ready_heap(&components, &row_offsets, &cols, &call_hashes)
                    .unwrap_or_else(|| {
                        schedule_ready_heap_global(&row_offsets, &cols, &indeg, &call_hashes)
                    })
            } else {
                schedule_components_wave(&components, &row_offsets, &cols, &call_hashes)
                    .unwrap_or_else(|| {
                        schedule_wave_global(&row_offsets, &cols, &indeg, &call_hashes)
                    })
            };
            if debug_trace_scheduler_inputs {
                let ordered_hashes: Vec<_> = order.iter().map(|&idx| call_hashes[idx]).collect();
                eprintln!("[scheduler] call_hash_order={ordered_hashes:?}");
            }
            // Ensure we produced a full topological order
            #[cfg(debug_assertions)]
            if order.len() != n {
                // Emit a brief diagnostic to help tests pinpoint cycles/self-deps
                let mut indeg_s = indeg.clone();
                for &i in &order {
                    let start = row_offsets[i];
                    let end = row_offsets[i + 1];
                    for &v in &cols[start..end] {
                        if indeg_s[v] > 0 {
                            indeg_s[v] -= 1;
                        }
                    }
                }
                let remaining: Vec<usize> = (0..n).filter(|i| indeg_s[*i] > 0).collect();
                eprintln!(
                    "scheduler: incomplete order ({} of {}), remaining={:?}",
                    order.len(),
                    n,
                    remaining
                );
            }
            debug_assert_eq!(order.len(), n, "scheduler must order all transactions");
            #[cfg(feature = "telemetry")]
            observe_default_pipeline_stage(state_block, "schedule", t_sched_start);
            if let (Some(timings), Some(start)) = (timings.as_deref_mut(), schedule_start) {
                timings.execution_tx_schedule_ms = to_ms(start.elapsed());
            }

            let apply_start = timings.as_ref().map(|_| Instant::now());
            let apply_setup_start = timings.as_ref().map(|_| Instant::now());
            let mut apply_setup_ms = 0u64;
            let mut apply_layer_build_ms = 0u64;
            let mut apply_prep_ms = 0u64;
            let mut apply_detached_ms = 0u64;
            let mut apply_merge_ms = 0u64;
            let mut apply_fallback_ms = 0u64;
            let mut apply_quarantine_ms = 0u64;
            let mut apply_sequential_ms = 0u64;
            let mut apply_results_ms = 0u64;
            let mut lane_summaries: BTreeMap<LaneId, LaneSummary> = BTreeMap::new();
            let mut dataspace_summaries: BTreeMap<(LaneId, DataSpaceId), u64> = BTreeMap::new();

            #[cfg(feature = "telemetry")]
            let record_amx_abort =
                |state: &mut StateBlock<'_>, tx_index: usize, stage: &'static str| {
                    let lane_id = routing_decisions[tx_index].lane_id;
                    state.metrics().inc_amx_abort(lane_id, stage);
                };
            #[cfg(not(feature = "telemetry"))]
            let record_amx_abort =
                |_state: &mut StateBlock<'_>, _tx_index: usize, _stage: &'static str| {};

            // Telemetry: update DAG, component, lane, and dataspace metrics for this block
            #[allow(unused_variables)]
            {
                for (idx, decision) in routing_decisions.iter().enumerate() {
                    let summary = lane_summaries.entry(decision.lane_id).or_default();
                    summary.tx_vertices = summary.tx_vertices.saturating_add(1);
                    dataspace_summaries
                        .entry((decision.lane_id, decision.dataspace_id))
                        .and_modify(|count| *count = count.saturating_add(1))
                        .or_insert(1);

                    summary.rbc_bytes_total = summary
                        .rbc_bytes_total
                        .saturating_add(prepared_txs[idx].metadata.encoded_len as u64);
                }

                for (src, decision) in routing_decisions.iter().enumerate() {
                    let start = row_offsets[src];
                    let end = row_offsets[src + 1];
                    if start == end {
                        continue;
                    }
                    let edges_in_lane = cols[start..end]
                        .iter()
                        .filter(|&&child| routing_decisions[child].lane_id == decision.lane_id)
                        .count() as u64;
                    if edges_in_lane > 0
                        && let Some(summary) = lane_summaries.get_mut(&decision.lane_id)
                    {
                        summary.tx_edges = summary.tx_edges.saturating_add(edges_in_lane);
                    }
                }

                for (idx, overlay_result) in overlays.iter().enumerate() {
                    if let Some(Ok(overlay)) = overlay_result {
                        if overlay.is_empty() {
                            continue;
                        }
                        if let Some(summary) =
                            lane_summaries.get_mut(&routing_decisions[idx].lane_id)
                        {
                            summary.overlay_count = summary.overlay_count.saturating_add(1);
                            summary.overlay_instr_total = summary
                                .overlay_instr_total
                                .saturating_add(overlay.instruction_count() as u64);
                            summary.overlay_bytes_total = summary
                                .overlay_bytes_total
                                .saturating_add(overlay.byte_size() as u64);
                        }
                    }
                }

                let vertices_total: u64 = lane_summaries
                    .values()
                    .map(|summary| summary.tx_vertices)
                    .sum();
                let edges_total: u64 = cols.len() as u64;
                let conflict_rate_bps = conflict_rate_bps(vertices_total, edges_total);
                status::set_pipeline_conflict_rate_bps(conflict_rate_bps);
                let overlay_count_total: u64 = lane_summaries
                    .values()
                    .map(|summary| summary.overlay_count)
                    .sum();
                let overlay_instr_total: u64 = lane_summaries
                    .values()
                    .map(|summary| summary.overlay_instr_total)
                    .sum();
                let overlay_bytes_total: u64 = lane_summaries
                    .values()
                    .map(|summary| summary.overlay_bytes_total)
                    .sum();

                // Components (DSF) histogram buckets [1,2,4,8,16,32,64,128] as cumulative counts
                let comp_count: u64 = components.len() as u64;
                let comp_max: u64 = components.iter().map(|c| c.len() as u64).max().unwrap_or(0);
                let thresholds: [u64; 8] = [1, 2, 4, 8, 16, 32, 64, 128];
                let mut comp_buckets = [0u64; 8];
                for c in components.iter() {
                    let sz = c.len() as u64;
                    for (i, &t) in thresholds.iter().enumerate() {
                        if sz <= t {
                            comp_buckets[i] += 1;
                        }
                    }
                }

                #[cfg(feature = "telemetry")]
                {
                    let aggregate_lane = state_block.nexus.routing_policy.default_lane;
                    let telemetry = state_block.metrics();
                    telemetry.set_pipeline_dag(aggregate_lane, vertices_total, edges_total);
                    telemetry.set_pipeline_conflict_rate_bps(aggregate_lane, conflict_rate_bps);
                    telemetry.set_pipeline_components(
                        aggregate_lane,
                        comp_count,
                        comp_max,
                        comp_buckets,
                    );
                    telemetry.set_pipeline_overlays(
                        aggregate_lane,
                        overlay_count_total,
                        overlay_instr_total,
                    );
                    telemetry.set_pipeline_overlay_bytes(aggregate_lane, overlay_bytes_total);
                    for ((lane_id, dataspace_id), tx_served) in &dataspace_summaries {
                        telemetry.record_dataspace_pipeline_summary(
                            *lane_id,
                            *dataspace_id,
                            DataspacePipelineSummary {
                                tx_served: *tx_served,
                            },
                        );
                    }

                    let committed_per_lane = committed_teu_by_lane_from_routes(
                        routing_decisions.iter(),
                        txs.iter().map(|tx| estimate_transaction_teu(tx)),
                    );

                    let fallback_limits = LaneSchedulingLimits::new(
                        u64::from(state_block.nexus.fusion.exit_teu),
                        u64::from(state_block.nexus.da.rotation.window_slots.get()),
                    );
                    let mut lane_limits: BTreeMap<LaneId, LaneSchedulingLimits> = BTreeMap::new();
                    for lane in state_block.nexus.lane_catalog.lanes() {
                        let limits = QueueLimits::lane_limits_from_metadata(lane, fallback_limits);
                        lane_limits.insert(lane.id, limits);
                    }
                    let mut lane_ids: BTreeSet<LaneId> = lane_summaries.keys().copied().collect();
                    lane_ids.extend(committed_per_lane.keys().copied());

                    for lane_id in lane_ids {
                        let limits = lane_limits
                            .get(&lane_id)
                            .copied()
                            .unwrap_or(fallback_limits);
                        let committed = committed_per_lane.get(&lane_id).copied().unwrap_or(0);
                        let headroom = limits.teu_capacity.saturating_sub(committed);
                        telemetry.record_nexus_scheduler_lane_teu(
                            lane_id,
                            LaneTeuGaugeUpdate {
                                capacity: limits.teu_capacity,
                                committed,
                                buckets: NexusLaneTeuBuckets {
                                    floor: committed,
                                    headroom,
                                    must_serve: 0,
                                    circuit_breaker: 0,
                                },
                                trigger_level: 0,
                                starvation_bound_slots: limits.starvation_bound_slots,
                            },
                        );
                    }

                    for &(lane_id, dataspace_id) in dataspace_summaries.keys() {
                        telemetry.record_nexus_scheduler_dataspace_teu(
                            lane_id,
                            dataspace_id,
                            DataspaceTeuGaugeUpdate {
                                backlog: 0,
                                age_slots: 0,
                                virtual_finish: 0,
                            },
                        );
                    }
                }

                let dataspace_activity_snapshot: Vec<status::DataspaceActivitySnapshot> =
                    dataspace_summaries
                        .iter()
                        .map(|((lane_id, dataspace_id), tx_served)| {
                            status::DataspaceActivitySnapshot {
                                lane_id: lane_id.as_u32(),
                                dataspace_id: dataspace_id.as_u64(),
                                tx_served: *tx_served,
                            }
                        })
                        .collect();
                status::set_dataspace_activity_snapshot(dataspace_activity_snapshot);
            }

            let routed_transactions = prepared_txs
                .iter()
                .zip(&routing_decisions)
                .map(|(prepared, decision)| (prepared.metadata.signed_hash, *decision))
                .collect::<Vec<_>>();
            Self::finalize_lane_settlement_evidence(
                block,
                state_block,
                &routed_transactions,
                &lane_summaries,
            )?;

            let mut tx_results: Vec<Option<TransactionResultInner>> = vec![None; n];
            let mut record_result = |idx: usize, result: TransactionResultInner| {
                debug_assert!(
                    idx < tx_results.len(),
                    "record_result index {} out of bounds (len={})",
                    idx,
                    tx_results.len()
                );
                tx_results[idx] = Some(result);
            };

            let execute_live_batch = |state_block_mut: &mut StateBlock<'_>,
                                      idx: usize|
             -> TransactionResultInner {
                let tx = txs[idx];
                debug_assert!(uses_live_batch_scheduler(tx.instructions()));
                let authority = tx.authority().clone();
                let executable_items = match tx.instructions() {
                    Executable::Batch(items) => items.len(),
                    _ => 0,
                };
                let mut state_tx = state_block_mut.transaction();
                let admission = prepare_stateful_admission(
                    &mut state_tx,
                    tx,
                    &authority,
                    &prepared_txs[idx].metadata,
                    routing_decisions[idx],
                    executable_items,
                    block.header().is_genesis(),
                )
                .map_err(|(reason, _)| reason)?;
                let executor = state_tx.world.executor.clone();
                let mut ivm_cache = overlay_caches[0].lock();
                let execution_result = executor.execute_transaction(
                    &mut state_tx,
                    &authority,
                    tx.clone(),
                    &mut ivm_cache,
                );
                drop(ivm_cache);
                if let Err(error) = execution_result {
                    let rejection_reason = TransactionRejectionReason::Validation(error);
                    let gas_used = state_tx.last_tx_gas_used;
                    drop(state_tx);
                    let fee_result = charge_rejected_live_batch_fees(
                        state_block_mut,
                        tx,
                        &authority,
                        gas_used,
                        routing_decisions[idx].lane_id,
                        routing_decisions[idx].dataspace_id,
                        &rejection_reason,
                    );
                    account_rejected_live_batch_gas(state_block_mut, gas_used, &rejection_reason);
                    return match fee_result {
                        Ok(()) => Err(rejection_reason),
                        Err(fee_error) => Err(fee_error),
                    };
                }
                let trigger_sequence = match state_tx.execute_data_triggers_dfs(&authority) {
                    Ok(sequence) => sequence,
                    Err(rejection_reason) => {
                        let gas_used = state_tx.last_tx_gas_used;
                        drop(state_tx);
                        let fee_result = charge_rejected_live_batch_fees(
                            state_block_mut,
                            tx,
                            &authority,
                            gas_used,
                            routing_decisions[idx].lane_id,
                            routing_decisions[idx].dataspace_id,
                            &rejection_reason,
                        );
                        account_rejected_live_batch_gas(
                            state_block_mut,
                            gas_used,
                            &rejection_reason,
                        );
                        return match fee_result {
                            Ok(()) => Err(rejection_reason),
                            Err(fee_error) => Err(fee_error),
                        };
                    }
                };
                commit_stateful_admission_sequence(&mut state_tx, &admission)?;
                let gas_used = state_tx.last_tx_gas_used;
                state_tx.apply();
                if gas_used > 0 {
                    state_block_mut.gas_used_in_block =
                        state_block_mut.gas_used_in_block.saturating_add(gas_used);
                }
                Ok(trigger_sequence)
            };
            if let Some(start) = apply_setup_start {
                apply_setup_ms = to_ms(start.elapsed());
            }
            #[cfg(feature = "telemetry")]
            let t_apply_start = Instant::now();
            #[cfg(feature = "telemetry")]
            let mut layer_widths_global: Vec<u64> = Vec::new();

            // Apply overlays through parallel detached layers or the configured sequential path.
            if state_block.pipeline.parallel_apply {
                use rayon::prelude::*;

                use crate::state::DetachedStateTransactionDelta;

                #[derive(Clone)]
                struct PreparedEntry {
                    idx: usize,
                    authority: AccountId,
                    chunk_size: usize,
                    _log_only: bool,
                }

                // Compute conflict-free layers per DSF component and merge deterministically.
                let layer_build_start = timings.as_ref().map(|_| Instant::now());
                let layers =
                    conflict_free_component_layers(&components, &row_offsets, &cols, &call_hashes)
                        .unwrap_or_else(|| {
                            let global_order =
                                schedule_wave_global(&row_offsets, &cols, &indeg, &call_hashes);
                            global_order.into_iter().map(|idx| vec![idx]).collect()
                        });
                if let Some(start) = layer_build_start {
                    apply_layer_build_ms = to_ms(start.elapsed());
                }
                // Global quarantine collection executed after normal lane
                let mut quarantine_seq: Vec<usize> = Vec::new();
                for layer in layers {
                    // Split current layer into normal/quarantine subsets deterministically
                    let mut layer_norm: Vec<usize> = Vec::new();
                    let mut layer_quar: Vec<usize> = Vec::new();
                    for &idx in &layer {
                        if let Some(reason) = stateless_rejections[idx].take() {
                            record_result(idx, Err(reason));
                            continue;
                        }
                        if idx < is_quarantine.len()
                            && is_quarantine[idx]
                            && !uses_live_batch_scheduler(txs[idx].instructions())
                        {
                            layer_quar.push(idx);
                        } else {
                            layer_norm.push(idx);
                        }
                    }
                    quarantine_seq.extend(layer_quar.into_iter());
                    #[cfg(feature = "telemetry")]
                    {
                        layer_widths_global.push(layer.len() as u64);
                    }
                    {
                        let mut per_lane_widths: BTreeMap<LaneId, u64> = BTreeMap::new();
                        for &idx in &layer {
                            let lane_id = routing_decisions[idx].lane_id;
                            per_lane_widths
                                .entry(lane_id)
                                .and_modify(|count| *count = count.saturating_add(1))
                                .or_insert(1);
                        }
                        for (lane_id, width) in per_lane_widths {
                            let summary = lane_summaries.entry(lane_id).or_default();
                            summary.peak_layer_width = summary.peak_layer_width.max(width);
                            summary.layer_widths.push(width);
                        }
                    }
                    let layer_prep_start = timings.as_ref().map(|_| Instant::now());
                    #[cfg(feature = "telemetry")]
                    let t_layer_prep = Instant::now();
                    let prepare_entry = |idx: usize| {
                        let tx = txs[idx];
                        let overlay = match overlays[idx].as_ref() {
                            None => None,
                            Some(Ok(overlay)) => Some(overlay.as_ref()),
                            Some(Err(err))
                                if uses_live_vm_overlay_scheduler(tx.instructions())
                                    && err.may_change_with_live_state() =>
                            {
                                // Retry state-dependent snapshot failures against live state.
                                None
                            }
                            Some(Err(err)) => return Err((idx, map_overlay_error(err))),
                        };
                        if let Some(overlay) = overlay {
                            if let Some(rejection) = overlay_limit_rejection(
                                overlay,
                                state_block.pipeline.overlay_max_instructions,
                                state_block.pipeline.overlay_max_bytes,
                            ) {
                                return Err((idx, rejection));
                            }
                        }
                        Ok(PreparedEntry {
                            idx,
                            authority: tx.authority().clone(),
                            chunk_size: state_block.pipeline.overlay_chunk_instructions.max(1),
                            _log_only: false,
                        })
                    };
                    let prepared_or_err: Vec<
                        Result<
                            PreparedEntry,
                            (
                                usize,
                                iroha_data_model::transaction::error::TransactionRejectionReason,
                            ),
                        >,
                    > = if workers > 1 {
                        if let Some(pool) = pool.as_ref() {
                            pool.install(|| {
                                layer_norm
                                    .par_iter()
                                    .map(|&idx| prepare_entry(idx))
                                    .collect()
                            })
                        } else {
                            layer_norm
                                .par_iter()
                                .map(|&idx| prepare_entry(idx))
                                .collect()
                        }
                    } else {
                        layer_norm.iter().map(|&idx| prepare_entry(idx)).collect()
                    };
                    #[cfg(feature = "telemetry")]
                    {
                        let (aggregate_lane, elapsed_ms) = observe_default_pipeline_stage(
                            state_block,
                            "layers_prep",
                            t_layer_prep,
                        );
                        state_block
                            .metrics()
                            .observe_amx_prepare_ms(aggregate_lane, elapsed_ms);
                    }
                    if let (Some(_), Some(start)) = (timings.as_ref(), layer_prep_start) {
                        apply_prep_ms = apply_prep_ms.saturating_add(to_ms(start.elapsed()));
                    }

                    let mut prepared: Vec<PreparedEntry> = Vec::new();
                    for item in prepared_or_err {
                        match item {
                            Ok(p) => {
                                let lane_id = routing_decisions[p.idx].lane_id;
                                let summary = lane_summaries.entry(lane_id).or_default();
                                summary.detached_prepared =
                                    summary.detached_prepared.saturating_add(1);
                                prepared.push(p);
                            }
                            Err((idx, reason)) => {
                                record_amx_abort(state_block, idx, "prepare");
                                record_result(idx, Err(reason));
                            }
                        }
                    }
                    prepared.sort_by_key(|p| (call_hashes[p.idx], p.idx));

                    let layer_exec_start = timings.as_ref().map(|_| Instant::now());
                    #[cfg(feature = "telemetry")]
                    let t_layer_exec = Instant::now();
                    // Prefetch account state and warm overlays in deterministic order.
                    let mut accounts_to_prefetch: BTreeSet<AccountId> = BTreeSet::new();
                    let alias_resolution_time_ms =
                        u64::try_from(state_block._curr_block.creation_time().as_millis())
                            .unwrap_or(u64::MAX);
                    for entry in &prepared {
                        accounts_to_prefetch.insert(entry.authority.clone());
                        if let Some(access_set) = access.get(entry.idx) {
                            for key in access_set.read_keys.iter() {
                                if let Some(account) = parse_account_from_access_key(
                                    &state_block.world,
                                    &state_block.nexus.dataspace_catalog,
                                    key,
                                    alias_resolution_time_ms,
                                ) {
                                    accounts_to_prefetch.insert(account);
                                }
                            }
                            for key in access_set.write_keys.iter() {
                                if let Some(account) = parse_account_from_access_key(
                                    &state_block.world,
                                    &state_block.nexus.dataspace_catalog,
                                    key,
                                    alias_resolution_time_ms,
                                ) {
                                    accounts_to_prefetch.insert(account);
                                }
                            }
                        }
                        if let Some(Some(Ok(overlay))) = overlays.get(entry.idx) {
                            let _ = warm_overlay_chunk(overlay, entry.chunk_size);
                        }
                    }
                    for account_id in accounts_to_prefetch {
                        let _ = prefetch_account_stores(state_block, &account_id);
                    }
                    let detached_is_genesis =
                        block.header().is_genesis() && state_block.block_hashes.is_empty();
                    let eval_detached = |p: &PreparedEntry| {
                        if let Some(Some(Ok(ovl))) = overlays.get(p.idx) {
                            if matches!(
                                &*state_block.world.executor,
                                crate::executor::Executor::UserProvided(_)
                            ) {
                                return (p.idx, None, Some(DetachedFallbackReason::UserExecutor));
                            }
                            if ovl.has_durable_state_changes()
                                || prepared_overlays[p.idx]
                                    .as_ref()
                                    .ok()
                                    .is_some_and(|prepared| {
                                        matches!(
                                            prepared,
                                            PreparedBlockExecution::Overlay(overlay)
                                                if overlay.durable_state_reads.is_some()
                                                    || overlay.force_live_rebuild
                                        )
                                    })
                            {
                                return (p.idx, None, Some(DetachedFallbackReason::DurableState));
                            }
                            let mut delta = DetachedStateTransactionDelta::default();
                            let mut unsupported = false;
                            let mut reject: Option<TransactionRejectionReason> = None;
                            for instr in ovl.instructions() {
                                if is_detached_asset_transfer(instr) {
                                    if detached_is_genesis || ovl.instruction_count() != 1 {
                                        unsupported = true;
                                        break;
                                    }
                                }
                                if !detached_is_genesis
                                    && let Some(target) = detached_metadata_target(instr)
                                    && let Some(reason) = detached_metadata_rejection(
                                        &delta,
                                        &state_block.world,
                                        &p.authority,
                                        target,
                                        alias_resolution_time_ms,
                                    )
                                {
                                    reject = Some(reason);
                                    break;
                                }
                                match crate::executor::execute_instruction_detached(
                                    &p.authority,
                                    instr,
                                    &mut delta,
                                ) {
                                    Ok(()) => {}
                                    Err(iroha_data_model::ValidationFail::InternalError(_)) => {
                                        unsupported = true;
                                        break;
                                    }
                                    Err(e) => {
                                        reject = Some(TransactionRejectionReason::Validation(e));
                                        break;
                                    }
                                }
                            }
                            reject.map_or_else(
                                || {
                                    if unsupported {
                                        (
                                            p.idx,
                                            None,
                                            Some(DetachedFallbackReason::UnsupportedInstruction),
                                        )
                                    } else if fee_postprocessing_required[p.idx]
                                        && (data_triggers_enabled
                                            || !delta.supports_detached_fee_postprocessing())
                                    {
                                        (
                                            p.idx,
                                            None,
                                            Some(DetachedFallbackReason::FeePostprocessing),
                                        )
                                    } else {
                                        (p.idx, Some(Ok(delta)), None)
                                    }
                                },
                                |r| {
                                    (
                                        p.idx,
                                        Some(Err(r)),
                                        Some(DetachedFallbackReason::RejectedEval),
                                    )
                                },
                            )
                        } else {
                            (p.idx, None, Some(DetachedFallbackReason::OverlayError))
                        }
                    };
                    let deltas_vec: Vec<(
                        usize,
                        Option<Result<DetachedStateTransactionDelta, TransactionRejectionReason>>,
                        Option<DetachedFallbackReason>,
                    )> = if workers > 1 {
                        if let Some(pool) = pool.as_ref() {
                            pool.install(|| prepared.par_iter().map(eval_detached).collect())
                        } else {
                            prepared.par_iter().map(eval_detached).collect()
                        }
                    } else {
                        prepared.iter().map(eval_detached).collect()
                    };
                    // Optimize lookups during merge: Vec<Option<..>> indexed by tx index
                    let mut deltas: Vec<
                        Option<Result<DetachedStateTransactionDelta, TransactionRejectionReason>>,
                    > = vec![None; n];
                    let mut detached_fallback_reasons: Vec<Option<DetachedFallbackReason>> =
                        vec![None; n];
                    for (idx, maybe, reason) in deltas_vec {
                        if idx < n {
                            deltas[idx] = maybe;
                            detached_fallback_reasons[idx] = reason;
                        }
                    }
                    #[cfg(feature = "telemetry")]
                    {
                        let metrics = state_block.metrics();
                        let (aggregate_lane, elapsed_ms) = observe_default_pipeline_stage(
                            state_block,
                            "layers_exec",
                            t_layer_exec,
                        );
                        metrics.observe_ivm_exec_ms(aggregate_lane, elapsed_ms);
                    }
                    if let (Some(_), Some(start)) = (timings.as_ref(), layer_exec_start) {
                        apply_detached_ms =
                            apply_detached_ms.saturating_add(to_ms(start.elapsed()));
                    }
                    #[cfg(feature = "telemetry")]
                    let t_layer_merge = Instant::now();
                    let layer_merge_start = timings.as_ref().map(|_| Instant::now());
                    let mut layer_fallback_ms = 0u64;
                    // Detached deltas contain only one source-signed transparent transfer.

                    let mut apply_overlay_sequential =
                        |state_block_mut: &mut StateBlock<'_>,
                         lane_summaries_mut: &mut BTreeMap<LaneId, LaneSummary>,
                         idx: usize|
                         -> TransactionResultInner {
                            let fallback_start = timings.as_ref().map(|_| Instant::now());
                            let lane_id = routing_decisions[idx].lane_id;
                            {
                                let summary = lane_summaries_mut.entry(lane_id).or_default();
                                summary.detached_fallback =
                                    summary.detached_fallback.saturating_add(1);
                                if let Some(reason) = detached_fallback_reasons[idx] {
                                    summary.detached_fallback_reasons.add(reason);
                                }
                            }
                            let tx = txs[idx];
                            let hash = prepared_txs[idx].metadata.entrypoint_hash;
                            if uses_live_batch_scheduler(tx.instructions()) {
                                return execute_live_batch(state_block_mut, idx);
                            }
                            let overlay = match overlay_for_live_state(state_block_mut, idx) {
                                Ok(overlay) => overlay,
                                Err(err) => {
                                    record_amx_abort(state_block_mut, idx, "prepare");
                                    return Err(map_overlay_error(&err));
                                }
                            };
                            record_pure_access_reads(state_block_mut, access.get(idx));
                            if let Some(rejection) = overlay_limit_rejection(
                                overlay.as_ref(),
                                state_block_mut.pipeline.overlay_max_instructions,
                                state_block_mut.pipeline.overlay_max_bytes,
                            ) {
                                record_amx_abort(state_block_mut, idx, "prepare");
                                return Err(rejection);
                            }
                            let authority = tx.authority().clone();
                            let chunk_size =
                                state_block_mut.pipeline.overlay_chunk_instructions.max(1);
                            let result = apply_signed_overlay_transaction(
                                state_block_mut,
                                tx,
                                &authority,
                                &prepared_txs[idx].metadata,
                                overlay.as_ref(),
                                routing_decisions[idx],
                                chunk_size,
                                block.header().is_genesis(),
                            );
                            if let Err(reason) = &result {
                                iroha_logger::debug!(
                                    tx=%hash,
                                    block=%block.hash(),
                                    reason=?reason,
                                    "Transaction rejected"
                                );
                                trace_tx_eval("reject(fallback)", hash, tx, &authority);
                            } else {
                                trace_tx_eval("ok(fallback)", hash, tx, &authority);
                            }
                            if let Some(start) = fallback_start {
                                layer_fallback_ms =
                                    layer_fallback_ms.saturating_add(to_ms(start.elapsed()));
                            }
                            result
                        };

                    let simple_transfer_batch = !prepared.is_empty()
                        && {
                            let precheck_tx = state_block.transaction();
                            prepared.iter().all(|p| {
                                !fee_postprocessing_required[p.idx]
                                    && !crate::validation_fee::transaction_has_validation_fee_metadata(
                                        txs[p.idx],
                                    )
                                    && matches!(
                                        deltas.get(p.idx),
                                        Some(Some(Ok(delta)))
                                            if delta.supports_uncontrolled_single_transfer_batch(&precheck_tx)
                                    )
                            })
                        };

                    if simple_transfer_batch {
                        const SIMPLE_TRANSFER_BATCH_CHUNK: usize = 4_096;

                        for prepared_chunk in prepared.chunks(SIMPLE_TRANSFER_BATCH_CHUNK) {
                            for p in prepared_chunk {
                                record_pure_access_reads(state_block, access.get(p.idx));
                            }

                            let mut state_tx = state_block.transaction();
                            let mut batch_successes = 0usize;
                            let mut aborts: Vec<(usize, &'static str)> = Vec::new();

                            for p in prepared_chunk {
                                let tx = txs[p.idx];
                                let hash = prepared_txs[p.idx].metadata.entrypoint_hash;
                                let admission = match prepare_stateful_admission(
                                    &mut state_tx,
                                    tx,
                                    &p.authority,
                                    &prepared_txs[p.idx].metadata,
                                    routing_decisions[p.idx],
                                    tx.instructions().instruction_count() as usize,
                                    block.header().is_genesis(),
                                ) {
                                    Ok(admission) => admission,
                                    Err((reason, trace)) => {
                                        aborts.push((p.idx, "commit"));
                                        record_result(p.idx, Err(reason));
                                        trace_tx_eval(trace, hash, tx, &p.authority);
                                        continue;
                                    }
                                };

                                let result = match deltas.get(p.idx) {
                                    Some(Some(Ok(delta))) => delta
                                        .merge_uncontrolled_single_transfer_into_transaction(
                                            &mut state_tx,
                                            &p.authority,
                                        )
                                        .unwrap_or_else(|| {
                                            Err(TransactionRejectionReason::Validation(
                                                iroha_data_model::ValidationFail::NotPermitted(
                                                    "detached transfer is not eligible for batch merge"
                                                        .to_owned(),
                                                ),
                                            ))
                                        }),
                                    _ => Err(TransactionRejectionReason::Validation(
                                        iroha_data_model::ValidationFail::NotPermitted(
                                            "detached transfer batch lost its prechecked delta"
                                                .to_owned(),
                                        ),
                                    )),
                                };

                                match result {
                                    Ok(trigger_sequence) => {
                                        if let Err(reason) = commit_stateful_admission_sequence(
                                            &mut state_tx,
                                            &admission,
                                        ) {
                                            aborts.push((p.idx, "commit"));
                                            record_result(p.idx, Err(reason));
                                            continue;
                                        }
                                        batch_successes = batch_successes.saturating_add(1);
                                        record_result(p.idx, Ok(trigger_sequence));
                                        let lane_id = routing_decisions[p.idx].lane_id;
                                        let summary = lane_summaries.entry(lane_id).or_default();
                                        summary.detached_merged =
                                            summary.detached_merged.saturating_add(1);
                                        trace_tx_eval("ok(prepared-merge)", hash, tx, &p.authority);
                                    }
                                    Err(reason) => {
                                        aborts.push((p.idx, "commit"));
                                        record_result(p.idx, Err(reason));
                                        trace_tx_eval(
                                            "reject(prepared-merge)",
                                            hash,
                                            tx,
                                            &p.authority,
                                        );
                                    }
                                }
                            }

                            if batch_successes > 0 {
                                // Clear the overlay hash so apply flushes per-transaction transcripts.
                                state_tx.tx_call_hash = None;
                                state_tx.apply();
                                state_block
                                    .add_committed_fragments(batch_successes.saturating_sub(1));
                            } else {
                                drop(state_tx);
                            }
                            for (idx, stage) in aborts {
                                record_amx_abort(state_block, idx, stage);
                            }
                        }
                    } else {
                        for p in prepared {
                            match deltas.get(p.idx).cloned().flatten() {
                                Some(Ok(delta)) => {
                                    // Record pure reads (read_keys minus write_keys) before applying this tx
                                    record_pure_access_reads(state_block, access.get(p.idx));
                                    let tx = txs[p.idx];
                                    let hash = prepared_txs[p.idx].metadata.entrypoint_hash;
                                    let mut state_tx = state_block.transaction();
                                    let admission = match prepare_stateful_admission(
                                        &mut state_tx,
                                        tx,
                                        &p.authority,
                                        &prepared_txs[p.idx].metadata,
                                        routing_decisions[p.idx],
                                        tx.instructions().instruction_count() as usize,
                                        block.header().is_genesis(),
                                    ) {
                                        Ok(admission) => admission,
                                        Err((reason, trace)) => {
                                            drop(state_tx);
                                            record_amx_abort(state_block, p.idx, "commit");
                                            record_result(p.idx, Err(reason));
                                            trace_tx_eval(trace, hash, tx, &p.authority);
                                            continue;
                                        }
                                    };
                                    let single_transfer_result = if fee_postprocessing_required
                                        [p.idx]
                                    {
                                        delta
                                                .merge_single_transfer_effects_into_transaction(
                                                    &mut state_tx,
                                                    &p.authority,
                                                )
                                                .map(|result| {
                                                    result.and_then(|()| {
                                                        let overlay = overlays[p.idx]
                                                            .as_ref()
                                                            .expect("detached delta requires an overlay")
                                                            .as_ref()
                                                            .map_err(map_overlay_error)?;
                                                        charge_fees_for_applied_overlay_with_encoded_len(
                                                            &mut state_tx,
                                                            &p.authority,
                                                            tx,
                                                            overlay.as_ref(),
                                                            prepared_txs[p.idx].metadata.encoded_len,
                                                        )
                                                        .map_err(TransactionRejectionReason::Validation)?;
                                                        state_tx
                                                            .execute_data_triggers_dfs(&p.authority)
                                                    })
                                                })
                                    } else {
                                        delta.merge_single_transfer_into_transaction(
                                            &mut state_tx,
                                            &p.authority,
                                        )
                                    };
                                    if let Some(result) = single_transfer_result {
                                        match result {
                                            Ok(trigger_sequence) => {
                                                if let Err(reason) =
                                                    commit_stateful_admission_sequence(
                                                        &mut state_tx,
                                                        &admission,
                                                    )
                                                {
                                                    drop(state_tx);
                                                    record_amx_abort(state_block, p.idx, "commit");
                                                    record_result(p.idx, Err(reason));
                                                    continue;
                                                }
                                                state_tx.apply();
                                                record_result(p.idx, Ok(trigger_sequence));
                                                let lane_id = routing_decisions[p.idx].lane_id;
                                                let summary =
                                                    lane_summaries.entry(lane_id).or_default();
                                                summary.detached_merged =
                                                    summary.detached_merged.saturating_add(1);
                                                trace_tx_eval(
                                                    "ok(prepared-merge)",
                                                    hash,
                                                    tx,
                                                    &p.authority,
                                                );
                                            }
                                            Err(reason) => {
                                                drop(state_tx);
                                                record_amx_abort(state_block, p.idx, "commit");
                                                match reason {
                                                    TransactionRejectionReason::Validation(_) => {
                                                        let result = apply_overlay_sequential(
                                                            state_block,
                                                            &mut lane_summaries,
                                                            p.idx,
                                                        );
                                                        record_result(p.idx, result);
                                                    }
                                                    other => {
                                                        record_result(p.idx, Err(other));
                                                    }
                                                }
                                            }
                                        }
                                        continue;
                                    }
                                    // A successful detached evaluation is currently guaranteed to
                                    // contain exactly one transfer. Keep a conservative fallback so
                                    // any future extension must opt into a dedicated merge path.
                                    drop(state_tx);
                                    let result = apply_overlay_sequential(
                                        state_block,
                                        &mut lane_summaries,
                                        p.idx,
                                    );
                                    let result_is_err = result.is_err();
                                    record_result(p.idx, result);
                                    if result_is_err {
                                        record_amx_abort(state_block, p.idx, "commit");
                                    }
                                    continue;
                                }
                                Some(Err(reason)) => {
                                    record_amx_abort(state_block, p.idx, "exec");
                                    match reason {
                                        TransactionRejectionReason::Validation(_) => {
                                            let result = apply_overlay_sequential(
                                                state_block,
                                                &mut lane_summaries,
                                                p.idx,
                                            );
                                            record_result(p.idx, result);
                                        }
                                        other => {
                                            let tx = txs[p.idx];
                                            let hash = prepared_txs[p.idx].metadata.entrypoint_hash;
                                            record_result(p.idx, Err(other));
                                            trace_tx_eval(
                                                "reject(prepared-delta)",
                                                hash,
                                                tx,
                                                &p.authority,
                                            );
                                        }
                                    }
                                }
                                None => {
                                    let result = apply_overlay_sequential(
                                        state_block,
                                        &mut lane_summaries,
                                        p.idx,
                                    );
                                    record_result(p.idx, result);
                                }
                            }
                        }
                    }
                    #[cfg(feature = "telemetry")]
                    {
                        let metrics = state_block.metrics();
                        let (aggregate_lane, elapsed_ms) = observe_default_pipeline_stage(
                            state_block,
                            "layers_merge",
                            t_layer_merge,
                        );
                        metrics.observe_amx_commit_ms(aggregate_lane, elapsed_ms);
                    }
                    if let Some(start) = layer_merge_start {
                        let merge_total = to_ms(start.elapsed());
                        apply_merge_ms = apply_merge_ms
                            .saturating_add(merge_total.saturating_sub(layer_fallback_ms));
                        apply_fallback_ms = apply_fallback_ms.saturating_add(layer_fallback_ms);
                    }
                }
                // Execute quarantine transactions sequentially in deterministic order (hash, idx)
                if !quarantine_seq.is_empty() {
                    quarantine_seq.sort_by_key(|&i| (call_hashes[i], i));
                    let quarantine_start = timings.as_ref().map(|_| Instant::now());
                    #[cfg(feature = "telemetry")]
                    let t_quarantine = Instant::now();
                    for &idx in quarantine_seq.iter() {
                        if idx >= txs.len() {
                            continue;
                        }
                        let tx = txs[idx];
                        if let Some(reason) = stateless_rejections[idx].take() {
                            record_result(idx, Err(reason));
                            continue;
                        }
                        let overlay = match overlay_for_live_state(state_block, idx) {
                            Ok(overlay) => overlay,
                            Err(err) => {
                                record_result(idx, Err(map_overlay_error(&err)));
                                continue;
                            }
                        };
                        let lane_id = routing_decisions[idx].lane_id;
                        let summary = lane_summaries.entry(lane_id).or_default();
                        summary.quarantine_executed = summary.quarantine_executed.saturating_add(1);
                        if let Some(rejection) = overlay_limit_rejection(
                            overlay.as_ref(),
                            state_block.pipeline.overlay_max_instructions,
                            state_block.pipeline.overlay_max_bytes,
                        ) {
                            record_result(idx, Err(rejection));
                            continue;
                        }
                        let chunk_size = state_block.pipeline.overlay_chunk_instructions.max(1);
                        let result = apply_signed_overlay_transaction(
                            state_block,
                            tx,
                            tx.authority(),
                            &prepared_txs[idx].metadata,
                            overlay.as_ref(),
                            routing_decisions[idx],
                            chunk_size,
                            block.header().is_genesis(),
                        );
                        if matches!(
                            result,
                            Err(
                                iroha_data_model::transaction::error::TransactionRejectionReason::AccountDoesNotExist(
                                    _
                                )
                            )
                        ) {
                            record_amx_abort(state_block, idx, "commit");
                            record_result(idx, result);
                            continue;
                        }
                        let result_is_err = result.is_err();
                        record_result(idx, result);
                        if result_is_err {
                            record_amx_abort(state_block, idx, "exec");
                        }
                    }
                    #[cfg(feature = "telemetry")]
                    observe_default_pipeline_stage(state_block, "quarantine", t_quarantine);
                    if let (Some(_), Some(start)) = (timings.as_ref(), quarantine_start) {
                        apply_quarantine_ms =
                            apply_quarantine_ms.saturating_add(to_ms(start.elapsed()));
                    }
                }
            } else {
                let seq_start = timings.as_ref().map(|_| Instant::now());
                for &idx in &order {
                    let tx = txs[idx];
                    let hash = prepared_txs[idx].metadata.entrypoint_hash;
                    if let Some(reason) = stateless_rejections[idx].take() {
                        record_result(idx, Err(reason));
                        continue;
                    }
                    if uses_live_batch_scheduler(tx.instructions()) {
                        let result = execute_live_batch(state_block, idx);
                        if result.is_err() {
                            record_amx_abort(state_block, idx, "exec");
                        }
                        record_result(idx, result);
                        continue;
                    }
                    let overlay = match overlay_for_live_state(state_block, idx) {
                        Ok(overlay) => overlay,
                        Err(err) => {
                            record_amx_abort(state_block, idx, "prepare");
                            record_result(idx, Err(map_overlay_error(&err)));
                            continue;
                        }
                    };
                    if let Some(rejection) = overlay_limit_rejection(
                        overlay.as_ref(),
                        state_block.pipeline.overlay_max_instructions,
                        state_block.pipeline.overlay_max_bytes,
                    ) {
                        record_amx_abort(state_block, idx, "prepare");
                        record_result(idx, Err(rejection));
                        continue;
                    }
                    let authority = tx.authority();
                    let chunk_size = state_block.pipeline.overlay_chunk_instructions.max(1);
                    let result = apply_signed_overlay_transaction(
                        state_block,
                        tx,
                        authority,
                        &prepared_txs[idx].metadata,
                        overlay.as_ref(),
                        routing_decisions[idx],
                        chunk_size,
                        block.header().is_genesis(),
                    );
                    if matches!(
                        result,
                        Err(
                            iroha_data_model::transaction::error::TransactionRejectionReason::AccountDoesNotExist(
                                _
                            )
                        )
                    ) {
                        record_amx_abort(state_block, idx, "commit");
                        record_result(idx, result);
                        continue;
                    }
                    match &result {
                        Err(reason) => {
                            iroha_logger::debug!(tx=%hash, block=%block.hash(), reason=?reason, "Transaction rejected");
                            trace_tx_eval("reject(seq)", hash, tx, authority);
                        }
                        Ok(trigger_sequence) => {
                            iroha_logger::debug!(tx=%hash, block=%block.hash(), trigger_sequence=?trigger_sequence, "Transaction approved");
                            trace_tx_eval("ok(seq)", hash, tx, authority);
                        }
                    }
                    let result_is_err = result.is_err();
                    record_result(idx, result);
                    if result_is_err {
                        record_amx_abort(state_block, idx, "exec");
                    }
                }
                if let (Some(_), Some(start)) = (timings.as_ref(), seq_start) {
                    apply_sequential_ms =
                        apply_sequential_ms.saturating_add(to_ms(start.elapsed()));
                }
            }

            let apply_results_start = timings.as_ref().map(|_| Instant::now());
            super::set_pipeline_status_snapshots(&lane_summaries);
            #[cfg(feature = "telemetry")]
            {
                let aggregate_lane = state_block.nexus.routing_policy.default_lane;
                if layer_widths_global.is_empty() {
                    for summary in lane_summaries.values() {
                        if summary.tx_vertices > 0 {
                            layer_widths_global.push(summary.tx_vertices);
                        }
                    }
                }

                let telemetry = state_block.metrics();
                let block_height = state_block._curr_block.height().get();
                let mut lane_ids: BTreeSet<LaneId> = lane_summaries.keys().copied().collect();
                if lane_ids.is_empty() {
                    lane_ids.insert(aggregate_lane);
                }

                for lane_id in lane_ids.iter().copied() {
                    let summary = lane_summaries.entry(lane_id).or_default();
                    if summary.layer_widths.is_empty() {
                        if summary.tx_vertices > 0 {
                            summary.layer_widths.push(summary.tx_vertices);
                            summary.peak_layer_width = summary.tx_vertices;
                        } else {
                            summary.peak_layer_width = 0;
                        }
                    }

                    let mut sorted_widths = summary.layer_widths.clone();
                    sorted_widths.sort_unstable();
                    let layer_count = sorted_widths.len() as u64;
                    let sum: u64 = sorted_widths.iter().copied().sum();
                    let avg = if layer_count > 0 {
                        (sum + (layer_count / 2)) / layer_count
                    } else {
                        0
                    };
                    let median = if sorted_widths.is_empty() {
                        0
                    } else if sorted_widths.len() % 2 == 1 {
                        sorted_widths[sorted_widths.len() / 2]
                    } else {
                        u64::midpoint(
                            sorted_widths[sorted_widths.len() / 2 - 1],
                            sorted_widths[sorted_widths.len() / 2],
                        )
                    };
                    let util_pct = if summary.peak_layer_width > 0 {
                        (avg.saturating_mul(100)).saturating_div(summary.peak_layer_width)
                    } else {
                        0
                    };
                    let mut buckets = [0u64; 8];
                    for width in &sorted_widths {
                        for (idx, threshold) in PIPELINE_LAYER_WIDTH_THRESHOLDS.iter().enumerate() {
                            if *width <= *threshold {
                                buckets[idx] += 1;
                            }
                        }
                    }

                    telemetry.record_lane_pipeline_summary(
                        lane_id,
                        LanePipelineSummary {
                            block_height,
                            tx_vertices: summary.tx_vertices,
                            tx_edges: summary.tx_edges,
                            overlay_count: summary.overlay_count,
                            overlay_instr_total: summary.overlay_instr_total,
                            overlay_bytes_total: summary.overlay_bytes_total,
                            rbc_chunks: summary.rbc_chunks,
                            rbc_bytes_total: summary.rbc_bytes_total,
                            peak_layer_width: summary.peak_layer_width,
                            layer_count,
                            avg_layer_width: avg,
                            median_layer_width: median,
                            scheduler_utilization_pct: util_pct,
                            layer_width_buckets: SchedulerLayerWidthBuckets::from(buckets),
                            detached_prepared: summary.detached_prepared,
                            detached_merged: summary.detached_merged,
                            detached_fallback: summary.detached_fallback,
                            quarantine_executed: summary.quarantine_executed,
                        },
                    );
                }
                telemetry.update_lane_finality_lag(block_height);

                let det_prepared_total: u64 =
                    lane_summaries.values().map(|s| s.detached_prepared).sum();
                let det_merged_total: u64 =
                    lane_summaries.values().map(|s| s.detached_merged).sum();
                let det_fallback_total: u64 =
                    lane_summaries.values().map(|s| s.detached_fallback).sum();
                let det_fallback_reasons_total = lane_summaries
                    .values()
                    .fold(DetachedFallbackReasons::default(), |acc, summary| {
                        acc.merge(summary.detached_fallback_reasons)
                    });
                let quarantine_total: u64 =
                    lane_summaries.values().map(|s| s.quarantine_executed).sum();

                telemetry.set_pipeline_detached_prepared(aggregate_lane, det_prepared_total);
                telemetry.set_pipeline_detached_merged(aggregate_lane, det_merged_total);
                telemetry.set_pipeline_detached_fallback(aggregate_lane, det_fallback_total);
                telemetry.set_pipeline_detached_fallback_reason(
                    aggregate_lane,
                    "fee_postprocessing",
                    det_fallback_reasons_total.fee_postprocessing,
                );
                telemetry.set_pipeline_detached_fallback_reason(
                    aggregate_lane,
                    "user_executor",
                    det_fallback_reasons_total.user_executor,
                );
                telemetry.set_pipeline_detached_fallback_reason(
                    aggregate_lane,
                    "durable_state",
                    det_fallback_reasons_total.durable_state,
                );
                telemetry.set_pipeline_detached_fallback_reason(
                    aggregate_lane,
                    "unsupported_instruction",
                    det_fallback_reasons_total.unsupported_instruction,
                );
                telemetry.set_pipeline_detached_fallback_reason(
                    aggregate_lane,
                    "rejected_eval",
                    det_fallback_reasons_total.rejected_eval,
                );
                telemetry.set_pipeline_detached_fallback_reason(
                    aggregate_lane,
                    "overlay_error",
                    det_fallback_reasons_total.overlay_error,
                );
                telemetry.set_pipeline_quarantine_executed(aggregate_lane, quarantine_total);

                if layer_widths_global.is_empty() {
                    telemetry.set_pipeline_peak_layer_width(aggregate_lane, 0);
                    telemetry.set_pipeline_layer_count(aggregate_lane, 0);
                    telemetry.set_pipeline_scheduler_utilization_pct(aggregate_lane, 0);
                    telemetry.set_pipeline_layer_avg_median(aggregate_lane, 0, 0);
                    telemetry.set_pipeline_layer_width_hist(aggregate_lane, [0; 8]);
                } else {
                    let peak_layer_width = layer_widths_global.iter().copied().max().unwrap_or(0);
                    telemetry.set_pipeline_peak_layer_width(aggregate_lane, peak_layer_width);
                    let layer_count = layer_widths_global.len() as u64;
                    telemetry.set_pipeline_layer_count(aggregate_lane, layer_count);
                    let sum_global: u64 = layer_widths_global.iter().sum();
                    let avg = if layer_count > 0 {
                        (sum_global + (layer_count / 2)) / layer_count
                    } else {
                        0
                    };
                    let util_pct = if peak_layer_width > 0 {
                        (avg.saturating_mul(100)).saturating_div(peak_layer_width)
                    } else {
                        0
                    };
                    telemetry.set_pipeline_scheduler_utilization_pct(aggregate_lane, util_pct);
                    let mut sorted = layer_widths_global.clone();
                    sorted.sort_unstable();
                    let median = if sorted.is_empty() {
                        0
                    } else if sorted.len() % 2 == 1 {
                        sorted[sorted.len() / 2]
                    } else {
                        u64::midpoint(sorted[sorted.len() / 2 - 1], sorted[sorted.len() / 2])
                    };
                    telemetry.set_pipeline_layer_avg_median(aggregate_lane, avg, median);
                    let mut buckets = [0u64; 8];
                    for width in sorted {
                        for (idx, threshold) in PIPELINE_LAYER_WIDTH_THRESHOLDS.iter().enumerate() {
                            if width <= *threshold {
                                buckets[idx] += 1;
                            }
                        }
                    }
                    telemetry.set_pipeline_layer_width_hist(aggregate_lane, buckets);
                }
            }

            for (idx, maybe) in stateless_rejections.iter_mut().enumerate() {
                if let Some(reason) = maybe.take() {
                    record_result(idx, Err(reason));
                }
            }

            // Persist results in serialized payload order.
            let mut hashes: Vec<_> = Vec::with_capacity(n);
            let mut ordered_results: Vec<TransactionResultInner> = Vec::with_capacity(n);
            for idx in 0..n {
                hashes.push(call_hashes[idx]);
                let result = tx_results[idx].take().unwrap_or_else(|| {
                    debug_assert!(false, "missing transaction result for idx {idx}");
                    Err(TransactionRejectionReason::Validation(
                        iroha_data_model::ValidationFail::InternalError(format!(
                            "missing transaction result for idx {idx}"
                        )),
                    ))
                });
                ordered_results.push(result);
            }
            if let Some(start) = apply_results_start {
                apply_results_ms = to_ms(start.elapsed());
            }

            let transaction_event_hashes: Vec<_> = prepared_txs
                .iter()
                .map(|prepared| Some(prepared.metadata.signed_hash))
                .collect();
            Self::execute_deterministic_pipeline_triggers(
                block,
                state_block,
                &transaction_event_hashes,
                &ordered_results,
                &routing_decisions,
            )?;

            let time_triggers_start = timings.as_ref().map(|_| Instant::now());
            let (time_trgs, mut time_trg_hashes, mut time_trg_results) =
                state_block.execute_time_triggers(&block.header());
            if let (Some(timings), Some(start)) = (timings.as_deref_mut(), time_triggers_start) {
                timings.execution_tx_time_triggers_ms = to_ms(start.elapsed());
            }
            #[cfg(test)]
            execute_soracloud_mailbox_runtime(state_block);
            let pruned_sealed_commitments =
                crate::tx::prune_expired_sealed_commitments(state_block);
            if pruned_sealed_commitments > 0 {
                iroha_logger::debug!(
                    count = pruned_sealed_commitments,
                    "pruned expired sealed transaction commitments"
                );
            }
            let finalize_start = timings.as_ref().map(|_| Instant::now());
            let digest_submit_start = timings.as_ref().map(|_| Instant::now());
            let fastpq_digest_batch = state_block.submit_transfer_transcript_digest_batch();
            if let (Some(timings), Some(start)) = (timings.as_deref_mut(), digest_submit_start) {
                timings.execution_tx_finalize_digest_submit_ms = to_ms(start.elapsed());
            }
            let dataspaces_start = timings.as_ref().map(|_| Instant::now());
            let mut fastpq_entry_dataspaces = std::collections::BTreeMap::new();
            for (idx, entry_hash) in call_hashes.iter().enumerate() {
                fastpq_entry_dataspaces.insert(
                    iroha_crypto::Hash::from(*entry_hash),
                    routing_decisions[idx].dataspace_id,
                );
            }
            for entry_hash in &time_trg_hashes {
                fastpq_entry_dataspaces.insert(
                    iroha_crypto::Hash::from(*entry_hash),
                    DataSpaceId::UNIVERSAL,
                );
            }
            hashes.append(&mut time_trg_hashes);
            ordered_results.append(&mut time_trg_results);
            if let (Some(timings), Some(start)) = (timings.as_deref_mut(), dataspaces_start) {
                timings.execution_tx_finalize_dataspaces_ms = to_ms(start.elapsed());
            }

            let tx_set_start = timings.as_ref().map(|_| Instant::now());
            let mut tx_set_hashes = hashes.clone();
            tx_set_hashes.sort_unstable();
            let tx_set_hash =
                crate::fastpq::tx_set_hash_from_ordered_hashes(tx_set_hashes.iter().copied());
            state_block.set_fastpq_tx_set_hash(tx_set_hash);
            state_block.set_fastpq_entry_dataspaces(fastpq_entry_dataspaces);
            if let (Some(timings), Some(start)) = (timings.as_deref_mut(), tx_set_start) {
                timings.execution_tx_finalize_tx_set_ms = to_ms(start.elapsed());
            }

            let transcripts_start = timings.as_ref().map(|_| Instant::now());
            let fastpq_transcripts =
                state_block.drain_transfer_transcripts_with_pending(fastpq_digest_batch);
            if let (Some(timings), Some(start)) = (timings.as_deref_mut(), transcripts_start) {
                timings.execution_tx_finalize_transcripts_ms = to_ms(start.elapsed());
            }
            let axt_start = timings.as_ref().map(|_| Instant::now());
            let axt_envelopes = state_block.drain_axt_envelopes();
            let batch_transfer_outcomes = state_block.drain_batch_transfer_outcomes();
            let axt_policy_snapshot = state_block.axt_policy_snapshot();
            let trigger_completions = state_block.world.trigger_completions();
            if let (Some(timings), Some(start)) = (timings.as_deref_mut(), axt_start) {
                timings.execution_tx_finalize_axt_ms = to_ms(start.elapsed());
            }
            let set_results_start = timings.as_ref().map(|_| Instant::now());
            block
                .set_transaction_results_with_transcripts(
                    time_trgs,
                    hashes.as_slice(),
                    ordered_results,
                    fastpq_transcripts,
                    axt_envelopes,
                    axt_policy_snapshot,
                )
                .map_err(|_| BlockValidationError::MerkleRootMismatch)?;
            block.set_trigger_completions(trigger_completions);
            block
                .set_batch_transfer_outcomes(batch_transfer_outcomes)
                .map_err(|_| BlockValidationError::MerkleRootMismatch)?;
            if sccp_root_validation == SccpRootValidation::Enforce {
                Self::validate_sccp_commitment_root(block)?;
            }
            if let (Some(timings), Some(start)) = (timings.as_deref_mut(), set_results_start) {
                timings.execution_tx_finalize_set_results_ms = to_ms(start.elapsed());
            }
            if let (Some(timings), Some(start)) = (timings.as_deref_mut(), finalize_start) {
                let finalize_ms = to_ms(start.elapsed());
                let known_finalize_ms = timings
                    .execution_tx_finalize_digest_submit_ms
                    .saturating_add(timings.execution_tx_finalize_dataspaces_ms)
                    .saturating_add(timings.execution_tx_finalize_tx_set_ms)
                    .saturating_add(timings.execution_tx_finalize_transcripts_ms)
                    .saturating_add(timings.execution_tx_finalize_axt_ms)
                    .saturating_add(timings.execution_tx_finalize_set_results_ms);
                timings.execution_tx_finalize_ms = finalize_ms;
                timings.execution_tx_finalize_other_ms =
                    finalize_ms.saturating_sub(known_finalize_ms);
            }
            #[cfg(feature = "telemetry")]
            observe_default_pipeline_stage(state_block, "apply", t_apply_start);
            if let (Some(timings), Some(start)) = (timings.as_deref_mut(), apply_start) {
                let apply_ms = to_ms(start.elapsed());
                let known_apply_ms = apply_setup_ms
                    .saturating_add(apply_layer_build_ms)
                    .saturating_add(apply_prep_ms)
                    .saturating_add(apply_detached_ms)
                    .saturating_add(apply_merge_ms)
                    .saturating_add(apply_fallback_ms)
                    .saturating_add(apply_quarantine_ms)
                    .saturating_add(apply_sequential_ms)
                    .saturating_add(apply_results_ms)
                    .saturating_add(timings.execution_tx_time_triggers_ms)
                    .saturating_add(timings.execution_tx_finalize_ms);
                timings.execution_tx_apply_ms = apply_ms;
                timings.execution_tx_apply_setup_ms = apply_setup_ms;
                timings.execution_tx_apply_layer_build_ms = apply_layer_build_ms;
                timings.execution_tx_apply_prep_ms = apply_prep_ms;
                timings.execution_tx_apply_detached_ms = apply_detached_ms;
                timings.execution_tx_apply_merge_ms = apply_merge_ms;
                timings.execution_tx_apply_fallback_ms = apply_fallback_ms;
                timings.execution_tx_apply_quarantine_ms = apply_quarantine_ms;
                timings.execution_tx_apply_sequential_ms = apply_sequential_ms;
                timings.execution_tx_apply_results_ms = apply_results_ms;
                timings.execution_tx_apply_other_ms = apply_ms.saturating_sub(known_apply_ms);
            }
            Ok(())
        }

        /// Like [`Self::validate`], but without the static check part.
        ///
        /// Useful for cases when the block is assumed to be valid:
        ///
        /// - When block is created by the node
        /// - For Explorer, which is not interested in validation and only needs
        ///   state changes
        pub fn validate_unchecked(
            mut block: SignedBlock,
            state_block: &mut StateBlock<'_>,
        ) -> WithEvents<ValidBlock> {
            assert!(
                block.header().is_genesis() || signed_block_entrypoints_are_canonical(&block),
                "unchecked block payload is not in canonical transaction entrypoint order"
            );
            Self::validate_staged_merge_reference(&block, state_block)
                .expect("unchecked certified merge block requires its exact pre-staged sidecar");
            let exec_witness_guard = (!state_block.replay_compatibility)
                .then(crate::sumeragi::witness::exec_witness_guard);
            Self::validate_and_record_transactions(&mut block, state_block, None, false)
                .expect("unchecked block should have internally consistent entrypoint hashes");
            if let Err(error) = validate_axt_envelopes(&block, state_block) {
                panic!("AXT envelope validation failed on unchecked block: {error}");
            }
            Self::validate_staged_merge_execution_authorization(&block, state_block).expect(
                "unchecked certified merge execution requires exact post-effect authorization",
            );
            if !state_block.replay_compatibility {
                state_block.capture_exec_witness();
            }
            drop(exec_witness_guard);
            WithEvents::new(ValidBlock::new_unverified(block))
        }

        /// Add additional signature for [`Self`]
        ///
        /// # Errors
        ///
        /// If given signature doesn't match block hash
        pub fn add_signature(
            &mut self,
            signature: BlockSignature,
            topology: &Topology,
        ) -> Result<(), SignatureVerificationError> {
            use SignatureVerificationError::{Other, UnknownSignatory, UnknownSignature};

            let signatory = usize::try_from(signature.index()).map_err(|_err| UnknownSignatory)?;
            let signatory = topology.as_ref().get(signatory).ok_or(UnknownSignatory)?;

            if matches!(topology.role(signatory), Role::Leader | Role::Undefined) {
                return Err(UnknownSignatory);
            }

            signature
                .signature()
                .verify_hash(signatory.public_key(), self.as_ref().hash())
                .map_err(|_err| UnknownSignature)?;

            self.block.add_signature(signature).map_err(|_err| Other)?;
            self.clear_signatures_verified();
            Ok(())
        }

        /// Replace block's signatures. Returns previous block signatures
        ///
        /// # Errors
        ///
        /// - Replacement signatures don't contain the leader signature
        /// - Replacement signatures contain unknown signatories
        /// - Replacement signatures contain incorrect signatures
        /// - Replacement signatures contain duplicate signatures
        pub fn replace_signatures(
            &mut self,
            signatures: BTreeSet<BlockSignature>,
            topology: &Topology,
        ) -> WithEvents<Result<BTreeSet<BlockSignature>, SignatureVerificationError>> {
            let mut seen = BTreeSet::new();
            for signature in &signatures {
                let signer = match usize::try_from(signature.index()) {
                    Ok(idx) => idx,
                    Err(_) => {
                        return WithEvents::new(Err(SignatureVerificationError::UnknownSignatory));
                    }
                };
                if !seen.insert(signer) {
                    return WithEvents::new(Err(SignatureVerificationError::DuplicateSignature {
                        signer,
                    }));
                }
            }
            let was_verified = self.signatures_verified;
            let Ok(prev_signatures) = self.block.replace_signatures(signatures) else {
                return WithEvents::new(Err(SignatureVerificationError::Other));
            };
            self.clear_signatures_verified();

            let result = if let Err(err) = Self::is_commit(self.as_ref(), topology) {
                self.block
                    .replace_signatures(prev_signatures)
                    .expect("INTERNAL BUG: invalid signatures in block");
                self.signatures_verified = was_verified;
                Err(err)
            } else {
                Ok(prev_signatures)
            };

            WithEvents::new(result)
        }

        /// Transition block to [`CommittedBlock`].
        ///
        /// # Errors
        ///
        /// - Block is missing the leader signature
        /// - Block doesn't have enough valid signatures
        pub fn commit(self, topology: &Topology) -> WithCommittedBlockEvents {
            WithEvents::new(
                match Self::is_commit_internal(self.as_ref(), topology, self.signatures_verified) {
                    Err(err) => Err((Box::new(self), Box::new(err.into()))),
                    Ok(()) => Ok(CommittedBlock(self)),
                },
            )
        }

        /// Commit using the exact cryptographically verified Sumeragi-v2 finality artifact.
        ///
        /// This is the production Sumeragi-v2 finality path that replaces a
        /// block-signature quorum with a verified finality artifact. It
        /// reauthenticates the artifact and binds its header, canonical
        /// resultless proposal digest, exact result-bearing execution digest,
        /// and execution commitment to this validated block before changing
        /// the lifecycle type.
        ///
        /// Other explicitly named APIs can also omit the ordinary quorum:
        /// [`Self::commit_with_signers`] accepts a caller-authorized bypass,
        /// while [`Self::commit_unchecked`] intentionally performs no block
        /// signature checks.
        pub fn commit_with_verified_v2_artifact(
            self,
            artifact: &consensus_v2::finality::V2FinalityArtifact,
            execution_commitment: consensus_v2::ExecutionCommitment,
        ) -> WithCommittedBlockEvents {
            let validation = (|| -> Result<(), BlockValidationError> {
                artifact.verify().map_err(|error| {
                    BlockValidationError::V2FinalityAuthorityInvalid(error.to_string())
                })?;
                artifact
                    .validate_for_header(&self.block.header())
                    .map_err(|error| {
                        BlockValidationError::V2FinalityAuthorityInvalid(error.to_string())
                    })?;
                let proposal_wire_hash =
                    self.block.canonical_proposal_wire_hash().map_err(|error| {
                        BlockValidationError::V2FinalityAuthorityInvalid(error.to_string())
                    })?;
                let executed_block_wire = self.block.encode_wire().map_err(|error| {
                    BlockValidationError::V2FinalityAuthorityInvalid(error.to_string())
                })?;
                let executed_block_wire_len =
                    u64::try_from(executed_block_wire.len()).map_err(|_| {
                        BlockValidationError::V2FinalityAuthorityInvalid(
                            "executed block wire length does not fit u64".to_owned(),
                        )
                    })?;
                let executed_block_wire_hash = Hash::new(&executed_block_wire);
                if proposal_wire_hash != artifact.subject.payload_hash
                    || executed_block_wire_len
                        != artifact
                            .commit_qc
                            .execution_commitment
                            .executed_block_wire_len
                    || executed_block_wire_hash
                        != artifact
                            .commit_qc
                            .execution_commitment
                            .executed_block_wire_hash
                    || execution_commitment != artifact.commit_qc.execution_commitment
                {
                    return Err(BlockValidationError::V2FinalityAuthorityInvalid(
                        "artifact differs from the canonical proposal wire, exact executed block wire, or deterministic execution"
                            .to_owned(),
                    ));
                }
                Ok(())
            })();
            WithEvents::new(match validation {
                Ok(()) => Ok(CommittedBlock(self)),
                Err(error) => Err((Box::new(self), Box::new(error))),
            })
        }

        /// Commit using a prevalidated signer set (e.g., from a QC).
        ///
        /// The block signatures are still verified to guard against forged aggregates; `signers`
        /// must match a quorum of signatures present on the block.
        pub fn commit_with_signers(
            self,
            topology: &Topology,
            signers: &BTreeSet<crate::sumeragi::consensus::ValidatorIndex>,
            allow_quorum_bypass: bool,
        ) -> WithCommittedBlockEvents {
            let validation = (|| -> Result<(), SignatureVerificationError> {
                // Ensure the QC-reported signer set matches the expected quorum shape.
                Self::verify_signer_set(topology, signers, allow_quorum_bypass)?;
                // Block signatures can be a trimmed subset when the QC carries the quorum.
                // Validate all present signatures against the topology and ensure they
                // don't contradict the QC signer set.
                if !self.signatures_verified {
                    Self::verify_unique_signers(self.as_ref())?;
                    Self::verify_signatures_against_topology(self.as_ref(), topology)?;
                }
                Ok(())
            })();

            WithEvents::new(match validation {
                Err(err) => Err((Box::new(self), Box::new(err.into()))),
                Ok(()) => Ok(CommittedBlock(self)),
            })
        }

        /// Like [`Self::commit`], but without block signature checks.
        ///
        /// Useful e.g. for Explorer, which assumes all blocks from Iroha are valid, and
        /// only executes them to produce state changes.
        pub fn commit_unchecked(self) -> WithEvents<CommittedBlock> {
            WithEvents::new(CommittedBlock(self))
        }

        /// Validate and commit block if possible.
        ///
        /// The difference from calling [`Self::validate_keep_voting_block`] + [`ValidBlock::commit`]
        /// is that signatures are eagerly checked first.
        #[allow(clippy::too_many_arguments)]
        pub fn commit_keep_voting_block<'state, F: Fn(PipelineEventBox)>(
            block: SignedBlock,
            topology: &Topology,
            expected_chain_id: &ChainId,
            genesis_account: &AccountId,
            time_source: &TimeSource,
            state: &'state State,
            voting_block: &mut Option<VotingBlock>,
            soft_fork: bool,
            send_events: F,
        ) -> WithEvents<Result<(CommittedBlock, StateBlock<'state>), Error>> {
            if let Err(err) = Self::is_commit(&block, topology) {
                // Emit a rejection event for this block before returning the error.
                let ev = PipelineEventBox::from(BlockEvent {
                    header: block.header(),
                    status: BlockStatus::Rejected(map_sig_err_to_reason(&err)),
                });
                send_events(ev);
                return WithEvents::new(Err((Box::new(block), Box::new(err.into()))));
            }

            let result = Self::validate_keep_voting_block(
                block,
                topology,
                expected_chain_id,
                genesis_account,
                time_source,
                state,
                voting_block,
                soft_fork,
            )
            .unpack(&send_events);

            match result {
                Ok((block, state_block)) => {
                    WithEvents::new(Ok((CommittedBlock(block), state_block)))
                }
                Err((signed_block, err)) => {
                    // Emit a rejection event carrying the signed block header for visibility.
                    let ev = PipelineEventBox::from(BlockEvent {
                        header: signed_block.header(),
                        status: BlockStatus::Rejected(map_block_err_to_reason(err.as_ref())),
                    });
                    send_events(ev);
                    WithEvents::new(Err((signed_block, err)))
                }
            }
        }

        /// Check if block satisfy requirements to be committed
        ///
        /// # Errors
        ///
        /// - Block is missing the leader signature
        /// - Block doesn't have enough signatures for quorum
        pub(crate) fn is_commit(
            block: &SignedBlock,
            topology: &Topology,
        ) -> Result<(), SignatureVerificationError> {
            Self::is_commit_internal(block, topology, false)
        }

        fn is_commit_internal(
            block: &SignedBlock,
            topology: &Topology,
            signatures_verified: bool,
        ) -> Result<(), SignatureVerificationError> {
            if !block.header().is_genesis() {
                if !signatures_verified {
                    Self::verify_unique_signers(block)?;
                    Self::verify_leader_signature(block, topology)?;
                    Self::verify_signatures_against_topology(block, topology)?;
                }

                let SignatureTally {
                    present: present_signatures,
                    counted: votes_count,
                    set_b_signatures,
                } = commit_signature_tally(block, topology);

                iroha_logger::info!(
                    signatures_present = present_signatures,
                    votes = votes_count,
                    set_b_signatures,
                    min_votes = topology.min_votes_for_commit(),
                    topo_len = topology.as_ref().len(),
                    block_hash = %block.hash(),
                    "verifying block commit quorum"
                );
                if votes_count < topology.min_votes_for_commit() {
                    return Err(SignatureVerificationError::NotEnoughSignatures {
                        votes_count,
                        min_votes_for_commit: topology.min_votes_for_commit(),
                    });
                }
            }
            Ok(())
        }

        /// Fallibly add additional signatures for [`Self`].
        ///
        /// # Errors
        ///
        /// Returns [`iroha_crypto::Error::Signing`] when the configured signing
        /// backend rejects the private-key material or finalized block header hash.
        pub fn try_sign(
            &mut self,
            key_pair: &KeyPair,
            topology: &Topology,
        ) -> Result<(), iroha_crypto::Error> {
            let signatory_idx = topology
                .position(key_pair.public_key())
                .expect("INTERNAL BUG: Node is not in topology");

            self.block.try_sign(key_pair.private_key(), signatory_idx)?;
            self.clear_signatures_verified();
            Ok(())
        }

        /// Add additional signatures for [`Self`].
        pub fn sign(&mut self, key_pair: &KeyPair, topology: &Topology) {
            self.try_sign(key_pair, topology)
                .expect("signing should succeed for a valid validator key and block header");
        }

        #[cfg(test)]
        pub(crate) fn new_dummy(leader_private_key: &PrivateKey) -> Self {
            Self::new_dummy_and_modify_header(leader_private_key, |_| {})
        }

        #[cfg(test)]
        pub(crate) fn new_dummy_and_modify_header(
            leader_private_key: &PrivateKey,
            f: impl FnOnce(&mut BlockHeader),
        ) -> Self {
            let merkle_root = MerkleTree::<TransactionEntrypoint>::default().root();
            let mut header =
                BlockHeader::new(nonzero_ext::nonzero!(2_u64), None, merkle_root, None, 0, 0);
            f(&mut header);
            if header.confidential_features().is_none() {
                header.set_confidential_features(Some(EMPTY_CONFIDENTIAL_FEATURE_DIGEST));
            }
            let builder = BlockBuilder(Chained {
                header,
                transactions: Vec::new(),
                da_commitments: None,
                da_proof_policies: None,
                da_pin_intents: None,
                previous_roster_evidence: None,
                npos_consensus_effects: None,
                execution_context: None,
            });
            let default_policies = crate::da::proof_policy_bundle(
                &iroha_config::parameters::actual::LaneConfig::default(),
            );
            let unverified_block = builder
                .with_da_proof_policies(Some(default_policies))
                .sign(leader_private_key)
                .unpack(|_| {});

            Self::new_unverified(SignedBlock::presigned(
                unverified_block.signature,
                unverified_block.header,
                unverified_block
                    .transactions
                    .into_iter()
                    .map(Into::into)
                    .collect(),
            ))
        }
    }

    impl From<ValidBlock> for SignedBlock {
        fn from(source: ValidBlock) -> Self {
            source.block
        }
    }

    impl AsRef<SignedBlock> for ValidBlock {
        fn as_ref(&self) -> &SignedBlock {
            &self.block
        }
    }

    #[cfg(any(test, feature = "iroha-core-tests"))]
    impl AsMut<SignedBlock> for ValidBlock {
        fn as_mut(&mut self) -> &mut SignedBlock {
            &mut self.block
        }
    }

    #[test]
    fn dummy_block_populates_proof_policy_hash() {
        let kp = crate::block::checked_keypair_with_algorithm(Algorithm::BlsNormal);
        let block = ValidBlock::new_dummy(kp.private_key());

        assert!(block.as_ref().header().da_proof_policies_hash().is_some());
    }

    #[cfg(test)]
    mod tests {
        include!("block/tests/valid_block/part_1.rs");
        include!("block/tests/valid_block/part_2.rs");
        include!("block/tests/valid_block/part_3.rs");
        include!("block/tests/valid_block/part_4.rs");
    }

    #[test]
    fn rejected_block_emits_rejection_event() {
        use iroha_data_model::peer::PeerId;
        use iroha_data_model::{isi::Log, transaction::TransactionBuilder};
        use iroha_logger::Level;
        use iroha_test_samples::{SAMPLE_GENESIS_ACCOUNT_ID, gen_account_in};
        use std::{borrow::Cow, time::Duration};

        use crate::{
            kura::Kura, query::store::LiveQueryStore, sumeragi::network_topology::Topology,
            tx::AcceptedTransaction,
        };

        // Build a fresh state (height = 0)
        let kura = Kura::blank_kura_for_testing();
        let query_handle = LiveQueryStore::start_test();
        let state = State::new(World::default(), kura, query_handle);

        // Topology with two peers (consensus required);
        // only leader will sign the block, causing rejection on commit check.
        let kp1 = crate::block::checked_keypair();
        let kp2 = crate::block::checked_keypair();
        let peer1 = PeerId::new(kp1.public_key().clone());
        let peer2 = PeerId::new(kp2.public_key().clone());
        let topology = Topology::new(vec![peer1, peer2]);
        let chain_id: ChainId = "chain".parse().unwrap();

        // Create a signed block with only leader signature
        let (account_id, keypair) = gen_account_in("dummy");
        let mut builder = TransactionBuilder::new(
            chain_id.clone(),
            account_id,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        );
        builder.set_creation_time(Duration::from_millis(0));
        let tx = builder
            .with_instructions([Log::new(Level::INFO, "dummy".to_owned())])
            .sign(keypair.private_key());
        let accepted = AcceptedTransaction::new_unchecked(Cow::Owned(tx));
        let unverified_block = BlockBuilder::new(vec![accepted])
            .chain(
                topology.view_change_index(),
                state.view().latest_block().as_deref(),
            )
            .sign(kp1.private_key())
            .unpack(|_| {});

        // Attempt commit_keep_voting_block: should reject due to insufficient signatures
        let genesis_account = SAMPLE_GENESIS_ACCOUNT_ID.clone();
        let time_source = iroha_primitives::time::TimeSource::new_system();
        let mut voting_block = None;

        let events = std::cell::RefCell::new(Vec::new());
        let result = ValidBlock::commit_keep_voting_block(
            unverified_block.into(),
            &topology,
            &chain_id,
            &genesis_account,
            &time_source,
            &state,
            &mut voting_block,
            false,
            |e| events.borrow_mut().push(e),
        )
        .unpack(|_| {});

        assert!(
            result.is_err(),
            "commit should fail with insufficient signatures"
        );
        // Ensure we emitted a rejection Block event
        assert!(events.borrow().iter().any(|ev| match ev {
            PipelineEventBox::Block(be) => matches!(be.status, BlockStatus::Rejected(_)),
            _ => false,
        }));
    }
}

mod commit {
    use super::*;

    /// Represents a block accepted by consensus.
    /// Every [`Self`] will have a different height.
    #[derive(Debug, Clone)]
    pub struct CommittedBlock(pub(super) ValidBlock);

    impl From<CommittedBlock> for ValidBlock {
        fn from(source: CommittedBlock) -> Self {
            source.0
        }
    }

    impl From<CommittedBlock> for SignedBlock {
        fn from(source: CommittedBlock) -> Self {
            source.0.into()
        }
    }

    impl AsRef<SignedBlock> for CommittedBlock {
        fn as_ref(&self) -> &SignedBlock {
            self.0.as_ref()
        }
    }

    #[cfg(any(test, feature = "iroha-core-tests"))]
    impl AsMut<SignedBlock> for CommittedBlock {
        fn as_mut(&mut self) -> &mut SignedBlock {
            self.0.as_mut()
        }
    }

    #[cfg(all(test, feature = "app_api"))]
    mod axt_validation_tests {
        use std::{collections::BTreeMap, time::Duration};

        use iroha_data_model::nexus::{
            AssetHandle, AxtBinding, AxtDescriptor, AxtEnvelopeRecord, AxtHandleFragment,
            AxtPolicyBinding, AxtPolicyEntry, AxtPolicySnapshot, AxtProofEnvelope,
            AxtProofFragment, AxtTouchFragment, AxtTouchSpec, GroupBinding, HandleBudget,
            HandleSubject, ProofBlob, RemoteSpendIntent, SpendOp, TouchManifest,
        };
        use iroha_primitives::time::TimeSource;

        use super::*;
        use crate::{
            block::valid::validate_axt_envelopes,
            kura::Kura,
            query::store::LiveQueryStore,
            state::{State, World},
        };

        const ACCOUNT_FROM_LITERAL: &str = "sorauﾛ1PﾉｳﾇmEｴWｵebHﾑ6ﾔﾙｲヰiwuCWErJ7uｽoPGｱﾔnjﾑKﾋTCW2PV";
        const ACCOUNT_TO_LITERAL: &str = "sorauﾛ1NfｷgﾉﾓﾉBｦKﾌﾘﾒoﾇﾂﾛrG81ﾋjWﾎﾕVncwﾌSｱ3pﾘﾋﾉhUS9Q76";

        fn binding_for_descriptor(descriptor: &AxtDescriptor) -> AxtBinding {
            descriptor.binding().expect("descriptor binding")
        }

        fn sample_handle(
            binding: AxtBinding,
            lane: LaneId,
            dsid: DataSpaceId,
            expiry_slot: u64,
            manifest_root: [u8; 32],
        ) -> AxtHandleFragment {
            AxtHandleFragment {
                handle: AssetHandle {
                    scope: vec!["transfer".to_owned()],
                    subject: HandleSubject {
                        account: ACCOUNT_FROM_LITERAL.to_owned(),
                        origin_dsid: Some(dsid),
                    },
                    budget: HandleBudget {
                        remaining: "10".parse().expect("canonical handle quantity"),
                        per_use: Some("10".parse().expect("canonical handle quantity")),
                    },
                    handle_era: 1,
                    sub_nonce: 1,
                    group_binding: GroupBinding {
                        composability_group_id: vec![0; 32],
                        epoch_id: 1,
                    },
                    target_lane: lane,
                    axt_binding: binding,
                    manifest_view_root: manifest_root,
                    expiry_slot,
                    max_clock_skew_ms: Some(0),
                },
                intent: RemoteSpendIntent {
                    asset_dsid: dsid,
                    op: SpendOp {
                        kind: "transfer".to_owned(),
                        from: ACCOUNT_FROM_LITERAL.to_owned(),
                        to: ACCOUNT_TO_LITERAL.to_owned(),
                        amount: Some("5".parse().expect("canonical spend quantity")),
                    },
                },
                proof: None,
                amount: Some("5".parse().expect("canonical fragment quantity")),
                amount_commitment: None,
            }
        }

        fn proof_blob_for(
            dsid: DataSpaceId,
            manifest_root: [u8; 32],
            proof_seed: &[u8],
            expiry_slot: u64,
        ) -> ProofBlob {
            proof_blob_for_with_amount(dsid, manifest_root, proof_seed, expiry_slot, None, None)
        }

        fn proof_blob_for_with_amount(
            dsid: DataSpaceId,
            manifest_root: [u8; 32],
            proof_seed: &[u8],
            expiry_slot: u64,
            committed_amount: Option<u128>,
            amount_commitment: Option<[u8; 32]>,
        ) -> ProofBlob {
            let source_tx_commitment = test_digest(b"axt-block-test:source-tx", &[proof_seed]);
            let claim_digest = test_digest(b"axt-block-test:claim", &[proof_seed]);
            let witness_commitment = test_digest(b"axt-block-test:witness", &[proof_seed]);
            let policy_commitment = test_digest(b"axt-block-test:policy", &[&manifest_root[..]]);
            let binding = iroha_data_model::nexus::AxtFastpqBinding {
                parameter: fastpq_prover::AXT_DEFAULT_PARAMETER.to_owned(),
                source_dsid: dsid.as_u64(),
                source_dataspace: format!("test-dataspace-{}", dsid.as_u64()),
                source_receipt_id: format!(
                    "receipt-{}",
                    hex::encode(source_tx_commitment.as_ref())
                ),
                source_tx_commitment: hex::encode(source_tx_commitment.as_ref()),
                claim_type: "authorization".to_owned(),
                claim_digest: hex::encode(claim_digest.as_ref()),
                witness_commitment: hex::encode(witness_commitment.as_ref()),
                policy_commitment: hex::encode(policy_commitment.as_ref()),
                verified_effect_type: "test_effect".to_owned(),
                corridor: "test-corridor".to_owned(),
                verifier_id: "fastpq".to_owned(),
                verifier_version: "v1".to_owned(),
                target_dsids: vec![dsid.as_u64()],
                effect_binding: None,
            };

            let mut dsid_bytes = [0_u8; 16];
            dsid_bytes[..8].copy_from_slice(&dsid.as_u64().to_le_bytes());
            let mut batch = fastpq_prover::TransitionBatch::new(
                fastpq_prover::AXT_DEFAULT_PARAMETER,
                fastpq_prover::PublicInputs {
                    dsid: dsid_bytes,
                    slot: expiry_slot,
                    old_root: test_digest(b"axt-block-test:old-root", &[proof_seed]).into(),
                    new_root: manifest_root,
                    perm_root: test_digest(b"axt-block-test:perm-root", &[proof_seed]).into(),
                    tx_set_hash: test_digest(b"axt-block-test:tx-set", &[proof_seed]).into(),
                },
            );
            batch.push(fastpq_prover::StateTransition::new(
                b"axt/block/proof".to_vec(),
                proof_seed.to_vec(),
                manifest_root.to_vec(),
                fastpq_prover::OperationKind::MetaSet,
            ));
            batch.sort();
            batch.metadata.insert(
                "entry_hash".to_owned(),
                source_tx_commitment.as_ref().to_vec(),
            );
            fastpq_prover::bind_axt_batch(&mut batch, &binding).expect("bind AXT test batch");
            let proof = fastpq_prover::Prover::canonical(fastpq_prover::AXT_DEFAULT_PARAMETER)
                .expect("FASTPQ prover")
                .prove(&batch)
                .expect("FASTPQ proof");
            let fastpq_payload = fastpq_prover::encode_axt_fastpq_payload(&batch, proof)
                .expect("AXT FASTPQ payload");
            let envelope = AxtProofEnvelope {
                dsid,
                manifest_root,
                da_commitment: None,
                proof: fastpq_payload,
                fastpq_binding: Some(binding),
                committed_amount,
                amount_commitment,
            };
            ProofBlob {
                payload: norito::to_bytes(&envelope).expect("encode proof envelope"),
                expiry_slot: Some(expiry_slot),
            }
        }

        fn proof_blob_for_with_authenticated_amount(
            dsid: DataSpaceId,
            manifest_root: [u8; 32],
            proof_seed: &[u8],
            expiry_slot: u64,
            committed_amount: u128,
        ) -> (ProofBlob, [u8; 32]) {
            let mut proof = proof_blob_for_with_amount(
                dsid,
                manifest_root,
                proof_seed,
                expiry_slot,
                Some(committed_amount),
                None,
            );
            let amount = committed_amount
                .to_string()
                .parse()
                .expect("u128 is a canonical proof quantity");
            let commitment =
                ivm::axt::derive_amount_commitment(dsid, &amount, Some(proof.payload.as_slice()));
            let mut envelope = norito::decode_from_bytes::<AxtProofEnvelope>(&proof.payload)
                .expect("decode proof envelope for commitment binding");
            envelope.amount_commitment = Some(commitment);
            proof.payload =
                norito::to_bytes(&envelope).expect("encode commitment-bound proof envelope");
            (proof, commitment)
        }

        fn test_digest(domain: &[u8], parts: &[&[u8]]) -> iroha_crypto::Hash {
            let mut payload = Vec::new();
            payload.extend_from_slice(domain);
            for part in parts {
                payload.extend_from_slice(part);
            }
            iroha_crypto::Hash::new(payload)
        }

        fn build_block_with_envelopes(
            envelope: AxtEnvelopeRecord,
            snapshot: AxtPolicySnapshot,
        ) -> SignedBlock {
            let (_handle, time_source) = TimeSource::new_mock(Duration::from_millis(0));
            let builder = BlockBuilder::new_with_time_source(Vec::new(), time_source);
            let signer = crate::block::checked_keypair();
            let mut block: SignedBlock = builder
                .chain(0, None)
                .sign(signer.private_key())
                .unpack(|_| {})
                .into();
            let entry_hashes: Vec<HashOf<TransactionEntrypoint>> = Vec::new();
            let results: Vec<TransactionResultInner> = Vec::new();
            block
                .set_transaction_results_with_transcripts(
                    Vec::new(),
                    &entry_hashes,
                    results,
                    BTreeMap::new(),
                    vec![envelope],
                    snapshot,
                )
                .expect("empty test block should attach AXT envelope results");
            block
        }

        fn axt_policy_snapshot_for_validation_test(state: &State) -> AxtPolicySnapshot {
            let mut entries: Vec<_> = state
                .world
                .axt_policies
                .view()
                .iter()
                .map(|(dsid, policy)| AxtPolicyBinding {
                    dsid: *dsid,
                    policy: *policy,
                })
                .collect();
            entries.sort_by_key(|binding| binding.dsid);
            AxtPolicySnapshot {
                version: AxtPolicySnapshot::compute_version(&entries),
                entries,
            }
        }

        fn blank_axt_state() -> State {
            State::new_for_testing(
                World::new(),
                Kura::blank_kura_for_testing(),
                LiveQueryStore::start_test(),
            )
        }

        fn test_axt_policy(
            manifest_root: [u8; 32],
            target_lane: LaneId,
            current_slot: u64,
        ) -> AxtPolicyEntry {
            AxtPolicyEntry {
                manifest_root,
                target_lane,
                min_handle_era: 1,
                min_sub_nonce: 1,
                current_slot,
            }
        }

        fn test_axt_descriptor(dsid: DataSpaceId, include_touch: bool) -> AxtDescriptor {
            AxtDescriptor {
                dsids: vec![dsid],
                touches: include_touch
                    .then(|| AxtTouchSpec {
                        dsid,
                        read: Vec::new(),
                        write: Vec::new(),
                    })
                    .into_iter()
                    .collect(),
            }
        }

        fn empty_axt_touch(dsid: DataSpaceId) -> AxtTouchFragment {
            AxtTouchFragment {
                dsid,
                manifest: TouchManifest {
                    read: Vec::new(),
                    write: Vec::new(),
                },
            }
        }

        fn test_axt_proof(dsid: DataSpaceId, proof: ProofBlob) -> AxtProofFragment {
            AxtProofFragment { dsid, proof }
        }

        #[allow(clippy::type_complexity)]
        fn axt_validation_fixture(
            dsid: u64,
            lane: u32,
            manifest_root: [u8; 32],
            current_slot: u64,
            include_touch: bool,
        ) -> (
            State,
            DataSpaceId,
            LaneId,
            AxtPolicyEntry,
            AxtDescriptor,
            AxtBinding,
        ) {
            let mut state = blank_axt_state();
            let dsid = DataSpaceId::new(dsid);
            let lane = LaneId::new(lane);
            let policy = test_axt_policy(manifest_root, lane, current_slot);
            state.set_axt_policy(dsid, policy);
            let descriptor = test_axt_descriptor(dsid, include_touch);
            let binding = binding_for_descriptor(&descriptor);
            (state, dsid, lane, policy, descriptor, binding)
        }

        #[allow(clippy::type_complexity)]
        fn axt_touch_validation_fixture(
            dsid: u64,
            manifest_root: [u8; 32],
            write: Vec<String>,
        ) -> (
            State,
            DataSpaceId,
            LaneId,
            AxtPolicyEntry,
            AxtDescriptor,
            AxtBinding,
        ) {
            let (state, dsid, lane, policy, _, _) =
                axt_validation_fixture(dsid, 1, manifest_root, 0, false);
            let descriptor = AxtDescriptor {
                dsids: vec![dsid],
                touches: vec![AxtTouchSpec {
                    dsid,
                    read: vec!["orders/".to_owned()],
                    write,
                }],
            };
            let binding = binding_for_descriptor(&descriptor);
            (state, dsid, lane, policy, descriptor, binding)
        }

        macro_rules! test_axt_envelope {
            ($binding:expr, $lane:expr, $descriptor:expr $(, $field:ident: $value:expr)* $(,)?) => {{
                let mut envelope = AxtEnvelopeRecord {
                    binding: $binding,
                    lane: $lane,
                    descriptor: $descriptor,
                    touches: Vec::new(),
                    proofs: Vec::new(),
                    handles: Vec::new(),
                    commit_height: 1,
                };
                $(envelope.$field = $value;)*
                envelope
            }};
        }

        fn validate_test_axt_envelope(
            state: &State,
            envelope: AxtEnvelopeRecord,
        ) -> Result<(), BlockValidationError> {
            let snapshot = axt_policy_snapshot_for_validation_test(state);
            let block = build_block_with_envelopes(envelope, snapshot);
            let state_block = state.block(block.header());
            validate_axt_envelopes(&block, &state_block)
        }

        fn expect_axt_error(
            err: BlockValidationError,
            reason: AxtRejectReason,
            needle: &str,
        ) -> AxtEnvelopeValidationDetails {
            match err {
                BlockValidationError::AxtEnvelopeValidationFailed(details) => {
                    assert_eq!(details.reason, reason);
                    assert!(
                        details.message.contains(needle),
                        "expected `{}` in `{}`",
                        needle,
                        details.message
                    );
                    details
                }
                other => panic!("unexpected error: {other:?}"),
            }
        }

        #[test]
        fn axt_validation_rejects_mismatched_commit_heights() {
            let state = blank_axt_state();
            for commit_height in [0, 2] {
                let descriptor = AxtDescriptor {
                    dsids: vec![DataSpaceId::new(1)],
                    touches: Vec::new(),
                };
                let envelope = test_axt_envelope!(
                    binding_for_descriptor(&descriptor),
                    LaneId::new(0),
                    descriptor,
                    commit_height: commit_height,
                );
                let block = build_block_with_envelopes(envelope, AxtPolicySnapshot::default());
                let state_block = state.block(block.header());

                let err = validate_axt_envelopes(&block, &state_block).unwrap_err();
                expect_axt_error(
                    err,
                    AxtRejectReason::Descriptor,
                    &format!("commit height {commit_height} does not match block height 1"),
                );
            }
        }

        #[test]
        fn axt_validation_rejects_resultless_block_without_policy_snapshot() {
            let state = blank_axt_state();
            let descriptor = test_axt_descriptor(DataSpaceId::new(1), false);
            let envelope = test_axt_envelope!(
                binding_for_descriptor(&descriptor),
                LaneId::new(0),
                descriptor,
            );
            let block = build_block_with_envelopes(envelope, AxtPolicySnapshot::default())
                .canonical_resultless_proposal();
            let state_block = state.block(block.header());

            let err = validate_axt_envelopes(&block, &state_block).unwrap_err();
            let details = expect_axt_error(
                err,
                AxtRejectReason::MissingPolicy,
                "block result is missing its required AXT policy snapshot",
            );
            assert_eq!(
                details.snapshot_version, None,
                "a resultless block must not borrow the live state's snapshot version"
            );
        }

        #[test]
        fn axt_validation_rejects_noncanonical_embedded_policy_snapshots() {
            let state = blank_axt_state();
            let descriptor = test_axt_descriptor(DataSpaceId::new(1), false);
            let envelope = test_axt_envelope!(
                binding_for_descriptor(&descriptor),
                LaneId::new(0),
                descriptor,
            );
            let base = build_block_with_envelopes(envelope, AxtPolicySnapshot::default());
            let policy = test_axt_policy([0x42; 32], LaneId::new(0), 1);
            let first = AxtPolicyBinding {
                dsid: DataSpaceId::new(1),
                policy,
            };
            let second = AxtPolicyBinding {
                dsid: DataSpaceId::new(2),
                policy,
            };
            let duplicate_entries = vec![first, first];
            let reversed_entries = vec![second, first];
            let canonical_entries = vec![first, second];
            let invalid_snapshots = [
                AxtPolicySnapshot {
                    version: AxtPolicySnapshot::compute_version(&duplicate_entries),
                    entries: duplicate_entries,
                },
                AxtPolicySnapshot {
                    version: AxtPolicySnapshot::compute_version(&reversed_entries),
                    entries: reversed_entries,
                },
                AxtPolicySnapshot {
                    version: AxtPolicySnapshot::compute_version(&canonical_entries).wrapping_add(1),
                    entries: canonical_entries,
                },
            ];

            for invalid_snapshot in invalid_snapshots {
                let mut block = base.clone();
                block
                    .replace_axt_policy_snapshot_for_testing(invalid_snapshot)
                    .expect("test block has execution results");
                let state_block = state.block(block.header());
                let err = validate_axt_envelopes(&block, &state_block).unwrap_err();
                expect_axt_error(
                    err,
                    AxtRejectReason::PolicyDenied,
                    "invalid AXT policy snapshot",
                );
            }
        }

        #[test]
        fn axt_validation_rejects_handle_clock_skew_above_config() {
            let (mut state, dsid, lane, policy, descriptor, binding) =
                axt_validation_fixture(99, 0, [0x42; 32], 10, true);
            let mut handle = sample_handle(binding, lane, dsid, 50, policy.manifest_root);
            handle.handle.max_clock_skew_ms = Some(1_000);
            handle.proof = Some(proof_blob_for(
                dsid,
                policy.manifest_root,
                b"handle-clock-skew",
                50,
            ));
            let envelope = test_axt_envelope!(
                binding,
                lane,
                descriptor,
                handles: vec![handle],
            );
            let err = validate_test_axt_envelope(&state, envelope).unwrap_err();
            expect_axt_error(
                err,
                AxtRejectReason::Expiry,
                "max_clock_skew_ms exceeds configured bound",
            );
        }

        #[test]
        fn axt_validation_rejects_duplicate_handle_fragment_key() {
            let (mut state, dsid, lane, policy, descriptor, binding) =
                axt_validation_fixture(7, 1, [0x11; 32], 0, true);
            let handle = sample_handle(binding, lane, dsid, 5, policy.manifest_root);
            let envelope = test_axt_envelope!(
                binding,
                lane,
                descriptor,
                touches: vec![empty_axt_touch(dsid)],
                proofs: vec![test_axt_proof(dsid, proof_blob_for(dsid, policy.manifest_root, b"duplicate-handle", 12))],
                handles: vec![handle.clone(), handle],
            );
            let err = validate_test_axt_envelope(&state, envelope).unwrap_err();
            expect_axt_error(
                err,
                AxtRejectReason::Duplicate,
                "handle fragments are not strictly ordered by producer key",
            );
        }

        #[test]
        fn axt_validation_accepts_cross_lane_handles() {
            let mut state = blank_axt_state();
            let dsid_a = DataSpaceId::new(7);
            let dsid_b = DataSpaceId::new(8);
            let lane_a = LaneId::new(1);
            let lane_b = LaneId::new(2);
            let policy_a = test_axt_policy([0x11; 32], lane_a, 0);
            let policy_b = test_axt_policy([0x22; 32], lane_b, 0);
            state.set_axt_policy(dsid_a, policy_a);
            state.set_axt_policy(dsid_b, policy_b);

            let descriptor = AxtDescriptor {
                dsids: vec![dsid_a, dsid_b],
                touches: Vec::new(),
            };
            let binding = binding_for_descriptor(&descriptor);
            let envelope = test_axt_envelope!(
                binding,
                lane_a,
                descriptor,
                proofs: vec![
                    test_axt_proof(dsid_a, proof_blob_for(dsid_a, policy_a.manifest_root, b"cross-lane-a", 25)),
                    test_axt_proof(dsid_b, proof_blob_for(dsid_b, policy_b.manifest_root, b"cross-lane-b", 25)),
                ],
                handles: vec![
                    sample_handle(binding, lane_a, dsid_a, 20, policy_a.manifest_root),
                    sample_handle(binding, lane_b, dsid_b, 20, policy_b.manifest_root),
                ],
            );
            let snapshot = axt_policy_snapshot_for_validation_test(&state);
            let mut reversed_envelope = envelope.clone();
            reversed_envelope.handles.reverse();
            let reversed_block = build_block_with_envelopes(reversed_envelope, snapshot.clone());
            let reversed_state_block = state.block(reversed_block.header());
            let err = validate_axt_envelopes(&reversed_block, &reversed_state_block).unwrap_err();
            expect_axt_error(
                err,
                AxtRejectReason::Duplicate,
                "handle fragments are not strictly ordered by producer key",
            );

            let block = build_block_with_envelopes(envelope, snapshot);
            let state_block = state.block(block.header());
            let result = validate_axt_envelopes(&block, &state_block);
            assert!(result.is_ok(), "unexpected validation error: {result:?}");
        }

        #[test]
        fn axt_validation_rejects_handle_amount_mismatch() {
            let (mut state, dsid, lane, policy, descriptor, binding) =
                axt_validation_fixture(7, 1, [0x11; 32], 0, true);
            let mut handle = sample_handle(binding, lane, dsid, 5, policy.manifest_root);
            handle.amount = Some("4".parse().expect("canonical fragment quantity"));

            let envelope = test_axt_envelope!(
                binding,
                lane,
                descriptor,
                touches: vec![empty_axt_touch(dsid)],
                proofs: vec![test_axt_proof(dsid, proof_blob_for(dsid, policy.manifest_root, b"amount-mismatch", 12))],
                handles: vec![handle],
            );
            let err = validate_test_axt_envelope(&state, envelope).unwrap_err();
            expect_axt_error(err, AxtRejectReason::Budget, "amount");
        }

        #[test]
        fn axt_validation_accepts_authenticated_hidden_amount() {
            let (mut state, dsid, lane, policy, descriptor, binding) =
                axt_validation_fixture(17, 1, [0x31; 32], 0, true);
            let (proof, commitment) = proof_blob_for_with_authenticated_amount(
                dsid,
                policy.manifest_root,
                b"authenticated-hidden-amount",
                12,
                5,
            );
            let mut handle = sample_handle(binding, lane, dsid, 5, policy.manifest_root);
            handle.intent.op.amount = None;
            handle.amount = None;
            handle.amount_commitment = Some(commitment);
            handle.proof = Some(proof);
            let envelope = test_axt_envelope!(
                binding,
                lane,
                descriptor,
                touches: vec![empty_axt_touch(dsid)],
                handles: vec![handle],
            );
            validate_test_axt_envelope(&state, envelope)
                .expect("authenticated hidden amount must pass block admission");
        }

        #[test]
        fn axt_validation_rejects_two_copy_attacker_amount_commitment() {
            let (mut state, dsid, lane, policy, descriptor, binding) =
                axt_validation_fixture(18, 1, [0x32; 32], 0, true);
            let forged_commitment = [0xA5; 32];
            let proof = proof_blob_for_with_amount(
                dsid,
                policy.manifest_root,
                b"forged-hidden-amount",
                12,
                Some(5),
                Some(forged_commitment),
            );
            let mut handle = sample_handle(binding, lane, dsid, 5, policy.manifest_root);
            handle.intent.op.amount = None;
            handle.amount = None;
            handle.amount_commitment = Some(forged_commitment);
            handle.proof = Some(proof);
            let envelope = test_axt_envelope!(
                binding,
                lane,
                descriptor,
                touches: vec![empty_axt_touch(dsid)],
                handles: vec![handle],
            );
            let error = validate_test_axt_envelope(&state, envelope).unwrap_err();
            expect_axt_error(
                error,
                AxtRejectReason::Proof,
                "amount commitment does not bind",
            );
        }

        #[test]
        fn axt_validation_rejects_stale_fragment_commitment() {
            let (mut state, dsid, lane, policy, descriptor, binding) =
                axt_validation_fixture(19, 1, [0x33; 32], 0, true);
            let (proof, mut commitment) = proof_blob_for_with_authenticated_amount(
                dsid,
                policy.manifest_root,
                b"stale-fragment-commitment",
                12,
                5,
            );
            commitment[0] ^= 0x01;
            let mut handle = sample_handle(binding, lane, dsid, 5, policy.manifest_root);
            handle.intent.op.amount = None;
            handle.amount = None;
            handle.amount_commitment = Some(commitment);
            handle.proof = Some(proof);
            let envelope = test_axt_envelope!(
                binding,
                lane,
                descriptor,
                touches: vec![empty_axt_touch(dsid)],
                handles: vec![handle],
            );
            let error = validate_test_axt_envelope(&state, envelope).unwrap_err();
            expect_axt_error(
                error,
                AxtRejectReason::Budget,
                "handle amount commitment does not match",
            );
        }

        #[test]
        fn axt_validation_rejects_missing_touch_manifest() {
            let (mut state, dsid, lane, policy, descriptor, binding) =
                axt_touch_validation_fixture(7, [0x11; 32], vec!["ledger/".to_owned()]);
            let handle = sample_handle(binding, lane, dsid, 5, policy.manifest_root);

            let envelope = test_axt_envelope!(
                binding,
                lane,
                descriptor,
                touches: vec![empty_axt_touch(dsid)],
                proofs: vec![test_axt_proof(dsid, proof_blob_for(dsid, policy.manifest_root, b"missing-touch", 12))],
                handles: vec![handle],
            );
            let err = validate_test_axt_envelope(&state, envelope).unwrap_err();
            expect_axt_error(err, AxtRejectReason::Descriptor, "missing touch manifest");
        }

        #[test]
        fn axt_validation_rejects_handle_without_touch_manifest() {
            let (mut state, dsid, lane, policy, descriptor, binding) =
                axt_touch_validation_fixture(9, [0x23; 32], Vec::new());
            let handle = sample_handle(binding, lane, dsid, 5, policy.manifest_root);

            let envelope = test_axt_envelope!(
                binding,
                lane,
                descriptor,
                proofs: vec![test_axt_proof(dsid, proof_blob_for(dsid, policy.manifest_root, b"handle-without-touch", 12))],
                handles: vec![handle],
            );
            let err = validate_test_axt_envelope(&state, envelope).unwrap_err();
            expect_axt_error(err, AxtRejectReason::Descriptor, "missing touch manifest");
        }

        #[test]
        fn axt_validation_rejects_touch_manifest_prefix_violation() {
            let (mut state, dsid, lane, policy, descriptor, binding) =
                axt_touch_validation_fixture(7, [0x11; 32], vec!["ledger/".to_owned()]);
            let handle = sample_handle(binding, lane, dsid, 5, policy.manifest_root);

            let envelope = test_axt_envelope!(
                binding,
                lane,
                descriptor,
                touches: vec![AxtTouchFragment {
                    dsid,
                    manifest: TouchManifest {
                        read: vec!["payments/123".to_owned()],
                        write: Vec::new(),
                    },
                }],
                proofs: vec![test_axt_proof(dsid, proof_blob_for(dsid, policy.manifest_root, b"touch-prefix", 12))],
                handles: vec![handle],
            );
            let err = validate_test_axt_envelope(&state, envelope).unwrap_err();
            expect_axt_error(
                err,
                AxtRejectReason::Descriptor,
                "touch manifest read entry",
            );
        }

        #[test]
        fn axt_validation_rejects_descriptor_binding_mismatch() {
            let (mut state, dsid, lane, policy, descriptor, binding) =
                axt_validation_fixture(7, 1, [0x11; 32], 0, false);
            let mut wrong_bytes = *binding.as_bytes();
            wrong_bytes[0] ^= 0xFF;
            let wrong_binding = AxtBinding::new(wrong_bytes);
            let handle = sample_handle(wrong_binding, lane, dsid, 5, policy.manifest_root);

            let envelope = test_axt_envelope!(
                wrong_binding,
                lane,
                descriptor,
                proofs: vec![test_axt_proof(dsid, proof_blob_for(dsid, policy.manifest_root, b"descriptor-binding", 12))],
                handles: vec![handle],
            );
            let err = validate_test_axt_envelope(&state, envelope).unwrap_err();
            expect_axt_error(
                err,
                AxtRejectReason::Descriptor,
                "descriptor binding does not match envelope binding",
            );
        }

        #[test]
        fn axt_validation_rejects_duplicate_handle_use_across_dataspaces() {
            let mut state = blank_axt_state();
            let dsid_a = DataSpaceId::new(7);
            let dsid_b = DataSpaceId::new(8);
            let lane = LaneId::new(1);
            let policy = test_axt_policy([0x11; 32], lane, 0);
            state.set_axt_policy(dsid_a, policy);
            state.set_axt_policy(dsid_b, policy);

            let descriptor = AxtDescriptor {
                dsids: vec![dsid_a, dsid_b],
                touches: Vec::new(),
            };
            let binding = binding_for_descriptor(&descriptor);
            let handle = sample_handle(binding, lane, dsid_a, 5, policy.manifest_root);
            let mut other = handle.clone();
            other.intent.asset_dsid = dsid_b;

            let proofs = vec![
                test_axt_proof(
                    dsid_a,
                    proof_blob_for(dsid_a, policy.manifest_root, b"cross-dsid-a", 12),
                ),
                test_axt_proof(
                    dsid_b,
                    proof_blob_for(dsid_b, policy.manifest_root, b"cross-dsid-b", 12),
                ),
            ];

            let envelope = test_axt_envelope!(
                binding,
                lane,
                descriptor,
                proofs: proofs,
                handles: vec![handle, other],
            );
            let err = validate_test_axt_envelope(&state, envelope).unwrap_err();
            expect_axt_error(
                err,
                AxtRejectReason::ReplayCache,
                "duplicate handle usage in block",
            );
        }

        #[test]
        fn axt_validation_rejects_budget_overspend_across_sub_nonces() {
            let (mut state, dsid, lane, policy, descriptor, binding) =
                axt_validation_fixture(20, 5, [0x11; 32], 0, false);
            let mut first = sample_handle(binding, lane, dsid, 10, policy.manifest_root);
            first.handle.sub_nonce = 3;
            first.handle.budget.remaining = Quantity::from(10_u64);
            first.handle.budget.per_use = Some(Quantity::from(10_u64));
            first.intent.op.amount = Some("7".parse().expect("canonical spend quantity"));
            first.amount = Some("7".parse().expect("canonical fragment quantity"));
            let mut second = first.clone();
            second.handle.sub_nonce = 4;
            second.amount = Some("7".parse().expect("canonical fragment quantity"));

            let proof = test_axt_proof(
                dsid,
                proof_blob_for(dsid, policy.manifest_root, b"overspend-subnonce", 15),
            );

            let envelope = test_axt_envelope!(
                binding,
                lane,
                descriptor,
                proofs: vec![proof],
                handles: vec![first, second],
            );
            let err = validate_test_axt_envelope(&state, envelope).unwrap_err();
            expect_axt_error(err, AxtRejectReason::Budget, "budget");
        }

        #[test]
        fn axt_validation_rejects_missing_proof_for_dataspace() {
            let (mut state, dsid, lane, policy, descriptor, binding) =
                axt_validation_fixture(21, 8, [0x44; 32], 2, false);
            let handle = sample_handle(binding, lane, dsid, 5, policy.manifest_root);
            let envelope = test_axt_envelope!(
                binding,
                lane,
                descriptor,
                handles: vec![handle],
            );
            let err = validate_test_axt_envelope(&state, envelope).unwrap_err();
            expect_axt_error(err, AxtRejectReason::Proof, "missing proof");
        }

        #[test]
        fn axt_validation_rejects_raw_manifest_root_proof() {
            let (mut state, dsid, lane, policy, descriptor, binding) =
                axt_validation_fixture(21, 8, [0x44; 32], 2, false);
            let envelope = test_axt_envelope!(
                binding,
                lane,
                descriptor,
                proofs: vec![test_axt_proof(dsid, ProofBlob {
                        payload: policy.manifest_root.to_vec(),
                        expiry_slot: Some(12),
                    })],
            );
            let err = validate_test_axt_envelope(&state, envelope).unwrap_err();
            expect_axt_error(err, AxtRejectReason::Proof, "not an AXT proof envelope");
        }

        #[test]
        fn axt_validation_rejects_expired_proof() {
            let mut state = blank_axt_state();
            state.nexus.get_mut().axt.max_clock_skew_ms = 0;
            let dsid = DataSpaceId::new(22);
            let lane = LaneId::new(9);
            let policy = test_axt_policy([0x45; 32], lane, 70_000);
            state.set_axt_policy(dsid, policy);

            let descriptor = test_axt_descriptor(dsid, false);
            let binding = binding_for_descriptor(&descriptor);
            let envelope = test_axt_envelope!(
                binding,
                lane,
                descriptor,
                proofs: vec![test_axt_proof(dsid, proof_blob_for(dsid, policy.manifest_root, b"expired-proof", 4))],
            );
            let entries = vec![AxtPolicyBinding { dsid, policy }];
            let snapshot = AxtPolicySnapshot {
                version: AxtPolicySnapshot::compute_version(&entries),
                entries,
            };
            let block = build_block_with_envelopes(envelope, snapshot);
            let state_block = state.block(block.header());
            let err = validate_axt_envelopes(&block, &state_block).unwrap_err();
            expect_axt_error(err, AxtRejectReason::Expiry, "expired");
        }

        #[test]
        fn axt_validation_rejects_zero_proof_expiry_slot() {
            let (mut state, dsid, lane, policy, descriptor, binding) =
                axt_validation_fixture(23, 10, [0x46; 32], 1, false);
            let handle = sample_handle(binding, lane, dsid, 5, policy.manifest_root);
            let envelope = test_axt_envelope!(
                binding,
                lane,
                descriptor,
                proofs: vec![test_axt_proof(dsid, proof_blob_for(dsid, policy.manifest_root, b"zero-proof-expiry", 0))],
                handles: vec![handle],
            );
            let err = validate_test_axt_envelope(&state, envelope).unwrap_err();
            expect_axt_error(err, AxtRejectReason::Proof, "proof expiry slot is zero");
        }

        #[test]
        fn axt_validation_rejects_proof_expiry_before_handle_with_skew() {
            let mut state = blank_axt_state();
            state.nexus.get_mut().axt.max_clock_skew_ms = 1;
            let dsid = DataSpaceId::new(23);
            let lane = LaneId::new(10);
            let policy = test_axt_policy([0x55; 32], lane, 1);
            state.set_axt_policy(dsid, policy);

            let descriptor = test_axt_descriptor(dsid, false);
            let binding = binding_for_descriptor(&descriptor);
            let mut handle = sample_handle(binding, lane, dsid, 9, policy.manifest_root);
            handle.proof = Some(proof_blob_for(
                dsid,
                policy.manifest_root,
                b"proof-before-handle",
                8,
            ));
            let envelope = test_axt_envelope!(
                binding,
                lane,
                descriptor,
                handles: vec![handle],
            );
            let err = validate_test_axt_envelope(&state, envelope).unwrap_err();
            expect_axt_error(err, AxtRejectReason::Expiry, "proof expires before handle");
        }

        #[test]
        fn axt_validation_rejects_manifest_mismatch_in_proof() {
            let (mut state, dsid, lane, policy, descriptor, binding) =
                axt_validation_fixture(23, 10, [0x77; 32], 3, false);
            let handle = sample_handle(binding, lane, dsid, 8, policy.manifest_root);
            let mismatched_envelope = AxtProofEnvelope {
                dsid,
                manifest_root: [0x99; 32],
                da_commitment: None,
                proof: vec![0xAA],
                fastpq_binding: None,
                committed_amount: None,
                amount_commitment: None,
            };
            let envelope = test_axt_envelope!(
                binding,
                lane,
                descriptor,
                proofs: vec![test_axt_proof(dsid, ProofBlob {
                        payload: norito::to_bytes(&mismatched_envelope)
                            .expect("encode mismatched envelope"),
                        expiry_slot: Some(12),
                    })],
                handles: vec![handle],
            );
            let err = validate_test_axt_envelope(&state, envelope).unwrap_err();
            expect_axt_error(err, AxtRejectReason::Manifest, "manifest");
        }

        #[test]
        fn axt_validation_rejects_proof_dsid_mismatch() {
            let (mut state, dsid, lane, policy, descriptor, binding) =
                axt_validation_fixture(24, 11, [0x78; 32], 4, false);
            let handle = sample_handle(binding, lane, dsid, 9, policy.manifest_root);
            let wrong_envelope = iroha_data_model::nexus::AxtProofEnvelope {
                dsid: DataSpaceId::new(dsid.as_u64() + 1),
                manifest_root: policy.manifest_root,
                da_commitment: None,
                proof: vec![0xAA],
                fastpq_binding: None,
                committed_amount: None,
                amount_commitment: None,
            };
            let payload = norito::to_bytes(&wrong_envelope).expect("encode proof envelope");
            let envelope = test_axt_envelope!(
                binding,
                lane,
                descriptor,
                proofs: vec![test_axt_proof(dsid, ProofBlob {
                        payload,
                        expiry_slot: Some(13),
                    })],
                handles: vec![handle],
            );
            let err = validate_test_axt_envelope(&state, envelope).unwrap_err();
            expect_axt_error(err, AxtRejectReason::Manifest, "manifest");
        }

        #[test]
        fn axt_validation_rejects_budget_overspend_in_block() {
            let (mut state, dsid, lane, policy, descriptor, binding) =
                axt_validation_fixture(23, 10, [0x46; 32], 1, false);
            let mut handle_one = sample_handle(binding, lane, dsid, 5, policy.manifest_root);
            handle_one.intent.op.amount = Some("7".parse().expect("canonical spend quantity"));
            handle_one.amount = Some("7".parse().expect("canonical fragment quantity"));
            let mut handle_two = handle_one.clone();
            handle_two.amount = Some("7".parse().expect("canonical fragment quantity"));

            let envelope = test_axt_envelope!(
                binding,
                lane,
                descriptor,
                proofs: vec![test_axt_proof(dsid, proof_blob_for(dsid, policy.manifest_root, b"budget-block", 10))],
                handles: vec![handle_one, handle_two],
            );
            let err = validate_test_axt_envelope(&state, envelope).unwrap_err();
            expect_axt_error(err, AxtRejectReason::Budget, "budget");
        }

        #[test]
        fn axt_validation_rejects_handle_era_below_policy() {
            let mut state = blank_axt_state();
            let dsid = DataSpaceId::new(9);
            let lane = LaneId::new(2);
            let policy = AxtPolicyEntry {
                manifest_root: [0x22; 32],
                target_lane: lane,
                min_handle_era: 2,
                min_sub_nonce: 1,
                current_slot: 0,
            };
            state.set_axt_policy(dsid, policy);

            let descriptor = test_axt_descriptor(dsid, false);
            let binding = binding_for_descriptor(&descriptor);
            let handle = sample_handle(binding, lane, dsid, 5, policy.manifest_root);
            let envelope = test_axt_envelope!(
                binding,
                lane,
                descriptor,
                proofs: vec![test_axt_proof(dsid, proof_blob_for(dsid, policy.manifest_root, b"handle-era", 10))],
                handles: vec![handle],
            );
            let err = validate_test_axt_envelope(&state, envelope).unwrap_err();
            expect_axt_error(
                err,
                AxtRejectReason::HandleEra,
                "handle era below policy minimum",
            );
        }

        #[test]
        fn axt_validation_rejects_zero_handle_expiry_slot() {
            let (mut state, dsid, lane, policy, descriptor, binding) =
                axt_validation_fixture(9, 2, [0x22; 32], 0, false);
            let handle = sample_handle(binding, lane, dsid, 0, policy.manifest_root);
            let envelope = test_axt_envelope!(
                binding,
                lane,
                descriptor,
                proofs: vec![test_axt_proof(dsid, proof_blob_for(dsid, policy.manifest_root, b"zero-handle-expiry", 10))],
                handles: vec![handle],
            );
            let err = validate_test_axt_envelope(&state, envelope).unwrap_err();
            expect_axt_error(err, AxtRejectReason::Expiry, "expiry slot is zero");
        }

        #[test]
        fn axt_validation_rejects_zero_manifest_root() {
            let (mut state, dsid, lane, policy, descriptor, binding) =
                axt_validation_fixture(10, 3, [0; 32], 1, false);
            let mut handle = sample_handle(binding, lane, dsid, 5, policy.manifest_root);
            handle.handle.manifest_view_root = [0; 32];
            let envelope = test_axt_envelope!(
                binding,
                lane,
                descriptor,
                proofs: vec![test_axt_proof(dsid, ProofBlob {
                        payload: vec![0; 32],
                        expiry_slot: Some(10),
                    })],
                handles: vec![handle],
            );
            let err = validate_test_axt_envelope(&state, envelope).unwrap_err();
            expect_axt_error(err, AxtRejectReason::Manifest, "manifest root is zeroed");
        }

        #[test]
        fn axt_validation_rejects_zero_manifest_root_in_policy() {
            let (mut state, dsid, lane, policy, descriptor, binding) =
                axt_validation_fixture(10, 3, [0; 32], 0, false);
            let mut handle = sample_handle(binding, lane, dsid, 5, policy.manifest_root);
            handle.handle.manifest_view_root = [0x55; 32];
            let envelope = test_axt_envelope!(
                binding,
                lane,
                descriptor,
                proofs: vec![test_axt_proof(dsid, ProofBlob {
                        payload: vec![0; 32],
                        expiry_slot: Some(9),
                    })],
                handles: vec![handle],
            );
            let err = validate_test_axt_envelope(&state, envelope).unwrap_err();
            expect_axt_error(err, AxtRejectReason::Manifest, "manifest root is zeroed");
        }

        #[test]
        fn axt_validation_rejects_zero_manifest_root_in_handle() {
            let (mut state, dsid, lane, policy, descriptor, binding) =
                axt_validation_fixture(11, 4, [0x33; 32], 0, false);
            let mut handle = sample_handle(binding, lane, dsid, 5, policy.manifest_root);
            handle.handle.manifest_view_root = [0; 32];
            let envelope = test_axt_envelope!(
                binding,
                lane,
                descriptor,
                proofs: vec![test_axt_proof(dsid, proof_blob_for(dsid, policy.manifest_root, b"zero-root-handle", 8))],
                handles: vec![handle],
            );
            let err = validate_test_axt_envelope(&state, envelope).unwrap_err();
            expect_axt_error(err, AxtRejectReason::Manifest, "manifest root is zeroed");
        }

        #[test]
        fn axt_validation_accepts_block_snapshot_when_state_cache_empty() {
            let state = blank_axt_state();
            let dsid = DataSpaceId::new(12);
            let lane = LaneId::new(5);

            let policy = test_axt_policy([0x11; 32], lane, 3);
            let entries = vec![AxtPolicyBinding { dsid, policy }];
            let snapshot = AxtPolicySnapshot {
                version: AxtPolicySnapshot::compute_version(&entries),
                entries,
            };

            let descriptor = test_axt_descriptor(dsid, false);
            let binding = binding_for_descriptor(&descriptor);
            let handle = sample_handle(binding, lane, dsid, 5, policy.manifest_root);
            let envelope = test_axt_envelope!(
                binding,
                lane,
                descriptor,
                proofs: vec![test_axt_proof(dsid, proof_blob_for(dsid, policy.manifest_root, b"snapshot-fallback", 9))],
                handles: vec![handle],
            );

            let block = build_block_with_envelopes(envelope, snapshot.clone());
            let mut state_block = state.block(block.header());
            state_block
                .install_axt_policy_snapshot(&snapshot)
                .expect("test policy snapshot must be canonical");

            assert!(validate_axt_envelopes(&block, &state_block).is_ok());
        }

        #[test]
        fn axt_validation_uses_policy_slot_per_dataspace() {
            let mut state = blank_axt_state();
            let dsid_a = DataSpaceId::new(50);
            let dsid_b = DataSpaceId::new(51);
            let lane = LaneId::new(6);
            let policy_a = test_axt_policy([0x21; 32], lane, 100);
            let policy_b = test_axt_policy([0x22; 32], lane, 5);
            state.set_axt_policy(dsid_a, policy_a);
            state.set_axt_policy(dsid_b, policy_b);

            let descriptor = test_axt_descriptor(dsid_b, false);
            let binding = binding_for_descriptor(&descriptor);
            let handle = sample_handle(binding, lane, dsid_b, 10, policy_b.manifest_root);
            let envelope = test_axt_envelope!(
                binding,
                lane,
                descriptor,
                proofs: vec![test_axt_proof(dsid_b, proof_blob_for(dsid_b, policy_b.manifest_root, b"policy-slot-dsid", 10))],
                handles: vec![handle],
            );

            let result = validate_test_axt_envelope(&state, envelope);
            assert!(result.is_ok(), "unexpected validation error: {result:?}");
        }

        #[test]
        fn axt_validation_rejects_empty_policy_snapshot() {
            let state = blank_axt_state();
            let dsid = DataSpaceId::new(13);
            let lane = LaneId::new(6);
            let manifest_root = [0x12; 32];

            let descriptor = test_axt_descriptor(dsid, true);
            let binding = binding_for_descriptor(&descriptor);
            let handle = sample_handle(binding, lane, dsid, 9, manifest_root);
            let envelope = test_axt_envelope!(
                binding,
                lane,
                descriptor,
                touches: vec![empty_axt_touch(dsid)],
                proofs: vec![test_axt_proof(dsid, proof_blob_for(dsid, manifest_root, b"missing-policy-snapshot", 15))],
                handles: vec![handle],
            );

            let block = build_block_with_envelopes(envelope, AxtPolicySnapshot::default());
            let state_block = state.block(block.header());
            let err = validate_axt_envelopes(&block, &state_block).unwrap_err();
            expect_axt_error(
                err,
                AxtRejectReason::MissingPolicy,
                "no policy for dataspace",
            );
        }

        #[test]
        fn axt_validation_rejects_zero_manifest_root_from_snapshot() {
            let state = blank_axt_state();
            let dsid = DataSpaceId::new(14);
            let lane = LaneId::new(7);
            let policy = test_axt_policy([0; 32], lane, 2);

            let descriptor = test_axt_descriptor(dsid, false);
            let binding = binding_for_descriptor(&descriptor);
            let mut handle = sample_handle(binding, lane, dsid, 11, policy.manifest_root);
            handle.handle.manifest_view_root = [0xFF; 32];
            let envelope = test_axt_envelope!(
                binding,
                lane,
                descriptor,
                proofs: vec![test_axt_proof(dsid, ProofBlob {
                        payload: vec![0; 32],
                        expiry_slot: Some(12),
                    })],
                handles: vec![handle],
            );

            let entries = vec![AxtPolicyBinding { dsid, policy }];
            let snapshot = AxtPolicySnapshot {
                version: AxtPolicySnapshot::compute_version(&entries),
                entries,
            };

            let block = build_block_with_envelopes(envelope, snapshot.clone());
            let mut state_block = state.block(block.header());
            state_block
                .install_axt_policy_snapshot(&snapshot)
                .expect("test policy snapshot must be canonical");

            let err = validate_axt_envelopes(&block, &state_block).unwrap_err();
            expect_axt_error(
                err,
                AxtRejectReason::Manifest,
                "policy manifest root is zeroed",
            );
        }

        #[test]
        fn axt_validation_accepts_hidden_amount_commitment() {
            let (mut state, dsid, lane, policy, descriptor, binding) =
                axt_validation_fixture(61, 8, [0x61; 32], 2, true);
            let proof = proof_blob_for_with_amount(
                dsid,
                policy.manifest_root,
                b"hidden-amount",
                9,
                Some(5),
                None,
            );
            let hidden_amount = Quantity::from(5_u64);
            let expected_commitment = ivm::axt::derive_amount_commitment(
                dsid,
                &hidden_amount,
                Some(proof.payload.as_slice()),
            );

            let mut handle = sample_handle(binding, lane, dsid, 9, policy.manifest_root);
            handle.intent.op.amount = None;
            handle.amount = None;
            handle.amount_commitment = Some(expected_commitment);

            let envelope = test_axt_envelope!(
                binding,
                lane,
                descriptor,
                touches: vec![empty_axt_touch(dsid)],
                proofs: vec![test_axt_proof(dsid, proof)],
                handles: vec![handle],
            );
            let result = validate_test_axt_envelope(&state, envelope);
            assert!(result.is_ok(), "unexpected validation error: {result:?}");
        }

        #[test]
        fn axt_validation_rejects_hidden_amount_commitment_mismatch() {
            let (mut state, dsid, lane, policy, descriptor, binding) =
                axt_validation_fixture(62, 9, [0x62; 32], 2, true);
            let proof = proof_blob_for_with_amount(
                dsid,
                policy.manifest_root,
                b"hidden-amount-mismatch",
                9,
                Some(5),
                None,
            );

            let mut handle = sample_handle(binding, lane, dsid, 9, policy.manifest_root);
            handle.intent.op.amount = None;
            handle.amount = None;
            handle.amount_commitment = Some([0xFF; 32]);

            let envelope = test_axt_envelope!(
                binding,
                lane,
                descriptor,
                touches: vec![empty_axt_touch(dsid)],
                proofs: vec![test_axt_proof(dsid, proof)],
                handles: vec![handle],
            );
            let err = validate_test_axt_envelope(&state, envelope).unwrap_err();
            expect_axt_error(
                err,
                AxtRejectReason::Budget,
                "amount commitment does not match",
            );
        }
    }
}

mod event {
    use std::collections::BTreeSet;

    use new::NewBlock;

    use super::*;
    use crate::state::StateBlock;

    pub trait EventProducer {
        fn produce_events(&self) -> impl Iterator<Item = PipelineEventBox>;
    }

    #[derive(Debug)]
    #[must_use]
    pub struct WithEvents<B>(B);

    impl<B> WithEvents<B> {
        pub(super) fn new(source: B) -> Self {
            Self(source)
        }
    }

    impl<'state, B, U>
        WithEvents<Result<(B, Box<StateBlock<'state>>), (U, Box<BlockValidationError>)>>
    {
        pub(super) fn unbox_state_block(
            self,
        ) -> WithEvents<Result<(B, StateBlock<'state>), (U, Box<BlockValidationError>)>> {
            WithEvents(match self.0 {
                Ok((block, state_block)) => Ok((block, *state_block)),
                Err(error) => Err(error),
            })
        }
    }

    impl<B: EventProducer, U> WithEvents<Result<B, (U, Box<BlockValidationError>)>> {
        pub fn unpack<F: FnMut(PipelineEventBox)>(
            self,
            f: F,
        ) -> Result<B, (U, Box<BlockValidationError>)> {
            match self.0 {
                Ok(ok) => Ok(WithEvents(ok).unpack(f)),
                Err(err) => Err(WithEvents(err).unpack(f)),
            }
        }
    }
    impl<'state, B: EventProducer, U>
        WithEvents<Result<(B, StateBlock<'state>), (U, Box<BlockValidationError>)>>
    {
        pub fn unpack<F: FnMut(PipelineEventBox)>(
            self,
            f: F,
        ) -> Result<(B, StateBlock<'state>), (U, Box<BlockValidationError>)> {
            match self.0 {
                Ok((ok, state)) => Ok((WithEvents(ok).unpack(f), state)),
                Err(err) => Err(WithEvents(err).unpack(f)),
            }
        }
    }
    impl WithEvents<Result<BTreeSet<BlockSignature>, SignatureVerificationError>> {
        pub fn unpack<F: FnMut(PipelineEventBox)>(
            self,
            f: F,
        ) -> Result<BTreeSet<BlockSignature>, SignatureVerificationError> {
            match self.0 {
                Ok(ok) => Ok(ok),
                Err(err) => Err(WithEvents(err).unpack(f)),
            }
        }
    }
    impl<B: EventProducer> WithEvents<B> {
        pub fn unpack<F: FnMut(PipelineEventBox)>(self, f: F) -> B {
            self.0.produce_events().for_each(f);
            self.0
        }
    }

    impl<B, E: EventProducer> WithEvents<(B, E)> {
        pub(crate) fn unpack<F: FnMut(PipelineEventBox)>(self, f: F) -> (B, E) {
            self.0.1.produce_events().for_each(f);
            self.0
        }
    }

    impl EventProducer for NewBlock {
        fn produce_events(&self) -> impl Iterator<Item = PipelineEventBox> {
            let block_event = BlockEvent {
                header: self.header,
                status: BlockStatus::Created,
            };

            core::iter::once(block_event.into())
        }
    }

    impl EventProducer for ValidBlock {
        fn produce_events(&self) -> impl Iterator<Item = PipelineEventBox> {
            let block_height = self.as_ref().header().height();

            let block = self.as_ref();
            let tx_events = block.external_entrypoints_cloned().enumerate().filter_map(
                move |(idx, entrypoint)| {
                    let tx = match entrypoint {
                        TransactionEntrypoint::External(tx) => tx,
                        TransactionEntrypoint::SealedReveal(reveal) => {
                            reveal.signed_transaction().clone()
                        }
                        TransactionEntrypoint::SealedCommitment(_)
                        | TransactionEntrypoint::PrivateKaigi(_)
                        | TransactionEntrypoint::Time(_) => return None,
                    };
                    let hash = tx.hash();
                    let routing = routing_ledger::take_route(&hash).unwrap_or_default();
                    let status = block.error(idx).map_or_else(
                        || TransactionStatus::Approved,
                        |error| TransactionStatus::Rejected(Box::new(error.clone())),
                    );

                    Some(TransactionEvent {
                        hash,
                        block_height: Some(block_height),
                        lane_id: routing.lane_id,
                        dataspace_id: routing.dataspace_id,
                        status,
                    })
                },
            );

            let block_event = core::iter::once(BlockEvent {
                header: self.as_ref().header(),
                status: BlockStatus::Approved,
            });

            tx_events
                .map(PipelineEventBox::from)
                .chain(block_event.map(Into::into))
        }
    }

    impl EventProducer for CommittedBlock {
        fn produce_events(&self) -> impl Iterator<Item = PipelineEventBox> {
            let block_event = core::iter::once(BlockEvent {
                header: self.as_ref().header(),
                status: BlockStatus::Committed,
            });

            block_event.map(Into::into)
        }
    }

    pub(super) fn map_sig_err_to_reason(
        err: &SignatureVerificationError,
    ) -> iroha_data_model::block::error::BlockRejectionReason {
        use iroha_data_model::block::error::BlockRejectionReason as Reason;

        match err {
            SignatureVerificationError::NotEnoughSignatures { .. } => {
                Reason::InsufficientBlockSignatures
            }
            SignatureVerificationError::DuplicateSignature { .. }
            | SignatureVerificationError::UnknownSignature
            | SignatureVerificationError::MissingPop => Reason::InvalidBlockSignature,
            SignatureVerificationError::UnknownSignatory => Reason::UnknownBlockSignatory,
            SignatureVerificationError::InactiveConsensusKey => Reason::InactiveConsensusKey,
            SignatureVerificationError::ProxyTailMissing => Reason::ProxyTailSignatureMissing,
            SignatureVerificationError::LeaderMissing => Reason::LeaderSignatureMissing,
            SignatureVerificationError::Other => Reason::OtherSignatureError,
        }
    }

    pub(super) fn map_block_err_to_reason(
        err: &BlockValidationError,
    ) -> iroha_data_model::block::error::BlockRejectionReason {
        use iroha_data_model::block::error::BlockRejectionReason as Reason;

        match err {
            BlockValidationError::HasCommittedTransactions => Reason::ContainsCommittedTransactions,
            BlockValidationError::EmptyBlock => Reason::EmptyBlock,
            BlockValidationError::DuplicateTransactions => Reason::TransactionValidationFailed,
            BlockValidationError::SccpCommitmentRootMismatch { .. } => {
                Reason::SccpCommitmentRootMismatch
            }
            BlockValidationError::SccpTransactionResultCountMismatch { .. } => {
                Reason::SccpCommitmentRootMismatch
            }
            BlockValidationError::SccpInvalidOutboundRecord { .. } => {
                Reason::SccpCommitmentRootMismatch
            }
            BlockValidationError::SccpDuplicateOutboundMessage { .. } => {
                Reason::SccpCommitmentRootMismatch
            }
            BlockValidationError::SccpTooManyOutboundMessages { .. } => {
                Reason::SccpCommitmentRootMismatch
            }
            BlockValidationError::ExecutionContextInvalid(_)
            | BlockValidationError::MissingCertifiedMergeSidecar { .. }
            | BlockValidationError::CommittedFragmentCountMismatch { .. } => {
                Reason::TransactionValidationFailed
            }
            BlockValidationError::PrevBlockHashMismatch { .. } => Reason::PrevBlockHashMismatch,
            BlockValidationError::PrevBlockHeightMismatch { .. } => Reason::PrevBlockHeightMismatch,
            BlockValidationError::MerkleRootMismatch => Reason::MerkleRootMismatch,
            BlockValidationError::TransactionAccept(fail) => match fail {
                AcceptTransactionFail::TransactionLimit(_)
                | AcceptTransactionFail::SignatureVerification(_)
                | AcceptTransactionFail::UnexpectedGenesisAccountSignature
                | AcceptTransactionFail::ChainIdMismatch(_)
                | AcceptTransactionFail::TransactionInTheFuture
                | AcceptTransactionFail::TransactionExpired { .. }
                | AcceptTransactionFail::NetworkTimeUnhealthy { .. } => {
                    Reason::TransactionValidationFailed
                }
            },
            BlockValidationError::TopologyMismatch { .. } => Reason::TopologyMismatch,
            BlockValidationError::SignatureVerification(e) => map_sig_err_to_reason(e),
            BlockValidationError::InvalidGenesis(_) => Reason::InvalidGenesis,
            BlockValidationError::BlockInThePast => Reason::BlockInThePast,
            BlockValidationError::BlockInTheFuture => Reason::BlockInTheFuture,
            BlockValidationError::NonCanonicalV2BlockTime { .. }
            | BlockValidationError::V2BlockTimeOverflow => Reason::BlockInTheFuture,
            BlockValidationError::SnapshotBootstrapParentInvalid(_) => {
                Reason::ConsensusBlockRejection
            }
            BlockValidationError::V2FinalityAuthorityInvalid(_) => Reason::ConsensusBlockRejection,
            BlockValidationError::TransactionInTheFuture => Reason::TransactionInTheFuture,
            BlockValidationError::ConfidentialFeaturesMismatch { .. } => {
                Reason::ConfidentialFeatureDigestMismatch
            }
            BlockValidationError::ProofPolicyHashMismatch { .. }
            | BlockValidationError::DaProofPolicySidecarHashMismatch { .. }
            | BlockValidationError::DaProofPolicyBundleMismatch => Reason::DaProofPolicyMismatch,
            BlockValidationError::DaCommitmentHashMismatch { .. }
            | BlockValidationError::NonCanonicalEmptyDaCommitmentBundle
            | BlockValidationError::DaPinIntentHashMismatch { .. }
            | BlockValidationError::NonCanonicalEmptyDaPinIntentBundle => {
                Reason::DaShardCursorViolation
            }
            BlockValidationError::PreviousRosterEvidenceInvalid(_) => Reason::TopologyMismatch,
            BlockValidationError::DaCommitmentBundle(
                crate::da::DaCommitmentValidationError::ProofPolicy(_),
            ) => Reason::DaProofPolicyMismatch,
            BlockValidationError::DaCommitmentBundle(_) => Reason::DaShardCursorViolation,
            BlockValidationError::DaPinIntentBundle(_) => Reason::DaShardCursorViolation,
            BlockValidationError::DaReceiptCursor(_) => Reason::DaShardCursorViolation,
            BlockValidationError::DaShardCursor(_) => Reason::DaShardCursorViolation,
            BlockValidationError::AxtEnvelopeValidationFailed(_) => {
                Reason::TransactionValidationFailed
            }
            BlockValidationError::NposEffectsInvalid(_) => Reason::NposEffectsMismatch,
        }
    }

    impl EventProducer for BlockValidationError {
        fn produce_events(&self) -> impl Iterator<Item = PipelineEventBox> {
            // Callers emit rejection events where the block header is available.
            core::iter::empty()
        }
    }

    impl<T: EventProducer + ?Sized> EventProducer for Box<T> {
        fn produce_events(&self) -> impl Iterator<Item = PipelineEventBox> {
            (**self).produce_events()
        }
    }

    impl EventProducer for SignatureVerificationError {
        fn produce_events(&self) -> impl Iterator<Item = PipelineEventBox> {
            // Callers emit rejection events where the block header is available.
            core::iter::empty()
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn test_block_header_and_signature(
            keypair: &iroha_crypto::KeyPair,
        ) -> (
            iroha_data_model::block::BlockHeader,
            iroha_data_model::block::BlockSignature,
        ) {
            let header = iroha_data_model::block::BlockHeader::new(
                nonzero_ext::nonzero!(1_u64),
                None,
                None,
                None,
                0,
                0,
            );
            let signature = iroha_data_model::block::BlockSignature::new(
                0,
                iroha_crypto::SignatureOf::try_from_hash(keypair.private_key(), header.hash())
                    .expect("test block signing should succeed"),
            );
            (header, signature)
        }

        fn first_transaction_event(
            events: &[PipelineEventBox],
        ) -> &iroha_data_model::events::pipeline::TransactionEvent {
            events
                .iter()
                .find_map(|event| match event {
                    PipelineEventBox::Transaction(event) => Some(event),
                    _ => None,
                })
                .expect("transaction event should be produced")
        }

        #[test]
        fn valid_block_transaction_events_use_entrypoint_index_after_sealed_commitment() {
            let keypair = iroha_crypto::KeyPair::try_random()
                .expect("test keypair generation should succeed");
            let chain_id: iroha_data_model::ChainId =
                "event-sealed-index".parse().expect("chain id");
            let authority = iroha_data_model::account::AccountId::new(keypair.public_key().clone());
            let inner_tx = iroha_data_model::prelude::TransactionBuilder::new(
                chain_id.clone(),
                authority.clone(),
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )
            .sign(keypair.private_key());
            let commitment =
                iroha_data_model::transaction::signed::compute_sealed_transaction_commitment(
                    &chain_id, &inner_tx, [0x59; 32], 5,
                );
            let sealed_payload =
                iroha_data_model::transaction::signed::SealedTransactionCommitmentPayload {
                    chain_id: chain_id.clone(),
                    authority: authority.clone(),
                    commitment,
                    reveal_after_height: 2,
                    reveal_deadline_height: 5,
                    nonce: None,
                };
            let sealed_entrypoint =
                iroha_data_model::transaction::signed::TransactionEntrypoint::SealedCommitment(
                    iroha_data_model::transaction::signed::SignedSealedTransactionCommitment::sign(
                        sealed_payload,
                        keypair.private_key(),
                    ),
                );
            let sealed_hash = sealed_entrypoint.hash();
            let rejected_tx = iroha_data_model::prelude::TransactionBuilder::new(
                chain_id,
                authority,
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )
            .sign(keypair.private_key());
            let rejected_hash = rejected_tx.hash_as_entrypoint();
            let (header, signature) = test_block_header_and_signature(&keypair);
            let mut block = iroha_data_model::block::SignedBlock::presigned(
                signature,
                header,
                vec![rejected_tx.clone()],
            );
            block.set_external_entrypoints(vec![
                sealed_entrypoint,
                iroha_data_model::transaction::signed::TransactionEntrypoint::External(rejected_tx),
            ]);
            block
                .set_transaction_results(
                    Vec::new(),
                    &[sealed_hash, rejected_hash],
                    vec![
                        iroha_data_model::transaction::TransactionResultInner::Ok(
                            iroha_data_model::trigger::DataTriggerSequence::default(),
                        ),
                        iroha_data_model::transaction::TransactionResultInner::Err(
                            iroha_data_model::transaction::error::TransactionRejectionReason::Validation(
                                iroha_data_model::ValidationFail::NotPermitted(
                                    "failed event fixture".to_owned(),
                                ),
                            ),
                        ),
                    ],
                )
                .expect("test block entrypoint hashes should match payload");

            let valid = ValidBlock::new_unverified_for_tests(block);
            let events = valid.produce_events().collect::<Vec<_>>();
            let transaction_event = first_transaction_event(&events);

            assert!(matches!(
                transaction_event.status,
                TransactionStatus::Rejected(_)
            ));
        }

        #[test]
        fn valid_block_transaction_events_prefer_full_routing_plan_over_legacy_decision() {
            let keypair = iroha_crypto::KeyPair::try_random()
                .expect("test keypair generation should succeed");
            let chain_id: iroha_data_model::ChainId =
                "event-routing-plan-first".parse().expect("chain id");
            let authority = iroha_data_model::account::AccountId::new(keypair.public_key().clone());
            let tx = iroha_data_model::prelude::TransactionBuilder::new(
                chain_id,
                authority.clone(),
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )
            .sign(keypair.private_key());
            let hash = tx.hash();
            let plan_route =
                crate::queue::RoutingDecision::new(LaneId::new(7), DataSpaceId::new(70));
            let stale_route =
                crate::queue::RoutingDecision::new(LaneId::new(99), DataSpaceId::new(99));
            let plan = crate::queue::RoutingPlan::single(plan_route);
            routing_ledger::record_plan_bounded(
                hash,
                plan.clone(),
                iroha_config::parameters::defaults::queue::CAPACITY.get(),
            );
            routing_ledger::record(hash, stale_route);
            let (header, signature) = test_block_header_and_signature(&keypair);
            let block =
                iroha_data_model::block::SignedBlock::presigned(signature, header, vec![tx]);

            let valid = ValidBlock::new_unverified_for_tests(block);
            let events = valid.produce_events().collect::<Vec<_>>();
            let transaction_event = first_transaction_event(&events);

            assert_eq!(transaction_event.lane_id, plan_route.lane_id);
            assert_eq!(transaction_event.dataspace_id, plan_route.dataspace_id);
            assert_eq!(routing_ledger::get_plan(&hash), None);
            assert_eq!(routing_ledger::get(&hash), None);
        }
    }
}

fn dedup_sorted_usize_smallvec(parents: &mut iroha_primitives::small::SmallVec<[usize; 8]>) {
    if parents.0.len() <= 1 {
        return;
    }
    #[cfg(feature = "simd")]
    if let Some(len) = simd_parent_dedup::dedup_sorted_slice(parents.0.as_mut_slice()) {
        parents.0.truncate(len);
        return;
    }
    let mut write = 1usize;
    let mut last = parents.0[0];
    for i in 1..parents.0.len() {
        let value = parents.0[i];
        if value != last {
            parents.0[write] = value;
            write += 1;
            last = value;
        }
    }
    parents.0.truncate(write);
}

#[cfg(feature = "simd")]
mod simd_parent_dedup {
    use core::simd::{LaneCount, Simd, SimdPartialEq, SupportedLaneCount};

    const LANES: usize = 8;

    pub(super) fn dedup_sorted_slice(slice: &mut [usize]) -> Option<usize>
    where
        LaneCount<LANES>: SupportedLaneCount,
    {
        if slice.len() <= 1 {
            return Some(slice.len());
        }
        let mut write = 1usize;
        let mut prev = slice[0];
        let mut idx = 1usize;
        while idx + LANES <= slice.len() {
            let chunk = Simd::<usize, LANES>::from_slice(&slice[idx..idx + LANES]);
            let mut prev_arr = [prev; LANES];
            prev_arr[1..].copy_from_slice(&slice[idx..idx + LANES - 1]);
            let mask = chunk.simd_ne(Simd::from_array(prev_arr));
            let mut bits = mask.to_bitmask() as u32;
            let arr = chunk.to_array();
            while bits != 0 {
                let lane = bits.trailing_zeros() as usize;
                let value = arr[lane];
                slice[write] = value;
                write += 1;
                prev = value;
                bits &= bits - 1;
            }
            prev = arr[LANES - 1];
            idx += LANES;
        }
        while idx < slice.len() {
            let value = slice[idx];
            if value != prev {
                slice[write] = value;
                write += 1;
                prev = value;
            }
            idx += 1;
        }
        Some(write)
    }
}

/// Build a conflict graph from access sets using an incremental O(n + E) algorithm.
/// Returns adjacency list and indegree vector.
#[allow(dead_code, clippy::disallowed_types)]
fn build_conflict_graph(
    access: &[crate::pipeline::access::AccessSet],
) -> (
    Vec<iroha_primitives::small::SmallVec<[usize; 8]>>,
    Vec<usize>,
) {
    use iroha_primitives::small::SmallVec;

    // Intern keys once per block to operate on compact integer IDs while
    // preserving deterministic ordering across peers.
    let (key_count, access_ids) = intern_access(access);

    let n = access.len();
    let mut adj: Vec<SmallVec<[usize; 8]>> = vec![SmallVec::new(); n];
    let mut indeg = vec![0usize; n];

    let mut dependencies = AccessDependencyTracker::new(key_count);
    for (idx, aset) in access_ids.iter().enumerate() {
        for parent in dependencies.parents(idx, aset) {
            adj[parent].push(idx);
            indeg[idx] += 1;
        }
    }
    (adj, indeg)
}

#[cfg(test)]
mod dag_tests {
    use super::build_conflict_graph;
    use crate::pipeline::access::AccessSet;

    fn rw(reads: &[&str], writes: &[&str]) -> AccessSet {
        let mut s = AccessSet::new();
        for k in reads {
            s.add_read((*k).to_string());
        }
        for k in writes {
            s.add_write((*k).to_string());
        }
        s
    }

    #[test]
    fn ww_conflict_edge() {
        let a = rw(&[], &["k"]);
        let b = rw(&[], &["k"]);
        let (adj, indeg) = build_conflict_graph(&[a, b]);
        assert_eq!(indeg, vec![0, 1]);
        assert_eq!(&adj[0][..], &[1]);
        assert!(adj[1].is_empty());
    }

    #[test]
    fn state_map_wildcard_conflicts_with_map_entries() {
        let a = rw(&[], &["state:Foo/1"]);
        let b = rw(&[], &["state:Foo/2"]);
        let c = rw(&[], &["state:Foo[*]"]);
        let (adj, indeg) = build_conflict_graph(&[a, b, c]);
        assert_eq!(indeg, vec![0, 0, 2]);
        assert_eq!(&adj[0][..], &[2]);
        assert_eq!(&adj[1][..], &[2]);
        assert!(adj[2].is_empty());
    }

    #[test]
    fn exact_state_map_keys_only_conflict_when_canonical_keys_match() {
        let first = rw(&[], &["state:Foo/01"]);
        let distinct = rw(&[], &["state:Foo/02"]);
        let repeated = rw(&[], &["state:Foo/01"]);
        let (adj, indeg) = build_conflict_graph(&[first, distinct, repeated]);

        assert_eq!(indeg, vec![0, 0, 1]);
        assert_eq!(&adj[0][..], &[2]);
        assert!(adj[1].is_empty());
        assert!(adj[2].is_empty());
    }

    #[test]
    fn global_wildcard_conflicts_with_all() {
        let a = rw(&[], &["k1"]);
        let b = rw(&[], &["*"]);
        let c = rw(&[], &["k2"]);
        let (adj, indeg) = build_conflict_graph(&[a, b, c]);
        assert_eq!(indeg, vec![0, 1, 1]);
        assert_eq!(&adj[0][..], &[1]);
        assert_eq!(&adj[1][..], &[2]);
        assert!(adj[2].is_empty());
    }

    #[test]
    fn state_global_wildcard_conflicts_with_state_entries() {
        let a = rw(&[], &["state:Foo/1"]);
        let b = rw(&[], &["state:*"]);
        let c = rw(&[], &["state:Foo/2"]);
        let (adj, indeg) = build_conflict_graph(&[a, b, c]);
        assert_eq!(indeg, vec![0, 1, 1]);
        assert_eq!(&adj[0][..], &[1]);
        assert_eq!(&adj[1][..], &[2]);
        assert!(adj[2].is_empty());
    }

    #[test]
    fn wr_conflict_edge() {
        let a = rw(&[], &["k"]);
        let b = rw(&["k"], &[]);
        let (adj, indeg) = build_conflict_graph(&[a, b]);
        assert_eq!(indeg, vec![0, 1]);
        assert_eq!(&adj[0][..], &[1]);
        assert!(adj[1].is_empty());
    }

    #[test]
    fn rw_conflict_edge() {
        let a = rw(&["k"], &[]);
        let b = rw(&[], &["k"]);
        let (adj, indeg) = build_conflict_graph(&[a, b]);
        assert_eq!(indeg, vec![0, 1]);
        assert_eq!(&adj[0][..], &[1]);
        assert!(adj[1].is_empty());
    }

    #[test]
    fn dedup_edges_for_multiple_keys() {
        let a = rw(&[], &["x", "y"]);
        let b = rw(&["x", "y"], &[]);
        let (adj, indeg) = build_conflict_graph(&[a, b]);
        assert_eq!(indeg, vec![0, 1]);
        assert_eq!(&adj[0][..], &[1]); // only one edge despite two overlapping keys
    }

    #[test]
    fn disjoint_transactions_remain_independent() {
        let a = rw(&["alpha"], &[]);
        let b = rw(&[], &["beta"]);
        let c = rw(&["gamma"], &[]);
        let (adj, indeg) = build_conflict_graph(&[a, b, c]);
        assert_eq!(indeg, vec![0, 0, 0]);
        assert!(adj.iter().all(|neighbors| neighbors.is_empty()));
    }

    #[test]
    fn chain_reads_and_writes() {
        // 0: R(A); 1: W(A); 2: R(A); 3: W(A)
        let a0 = rw(&["A"], &[]);
        let a1 = rw(&[], &["A"]);
        let a2 = rw(&["A"], &[]);
        let a3 = rw(&[], &["A"]);
        let (adj, indeg) = build_conflict_graph(&[a0, a1, a2, a3]);
        assert_eq!(indeg, vec![0, 1, 1, 2]);
        assert_eq!(&adj[0][..], &[1]);
        assert_eq!(&adj[1][..], &[2, 3]);
        assert_eq!(&adj[2][..], &[3]);
        assert!(adj[3].is_empty());
    }
}

#[cfg(test)]
mod dsu_tests {
    use super::{DisjointSet, intern_access, union_access_dependencies};
    use crate::pipeline::access::AccessSet;

    fn ids(reads: &[&str], writes: &[&str]) -> AccessSet {
        let mut s = AccessSet::new();
        for k in reads {
            s.add_read((*k).to_string());
        }
        for k in writes {
            s.add_write((*k).to_string());
        }
        s
    }

    #[test]
    fn dsu_partitions_independent_components() {
        // Two independent components: {0,1} share key "A"; {2,3} share key "B".
        let a0 = ids(&["A"], &[]);
        let a1 = ids(&[], &["A"]);
        let b0 = ids(&["B"], &[]);
        let b1 = ids(&[], &["B"]);
        let access = [a0, a1, b0, b1];
        // Intern
        let (key_count, access_ids) = intern_access(&access);

        let mut dsu = DisjointSet::new(access_ids.len());
        union_access_dependencies(&mut dsu, &access_ids, key_count);
        let mut roots: Vec<usize> = Vec::new();
        let mut dsu_copy = dsu.clone();
        for i in 0..4 {
            roots.push(dsu_copy.find(i));
        }
        // Expect two distinct roots among four items
        let mut uniq = roots.clone();
        uniq.sort_unstable();
        uniq.dedup();
        assert_eq!(uniq.len(), 2);
    }
}

#[cfg(test)]
mod scheduler_variant_tests {
    use iroha_crypto::{Hash, HashOf};
    use iroha_data_model::transaction::signed::TransactionEntrypoint;

    fn make_hash(v: u8) -> HashOf<TransactionEntrypoint> {
        let mut b = [0u8; Hash::LENGTH];
        b[0] = v;
        b[Hash::LENGTH - 1] |= 1; // keep LSB set as per Hash invariant
        HashOf::from_untyped_unchecked(Hash::prehashed(b))
    }

    // Build a small CSR graph by hand for testing
    // adj: 0 -> [2]; 1 -> [2,3]; 2 -> []; 3 -> [4]; 4 -> []
    fn sample_graph() -> (
        Vec<usize>,
        Vec<usize>,
        Vec<usize>,
        Vec<HashOf<TransactionEntrypoint>>,
    ) {
        let row_offsets = vec![0, 1, 3, 3, 4, 4];
        let cols = vec![2, 2, 3, 4];
        let indeg = vec![0, 0, 2, 1, 1];
        let call_hashes = vec![
            make_hash(10),
            make_hash(5),
            make_hash(30),
            make_hash(7),
            make_hash(8),
        ];
        (row_offsets, cols, indeg, call_hashes)
    }

    #[test]
    fn per_wave_scheduler_deterministic_order() {
        let (row_offsets, cols, indeg, call_hashes) = sample_graph();
        let order = super::schedule_wave_global(&row_offsets, &cols, &indeg, &call_hashes);
        assert_eq!(order, vec![1, 0, 3, 2, 4]);
    }

    #[test]
    fn ready_heap_scheduler_topo_order() {
        let (row_offsets, cols, indeg, call_hashes) = sample_graph();
        let order = super::schedule_ready_heap_global(&row_offsets, &cols, &indeg, &call_hashes);
        assert_eq!(order, vec![1, 3, 4, 0, 2]);
    }

    #[test]
    fn component_scheduler_orders_components_contiguously() {
        let components = vec![vec![2, 3, 4], vec![0, 1]];
        let row_offsets = vec![0, 1, 1, 2, 3, 3];
        let cols = vec![1, 3, 4];
        let indeg = vec![0, 1, 0, 1, 1];
        let call_hashes = vec![
            make_hash(10),
            make_hash(12),
            make_hash(5),
            make_hash(40),
            make_hash(50),
        ];

        let wave = super::schedule_components_wave(&components, &row_offsets, &cols, &call_hashes)
            .expect("component scheduling must succeed (wave)");
        assert_eq!(wave, vec![2, 3, 4, 0, 1]);

        let heap =
            super::schedule_components_ready_heap(&components, &row_offsets, &cols, &call_hashes)
                .expect("component scheduling must succeed (heap)");
        assert_eq!(heap, vec![2, 3, 4, 0, 1]);

        let global_wave = super::schedule_wave_global(&row_offsets, &cols, &indeg, &call_hashes);
        assert_eq!(global_wave, vec![2, 0, 1, 3, 4]);

        let global_heap =
            super::schedule_ready_heap_global(&row_offsets, &cols, &indeg, &call_hashes);
        assert_eq!(global_heap, vec![2, 0, 1, 3, 4]);
    }

    #[test]
    fn conflict_free_layers_merge_singletons_into_one_wave() {
        let components = vec![vec![3], vec![1], vec![0], vec![2]];
        let row_offsets = vec![0, 0, 0, 0, 0];
        let cols = Vec::new();
        let call_hashes = vec![make_hash(40), make_hash(10), make_hash(30), make_hash(20)];

        let layers =
            super::conflict_free_component_layers(&components, &row_offsets, &cols, &call_hashes)
                .expect("singleton components must schedule");

        assert_eq!(layers, vec![vec![1, 3, 2, 0]]);
    }

    #[test]
    fn conflict_free_layers_preserve_component_depths() {
        let components = vec![vec![2, 0, 1], vec![4, 3]];
        let row_offsets = vec![0, 1, 2, 2, 3, 3];
        let cols = vec![1, 2, 4];
        let call_hashes = vec![
            make_hash(20),
            make_hash(10),
            make_hash(30),
            make_hash(15),
            make_hash(5),
        ];

        let layers =
            super::conflict_free_component_layers(&components, &row_offsets, &cols, &call_hashes)
                .expect("component-local chains must schedule");

        assert_eq!(layers, vec![vec![3, 0], vec![4, 1], vec![2]]);
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
#[path = "block/commit_signature_tally_tests.rs"]
mod commit_signature_tally_tests;

#[cfg(any(test, feature = "telemetry"))]
fn committed_teu_by_lane_from_routes(
    routes: impl IntoIterator<Item = impl core::borrow::Borrow<crate::queue::RoutingDecision>>,
    teus: impl IntoIterator<Item = u64>,
) -> BTreeMap<LaneId, u64> {
    routes
        .into_iter()
        .zip(teus)
        .fold(BTreeMap::new(), |mut committed, (route, teu)| {
            let route = route.borrow();
            committed
                .entry(route.lane_id)
                .and_modify(|total| *total = total.saturating_add(teu))
                .or_insert(teu);
            committed
        })
}

#[cfg(test)]
mod committed_teu_tests {
    use iroha_data_model::nexus::{DataSpaceId, LaneId};

    use super::committed_teu_by_lane_from_routes;
    use crate::queue::RoutingDecision;

    #[test]
    fn committed_teu_attribution_uses_supplied_routes_not_cached_hints() {
        let stale_hint_lane = LaneId::new(99);
        let fresh_lane = LaneId::new(1);
        let routes = [
            RoutingDecision::new(fresh_lane, DataSpaceId::UNIVERSAL),
            RoutingDecision::new(fresh_lane, DataSpaceId::UNIVERSAL),
            RoutingDecision::new(LaneId::new(2), DataSpaceId::UNIVERSAL),
        ];

        let committed = committed_teu_by_lane_from_routes(routes.iter(), [7, 11, 5]);

        assert_eq!(committed.get(&fresh_lane), Some(&18));
        assert_eq!(committed.get(&LaneId::new(2)), Some(&5));
        assert_eq!(
            committed.get(&stale_hint_lane),
            None,
            "committed telemetry must be derived from validated block routes"
        );
    }

    #[test]
    fn committed_teu_attribution_saturates_instead_of_wrapping() {
        let lane = LaneId::new(7);
        let routes = [
            RoutingDecision::new(lane, DataSpaceId::UNIVERSAL),
            RoutingDecision::new(lane, DataSpaceId::UNIVERSAL),
        ];

        let committed = committed_teu_by_lane_from_routes(routes.iter(), [u64::MAX, 1]);

        assert_eq!(committed.get(&lane), Some(&u64::MAX));
    }
}
#[cfg(feature = "telemetry")]
fn estimate_transaction_teu(tx: &SignedTransaction) -> u64 {
    use iroha_data_model::transaction::Executable;
    const IVM_TEU_FALLBACK: u64 = 5_000;

    match tx.instructions() {
        Executable::Instructions(batch) => {
            let instructions: Vec<_> = batch.iter().cloned().collect();
            crate::gas::meter_instructions(&instructions)
        }
        Executable::ContractCall(_) => {
            crate::executor::transaction_gas_limit(tx).unwrap_or(IVM_TEU_FALLBACK)
        }
        Executable::Batch(items) => {
            if items.iter().any(|item| {
                matches!(
                    item,
                    iroha_data_model::transaction::ExecutableBatchItem::ContractCall(_)
                )
            }) {
                crate::executor::transaction_gas_limit(tx).unwrap_or(IVM_TEU_FALLBACK)
            } else {
                let instructions = tx
                    .instructions()
                    .explicit_instructions()
                    .cloned()
                    .collect::<Vec<_>>();
                crate::gas::meter_instructions(&instructions)
            }
        }
        Executable::Ivm(bytecode) => match ProgramMetadata::parse(bytecode.as_ref()) {
            Ok(parsed) => {
                let max_cycles = parsed.metadata.max_cycles;
                if max_cycles == 0 {
                    IVM_TEU_FALLBACK
                } else {
                    max_cycles
                }
            }
            Err(err) => {
                iroha_logger::warn!(
                    ?err,
                    "Failed to parse IVM metadata while deriving TEU weight; using fallback"
                );
                IVM_TEU_FALLBACK
            }
        },
        Executable::IvmProved(proved) => crate::gas::meter_instructions(proved.overlay.as_ref()),
    }
}
