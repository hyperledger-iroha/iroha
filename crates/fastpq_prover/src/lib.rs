//! FASTPQ lane prover scaffolding.
//!
//! This crate provides the production FASTPQ-ISI prover and verifier
//! implementation.  It exposes deterministic commitments, wiring to the
//! canonical parameter catalogue, and the Stage 6 backend that drives the
//! end-to-end STARK pipeline.  Downstream callers interact with the canonical
//! constructor which initialises the production backend.
//!
//! The public API is intentionally narrow and uses Norito-friendly types so
//! callers can persist artifacts without pulling in Serde.

#![deny(unsafe_code)]
#![deny(missing_docs)]
#![allow(unexpected_cfgs)]

/// Metadata key storing the originating entry hash for a transition batch.
pub const ENTRY_HASH_METADATA_KEY: &str = "entry_hash";
/// Canonical FASTPQ parameter set used by maintained node and tooling flows.
pub const FASTPQ_CANONICAL_PARAMETER_SET: &str = "fastpq-lane-balanced";

mod axt_binding;
mod backend;
mod batch;
mod bn254;
mod bn254_poseidon;
#[cfg(feature = "fastpq-gpu")]
mod bn254_poseidon_params;
mod cyclotomic;
mod digest;
mod error;
mod fastpq_cuda;
pub mod gadgets;
#[cfg(all(feature = "fastpq-gpu", target_os = "macos"))]
mod metal;
mod metal_config;
pub mod ordering;
pub(crate) mod overrides;
pub mod packing;
mod poseidon;
mod poseidon_manifest;
mod proof;
pub mod trace;

#[cfg(feature = "fastpq-gpu")]
#[path = "gpu.rs"]
mod gpu;
#[cfg(not(feature = "fastpq-gpu"))]
#[path = "gpu_stub.rs"]
mod gpu;

mod fft;

pub use axt_binding::{
    AXT_FASTPQ_BATCH_SEAL_METADATA_KEY, AXT_FASTPQ_BINDING_METADATA_KEY, AxtFastpqProofPayload,
    AxtVerifiedProof, DEFAULT_PARAMETER as AXT_DEFAULT_PARAMETER, axt_proof_blob_from_bound_batch,
    axt_proof_envelope_from_bound_batch, batch_manifest_sha256, bind_axt_batch,
    canonicalize_binding, embedded_axt_binding, encode_axt_fastpq_payload,
    transition_batch_from_model, transition_batch_to_model, verify_axt_proof_envelope,
};
pub use backend::{
    Backend, BackendConfig, ExecutionMode, PoseidonExecutionMode, clear_execution_mode_observer,
    set_execution_mode_observer,
};
#[doc(hidden)]
pub use backend::{
    compute_lookup_grand_product, hash_lde_leaves, lde_chunk_size, merkle_paths_for_queries,
};
pub use batch::{
    OperationKind, PublicInputs, StateTransition, TRANSITION_BATCH_SCHEMA_NAME, TransitionBatch,
};
pub use bn254_poseidon::{
    Bn254PoseidonBatchSlice, PendingBn254PoseidonWordBatch, preflight_bn254_poseidon_word_batches,
    try_hash_bn254_poseidon_word_batches, try_submit_bn254_poseidon_word_batches,
};
pub use digest::trace_commitment;
pub use error::{Error, Result};
pub use fastpq_cuda::{
    CudaBackendError, fastpq_bn254_fft, fastpq_bn254_lde, fastpq_fft, fastpq_ifft, fastpq_lde,
};
pub use fft::Planner;
#[cfg(all(feature = "fastpq-gpu", target_os = "macos"))]
pub use metal::{
    AdaptiveScheduleSnapshot, BatchHeuristicSnapshot, ColumnStagingPhase, ColumnStagingPhaseStats,
    ColumnStagingSample, ColumnStagingStats, CommandLimitSnapshot, CommandLimitSource, KernelKind,
    KernelStatsSample, LdeHostStats, MetalKernelDescriptor, PostTileSample, QueueDepthStats,
    QueueLaneStats, TwiddleCacheStats, adaptive_schedule_snapshot, enable_kernel_stats,
    enable_lde_host_stats, enable_post_tile_stats, enable_queue_depth_stats,
    enable_twiddle_cache_stats, fft_tuning_snapshot, metal_kernel_descriptors,
    poseidon_tuning_snapshot, set_metal_queue_policy, snapshot_queue_depth_stats,
    take_column_staging_stats, take_kernel_stats, take_lde_host_stats, take_post_tile_stats,
    take_queue_depth_stats, take_twiddle_cache_stats,
};
pub use metal_config::{FftTuning, PoseidonTuning};
pub use ordering::ordering_hash;
pub use overrides::{MetalOverrides, apply_metal_overrides};
pub use packing::{LIMB_BYTES, PackedBytes, pack_bytes, unpack_bytes};
#[cfg(feature = "fastpq-gpu")]
pub use poseidon::preflight_gpu_backend as preflight_poseidon_gpu_backend;
pub use poseidon::{FIELD_MODULUS, PoseidonSponge, hash_field_elements};
pub use proof::{Proof, Prover, VerifyLimits, verify, verify_with_limits};
pub use trace::{
    ColumnDigests, PoseidonPipelinePolicy, RowUsage, Trace, TraceColumn, build_trace,
    clear_poseidon_gpu_event_observer, clear_poseidon_pipeline_observer, column_hashes,
    merkle_root, merkle_root_with_first_level, set_poseidon_gpu_event_observer,
    set_poseidon_pipeline_observer,
};

/// An execution witness carried transcripts without the transition batches required for replay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("FASTPQ transcripts are present without prebuilt transition batches")]
pub struct MissingWitnessBatches;

/// Decode the prebuilt FASTPQ transition batches carried by an execution witness.
///
/// # Errors
///
/// Returns [`MissingWitnessBatches`] when transcripts are present without their canonical batches.
pub fn batches_from_exec_witness(
    witness: &iroha_data_model::block::consensus::ExecWitness,
) -> std::result::Result<Vec<TransitionBatch>, MissingWitnessBatches> {
    if !witness.fastpq_batches.is_empty() {
        return Ok(witness
            .fastpq_batches
            .iter()
            .map(transition_batch_from_model)
            .collect());
    }
    if witness.fastpq_transcripts.is_empty() {
        return Ok(Vec::new());
    }
    Err(MissingWitnessBatches)
}

#[cfg(test)]
mod witness_tests {
    use std::collections::BTreeMap;

    use iroha_crypto::Hash;
    use iroha_data_model::{
        block::consensus::ExecWitness,
        fastpq::{FastpqPublicInputs, FastpqTransitionBatch, TransferTranscriptBundle},
    };

    use super::*;

    #[test]
    fn empty_witness_has_no_batches() {
        assert_eq!(
            batches_from_exec_witness(&ExecWitness::default()),
            Ok(Vec::new())
        );
    }

    #[test]
    fn transcript_without_prebuilt_batch_is_rejected() {
        let witness = ExecWitness {
            fastpq_transcripts: vec![TransferTranscriptBundle {
                entry_hash: Hash::prehashed([1; Hash::LENGTH]),
                transcripts: Vec::new(),
            }],
            ..ExecWitness::default()
        };

        assert_eq!(
            batches_from_exec_witness(&witness),
            Err(MissingWitnessBatches)
        );
    }

    #[test]
    fn prebuilt_batches_are_decoded_in_order() {
        let first = FastpqTransitionBatch {
            parameter: "first".to_owned(),
            public_inputs: FastpqPublicInputs {
                dsid: [1; 16],
                slot: 2,
                old_root: [3; 32],
                new_root: [4; 32],
                perm_root: [5; 32],
                tx_set_hash: [6; 32],
            },
            transitions: Vec::new(),
            metadata: BTreeMap::new(),
        };
        let mut second = first.clone();
        second.parameter = "second".to_owned();
        let witness = ExecWitness {
            fastpq_batches: vec![first, second],
            ..ExecWitness::default()
        };

        let decoded = batches_from_exec_witness(&witness).expect("prebuilt batches decode");
        assert_eq!(
            decoded
                .iter()
                .map(|batch| batch.parameter.as_str())
                .collect::<Vec<_>>(),
            ["first", "second"]
        );
    }
}
#[cfg(feature = "fastpq-gpu")]
pub use trace::{
    PoseidonPipelineStats, enable_poseidon_pipeline_stats, take_poseidon_pipeline_stats,
};

#[cfg(not(all(feature = "fastpq-gpu", target_os = "macos")))]
/// No-op when the Metal backend is unavailable.
///
/// # Errors
/// This stub never errors because the Metal backend is disabled at compile time and
/// runtime overrides are ignored on unsupported targets.
#[allow(clippy::unnecessary_wraps)]
pub fn set_metal_queue_policy(
    _fanout: Option<usize>,
    _column_threshold: Option<u32>,
) -> std::result::Result<(), &'static str> {
    Ok(())
}
pub use poseidon_manifest::{PoseidonManifest, poseidon_manifest, poseidon_manifest_sha256};
