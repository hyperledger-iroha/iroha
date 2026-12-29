//! Shared transparent STARK substrate for proof-managed private-note pools.
//!
//! This module owns proof-system mechanics and relation-neutral note chips:
//! canonical byte range checks, a three-lane byte-copy permutation, masked
//! trace LDEs, verifier-fixed preprocessing, quotient composition, SHA-256
//! vector-row commitments, binary FRI, grinding, and the exact aggregate
//! proof codec. Protocol adapters retain their statement policy, ordered hash
//! schedule, profile-only rows, public-input digest, and error mapping.
//!
//! The substrate deliberately has no activation or ledger-effect API. A
//! profile is not safe to expose until its extension-domain residue evaluator,
//! strict proof adversaries, native differential tests, and typed state
//! transition are all complete.

use std::collections::BTreeSet;

use iroha_data_model::privacy::TAIRA_PRIVACY_MAX_PROOF_BYTES_PER_ACTION_V1;
use rand::TryRngCore;
use sha2::{Digest as _, Sha256};
use thiserror::Error;

use super::{
    aggregate_stark::{self as aggregate, AggregateOpenedRowEvaluatorV1},
    transparent_stark::{
        GOLDILOCKS_GENERATOR_V1, GoldilocksFieldV1 as F, GoldilocksFp4V1 as E,
        ReplayableTraceMaskV1, TransparentStarkErrorV1, TransparentTranscriptV1,
        goldilocks_evaluate_coset_v1, goldilocks_ifft_v1, goldilocks_primitive_root_v1,
        grind_nonce_v1, masked_trace_lde_column_with_mask_v1, sample_trace_mask_v1,
        transparent_stark_zk_mask_geometry_v1, verify_grinding_nonce_v1,
    },
};

/// Number of byte-copy cells in every shared note row.
pub(crate) const NOTE_COPY_WIDTH_V1: usize = 8;
/// Independent copy-permutation lanes.
pub(crate) const NOTE_COPY_LANES_V1: usize = 3;
/// Byte decomposition columns in the copy auxiliary trace.
pub(crate) const NOTE_COPY_BIT_COLUMNS_V1: usize = NOTE_COPY_WIDTH_V1 * 8;
/// Dual running products and product-tree columns per copy lane.
pub(crate) const NOTE_COPY_PRODUCT_COLUMNS_PER_LANE_V1: usize = 18;
/// Complete shared copy auxiliary width.
pub(crate) const NOTE_COPY_AUX_WIDTH_V1: usize =
    NOTE_COPY_BIT_COLUMNS_V1 + NOTE_COPY_LANES_V1 * NOTE_COPY_PRODUCT_COLUMNS_PER_LANE_V1;
/// Verifier-fixed copy columns: identity, sigma, policy, and boundaries.
pub(crate) const NOTE_COPY_FIXED_WIDTH_V1: usize = NOTE_COPY_WIDTH_V1 * 5 + 3;
/// Maximum algebraic degree of every shared copy-chip constraint.
pub(crate) const NOTE_COPY_CONSTRAINT_DEGREE_V1: u8 = 2;
/// Number of shared copy constraints before profile-only residues.
pub(crate) const NOTE_COPY_CONSTRAINT_COUNT_V1: usize =
    NOTE_COPY_BIT_COLUMNS_V1 + 3 * NOTE_COPY_WIDTH_V1 + 21 * NOTE_COPY_LANES_V1;

const COPY_FIXED_IDENTITY_OFFSET: usize = 0;
const COPY_FIXED_SIGMA_OFFSET: usize = COPY_FIXED_IDENTITY_OFFSET + NOTE_COPY_WIDTH_V1;
const COPY_FIXED_INACTIVE_OFFSET: usize = COPY_FIXED_SIGMA_OFFSET + NOTE_COPY_WIDTH_V1;
const COPY_FIXED_CONSTANT_SELECTOR_OFFSET: usize = COPY_FIXED_INACTIVE_OFFSET + NOTE_COPY_WIDTH_V1;
const COPY_FIXED_CONSTANT_VALUE_OFFSET: usize =
    COPY_FIXED_CONSTANT_SELECTOR_OFFSET + NOTE_COPY_WIDTH_V1;
const COPY_FIXED_FIRST: usize = COPY_FIXED_CONSTANT_VALUE_OFFSET + NOTE_COPY_WIDTH_V1;
const COPY_FIXED_LAST: usize = COPY_FIXED_FIRST + 1;
const COPY_FIXED_TRANSITION: usize = COPY_FIXED_LAST + 1;

const COPY_AUX_BITS_OFFSET: usize = 0;
const COPY_AUX_PRODUCTS_OFFSET: usize = COPY_AUX_BITS_OFFSET + NOTE_COPY_BIT_COLUMNS_V1;
const COPY_NUMERATOR_BEFORE: usize = 0;
const COPY_NUMERATOR_AFTER: usize = 1;
const COPY_DENOMINATOR_BEFORE: usize = 2;
const COPY_DENOMINATOR_AFTER: usize = 3;
const COPY_NUMERATOR_PAIRS: usize = 4;
const COPY_NUMERATOR_QUADS: usize = 8;
const COPY_NUMERATOR_TOTAL: usize = 10;
const COPY_DENOMINATOR_PAIRS: usize = 11;
const COPY_DENOMINATOR_QUADS: usize = 15;
const COPY_DENOMINATOR_TOTAL: usize = 17;

const NOTE_CONSTRAINT_ALPHA_LABEL_V1: &[u8] = b"proof-managed-note-stark-constraint-alpha-v1";
const NOTE_DEEP_BASE_CURRENT_MIX_LABEL_V1: &[u8] =
    b"proof-managed-note-stark-deep-base-current-mix-v1";
const NOTE_DEEP_BASE_NEXT_MIX_LABEL_V1: &[u8] = b"proof-managed-note-stark-deep-base-next-mix-v1";
const NOTE_DEEP_AUX_CURRENT_MIX_LABEL_V1: &[u8] =
    b"proof-managed-note-stark-deep-aux-current-mix-v1";
const NOTE_DEEP_AUX_NEXT_MIX_LABEL_V1: &[u8] = b"proof-managed-note-stark-deep-aux-next-mix-v1";
const NOTE_DEEP_COMPOSITION_MIX_LABEL_V1: &[u8] =
    b"proof-managed-note-stark-deep-composition-mix-v1";
const NOTE_GRINDING_LABEL_V1: &[u8] = b"proof-managed-note-stark-grinding-nonce-v1";
const NOTE_COPY_BETA_LABEL_V1: &[u8] = b"proof-managed-note-stark-copy-beta-v1";
const NOTE_COPY_GAMMA_LABEL_V1: &[u8] = b"proof-managed-note-stark-copy-gamma-v1";
const NOTE_SHARED_PROFILE_BINDING_LABEL_V1: &[u8] =
    b"proof-managed-note-stark-shared-profile-binding-v1";
const NOTE_COMBINED_PROFILE_DIGEST_DOMAIN_V1: &[u8] =
    b"iroha.privacy.proof-managed-note-stark.combined-profile.v1";

/// Sole first-release proof-system identity for proof-managed note pools.
pub(crate) const PROOF_MANAGED_NOTE_STARK_SUITE_V1: &[u8] = b"StarkFriSha256Goldilocks";
/// Independent composition and FRI lanes in the first-release profile.
pub(crate) const PROOF_MANAGED_NOTE_SECURITY_LANES_V1: usize = 1;
/// Unique shared extension-domain queries in the first-release profile.
pub(crate) const PROOF_MANAGED_NOTE_QUERY_COUNT_V1: usize = 60;
/// Trace-to-LDE blow-up logarithm in the first-release profile.
pub(crate) const PROOF_MANAGED_NOTE_BLOWUP_LOG2_V1: u8 = 6;
/// Terminal FRI vector logarithm in the first-release profile.
pub(crate) const PROOF_MANAGED_NOTE_TERMINAL_LOG2_V1: u8 = 10;
/// Exact terminal FRI polynomial-degree bound.
pub(crate) const PROOF_MANAGED_NOTE_TERMINAL_DEGREE_BOUND_V1: usize = 31;
/// Coefficient chunks used to normalize degree-four quotient polynomials.
pub(crate) const PROOF_MANAGED_NOTE_COMPOSITION_DEGREE_CHUNKS_V1: usize = 4;
/// One out-of-domain DEEP-ALI query binds each neighboring-row AIR.
pub(crate) const PROOF_MANAGED_NOTE_DEEP_QUERY_COUNT_V1: usize = 1;
/// Largest native trace supported by the shared first-release soundness proof.
pub(crate) const PROOF_MANAGED_NOTE_MAX_NATIVE_TRACE_LOG2_V1: u8 = 14;
/// Inclusive trace zero-knowledge mask degree.
pub(crate) const PROOF_MANAGED_NOTE_MASK_DEGREE_V1: usize = 443;
/// Largest constraint degree supported by the first-release FRI profile.
pub(crate) const PROOF_MANAGED_NOTE_MAX_CONSTRAINT_DEGREE_V1: u8 = 4;
/// Exact transcript grinding target.
pub(crate) const PROOF_MANAGED_NOTE_GRINDING_BITS_V1: u8 = 20;
/// Required non-grinding soundness floor for every proof-managed note profile.
pub(crate) const PROOF_MANAGED_NOTE_TARGET_SOUNDNESS_BITS_V1: u16 = 128;
/// Machine-checked affine-batched FRI query-error exponent at 60 queries.
pub(crate) const PROOF_MANAGED_NOTE_FRI_QUERY_ERROR_BITS_V1: u16 = 136;
/// Worst-case commitment-error exponent at the maximum native trace.
pub(crate) const PROOF_MANAGED_NOTE_FRI_COMMITMENT_ERROR_BITS_MIN_V1: u16 = 191;
/// Affine batching parameter in the sole first-release FRI theorem instance.
pub(crate) const PROOF_MANAGED_NOTE_FRI_BATCHING_PARAMETER_M_V1: u8 = 3;
/// Exact effective FRI code-rate numerator.
pub(crate) const PROOF_MANAGED_NOTE_FRI_RATE_NUMERATOR_V1: u8 = 1;
/// Exact effective FRI code-rate denominator.
pub(crate) const PROOF_MANAGED_NOTE_FRI_RATE_DENOMINATOR_V1: u8 = 32;
/// Complete affine arities whose sum enters the commitment-error term.
pub(crate) const PROOF_MANAGED_NOTE_FRI_AFFINE_ARITIES_V1: [u8; 3] = [2, 2, 2];
/// Proven lower-bound exponent for the Goldilocks quartic extension field.
pub(crate) const PROOF_MANAGED_NOTE_EXTENSION_FIELD_LOWER_BOUND_BITS_V1: u16 = 252;
/// Complete relation-neutral first-release proof-driver geometry.
///
/// Protocol adapters bind a separate relation descriptor. The canonical
/// profile digest frames this shared descriptor first and the relation
/// descriptor second, so neither layer can silently restate stale geometry.
pub(crate) const PROOF_MANAGED_NOTE_STARK_GEOMETRY_DESCRIPTOR_V1: &[u8] = b"proof-managed-note-stark-geometry-v1:proof=StarkFriSha256Goldilocks:base-field=goldilocks:challenge-field=goldilocks-fp4:merkle=sha256:transcript=sha256:copy-width=8:copy-lanes=3:copy-aux-width=118:copy-fixed-width=43:copy-constraints=151:copy-constraint-degree=2:security-lanes=1:queries=60:lde-blowup=64:composition-degree-chunks=4:deep-points=1:deep-openings=base-current,base-next,aux-current,aux-next,composition:deep-mixes=independent:max-native-trace-log2=14:trace-mask-degree=443:trace-mask-coefficients=444:max-constraint-degree=4:fri-terminal=1024:fri-degree=31:fri-input=deep-ali:fri-theorem=affine-batched-theorem2:l-minus-one=3/2:batching-m=3:rho=1/32:affine-arities=2,2,2:extension-field-lower-bound-bits=252:query-error-bits=136:commitment-error-bits-min=191:target-soundness-bits=128:grinding=20-nonadditive:codec=fixed-shape-big-endian";
/// SHA-256 of [`PROOF_MANAGED_NOTE_STARK_GEOMETRY_DESCRIPTOR_V1`].
pub(crate) const PROOF_MANAGED_NOTE_STARK_GEOMETRY_DIGEST_V1: [u8; 32] = [
    0x44, 0x2a, 0xf0, 0x7c, 0xaf, 0x81, 0x76, 0xe5, 0x5e, 0xaf, 0x01, 0xdd, 0x72, 0x3a, 0xbd, 0x10,
    0xf8, 0xd9, 0x3a, 0x8e, 0xc0, 0xf3, 0x62, 0x98, 0x0f, 0xb7, 0xa3, 0xa1, 0x62, 0x61, 0x93, 0xe4,
];

/// Derive the canonical digest of shared proof geometry plus one relation.
pub(crate) fn proof_managed_note_stark_profile_digest_v1(relation_descriptor: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(NOTE_COMBINED_PROFILE_DIGEST_DOMAIN_V1);
    hasher.update(2_u64.to_be_bytes());
    for field in [
        PROOF_MANAGED_NOTE_STARK_GEOMETRY_DESCRIPTOR_V1,
        relation_descriptor,
    ] {
        hasher.update(u64::try_from(field.len()).unwrap_or(u64::MAX).to_be_bytes());
        hasher.update(field);
    }
    hasher.finalize().into()
}

/// Shared proof-driver or copy-chip failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub(crate) enum ProofManagedNoteStarkErrorV1 {
    /// The compiled profile or verifier-derived trace shape is invalid.
    #[error("proof-managed note STARK profile is invalid")]
    InvalidProfile,
    /// A prover trace does not have the exact compiled shape.
    #[error("proof-managed note STARK trace shape is invalid")]
    InvalidTrace,
    /// A byte-copy policy, permutation, or product relation is invalid.
    #[error("proof-managed note STARK copy relation is invalid")]
    Copy,
    /// A profile-specific algebraic residue failed.
    #[error("proof-managed note STARK relation constraint is invalid")]
    Constraint,
    /// The proof wire is empty, malformed, non-canonical, or oversized.
    #[error("proof-managed note STARK proof wire is invalid")]
    ProofWire,
    /// A committed trace opening failed.
    #[error("proof-managed note STARK trace opening is invalid")]
    TraceOpening,
    /// A quotient or composition opening failed.
    #[error("proof-managed note STARK composition opening is invalid")]
    Composition,
    /// A FRI opening or degree check failed.
    #[error("proof-managed note STARK FRI relation is invalid")]
    Fri,
    /// Transcript challenges, grinding, or query positions differ.
    #[error("proof-managed note STARK transcript is invalid")]
    Transcript,
    /// Masking entropy is unavailable.
    #[error("proof-managed note STARK masking entropy is unavailable")]
    Randomness,
    /// A bounded allocation or checked dimension calculation failed.
    #[error("proof-managed note STARK resource bound is exceeded")]
    Resource,
    /// A checked internal invariant failed.
    #[error("proof-managed note STARK internal invariant failed")]
    Internal,
}

fn map_transparent_error_v1(error: TransparentStarkErrorV1) -> ProofManagedNoteStarkErrorV1 {
    match error {
        TransparentStarkErrorV1::RandomnessUnavailable => ProofManagedNoteStarkErrorV1::Randomness,
        TransparentStarkErrorV1::AllocationFailure => ProofManagedNoteStarkErrorV1::Resource,
        TransparentStarkErrorV1::NonCanonicalField | TransparentStarkErrorV1::MalformedProof => {
            ProofManagedNoteStarkErrorV1::ProofWire
        }
        TransparentStarkErrorV1::FriDegree => ProofManagedNoteStarkErrorV1::Fri,
        TransparentStarkErrorV1::InvalidMerkleShape => ProofManagedNoteStarkErrorV1::TraceOpening,
        TransparentStarkErrorV1::ChallengeSamplingExhausted
        | TransparentStarkErrorV1::QuerySamplingExhausted
        | TransparentStarkErrorV1::InvalidGrinding => ProofManagedNoteStarkErrorV1::Transcript,
        _ => ProofManagedNoteStarkErrorV1::Internal,
    }
}

fn map_aggregate_error_v1(error: aggregate::AggregateStarkErrorV1) -> ProofManagedNoteStarkErrorV1 {
    match error {
        aggregate::AggregateStarkErrorV1::InvalidLayout => {
            ProofManagedNoteStarkErrorV1::InvalidProfile
        }
        aggregate::AggregateStarkErrorV1::InvalidProofShape => {
            ProofManagedNoteStarkErrorV1::ProofWire
        }
        aggregate::AggregateStarkErrorV1::MalformedProof
        | aggregate::AggregateStarkErrorV1::ProofTooLarge
        | aggregate::AggregateStarkErrorV1::NonCanonicalField => {
            ProofManagedNoteStarkErrorV1::ProofWire
        }
        aggregate::AggregateStarkErrorV1::TraceOpening => {
            ProofManagedNoteStarkErrorV1::TraceOpening
        }
        aggregate::AggregateStarkErrorV1::ConstraintOpening => {
            ProofManagedNoteStarkErrorV1::Composition
        }
        aggregate::AggregateStarkErrorV1::DeepOpening => ProofManagedNoteStarkErrorV1::Composition,
        aggregate::AggregateStarkErrorV1::FriOpening
        | aggregate::AggregateStarkErrorV1::FriDegree => ProofManagedNoteStarkErrorV1::Fri,
        aggregate::AggregateStarkErrorV1::TranscriptMismatch => {
            ProofManagedNoteStarkErrorV1::Transcript
        }
        aggregate::AggregateStarkErrorV1::AllocationFailure => {
            ProofManagedNoteStarkErrorV1::Resource
        }
        aggregate::AggregateStarkErrorV1::RandomnessUnavailable => {
            ProofManagedNoteStarkErrorV1::Randomness
        }
        aggregate::AggregateStarkErrorV1::InternalInvariant => {
            ProofManagedNoteStarkErrorV1::Internal
        }
    }
}

/// Closed protocol data supplied by one compiled private-note profile.
///
/// The generic driver fixes every cryptographic primitive and security
/// dimension. A profile may only choose its exact wire magic/version, bounded
/// trace range, widths, byte ceiling, transcript domains, and compiled
/// descriptor/digest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ProofManagedNoteStarkProtocolV1 {
    /// Exact aggregate proof dimensions and wire limits.
    pub(crate) parameters: aggregate::AggregateStarkParametersV1,
    /// Complete SHA-256 Merkle and transcript domains.
    pub(crate) domains: aggregate::AggregateStarkDomainsV1,
    /// Maximum algebraic degree across shared and profile constraints.
    pub(crate) maximum_constraint_degree: u8,
    /// Digest of the complete compiled profile.
    pub(crate) profile_digest: [u8; 32],
    /// Transcript label binding the human-auditable compiled descriptor.
    pub(crate) profile_binding_label: &'static [u8],
    /// Complete immutable profile descriptor.
    pub(crate) profile_descriptor: &'static [u8],
    /// Relation-specific domain embedded in the ordered layout frame.
    pub(crate) relation_layout_domain: &'static [u8],
}

fn validate_note_fri_soundness_v1(
    parameters: aggregate::AggregateStarkParametersV1,
) -> Result<aggregate::AggregateFriTheorem2BoundV1, ProofManagedNoteStarkErrorV1> {
    let layout = aggregate::AggregateProofLayoutV1::new(
        parameters,
        vec![aggregate::AggregateTraceGroupLayoutV1 {
            native_trace_log2: parameters.maximum_trace_log2,
            segment_instances: 1,
            base_width: parameters.maximum_base_columns_per_instance,
            aux_width: parameters.maximum_aux_columns_per_instance,
        }],
    )
    .map_err(map_aggregate_error_v1)?;
    let fold_count = u8::try_from(
        layout
            .fri_rounds(parameters)
            .map_err(map_aggregate_error_v1)?,
    )
    .map_err(|_| ProofManagedNoteStarkErrorV1::InvalidProfile)?;
    let terminal_degree_bound = u16::try_from(parameters.terminal_degree_bound)
        .map_err(|_| ProofManagedNoteStarkErrorV1::InvalidProfile)?;
    let query_count = u8::try_from(parameters.query_count)
        .map_err(|_| ProofManagedNoteStarkErrorV1::InvalidProfile)?;
    let certificate = aggregate::AggregateFriTheorem2CertificateV1 {
        l_minus_one_numerator: 3,
        l_minus_one_denominator: 2,
        batching_parameter_m: PROOF_MANAGED_NOTE_FRI_BATCHING_PARAMETER_M_V1,
        rho_numerator: PROOF_MANAGED_NOTE_FRI_RATE_NUMERATOR_V1,
        rho_denominator: PROOF_MANAGED_NOTE_FRI_RATE_DENOMINATOR_V1,
        affine_arities: PROOF_MANAGED_NOTE_FRI_AFFINE_ARITIES_V1,
        domain_log2: layout.common_lde_log2(),
        extension_field_lower_bound_bits: PROOF_MANAGED_NOTE_EXTENSION_FIELD_LOWER_BOUND_BITS_V1,
        base_field_two_adicity: 32,
        trace_domains_are_smooth_subgroups: true,
        evaluation_domain_is_smooth_generator_coset: true,
        evaluation_domain_is_disjoint_from_trace_domains: true,
        fold_count,
        terminal_log2: parameters.terminal_log2,
        terminal_degree_bound,
        query_count,
        distinct_queries_without_replacement: true,
        uniform_rejection_sampling: true,
        claimed_query_error_bits: PROOF_MANAGED_NOTE_FRI_QUERY_ERROR_BITS_V1,
    };
    aggregate::validate_affine_batched_fri_theorem2_v1(parameters, &layout, certificate)
        .map_err(map_aggregate_error_v1)
}

impl ProofManagedNoteStarkProtocolV1 {
    /// Enforce the sole first-release security profile and unique domains.
    pub(crate) fn validate(self) -> Result<(), ProofManagedNoteStarkErrorV1> {
        self.parameters.validate().map_err(map_aggregate_error_v1)?;
        self.domains.validate().map_err(map_aggregate_error_v1)?;
        let fri_soundness = validate_note_fri_soundness_v1(self.parameters)?;
        let mask_geometry = transparent_stark_zk_mask_geometry_v1(
            usize::from(
                self.maximum_constraint_degree
                    .checked_sub(1)
                    .ok_or(ProofManagedNoteStarkErrorV1::InvalidProfile)?,
            ),
            4,
            PROOF_MANAGED_NOTE_DEEP_QUERY_COUNT_V1,
            self.parameters.query_count,
        )
        .map_err(map_transparent_error_v1)?;
        let consensus_proof_cap = usize::try_from(TAIRA_PRIVACY_MAX_PROOF_BYTES_PER_ACTION_V1)
            .map_err(|_| ProofManagedNoteStarkErrorV1::InvalidProfile)?;
        let shared_descriptor_digest: [u8; 32] =
            Sha256::digest(PROOF_MANAGED_NOTE_STARK_GEOMETRY_DESCRIPTOR_V1).into();
        let combined_profile_digest =
            proof_managed_note_stark_profile_digest_v1(self.profile_descriptor);
        if self.parameters.security_lanes != PROOF_MANAGED_NOTE_SECURITY_LANES_V1
            || self.parameters.query_count != PROOF_MANAGED_NOTE_QUERY_COUNT_V1
            || self.parameters.blowup_log2 != PROOF_MANAGED_NOTE_BLOWUP_LOG2_V1
            || self.parameters.terminal_log2 != PROOF_MANAGED_NOTE_TERMINAL_LOG2_V1
            || self.parameters.terminal_degree_bound != PROOF_MANAGED_NOTE_TERMINAL_DEGREE_BOUND_V1
            || self.parameters.composition_degree_chunks
                != PROOF_MANAGED_NOTE_COMPOSITION_DEGREE_CHUNKS_V1
            || self.parameters.maximum_trace_log2 > PROOF_MANAGED_NOTE_MAX_NATIVE_TRACE_LOG2_V1
            || self.parameters.maximum_trace_groups != 1
            || self.parameters.maximum_segment_instances != 1
            || self.parameters.maximum_proof_bytes > consensus_proof_cap
            || self.maximum_constraint_degree < NOTE_COPY_CONSTRAINT_DEGREE_V1
            || self.maximum_constraint_degree > PROOF_MANAGED_NOTE_MAX_CONSTRAINT_DEGREE_V1
            || PROOF_MANAGED_NOTE_MASK_DEGREE_V1 < mask_geometry.minimum_mask_degree
            || fri_soundness.query_error_bits != PROOF_MANAGED_NOTE_FRI_QUERY_ERROR_BITS_V1
            || fri_soundness.commitment_error_bits
                < PROOF_MANAGED_NOTE_FRI_COMMITMENT_ERROR_BITS_MIN_V1
            || fri_soundness.query_error_bits < PROOF_MANAGED_NOTE_TARGET_SOUNDNESS_BITS_V1
            || fri_soundness.commitment_error_bits < PROOF_MANAGED_NOTE_TARGET_SOUNDNESS_BITS_V1
            || shared_descriptor_digest != PROOF_MANAGED_NOTE_STARK_GEOMETRY_DIGEST_V1
            || self.profile_digest == [0; 32]
            || self.profile_digest != combined_profile_digest
            || self.profile_binding_label.is_empty()
            || self.profile_descriptor.is_empty()
            || self.relation_layout_domain.is_empty()
        {
            return Err(ProofManagedNoteStarkErrorV1::InvalidProfile);
        }
        let extra_domains = [
            NOTE_SHARED_PROFILE_BINDING_LABEL_V1,
            self.profile_binding_label,
            self.relation_layout_domain,
            NOTE_CONSTRAINT_ALPHA_LABEL_V1,
            NOTE_DEEP_BASE_CURRENT_MIX_LABEL_V1,
            NOTE_DEEP_BASE_NEXT_MIX_LABEL_V1,
            NOTE_DEEP_AUX_CURRENT_MIX_LABEL_V1,
            NOTE_DEEP_AUX_NEXT_MIX_LABEL_V1,
            NOTE_DEEP_COMPOSITION_MIX_LABEL_V1,
            NOTE_GRINDING_LABEL_V1,
            NOTE_COPY_BETA_LABEL_V1,
            NOTE_COPY_GAMMA_LABEL_V1,
        ];
        for (index, domain) in extra_domains.iter().enumerate() {
            if extra_domains[..index].contains(domain) {
                return Err(ProofManagedNoteStarkErrorV1::InvalidProfile);
            }
        }
        let aggregate_domains = [
            self.domains.base_leaf,
            self.domains.base_node,
            self.domains.aux_leaf,
            self.domains.aux_node,
            self.domains.composition_leaf,
            self.domains.composition_node,
            self.domains.fri_leaf,
            self.domains.fri_node,
            self.domains.layout_label,
            self.domains.base_root_label,
            self.domains.aux_root_label,
            self.domains.composition_root_label,
            self.domains.fri_root_label,
            self.domains.fri_beta_label,
            self.domains.query_seed,
        ];
        if extra_domains
            .iter()
            .any(|domain| aggregate_domains.contains(domain))
        {
            return Err(ProofManagedNoteStarkErrorV1::InvalidProfile);
        }
        Ok(())
    }
}

/// Statement-derived relation adapter consumed by the shared proof driver.
///
/// Base columns always begin with the eight byte-copy cells. Auxiliary columns
/// begin with [`NOTE_COPY_AUX_WIDTH_V1`] shared columns, and fixed columns begin
/// with [`NOTE_COPY_FIXED_WIDTH_V1`] shared columns. Profile methods receive
/// those complete, prefix-stable rows so they can reuse shared byte
/// decompositions without duplicating range checks.
pub(crate) trait ProofManagedNoteStarkAdapterV1 {
    /// Profile-specific Fiat-Shamir challenges derived after copy challenges.
    type ProfileChallenges: Clone;

    /// Closed proof protocol.
    fn protocol_v1(&self) -> ProofManagedNoteStarkProtocolV1;
    /// Exact digest of all public statement fields.
    fn public_input_digest_v1(&self) -> Result<[u8; 32], ProofManagedNoteStarkErrorV1>;
    /// Binary logarithm of the sole native trace group.
    fn trace_log2_v1(&self) -> u8;
    /// Exact base-trace width, including the eight copy cells.
    fn base_width_v1(&self) -> usize;
    /// Profile-only auxiliary width after the shared prefix.
    fn profile_aux_width_v1(&self) -> usize;
    /// Profile-only verifier-fixed width after the shared prefix.
    fn profile_fixed_width_v1(&self) -> usize;
    /// Profile-only algebraic residue count after shared copy residues.
    fn profile_constraint_count_v1(&self) -> usize;
    /// Reconstruct the complete verifier-fixed copy policy.
    fn copy_schedule_v1(&self) -> Result<NoteCopyScheduleV1, ProofManagedNoteStarkErrorV1>;
    /// Reconstruct profile-only fixed columns on the native domain.
    fn profile_fixed_columns_v1(&self) -> Result<Vec<Vec<F>>, ProofManagedNoteStarkErrorV1>;
    /// Derive profile challenges after the shared copy challenges.
    fn derive_profile_challenges_v1(
        &self,
        transcript: &mut TransparentTranscriptV1,
        copy_challenges: NoteCopyChallengesV1,
    ) -> Result<Self::ProfileChallenges, ProofManagedNoteStarkErrorV1>;
    /// Build profile-only auxiliary columns on the native domain.
    fn build_profile_aux_columns_v1(
        &self,
        base_columns: &[Vec<F>],
        copy_aux_columns: &[Vec<F>],
        fixed_columns: &[Vec<F>],
        copy_challenges: NoteCopyChallengesV1,
        profile_challenges: &Self::ProfileChallenges,
    ) -> Result<Vec<Vec<F>>, ProofManagedNoteStarkErrorV1>;
    /// Evaluate profile-only polynomial residues at one current/next row pair.
    fn profile_constraint_residues_v1(
        &self,
        current_base: &[F],
        next_base: &[F],
        current_aux: &[F],
        next_aux: &[F],
        fixed: &[F],
        copy_challenges: NoteCopyChallengesV1,
        profile_challenges: &Self::ProfileChallenges,
    ) -> Result<Vec<F>, ProofManagedNoteStarkErrorV1>;
}

/// Fixed policy for one byte-copy cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NoteCopyCellPolicyV1 {
    /// The cell is fixed to zero and does not join a variable cycle.
    Inactive,
    /// The cell is fixed to this exact byte.
    Constant(u8),
    /// The cell belongs to a verifier-fixed variable cycle.
    Variable,
}

/// Verifier-fixed copy policy and permutation for a complete note trace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct NoteCopyScheduleV1 {
    /// Per-row cell policy.
    pub(crate) policies: Vec<[NoteCopyCellPolicyV1; NOTE_COPY_WIDTH_V1]>,
    /// One-based target label for every copy cell.
    pub(crate) sigma: Vec<[u32; NOTE_COPY_WIDTH_V1]>,
}

impl NoteCopyScheduleV1 {
    /// Validate the exact size, label permutation, and policy separation.
    pub(crate) fn validate(&self, trace_size: usize) -> Result<(), ProofManagedNoteStarkErrorV1> {
        if trace_size == 0
            || !trace_size.is_power_of_two()
            || self.policies.len() != trace_size
            || self.sigma.len() != trace_size
        {
            return Err(ProofManagedNoteStarkErrorV1::Copy);
        }
        let labels = trace_size
            .checked_mul(NOTE_COPY_WIDTH_V1)
            .ok_or(ProofManagedNoteStarkErrorV1::Resource)?;
        if labels > u32::MAX as usize {
            return Err(ProofManagedNoteStarkErrorV1::Resource);
        }
        let mut seen = BTreeSet::new();
        for row in 0..trace_size {
            for column in 0..NOTE_COPY_WIDTH_V1 {
                let identity = row
                    .checked_mul(NOTE_COPY_WIDTH_V1)
                    .and_then(|value| value.checked_add(column))
                    .and_then(|value| value.checked_add(1))
                    .ok_or(ProofManagedNoteStarkErrorV1::Resource)?;
                let target = usize::try_from(self.sigma[row][column])
                    .map_err(|_| ProofManagedNoteStarkErrorV1::Copy)?;
                if target == 0 || target > labels || !seen.insert(target) {
                    return Err(ProofManagedNoteStarkErrorV1::Copy);
                }
                let target_zero = target - 1;
                let target_row = target_zero / NOTE_COPY_WIDTH_V1;
                let target_column = target_zero % NOTE_COPY_WIDTH_V1;
                match self.policies[row][column] {
                    NoteCopyCellPolicyV1::Variable => {
                        if !matches!(
                            self.policies[target_row][target_column],
                            NoteCopyCellPolicyV1::Variable
                        ) {
                            return Err(ProofManagedNoteStarkErrorV1::Copy);
                        }
                    }
                    NoteCopyCellPolicyV1::Inactive | NoteCopyCellPolicyV1::Constant(_) => {
                        if target != identity {
                            return Err(ProofManagedNoteStarkErrorV1::Copy);
                        }
                    }
                }
            }
        }
        if seen.len() != labels {
            return Err(ProofManagedNoteStarkErrorV1::Copy);
        }
        Ok(())
    }

    /// Compile the fixed copy preprocessing columns on the native domain.
    pub(crate) fn fixed_columns_v1(
        &self,
        trace_size: usize,
    ) -> Result<Vec<Vec<F>>, ProofManagedNoteStarkErrorV1> {
        self.validate(trace_size)?;
        let mut columns = vec![vec![F::ZERO; trace_size]; NOTE_COPY_FIXED_WIDTH_V1];
        for row in 0..trace_size {
            for column in 0..NOTE_COPY_WIDTH_V1 {
                let identity = row
                    .checked_mul(NOTE_COPY_WIDTH_V1)
                    .and_then(|value| value.checked_add(column))
                    .and_then(|value| value.checked_add(1))
                    .ok_or(ProofManagedNoteStarkErrorV1::Resource)?;
                columns[COPY_FIXED_IDENTITY_OFFSET + column][row] =
                    F(u64::try_from(identity)
                        .map_err(|_| ProofManagedNoteStarkErrorV1::Resource)?);
                columns[COPY_FIXED_SIGMA_OFFSET + column][row] =
                    F(u64::from(self.sigma[row][column]));
                match self.policies[row][column] {
                    NoteCopyCellPolicyV1::Inactive => {
                        columns[COPY_FIXED_INACTIVE_OFFSET + column][row] = F::ONE;
                    }
                    NoteCopyCellPolicyV1::Constant(value) => {
                        columns[COPY_FIXED_CONSTANT_SELECTOR_OFFSET + column][row] = F::ONE;
                        columns[COPY_FIXED_CONSTANT_VALUE_OFFSET + column][row] =
                            F(u64::from(value));
                    }
                    NoteCopyCellPolicyV1::Variable => {}
                }
            }
            columns[COPY_FIXED_FIRST][row] = F(u64::from(row == 0));
            columns[COPY_FIXED_LAST][row] = F(u64::from(row + 1 == trace_size));
            columns[COPY_FIXED_TRANSITION][row] = F(u64::from(row + 1 < trace_size));
        }
        Ok(columns)
    }
}

/// One copy-permutation lane's transcript challenges.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct NoteCopyLaneChallengesV1 {
    /// Cell-label mixing challenge.
    pub(crate) beta: F,
    /// Additive nonzero shift.
    pub(crate) gamma: F,
}

/// Three independent copy-permutation challenge lanes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct NoteCopyChallengesV1 {
    /// Closed three-lane challenge set.
    pub(crate) lanes: [NoteCopyLaneChallengesV1; NOTE_COPY_LANES_V1],
}

/// Derive the shared copy challenges after all base roots are committed.
pub(crate) fn derive_note_copy_challenges_v1(
    transcript: &mut TransparentTranscriptV1,
) -> Result<NoteCopyChallengesV1, ProofManagedNoteStarkErrorV1> {
    let mut lanes = [NoteCopyLaneChallengesV1 {
        beta: F::ZERO,
        gamma: F::ZERO,
    }; NOTE_COPY_LANES_V1];
    for lane in &mut lanes {
        lane.beta = transcript
            .challenge_field(NOTE_COPY_BETA_LABEL_V1)
            .map_err(map_transparent_error_v1)?;
        lane.gamma = transcript
            .challenge_field(NOTE_COPY_GAMMA_LABEL_V1)
            .map_err(map_transparent_error_v1)?;
    }
    if lanes.iter().any(|lane| {
        lane.beta == F::ZERO
            || lane.gamma == F::ZERO
            || lane.beta == lane.gamma
            || F::canonical(lane.beta.0).is_none()
            || F::canonical(lane.gamma.0).is_none()
    }) || lanes
        .iter()
        .enumerate()
        .any(|(index, lane)| lanes[..index].contains(lane))
    {
        return Err(ProofManagedNoteStarkErrorV1::Transcript);
    }
    Ok(NoteCopyChallengesV1 { lanes })
}

fn columns_to_rows_v1(
    columns: &[Vec<F>],
    rows: usize,
) -> Result<Vec<Vec<F>>, ProofManagedNoteStarkErrorV1> {
    if columns.is_empty() || columns.iter().any(|column| column.len() != rows) {
        return Err(ProofManagedNoteStarkErrorV1::InvalidTrace);
    }
    (0..rows)
        .map(|row| {
            columns
                .iter()
                .map(|column| {
                    column
                        .get(row)
                        .copied()
                        .ok_or(ProofManagedNoteStarkErrorV1::InvalidTrace)
                })
                .collect()
        })
        .collect()
}

fn rows_to_columns_v1(
    rows: &[Vec<F>],
    width: usize,
) -> Result<Vec<Vec<F>>, ProofManagedNoteStarkErrorV1> {
    if rows.is_empty() || width == 0 || rows.iter().any(|row| row.len() != width) {
        return Err(ProofManagedNoteStarkErrorV1::InvalidTrace);
    }
    let columns = (0..width)
        .map(|column| rows.iter().map(|row| row[column]).collect())
        .collect();
    Ok(columns)
}

fn copy_factor_v1(value: F, label: F, challenge: NoteCopyLaneChallengesV1) -> F {
    value.add(challenge.beta.mul(label)).add(challenge.gamma)
}

fn write_product_tree_v1(target: &mut [F], offset: usize, factors: [F; NOTE_COPY_WIDTH_V1]) {
    let pairs = [
        factors[0].mul(factors[1]),
        factors[2].mul(factors[3]),
        factors[4].mul(factors[5]),
        factors[6].mul(factors[7]),
    ];
    target[offset..offset + 4].copy_from_slice(&pairs);
    let quads = [pairs[0].mul(pairs[1]), pairs[2].mul(pairs[3])];
    target[offset + 4..offset + 6].copy_from_slice(&quads);
    target[offset + 6] = quads[0].mul(quads[1]);
}

/// Build byte decompositions and all three copy grand-product lanes.
pub(crate) fn build_note_copy_aux_columns_v1(
    base_columns: &[Vec<F>],
    fixed_columns: &[Vec<F>],
    challenges: NoteCopyChallengesV1,
    trace_size: usize,
) -> Result<Vec<Vec<F>>, ProofManagedNoteStarkErrorV1> {
    if base_columns.len() < NOTE_COPY_WIDTH_V1
        || fixed_columns.len() < NOTE_COPY_FIXED_WIDTH_V1
        || base_columns.iter().any(|column| column.len() != trace_size)
        || fixed_columns
            .iter()
            .any(|column| column.len() != trace_size)
    {
        return Err(ProofManagedNoteStarkErrorV1::InvalidTrace);
    }
    let base_rows = columns_to_rows_v1(base_columns, trace_size)?;
    let fixed_rows = columns_to_rows_v1(fixed_columns, trace_size)?;
    let mut rows = vec![vec![F::ZERO; NOTE_COPY_AUX_WIDTH_V1]; trace_size];
    let mut running_numerator = [F::ONE; NOTE_COPY_LANES_V1];
    let mut running_denominator = [F::ONE; NOTE_COPY_LANES_V1];
    for row_index in 0..trace_size {
        let base = &base_rows[row_index];
        let fixed = &fixed_rows[row_index];
        let row = &mut rows[row_index];
        for cell in 0..NOTE_COPY_WIDTH_V1 {
            let value =
                u8::try_from(base[cell].0).map_err(|_| ProofManagedNoteStarkErrorV1::Copy)?;
            for bit in 0..8 {
                row[COPY_AUX_BITS_OFFSET + cell * 8 + bit] = F(u64::from((value >> bit) & 1));
            }
        }
        for (lane, challenge) in challenges.lanes.iter().copied().enumerate() {
            let lane_offset =
                COPY_AUX_PRODUCTS_OFFSET + lane * NOTE_COPY_PRODUCT_COLUMNS_PER_LANE_V1;
            row[lane_offset + COPY_NUMERATOR_BEFORE] = running_numerator[lane];
            row[lane_offset + COPY_DENOMINATOR_BEFORE] = running_denominator[lane];
            let numerator = core::array::from_fn(|cell| {
                copy_factor_v1(
                    base[cell],
                    fixed[COPY_FIXED_IDENTITY_OFFSET + cell],
                    challenge,
                )
            });
            let denominator = core::array::from_fn(|cell| {
                copy_factor_v1(base[cell], fixed[COPY_FIXED_SIGMA_OFFSET + cell], challenge)
            });
            write_product_tree_v1(row, lane_offset + COPY_NUMERATOR_PAIRS, numerator);
            write_product_tree_v1(row, lane_offset + COPY_DENOMINATOR_PAIRS, denominator);
            running_numerator[lane] =
                running_numerator[lane].mul(row[lane_offset + COPY_NUMERATOR_TOTAL]);
            running_denominator[lane] =
                running_denominator[lane].mul(row[lane_offset + COPY_DENOMINATOR_TOTAL]);
            row[lane_offset + COPY_NUMERATOR_AFTER] = running_numerator[lane];
            row[lane_offset + COPY_DENOMINATOR_AFTER] = running_denominator[lane];
        }
    }
    if running_numerator != running_denominator {
        return Err(ProofManagedNoteStarkErrorV1::Copy);
    }
    rows_to_columns_v1(&rows, NOTE_COPY_AUX_WIDTH_V1)
}

fn push_boolean_residue_v1(residues: &mut Vec<F>, value: F) {
    residues.push(value.mul(value.sub(F::ONE)));
}

/// Evaluate all shared byte-range, fixed-policy, and copy-product residues.
pub(crate) fn note_copy_constraint_residues_v1(
    current_base: &[F],
    current_aux: &[F],
    next_aux: &[F],
    fixed: &[F],
    challenges: NoteCopyChallengesV1,
) -> Result<Vec<F>, ProofManagedNoteStarkErrorV1> {
    if current_base.len() < NOTE_COPY_WIDTH_V1
        || current_aux.len() < NOTE_COPY_AUX_WIDTH_V1
        || next_aux.len() < NOTE_COPY_AUX_WIDTH_V1
        || fixed.len() < NOTE_COPY_FIXED_WIDTH_V1
    {
        return Err(ProofManagedNoteStarkErrorV1::InvalidTrace);
    }
    let mut residues = Vec::with_capacity(NOTE_COPY_CONSTRAINT_COUNT_V1);
    for cell in 0..NOTE_COPY_WIDTH_V1 {
        let bits =
            &current_aux[COPY_AUX_BITS_OFFSET + cell * 8..COPY_AUX_BITS_OFFSET + (cell + 1) * 8];
        for bit in bits {
            push_boolean_residue_v1(&mut residues, *bit);
        }
        let packed = bits
            .iter()
            .copied()
            .enumerate()
            .fold(F::ZERO, |sum, (bit, value)| {
                sum.add(value.mul(F(1_u64 << bit)))
            });
        residues.push(current_base[cell].sub(packed));
        residues.push(fixed[COPY_FIXED_INACTIVE_OFFSET + cell].mul(current_base[cell]));
        residues.push(
            fixed[COPY_FIXED_CONSTANT_SELECTOR_OFFSET + cell]
                .mul(current_base[cell].sub(fixed[COPY_FIXED_CONSTANT_VALUE_OFFSET + cell])),
        );
    }
    for (lane, challenge) in challenges.lanes.iter().copied().enumerate() {
        let offset = COPY_AUX_PRODUCTS_OFFSET + lane * NOTE_COPY_PRODUCT_COLUMNS_PER_LANE_V1;
        let numerator: [F; NOTE_COPY_WIDTH_V1] = core::array::from_fn(|cell| {
            copy_factor_v1(
                current_base[cell],
                fixed[COPY_FIXED_IDENTITY_OFFSET + cell],
                challenge,
            )
        });
        let denominator: [F; NOTE_COPY_WIDTH_V1] = core::array::from_fn(|cell| {
            copy_factor_v1(
                current_base[cell],
                fixed[COPY_FIXED_SIGMA_OFFSET + cell],
                challenge,
            )
        });
        for (pair, factors) in numerator.chunks_exact(2).enumerate() {
            residues.push(
                current_aux[offset + COPY_NUMERATOR_PAIRS + pair].sub(factors[0].mul(factors[1])),
            );
        }
        for quad in 0..2 {
            residues.push(
                current_aux[offset + COPY_NUMERATOR_QUADS + quad].sub(
                    current_aux[offset + COPY_NUMERATOR_PAIRS + quad * 2]
                        .mul(current_aux[offset + COPY_NUMERATOR_PAIRS + quad * 2 + 1]),
                ),
            );
        }
        residues.push(
            current_aux[offset + COPY_NUMERATOR_TOTAL].sub(
                current_aux[offset + COPY_NUMERATOR_QUADS]
                    .mul(current_aux[offset + COPY_NUMERATOR_QUADS + 1]),
            ),
        );
        for (pair, factors) in denominator.chunks_exact(2).enumerate() {
            residues.push(
                current_aux[offset + COPY_DENOMINATOR_PAIRS + pair].sub(factors[0].mul(factors[1])),
            );
        }
        for quad in 0..2 {
            residues.push(
                current_aux[offset + COPY_DENOMINATOR_QUADS + quad].sub(
                    current_aux[offset + COPY_DENOMINATOR_PAIRS + quad * 2]
                        .mul(current_aux[offset + COPY_DENOMINATOR_PAIRS + quad * 2 + 1]),
                ),
            );
        }
        residues.push(
            current_aux[offset + COPY_DENOMINATOR_TOTAL].sub(
                current_aux[offset + COPY_DENOMINATOR_QUADS]
                    .mul(current_aux[offset + COPY_DENOMINATOR_QUADS + 1]),
            ),
        );
        residues.push(
            fixed[COPY_FIXED_FIRST].mul(current_aux[offset + COPY_NUMERATOR_BEFORE].sub(F::ONE)),
        );
        residues.push(
            fixed[COPY_FIXED_FIRST].mul(current_aux[offset + COPY_DENOMINATOR_BEFORE].sub(F::ONE)),
        );
        residues.push(
            fixed[COPY_FIXED_TRANSITION].mul(
                next_aux[offset + COPY_NUMERATOR_BEFORE]
                    .sub(current_aux[offset + COPY_NUMERATOR_AFTER]),
            ),
        );
        residues.push(
            fixed[COPY_FIXED_TRANSITION].mul(
                next_aux[offset + COPY_DENOMINATOR_BEFORE]
                    .sub(current_aux[offset + COPY_DENOMINATOR_AFTER]),
            ),
        );
        residues.push(
            fixed[COPY_FIXED_LAST].mul(
                current_aux[offset + COPY_NUMERATOR_AFTER]
                    .sub(current_aux[offset + COPY_DENOMINATOR_AFTER]),
            ),
        );
        residues.push(
            current_aux[offset + COPY_NUMERATOR_AFTER].sub(
                current_aux[offset + COPY_NUMERATOR_BEFORE]
                    .mul(current_aux[offset + COPY_NUMERATOR_TOTAL]),
            ),
        );
        residues.push(
            current_aux[offset + COPY_DENOMINATOR_AFTER].sub(
                current_aux[offset + COPY_DENOMINATOR_BEFORE]
                    .mul(current_aux[offset + COPY_DENOMINATOR_TOTAL]),
            ),
        );
    }
    if residues.len() != NOTE_COPY_CONSTRAINT_COUNT_V1 {
        return Err(ProofManagedNoteStarkErrorV1::Internal);
    }
    Ok(residues)
}

#[derive(Clone)]
struct PreparedNoteProfileV1 {
    protocol: ProofManagedNoteStarkProtocolV1,
    trace_log2: u8,
    trace_size: usize,
    base_width: usize,
    aux_width: usize,
    fixed_width: usize,
    constraint_count: usize,
    layout: aggregate::AggregateProofLayoutV1,
    fixed_columns: Vec<Vec<F>>,
}

fn canonical_columns_v1(
    columns: &[Vec<F>],
    width: usize,
    rows: usize,
) -> Result<(), ProofManagedNoteStarkErrorV1> {
    if columns.len() != width
        || columns.iter().any(|column| {
            column.len() != rows || column.iter().any(|value| F::canonical(value.0).is_none())
        })
    {
        return Err(ProofManagedNoteStarkErrorV1::InvalidTrace);
    }
    Ok(())
}

fn checked_trace_size_v1(trace_log2: u8) -> Result<usize, ProofManagedNoteStarkErrorV1> {
    1_usize
        .checked_shl(u32::from(trace_log2))
        .ok_or(ProofManagedNoteStarkErrorV1::InvalidProfile)
}

fn maximum_masked_trace_degree_v1(
    trace_size: usize,
) -> Result<usize, ProofManagedNoteStarkErrorV1> {
    trace_size
        .checked_add(PROOF_MANAGED_NOTE_MASK_DEGREE_V1)
        .ok_or(ProofManagedNoteStarkErrorV1::InvalidProfile)
}

fn maximum_quotient_degree_v1(
    trace_size: usize,
    constraint_degree: u8,
) -> Result<usize, ProofManagedNoteStarkErrorV1> {
    usize::from(constraint_degree)
        .checked_mul(maximum_masked_trace_degree_v1(trace_size)?)
        .and_then(|degree| degree.checked_sub(trace_size))
        .ok_or(ProofManagedNoteStarkErrorV1::InvalidProfile)
}

fn maximum_fri_input_degree_v1(
    layout: &aggregate::AggregateProofLayoutV1,
    parameters: aggregate::AggregateStarkParametersV1,
) -> Result<usize, ProofManagedNoteStarkErrorV1> {
    let fri_rounds = layout
        .fri_rounds(parameters)
        .map_err(map_aggregate_error_v1)?;
    let shift =
        u32::try_from(fri_rounds).map_err(|_| ProofManagedNoteStarkErrorV1::InvalidProfile)?;
    let fold_factor = 1_usize
        .checked_shl(shift)
        .ok_or(ProofManagedNoteStarkErrorV1::InvalidProfile)?;
    parameters
        .terminal_degree_bound
        .checked_add(1)
        .and_then(|terminal_coefficients| terminal_coefficients.checked_mul(fold_factor))
        .and_then(|coefficient_capacity| coefficient_capacity.checked_sub(1))
        .ok_or(ProofManagedNoteStarkErrorV1::InvalidProfile)
}

fn prepare_note_profile_v1<A: ProofManagedNoteStarkAdapterV1>(
    adapter: &A,
) -> Result<PreparedNoteProfileV1, ProofManagedNoteStarkErrorV1> {
    let protocol = adapter.protocol_v1();
    protocol.validate()?;
    let trace_log2 = adapter.trace_log2_v1();
    let trace_size = checked_trace_size_v1(trace_log2)?;
    let base_width = adapter.base_width_v1();
    let aux_width = NOTE_COPY_AUX_WIDTH_V1
        .checked_add(adapter.profile_aux_width_v1())
        .ok_or(ProofManagedNoteStarkErrorV1::Resource)?;
    let fixed_width = NOTE_COPY_FIXED_WIDTH_V1
        .checked_add(adapter.profile_fixed_width_v1())
        .ok_or(ProofManagedNoteStarkErrorV1::Resource)?;
    let constraint_count = NOTE_COPY_CONSTRAINT_COUNT_V1
        .checked_add(adapter.profile_constraint_count_v1())
        .ok_or(ProofManagedNoteStarkErrorV1::Resource)?;
    if base_width < NOTE_COPY_WIDTH_V1
        || adapter.profile_constraint_count_v1() == 0
        || fixed_width > usize::from(u16::MAX)
        || constraint_count > usize::from(u16::MAX)
    {
        return Err(ProofManagedNoteStarkErrorV1::InvalidProfile);
    }
    let schedule = adapter.copy_schedule_v1()?;
    let mut fixed_columns = schedule.fixed_columns_v1(trace_size)?;
    let profile_fixed = adapter.profile_fixed_columns_v1()?;
    canonical_columns_v1(&profile_fixed, adapter.profile_fixed_width_v1(), trace_size)?;
    fixed_columns.extend(profile_fixed);
    canonical_columns_v1(&fixed_columns, fixed_width, trace_size)?;
    let layout = aggregate::AggregateProofLayoutV1::new(
        protocol.parameters,
        vec![aggregate::AggregateTraceGroupLayoutV1 {
            native_trace_log2: trace_log2,
            segment_instances: 1,
            base_width,
            aux_width,
        }],
    )
    .map_err(map_aggregate_error_v1)?;
    if layout.common_lde_log2()
        != trace_log2
            .checked_add(PROOF_MANAGED_NOTE_BLOWUP_LOG2_V1)
            .ok_or(ProofManagedNoteStarkErrorV1::InvalidProfile)?
    {
        return Err(ProofManagedNoteStarkErrorV1::InvalidProfile);
    }
    let maximum_trace_degree = maximum_masked_trace_degree_v1(trace_size)?;
    let maximum_quotient_degree =
        maximum_quotient_degree_v1(trace_size, protocol.maximum_constraint_degree)?;
    let maximum_fri_input_degree = maximum_fri_input_degree_v1(&layout, protocol.parameters)?;
    let maximum_composition_degree = layout
        .maximum_composition_degree(protocol.parameters)
        .map_err(map_aggregate_error_v1)?;
    let maximum_encoded_proof_bytes =
        aggregate::maximum_encoded_proof_with_deep_bytes_v1(protocol.parameters, &layout)
            .map_err(map_aggregate_error_v1)?;
    if maximum_trace_degree > maximum_fri_input_degree
        || maximum_quotient_degree > maximum_composition_degree
        || maximum_encoded_proof_bytes > protocol.parameters.maximum_proof_bytes
    {
        return Err(ProofManagedNoteStarkErrorV1::InvalidProfile);
    }
    Ok(PreparedNoteProfileV1 {
        protocol,
        trace_log2,
        trace_size,
        base_width,
        aux_width,
        fixed_width,
        constraint_count,
        layout,
        fixed_columns,
    })
}

fn row_at_columns_v1(
    columns: &[Vec<F>],
    row: usize,
) -> Result<Vec<F>, ProofManagedNoteStarkErrorV1> {
    columns
        .iter()
        .map(|column| {
            column
                .get(row)
                .copied()
                .ok_or(ProofManagedNoteStarkErrorV1::InvalidTrace)
        })
        .collect()
}

fn fixed_lde_columns_v1(
    columns: &[Vec<F>],
    trace_log2: u8,
    lde_log2: u8,
) -> Result<Vec<Vec<F>>, ProofManagedNoteStarkErrorV1> {
    let trace_size = checked_trace_size_v1(trace_log2)?;
    let lde_size = checked_trace_size_v1(lde_log2)?;
    if columns.is_empty()
        || lde_size <= trace_size
        || columns.iter().any(|column| column.len() != trace_size)
    {
        return Err(ProofManagedNoteStarkErrorV1::InvalidProfile);
    }
    let trace_root = goldilocks_primitive_root_v1(trace_log2).map_err(map_transparent_error_v1)?;
    let lde_root = goldilocks_primitive_root_v1(lde_log2).map_err(map_transparent_error_v1)?;
    let shift = F(GOLDILOCKS_GENERATOR_V1);
    columns
        .iter()
        .map(|column| {
            let mut coefficients = column.clone();
            goldilocks_ifft_v1(&mut coefficients, trace_root).map_err(map_transparent_error_v1)?;
            coefficients.resize(lde_size, F::ZERO);
            goldilocks_evaluate_coset_v1(&coefficients, lde_size, lde_root, shift)
                .map_err(map_transparent_error_v1)
        })
        .collect()
}

fn masked_lde_columns_v1<R: TryRngCore>(
    columns: &[Vec<F>],
    trace_log2: u8,
    lde_log2: u8,
    rng: &mut R,
) -> Result<(Vec<Vec<F>>, Vec<ReplayableTraceMaskV1>), ProofManagedNoteStarkErrorV1> {
    if columns.is_empty() {
        return Err(ProofManagedNoteStarkErrorV1::InvalidTrace);
    }
    let mut lde_columns = Vec::new();
    let mut masks = Vec::new();
    lde_columns
        .try_reserve_exact(columns.len())
        .map_err(|_| ProofManagedNoteStarkErrorV1::Resource)?;
    masks
        .try_reserve_exact(columns.len())
        .map_err(|_| ProofManagedNoteStarkErrorV1::Resource)?;
    for column in columns {
        let mask = sample_trace_mask_v1(PROOF_MANAGED_NOTE_MASK_DEGREE_V1, rng)
            .map_err(map_transparent_error_v1)?;
        lde_columns.push(
            masked_trace_lde_column_with_mask_v1(column, trace_log2, lde_log2, mask.coefficients())
                .map_err(map_transparent_error_v1)?,
        );
        masks.push(mask);
    }
    Ok((lde_columns, masks))
}

fn evaluate_base_coefficients_at_fp4_v1(coefficients: &[F], point: E) -> E {
    coefficients
        .iter()
        .rev()
        .copied()
        .fold(E::ZERO, |value, coefficient| {
            value.mul(point).add(E::from_base(coefficient))
        })
}

fn evaluate_masked_native_columns_at_deep_v1(
    columns: &[Vec<F>],
    masks: &[ReplayableTraceMaskV1],
    trace_log2: u8,
    point: E,
) -> Result<(Vec<E>, Vec<E>), ProofManagedNoteStarkErrorV1> {
    let trace_size = checked_trace_size_v1(trace_log2)?;
    if columns.is_empty()
        || columns.len() != masks.len()
        || columns.iter().any(|column| column.len() != trace_size)
        || masks
            .iter()
            .any(|mask| mask.coefficients().len() != PROOF_MANAGED_NOTE_MASK_DEGREE_V1 + 1)
    {
        return Err(ProofManagedNoteStarkErrorV1::InvalidTrace);
    }
    let native_root = goldilocks_primitive_root_v1(trace_log2).map_err(map_transparent_error_v1)?;
    let next_point = point.mul_base(native_root);
    let mut current = Vec::new();
    let mut next = Vec::new();
    current
        .try_reserve_exact(columns.len())
        .map_err(|_| ProofManagedNoteStarkErrorV1::Resource)?;
    next.try_reserve_exact(columns.len())
        .map_err(|_| ProofManagedNoteStarkErrorV1::Resource)?;
    for (column, mask) in columns.iter().zip(masks) {
        let mut trace_coefficients = column.clone();
        if let Err(error) = goldilocks_ifft_v1(&mut trace_coefficients, native_root) {
            trace_coefficients.fill(F::ZERO);
            return Err(map_transparent_error_v1(error));
        }
        for (target, evaluation_point) in [(&mut current, point), (&mut next, next_point)] {
            let trace = evaluate_base_coefficients_at_fp4_v1(&trace_coefficients, evaluation_point);
            let randomizer =
                evaluate_base_coefficients_at_fp4_v1(mask.coefficients(), evaluation_point);
            target.push(
                trace.add(
                    evaluation_point
                        .pow(trace_size as u128)
                        .sub(E::ONE)
                        .mul(randomizer),
                ),
            );
        }
        trace_coefficients.fill(F::ZERO);
    }
    Ok((current, next))
}

fn new_note_transcript_v1(
    prepared: &PreparedNoteProfileV1,
    public_digest: &[u8; 32],
) -> Result<TransparentTranscriptV1, ProofManagedNoteStarkErrorV1> {
    let mut transcript = TransparentTranscriptV1::new(
        PROOF_MANAGED_NOTE_STARK_SUITE_V1,
        &prepared.protocol.profile_digest,
        public_digest,
    )
    .map_err(map_transparent_error_v1)?;
    let maximum_constraint_degree = [prepared.protocol.maximum_constraint_degree];
    transcript
        .absorb(
            NOTE_SHARED_PROFILE_BINDING_LABEL_V1,
            &[
                PROOF_MANAGED_NOTE_STARK_GEOMETRY_DESCRIPTOR_V1,
                &PROOF_MANAGED_NOTE_STARK_GEOMETRY_DIGEST_V1,
            ],
        )
        .map_err(map_transparent_error_v1)?;
    transcript
        .absorb(
            prepared.protocol.profile_binding_label,
            &[
                prepared.protocol.profile_descriptor,
                &maximum_constraint_degree,
            ],
        )
        .map_err(map_transparent_error_v1)?;
    aggregate::absorb_layout_v1(
        &mut transcript,
        prepared.protocol.parameters,
        prepared.protocol.domains,
        prepared.protocol.relation_layout_domain,
        &prepared.layout,
    )
    .map_err(map_aggregate_error_v1)?;
    Ok(transcript)
}

fn challenge_extension_vector_v1(
    transcript: &mut TransparentTranscriptV1,
    label: &[u8],
    count: usize,
) -> Result<Vec<E>, ProofManagedNoteStarkErrorV1> {
    (0..count)
        .map(|_| {
            transcript
                .challenge_fp4(label)
                .map_err(map_transparent_error_v1)
        })
        .collect()
}

fn derive_constraint_alphas_v1(
    transcript: &mut TransparentTranscriptV1,
    constraint_count: usize,
) -> Result<Vec<Vec<E>>, ProofManagedNoteStarkErrorV1> {
    (0..PROOF_MANAGED_NOTE_SECURITY_LANES_V1)
        .map(|_| {
            challenge_extension_vector_v1(
                transcript,
                NOTE_CONSTRAINT_ALPHA_LABEL_V1,
                constraint_count,
            )
        })
        .collect()
}

fn derive_deep_mixes_v1(
    transcript: &mut TransparentTranscriptV1,
    base_width: usize,
    aux_width: usize,
    composition_degree_chunks: usize,
    parameters: aggregate::AggregateStarkParametersV1,
    layout: &aggregate::AggregateProofLayoutV1,
) -> Result<Vec<aggregate::AggregateDeepLaneMixV1>, ProofManagedNoteStarkErrorV1> {
    let mixes = (0..PROOF_MANAGED_NOTE_SECURITY_LANES_V1)
        .map(|_| {
            Ok(aggregate::AggregateDeepLaneMixV1 {
                trace_groups: vec![aggregate::AggregateDeepTraceGroupMixV1 {
                    base_current: challenge_extension_vector_v1(
                        transcript,
                        NOTE_DEEP_BASE_CURRENT_MIX_LABEL_V1,
                        base_width,
                    )?,
                    base_next: challenge_extension_vector_v1(
                        transcript,
                        NOTE_DEEP_BASE_NEXT_MIX_LABEL_V1,
                        base_width,
                    )?,
                    aux_current: challenge_extension_vector_v1(
                        transcript,
                        NOTE_DEEP_AUX_CURRENT_MIX_LABEL_V1,
                        aux_width,
                    )?,
                    aux_next: challenge_extension_vector_v1(
                        transcript,
                        NOTE_DEEP_AUX_NEXT_MIX_LABEL_V1,
                        aux_width,
                    )?,
                }],
                composition: challenge_extension_vector_v1(
                    transcript,
                    NOTE_DEEP_COMPOSITION_MIX_LABEL_V1,
                    composition_degree_chunks,
                )?,
            })
        })
        .collect::<Result<Vec<_>, ProofManagedNoteStarkErrorV1>>()?;
    aggregate::validate_deep_lane_mixes_v1(&mixes, parameters, layout)
        .map_err(map_aggregate_error_v1)?;
    Ok(mixes)
}

fn all_constraint_residues_v1<A: ProofManagedNoteStarkAdapterV1>(
    adapter: &A,
    prepared: &PreparedNoteProfileV1,
    current_base: &[F],
    next_base: &[F],
    current_aux: &[F],
    next_aux: &[F],
    fixed: &[F],
    copy_challenges: NoteCopyChallengesV1,
    profile_challenges: &A::ProfileChallenges,
) -> Result<Vec<F>, ProofManagedNoteStarkErrorV1> {
    if current_base.len() != prepared.base_width
        || next_base.len() != prepared.base_width
        || current_aux.len() != prepared.aux_width
        || next_aux.len() != prepared.aux_width
        || fixed.len() != prepared.fixed_width
    {
        return Err(ProofManagedNoteStarkErrorV1::InvalidTrace);
    }
    let mut residues = note_copy_constraint_residues_v1(
        current_base,
        current_aux,
        next_aux,
        fixed,
        copy_challenges,
    )?;
    let profile = adapter.profile_constraint_residues_v1(
        current_base,
        next_base,
        current_aux,
        next_aux,
        fixed,
        copy_challenges,
        profile_challenges,
    )?;
    if profile.len()
        != prepared
            .constraint_count
            .checked_sub(NOTE_COPY_CONSTRAINT_COUNT_V1)
            .ok_or(ProofManagedNoteStarkErrorV1::Internal)?
    {
        return Err(ProofManagedNoteStarkErrorV1::InvalidProfile);
    }
    residues.extend(profile);
    if residues.len() != prepared.constraint_count {
        return Err(ProofManagedNoteStarkErrorV1::Internal);
    }
    Ok(residues)
}

fn validate_native_constraints_v1<A: ProofManagedNoteStarkAdapterV1>(
    adapter: &A,
    prepared: &PreparedNoteProfileV1,
    base_columns: &[Vec<F>],
    aux_columns: &[Vec<F>],
    copy_challenges: NoteCopyChallengesV1,
    profile_challenges: &A::ProfileChallenges,
) -> Result<(), ProofManagedNoteStarkErrorV1> {
    for row in 0..prepared.trace_size {
        let next = (row + 1) % prepared.trace_size;
        let residues = all_constraint_residues_v1(
            adapter,
            prepared,
            &row_at_columns_v1(base_columns, row)?,
            &row_at_columns_v1(base_columns, next)?,
            &row_at_columns_v1(aux_columns, row)?,
            &row_at_columns_v1(aux_columns, next)?,
            &row_at_columns_v1(&prepared.fixed_columns, row)?,
            copy_challenges,
            profile_challenges,
        )?;
        if residues.iter().any(|residue| *residue != F::ZERO) {
            return Err(ProofManagedNoteStarkErrorV1::Constraint);
        }
    }
    Ok(())
}

fn composition_lanes_v1<A: ProofManagedNoteStarkAdapterV1>(
    adapter: &A,
    prepared: &PreparedNoteProfileV1,
    base_lde: &[Vec<F>],
    aux_lde: &[Vec<F>],
    fixed_lde: &[Vec<F>],
    copy_challenges: NoteCopyChallengesV1,
    profile_challenges: &A::ProfileChallenges,
    alphas: &[Vec<E>],
) -> Result<Vec<Vec<Vec<E>>>, ProofManagedNoteStarkErrorV1> {
    if alphas.len() != PROOF_MANAGED_NOTE_SECURITY_LANES_V1
        || alphas
            .iter()
            .any(|lane| lane.len() != prepared.constraint_count)
    {
        return Err(ProofManagedNoteStarkErrorV1::InvalidProfile);
    }
    let lde_size = prepared.layout.common_lde_size();
    canonical_columns_v1(base_lde, prepared.base_width, lde_size)?;
    canonical_columns_v1(aux_lde, prepared.aux_width, lde_size)?;
    canonical_columns_v1(fixed_lde, prepared.fixed_width, lde_size)?;
    let lde_root = goldilocks_primitive_root_v1(prepared.layout.common_lde_log2())
        .map_err(map_transparent_error_v1)?;
    let next_stride = prepared
        .layout
        .trace_groups()
        .first()
        .ok_or(ProofManagedNoteStarkErrorV1::Internal)?
        .next_stride(prepared.layout.common_lde_log2())
        .map_err(map_aggregate_error_v1)?;
    let mut lanes = (0..PROOF_MANAGED_NOTE_SECURITY_LANES_V1)
        .map(|_| Vec::with_capacity(lde_size))
        .collect::<Vec<_>>();
    let mut x = F(GOLDILOCKS_GENERATOR_V1);
    for index in 0..lde_size {
        let next = (index + next_stride) % lde_size;
        let residues = all_constraint_residues_v1(
            adapter,
            prepared,
            &row_at_columns_v1(base_lde, index)?,
            &row_at_columns_v1(base_lde, next)?,
            &row_at_columns_v1(aux_lde, index)?,
            &row_at_columns_v1(aux_lde, next)?,
            &row_at_columns_v1(fixed_lde, index)?,
            copy_challenges,
            profile_challenges,
        )?;
        let inverse_vanishing = x
            .pow(prepared.trace_size as u128)
            .sub(F::ONE)
            .inv()
            .ok_or(ProofManagedNoteStarkErrorV1::Internal)?;
        for lane in 0..PROOF_MANAGED_NOTE_SECURITY_LANES_V1 {
            let numerator = residues
                .iter()
                .zip(&alphas[lane])
                .fold(E::ZERO, |sum, (residue, alpha)| {
                    sum.add(alpha.mul_base(*residue))
                });
            lanes[lane].push(numerator.mul_base(inverse_vanishing));
        }
        x = x.mul(lde_root);
    }
    lanes
        .iter()
        .map(|lane| {
            aggregate::split_composition_evaluations_v1(
                lane,
                prepared.protocol.parameters,
                &prepared.layout,
            )
            .map_err(map_aggregate_error_v1)
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn mixed_deep_fri_base_v1(
    base_lde: &[Vec<F>],
    aux_lde: &[Vec<F>],
    composition: &[Vec<E>],
    deep: &aggregate::AggregateDeepProofV1,
    deep_point: E,
    mix: &aggregate::AggregateDeepLaneMixV1,
    lane: usize,
    parameters: aggregate::AggregateStarkParametersV1,
    layout: &aggregate::AggregateProofLayoutV1,
) -> Result<Vec<E>, ProofManagedNoteStarkErrorV1> {
    aggregate::validate_deep_proof_shape_v1(deep, parameters, layout)
        .map_err(map_aggregate_error_v1)?;
    let deep_trace = aggregate::canonical_deep_trace_groups_v1(deep, parameters, layout)
        .map_err(map_aggregate_error_v1)?
        .into_iter()
        .next()
        .ok_or(ProofManagedNoteStarkErrorV1::Internal)?;
    let deep_composition = aggregate::canonical_fp4_fields_v1(
        deep.composition_values
            .get(lane)
            .ok_or(ProofManagedNoteStarkErrorV1::Internal)?,
        parameters.composition_degree_chunks,
    )
    .map_err(map_aggregate_error_v1)?;
    let trace_mix = mix
        .trace_groups
        .first()
        .filter(|_| mix.trace_groups.len() == 1)
        .ok_or(ProofManagedNoteStarkErrorV1::InvalidProfile)?;
    let rows = composition
        .first()
        .map(Vec::len)
        .ok_or(ProofManagedNoteStarkErrorV1::Internal)?;
    if base_lde.len() != trace_mix.base_current.len()
        || base_lde.len() != trace_mix.base_next.len()
        || aux_lde.len() != trace_mix.aux_current.len()
        || aux_lde.len() != trace_mix.aux_next.len()
        || composition.len() != mix.composition.len()
        || deep_trace.base_current.len() != base_lde.len()
        || deep_trace.base_next.len() != base_lde.len()
        || deep_trace.aux_current.len() != aux_lde.len()
        || deep_trace.aux_next.len() != aux_lde.len()
        || deep_composition.len() != composition.len()
        || rows != layout.common_lde_size()
        || composition.iter().any(|chunk| chunk.len() != rows)
        || base_lde
            .iter()
            .chain(aux_lde)
            .any(|column| column.len() != rows)
    {
        return Err(ProofManagedNoteStarkErrorV1::Internal);
    }
    let native_log2 = layout
        .trace_groups()
        .first()
        .filter(|_| layout.trace_groups().len() == 1)
        .ok_or(ProofManagedNoteStarkErrorV1::InvalidProfile)?
        .native_trace_log2;
    let native_root =
        goldilocks_primitive_root_v1(native_log2).map_err(map_transparent_error_v1)?;
    let deep_next_point = deep_point.mul_base(native_root);
    let lde_root =
        goldilocks_primitive_root_v1(layout.common_lde_log2()).map_err(map_transparent_error_v1)?;
    let mut result = Vec::new();
    result
        .try_reserve_exact(rows)
        .map_err(|_| ProofManagedNoteStarkErrorV1::Resource)?;
    for start in (0..rows).step_by(aggregate::DEFAULT_ENCRYPTED_TRACE_SCRATCH_CHUNK_ROWS_V1) {
        let end = start
            .checked_add(aggregate::DEFAULT_ENCRYPTED_TRACE_SCRATCH_CHUNK_ROWS_V1)
            .ok_or(ProofManagedNoteStarkErrorV1::Resource)?
            .min(rows);
        let denominator_count = end
            .checked_sub(start)
            .and_then(|length| length.checked_mul(2))
            .ok_or(ProofManagedNoteStarkErrorV1::Resource)?;
        let mut inverse_denominators = Vec::new();
        inverse_denominators
            .try_reserve_exact(denominator_count)
            .map_err(|_| ProofManagedNoteStarkErrorV1::Resource)?;
        let exponent = u128::try_from(start).map_err(|_| ProofManagedNoteStarkErrorV1::Resource)?;
        let mut x = F(GOLDILOCKS_GENERATOR_V1).mul(lde_root.pow(exponent));
        for _ in start..end {
            let query_point = E::from_base(x);
            inverse_denominators.push(query_point.sub(deep_point));
            inverse_denominators.push(query_point.sub(deep_next_point));
            x = x.mul(lde_root);
        }
        aggregate::batch_invert_fp4_nonzero_v1(&mut inverse_denominators)
            .map_err(map_aggregate_error_v1)?;
        for index in start..end {
            let local_index = index - start;
            let current_inverse = inverse_denominators[2 * local_index];
            let next_inverse = inverse_denominators[2 * local_index + 1];
            let mut quotient = E::ZERO;
            for (column_index, column) in base_lde.iter().enumerate() {
                let value = E::from_base(column[index]);
                quotient = quotient.add(
                    value
                        .sub(deep_trace.base_current[column_index])
                        .mul(current_inverse)
                        .mul(trace_mix.base_current[column_index]),
                );
                quotient = quotient.add(
                    value
                        .sub(deep_trace.base_next[column_index])
                        .mul(next_inverse)
                        .mul(trace_mix.base_next[column_index]),
                );
            }
            for (column_index, column) in aux_lde.iter().enumerate() {
                let value = E::from_base(column[index]);
                quotient = quotient.add(
                    value
                        .sub(deep_trace.aux_current[column_index])
                        .mul(current_inverse)
                        .mul(trace_mix.aux_current[column_index]),
                );
                quotient = quotient.add(
                    value
                        .sub(deep_trace.aux_next[column_index])
                        .mul(next_inverse)
                        .mul(trace_mix.aux_next[column_index]),
                );
            }
            for (chunk_index, (chunk, coefficient)) in
                composition.iter().zip(&mix.composition).enumerate()
            {
                quotient = quotient.add(
                    chunk[index]
                        .sub(deep_composition[chunk_index])
                        .mul(current_inverse)
                        .mul(*coefficient),
                );
            }
            result.push(quotient);
        }
    }
    if result.len() != rows {
        return Err(ProofManagedNoteStarkErrorV1::Internal);
    }
    Ok(result)
}

fn absorb_grinding_nonce_v1(
    transcript: &mut TransparentTranscriptV1,
    nonce: u64,
) -> Result<(), ProofManagedNoteStarkErrorV1> {
    transcript
        .absorb(NOTE_GRINDING_LABEL_V1, &[&nonce.to_be_bytes()])
        .map_err(map_transparent_error_v1)
}

/// Construct the sole canonical proof wire with injected masking entropy.
///
/// The caller supplies exact native base columns; the adapter reconstructs all
/// statement-derived fixed policy and deterministic auxiliary columns. The
/// emitted proof is self-verified before it is returned.
pub(crate) fn prove_proof_managed_note_stark_v1_with_rng<
    A: ProofManagedNoteStarkAdapterV1,
    R: TryRngCore,
>(
    adapter: &A,
    base_columns: &[Vec<F>],
    rng: &mut R,
) -> Result<Vec<u8>, ProofManagedNoteStarkErrorV1> {
    let prepared = prepare_note_profile_v1(adapter)?;
    canonical_columns_v1(base_columns, prepared.base_width, prepared.trace_size)?;
    let public_digest = adapter.public_input_digest_v1()?;
    let lde_log2 = prepared.layout.common_lde_log2();
    let lde_size = prepared.layout.common_lde_size();
    let (base_lde, base_masks) =
        masked_lde_columns_v1(base_columns, prepared.trace_log2, lde_log2, rng)?;
    let base_tree = aggregate::row_tree_v1(
        prepared.protocol.domains.base_leaf,
        prepared.protocol.domains.base_node,
        0,
        &base_lde,
        lde_size,
    )
    .map_err(map_aggregate_error_v1)?;

    let mut transcript = new_note_transcript_v1(&prepared, &public_digest)?;
    let mut trace_group_proofs = vec![aggregate::AggregateTraceGroupProofV1 {
        base_root: base_tree.root(),
        aux_root: [0; 32],
        base_frontier: Vec::new(),
        aux_frontier: Vec::new(),
    }];
    aggregate::absorb_base_roots_v1(
        &mut transcript,
        prepared.protocol.domains,
        &trace_group_proofs,
    )
    .map_err(map_aggregate_error_v1)?;

    let copy_challenges = derive_note_copy_challenges_v1(&mut transcript)?;
    let profile_challenges =
        adapter.derive_profile_challenges_v1(&mut transcript, copy_challenges)?;
    let copy_aux = build_note_copy_aux_columns_v1(
        base_columns,
        &prepared.fixed_columns,
        copy_challenges,
        prepared.trace_size,
    )?;
    let profile_aux = adapter.build_profile_aux_columns_v1(
        base_columns,
        &copy_aux,
        &prepared.fixed_columns,
        copy_challenges,
        &profile_challenges,
    )?;
    canonical_columns_v1(
        &profile_aux,
        adapter.profile_aux_width_v1(),
        prepared.trace_size,
    )?;
    let mut aux_columns = copy_aux;
    aux_columns.extend(profile_aux);
    canonical_columns_v1(&aux_columns, prepared.aux_width, prepared.trace_size)?;
    validate_native_constraints_v1(
        adapter,
        &prepared,
        base_columns,
        &aux_columns,
        copy_challenges,
        &profile_challenges,
    )?;

    let (aux_lde, aux_masks) =
        masked_lde_columns_v1(&aux_columns, prepared.trace_log2, lde_log2, rng)?;
    let aux_tree = aggregate::row_tree_v1(
        prepared.protocol.domains.aux_leaf,
        prepared.protocol.domains.aux_node,
        0,
        &aux_lde,
        lde_size,
    )
    .map_err(map_aggregate_error_v1)?;
    trace_group_proofs[0].aux_root = aux_tree.root();
    aggregate::absorb_aux_roots_v1(
        &mut transcript,
        prepared.protocol.domains,
        &trace_group_proofs,
    )
    .map_err(map_aggregate_error_v1)?;

    let alphas = derive_constraint_alphas_v1(&mut transcript, prepared.constraint_count)?;
    let fixed_lde = fixed_lde_columns_v1(&prepared.fixed_columns, prepared.trace_log2, lde_log2)?;
    let compositions = composition_lanes_v1(
        adapter,
        &prepared,
        &base_lde,
        &aux_lde,
        &fixed_lde,
        copy_challenges,
        &profile_challenges,
        &alphas,
    )?;
    let mut composition_trees = Vec::with_capacity(PROOF_MANAGED_NOTE_SECURITY_LANES_V1);
    let mut composition_roots = Vec::with_capacity(PROOF_MANAGED_NOTE_SECURITY_LANES_V1);
    for lane in 0..PROOF_MANAGED_NOTE_SECURITY_LANES_V1 {
        let tree =
            aggregate::composition_tree_v1(prepared.protocol.domains, lane, &compositions[lane])
                .map_err(map_aggregate_error_v1)?;
        composition_roots.push(tree.root());
        composition_trees.push(tree);
    }
    aggregate::absorb_composition_roots_v1(
        &mut transcript,
        prepared.protocol.parameters,
        prepared.protocol.domains,
        &composition_roots,
    )
    .map_err(map_aggregate_error_v1)?;
    let fri_masks =
        aggregate::build_fri_mask_oracles_v1(prepared.protocol.parameters, &prepared.layout, rng)
            .map_err(map_aggregate_error_v1)?;
    let fri_mask_roots = fri_masks
        .iter()
        .map(|mask| mask.tree.root())
        .collect::<Vec<_>>();
    aggregate::absorb_fri_mask_roots_v1(
        &mut transcript,
        prepared.protocol.parameters,
        &fri_mask_roots,
    )
    .map_err(map_aggregate_error_v1)?;

    let trace_materials = vec![aggregate::AggregateTraceGroupMaterialV1 {
        base_lde,
        aux_lde,
        base_tree,
        aux_tree,
    }];
    let deep_point = aggregate::derive_deep_point_v1(
        &mut transcript,
        prepared.protocol.parameters,
        &prepared.layout,
    )
    .map_err(map_aggregate_error_v1)?;
    let (base_current, base_next) = evaluate_masked_native_columns_at_deep_v1(
        base_columns,
        &base_masks,
        prepared.trace_log2,
        deep_point,
    )?;
    let (aux_current, aux_next) = evaluate_masked_native_columns_at_deep_v1(
        &aux_columns,
        &aux_masks,
        prepared.trace_log2,
        deep_point,
    )?;
    let deep_compositions = aggregate::evaluate_composition_chunks_at_deep_v1(
        &compositions,
        prepared.protocol.parameters,
        &prepared.layout,
        deep_point,
    )
    .map_err(map_aggregate_error_v1)?;
    let deep = aggregate::AggregateDeepProofV1 {
        trace_groups: vec![aggregate::AggregateDeepTraceGroupOpeningV1 {
            base_current: base_current
                .into_iter()
                .map(|value| value.coefficients().map(F::value))
                .collect(),
            base_next: base_next
                .into_iter()
                .map(|value| value.coefficients().map(F::value))
                .collect(),
            aux_current: aux_current
                .into_iter()
                .map(|value| value.coefficients().map(F::value))
                .collect(),
            aux_next: aux_next
                .into_iter()
                .map(|value| value.coefficients().map(F::value))
                .collect(),
        }],
        composition_values: deep_compositions
            .into_iter()
            .map(|lane| {
                lane.into_iter()
                    .map(|value| value.coefficients().map(F::value))
                    .collect()
            })
            .collect(),
    };
    aggregate::validate_deep_proof_shape_v1(&deep, prepared.protocol.parameters, &prepared.layout)
        .map_err(map_aggregate_error_v1)?;
    drop(base_masks);
    drop(aux_masks);
    aggregate::absorb_deep_openings_v1(
        &mut transcript,
        &deep,
        prepared.protocol.parameters,
        &prepared.layout,
    )
    .map_err(map_aggregate_error_v1)?;
    let mixes = derive_deep_mixes_v1(
        &mut transcript,
        prepared.base_width,
        prepared.aux_width,
        prepared.protocol.parameters.composition_degree_chunks,
        prepared.protocol.parameters,
        &prepared.layout,
    )?;
    let mut fri_lanes = Vec::with_capacity(PROOF_MANAGED_NOTE_SECURITY_LANES_V1);
    for lane in 0..PROOF_MANAGED_NOTE_SECURITY_LANES_V1 {
        let mut fri_base = mixed_deep_fri_base_v1(
            &trace_materials[0].base_lde,
            &trace_materials[0].aux_lde,
            &compositions[lane],
            &deep,
            deep_point,
            &mixes[lane],
            lane,
            prepared.protocol.parameters,
            &prepared.layout,
        )?;
        aggregate::add_fri_mask_oracle_v1(&mut fri_base, &fri_masks[lane])
            .map_err(map_aggregate_error_v1)?;
        fri_lanes.push(
            aggregate::build_fri_lane_v1(
                prepared.protocol.parameters,
                prepared.protocol.domains,
                &prepared.layout,
                lane,
                fri_base,
                &mut transcript,
            )
            .map_err(map_aggregate_error_v1)?,
        );
    }
    let grinding_state = transcript.state();
    let grinding_nonce = grind_nonce_v1(&grinding_state, PROOF_MANAGED_NOTE_GRINDING_BITS_V1)
        .map_err(map_transparent_error_v1)?;
    absorb_grinding_nonce_v1(&mut transcript, grinding_nonce)?;

    let query_indices = aggregate::query_indices_v1(
        &transcript,
        prepared.protocol.parameters,
        prepared.protocol.domains,
        &prepared.layout,
    )
    .map_err(map_aggregate_error_v1)?;
    let queries = query_indices
        .into_iter()
        .map(|index| {
            aggregate::build_query_v1(
                prepared.protocol.parameters,
                &prepared.layout,
                index,
                &trace_materials,
                &compositions,
                &fri_masks,
                &fri_lanes,
            )
            .map_err(map_aggregate_error_v1)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let (trace_frontiers, composition_frontiers, fri_mask_frontiers, fri_round_frontiers) =
        aggregate::build_all_frontiers_v1(
            prepared.protocol.parameters,
            &prepared.layout,
            &queries,
            &trace_materials,
            &composition_trees,
            &fri_masks,
            &fri_lanes,
        )
        .map_err(map_aggregate_error_v1)?;
    for (group, (base_frontier, aux_frontier)) in trace_group_proofs.iter_mut().zip(trace_frontiers)
    {
        group.base_frontier = base_frontier;
        group.aux_frontier = aux_frontier;
    }
    let proof = aggregate::AggregateStarkProofV1 {
        version: prepared.protocol.parameters.proof_version,
        trace_groups: trace_group_proofs,
        composition_roots,
        composition_frontiers,
        fri_mask_roots,
        fri_mask_frontiers,
        fri_lanes: fri_lanes
            .into_iter()
            .zip(fri_round_frontiers)
            .map(
                |(lane, round_frontiers)| aggregate::AggregateFriLaneProofV1 {
                    roots: lane.roots,
                    terminal_values: lane
                        .terminal_values
                        .into_iter()
                        .map(|value| value.coefficients().map(F::value))
                        .collect(),
                    round_frontiers,
                },
            )
            .collect(),
        queries,
        grinding_nonce,
    };
    let encoded = aggregate::encode_proof_with_deep_v1(
        &proof,
        &deep,
        prepared.protocol.parameters,
        &prepared.layout,
    )
    .map_err(map_aggregate_error_v1)?;
    verify_proof_managed_note_stark_v1(adapter, &encoded)?;
    Ok(encoded)
}

/// Construct a canonical proof with operating-system masking entropy.
#[allow(dead_code)]
pub(crate) fn prove_proof_managed_note_stark_v1<A: ProofManagedNoteStarkAdapterV1>(
    adapter: &A,
    base_columns: &[Vec<F>],
) -> Result<Vec<u8>, ProofManagedNoteStarkErrorV1> {
    prove_proof_managed_note_stark_v1_with_rng(adapter, base_columns, &mut rand::rngs::OsRng)
}

struct NoteOpenedRowEvaluatorV1<'a, A: ProofManagedNoteStarkAdapterV1> {
    adapter: &'a A,
    prepared: &'a PreparedNoteProfileV1,
    fixed_lde: &'a [Vec<F>],
    copy_challenges: NoteCopyChallengesV1,
    profile_challenges: &'a A::ProfileChallenges,
    alphas: &'a [Vec<E>],
    lde_root: F,
}

impl<A: ProofManagedNoteStarkAdapterV1> AggregateOpenedRowEvaluatorV1
    for NoteOpenedRowEvaluatorV1<'_, A>
{
    fn evaluate_opened_row_v1(
        &mut self,
        query_index: usize,
        lane: usize,
        trace_groups: &[aggregate::AggregateOpenedTraceGroupV1],
        _composition_chunks: &[E],
    ) -> Result<aggregate::AggregateExpectedOpeningV1, aggregate::AggregateStarkErrorV1> {
        let opening = trace_groups
            .first()
            .filter(|_| trace_groups.len() == 1)
            .ok_or(aggregate::AggregateStarkErrorV1::ConstraintOpening)?;
        let alphas = self
            .alphas
            .get(lane)
            .filter(|alphas| alphas.len() == self.prepared.constraint_count)
            .ok_or(aggregate::AggregateStarkErrorV1::ConstraintOpening)?;
        let fixed = row_at_columns_v1(self.fixed_lde, query_index)
            .map_err(|_| aggregate::AggregateStarkErrorV1::ConstraintOpening)?;
        let residues = all_constraint_residues_v1(
            self.adapter,
            self.prepared,
            &opening.base_current,
            &opening.base_next,
            &opening.aux_current,
            &opening.aux_next,
            &fixed,
            self.copy_challenges,
            self.profile_challenges,
        )
        .map_err(|_| aggregate::AggregateStarkErrorV1::ConstraintOpening)?;
        let x = F(GOLDILOCKS_GENERATOR_V1).mul(self.lde_root.pow(query_index as u128));
        let inverse_vanishing = x
            .pow(self.prepared.trace_size as u128)
            .sub(F::ONE)
            .inv()
            .ok_or(aggregate::AggregateStarkErrorV1::ConstraintOpening)?;
        let composition = residues
            .iter()
            .zip(alphas)
            .fold(E::ZERO, |sum, (residue, alpha)| {
                sum.add(alpha.mul_base(*residue))
            })
            .mul_base(inverse_vanishing);
        Ok(aggregate::AggregateExpectedOpeningV1 {
            composition,
            // The DEEP verifier derives the FRI base from all authenticated
            // trace/composition openings after this callback has checked the
            // AIR quotient. Returning zero prevents a stale raw-row mix from
            // becoming an accidental second FRI relation.
            fri_base: E::ZERO,
        })
    }
}

/// Verify the exact canonical proof wire against one statement-derived adapter.
pub(crate) fn verify_proof_managed_note_stark_v1<A: ProofManagedNoteStarkAdapterV1>(
    adapter: &A,
    proof_bytes: &[u8],
) -> Result<(), ProofManagedNoteStarkErrorV1> {
    let prepared = prepare_note_profile_v1(adapter)?;
    let (proof, deep) = aggregate::decode_proof_with_deep_v1(
        proof_bytes,
        prepared.protocol.parameters,
        &prepared.layout,
    )
    .map_err(map_aggregate_error_v1)?;
    let public_digest = adapter.public_input_digest_v1()?;
    let mut transcript = new_note_transcript_v1(&prepared, &public_digest)?;
    aggregate::absorb_base_roots_v1(
        &mut transcript,
        prepared.protocol.domains,
        &proof.trace_groups,
    )
    .map_err(map_aggregate_error_v1)?;
    let copy_challenges = derive_note_copy_challenges_v1(&mut transcript)?;
    let profile_challenges =
        adapter.derive_profile_challenges_v1(&mut transcript, copy_challenges)?;
    aggregate::absorb_aux_roots_v1(
        &mut transcript,
        prepared.protocol.domains,
        &proof.trace_groups,
    )
    .map_err(map_aggregate_error_v1)?;
    let alphas = derive_constraint_alphas_v1(&mut transcript, prepared.constraint_count)?;
    aggregate::absorb_composition_roots_v1(
        &mut transcript,
        prepared.protocol.parameters,
        prepared.protocol.domains,
        &proof.composition_roots,
    )
    .map_err(map_aggregate_error_v1)?;
    aggregate::absorb_fri_mask_roots_v1(
        &mut transcript,
        prepared.protocol.parameters,
        &proof.fri_mask_roots,
    )
    .map_err(map_aggregate_error_v1)?;
    let deep_point = aggregate::derive_deep_point_v1(
        &mut transcript,
        prepared.protocol.parameters,
        &prepared.layout,
    )
    .map_err(map_aggregate_error_v1)?;
    aggregate::absorb_deep_openings_v1(
        &mut transcript,
        &deep,
        prepared.protocol.parameters,
        &prepared.layout,
    )
    .map_err(map_aggregate_error_v1)?;
    let mixes = derive_deep_mixes_v1(
        &mut transcript,
        prepared.base_width,
        prepared.aux_width,
        prepared.protocol.parameters.composition_degree_chunks,
        prepared.protocol.parameters,
        &prepared.layout,
    )?;
    let (fri_betas, terminals) = aggregate::verify_fri_commitments_v1(
        &proof,
        prepared.protocol.parameters,
        prepared.protocol.domains,
        &prepared.layout,
        &mut transcript,
    )
    .map_err(map_aggregate_error_v1)?;
    let grinding_state = transcript.state();
    verify_grinding_nonce_v1(
        &grinding_state,
        PROOF_MANAGED_NOTE_GRINDING_BITS_V1,
        proof.grinding_nonce,
    )
    .map_err(|_| ProofManagedNoteStarkErrorV1::Transcript)?;
    absorb_grinding_nonce_v1(&mut transcript, proof.grinding_nonce)?;
    let expected_indices = aggregate::query_indices_v1(
        &transcript,
        prepared.protocol.parameters,
        prepared.protocol.domains,
        &prepared.layout,
    )
    .map_err(map_aggregate_error_v1)?;
    aggregate::verify_all_merkle_openings_v1(
        &proof,
        prepared.protocol.parameters,
        prepared.protocol.domains,
        &prepared.layout,
        &expected_indices,
    )
    .map_err(map_aggregate_error_v1)?;

    let fixed_lde = fixed_lde_columns_v1(
        &prepared.fixed_columns,
        prepared.trace_log2,
        prepared.layout.common_lde_log2(),
    )?;
    let lde_root = goldilocks_primitive_root_v1(prepared.layout.common_lde_log2())
        .map_err(map_transparent_error_v1)?;
    let mut evaluator = NoteOpenedRowEvaluatorV1 {
        adapter,
        prepared: &prepared,
        fixed_lde: &fixed_lde,
        copy_challenges,
        profile_challenges: &profile_challenges,
        alphas: &alphas,
        lde_root,
    };
    aggregate::verify_opened_query_relations_with_deep_v1(
        &proof,
        &deep,
        deep_point,
        &mixes,
        prepared.protocol.parameters,
        &prepared.layout,
        &expected_indices,
        &fri_betas,
        &terminals,
        &mut evaluator,
    )
    .map_err(map_aggregate_error_v1)
}

macro_rules! define_note_profile_constraint_residues_v1 {
    (
        constraint_fn = $constraint_fn:ident,
        base_width = $base_width:expr,
        copy_width = $copy_width:expr,
        profile_aux_width = $profile_aux_width:expr,
        profile_fixed_width = $profile_fixed_width:expr,
        sha_bits_per_group = $sha_bits_per_group:expr,
        sha_bit_columns = $sha_bit_columns:expr,
        sha_schedule_words = $sha_schedule_words:expr,
        sha_state_words = $sha_state_words:expr,
        distinct_right_bits_offset = $distinct_right_bits_offset:expr $(,)?
    ) => {
        fn boolean(value: F) -> F {
            value.mul(value.sub(F::ONE))
        }

        fn pack_bits(bits: &[F]) -> F {
            bits.iter()
                .copied()
                .enumerate()
                .fold(F::ZERO, |sum, (bit, value)| {
                    sum.add(value.mul(F(1_u64 << bit)))
                })
        }

        fn xor_three(x: F, y: F, z: F) -> F {
            x.add(y)
                .add(z)
                .sub(F(2).mul(x.mul(y).add(x.mul(z)).add(y.mul(z))))
                .add(F(4).mul(x.mul(y).mul(z)))
        }

        fn choose(x: F, y: F, z: F) -> F {
            x.mul(y).add(F::ONE.sub(x).mul(z))
        }

        fn majority(x: F, y: F, z: F) -> F {
            x.mul(y)
                .add(x.mul(z))
                .add(y.mul(z))
                .sub(F(2).mul(x.mul(y).mul(z)))
        }

        fn bits_group(row: &[F], group: usize) -> &[F] {
            let start = SHA_BITS_OFFSET + group * $sha_bits_per_group;
            &row[start..start + $sha_bits_per_group]
        }

        fn bit_at(bits: &[F], index: usize) -> F {
            bits[index % 32]
        }

        fn rotr(bits: &[F], shift: usize, index: usize) -> F {
            bit_at(bits, index + shift)
        }

        fn shr(bits: &[F], shift: usize, index: usize) -> F {
            if index + shift < 32 {
                bits[index + shift]
            } else {
                F::ZERO
            }
        }

        fn sigma_small_0_bits(bits: &[F]) -> F {
            (0..32).fold(F::ZERO, |sum, index| {
                sum.add(
                    xor_three(
                        rotr(bits, 7, index),
                        rotr(bits, 18, index),
                        shr(bits, 3, index),
                    )
                    .mul(F(1_u64 << index)),
                )
            })
        }

        fn sigma_small_1_bits(bits: &[F]) -> F {
            (0..32).fold(F::ZERO, |sum, index| {
                sum.add(
                    xor_three(
                        rotr(bits, 17, index),
                        rotr(bits, 19, index),
                        shr(bits, 10, index),
                    )
                    .mul(F(1_u64 << index)),
                )
            })
        }

        fn sigma_big_0_bits(bits: &[F]) -> F {
            (0..32).fold(F::ZERO, |sum, index| {
                sum.add(
                    xor_three(
                        rotr(bits, 2, index),
                        rotr(bits, 13, index),
                        rotr(bits, 22, index),
                    )
                    .mul(F(1_u64 << index)),
                )
            })
        }

        fn sigma_big_1_bits(bits: &[F]) -> F {
            (0..32).fold(F::ZERO, |sum, index| {
                sum.add(
                    xor_three(
                        rotr(bits, 6, index),
                        rotr(bits, 11, index),
                        rotr(bits, 25, index),
                    )
                    .mul(F(1_u64 << index)),
                )
            })
        }

        fn choose_word(e: &[F], f_bits: &[F], g: &[F]) -> F {
            (0..32).fold(F::ZERO, |sum, index| {
                sum.add(choose(e[index], f_bits[index], g[index]).mul(F(1_u64 << index)))
            })
        }

        fn majority_word(a: &[F], b: &[F], c: &[F]) -> F {
            (0..32).fold(F::ZERO, |sum, index| {
                sum.add(majority(a[index], b[index], c[index]).mul(F(1_u64 << index)))
            })
        }

        fn selector_sum(fixed: &[F], range: core::ops::Range<usize>) -> F {
            fixed[range].iter().copied().fold(F::ZERO, F::add)
        }

        fn selected_schedule(
            current: &[F],
            fixed: &[F],
            index: impl Fn(usize) -> Option<usize>,
        ) -> F {
            (0..64).fold(F::ZERO, |sum, round| {
                let Some(schedule_index) = index(round) else {
                    return sum;
                };
                sum.add(
                    fixed[FIXED_ROUND_SELECTOR_OFFSET + round]
                        .mul(current[SHA_SCHEDULE_OFFSET + schedule_index]),
                )
            })
        }

        fn selected_round_constant(fixed: &[F]) -> F {
            (0..64).fold(F::ZERO, |sum, round| {
                sum.add(
                    fixed[FIXED_ROUND_SELECTOR_OFFSET + round]
                        .mul(F(u64::from(SHA256_ROUND_CONSTANTS_V1[round]))),
                )
            })
        }

        fn allowed_selector_for_column(current_fixed: &[F], column: usize) -> F {
            let sha_round = current_fixed[TYPE_SHA_ROUND];
            let sha_end = current_fixed[TYPE_SHA_END];
            let distinct = current_fixed[TYPE_DISTINCT];
            let nonzero = current_fixed[TYPE_NONZERO];
            let sum_io = current_fixed[TYPE_SUM_IO];
            let sum_conservation = current_fixed[TYPE_SUM_CONSERVATION];
            let vm_program = current_fixed[TYPE_VM_PROGRAM];
            let vm_previous = current_fixed[TYPE_VM_PREVIOUS];
            let vm_next = current_fixed[TYPE_VM_NEXT];
            let vm_common = vm_program.add(vm_previous).add(vm_next);
            if (SHA_SCHEDULE_OFFSET..SHA_SCHEDULE_OFFSET + $sha_schedule_words).contains(&column)
                || (SHA_INITIAL_STATE_OFFSET..SHA_INITIAL_STATE_OFFSET + $sha_state_words)
                    .contains(&column)
                || (SHA_T1_OFFSET..SHA_CARRY_OFFSET + SHA_CARRY_WIDTH).contains(&column)
            {
                sha_round
            } else if (SHA_STATE_OFFSET..SHA_STATE_OFFSET + $sha_state_words).contains(&column)
                || (SHA_BITS_OFFSET..SHA_BITS_OFFSET + $sha_bit_columns).contains(&column)
            {
                sha_round.add(sha_end)
            } else if (SCRATCH_NONZERO_BYTE_SELECT_OFFSET..SCRATCH_NONZERO_BYTE_SELECT_OFFSET + 4)
                .contains(&column)
            {
                distinct.add(nonzero)
            } else if (SCRATCH_NONZERO_BYTE_SELECT_OFFSET + 4
                ..SCRATCH_NONZERO_BYTE_SELECT_OFFSET + 8)
                .contains(&column)
            {
                nonzero
            } else if (SCRATCH_NONZERO_BIT_SELECT_OFFSET..SCRATCH_NONZERO_BIT_SELECT_OFFSET + 8)
                .contains(&column)
            {
                distinct.add(nonzero)
            } else if (SCRATCH_BYTE_BITS_OFFSET..SCRATCH_BYTE_BITS_OFFSET + 8).contains(&column) {
                distinct.add(nonzero).add(sum_io)
            } else if (SCRATCH_RUNNING_BEFORE..SCRATCH_RUNNING_AFTER + 1).contains(&column) {
                distinct.add(nonzero)
            } else if (SCRATCH_RELATION_CARRY_BEFORE..SCRATCH_RELATION_CARRY_AFTER + 1)
                .contains(&column)
            {
                sum_io.add(sum_conservation)
            } else if (SCRATCH_RELATION_CARRY_BITS_OFFSET..SCRATCH_RELATION_CARRY_BITS_OFFSET + 2)
                .contains(&column)
            {
                sum_io
            } else if (SCRATCH_VM_OPCODE_SELECT_OFFSET..SCRATCH_VM_HALTED_AFTER + 1)
                .contains(&column)
            {
                vm_common
            } else if (SCRATCH_VM_CARRY_BEFORE..SCRATCH_VM_DIFFERENCE_BITS_OFFSET).contains(&column)
            {
                vm_previous
            } else if ($distinct_right_bits_offset..$distinct_right_bits_offset + 8)
                .contains(&column)
            {
                vm_previous.add(distinct)
            } else {
                F::ZERO
            }
        }

        fn push_weighted(residues: &mut Vec<F>, selector: F, value: F) {
            residues.push(selector.mul(value));
        }

        fn push_boolean(residues: &mut Vec<F>, selector: F, value: F) {
            push_weighted(residues, selector, boolean(value));
        }

        fn $constraint_fn(
            current: &[F],
            next: &[F],
            current_aux: &[F],
            next_aux: &[F],
            fixed: &[F],
        ) -> Result<Vec<F>, ProofManagedNoteStarkErrorV1> {
            if current.len() != $base_width
                || next.len() != $base_width
                || current_aux.len() != NOTE_COPY_AUX_WIDTH_V1 + $profile_aux_width
                || next_aux.len() != NOTE_COPY_AUX_WIDTH_V1 + $profile_aux_width
                || fixed.len() != NOTE_COPY_FIXED_WIDTH_V1 + $profile_fixed_width
            {
                return Err(ProofManagedNoteStarkErrorV1::InvalidTrace);
            }
            let fixed = &fixed[NOTE_COPY_FIXED_WIDTH_V1..];
            let bridge = current_aux[NOTE_COPY_AUX_WIDTH_V1 + PROFILE_AUX_VM_CARRY_BRIDGE];
            let next_bridge = next_aux[NOTE_COPY_AUX_WIDTH_V1 + PROFILE_AUX_VM_CARRY_BRIDGE];
            let mut residues = Vec::new();

            // Every base cell outside its row-family layout is exactly zero. This
            // closes alternate encodings and makes all scratch reuse unambiguous.
            for (column, value) in current.iter().copied().enumerate().skip(8) {
                let allowed = allowed_selector_for_column(fixed, column);
                residues.push(F::ONE.sub(allowed).mul(value));
            }

            let sha_round = fixed[TYPE_SHA_ROUND];
            let sha_end = fixed[TYPE_SHA_END];
            let sha_any = sha_round.add(sha_end);
            for bit in &current[SHA_BITS_OFFSET..SHA_BITS_OFFSET + $sha_bit_columns] {
                push_boolean(&mut residues, sha_any, *bit);
            }

            let round_zero = fixed[FIXED_ROUND_SELECTOR_OFFSET];
            let round_initial = selector_sum(
                fixed,
                FIXED_ROUND_SELECTOR_OFFSET..FIXED_ROUND_SELECTOR_OFFSET + 16,
            );
            let round_extended = selector_sum(
                fixed,
                FIXED_ROUND_SELECTOR_OFFSET + 16..FIXED_ROUND_SELECTOR_OFFSET + 64,
            );
            let round_nonlast = selector_sum(
                fixed,
                FIXED_ROUND_SELECTOR_OFFSET..FIXED_ROUND_SELECTOR_OFFSET + 63,
            );
            let round_last = fixed[FIXED_ROUND_SELECTOR_OFFSET + 63];

            for (group, state_index) in [0_usize, 1, 2, 4, 5, 6].into_iter().enumerate() {
                push_weighted(
                    &mut residues,
                    sha_round,
                    pack_bits(bits_group(current, group))
                        .sub(current[SHA_STATE_OFFSET + state_index]),
                );
            }
            let selected_w = selected_schedule(current, fixed, Some);
            residues.push(
                sha_round
                    .mul(pack_bits(bits_group(current, 6)))
                    .sub(selected_w),
            );
            let selected_minus_2 =
                selected_schedule(current, fixed, |round| (round >= 16).then(|| round - 2));
            let selected_minus_15 =
                selected_schedule(current, fixed, |round| (round >= 16).then(|| round - 15));
            residues.push(
                round_extended
                    .mul(pack_bits(bits_group(current, 7)))
                    .sub(selected_minus_2),
            );
            residues.push(
                round_extended
                    .mul(pack_bits(bits_group(current, 8)))
                    .sub(selected_minus_15),
            );
            push_weighted(
                &mut residues,
                round_initial,
                pack_bits(bits_group(current, 7)),
            );
            push_weighted(
                &mut residues,
                round_initial,
                pack_bits(bits_group(current, 8)),
            );
            push_weighted(
                &mut residues,
                sha_round,
                pack_bits(bits_group(current, 9)).sub(current[SHA_T1_OFFSET]),
            );
            push_weighted(
                &mut residues,
                sha_round,
                pack_bits(bits_group(current, 10)).sub(current[SHA_T2_OFFSET]),
            );

            let message_word = current[COPY_OFFSET]
                .mul(F(1 << 24))
                .add(current[COPY_OFFSET + 1].mul(F(1 << 16)))
                .add(current[COPY_OFFSET + 2].mul(F(1 << 8)))
                .add(current[COPY_OFFSET + 3]);
            push_weighted(
                &mut residues,
                round_initial,
                pack_bits(bits_group(current, 6)).sub(message_word),
            );

            let schedule_minus_7 =
                selected_schedule(current, fixed, |round| (round >= 16).then(|| round - 7));
            let schedule_minus_16 =
                selected_schedule(current, fixed, |round| (round >= 16).then(|| round - 16));
            let schedule_carry =
                current[SHA_CARRY_OFFSET + 6].add(current[SHA_CARRY_OFFSET + 7].mul(F(2)));
            residues.push(
                round_extended
                    .mul(
                        pack_bits(bits_group(current, 6))
                            .sub(sigma_small_1_bits(bits_group(current, 7)))
                            .sub(sigma_small_0_bits(bits_group(current, 8)))
                            .add(schedule_carry.mul(F(1_u64 << 32))),
                    )
                    .sub(schedule_minus_7)
                    .sub(schedule_minus_16),
            );

            for index in 0..8 {
                push_weighted(
                    &mut residues,
                    round_zero,
                    current[SHA_INITIAL_STATE_OFFSET + index]
                        .sub(current[SHA_STATE_OFFSET + index]),
                );
                push_weighted(
                    &mut residues,
                    fixed[FIXED_FIRST_BLOCK_ROUND_ZERO],
                    current[SHA_STATE_OFFSET + index]
                        .sub(F(u64::from(SHA256_INITIAL_STATE_V1[index]))),
                );
            }
            for index in 0..$sha_schedule_words {
                push_weighted(
                    &mut residues,
                    round_nonlast,
                    next[SHA_SCHEDULE_OFFSET + index].sub(current[SHA_SCHEDULE_OFFSET + index]),
                );
            }
            for index in 0..$sha_state_words {
                push_weighted(
                    &mut residues,
                    round_nonlast,
                    next[SHA_INITIAL_STATE_OFFSET + index]
                        .sub(current[SHA_INITIAL_STATE_OFFSET + index]),
                );
            }

            for carry in 0..6 {
                push_boolean(&mut residues, sha_round, current[SHA_CARRY_OFFSET + carry]);
            }
            for carry in 6..8 {
                push_boolean(
                    &mut residues,
                    round_extended,
                    current[SHA_CARRY_OFFSET + carry],
                );
                push_weighted(
                    &mut residues,
                    round_initial,
                    current[SHA_CARRY_OFFSET + carry],
                );
            }
            for carry in 8..16 {
                push_boolean(&mut residues, round_last, current[SHA_CARRY_OFFSET + carry]);
                push_weighted(
                    &mut residues,
                    round_nonlast,
                    current[SHA_CARRY_OFFSET + carry],
                );
            }
            for carry in 16..SHA_CARRY_WIDTH {
                push_weighted(&mut residues, sha_round, current[SHA_CARRY_OFFSET + carry]);
            }

            let t1_carry = current[SHA_CARRY_OFFSET]
                .add(current[SHA_CARRY_OFFSET + 1].mul(F(2)))
                .add(current[SHA_CARRY_OFFSET + 2].mul(F(4)));
            let t1_equation = current[SHA_STATE_OFFSET + 7]
                .add(sigma_big_1_bits(bits_group(current, 3)))
                .add(choose_word(
                    bits_group(current, 3),
                    bits_group(current, 4),
                    bits_group(current, 5),
                ))
                .add(selected_round_constant(fixed))
                .add(pack_bits(bits_group(current, 6)))
                .sub(current[SHA_T1_OFFSET])
                .sub(t1_carry.mul(F(1_u64 << 32)));
            push_weighted(&mut residues, sha_round, t1_equation);
            let t2_equation = sigma_big_0_bits(bits_group(current, 0))
                .add(majority_word(
                    bits_group(current, 0),
                    bits_group(current, 1),
                    bits_group(current, 2),
                ))
                .sub(current[SHA_T2_OFFSET])
                .sub(current[SHA_CARRY_OFFSET + 3].mul(F(1_u64 << 32)));
            push_weighted(&mut residues, sha_round, t2_equation);

            let new_a = current[SHA_T1_OFFSET]
                .add(current[SHA_T2_OFFSET])
                .sub(current[SHA_CARRY_OFFSET + 4].mul(F(1_u64 << 32)));
            let new_e = current[SHA_STATE_OFFSET + 3]
                .add(current[SHA_T1_OFFSET])
                .sub(current[SHA_CARRY_OFFSET + 5].mul(F(1_u64 << 32)));
            let working_next = [
                new_a,
                current[SHA_STATE_OFFSET],
                current[SHA_STATE_OFFSET + 1],
                current[SHA_STATE_OFFSET + 2],
                new_e,
                current[SHA_STATE_OFFSET + 4],
                current[SHA_STATE_OFFSET + 5],
                current[SHA_STATE_OFFSET + 6],
            ];
            for (index, expected) in working_next.iter().copied().enumerate() {
                push_weighted(
                    &mut residues,
                    round_nonlast,
                    next[SHA_STATE_OFFSET + index].sub(expected),
                );
                push_weighted(
                    &mut residues,
                    round_last,
                    next[SHA_STATE_OFFSET + index].sub(
                        current[SHA_INITIAL_STATE_OFFSET + index]
                            .add(expected)
                            .sub(current[SHA_CARRY_OFFSET + 8 + index].mul(F(1_u64 << 32))),
                    ),
                );
            }

            // SHA end rows expose terminal digest bytes only through the copy cells.
            for group in 0..8 {
                push_weighted(
                    &mut residues,
                    sha_end,
                    pack_bits(bits_group(current, group)).sub(current[SHA_STATE_OFFSET + group]),
                );
            }
            for group in 8..$sha_bit_columns / 32 {
                push_weighted(
                    &mut residues,
                    sha_end,
                    pack_bits(bits_group(current, group)),
                );
            }
            for cell in 0..$copy_width {
                let mut selected_byte = F::ZERO;
                for chunk in 0..4 {
                    let word = chunk * 2 + cell / 4;
                    let byte_in_word = cell % 4;
                    let first_bit = (3 - byte_in_word) * 8;
                    let byte = pack_bits(&bits_group(current, word)[first_bit..first_bit + 8]);
                    selected_byte =
                        selected_byte.add(fixed[FIXED_TERMINAL_CHUNK_OFFSET + chunk].mul(byte));
                }
                residues.push(
                    fixed[FIXED_SHA_END_TERMINAL]
                        .mul(current[COPY_OFFSET + cell])
                        .sub(selected_byte),
                );
                residues.push(
                    fixed[FIXED_SHA_END_PUBLIC_SELECTOR]
                        .mul(current[COPY_OFFSET + cell])
                        .sub(fixed[FIXED_SHA_END_PUBLIC_BYTE_OFFSET + cell]),
                );
            }
            for index in 0..8 {
                push_weighted(
                    &mut residues,
                    fixed[FIXED_SHA_END_CONTINUE],
                    next[SHA_STATE_OFFSET + index].sub(current[SHA_STATE_OFFSET + index]),
                );
                push_weighted(
                    &mut residues,
                    fixed[FIXED_SHA_END_NEXT_BLOCK],
                    next[SHA_INITIAL_STATE_OFFSET + index].sub(current[SHA_STATE_OFFSET + index]),
                );
                push_weighted(
                    &mut residues,
                    fixed[FIXED_SHA_END_NEXT_BLOCK],
                    next[SHA_STATE_OFFSET + index].sub(current[SHA_STATE_OFFSET + index]),
                );
            }

            let node = fixed[TYPE_NODE_SELECT];
            let direction = current[COPY_OFFSET + 4];
            push_boolean(&mut residues, node, direction);
            push_weighted(
                &mut residues,
                node,
                current[COPY_OFFSET + 2].sub(
                    F::ONE
                        .sub(direction)
                        .mul(current[COPY_OFFSET])
                        .add(direction.mul(current[COPY_OFFSET + 1])),
                ),
            );
            push_weighted(
                &mut residues,
                node,
                current[COPY_OFFSET + 3].sub(
                    F::ONE
                        .sub(direction)
                        .mul(current[COPY_OFFSET + 1])
                        .add(direction.mul(current[COPY_OFFSET])),
                ),
            );

            let distinct = fixed[TYPE_DISTINCT];
            let nonzero = fixed[TYPE_NONZERO];
            let sequence = distinct.add(nonzero);
            let running_before = current[SCRATCH_RUNNING_BEFORE];
            let running_after = current[SCRATCH_RUNNING_AFTER];
            push_boolean(&mut residues, sequence, running_before);
            push_boolean(&mut residues, sequence, running_after);
            push_weighted(&mut residues, fixed[FIXED_SEQUENCE_FIRST], running_before);
            push_weighted(
                &mut residues,
                fixed[FIXED_SEQUENCE_LAST],
                running_after.sub(F::ONE),
            );
            push_weighted(
                &mut residues,
                fixed[FIXED_SEQUENCE_TRANSITION],
                next[SCRATCH_RUNNING_BEFORE].sub(running_after),
            );

            let pair_selectors = &current
                [SCRATCH_NONZERO_BYTE_SELECT_OFFSET..SCRATCH_NONZERO_BYTE_SELECT_OFFSET + 4];
            let byte_selectors = &current
                [SCRATCH_NONZERO_BYTE_SELECT_OFFSET..SCRATCH_NONZERO_BYTE_SELECT_OFFSET + 8];
            let bit_selectors =
                &current[SCRATCH_NONZERO_BIT_SELECT_OFFSET..SCRATCH_NONZERO_BIT_SELECT_OFFSET + 8];
            let left_bits = &current[SCRATCH_BYTE_BITS_OFFSET..SCRATCH_BYTE_BITS_OFFSET + 8];
            let right_bits = &current[$distinct_right_bits_offset..$distinct_right_bits_offset + 8];
            for selector in pair_selectors {
                push_boolean(&mut residues, distinct, *selector);
            }
            for selector in byte_selectors {
                push_boolean(&mut residues, nonzero, *selector);
            }
            for selector in bit_selectors {
                push_boolean(&mut residues, sequence, *selector);
            }
            for bit in left_bits {
                push_boolean(&mut residues, sequence, *bit);
            }
            for bit in right_bits {
                push_boolean(&mut residues, distinct, *bit);
            }
            let distinct_selected = pair_selectors.iter().copied().fold(F::ZERO, F::add);
            let nonzero_selected = byte_selectors.iter().copied().fold(F::ZERO, F::add);
            let selected_bit_count = bit_selectors.iter().copied().fold(F::ZERO, F::add);
            push_boolean(&mut residues, distinct, distinct_selected);
            push_boolean(&mut residues, nonzero, nonzero_selected);
            push_weighted(
                &mut residues,
                distinct,
                selected_bit_count.sub(distinct_selected),
            );
            push_weighted(
                &mut residues,
                nonzero,
                selected_bit_count.sub(nonzero_selected),
            );
            push_weighted(
                &mut residues,
                distinct,
                running_after.sub(running_before).sub(distinct_selected),
            );
            push_weighted(
                &mut residues,
                nonzero,
                running_after.sub(running_before).sub(nonzero_selected),
            );
            let selected_left = pair_selectors
                .iter()
                .copied()
                .enumerate()
                .fold(F::ZERO, |sum, (pair, selector)| {
                    sum.add(selector.mul(current[COPY_OFFSET + pair * 2]))
                });
            let selected_right = pair_selectors
                .iter()
                .copied()
                .enumerate()
                .fold(F::ZERO, |sum, (pair, selector)| {
                    sum.add(selector.mul(current[COPY_OFFSET + pair * 2 + 1]))
                });
            push_weighted(
                &mut residues,
                distinct,
                pack_bits(left_bits).sub(selected_left),
            );
            push_weighted(
                &mut residues,
                distinct,
                pack_bits(right_bits).sub(selected_right),
            );
            let selected_byte = byte_selectors
                .iter()
                .copied()
                .enumerate()
                .fold(F::ZERO, |sum, (cell, selector)| {
                    sum.add(selector.mul(current[COPY_OFFSET + cell]))
                });
            push_weighted(
                &mut residues,
                nonzero,
                pack_bits(left_bits).sub(selected_byte),
            );
            for bit in 0..8 {
                push_weighted(
                    &mut residues,
                    distinct,
                    bit_selectors[bit].mul(left_bits[bit].add(right_bits[bit]).sub(F::ONE)),
                );
                push_weighted(
                    &mut residues,
                    nonzero,
                    bit_selectors[bit].mul(left_bits[bit].sub(F::ONE)),
                );
            }

            let sum_io = fixed[TYPE_SUM_IO];
            let sum_conservation = fixed[TYPE_SUM_CONSERVATION];
            let sum_selector = sum_io.add(sum_conservation);
            let relation_carry_before = current[SCRATCH_RELATION_CARRY_BEFORE];
            let relation_carry_after = current[SCRATCH_RELATION_CARRY_AFTER];
            push_weighted(&mut residues, fixed[FIXED_SUM_FIRST], relation_carry_before);
            push_weighted(&mut residues, fixed[FIXED_SUM_LAST], relation_carry_after);
            push_weighted(
                &mut residues,
                fixed[FIXED_SUM_TRANSITION],
                next[SCRATCH_RELATION_CARRY_BEFORE].sub(relation_carry_after),
            );
            let relation_carry_bits = &current
                [SCRATCH_RELATION_CARRY_BITS_OFFSET..SCRATCH_RELATION_CARRY_BITS_OFFSET + 2];
            for bit in &current[SCRATCH_BYTE_BITS_OFFSET..SCRATCH_BYTE_BITS_OFFSET + 8] {
                push_boolean(&mut residues, sum_io, *bit);
            }
            for bit in relation_carry_bits {
                push_boolean(&mut residues, sum_io, *bit);
            }
            push_boolean(&mut residues, sum_io, relation_carry_before);
            push_weighted(
                &mut residues,
                sum_io,
                relation_carry_after.sub(pack_bits(relation_carry_bits)),
            );
            push_weighted(
                &mut residues,
                sum_io,
                pack_bits(&current[SCRATCH_BYTE_BITS_OFFSET..SCRATCH_BYTE_BITS_OFFSET + 8])
                    .sub(current[COPY_OFFSET + 2]),
            );
            push_weighted(
                &mut residues,
                sum_io,
                current[COPY_OFFSET]
                    .add(current[COPY_OFFSET + 1])
                    .add(relation_carry_before)
                    .sub(current[COPY_OFFSET + 2])
                    .sub(relation_carry_after.mul(F(256))),
            );
            push_weighted(
                &mut residues,
                sum_conservation,
                relation_carry_before
                    .mul(relation_carry_before.sub(F::ONE))
                    .mul(relation_carry_before.add(F::ONE)),
            );
            push_weighted(
                &mut residues,
                sum_conservation,
                relation_carry_after
                    .mul(relation_carry_after.sub(F::ONE))
                    .mul(relation_carry_after.add(F::ONE)),
            );
            push_weighted(
                &mut residues,
                sum_conservation,
                current[COPY_OFFSET]
                    .add(current[COPY_OFFSET + 2])
                    .add(relation_carry_before)
                    .sub(current[COPY_OFFSET + 1])
                    .sub(current[COPY_OFFSET + 3])
                    .sub(relation_carry_after.mul(F(256))),
            );
            // Keep the family selector consumed even if a future compiler emits no
            // sum rows; the fixed profile still has one exact residue shape.
            residues.push(sum_selector.mul(F::ZERO));

            let vm_header = fixed[TYPE_VM_HEADER];
            let vm_program = fixed[TYPE_VM_PROGRAM];
            let vm_previous = fixed[TYPE_VM_PREVIOUS];
            let vm_next = fixed[TYPE_VM_NEXT];
            let vm_common = vm_program.add(vm_previous).add(vm_next);
            let header = [b'I', b'P', b'N', b'1', 0, 1, 0, 0];
            for (cell, expected) in header.into_iter().enumerate() {
                push_weighted(
                    &mut residues,
                    vm_header,
                    current[COPY_OFFSET + cell].sub(F(u64::from(expected))),
                );
            }

            let opcodes =
                &current[SCRATCH_VM_OPCODE_SELECT_OFFSET..SCRATCH_VM_OPCODE_SELECT_OFFSET + 9];
            let destinations = &current
                [SCRATCH_VM_DESTINATION_SELECT_OFFSET..SCRATCH_VM_DESTINATION_SELECT_OFFSET + 8];
            let left_selectors =
                &current[SCRATCH_VM_LEFT_SELECT_OFFSET..SCRATCH_VM_LEFT_SELECT_OFFSET + 8];
            let right_selectors =
                &current[SCRATCH_VM_RIGHT_SELECT_OFFSET..SCRATCH_VM_RIGHT_SELECT_OFFSET + 8];
            for selectors in [opcodes, destinations, left_selectors, right_selectors] {
                for selector in selectors {
                    push_boolean(&mut residues, vm_common, *selector);
                }
                push_weighted(
                    &mut residues,
                    vm_common,
                    selectors.iter().copied().fold(F::ZERO, F::add).sub(F::ONE),
                );
            }
            let encoded_selector = |selectors: &[F]| {
                selectors
                    .iter()
                    .copied()
                    .enumerate()
                    .fold(F::ZERO, |sum, (index, selector)| {
                        sum.add(selector.mul(F(index as u64)))
                    })
            };
            push_weighted(
                &mut residues,
                vm_program,
                current[COPY_OFFSET].sub(encoded_selector(opcodes)),
            );
            push_weighted(
                &mut residues,
                vm_program,
                current[COPY_OFFSET + 1].sub(encoded_selector(destinations)),
            );
            push_weighted(
                &mut residues,
                vm_program,
                current[COPY_OFFSET + 2].sub(encoded_selector(left_selectors)),
            );
            push_weighted(
                &mut residues,
                vm_program,
                current[COPY_OFFSET + 3].sub(encoded_selector(right_selectors)),
            );
            for byte in 0..4 {
                push_weighted(
                    &mut residues,
                    vm_program,
                    current[COPY_OFFSET + 4 + byte]
                        .sub(current[SCRATCH_VM_IMMEDIATE_OFFSET + byte]),
                );
            }

            let destination = encoded_selector(destinations);
            let left_register = encoded_selector(left_selectors);
            let right_register = encoded_selector(right_selectors);
            let immediate = &current[SCRATCH_VM_IMMEDIATE_OFFSET..SCRATCH_VM_IMMEDIATE_OFFSET + 4];
            let immediate_zero = |residues: &mut Vec<F>, selector: F| {
                for value in immediate {
                    push_weighted(residues, selector, *value);
                }
            };
            let halt = opcodes[0];
            let move_immediate = opcodes[1];
            let move_register = opcodes[2];
            let add_checked = opcodes[3];
            let sub_checked = opcodes[4];
            let assert_equal = opcodes[5];
            let assert_less_equal = opcodes[6];
            let load_action = opcodes[7];
            let load_epoch = opcodes[8];
            let program_halt = vm_program.mul(halt);
            push_weighted(&mut residues, program_halt, destination);
            push_weighted(&mut residues, program_halt, left_register);
            push_weighted(&mut residues, program_halt, right_register);
            immediate_zero(&mut residues, program_halt);
            push_weighted(&mut residues, vm_program.mul(move_immediate), left_register);
            push_weighted(
                &mut residues,
                vm_program.mul(move_immediate),
                right_register,
            );
            push_weighted(&mut residues, vm_program.mul(move_register), right_register);
            immediate_zero(&mut residues, vm_program.mul(move_register));
            immediate_zero(&mut residues, vm_program.mul(add_checked.add(sub_checked)));
            push_weighted(
                &mut residues,
                vm_program.mul(assert_equal.add(assert_less_equal)),
                destination,
            );
            immediate_zero(
                &mut residues,
                vm_program.mul(assert_equal.add(assert_less_equal)),
            );
            push_weighted(&mut residues, vm_program.mul(load_action), left_register);
            push_weighted(&mut residues, vm_program.mul(load_action), right_register);
            for value in &immediate[..3] {
                push_weighted(&mut residues, vm_program.mul(load_action), *value);
            }
            push_boolean(&mut residues, vm_program.mul(load_action), immediate[3]);
            push_weighted(&mut residues, vm_program.mul(load_epoch), left_register);
            push_weighted(&mut residues, vm_program.mul(load_epoch), right_register);
            immediate_zero(&mut residues, vm_program.mul(load_epoch));

            let halted_before = current[SCRATCH_VM_HALTED_BEFORE];
            let halted_after = current[SCRATCH_VM_HALTED_AFTER];
            push_boolean(&mut residues, vm_common, halted_before);
            push_boolean(&mut residues, vm_common, halted_after);
            push_weighted(
                &mut residues,
                vm_program,
                halted_after
                    .sub(halted_before)
                    .sub(halt)
                    .add(halted_before.mul(halt)),
            );
            push_weighted(&mut residues, fixed[FIXED_VM_PROGRAM_FIRST], halted_before);
            push_weighted(
                &mut residues,
                fixed[FIXED_VM_PROGRAM_LAST],
                halted_after.sub(F::ONE),
            );
            push_weighted(
                &mut residues,
                vm_program,
                halted_before.mul(F::ONE.sub(halt)),
            );
            for column in SCRATCH_VM_OPCODE_SELECT_OFFSET..SCRATCH_VM_HALTED_AFTER + 1 {
                push_weighted(
                    &mut residues,
                    fixed[FIXED_VM_COMMON_TRANSITION],
                    next[column].sub(current[column]),
                );
            }
            push_weighted(
                &mut residues,
                fixed[FIXED_VM_INSTRUCTION_TRANSITION],
                next[SCRATCH_VM_HALTED_BEFORE].sub(halted_after),
            );

            let result = current[SCRATCH_VM_RESULT];
            let difference = current[SCRATCH_VM_DIFFERENCE];
            let result_bits =
                &current[SCRATCH_VM_RESULT_BITS_OFFSET..SCRATCH_VM_RESULT_BITS_OFFSET + 8];
            let difference_bits =
                &current[SCRATCH_VM_DIFFERENCE_BITS_OFFSET..SCRATCH_VM_DIFFERENCE_BITS_OFFSET + 8];
            for bit in result_bits.iter().chain(difference_bits) {
                push_boolean(&mut residues, vm_previous, *bit);
            }
            push_weighted(
                &mut residues,
                vm_previous,
                pack_bits(result_bits).sub(result),
            );
            push_weighted(
                &mut residues,
                vm_previous,
                pack_bits(difference_bits).sub(difference),
            );

            let selected_previous = |selectors: &[F]| {
                selectors
                    .iter()
                    .copied()
                    .enumerate()
                    .fold(F::ZERO, |sum, (register, selector)| {
                        sum.add(selector.mul(current[COPY_OFFSET + register]))
                    })
            };
            let selected_next = |selectors: &[F]| {
                selectors
                    .iter()
                    .copied()
                    .enumerate()
                    .fold(F::ZERO, |sum, (register, selector)| {
                        sum.add(selector.mul(next[COPY_OFFSET + register]))
                    })
            };
            let previous_left = selected_previous(left_selectors);
            let previous_right = selected_previous(right_selectors);
            let next_destination = selected_next(destinations);
            let writes = move_immediate
                .add(move_register)
                .add(add_checked)
                .add(sub_checked)
                .add(load_action)
                .add(load_epoch);
            for register in 0..8 {
                push_weighted(
                    &mut residues,
                    vm_previous,
                    F::ONE
                        .sub(writes.mul(destinations[register]))
                        .mul(next[COPY_OFFSET + register].sub(current[COPY_OFFSET + register])),
                );
            }
            push_weighted(
                &mut residues,
                vm_previous,
                writes.mul(next_destination.sub(result)),
            );

            let immediate_byte = fixed[FIXED_VM_BYTE_SELECTOR_OFFSET]
                .mul(immediate[3])
                .add(fixed[FIXED_VM_BYTE_SELECTOR_OFFSET + 1].mul(immediate[2]))
                .add(fixed[FIXED_VM_BYTE_SELECTOR_OFFSET + 2].mul(immediate[1]))
                .add(fixed[FIXED_VM_BYTE_SELECTOR_OFFSET + 3].mul(immediate[0]));
            push_weighted(
                &mut residues,
                vm_previous.mul(move_immediate),
                result.sub(immediate_byte),
            );
            push_weighted(
                &mut residues,
                vm_previous.mul(move_register),
                result.sub(previous_left),
            );
            push_weighted(
                &mut residues,
                vm_previous.mul(halt.add(assert_equal).add(assert_less_equal)),
                result,
            );
            let expected_action = F::ONE
                .sub(immediate[3])
                .mul(fixed[FIXED_VM_ACTION_LIMB_ZERO_BYTE])
                .add(immediate[3].mul(fixed[FIXED_VM_ACTION_LIMB_ONE_BYTE]));
            push_weighted(
                &mut residues,
                vm_previous.mul(load_action),
                result.sub(expected_action),
            );
            push_weighted(
                &mut residues,
                vm_previous.mul(load_epoch),
                result.sub(fixed[FIXED_VM_EXECUTION_EPOCH_BYTE]),
            );
            push_weighted(
                &mut residues,
                vm_previous.mul(assert_equal),
                previous_left.sub(previous_right),
            );

            let vm_carry_before = current[SCRATCH_VM_CARRY_BEFORE];
            let vm_carry_after = current[SCRATCH_VM_CARRY_AFTER];
            let arithmetic = add_checked.add(sub_checked).add(assert_less_equal);
            push_boolean(&mut residues, vm_previous.mul(arithmetic), vm_carry_before);
            push_boolean(&mut residues, vm_previous.mul(arithmetic), vm_carry_after);
            let non_arithmetic = F::ONE.sub(arithmetic);
            push_weighted(
                &mut residues,
                vm_previous.mul(non_arithmetic),
                vm_carry_before,
            );
            push_weighted(
                &mut residues,
                vm_previous.mul(non_arithmetic),
                vm_carry_after,
            );
            push_weighted(
                &mut residues,
                vm_previous.mul(F::ONE.sub(assert_less_equal)),
                difference,
            );
            push_weighted(
                &mut residues,
                vm_previous.mul(add_checked),
                previous_left
                    .add(previous_right)
                    .add(vm_carry_before)
                    .sub(result)
                    .sub(vm_carry_after.mul(F(256))),
            );
            push_weighted(
                &mut residues,
                vm_previous.mul(sub_checked),
                result
                    .add(previous_right)
                    .add(vm_carry_before)
                    .sub(previous_left)
                    .sub(vm_carry_after.mul(F(256))),
            );
            push_weighted(
                &mut residues,
                vm_previous.mul(assert_less_equal),
                difference
                    .add(previous_left)
                    .add(vm_carry_before)
                    .sub(previous_right)
                    .sub(vm_carry_after.mul(F(256))),
            );
            let vm_byte_zero = fixed[FIXED_VM_BYTE_SELECTOR_OFFSET];
            let vm_byte_last = fixed[FIXED_VM_BYTE_SELECTOR_OFFSET + 15];
            push_weighted(
                &mut residues,
                vm_previous.mul(vm_byte_zero),
                vm_carry_before,
            );
            push_weighted(&mut residues, vm_previous.mul(vm_byte_last), vm_carry_after);

            residues.push(F::ONE.sub(vm_next).mul(bridge));
            push_boolean(&mut residues, vm_next, bridge);
            push_weighted(&mut residues, vm_previous, next_bridge.sub(vm_carry_after));
            push_weighted(
                &mut residues,
                vm_next.mul(F::ONE.sub(vm_byte_last)),
                next[SCRATCH_VM_CARRY_BEFORE].sub(bridge),
            );
            push_weighted(&mut residues, vm_next.mul(vm_byte_last), bridge);

            Ok(residues)
        }
    };
}

pub(crate) use define_note_profile_constraint_residues_v1;

/// Deterministic affine-line audits for declared AIR polynomial degrees.
///
/// This test-only helper varies every evaluator input independently along
/// random affine lines and computes finite differences over the Goldilocks
/// field.  A polynomial of declared degree `d` must have an identically zero
/// `(d + 1)`st difference on every sampled line.  Callers separately assert
/// that degree `d` is actually observed, preventing a stale overstatement as
/// well as an unsound understatement.
#[cfg(test)]
pub(crate) mod degree_audit {
    use core::fmt::Debug;

    use rand::{RngCore as _, SeedableRng as _, rngs::StdRng};

    use super::F;

    fn random_field_v1(rng: &mut StdRng) -> F {
        F::reduce(u128::from(rng.next_u64()))
    }

    fn random_nonzero_field_v1(rng: &mut StdRng) -> F {
        let value = random_field_v1(rng);
        if value == F::ZERO { F::ONE } else { value }
    }

    fn affine_vector_v1(origin: &[F], direction: &[F], point: F) -> Vec<F> {
        origin
            .iter()
            .copied()
            .zip(direction.iter().copied())
            .map(|(origin, direction)| origin.add(direction.mul(point)))
            .collect()
    }

    /// Measure and enforce the maximum total degree of a residue evaluator.
    pub(crate) fn measured_maximum_affine_degree_v1<E>(
        seed: [u8; 32],
        widths: [usize; 5],
        trial_count: usize,
        declared_maximum_degree: u8,
        mut evaluate: impl FnMut(&[F], &[F], &[F], &[F], &[F]) -> Result<Vec<F>, E>,
    ) -> usize
    where
        E: Debug,
    {
        assert!(trial_count > 0, "degree audit requires at least one trial");
        assert!(
            declared_maximum_degree > 0,
            "degree audit requires a positive declared degree"
        );
        let mut rng = StdRng::from_seed(seed);
        let mut measured_maximum = 0;
        let terminal_order = usize::from(declared_maximum_degree) + 1;

        for trial in 0..trial_count {
            let origins = widths.map(|width| {
                (0..width)
                    .map(|_| random_field_v1(&mut rng))
                    .collect::<Vec<_>>()
            });
            let directions = widths.map(|width| {
                (0..width)
                    .map(|_| random_nonzero_field_v1(&mut rng))
                    .collect::<Vec<_>>()
            });
            let mut differences = (0..=terminal_order)
                .map(|point| {
                    let point = F(u64::try_from(point).expect("small degree-audit point fits u64"));
                    let arguments: [Vec<F>; 5] = core::array::from_fn(|index| {
                        affine_vector_v1(&origins[index], &directions[index], point)
                    });
                    evaluate(
                        &arguments[0],
                        &arguments[1],
                        &arguments[2],
                        &arguments[3],
                        &arguments[4],
                    )
                    .unwrap_or_else(|error| {
                        panic!("degree-audit evaluator failed in trial {trial}: {error:?}")
                    })
                })
                .collect::<Vec<_>>();
            let residue_count = differences
                .first()
                .map(Vec::len)
                .expect("degree audit has evaluation points");
            assert!(residue_count > 0, "degree audit requires residues");
            assert!(
                differences
                    .iter()
                    .all(|residues| residues.len() == residue_count),
                "degree-audit residue width changed within trial {trial}"
            );

            for order in 1..=terminal_order {
                differences = differences
                    .windows(2)
                    .map(|pair| {
                        pair[1]
                            .iter()
                            .copied()
                            .zip(pair[0].iter().copied())
                            .map(|(after, before)| after.sub(before))
                            .collect::<Vec<_>>()
                    })
                    .collect();
                let any_nonzero = differences
                    .iter()
                    .flatten()
                    .any(|residue| *residue != F::ZERO);
                if any_nonzero {
                    measured_maximum = measured_maximum.max(order);
                }
                if order == terminal_order {
                    assert!(
                        !any_nonzero,
                        "trial {trial} has nonzero order-{terminal_order} finite difference; \
                         declared maximum degree is {declared_maximum_degree}"
                    );
                }
            }
        }

        measured_maximum
    }
}

#[cfg(test)]
mod tests {
    use std::sync::OnceLock;

    use super::*;
    use rand::{RngCore, SeedableRng as _, rngs::StdRng};

    const MOCK_PROFILE_DESCRIPTOR_V1: &[u8] = b"proof-managed-note-mock-relation-v1:wire=PMN1-v1:trace=2^12:base=8:profile-aux=0:profile-fixed=0:profile-constraints=1:constraint-degree=2:max-proof=4194304";
    const MOCK_TRACE_LOG2_V1: u8 = 12;

    const MOCK_DOMAINS_V1: aggregate::AggregateStarkDomainsV1 =
        aggregate::AggregateStarkDomainsV1 {
            base_leaf: b"proof-managed-note-mock-base-leaf-v1",
            base_node: b"proof-managed-note-mock-base-node-v1",
            aux_leaf: b"proof-managed-note-mock-aux-leaf-v1",
            aux_node: b"proof-managed-note-mock-aux-node-v1",
            composition_leaf: b"proof-managed-note-mock-composition-leaf-v1",
            composition_node: b"proof-managed-note-mock-composition-node-v1",
            fri_leaf: b"proof-managed-note-mock-fri-leaf-v1",
            fri_node: b"proof-managed-note-mock-fri-node-v1",
            layout_label: b"proof-managed-note-mock-layout-label-v1",
            base_root_label: b"proof-managed-note-mock-base-root-label-v1",
            aux_root_label: b"proof-managed-note-mock-aux-root-label-v1",
            composition_root_label: b"proof-managed-note-mock-composition-root-label-v1",
            fri_root_label: b"proof-managed-note-mock-fri-root-label-v1",
            fri_beta_label: b"proof-managed-note-mock-fri-beta-label-v1",
            query_seed: b"proof-managed-note-mock-query-seed-v1",
        };

    fn mock_parameters_v1() -> aggregate::AggregateStarkParametersV1 {
        aggregate::AggregateStarkParametersV1 {
            proof_magic: *b"PMN1",
            proof_version: 1,
            security_lanes: PROOF_MANAGED_NOTE_SECURITY_LANES_V1,
            query_count: PROOF_MANAGED_NOTE_QUERY_COUNT_V1,
            blowup_log2: PROOF_MANAGED_NOTE_BLOWUP_LOG2_V1,
            terminal_log2: PROOF_MANAGED_NOTE_TERMINAL_LOG2_V1,
            terminal_degree_bound: PROOF_MANAGED_NOTE_TERMINAL_DEGREE_BOUND_V1,
            composition_degree_chunks: PROOF_MANAGED_NOTE_COMPOSITION_DEGREE_CHUNKS_V1,
            minimum_trace_log2: MOCK_TRACE_LOG2_V1,
            maximum_trace_log2: MOCK_TRACE_LOG2_V1,
            maximum_trace_groups: 1,
            maximum_segment_instances: 1,
            maximum_base_columns_per_instance: NOTE_COPY_WIDTH_V1,
            maximum_aux_columns_per_instance: NOTE_COPY_AUX_WIDTH_V1,
            maximum_proof_bytes: 4 * 1024 * 1024,
        }
    }

    #[derive(Clone)]
    struct MockAdapterV1 {
        parameters: aggregate::AggregateStarkParametersV1,
        maximum_constraint_degree: u8,
        profile_digest: [u8; 32],
        public_digest: [u8; 32],
        corrupt_schedule: bool,
    }

    impl Default for MockAdapterV1 {
        fn default() -> Self {
            Self {
                parameters: mock_parameters_v1(),
                maximum_constraint_degree: NOTE_COPY_CONSTRAINT_DEGREE_V1,
                profile_digest: proof_managed_note_stark_profile_digest_v1(
                    MOCK_PROFILE_DESCRIPTOR_V1,
                ),
                public_digest: [0x24; 32],
                corrupt_schedule: false,
            }
        }
    }

    impl ProofManagedNoteStarkAdapterV1 for MockAdapterV1 {
        type ProfileChallenges = ();

        fn protocol_v1(&self) -> ProofManagedNoteStarkProtocolV1 {
            ProofManagedNoteStarkProtocolV1 {
                parameters: self.parameters,
                domains: MOCK_DOMAINS_V1,
                maximum_constraint_degree: self.maximum_constraint_degree,
                profile_digest: self.profile_digest,
                profile_binding_label: b"proof-managed-note-mock-profile-binding-v1",
                profile_descriptor: MOCK_PROFILE_DESCRIPTOR_V1,
                relation_layout_domain: b"proof-managed-note-mock-relation-layout-v1",
            }
        }

        fn public_input_digest_v1(&self) -> Result<[u8; 32], ProofManagedNoteStarkErrorV1> {
            Ok(self.public_digest)
        }

        fn trace_log2_v1(&self) -> u8 {
            MOCK_TRACE_LOG2_V1
        }

        fn base_width_v1(&self) -> usize {
            NOTE_COPY_WIDTH_V1
        }

        fn profile_aux_width_v1(&self) -> usize {
            0
        }

        fn profile_fixed_width_v1(&self) -> usize {
            0
        }

        fn profile_constraint_count_v1(&self) -> usize {
            1
        }

        fn copy_schedule_v1(&self) -> Result<NoteCopyScheduleV1, ProofManagedNoteStarkErrorV1> {
            let trace_size = 1_usize << self.trace_log2_v1();
            let policies = vec![[NoteCopyCellPolicyV1::Variable; NOTE_COPY_WIDTH_V1]; trace_size];
            let mut sigma = vec![[0_u32; NOTE_COPY_WIDTH_V1]; trace_size];
            for row in 0..trace_size {
                for column in 0..NOTE_COPY_WIDTH_V1 {
                    let next_row = (row + 1) % trace_size;
                    sigma[row][column] = u32::try_from(next_row * NOTE_COPY_WIDTH_V1 + column + 1)
                        .map_err(|_| ProofManagedNoteStarkErrorV1::Resource)?;
                }
            }
            if self.corrupt_schedule {
                sigma[0][0] = sigma[0][1];
            }
            Ok(NoteCopyScheduleV1 { policies, sigma })
        }

        fn profile_fixed_columns_v1(&self) -> Result<Vec<Vec<F>>, ProofManagedNoteStarkErrorV1> {
            Ok(Vec::new())
        }

        fn derive_profile_challenges_v1(
            &self,
            _transcript: &mut TransparentTranscriptV1,
            _copy_challenges: NoteCopyChallengesV1,
        ) -> Result<Self::ProfileChallenges, ProofManagedNoteStarkErrorV1> {
            Ok(())
        }

        fn build_profile_aux_columns_v1(
            &self,
            _base_columns: &[Vec<F>],
            _copy_aux_columns: &[Vec<F>],
            _fixed_columns: &[Vec<F>],
            _copy_challenges: NoteCopyChallengesV1,
            _profile_challenges: &Self::ProfileChallenges,
        ) -> Result<Vec<Vec<F>>, ProofManagedNoteStarkErrorV1> {
            Ok(Vec::new())
        }

        fn profile_constraint_residues_v1(
            &self,
            current_base: &[F],
            _next_base: &[F],
            _current_aux: &[F],
            _next_aux: &[F],
            _fixed: &[F],
            _copy_challenges: NoteCopyChallengesV1,
            _profile_challenges: &Self::ProfileChallenges,
        ) -> Result<Vec<F>, ProofManagedNoteStarkErrorV1> {
            Ok(vec![
                *current_base
                    .first()
                    .ok_or(ProofManagedNoteStarkErrorV1::InvalidTrace)?,
            ])
        }
    }

    fn mock_base_columns_v1() -> Vec<Vec<F>> {
        (0..NOTE_COPY_WIDTH_V1)
            .map(|column| vec![F(column as u64); 1 << MOCK_TRACE_LOG2_V1])
            .collect()
    }

    fn proof_fixture_v1() -> &'static (MockAdapterV1, Vec<Vec<F>>, Vec<u8>) {
        static FIXTURE: OnceLock<(MockAdapterV1, Vec<Vec<F>>, Vec<u8>)> = OnceLock::new();
        FIXTURE.get_or_init(|| {
            let adapter = MockAdapterV1::default();
            let base = mock_base_columns_v1();
            let mut rng = StdRng::from_seed([0xA5; 32]);
            let proof = prove_proof_managed_note_stark_v1_with_rng(&adapter, &base, &mut rng)
                .expect("canonical mock proof");
            (adapter, base, proof)
        })
    }

    struct MaxValueRng;

    impl RngCore for MaxValueRng {
        fn next_u32(&mut self) -> u32 {
            u32::MAX
        }

        fn next_u64(&mut self) -> u64 {
            u64::MAX
        }

        fn fill_bytes(&mut self, destination: &mut [u8]) {
            destination.fill(0xFF);
        }
    }

    #[test]
    fn shared_geometry_descriptor_and_digest_match_every_driver_constant() {
        let expected = format!(
            "proof-managed-note-stark-geometry-v1:proof={}:base-field=goldilocks:challenge-field=goldilocks-fp4:merkle=sha256:transcript=sha256:copy-width={}:copy-lanes={}:copy-aux-width={}:copy-fixed-width={}:copy-constraints={}:copy-constraint-degree={}:security-lanes={}:queries={}:lde-blowup={}:composition-degree-chunks={}:deep-points={}:deep-openings=base-current,base-next,aux-current,aux-next,composition:deep-mixes=independent:max-native-trace-log2={}:trace-mask-degree={}:trace-mask-coefficients={}:max-constraint-degree={}:fri-terminal={}:fri-degree={}:fri-input=deep-ali:fri-theorem=affine-batched-theorem2:l-minus-one=3/2:batching-m={}:rho={}/{}:affine-arities={},{},{}:extension-field-lower-bound-bits={}:query-error-bits={}:commitment-error-bits-min={}:target-soundness-bits={}:grinding={}-nonadditive:codec=fixed-shape-big-endian",
            std::str::from_utf8(PROOF_MANAGED_NOTE_STARK_SUITE_V1).expect("ASCII suite"),
            NOTE_COPY_WIDTH_V1,
            NOTE_COPY_LANES_V1,
            NOTE_COPY_AUX_WIDTH_V1,
            NOTE_COPY_FIXED_WIDTH_V1,
            NOTE_COPY_CONSTRAINT_COUNT_V1,
            NOTE_COPY_CONSTRAINT_DEGREE_V1,
            PROOF_MANAGED_NOTE_SECURITY_LANES_V1,
            PROOF_MANAGED_NOTE_QUERY_COUNT_V1,
            1_usize << PROOF_MANAGED_NOTE_BLOWUP_LOG2_V1,
            PROOF_MANAGED_NOTE_COMPOSITION_DEGREE_CHUNKS_V1,
            PROOF_MANAGED_NOTE_DEEP_QUERY_COUNT_V1,
            PROOF_MANAGED_NOTE_MAX_NATIVE_TRACE_LOG2_V1,
            PROOF_MANAGED_NOTE_MASK_DEGREE_V1,
            PROOF_MANAGED_NOTE_MASK_DEGREE_V1 + 1,
            PROOF_MANAGED_NOTE_MAX_CONSTRAINT_DEGREE_V1,
            1_usize << PROOF_MANAGED_NOTE_TERMINAL_LOG2_V1,
            PROOF_MANAGED_NOTE_TERMINAL_DEGREE_BOUND_V1,
            PROOF_MANAGED_NOTE_FRI_BATCHING_PARAMETER_M_V1,
            PROOF_MANAGED_NOTE_FRI_RATE_NUMERATOR_V1,
            PROOF_MANAGED_NOTE_FRI_RATE_DENOMINATOR_V1,
            PROOF_MANAGED_NOTE_FRI_AFFINE_ARITIES_V1[0],
            PROOF_MANAGED_NOTE_FRI_AFFINE_ARITIES_V1[1],
            PROOF_MANAGED_NOTE_FRI_AFFINE_ARITIES_V1[2],
            PROOF_MANAGED_NOTE_EXTENSION_FIELD_LOWER_BOUND_BITS_V1,
            PROOF_MANAGED_NOTE_FRI_QUERY_ERROR_BITS_V1,
            PROOF_MANAGED_NOTE_FRI_COMMITMENT_ERROR_BITS_MIN_V1,
            PROOF_MANAGED_NOTE_TARGET_SOUNDNESS_BITS_V1,
            PROOF_MANAGED_NOTE_GRINDING_BITS_V1,
        );
        assert_eq!(
            PROOF_MANAGED_NOTE_STARK_GEOMETRY_DESCRIPTOR_V1,
            expected.as_bytes()
        );
        assert_eq!(
            <[u8; 32]>::from(Sha256::digest(
                PROOF_MANAGED_NOTE_STARK_GEOMETRY_DESCRIPTOR_V1
            )),
            PROOF_MANAGED_NOTE_STARK_GEOMETRY_DIGEST_V1
        );
        assert_ne!(
            proof_managed_note_stark_profile_digest_v1(MOCK_PROFILE_DESCRIPTOR_V1),
            <[u8; 32]>::from(Sha256::digest(MOCK_PROFILE_DESCRIPTOR_V1)),
            "the canonical profile digest must frame the shared geometry before the relation"
        );
    }

    #[test]
    fn affine_batched_fri_certificate_meets_the_release_soundness_floor() {
        let mock_bound =
            validate_note_fri_soundness_v1(mock_parameters_v1()).expect("mock soundness");
        assert_eq!(
            mock_bound,
            aggregate::AggregateFriTheorem2BoundV1 {
                query_error_bits: PROOF_MANAGED_NOTE_FRI_QUERY_ERROR_BITS_V1,
                commitment_error_bits: 195,
            }
        );

        let mut maximum_release_parameters = mock_parameters_v1();
        maximum_release_parameters.minimum_trace_log2 = PROOF_MANAGED_NOTE_MAX_NATIVE_TRACE_LOG2_V1;
        maximum_release_parameters.maximum_trace_log2 = PROOF_MANAGED_NOTE_MAX_NATIVE_TRACE_LOG2_V1;
        assert_eq!(
            validate_note_fri_soundness_v1(maximum_release_parameters)
                .expect("maximum release soundness"),
            aggregate::AggregateFriTheorem2BoundV1 {
                query_error_bits: PROOF_MANAGED_NOTE_FRI_QUERY_ERROR_BITS_V1,
                commitment_error_bits: PROOF_MANAGED_NOTE_FRI_COMMITMENT_ERROR_BITS_MIN_V1,
            }
        );
    }

    #[test]
    fn materialized_deep_codeword_matches_the_opened_row_verifier() {
        // This is the smallest native domain that satisfies the release
        // geometry's Protocol-2 FRI-mask dimension. A smaller trace would make
        // the fixture invalid before reaching the DEEP differential check.
        const DIFFERENTIAL_TRACE_LOG2_V1: u8 = 9;
        let mut parameters = mock_parameters_v1();
        parameters.minimum_trace_log2 = DIFFERENTIAL_TRACE_LOG2_V1;
        parameters.maximum_trace_log2 = DIFFERENTIAL_TRACE_LOG2_V1;
        parameters.maximum_base_columns_per_instance = 2;
        parameters.maximum_aux_columns_per_instance = 1;
        let layout = aggregate::AggregateProofLayoutV1::new(
            parameters,
            vec![aggregate::AggregateTraceGroupLayoutV1 {
                native_trace_log2: DIFFERENTIAL_TRACE_LOG2_V1,
                segment_instances: 1,
                base_width: 2,
                aux_width: 1,
            }],
        )
        .expect("small DEEP layout");
        let rows = layout.common_lde_size();
        let base_lde = vec![
            (0..rows)
                .map(|index| F(u64::try_from(index + 3).expect("small row")))
                .collect::<Vec<_>>(),
            (0..rows)
                .map(|index| F(u64::try_from(index * 7 + 11).expect("small affine evaluation")))
                .collect::<Vec<_>>(),
        ];
        let aux_lde = vec![
            (0..rows)
                .map(|index| F(u64::try_from(index * 13 + 17).expect("small affine evaluation")))
                .collect::<Vec<_>>(),
        ];
        let compositions = vec![
            (0..parameters.composition_degree_chunks)
                .map(|chunk| {
                    (0..rows)
                        .map(|index| {
                            E::from_base(F(u64::try_from(index * (chunk + 3) + chunk + 19)
                                .expect("small composition evaluation")))
                        })
                        .collect::<Vec<_>>()
                })
                .collect::<Vec<_>>(),
        ];
        let base_tree = aggregate::row_tree_v1(
            MOCK_DOMAINS_V1.base_leaf,
            MOCK_DOMAINS_V1.base_node,
            0,
            &base_lde,
            rows,
        )
        .expect("base tree");
        let aux_tree = aggregate::row_tree_v1(
            MOCK_DOMAINS_V1.aux_leaf,
            MOCK_DOMAINS_V1.aux_node,
            0,
            &aux_lde,
            rows,
        )
        .expect("aux tree");
        let materials = vec![aggregate::AggregateTraceGroupMaterialV1 {
            base_lde,
            aux_lde,
            base_tree,
            aux_tree,
        }];
        let deep_point = E::ZERO;
        assert!(
            aggregate::deep_point_is_admissible_v1(deep_point, parameters, &layout)
                .expect("DEEP admissibility")
        );
        let deep = aggregate::build_materialized_deep_proof_v1(
            &materials,
            &compositions,
            parameters,
            &layout,
            deep_point,
        )
        .expect("materialized DEEP proof");
        let mix = aggregate::AggregateDeepLaneMixV1 {
            trace_groups: vec![aggregate::AggregateDeepTraceGroupMixV1 {
                base_current: vec![E::from_base(F(23)), E::from_base(F(29))],
                base_next: vec![E::from_base(F(31)), E::from_base(F(37))],
                aux_current: vec![E::from_base(F(41))],
                aux_next: vec![E::from_base(F(43))],
            }],
            composition: vec![
                E::from_base(F(47)),
                E::from_base(F(53)),
                E::from_base(F(59)),
                E::from_base(F(61)),
            ],
        };
        aggregate::validate_deep_lane_mixes_v1(core::slice::from_ref(&mix), parameters, &layout)
            .expect("DEEP mix");
        let codeword = mixed_deep_fri_base_v1(
            &materials[0].base_lde,
            &materials[0].aux_lde,
            &compositions[0],
            &deep,
            deep_point,
            &mix,
            0,
            parameters,
            &layout,
        )
        .expect("DEEP codeword");
        let deep_trace = aggregate::canonical_deep_trace_groups_v1(&deep, parameters, &layout)
            .expect("canonical DEEP trace");
        let deep_composition = aggregate::canonical_fp4_fields_v1(
            &deep.composition_values[0],
            parameters.composition_degree_chunks,
        )
        .expect("canonical DEEP composition");
        let stride = layout.trace_groups()[0]
            .next_stride(layout.common_lde_log2())
            .expect("next stride");
        let lde_root = goldilocks_primitive_root_v1(layout.common_lde_log2()).expect("LDE root");
        for index in [0, 1, 17, rows - 1] {
            let next = (index + stride) % rows;
            let opened = aggregate::AggregateOpenedTraceGroupV1 {
                base_current: row_at_columns_v1(&materials[0].base_lde, index)
                    .expect("base current"),
                base_next: row_at_columns_v1(&materials[0].base_lde, next).expect("base next"),
                aux_current: row_at_columns_v1(&materials[0].aux_lde, index).expect("aux current"),
                aux_next: row_at_columns_v1(&materials[0].aux_lde, next).expect("aux next"),
            };
            let composition_at_index = compositions[0]
                .iter()
                .map(|chunk| chunk[index])
                .collect::<Vec<_>>();
            let query_point =
                E::from_base(F(GOLDILOCKS_GENERATOR_V1).mul(lde_root.pow(index as u128)));
            let expected = aggregate::deep_ali_mixed_opening_v1(
                query_point,
                deep_point,
                &layout,
                core::slice::from_ref(&opened),
                &deep_trace,
                &composition_at_index,
                &deep_composition,
                &mix,
            )
            .expect("opened-row DEEP quotient");
            assert_eq!(codeword[index], expected, "row {index}");
        }
    }

    #[test]
    fn replayed_native_masks_match_materialized_lde_at_both_deep_points() {
        // Keep this fixture inside the same closed FRI geometry used by the
        // materialized-DEEP differential test above.
        let trace_log2 = 9;
        let lde_log2 = trace_log2 + PROOF_MANAGED_NOTE_BLOWUP_LOG2_V1;
        let trace_size = 1_usize << trace_log2;
        let columns = vec![
            (0..trace_size)
                .map(|index| F(u64::try_from(index * 5 + 7).expect("small native trace")))
                .collect::<Vec<_>>(),
            (0..trace_size)
                .map(|index| F(u64::try_from(index * 11 + 13).expect("small native trace")))
                .collect::<Vec<_>>(),
        ];
        let mut rng = StdRng::from_seed([0xD4; 32]);
        let (lde, masks) =
            masked_lde_columns_v1(&columns, trace_log2, lde_log2, &mut rng).expect("masked LDE");
        let deep_point = E::canonical([7, 3, 1, 0]).expect("canonical extension-field DEEP point");
        let mut parameters = mock_parameters_v1();
        parameters.minimum_trace_log2 = trace_log2;
        parameters.maximum_trace_log2 = trace_log2;
        parameters.maximum_base_columns_per_instance = columns.len();
        parameters.maximum_aux_columns_per_instance = 1;
        let layout = aggregate::AggregateProofLayoutV1::new(
            parameters,
            vec![aggregate::AggregateTraceGroupLayoutV1 {
                native_trace_log2: trace_log2,
                segment_instances: 1,
                base_width: columns.len(),
                aux_width: 1,
            }],
        )
        .expect("mask differential layout");
        assert!(
            aggregate::deep_point_is_admissible_v1(deep_point, parameters, &layout)
                .expect("DEEP admissibility")
        );
        let (current, next) =
            evaluate_masked_native_columns_at_deep_v1(&columns, &masks, trace_log2, deep_point)
                .expect("replayed native masks");
        let native_root = goldilocks_primitive_root_v1(trace_log2).expect("native root");
        let next_point = deep_point.mul_base(native_root);
        for (column_index, codeword) in lde.iter().enumerate() {
            let materialized = aggregate::evaluate_base_coset_polynomial_at_fp4_points_v1(
                codeword,
                lde_log2,
                &[deep_point, next_point],
            )
            .expect("materialized LDE interpolation");
            assert_eq!(current[column_index], materialized[0]);
            assert_eq!(next[column_index], materialized[1]);
        }
    }

    #[test]
    fn copy_schedule_and_residues_are_exact() {
        let adapter = MockAdapterV1::default();
        let prepared = prepare_note_profile_v1(&adapter).expect("profile");
        let mut transcript =
            new_note_transcript_v1(&prepared, &adapter.public_digest).expect("transcript");
        let dummy_groups = [aggregate::AggregateTraceGroupProofV1 {
            base_root: [7; 32],
            aux_root: [0; 32],
            base_frontier: Vec::new(),
            aux_frontier: Vec::new(),
        }];
        aggregate::absorb_base_roots_v1(&mut transcript, prepared.protocol.domains, &dummy_groups)
            .expect("base root");
        let challenges = derive_note_copy_challenges_v1(&mut transcript).expect("challenges");
        assert_eq!(challenges.lanes.len(), NOTE_COPY_LANES_V1);
        assert_ne!(challenges.lanes[0], challenges.lanes[1]);
        let base = mock_base_columns_v1();
        let aux = build_note_copy_aux_columns_v1(
            &base,
            &prepared.fixed_columns,
            challenges,
            prepared.trace_size,
        )
        .expect("copy aux");
        for row in 0..prepared.trace_size {
            let next = (row + 1) % prepared.trace_size;
            let residues = note_copy_constraint_residues_v1(
                &row_at_columns_v1(&base, row).expect("base row"),
                &row_at_columns_v1(&aux, row).expect("aux row"),
                &row_at_columns_v1(&aux, next).expect("next aux row"),
                &row_at_columns_v1(&prepared.fixed_columns, row).expect("fixed row"),
                challenges,
            )
            .expect("residues");
            assert_eq!(residues.len(), NOTE_COPY_CONSTRAINT_COUNT_V1);
            assert!(residues.iter().all(|value| *value == F::ZERO));
        }

        let mut changed_aux = aux.clone();
        changed_aux[0][3] = changed_aux[0][3].add(F::ONE);
        let residues = note_copy_constraint_residues_v1(
            &row_at_columns_v1(&base, 3).expect("base row"),
            &row_at_columns_v1(&changed_aux, 3).expect("aux row"),
            &row_at_columns_v1(&changed_aux, 4).expect("next aux row"),
            &row_at_columns_v1(&prepared.fixed_columns, 3).expect("fixed row"),
            challenges,
        )
        .expect("mutated residues");
        assert!(residues.iter().any(|value| *value != F::ZERO));
    }

    #[test]
    fn copy_dual_products_are_total_at_zero_factors_and_reject_a_bad_multiset() {
        let adapter = MockAdapterV1::default();
        let prepared = prepare_note_profile_v1(&adapter).expect("profile");
        let base = mock_base_columns_v1();
        let beta = F(3);
        let identity = prepared.fixed_columns[COPY_FIXED_IDENTITY_OFFSET][0];
        let collision = NoteCopyChallengesV1 {
            lanes: [
                NoteCopyLaneChallengesV1 {
                    beta,
                    gamma: F::ZERO.sub(base[0][0].add(beta.mul(identity))),
                },
                NoteCopyLaneChallengesV1 {
                    beta: F(7),
                    gamma: F(11),
                },
                NoteCopyLaneChallengesV1 {
                    beta: F(13),
                    gamma: F(17),
                },
            ],
        };
        let aux = build_note_copy_aux_columns_v1(
            &base,
            &prepared.fixed_columns,
            collision,
            prepared.trace_size,
        )
        .expect("a zero product factor must not make the honest prover abort");
        for row in 0..prepared.trace_size {
            let next = (row + 1) % prepared.trace_size;
            let residues = note_copy_constraint_residues_v1(
                &row_at_columns_v1(&base, row).expect("base row"),
                &row_at_columns_v1(&aux, row).expect("aux row"),
                &row_at_columns_v1(&aux, next).expect("next aux row"),
                &row_at_columns_v1(&prepared.fixed_columns, row).expect("fixed row"),
                collision,
            )
            .expect("residues");
            assert!(residues.iter().all(|value| *value == F::ZERO));
        }

        let mut malformed_fixed = prepared.fixed_columns.clone();
        let zero_denominator_row = prepared.trace_size - 1;
        malformed_fixed[COPY_FIXED_SIGMA_OFFSET][zero_denominator_row] =
            malformed_fixed[COPY_FIXED_SIGMA_OFFSET][zero_denominator_row].add(F::ONE);
        assert_eq!(
            build_note_copy_aux_columns_v1(&base, &malformed_fixed, collision, prepared.trace_size,),
            Err(ProofManagedNoteStarkErrorV1::Copy),
        );
    }

    #[test]
    fn copy_chip_declared_degree_matches_affine_finite_differences() {
        let challenges = NoteCopyChallengesV1 {
            lanes: [
                NoteCopyLaneChallengesV1 {
                    beta: F(3),
                    gamma: F(5),
                },
                NoteCopyLaneChallengesV1 {
                    beta: F(7),
                    gamma: F(11),
                },
                NoteCopyLaneChallengesV1 {
                    beta: F(13),
                    gamma: F(17),
                },
            ],
        };
        let measured = degree_audit::measured_maximum_affine_degree_v1(
            [0xC2; 32],
            [
                NOTE_COPY_WIDTH_V1,
                NOTE_COPY_WIDTH_V1,
                NOTE_COPY_AUX_WIDTH_V1,
                NOTE_COPY_AUX_WIDTH_V1,
                NOTE_COPY_FIXED_WIDTH_V1,
            ],
            21,
            NOTE_COPY_CONSTRAINT_DEGREE_V1,
            |current_base, _next_base, current_aux, next_aux, fixed| {
                note_copy_constraint_residues_v1(
                    current_base,
                    current_aux,
                    next_aux,
                    fixed,
                    challenges,
                )
            },
        );
        assert_eq!(
            measured,
            usize::from(NOTE_COPY_CONSTRAINT_DEGREE_V1),
            "the shared copy chip's declared maximum degree must be exact"
        );
    }

    #[test]
    fn malformed_schedules_and_non_bytes_fail_closed() {
        let mut duplicate = MockAdapterV1::default();
        duplicate.corrupt_schedule = true;
        assert!(matches!(
            prepare_note_profile_v1(&duplicate),
            Err(ProofManagedNoteStarkErrorV1::Copy)
        ));

        let adapter = MockAdapterV1::default();
        let prepared = prepare_note_profile_v1(&adapter).expect("profile");
        let mut transcript =
            new_note_transcript_v1(&prepared, &adapter.public_digest).expect("transcript");
        let groups = [aggregate::AggregateTraceGroupProofV1 {
            base_root: [9; 32],
            aux_root: [0; 32],
            base_frontier: Vec::new(),
            aux_frontier: Vec::new(),
        }];
        aggregate::absorb_base_roots_v1(&mut transcript, prepared.protocol.domains, &groups)
            .expect("base root");
        let challenges = derive_note_copy_challenges_v1(&mut transcript).expect("challenges");
        let mut non_byte = mock_base_columns_v1();
        non_byte[2][7] = F(256);
        assert!(matches!(
            build_note_copy_aux_columns_v1(
                &non_byte,
                &prepared.fixed_columns,
                challenges,
                prepared.trace_size,
            ),
            Err(ProofManagedNoteStarkErrorV1::Copy)
        ));
    }

    #[test]
    fn canonical_proof_roundtrips_and_is_statement_bound() {
        let (adapter, _base, proof) = proof_fixture_v1();
        verify_proof_managed_note_stark_v1(adapter, proof).expect("canonical proof verifies");
        assert_eq!(&proof[..4], b"PMN1");
        assert!(proof.len() < adapter.parameters.maximum_proof_bytes);

        let digest: [u8; 32] = Sha256::digest(proof).into();
        assert_ne!(digest, [0; 32]);

        let mut wrong_public = adapter.clone();
        wrong_public.public_digest[0] ^= 1;
        assert!(verify_proof_managed_note_stark_v1(&wrong_public, proof).is_err());

        let mut wrong_profile = adapter.clone();
        wrong_profile.profile_digest[0] ^= 1;
        assert!(verify_proof_managed_note_stark_v1(&wrong_profile, proof).is_err());
    }

    #[test]
    fn exact_wire_and_committed_values_reject_adversarial_mutations() {
        let (adapter, _base, proof) = proof_fixture_v1();
        assert!(verify_proof_managed_note_stark_v1(adapter, &[]).is_err());
        for length in [1, 4, 7, proof.len() / 4, proof.len() / 2, proof.len() - 1] {
            assert!(verify_proof_managed_note_stark_v1(adapter, &proof[..length]).is_err());
        }
        let mut trailing = proof.to_vec();
        trailing.push(0);
        assert!(verify_proof_managed_note_stark_v1(adapter, &trailing).is_err());

        for offset in [0_usize, 4, 6, 8, 40, 72, 168] {
            let mut changed = proof.to_vec();
            changed[offset] ^= 1;
            assert!(
                verify_proof_managed_note_stark_v1(adapter, &changed).is_err(),
                "offset {offset} must be bound"
            );
        }

        let parameters = mock_parameters_v1();
        let layout = aggregate::AggregateProofLayoutV1::new(
            parameters,
            vec![aggregate::AggregateTraceGroupLayoutV1 {
                native_trace_log2: MOCK_TRACE_LOG2_V1,
                segment_instances: 1,
                base_width: NOTE_COPY_WIDTH_V1,
                aux_width: NOTE_COPY_AUX_WIDTH_V1,
            }],
        )
        .expect("mock layout");
        let fri_rounds = layout.fri_rounds(parameters).expect("FRI rounds");
        let deep_insertion = 8 + 2 * 32 + PROOF_MANAGED_NOTE_SECURITY_LANES_V1 * 2 * 32;
        let deep_bytes =
            aggregate::exact_deep_opening_bytes_v1(parameters, &layout).expect("DEEP byte length");
        let deep_end = deep_insertion + deep_bytes;
        let (decoded, deep) =
            aggregate::decode_proof_with_deep_v1(proof, parameters, &layout).expect("DEEP proof");
        assert_eq!(
            aggregate::encode_proof_with_deep_v1(&decoded, &deep, parameters, &layout)
                .expect("canonical DEEP re-encoding"),
            proof.to_vec()
        );
        assert!(
            aggregate::decode_proof_v1(proof, parameters, &layout).is_err(),
            "the non-DEEP codec must not reinterpret a release proof"
        );

        let mut omitted_deep = proof.to_vec();
        omitted_deep.drain(deep_insertion..deep_end);
        assert!(verify_proof_managed_note_stark_v1(adapter, &omitted_deep).is_err());
        let mut duplicated_deep = proof.to_vec();
        duplicated_deep.splice(
            deep_end..deep_end,
            proof[deep_insertion..deep_end].iter().copied(),
        );
        assert!(verify_proof_managed_note_stark_v1(adapter, &duplicated_deep).is_err());

        let extension_bytes = core::mem::size_of::<[u64; 4]>();
        let deep_region_offsets = [
            ("base-current", deep_insertion),
            (
                "base-next",
                deep_insertion + NOTE_COPY_WIDTH_V1 * extension_bytes,
            ),
            (
                "aux-current",
                deep_insertion + 2 * NOTE_COPY_WIDTH_V1 * extension_bytes,
            ),
            (
                "aux-next",
                deep_insertion
                    + (2 * NOTE_COPY_WIDTH_V1 + NOTE_COPY_AUX_WIDTH_V1) * extension_bytes,
            ),
            (
                "composition",
                deep_insertion
                    + 2 * (NOTE_COPY_WIDTH_V1 + NOTE_COPY_AUX_WIDTH_V1) * extension_bytes,
            ),
        ];
        for (label, offset) in deep_region_offsets {
            let mut changed = proof.to_vec();
            changed[offset + extension_bytes - 1] ^= 1;
            assert!(
                verify_proof_managed_note_stark_v1(adapter, &changed).is_err(),
                "mutated DEEP {label} opening must be rejected"
            );
        }
        let mut reordered_deep = proof.to_vec();
        let first_current =
            reordered_deep[deep_insertion..deep_insertion + extension_bytes].to_vec();
        let first_next = reordered_deep[deep_insertion + NOTE_COPY_WIDTH_V1 * extension_bytes
            ..deep_insertion + (NOTE_COPY_WIDTH_V1 + 1) * extension_bytes]
            .to_vec();
        reordered_deep[deep_insertion..deep_insertion + extension_bytes]
            .copy_from_slice(&first_next);
        reordered_deep[deep_insertion + NOTE_COPY_WIDTH_V1 * extension_bytes
            ..deep_insertion + (NOTE_COPY_WIDTH_V1 + 1) * extension_bytes]
            .copy_from_slice(&first_current);
        assert!(verify_proof_managed_note_stark_v1(adapter, &reordered_deep).is_err());

        let mut noncanonical_deep = proof.to_vec();
        noncanonical_deep[deep_insertion..deep_insertion + 8]
            .copy_from_slice(&u64::MAX.to_be_bytes());
        assert!(matches!(
            verify_proof_managed_note_stark_v1(adapter, &noncanonical_deep),
            Err(ProofManagedNoteStarkErrorV1::ProofWire)
        ));

        let first_terminal =
            deep_end + PROOF_MANAGED_NOTE_SECURITY_LANES_V1 * (fri_rounds + 1) * 32;
        let mut noncanonical = proof.to_vec();
        noncanonical[first_terminal..first_terminal + 8].copy_from_slice(&u64::MAX.to_be_bytes());
        assert!(matches!(
            verify_proof_managed_note_stark_v1(adapter, &noncanonical),
            Err(ProofManagedNoteStarkErrorV1::ProofWire)
        ));

        let grinding = first_terminal
            + PROOF_MANAGED_NOTE_SECURITY_LANES_V1
                * (1 << PROOF_MANAGED_NOTE_TERMINAL_LOG2_V1)
                * core::mem::size_of::<[u64; 4]>();
        let mut wrong_nonce = proof.to_vec();
        wrong_nonce[grinding + 7] ^= 1;
        assert!(verify_proof_managed_note_stark_v1(adapter, &wrong_nonce).is_err());
    }

    #[test]
    fn malformed_trace_profile_and_entropy_never_emit_a_proof() {
        let adapter = MockAdapterV1::default();
        let mut changed = mock_base_columns_v1();
        changed[0][5] = F::ONE;
        let mut rng = StdRng::from_seed([3; 32]);
        assert!(prove_proof_managed_note_stark_v1_with_rng(&adapter, &changed, &mut rng,).is_err());

        assert!(matches!(
            prove_proof_managed_note_stark_v1_with_rng(
                &adapter,
                &mock_base_columns_v1(),
                &mut MaxValueRng,
            ),
            Err(ProofManagedNoteStarkErrorV1::Randomness)
        ));

        let mut wrong_parameters = adapter.clone();
        wrong_parameters.parameters.query_count -= 1;
        assert!(matches!(
            prepare_note_profile_v1(&wrong_parameters),
            Err(ProofManagedNoteStarkErrorV1::InvalidProfile)
        ));

        let mut oversized_trace_profile = adapter.clone();
        oversized_trace_profile.parameters.minimum_trace_log2 =
            PROOF_MANAGED_NOTE_MAX_NATIVE_TRACE_LOG2_V1 + 1;
        oversized_trace_profile.parameters.maximum_trace_log2 =
            PROOF_MANAGED_NOTE_MAX_NATIVE_TRACE_LOG2_V1 + 1;
        assert!(matches!(
            oversized_trace_profile.protocol_v1().validate(),
            Err(ProofManagedNoteStarkErrorV1::InvalidProfile)
        ));

        let mut degree_below_copy_chip = adapter.clone();
        degree_below_copy_chip.maximum_constraint_degree =
            NOTE_COPY_CONSTRAINT_DEGREE_V1.saturating_sub(1);
        assert!(matches!(
            prepare_note_profile_v1(&degree_below_copy_chip),
            Err(ProofManagedNoteStarkErrorV1::InvalidProfile)
        ));

        let mut unsupported_degree = adapter.clone();
        unsupported_degree.maximum_constraint_degree =
            PROOF_MANAGED_NOTE_MAX_CONSTRAINT_DEGREE_V1 + 1;
        assert!(matches!(
            prepare_note_profile_v1(&unsupported_degree),
            Err(ProofManagedNoteStarkErrorV1::InvalidProfile)
        ));

        let mut insufficient_fri_capacity = adapter.clone();
        insufficient_fri_capacity.maximum_constraint_degree =
            PROOF_MANAGED_NOTE_MAX_CONSTRAINT_DEGREE_V1;
        assert!(matches!(
            prepare_note_profile_v1(&insufficient_fri_capacity),
            Err(ProofManagedNoteStarkErrorV1::InvalidProfile)
        ));

        let mut zero_profile = adapter;
        zero_profile.profile_digest = [0; 32];
        assert!(matches!(
            prepare_note_profile_v1(&zero_profile),
            Err(ProofManagedNoteStarkErrorV1::InvalidProfile)
        ));
    }

    #[test]
    fn mock_profile_cannot_exceed_the_consensus_proof_cap() {
        let mut adapter = MockAdapterV1::default();
        adapter.parameters.maximum_proof_bytes =
            usize::try_from(TAIRA_PRIVACY_MAX_PROOF_BYTES_PER_ACTION_V1).unwrap() + 1;
        assert_eq!(
            adapter.protocol_v1().validate(),
            Err(ProofManagedNoteStarkErrorV1::InvalidProfile)
        );
        assert!(matches!(
            prepare_note_profile_v1(&adapter),
            Err(ProofManagedNoteStarkErrorV1::InvalidProfile)
        ));

        let canonical = MockAdapterV1::default();
        let prepared = prepare_note_profile_v1(&canonical).expect("canonical profile");
        let hard_maximum = aggregate::maximum_encoded_proof_with_deep_bytes_v1(
            prepared.protocol.parameters,
            &prepared.layout,
        )
        .expect("hard DEEP proof maximum");
        assert!(hard_maximum <= canonical.parameters.maximum_proof_bytes);
        let mut underdeclared = canonical;
        underdeclared.parameters.maximum_proof_bytes = hard_maximum - 1;
        assert!(matches!(
            prepare_note_profile_v1(&underdeclared),
            Err(ProofManagedNoteStarkErrorV1::InvalidProfile)
        ));
    }

    #[test]
    fn quotient_degree_capacity_is_exact_and_overflow_checked() {
        let adapter = MockAdapterV1::default();
        let prepared = prepare_note_profile_v1(&adapter).expect("degree-two mock profile fits");
        let maximum_trace_degree =
            maximum_masked_trace_degree_v1(prepared.trace_size).expect("trace degree");
        let maximum_quotient_degree =
            maximum_quotient_degree_v1(prepared.trace_size, adapter.maximum_constraint_degree)
                .expect("quotient degree");
        let maximum_fri_input_degree =
            maximum_fri_input_degree_v1(&prepared.layout, prepared.protocol.parameters)
                .expect("FRI capacity");
        assert_eq!(maximum_trace_degree, 23);
        assert_eq!(maximum_quotient_degree, 30);
        assert_eq!(maximum_fri_input_degree, 63);
        assert!(maximum_trace_degree.max(maximum_quotient_degree) <= maximum_fri_input_degree);

        assert!(matches!(
            maximum_masked_trace_degree_v1(usize::MAX),
            Err(ProofManagedNoteStarkErrorV1::InvalidProfile)
        ));
        assert!(matches!(
            maximum_quotient_degree_v1(usize::MAX - PROOF_MANAGED_NOTE_MASK_DEGREE_V1, u8::MAX),
            Err(ProofManagedNoteStarkErrorV1::InvalidProfile)
        ));

        let mut production_parameters = mock_parameters_v1();
        production_parameters.minimum_trace_log2 = 14;
        production_parameters.maximum_trace_log2 = 14;
        let production_layout = aggregate::AggregateProofLayoutV1::new(
            production_parameters,
            vec![aggregate::AggregateTraceGroupLayoutV1 {
                native_trace_log2: 14,
                segment_instances: 1,
                base_width: NOTE_COPY_WIDTH_V1,
                aux_width: NOTE_COPY_AUX_WIDTH_V1,
            }],
        )
        .expect("production-size layout");
        let production_trace_size = 1_usize << 14;
        let degree_four_quotient = maximum_quotient_degree_v1(
            production_trace_size,
            PROOF_MANAGED_NOTE_MAX_CONSTRAINT_DEGREE_V1,
        )
        .expect("degree-four quotient");
        let degree_five_quotient =
            maximum_quotient_degree_v1(production_trace_size, 5).expect("degree-five quotient");
        let production_capacity =
            maximum_fri_input_degree_v1(&production_layout, production_parameters)
                .expect("production FRI capacity");
        assert_eq!(degree_four_quotient, 49_180);
        assert_eq!(degree_five_quotient, 65_571);
        assert_eq!(production_capacity, 65_535);
        assert!(degree_four_quotient <= production_capacity);
        assert!(degree_five_quotient > production_capacity);
    }
}
