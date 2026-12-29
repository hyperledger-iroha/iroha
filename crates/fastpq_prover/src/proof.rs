use core::convert::TryFrom;
use fastpq_isi::{CANONICAL_PARAMETER_SETS, StarkParameterSet, find_by_name};
use iroha_crypto::Hash;
use norito::{NoritoDeserialize, NoritoSerialize};

use crate::{
    Error, Result, TransitionBatch,
    backend::{
        self, AIR_COMPOSITION_ALPHA_COUNT, Backend, BackendArtifact, BackendConfig, ExecutionMode,
        LOOKUP_PRODUCT_DOMAIN, PoseidonExecutionMode, StarkBackend, TRANSCRIPT_TAG_AIR_ROOTS,
        TRANSCRIPT_TAG_ALPHA_PREFIX, TRANSCRIPT_TAG_GAMMA, TRANSCRIPT_TAG_INIT,
        TRANSCRIPT_TAG_ROOTS,
    },
    ordering, trace, trace_commitment,
};

/// Protocol version advertised by the V1 prover implementation.
const PROTOCOL_VERSION: u16 = 1;
/// Domain tag for permission root fallback commitments.
const PERM_ROOT_DOMAIN: &[u8] = b"fastpq:v1:perm_root";
/// Domain tag for transaction set hash fallback commitments.
const TX_SET_DOMAIN: &[u8] = b"fastpq:v1:tx_set";
/// Default maximum transitions accepted by the V1 verifier.
const DEFAULT_MAX_VERIFY_TRANSITIONS: usize = 256;
/// Default maximum batch payload bytes accepted by the V1 verifier.
const DEFAULT_MAX_VERIFY_BATCH_BYTES: usize = 256 * 1024;
/// Default maximum approximate proof payload bytes accepted by the V1 verifier.
const DEFAULT_MAX_VERIFY_PROOF_BYTES: usize = 512 * 1024;
/// Default maximum FRI layers accepted by the V1 verifier.
const DEFAULT_MAX_VERIFY_FRI_LAYERS: usize = 16;
/// Default maximum query openings accepted by the V1 verifier.
const DEFAULT_MAX_VERIFY_QUERIES: usize = 128;
/// Default maximum LDE values carried by a single query chunk.
const DEFAULT_MAX_VERIFY_QUERY_CHUNK_VALUES: usize = 128;
/// Default maximum Merkle siblings carried by a single query opening.
const DEFAULT_MAX_VERIFY_QUERY_PATH_LEN: usize = 64;
/// Default maximum FRI values carried by a single round opening.
const DEFAULT_MAX_VERIFY_FRI_ROUND_VALUES: usize = 16;
/// Default maximum AIR row values carried by a sampled opening.
const DEFAULT_MAX_VERIFY_AIR_ROW_VALUES: usize = 512;

/// Public inputs committed by the prover and checked by the verifier.
#[derive(Debug, Clone, PartialEq, Eq, NoritoSerialize, NoritoDeserialize, Default)]
#[repr(C)]
pub struct PublicIO {
    /// Data-space identifier (little-endian UUID).
    pub dsid: [u8; 16],
    /// Slot timestamp (nanoseconds since epoch).
    pub slot: u64,
    /// Sparse Merkle tree root before executing the batch.
    pub old_root: [u8; 32],
    /// Sparse Merkle tree root after executing the batch.
    pub new_root: [u8; 32],
    /// Permission table Poseidon commitment for this slot.
    pub perm_root: [u8; 32],
    /// Transaction set hash recorded by the scheduler.
    pub tx_set_hash: [u8; 32],
    /// Deterministic ordering hash over canonicalised transitions.
    pub ordering_hash: [u8; 32],
    /// Poseidon hashes for each permission lookup row included in the batch.
    pub permission_hashes: Vec<[u8; 32]>,
}

/// Evaluation opening for the verifier queries into the FRI domain.
#[derive(Debug, Clone, PartialEq, Eq, NoritoSerialize, NoritoDeserialize)]
#[repr(C)]
pub struct QueryOpening {
    /// Domain index opened by the prover.
    pub index: u32,
    /// Evaluation value at the queried index.
    pub value: u64,
    /// Full LDE leaf chunk containing `value`.
    pub chunk_values: Vec<u64>,
    /// Merkle authentication path from the LDE leaf chunk to `lookup_root`.
    pub merkle_path: Vec<u64>,
}

/// Opened FRI fold group for one query at one round.
#[derive(Debug, Clone, PartialEq, Eq, NoritoSerialize, NoritoDeserialize)]
#[repr(C)]
pub struct FriRoundOpening {
    /// FRI round number.
    pub round: u32,
    /// Index inside the current round domain.
    pub index: u32,
    /// Full arity-sized group opened at this round.
    pub values: Vec<u64>,
    /// Folded value carried into the next round.
    pub folded_value: u64,
    /// Merkle authentication path for `values` under `fri_layers[round]`.
    pub merkle_path: Vec<u64>,
}

/// Per-query FRI opening chain across all committed rounds.
#[derive(Debug, Clone, PartialEq, Eq, NoritoSerialize, NoritoDeserialize)]
#[repr(C)]
pub struct FriQueryOpening {
    /// Initial evaluation-domain index sampled by the transcript.
    pub initial_index: u32,
    /// Round openings from the initial layer through the last fold.
    pub rounds: Vec<FriRoundOpening>,
    /// Index inside the final FRI layer.
    pub final_index: u32,
    /// Final FRI leaf values authenticated under the terminal root.
    pub final_values: Vec<u64>,
    /// Merkle authentication path for `final_values` under the terminal root.
    pub final_merkle_path: Vec<u64>,
}

/// Sampled AIR row and composition opening.
#[derive(Debug, Clone, PartialEq, Eq, NoritoSerialize, NoritoDeserialize)]
#[repr(C)]
pub struct AirConstraintOpening {
    /// Evaluation-domain index sampled by the verifier transcript.
    pub index: u32,
    /// AIR trace row values at `index`.
    pub current_row: Vec<u64>,
    /// AIR trace row values at `(index + 1) mod domain_size`.
    pub next_row: Vec<u64>,
    /// Merkle authentication path for `current_row` under `air_trace_root`.
    pub current_row_path: Vec<u64>,
    /// Merkle authentication path for `next_row` under `air_trace_root`.
    pub next_row_path: Vec<u64>,
    /// Sampled AIR composition value folded by FRI.
    pub composition_value: u64,
    /// Merkle authentication path for `composition_value` under `air_composition_root`.
    pub composition_path: Vec<u64>,
}

/// Proof artifact produced by the FASTPQ prover.
#[derive(Debug, Clone, PartialEq, Eq, NoritoSerialize, NoritoDeserialize)]
#[repr(C)]
pub struct Proof {
    /// Protocol version used to derive Fiat–Shamir challenges.
    pub protocol_version: u16,
    /// Canonical parameter catalogue version.
    pub params_version: u16,
    /// Parameter set name used by the prover.
    pub parameter: String,
    /// Deterministic commitment over the canonicalised batch.
    pub trace_commitment: Hash,
    /// V1 public inputs.
    pub public_io: PublicIO,
    /// Poseidon commitment over the trace columns.
    pub trace_root: [u8; 32],
    /// Poseidon commitment over row-major AIR trace openings.
    pub air_trace_root: [u8; 32],
    /// Poseidon commitment over the AIR composition evaluation vector.
    pub air_composition_root: [u8; 32],
    /// Poseidon commitment over the lookup witness LDE leaves.
    pub lookup_root: [u8; 32],
    /// Number of evaluation rows committed by `lookup_root`.
    pub lde_domain_size: u32,
    /// Lookup grand-product accumulator evaluated by the prover.
    pub lookup_grand_product: u64,
    /// Lookup Fiat–Shamir challenge (`γ`).
    pub lookup_challenge: u64,
    /// Composition challenges sampled after `γ`.
    pub alphas: Vec<u64>,
    /// FRI folding challenges (`β_ℓ`).
    pub betas: Vec<u64>,
    /// Poseidon roots for each FRI layer (last element is the terminal root).
    pub fri_layers: Vec<[u8; 32]>,
    /// Openings into the evaluation domain sampled by the verifier.
    pub queries: Vec<QueryOpening>,
    /// AIR constraint openings for the same sampled query indices.
    pub air_openings: Vec<AirConstraintOpening>,
    /// Per-round FRI openings for the same sampled query indices.
    pub fri_queries: Vec<FriQueryOpening>,
}

impl Proof {
    /// Access the commitment hash.
    pub fn commitment(&self) -> Hash {
        self.trace_commitment
    }
}

/// Limits applied before FASTPQ V1 proof verification consumes proof-carried openings.
#[allow(clippy::struct_field_names)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VerifyLimits {
    /// Maximum transition rows accepted in the batch supplied to the verifier.
    pub max_transitions: usize,
    /// Maximum approximate batch payload size accepted by the verifier.
    pub max_batch_bytes: usize,
    /// Maximum approximate proof payload size accepted by the verifier.
    pub max_proof_bytes: usize,
    /// Maximum number of FRI layer commitments accepted in the proof.
    pub max_fri_layers: usize,
    /// Maximum number of verifier query openings accepted in the proof.
    pub max_queries: usize,
    /// Maximum number of LDE values carried by each query chunk.
    pub max_query_chunk_values: usize,
    /// Maximum Merkle authentication path length accepted for each query.
    pub max_query_path_len: usize,
    /// Maximum values opened in one FRI round group.
    pub max_fri_round_values: usize,
    /// Maximum values opened in one AIR row.
    pub max_air_row_values: usize,
}

impl Default for VerifyLimits {
    fn default() -> Self {
        Self {
            max_transitions: DEFAULT_MAX_VERIFY_TRANSITIONS,
            max_batch_bytes: DEFAULT_MAX_VERIFY_BATCH_BYTES,
            max_proof_bytes: DEFAULT_MAX_VERIFY_PROOF_BYTES,
            max_fri_layers: DEFAULT_MAX_VERIFY_FRI_LAYERS,
            max_queries: DEFAULT_MAX_VERIFY_QUERIES,
            max_query_chunk_values: DEFAULT_MAX_VERIFY_QUERY_CHUNK_VALUES,
            max_query_path_len: DEFAULT_MAX_VERIFY_QUERY_PATH_LEN,
            max_fri_round_values: DEFAULT_MAX_VERIFY_FRI_ROUND_VALUES,
            max_air_row_values: DEFAULT_MAX_VERIFY_AIR_ROW_VALUES,
        }
    }
}

fn prover_self_check_limits(batch: &TransitionBatch, proof: &Proof) -> VerifyLimits {
    VerifyLimits {
        max_transitions: DEFAULT_MAX_VERIFY_TRANSITIONS.max(batch.transitions.len()),
        max_batch_bytes: DEFAULT_MAX_VERIFY_BATCH_BYTES.max(batch_size_hint(batch)),
        max_proof_bytes: DEFAULT_MAX_VERIFY_PROOF_BYTES.max(proof_size_hint(proof)),
        ..VerifyLimits::default()
    }
}

/// FASTPQ prover wiring canonical STARK parameters to the backend.
#[derive(Debug, Clone)]
pub struct Prover {
    params: StarkParameterSet,
    backend: StarkBackend,
}

impl Prover {
    fn new(params: StarkParameterSet) -> Self {
        Self::from_backend_config(params, BackendConfig::new(params))
    }

    fn from_backend_config(params: StarkParameterSet, config: BackendConfig) -> Self {
        Self {
            backend: StarkBackend::new(config),
            params,
        }
    }

    /// Construct a prover using a canonical parameter set.
    ///
    /// The returned prover initialises the production backend.
    ///
    /// # Errors
    ///
    /// Returns [`Error::UnknownParameter`] when the supplied name is not part
    /// of the canonical FASTPQ catalogue.
    pub fn canonical(parameter_name: &str) -> Result<Self> {
        let params = find_by_name(parameter_name)
            .copied()
            .ok_or_else(|| Error::UnknownParameter(parameter_name.to_string()))?;
        Ok(Self::new(params))
    }

    /// Construct a prover using a canonical parameter set and explicit execution mode.
    ///
    /// This helper mirrors [`Prover::canonical`] but forces the backend to use the
    /// specified [`ExecutionMode`], allowing operators to pin the prover to CPU or GPU
    /// execution explicitly.
    ///
    /// # Errors
    ///
    /// Returns [`Error::UnknownParameter`] when the supplied name is not part of
    /// the canonical FASTPQ catalogue.
    pub fn canonical_with_execution_mode(
        parameter_name: &str,
        mode: ExecutionMode,
    ) -> Result<Self> {
        let poseidon_mode = match mode {
            ExecutionMode::Cpu => PoseidonExecutionMode::Cpu,
            ExecutionMode::Gpu => PoseidonExecutionMode::Gpu,
            ExecutionMode::Auto => PoseidonExecutionMode::Auto,
        };
        Self::canonical_with_modes(parameter_name, mode, poseidon_mode)
    }

    /// Construct a prover using explicit execution and Poseidon pipeline modes.
    ///
    /// # Errors
    ///
    /// Returns [`Error::UnknownParameter`] when the named parameter set is not
    /// part of the canonical FASTPQ catalogue.
    pub fn canonical_with_modes(
        parameter_name: &str,
        execution_mode: ExecutionMode,
        poseidon_mode: PoseidonExecutionMode,
    ) -> Result<Self> {
        let params = find_by_name(parameter_name)
            .copied()
            .ok_or_else(|| Error::UnknownParameter(parameter_name.to_string()))?;
        let config = BackendConfig::new(params)
            .with_execution_mode(execution_mode)
            .with_poseidon_mode(poseidon_mode);
        Ok(Self::from_backend_config(params, config))
    }

    /// Iterate over canonical parameter sets exposed by this crate.
    pub fn canonical_parameter_sets() -> &'static [StarkParameterSet] {
        &CANONICAL_PARAMETER_SETS
    }

    /// Produce a proof for the provided batch.
    ///
    /// # Errors
    ///
    /// Propagates errors from [`trace_commitment`] and from the configured
    /// backend implementation. The generated proof is verified through the
    /// canonical verifier path before being returned.
    pub fn prove(&self, batch: &TransitionBatch) -> Result<Proof> {
        let commitment = trace_commitment(&self.params, batch)?;
        let ordering = ordering::ordering_hash(batch)?;
        let permission_hashes = collect_permission_hashes(batch)?;
        let public_io = build_public_io(batch, ordering, permission_hashes);
        let params_version = canonical_params_version(&self.params)
            .ok_or_else(|| Error::UnknownParameter(self.params.name.to_string()))?;
        let artifact = self
            .backend
            .prove(batch, &public_io, PROTOCOL_VERSION, params_version)?;
        let proof = materialise_proof(commitment, public_io, artifact, params_version)?;
        verify_with_limits(batch, &proof, prover_self_check_limits(batch, &proof))?;
        Ok(proof)
    }
}

/// Verify a V1 proof with default proof-size and transcript limits.
///
/// # Errors
///
/// Returns [`Error::UnknownParameter`] when the proof references an unknown
/// parameter set, or an appropriate [`Error`] variant identifying the invalid
/// proof component.
pub fn verify(batch: &TransitionBatch, proof: &Proof) -> Result<()> {
    verify_with_limits(batch, proof, VerifyLimits::default())
}

/// Verify a V1 proof from proof contents, public inputs, commitments, Merkle paths,
/// lookup product binding, AIR openings, FRI query chains, challenges, and
/// parameter/version checks.
///
/// # Errors
///
/// Returns [`Error::UnknownParameter`] when the proof references an unknown
/// parameter set, [`Error::VerifierLimitExceeded`] when inputs exceed the
/// supplied limits, or another [`Error`] variant identifying the invalid proof
/// component.
#[allow(clippy::too_many_lines)]
pub fn verify_with_limits(
    batch: &TransitionBatch,
    proof: &Proof,
    limits: VerifyLimits,
) -> Result<()> {
    if proof.protocol_version != PROTOCOL_VERSION {
        return Err(Error::UnsupportedProtocolVersion {
            version: proof.protocol_version,
        });
    }

    let params = find_by_name(&proof.parameter)
        .copied()
        .ok_or_else(|| Error::UnknownParameter(proof.parameter.clone()))?;
    if batch.parameter != proof.parameter {
        return Err(Error::ParameterMismatch {
            expected: proof.parameter.clone(),
            actual: batch.parameter.clone(),
        });
    }
    let expected_version = canonical_params_version(&params)
        .ok_or_else(|| Error::UnknownParameter(proof.parameter.clone()))?;
    if proof.params_version != expected_version {
        return Err(Error::ParameterVersionMismatch {
            parameter: proof.parameter.clone(),
            expected: expected_version,
            actual: proof.params_version,
        });
    }
    enforce_verify_limits(batch, proof, limits)?;

    let expected_commitment = trace_commitment(&params, batch)?;
    if expected_commitment != proof.trace_commitment {
        return Err(Error::CommitmentMismatch);
    }

    let expected_permission_hashes = collect_permission_hashes(batch)?;
    let expected_ordering = ordering::ordering_hash(batch)?;
    let expected_public_io = build_public_io(batch, expected_ordering, expected_permission_hashes);
    ensure_public_io_matches(&expected_public_io, &proof.public_io)?;
    let lde_domain_size = usize::try_from(proof.lde_domain_size)
        .map_err(|_| Error::QueryIndexOverflow { index: usize::MAX })?;
    if lde_domain_size == 0 {
        return Err(Error::QueryIndexOutOfRange { index: 0, len: 0 });
    }
    ensure_trace_root_matches_batch(&params, batch, proof)?;
    let trace_root =
        field_norito::core::from_bytes(&proof.trace_root).ok_or(Error::TraceRootMismatch)?;
    let lde_root =
        field_norito::core::from_bytes(&proof.lookup_root).ok_or(Error::LookupRootMismatch)?;
    let air_trace_root =
        field_norito::core::from_bytes(&proof.air_trace_root).ok_or(Error::AirTraceRootMismatch)?;
    let air_composition_root = field_norito::core::from_bytes(&proof.air_composition_root)
        .ok_or(Error::AirCompositionRootMismatch)?;

    let mut transcript = backend::Transcript::initialise(
        &proof.public_io,
        &proof.parameter,
        proof.protocol_version,
        proof.params_version,
        TRANSCRIPT_TAG_INIT,
    )?;
    transcript.append_message(
        TRANSCRIPT_TAG_ROOTS,
        &[lde_root.to_le_bytes(), trace_root.to_le_bytes()].concat(),
    );
    let gamma = transcript.challenge_field(TRANSCRIPT_TAG_GAMMA);
    if gamma != proof.lookup_challenge {
        return Err(Error::LookupChallengeMismatch);
    }

    if proof.alphas.len() != AIR_COMPOSITION_ALPHA_COUNT {
        return Err(Error::AirChallengeCountMismatch {
            expected: AIR_COMPOSITION_ALPHA_COUNT,
            actual: proof.alphas.len(),
        });
    }
    for (idx, &alpha) in proof.alphas.iter().enumerate() {
        let tag = format!("{TRANSCRIPT_TAG_ALPHA_PREFIX}:{idx}");
        let expected = transcript.challenge_field(&tag);
        if expected != alpha {
            return Err(Error::FriChallengeMismatch { round: idx });
        }
    }
    transcript.append_message(
        TRANSCRIPT_TAG_AIR_ROOTS,
        &[
            air_trace_root.to_le_bytes(),
            air_composition_root.to_le_bytes(),
        ]
        .concat(),
    );
    transcript.append_message(
        LOOKUP_PRODUCT_DOMAIN,
        &proof.lookup_grand_product.to_le_bytes(),
    );

    let fri_layer_lengths =
        expected_fri_layer_lengths(lde_domain_size, params.fri.arity, params.fri.max_reductions)?;
    if proof.fri_layers.len() != fri_layer_lengths.len() {
        return Err(Error::FriLayerLengthMismatch {
            expected: fri_layer_lengths.len(),
            actual: proof.fri_layers.len(),
        });
    }
    let round_count = proof.fri_layers.len().saturating_sub(1);
    let mut expected_betas = Vec::with_capacity(round_count);
    for (round, root_bytes) in proof.fri_layers.iter().take(round_count).enumerate() {
        let root =
            field_norito::core::from_bytes(root_bytes).ok_or(Error::FriLayerMismatch { round })?;
        transcript.append_fri_layer(round, root);
        expected_betas.push(transcript.challenge_beta(round));
    }
    let final_root = field_norito::core::from_bytes(
        proof
            .fri_layers
            .last()
            .expect("non-empty FRI layer commitments"),
    )
    .ok_or(Error::FriLayerMismatch { round: round_count })?;
    transcript.append_fri_final(final_root);

    if expected_betas.len() != proof.betas.len() {
        return Err(Error::FriChallengeLengthMismatch {
            expected: expected_betas.len(),
            actual: proof.betas.len(),
        });
    }
    for (round, (&expected, &actual)) in expected_betas.iter().zip(proof.betas.iter()).enumerate() {
        if expected != actual {
            return Err(Error::FriChallengeMismatch { round });
        }
    }

    let next_step = usize::try_from(params.fri.blowup_factor)
        .expect("FRI blowup factor fits usize")
        .max(1);
    let expected_queries = backend::sample_queries(
        lde_domain_size,
        usize::try_from(params.fri.queries).expect("query count fits usize"),
        &mut transcript,
    );
    if expected_queries.len() != proof.queries.len() {
        return Err(Error::QueryCountMismatch {
            expected: expected_queries.len(),
            actual: proof.queries.len(),
        });
    }
    if proof.fri_queries.len() != proof.queries.len() {
        return Err(Error::QueryCountMismatch {
            expected: proof.queries.len(),
            actual: proof.fri_queries.len(),
        });
    }
    if proof.air_openings.len() != proof.queries.len() {
        return Err(Error::AirOpeningCountMismatch {
            expected: proof.queries.len(),
            actual: proof.air_openings.len(),
        });
    }
    let column_names = trace::column_names_for_batch(batch);
    let lde_chunk_size = backend::lde_chunk_size(params.fri.arity).max(1);
    let lde_leaf_count = leaf_count_for_values(lde_domain_size, lde_chunk_size)?;
    let lde_path_len = merkle_path_len_for_leaf_count(lde_leaf_count)?;
    let air_path_len = merkle_path_len_for_leaf_count(lde_domain_size)?;
    for (pos, (&expected_idx, query)) in expected_queries.iter().zip(&proof.queries).enumerate() {
        let expected_index =
            u32::try_from(expected_idx).map_err(|_| Error::QueryIndexOverflow {
                index: expected_idx,
            })?;
        if expected_index != query.index {
            return Err(Error::QueryMismatch { index: pos });
        }
        let leaf_index = expected_idx / lde_chunk_size;
        let chunk_offset = expected_idx % lde_chunk_size;
        let expected_chunk_len =
            expected_leaf_value_len(lde_domain_size, lde_chunk_size, leaf_index)?;
        if query.chunk_values.len() != expected_chunk_len {
            return Err(Error::QueryMismatch { index: pos });
        }
        if query.chunk_values.get(chunk_offset).copied() != Some(query.value) {
            return Err(Error::QueryMismatch { index: pos });
        }
        if query.merkle_path.len() != lde_path_len {
            return Err(Error::QueryMerklePathMismatch { index: pos });
        }
        let leaf = backend::hash_lde_chunk(leaf_index, &query.chunk_values)?;
        if !backend::verify_merkle_path(lde_root, leaf, leaf_index, &query.merkle_path)? {
            return Err(Error::QueryMerklePathMismatch { index: pos });
        }
        let air_opening = &proof.air_openings[pos];
        if usize::try_from(air_opening.index).ok() != Some(expected_idx)
            || air_opening.current_row.len() != column_names.len()
            || air_opening.next_row.len() != column_names.len()
        {
            return Err(Error::AirOpeningMismatch { index: pos });
        }
        if air_opening.current_row_path.len() != air_path_len
            || air_opening.next_row_path.len() != air_path_len
            || air_opening.composition_path.len() != air_path_len
        {
            return Err(Error::AirMerklePathMismatch { index: pos });
        }
        let current_leaf = backend::hash_air_trace_row(expected_idx, &air_opening.current_row)?;
        if !backend::verify_merkle_path(
            air_trace_root,
            current_leaf,
            expected_idx,
            &air_opening.current_row_path,
        )? {
            return Err(Error::AirMerklePathMismatch { index: pos });
        }
        let next_idx = expected_idx
            .checked_add(next_step)
            .ok_or(Error::QueryIndexOverflow {
                index: expected_idx,
            })?
            % lde_domain_size;
        let next_leaf = backend::hash_air_trace_row(next_idx, &air_opening.next_row)?;
        if !backend::verify_merkle_path(
            air_trace_root,
            next_leaf,
            next_idx,
            &air_opening.next_row_path,
        )? {
            return Err(Error::AirMerklePathMismatch { index: pos });
        }
        let expected_composition = backend::air_composition_value_for_rows(
            &column_names,
            &air_opening.current_row,
            &air_opening.next_row,
            &proof.alphas,
        )?;
        if expected_composition != air_opening.composition_value {
            return Err(Error::AirConstraintMismatch { index: pos });
        }
        let composition_leaf =
            backend::hash_air_composition_leaf(expected_idx, air_opening.composition_value)?;
        if !backend::verify_merkle_path(
            air_composition_root,
            composition_leaf,
            expected_idx,
            &air_opening.composition_path,
        )? {
            return Err(Error::AirMerklePathMismatch { index: pos });
        }
        verify_fri_query_chain(
            &proof.fri_queries[pos],
            FriQueryVerification {
                query_pos: pos,
                initial_index: expected_idx,
                initial_value: air_opening.composition_value,
                fri_layers: &proof.fri_layers,
                betas: &proof.betas,
                fri_layer_lengths: &fri_layer_lengths,
                arity: params.fri.arity,
            },
        )?;
    }
    Ok(())
}

fn ensure_trace_root_matches_batch(
    params: &StarkParameterSet,
    batch: &TransitionBatch,
    proof: &Proof,
) -> Result<()> {
    let trace = trace::build_trace(batch)?;
    let column_digests = trace::column_hashes(&trace, params)?;
    let expected_trace_root = trace::merkle_root_with_first_level(
        column_digests.leaves(),
        column_digests.fused_parents(),
    );
    if proof.trace_root != field_norito::core::to_bytes(expected_trace_root) {
        return Err(Error::TraceRootMismatch);
    }
    Ok(())
}

#[allow(clippy::too_many_lines)]
fn enforce_verify_limits(
    batch: &TransitionBatch,
    proof: &Proof,
    limits: VerifyLimits,
) -> Result<()> {
    if batch.transitions.len() > limits.max_transitions {
        return Err(Error::VerifierLimitExceeded {
            limit: "max_transitions",
            actual: batch.transitions.len(),
            max: limits.max_transitions,
        });
    }
    let batch_bytes = batch_size_hint(batch);
    if batch_bytes > limits.max_batch_bytes {
        return Err(Error::VerifierLimitExceeded {
            limit: "max_batch_bytes",
            actual: batch_bytes,
            max: limits.max_batch_bytes,
        });
    }
    let proof_bytes = proof_size_hint(proof);
    if proof_bytes > limits.max_proof_bytes {
        return Err(Error::VerifierLimitExceeded {
            limit: "max_proof_bytes",
            actual: proof_bytes,
            max: limits.max_proof_bytes,
        });
    }
    if proof.fri_layers.len() > limits.max_fri_layers {
        return Err(Error::VerifierLimitExceeded {
            limit: "max_fri_layers",
            actual: proof.fri_layers.len(),
            max: limits.max_fri_layers,
        });
    }
    if proof.queries.len() > limits.max_queries {
        return Err(Error::VerifierLimitExceeded {
            limit: "max_queries",
            actual: proof.queries.len(),
            max: limits.max_queries,
        });
    }
    for query in &proof.queries {
        if query.chunk_values.len() > limits.max_query_chunk_values {
            return Err(Error::VerifierLimitExceeded {
                limit: "max_query_chunk_values",
                actual: query.chunk_values.len(),
                max: limits.max_query_chunk_values,
            });
        }
        if query.merkle_path.len() > limits.max_query_path_len {
            return Err(Error::VerifierLimitExceeded {
                limit: "max_query_path_len",
                actual: query.merkle_path.len(),
                max: limits.max_query_path_len,
            });
        }
    }
    if proof.fri_queries.len() > limits.max_queries {
        return Err(Error::VerifierLimitExceeded {
            limit: "max_queries",
            actual: proof.fri_queries.len(),
            max: limits.max_queries,
        });
    }
    if proof.air_openings.len() > limits.max_queries {
        return Err(Error::VerifierLimitExceeded {
            limit: "max_queries",
            actual: proof.air_openings.len(),
            max: limits.max_queries,
        });
    }
    for air_opening in &proof.air_openings {
        for row_len in [air_opening.current_row.len(), air_opening.next_row.len()] {
            if row_len > limits.max_air_row_values {
                return Err(Error::VerifierLimitExceeded {
                    limit: "max_air_row_values",
                    actual: row_len,
                    max: limits.max_air_row_values,
                });
            }
        }
        for path_len in [
            air_opening.current_row_path.len(),
            air_opening.next_row_path.len(),
            air_opening.composition_path.len(),
        ] {
            if path_len > limits.max_query_path_len {
                return Err(Error::VerifierLimitExceeded {
                    limit: "max_query_path_len",
                    actual: path_len,
                    max: limits.max_query_path_len,
                });
            }
        }
    }
    for fri_query in &proof.fri_queries {
        if fri_query.final_values.len() > limits.max_fri_round_values {
            return Err(Error::VerifierLimitExceeded {
                limit: "max_fri_round_values",
                actual: fri_query.final_values.len(),
                max: limits.max_fri_round_values,
            });
        }
        if fri_query.final_merkle_path.len() > limits.max_query_path_len {
            return Err(Error::VerifierLimitExceeded {
                limit: "max_query_path_len",
                actual: fri_query.final_merkle_path.len(),
                max: limits.max_query_path_len,
            });
        }
        for round in &fri_query.rounds {
            if round.values.len() > limits.max_fri_round_values {
                return Err(Error::VerifierLimitExceeded {
                    limit: "max_fri_round_values",
                    actual: round.values.len(),
                    max: limits.max_fri_round_values,
                });
            }
            if round.merkle_path.len() > limits.max_query_path_len {
                return Err(Error::VerifierLimitExceeded {
                    limit: "max_query_path_len",
                    actual: round.merkle_path.len(),
                    max: limits.max_query_path_len,
                });
            }
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct FriQueryVerification<'a> {
    query_pos: usize,
    initial_index: usize,
    initial_value: u64,
    fri_layers: &'a [[u8; 32]],
    betas: &'a [u64],
    fri_layer_lengths: &'a [usize],
    arity: u32,
}

fn verify_fri_query_chain(
    fri_query: &FriQueryOpening,
    context: FriQueryVerification<'_>,
) -> Result<()> {
    let FriQueryVerification {
        query_pos,
        initial_index,
        initial_value,
        fri_layers,
        betas,
        fri_layer_lengths,
        arity,
    } = context;
    let arity = usize::try_from(arity).map_err(|_| Error::FriArity(arity))?;
    if arity == 0 {
        return Err(Error::FriArity(0));
    }
    if usize::try_from(fri_query.initial_index).ok() != Some(initial_index) {
        return Err(Error::QueryMismatch { index: query_pos });
    }
    if fri_query.rounds.len() != betas.len() {
        return Err(Error::FriChallengeLengthMismatch {
            expected: betas.len(),
            actual: fri_query.rounds.len(),
        });
    }
    if fri_layers.len() != betas.len() + 1 || fri_layer_lengths.len() != fri_layers.len() {
        return Err(Error::FriLayerLengthMismatch {
            expected: betas.len() + 1,
            actual: fri_layers.len(),
        });
    }

    let mut index = initial_index;
    let mut value = initial_value;
    for (round, opening) in fri_query.rounds.iter().enumerate() {
        let round_len = fri_layer_lengths[round];
        if index >= round_len {
            return Err(Error::QueryMismatch { index: query_pos });
        }
        let leaf_index = index / arity;
        let expected_values_len = expected_leaf_value_len(round_len, arity, leaf_index)?;
        if usize::try_from(opening.round).ok() != Some(round)
            || usize::try_from(opening.index).ok() != Some(index)
            || opening.values.len() != expected_values_len
        {
            return Err(Error::QueryMismatch { index: query_pos });
        }
        let offset = index % arity;
        if opening.values.get(offset).copied() != Some(value) {
            return Err(Error::QueryMismatch { index: query_pos });
        }
        let round_leaf_count = leaf_count_for_values(round_len, arity)?;
        let round_path_len = merkle_path_len_for_leaf_count(round_leaf_count)?;
        if opening.merkle_path.len() != round_path_len {
            return Err(Error::QueryMerklePathMismatch { index: query_pos });
        }
        let root = field_norito::core::from_bytes(&fri_layers[round])
            .ok_or(Error::FriLayerMismatch { round })?;
        let leaf = backend::hash_fri_chunk(round, leaf_index, &opening.values)?;
        if !backend::verify_merkle_path(root, leaf, leaf_index, &opening.merkle_path)? {
            return Err(Error::QueryMerklePathMismatch { index: query_pos });
        }
        let folded = fold_fri_values(&opening.values, betas[round]);
        if folded != opening.folded_value {
            return Err(Error::QueryMismatch { index: query_pos });
        }
        index = leaf_index;
        value = folded;
    }

    let final_len = *fri_layer_lengths
        .last()
        .expect("FRI layer lengths checked non-empty");
    if usize::try_from(fri_query.final_index).ok() != Some(index) || index >= final_len {
        return Err(Error::QueryMismatch { index: query_pos });
    }
    let final_leaf_index = index / arity;
    let final_offset = index % arity;
    let expected_final_values_len = expected_leaf_value_len(final_len, arity, final_leaf_index)?;
    if fri_query.final_values.len() != expected_final_values_len {
        return Err(Error::QueryMismatch { index: query_pos });
    }
    if fri_query.final_values.get(final_offset).copied() != Some(value) {
        return Err(Error::QueryMismatch { index: query_pos });
    }
    let final_round = betas.len();
    let final_leaf_count = leaf_count_for_values(final_len, arity)?;
    let final_path_len = merkle_path_len_for_leaf_count(final_leaf_count)?;
    if fri_query.final_merkle_path.len() != final_path_len {
        return Err(Error::QueryMerklePathMismatch { index: query_pos });
    }
    let final_root = field_norito::core::from_bytes(&fri_layers[final_round])
        .ok_or(Error::FriLayerMismatch { round: final_round })?;
    let final_leaf =
        backend::hash_fri_chunk(final_round, final_leaf_index, &fri_query.final_values)?;
    if !backend::verify_merkle_path(
        final_root,
        final_leaf,
        final_leaf_index,
        &fri_query.final_merkle_path,
    )? {
        return Err(Error::QueryMerklePathMismatch { index: query_pos });
    }
    Ok(())
}

fn expected_fri_layer_lengths(
    domain_size: usize,
    arity: u32,
    max_reductions: u32,
) -> Result<Vec<usize>> {
    let arity = usize::try_from(arity).map_err(|_| Error::FriArity(arity))?;
    if arity == 0 {
        return Err(Error::FriArity(0));
    }
    let max_rounds = usize::try_from(max_reductions).expect("FRI reduction bound fits usize");
    let mut current = domain_size;
    let mut rounds = 0usize;
    let mut lengths = Vec::new();
    while current > 1 && rounds < max_rounds {
        current = pad_len_to_arity(current, arity)?;
        lengths.push(current);
        current /= arity;
        rounds += 1;
    }
    lengths.push(current);
    Ok(lengths)
}

fn pad_len_to_arity(len: usize, arity: usize) -> Result<usize> {
    if arity == 0 {
        return Err(Error::FriArity(0));
    }
    let remainder = len % arity;
    if remainder == 0 {
        return Ok(len);
    }
    len.checked_add(arity - remainder)
        .ok_or(Error::TraceLengthOverflow { rows: len })
}

fn leaf_count_for_values(value_count: usize, chunk_size: usize) -> Result<usize> {
    if value_count == 0 || chunk_size == 0 {
        return Err(Error::QueryIndexOutOfRange {
            index: 0,
            len: value_count,
        });
    }
    Ok(value_count.div_ceil(chunk_size))
}

fn expected_leaf_value_len(
    value_count: usize,
    chunk_size: usize,
    leaf_index: usize,
) -> Result<usize> {
    if value_count == 0 || chunk_size == 0 {
        return Err(Error::QueryIndexOutOfRange {
            index: 0,
            len: value_count,
        });
    }
    let start = leaf_index
        .checked_mul(chunk_size)
        .ok_or(Error::QueryIndexOverflow { index: leaf_index })?;
    if start >= value_count {
        return Err(Error::QueryIndexOutOfRange {
            index: start,
            len: value_count,
        });
    }
    Ok(value_count.saturating_sub(start).min(chunk_size))
}

fn merkle_path_len_for_leaf_count(leaf_count: usize) -> Result<usize> {
    if leaf_count == 0 {
        return Err(Error::QueryIndexOutOfRange { index: 0, len: 0 });
    }
    let mut current = leaf_count;
    let mut depth = 0usize;
    loop {
        current = pad_len_to_arity(current, 2)?;
        depth = depth
            .checked_add(1)
            .ok_or(Error::TraceLengthOverflow { rows: leaf_count })?;
        let next = current / 2;
        if next == 1 {
            return Ok(depth);
        }
        current = next;
    }
}

const GOLDILOCKS_MODULUS: u64 = 0xffff_ffff_0000_0001;

fn fold_fri_values(values: &[u64], challenge: u64) -> u64 {
    let mut acc = 0u64;
    let mut power = 1u64;
    for &value in values {
        acc = add_mod(acc, mul_mod(value, power));
        power = mul_mod(power, challenge);
    }
    acc
}

fn add_mod(a: u64, b: u64) -> u64 {
    let sum = u128::from(a) + u128::from(b);
    u64::try_from(sum % u128::from(GOLDILOCKS_MODULUS)).expect("modulus reduction fits in u64")
}

fn mul_mod(a: u64, b: u64) -> u64 {
    let product = u128::from(a) * u128::from(b);
    u64::try_from(product % u128::from(GOLDILOCKS_MODULUS)).expect("modulus reduction fits in u64")
}

fn batch_size_hint(batch: &TransitionBatch) -> usize {
    let mut total = batch.parameter.len();
    for transition in &batch.transitions {
        total = total
            .saturating_add(transition.key.len())
            .saturating_add(transition.pre_value.len())
            .saturating_add(transition.post_value.len())
            .saturating_add(operation_size_hint(&transition.operation));
    }
    for (key, value) in &batch.metadata {
        total = total.saturating_add(key.len()).saturating_add(value.len());
    }
    total
}

fn proof_size_hint(proof: &Proof) -> usize {
    let mut total = 0usize;
    total = total.saturating_add(2); // protocol_version
    total = total.saturating_add(2); // params_version
    total = total.saturating_add(proof.parameter.len());
    total = total.saturating_add(32); // trace_commitment
    total = total.saturating_add(public_io_size_hint(&proof.public_io));
    total = total.saturating_add(32 * 4); // trace, AIR, composition, and lookup roots
    total = total.saturating_add(4); // lde_domain_size
    total = total.saturating_add(8); // lookup_grand_product
    total = total.saturating_add(8); // lookup_challenge
    total = total.saturating_add(proof.alphas.len().saturating_mul(8));
    total = total.saturating_add(proof.betas.len().saturating_mul(8));
    total = total.saturating_add(proof.fri_layers.len().saturating_mul(32));
    for query in &proof.queries {
        total = total.saturating_add(4); // index
        total = total.saturating_add(8); // value
        total = total.saturating_add(query.chunk_values.len().saturating_mul(8));
        total = total.saturating_add(query.merkle_path.len().saturating_mul(8));
    }
    for opening in &proof.air_openings {
        total = total.saturating_add(4); // index
        total = total.saturating_add(opening.current_row.len().saturating_mul(8));
        total = total.saturating_add(opening.next_row.len().saturating_mul(8));
        total = total.saturating_add(opening.current_row_path.len().saturating_mul(8));
        total = total.saturating_add(opening.next_row_path.len().saturating_mul(8));
        total = total.saturating_add(8); // composition_value
        total = total.saturating_add(opening.composition_path.len().saturating_mul(8));
    }
    for query in &proof.fri_queries {
        total = total.saturating_add(4); // initial_index
        for round in &query.rounds {
            total = total.saturating_add(4); // round
            total = total.saturating_add(4); // index
            total = total.saturating_add(round.values.len().saturating_mul(8));
            total = total.saturating_add(8); // folded_value
            total = total.saturating_add(round.merkle_path.len().saturating_mul(8));
        }
        total = total.saturating_add(4); // final_index
        total = total.saturating_add(query.final_values.len().saturating_mul(8));
        total = total.saturating_add(query.final_merkle_path.len().saturating_mul(8));
    }
    total
}

fn public_io_size_hint(public_io: &PublicIO) -> usize {
    let mut total = 0usize;
    total = total.saturating_add(16); // dsid
    total = total.saturating_add(8); // slot
    total = total.saturating_add(32 * 5); // roots, tx set, and ordering hashes
    total = total.saturating_add(public_io.permission_hashes.len().saturating_mul(32));
    total
}

fn operation_size_hint(operation: &crate::OperationKind) -> usize {
    match operation {
        crate::OperationKind::RoleGrant {
            role_id,
            permission_id,
            ..
        }
        | crate::OperationKind::RoleRevoke {
            role_id,
            permission_id,
            ..
        } => role_id.len().saturating_add(permission_id.len()),
        crate::OperationKind::Transfer
        | crate::OperationKind::Mint
        | crate::OperationKind::Burn
        | crate::OperationKind::MetaSet => 0,
    }
}

fn materialise_proof(
    commitment: Hash,
    public_io: PublicIO,
    artifact: BackendArtifact,
    params_version: u16,
) -> Result<Proof> {
    if artifact.query_openings.len() != artifact.query_chunks.len() {
        return Err(Error::QueryCountMismatch {
            expected: artifact.query_openings.len(),
            actual: artifact.query_chunks.len(),
        });
    }
    if artifact.query_openings.len() != artifact.query_paths.len() {
        return Err(Error::QueryCountMismatch {
            expected: artifact.query_openings.len(),
            actual: artifact.query_paths.len(),
        });
    }
    if artifact.query_openings.len() != artifact.fri_query_openings.len() {
        return Err(Error::QueryCountMismatch {
            expected: artifact.query_openings.len(),
            actual: artifact.fri_query_openings.len(),
        });
    }
    if artifact.query_openings.len() != artifact.air_openings.len() {
        return Err(Error::AirOpeningCountMismatch {
            expected: artifact.query_openings.len(),
            actual: artifact.air_openings.len(),
        });
    }
    let fri_layers = artifact
        .fri_layers
        .into_iter()
        .map(field_norito::core::to_bytes)
        .collect();
    let queries = artifact
        .query_openings
        .into_iter()
        .zip(artifact.query_chunks)
        .zip(artifact.query_paths)
        .map(
            |(((index, value), chunk_values), merkle_path)| QueryOpening {
                index,
                value,
                chunk_values,
                merkle_path,
            },
        )
        .collect();
    Ok(Proof {
        protocol_version: PROTOCOL_VERSION,
        params_version,
        parameter: artifact.parameter,
        trace_commitment: commitment,
        public_io,
        trace_root: field_norito::core::to_bytes(artifact.trace_root),
        air_trace_root: field_norito::core::to_bytes(artifact.air_trace_root),
        air_composition_root: field_norito::core::to_bytes(artifact.air_composition_root),
        lookup_root: field_norito::core::to_bytes(artifact.lookup_root),
        lde_domain_size: artifact.lde_domain_size,
        lookup_grand_product: artifact.lookup_grand_product,
        lookup_challenge: artifact.lookup_challenge,
        alphas: artifact.alphas,
        betas: artifact.fri_betas,
        fri_layers,
        queries,
        air_openings: artifact.air_openings,
        fri_queries: artifact.fri_query_openings,
    })
}

fn build_public_io(
    batch: &TransitionBatch,
    ordering_hash: Hash,
    permission_hashes: Vec<[u8; 32]>,
) -> PublicIO {
    let inputs = &batch.public_inputs;
    let perm_root = if is_zero_bytes(&inputs.perm_root) {
        perm_root_from_permission_hashes(&permission_hashes)
    } else {
        inputs.perm_root
    };
    let tx_set_hash = if is_zero_bytes(&inputs.tx_set_hash) {
        tx_set_hash_from_ordering(&ordering_hash)
    } else {
        inputs.tx_set_hash
    };
    PublicIO {
        dsid: inputs.dsid,
        slot: inputs.slot,
        old_root: inputs.old_root,
        new_root: inputs.new_root,
        perm_root,
        tx_set_hash,
        ordering_hash: hash_norito::core::to_bytes(&ordering_hash),
        permission_hashes,
    }
}

fn ensure_public_io_matches(expected: &PublicIO, actual: &PublicIO) -> Result<()> {
    if actual.dsid != expected.dsid {
        return Err(Error::PublicIoMismatch { field: "dsid" });
    }
    if actual.slot != expected.slot {
        return Err(Error::PublicIoMismatch { field: "slot" });
    }
    if actual.old_root != expected.old_root {
        return Err(Error::PublicIoMismatch { field: "old_root" });
    }
    if actual.new_root != expected.new_root {
        return Err(Error::PublicIoMismatch { field: "new_root" });
    }
    if actual.perm_root != expected.perm_root {
        return Err(Error::PublicIoMismatch { field: "perm_root" });
    }
    if actual.tx_set_hash != expected.tx_set_hash {
        return Err(Error::PublicIoMismatch {
            field: "tx_set_hash",
        });
    }
    if actual.ordering_hash != expected.ordering_hash {
        return Err(Error::OrderingHashMismatch);
    }
    if actual.permission_hashes != expected.permission_hashes {
        return Err(Error::PermissionHashMismatch);
    }
    Ok(())
}

fn is_zero_bytes(bytes: &[u8]) -> bool {
    bytes.iter().all(|&b| b == 0)
}

fn perm_root_from_permission_hashes(hashes: &[[u8; 32]]) -> [u8; 32] {
    if hashes.is_empty() {
        return [0u8; 32];
    }
    let mut payload = Vec::with_capacity(PERM_ROOT_DOMAIN.len() + hashes.len() * 32);
    payload.extend_from_slice(PERM_ROOT_DOMAIN);
    for hash in hashes {
        payload.extend_from_slice(hash);
    }
    hash_norito::core::to_bytes(&Hash::new(payload))
}

fn tx_set_hash_from_ordering(ordering_hash: &Hash) -> [u8; 32] {
    let mut payload = Vec::with_capacity(TX_SET_DOMAIN.len() + Hash::LENGTH);
    payload.extend_from_slice(TX_SET_DOMAIN);
    payload.extend_from_slice(ordering_hash.as_ref());
    hash_norito::core::to_bytes(&Hash::new(payload))
}

fn collect_permission_hashes(batch: &TransitionBatch) -> Result<Vec<[u8; 32]>> {
    let mut canonical = batch.clone();
    canonical.sort();
    let mut hashes = Vec::new();
    for transition in &canonical.transitions {
        match &transition.operation {
            crate::OperationKind::RoleGrant {
                role_id,
                permission_id,
                epoch,
            }
            | crate::OperationKind::RoleRevoke {
                role_id,
                permission_id,
                epoch,
            } => {
                let digest = trace::permission_hash(role_id, permission_id, *epoch)?;
                hashes.push(field_norito::core::to_bytes(digest));
            }
            _ => {}
        }
    }
    Ok(hashes)
}

fn canonical_params_version(params: &StarkParameterSet) -> Option<u16> {
    CANONICAL_PARAMETER_SETS
        .iter()
        .position(|candidate| candidate.name == params.name)
        .and_then(|idx| u16::try_from(idx + 1).ok())
}

mod hash_norito {
    pub mod core {
        use iroha_crypto::Hash;

        pub fn to_bytes(hash: &Hash) -> [u8; 32] {
            let mut out = [0u8; 32];
            out.copy_from_slice(hash.as_ref());
            out
        }
    }
}

mod field_norito {
    pub mod core {
        pub fn to_bytes(value: u64) -> [u8; 32] {
            let mut out = [0u8; 32];
            out[..8].copy_from_slice(&value.to_le_bytes());
            out
        }

        pub fn from_bytes(bytes: &[u8; 32]) -> Option<u64> {
            if bytes[8..].iter().any(|byte| *byte != 0) {
                return None;
            }
            Some(u64::from_le_bytes(
                bytes[..8].try_into().expect("slice length is 8"),
            ))
        }
    }
}

#[cfg(test)]
mod tests;
