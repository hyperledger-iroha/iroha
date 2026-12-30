//! Shared transparent STARK substrate for proof-managed private-note pools.
//!
//! This module owns proof-system mechanics and relation-neutral note chips: canonical byte range
//! checks, a three-lane byte-copy permutation, masked trace LDEs, verifier-fixed preprocessing,
//! quotient composition, SHA3-384 vector-row commitments, binary FRI, grinding, and the exact
//! aggregate proof codec. Protocol adapters retain their statement policy, ordered hash schedule,
//! profile-only rows, public-input digest, and error mapping.
//!
//! The substrate deliberately has no activation or ledger-effect API. A profile is not safe to
//! expose until its extension-domain residue evaluator, strict proof adversaries, native
//! differential tests, and typed state transition are all complete.
use super::{
    aggregate_stark::{self as aggregate, AggregateOpenedRowEvaluatorV1},
    proof_phase_diagnostics::{ManagedNotePhaseCursorV1, ProofPhaseInvocationV1, ProofPhaseV1},
    transparent_stark::{
        GOLDILOCKS_GENERATOR_V1, GoldilocksColumnLdeTablesV1, GoldilocksFieldV1 as F,
        GoldilocksFp4DotV1, GoldilocksFp4V1 as E, PrivacyOuterDigestV1, TransparentStarkErrorV1,
        TransparentTranscriptV1, goldilocks_fp4_evaluate_coset_v1, goldilocks_primitive_root_v1,
        goldilocks_words_mut_v1, grind_nonce_v1, privacy_outer_digest_frame_v1,
        sample_trace_mask_v1, transparent_stark_zk_mask_geometry_v1, verify_grinding_nonce_v1,
    },
};
#[cfg(test)]
use iroha_data_model::privacy::{
    PrivacyRuntimeProtocolIdV1, TAIRA_PRIVACY_MAX_PROOF_BYTES_PER_ACTION_V1,
};

use rand::TryRng;
use rayon::prelude::*;
use thiserror::Error;
use zeroize::Zeroize as _;
#[path = "proof_managed_note_stark_fixed_queries.rs"]
mod fixed_queries;
mod mask_inventory;
/// Number of byte-copy cells in every shared note row.
pub const NOTE_COPY_WIDTH_V1: usize = 8;
/// Independent copy-permutation lanes.
pub const NOTE_COPY_LANES_V1: usize = 3;
/// Byte decomposition columns in the copy auxiliary trace.
pub const NOTE_COPY_BIT_COLUMNS_V1: usize = NOTE_COPY_WIDTH_V1 * 8;
/// Dual running products and product-tree columns per copy lane.
pub const NOTE_COPY_PRODUCT_COLUMNS_PER_LANE_V1: usize = 18;
/// Complete shared copy auxiliary width.
pub const NOTE_COPY_AUX_WIDTH_V1: usize =
    NOTE_COPY_BIT_COLUMNS_V1 + NOTE_COPY_LANES_V1 * NOTE_COPY_PRODUCT_COLUMNS_PER_LANE_V1;
/// Verifier-fixed copy columns: identity, sigma, policy, and boundaries.
pub const NOTE_COPY_FIXED_WIDTH_V1: usize = NOTE_COPY_WIDTH_V1 * 5 + 3;
/// Maximum algebraic degree of every shared copy-chip constraint.
pub const NOTE_COPY_CONSTRAINT_DEGREE_V1: u8 = 2;
/// Number of shared copy constraints before profile-only residues.
pub const NOTE_COPY_CONSTRAINT_COUNT_V1: usize =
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
pub const PROOF_MANAGED_NOTE_STARK_SUITE_V1: &[u8] = b"StarkFriSha3_384Goldilocks";
/// Independent composition and FRI lanes in the first-release profile.
pub const PROOF_MANAGED_NOTE_SECURITY_LANES_V1: usize = 1;
/// Unique shared extension-domain queries in the first-release profile.
pub const PROOF_MANAGED_NOTE_QUERY_COUNT_V1: usize = 136;
/// Trace-to-LDE blow-up logarithm in the first-release profile.
pub const PROOF_MANAGED_NOTE_BLOWUP_LOG2_V1: u8 = 3;
/// Terminal FRI vector logarithm in the first-release profile.
pub const PROOF_MANAGED_NOTE_TERMINAL_LOG2_V1: u8 = 10;
/// Exact terminal FRI polynomial-degree bound.
pub const PROOF_MANAGED_NOTE_TERMINAL_DEGREE_BOUND_V1: usize = 143;
/// Coefficient chunks used to normalize degree-four quotient polynomials.
pub const PROOF_MANAGED_NOTE_COMPOSITION_DEGREE_CHUNKS_V1: usize = 4;
/// One out-of-domain DEEP-ALI query binds each neighboring-row AIR.
pub const PROOF_MANAGED_NOTE_DEEP_QUERY_COUNT_V1: usize = 1;
/// Largest native trace supported by the shared first-release soundness proof.
pub const PROOF_MANAGED_NOTE_MAX_NATIVE_TRACE_LOG2_V1: u8 = 14;
/// Inclusive trace zero-knowledge mask degree.
pub const PROOF_MANAGED_NOTE_MASK_DEGREE_V1: usize = 975;
/// Largest constraint degree supported by the first-release FRI profile.
pub const PROOF_MANAGED_NOTE_MAX_CONSTRAINT_DEGREE_V1: u8 = 4;
/// Exact transcript grinding target.
pub const PROOF_MANAGED_NOTE_GRINDING_BITS_V1: u8 = 20;
/// Required non-grinding soundness floor for every proof-managed note profile.
pub const PROOF_MANAGED_NOTE_TARGET_SOUNDNESS_BITS_V1: u16 = 128;
/// Machine-checked affine-batched FRI query-error exponent at 136 queries.
pub const PROOF_MANAGED_NOTE_FRI_QUERY_ERROR_BITS_V1: u16 = 160;
/// Worst-case interactive FRI algebraic commitment-error exponent at the maximum native trace.
/// This excludes outer-hash collision and Fiat--Shamir/QROM composition reductions.
pub const PROOF_MANAGED_NOTE_FRI_COMMITMENT_ERROR_BITS_MIN_V1: u16 = 197;
/// Affine batching parameter in the sole first-release FRI theorem instance.
pub const PROOF_MANAGED_NOTE_FRI_BATCHING_PARAMETER_M_V1: u8 = 3;
/// Exact effective FRI code-rate numerator.
pub const PROOF_MANAGED_NOTE_FRI_RATE_NUMERATOR_V1: u8 = 1;
/// Exact effective FRI code-rate denominator.
pub const PROOF_MANAGED_NOTE_FRI_RATE_DENOMINATOR_V1: u8 = 7;
/// Arity repeated for every actual binary FRI reduction.
pub const PROOF_MANAGED_NOTE_FRI_BINARY_FOLD_ARITY_V1: u8 = 2;
/// Proven lower-bound exponent for the Goldilocks quartic extension field.
pub const PROOF_MANAGED_NOTE_EXTENSION_FIELD_LOWER_BOUND_BITS_V1: u16 = 252;
/// Complete relation-neutral first-release proof-driver geometry.
///
/// Protocol adapters bind a separate relation descriptor. The canonical
/// profile digest frames this shared descriptor first and the relation
/// descriptor second, so neither layer can silently restate stale geometry.
pub const PROOF_MANAGED_NOTE_STARK_GEOMETRY_DESCRIPTOR_V1: &[u8] = b"proof-managed-note-stark-geometry-v1:proof=StarkFriSha3_384Goldilocks:base-field=goldilocks:challenge-field=goldilocks-fp4:merkle=sha3-384:transcript=sha3-384:copy-width=8:copy-lanes=3:copy-aux-width=118:copy-fixed-width=43:copy-constraints=151:copy-constraint-degree=2:security-lanes=1:queries=136:lde-blowup=8:composition-degree-chunks=4:deep-points=1:deep-openings=base-current,base-next,aux-current,aux-next,composition:deep-mixes=independent:max-native-trace-log2=14:trace-mask-degree=975:trace-mask-coefficients=976:max-constraint-degree=4:fri-terminal=1024:fri-degree=143:fri-input=deep-ali:fri-theorem=affine-batched-theorem2:affine-batching-coefficient=3/2:batching-m=3:rho-upper-bound=1/7:binary-fold-arity=2:extension-field-lower-bound-bits=252:query-error-bits=160:fri-algebraic-commitment-error-bits-min=197:target-soundness-bits=128:grinding=20-nonadditive:frame=privacy-sha3-384-be-v1:scalar-fp4=bounded-be-u64-rejection:query-source=2^64:codec=fixed-public-profile-length-opaque-digest48-canonical-be-fields:frontiers=canonical-minimal:padding=required-zero-tail-to-maximum-encoded-proof-with-deep-v1";
/// Derive the canonical digest of shared proof geometry plus one relation.
pub fn proof_managed_note_stark_profile_digest_v1(
    domains: &aggregate::AggregateStarkDomainsV1,
    relation_descriptor: &[u8],
) -> Result<PrivacyOuterDigestV1, ProofManagedNoteStarkErrorV1> {
    privacy_outer_digest_frame_v1(
        domains.digest_context,
        NOTE_COMBINED_PROFILE_DIGEST_DOMAIN_V1,
        b"compiled-profile",
        0,
        0,
        0,
        &[
            PROOF_MANAGED_NOTE_STARK_GEOMETRY_DESCRIPTOR_V1,
            relation_descriptor,
        ],
    )
    .map_err(map_transparent_error_v1)
}
/// Derive the protocol-bound digest of the shared proof geometry.
pub fn proof_managed_note_stark_geometry_digest_v1(
    domains: &aggregate::AggregateStarkDomainsV1,
) -> Result<PrivacyOuterDigestV1, ProofManagedNoteStarkErrorV1> {
    privacy_outer_digest_frame_v1(
        domains.digest_context,
        NOTE_COMBINED_PROFILE_DIGEST_DOMAIN_V1,
        b"shared-geometry",
        0,
        0,
        0,
        &[PROOF_MANAGED_NOTE_STARK_GEOMETRY_DESCRIPTOR_V1],
    )
    .map_err(map_transparent_error_v1)
}
/// Shared proof-driver or copy-chip failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
#[doc(hidden)]
pub enum ProofManagedNoteStarkErrorV1 {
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
        aggregate::AggregateStarkErrorV1::InvalidProofShape
        | aggregate::AggregateStarkErrorV1::MalformedProof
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
/// The generic driver fixes every cryptographic primitive and security dimension. A profile may
/// only choose its exact wire magic/version, bounded trace range, widths, byte ceiling, transcript
/// domains, and compiled descriptor/digest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProofManagedNoteStarkProtocolV1 {
    /// Exact aggregate proof dimensions and wire limits.
    pub(crate) parameters: aggregate::AggregateStarkParametersV1,
    /// Complete SHA3-384 Merkle and transcript domains.
    pub(crate) domains: aggregate::AggregateStarkDomainsV1,
    /// Maximum algebraic degree across shared and profile constraints.
    pub(crate) maximum_constraint_degree: u8,
    /// Transcript label binding the human-auditable compiled descriptor.
    pub(crate) profile_binding_label: &'static [u8],
    /// Complete immutable profile descriptor.
    pub(crate) profile_descriptor: &'static [u8],
    /// Relation-specific domain embedded in the ordered layout frame.
    pub(crate) relation_layout_domain: &'static [u8],
}
/// Layout of the largest trace a profile admits.
fn maximum_note_layout_v1(
    parameters: aggregate::AggregateStarkParametersV1,
) -> Result<aggregate::AggregateProofLayoutV1, ProofManagedNoteStarkErrorV1> {
    aggregate::AggregateProofLayoutV1::new(
        parameters,
        vec![aggregate::AggregateTraceGroupLayoutV1 {
            native_trace_log2: parameters.maximum_trace_log2,
            segment_instances: 1,
            base_width: parameters.maximum_base_columns_per_instance,
            aux_width: parameters.maximum_aux_columns_per_instance,
        }],
    )
    .map_err(map_aggregate_error_v1)
}
/// Descriptor clause naming a masked quotient decomposition.
///
/// `cap` is the exclusive coefficient cap of each opened block, `stride` the coefficient
/// distance between blocks and `cap - stride` the coefficient count of each boundary mask.
pub(crate) fn masked_quotient_descriptor_clause_v1(
    chunks: usize,
    cap: usize,
    stride: usize,
) -> String {
    format!(
        ":quotient=adjacent-masked-monomial-blocks:blocks={chunks}:cap={cap}:stride={stride}:boundary-mask={}-fp4:",
        cap.saturating_sub(stride)
    )
}
fn validate_note_fri_soundness_v1(
    parameters: aggregate::AggregateStarkParametersV1,
) -> Result<aggregate::AggregateFriTheorem2BoundV1, ProofManagedNoteStarkErrorV1> {
    let layout = maximum_note_layout_v1(parameters)?;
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
        affine_coefficient_numerator: 3,
        affine_coefficient_denominator: 2,
        batching_parameter_m: PROOF_MANAGED_NOTE_FRI_BATCHING_PARAMETER_M_V1,
        rho_numerator: PROOF_MANAGED_NOTE_FRI_RATE_NUMERATOR_V1,
        rho_denominator: PROOF_MANAGED_NOTE_FRI_RATE_DENOMINATOR_V1,
        binary_fold_arity: PROOF_MANAGED_NOTE_FRI_BINARY_FOLD_ARITY_V1,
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
    /// Public quotient geometry `(cap, stride, boundary-mask coefficients)` of the profile.
    ///
    /// # Errors
    /// Returns `InvalidProfile` when the parameters admit no layout or no masked split.
    pub(crate) fn masked_quotient_geometry_v1(
        &self,
    ) -> Result<(usize, usize, usize), ProofManagedNoteStarkErrorV1> {
        let layout = maximum_note_layout_v1(self.parameters)?;
        let cap = layout
            .fri_degree_cap(self.parameters)
            .map_err(map_aggregate_error_v1)?;
        let stride = layout
            .composition_stride_v1(self.parameters)
            .map_err(map_aggregate_error_v1)?;
        let masks = cap
            .checked_sub(stride)
            .ok_or(ProofManagedNoteStarkErrorV1::InvalidProfile)?;
        Ok((cap, stride, masks))
    }
    /// Require the masked quotient decomposition and a descriptor that names its geometry.
    ///
    /// A proof opens every quotient block at each query position and at the DEEP point. Only
    /// the private boundary masks give those individual answers randomness beyond their
    /// AIR-determined sum (ZK-AUDIT-37). A profile without them, with more than one trace
    /// size or whose descriptor does not name the derived geometry is refused, so it can
    /// neither prove, verify nor compile. Profile preparation separately requires the masked
    /// blocks to hold the largest honest quotient.
    fn validate_masked_quotient_v1(&self) -> Result<(), ProofManagedNoteStarkErrorV1> {
        #[cfg(test)]
        if self.parameters.proof_magic == quotient_mask_audit::UNMASKED_CONTROL_MAGIC_V1 {
            return Ok(());
        }
        let parameters = self.parameters;
        // A geometry clause is shared across relations and cannot identify the
        // verifier or the prover-only SHAKE domain. Require the entire compiled
        // protocol for this prefix, including the descriptor and byte ceiling.
        let compiled = match &parameters.proof_magic {
            b"IPS1" => super::ivm_private_note::stark::private_note_protocol_v1(),
            b"PQS1" => super::pq_masp::stark::pq_masp_protocol_v1(),
            b"APZ1" => super::atomic_private_settlement::stark::settlement_protocol_v1(),
            b"APX1" => super::private_swap::private_swap_stark_protocol_v1(),
            #[cfg(test)]
            b"PMN1" => *self,
            _ => return Err(ProofManagedNoteStarkErrorV1::InvalidProfile),
        };
        if compiled != *self
            || parameters.quotient_mask_domain.is_none()
            || parameters.minimum_trace_log2 != parameters.maximum_trace_log2
        {
            return Err(ProofManagedNoteStarkErrorV1::InvalidProfile);
        }
        let (cap, stride, _) = self.masked_quotient_geometry_v1()?;
        let clause =
            masked_quotient_descriptor_clause_v1(parameters.composition_degree_chunks, cap, stride);
        if !self
            .profile_descriptor
            .windows(clause.len())
            .any(|window| window == clause.as_bytes())
        {
            return Err(ProofManagedNoteStarkErrorV1::InvalidProfile);
        }
        Ok(())
    }
    /// Enforce the sole first-release security profile and unique domains.
    pub(crate) fn validate(self) -> Result<(), ProofManagedNoteStarkErrorV1> {
        self.parameters.validate().map_err(map_aggregate_error_v1)?;
        self.domains.validate().map_err(map_aggregate_error_v1)?;
        // Reject caller-controlled degrees before deriving mask geometry, whose
        // zero-degree error would otherwise be misclassified as internal.
        if !(NOTE_COPY_CONSTRAINT_DEGREE_V1..=PROOF_MANAGED_NOTE_MAX_CONSTRAINT_DEGREE_V1)
            .contains(&self.maximum_constraint_degree)
        {
            return Err(ProofManagedNoteStarkErrorV1::InvalidProfile);
        }
        let fri_soundness = validate_note_fri_soundness_v1(self.parameters)?;
        self.validate_masked_quotient_v1()?;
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
        let consensus_proof_cap = crate::privacy_engines::transparent_stark::TransparentStarkDigestContextV1::maximum_proof_bytes_v1();
        let _combined_profile_digest =
            proof_managed_note_stark_profile_digest_v1(&self.domains, self.profile_descriptor)?;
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
            || PROOF_MANAGED_NOTE_MASK_DEGREE_V1 < mask_geometry.minimum_mask_degree
            || fri_soundness.query_error_bits != PROOF_MANAGED_NOTE_FRI_QUERY_ERROR_BITS_V1
            || fri_soundness.commitment_error_bits
                < PROOF_MANAGED_NOTE_FRI_COMMITMENT_ERROR_BITS_MIN_V1
            || fri_soundness.query_error_bits < PROOF_MANAGED_NOTE_TARGET_SOUNDNESS_BITS_V1
            || fri_soundness.commitment_error_bits < PROOF_MANAGED_NOTE_TARGET_SOUNDNESS_BITS_V1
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
        if extra_domains
            .iter()
            .any(|domain| domain.is_empty() || u16::try_from(domain.len()).is_err())
        {
            return Err(ProofManagedNoteStarkErrorV1::InvalidProfile);
        }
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
        if extra_domains.iter().any(|domain| {
            aggregate_domains.contains(domain)
                || aggregate::aggregate_stark_domain_is_reserved_v1(domain)
        }) {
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
/// decompositions without duplicating range checks. Adapters and their derived
/// challenges are immutable and `Sync` because quotient rows are evaluated in
/// deterministic parallel batches.
pub trait ProofManagedNoteStarkAdapterV1: Sync {
    /// Profile-specific Fiat-Shamir challenges derived after copy challenges.
    type ProfileChallenges: Clone + Sync;
    /// Closed proof protocol.
    fn protocol_v1(&self) -> ProofManagedNoteStarkProtocolV1;
    /// Exact digest of all public statement fields.
    fn public_input_digest_v1(&self) -> Result<PrivacyOuterDigestV1, ProofManagedNoteStarkErrorV1>;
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
        base_rows: (&[F], &[F]),
        current_aux: &[F],
        next_aux: &[F],
        fixed: &[F],
        copy_challenges: NoteCopyChallengesV1,
        profile_challenges: &Self::ProfileChallenges,
    ) -> Result<Vec<F>, ProofManagedNoteStarkErrorV1>;
}
/// Fixed policy for one byte-copy cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoteCopyCellPolicyV1 {
    /// The cell is fixed to zero and does not join a variable cycle.
    Inactive,
    /// The cell is fixed to this exact byte.
    Constant(u8),
    /// The cell belongs to a verifier-fixed variable cycle.
    Variable,
}
/// Verifier-fixed copy policy and permutation for a complete note trace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NoteCopyScheduleV1 {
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
        // One flag per one-based label: a repeated or out-of-range target is not a permutation.
        let mut seen = Vec::new();
        seen.try_reserve_exact(labels)
            .map_err(|_| ProofManagedNoteStarkErrorV1::Resource)?;
        seen.resize(labels, false);
        let mut distinct = 0_usize;
        for (row, policies) in self.policies.iter().enumerate().take(trace_size) {
            for (column, policy) in policies.iter().enumerate() {
                let identity = row
                    .checked_mul(NOTE_COPY_WIDTH_V1)
                    .and_then(|value| value.checked_add(column))
                    .and_then(|value| value.checked_add(1))
                    .ok_or(ProofManagedNoteStarkErrorV1::Resource)?;
                let target = usize::try_from(self.sigma[row][column])
                    .map_err(|_| ProofManagedNoteStarkErrorV1::Copy)?;
                if target == 0 || target > labels || core::mem::replace(&mut seen[target - 1], true)
                {
                    return Err(ProofManagedNoteStarkErrorV1::Copy);
                }
                distinct += 1;
                let target_zero = target - 1;
                let target_row = target_zero / NOTE_COPY_WIDTH_V1;
                let target_column = target_zero % NOTE_COPY_WIDTH_V1;
                match *policy {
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
        if distinct != labels {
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
        for (row, policies) in self.policies.iter().enumerate().take(trace_size) {
            for (column, policy) in policies.iter().enumerate() {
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
                match *policy {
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
pub struct NoteCopyLaneChallengesV1 {
    /// Cell-label mixing challenge.
    pub(crate) beta: F,
    /// Additive nonzero shift.
    pub(crate) gamma: F,
}
/// Three independent copy-permutation challenge lanes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NoteCopyChallengesV1 {
    /// Closed three-lane challenge set.
    pub(crate) lanes: [NoteCopyLaneChallengesV1; NOTE_COPY_LANES_V1],
}
/// Derive the shared copy challenges after all base roots are committed.
pub fn derive_note_copy_challenges_v1(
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
#[cfg(test)]
fn columns_to_rows_v1(
    columns: &[Vec<F>],
    rows: usize,
) -> Result<Vec<Vec<F>>, ProofManagedNoteStarkErrorV1> {
    if columns.is_empty() || columns.iter().any(|column| column.len() != rows) {
        return Err(ProofManagedNoteStarkErrorV1::InvalidTrace);
    }
    let mut output = ZeroizingBaseFieldMatrixV1::from(Vec::new());
    output
        .try_reserve_exact(rows)
        .map_err(|_| ProofManagedNoteStarkErrorV1::Resource)?;
    for row in 0..rows {
        let mut values = ZeroizingBaseFieldValuesV1::from(Vec::new());
        values
            .0
            .try_reserve_exact(columns.len())
            .map_err(|_| ProofManagedNoteStarkErrorV1::Resource)?;
        for column in columns {
            values.0.push(
                column
                    .get(row)
                    .copied()
                    .ok_or(ProofManagedNoteStarkErrorV1::InvalidTrace)?,
            );
        }
        output.push(values.into_inner());
    }
    Ok(output.into_inner())
}
fn rows_to_columns_v1(
    rows: &[Vec<F>],
    width: usize,
) -> Result<Vec<Vec<F>>, ProofManagedNoteStarkErrorV1> {
    if rows.is_empty() || width == 0 || rows.iter().any(|row| row.len() != width) {
        return Err(ProofManagedNoteStarkErrorV1::InvalidTrace);
    }
    let mut columns = ZeroizingBaseFieldMatrixV1::from(Vec::new());
    columns
        .try_reserve_exact(width)
        .map_err(|_| ProofManagedNoteStarkErrorV1::Resource)?;
    for column in 0..width {
        let mut values = ZeroizingBaseFieldValuesV1::from(Vec::new());
        values
            .0
            .try_reserve_exact(rows.len())
            .map_err(|_| ProofManagedNoteStarkErrorV1::Resource)?;
        for row in rows {
            values.0.push(row[column]);
        }
        columns.push(values.into_inner());
    }
    Ok(columns.into_inner())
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
pub fn build_note_copy_aux_columns_v1(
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
    let (rows, balanced) =
        note_copy_aux_rows_v1(base_columns, fixed_columns, challenges, trace_size)?;
    if !balanced {
        return Err(ProofManagedNoteStarkErrorV1::Copy);
    }
    let columns =
        ZeroizingBaseFieldMatrixV1::from(rows_to_columns_v1(&rows, NOTE_COPY_AUX_WIDTH_V1)?);
    Ok(columns.into_inner())
}
/// Copy-chip auxiliary rows, and whether the running products end equal. They end equal
/// exactly when every copy cycle carries one value, up to the challenges' soundness error.
/// The caller has checked the column shapes.
fn note_copy_aux_rows_v1(
    base_columns: &[Vec<F>],
    fixed_columns: &[Vec<F>],
    challenges: NoteCopyChallengesV1,
    trace_size: usize,
) -> Result<(ZeroizingBaseFieldMatrixV1, bool), ProofManagedNoteStarkErrorV1> {
    // The copy chip reads only its eight base cells and identity/sigma labels. Keep the
    // full input shape checks above, but never transpose unrelated witness/profile columns.
    let mut rows =
        ZeroizingBaseFieldMatrixV1::from(vec![vec![F::ZERO; NOTE_COPY_AUX_WIDTH_V1]; trace_size]);
    let mut running_numerator = [F::ONE; NOTE_COPY_LANES_V1];
    let mut running_denominator = [F::ONE; NOTE_COPY_LANES_V1];
    for row_index in 0..trace_size {
        let row = &mut rows[row_index];
        for cell in 0..NOTE_COPY_WIDTH_V1 {
            let value = u8::try_from(base_columns[cell][row_index].0)
                .map_err(|_| ProofManagedNoteStarkErrorV1::Copy)?;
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
                    base_columns[cell][row_index],
                    fixed_columns[COPY_FIXED_IDENTITY_OFFSET + cell][row_index],
                    challenge,
                )
            });
            let denominator = core::array::from_fn(|cell| {
                copy_factor_v1(
                    base_columns[cell][row_index],
                    fixed_columns[COPY_FIXED_SIGMA_OFFSET + cell][row_index],
                    challenge,
                )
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
    Ok((rows, running_numerator == running_denominator))
}
fn push_boolean_residue_v1(residues: &mut Vec<F>, value: F) {
    residues.push(value.mul(value.sub(F::ONE)));
}
/// Evaluate all shared byte-range, fixed-policy, and copy-product residues.
pub fn note_copy_constraint_residues_v1(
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
        // The eight limbs need not be Boolean off the trace. Even at the largest
        // field value this sum is below 2^64 * 255, so a single reduction suffices.
        let packed = F::reduce(bits.iter().enumerate().fold(0_u128, |sum, (bit, value)| {
            sum + (u128::from(value.0) << bit)
        }));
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
        for (pair, factors) in numerator.as_chunks::<2>().0.iter().enumerate() {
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
        for (pair, factors) in denominator.as_chunks::<2>().0.iter().enumerate() {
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
impl PreparedNoteProfileV1 {
    /// Couple each attempt's actual draw counts to the exact public layout.
    /// The verifier checks only its disclosure bound and transcript schedule.
    fn mask_inventory_v1(&self) -> Result<mask_inventory::Inventory, ProofManagedNoteStarkErrorV1> {
        let p = self.protocol.parameters;
        let cap = self
            .layout
            .fri_degree_cap(p)
            .map_err(map_aggregate_error_v1)?;
        let stride = self
            .layout
            .composition_stride_v1(p)
            .map_err(map_aggregate_error_v1)?;
        #[cfg(test)]
        if stride == cap && p.proof_magic != quotient_mask_audit::UNMASKED_CONTROL_MAGIC_V1 {
            return Err(ProofManagedNoteStarkErrorV1::InvalidProfile);
        }
        mask_inventory::Inventory::new(
            (self.base_width, self.aux_width),
            self.layout.common_lde_size(),
            cap,
            stride,
            self.layout
                .fri_mask_coefficient_count(p)
                .map_err(map_aggregate_error_v1)?,
        )
    }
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
    prepare_note_profile_with_fixed_v1(adapter, true)
}
fn prepare_note_profile_with_fixed_v1<A: ProofManagedNoteStarkAdapterV1>(
    adapter: &A,
    materialize_fixed: bool,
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
    let fixed_columns = if materialize_fixed {
        prepare_fixed_columns_v1(adapter, trace_size, fixed_width)?
    } else {
        Vec::new()
    };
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
fn prepare_fixed_columns_v1<A: ProofManagedNoteStarkAdapterV1>(
    adapter: &A,
    trace_size: usize,
    fixed_width: usize,
) -> Result<Vec<Vec<F>>, ProofManagedNoteStarkErrorV1> {
    let schedule = adapter.copy_schedule_v1()?;
    let mut fixed_columns = schedule.fixed_columns_v1(trace_size)?;
    let profile_fixed = adapter.profile_fixed_columns_v1()?;
    canonical_columns_v1(&profile_fixed, adapter.profile_fixed_width_v1(), trace_size)?;
    fixed_columns.extend(profile_fixed);
    canonical_columns_v1(&fixed_columns, fixed_width, trace_size)?;
    Ok(fixed_columns)
}
#[cfg(test)]
fn row_at_columns_v1(
    columns: &[Vec<F>],
    row: usize,
) -> Result<Vec<F>, ProofManagedNoteStarkErrorV1> {
    let mut values = ZeroizingBaseFieldValuesV1::from(Vec::new());
    values
        .0
        .try_reserve_exact(columns.len())
        .map_err(|_| ProofManagedNoteStarkErrorV1::Resource)?;
    for column in columns {
        values.0.push(
            column
                .get(row)
                .copied()
                .ok_or(ProofManagedNoteStarkErrorV1::InvalidTrace)?,
        );
    }
    Ok(values.into_inner())
}
/// Rows whose constraint residues one worker evaluates from one gathered block.
const NOTE_ROW_BLOCK_V1: usize = 64;
/// One worker's row-major windows. A successor usually occurs later in the
/// same block. Gather those rows once, appending only the missing tail (which
/// can wrap to zero). Fixed columns have no successor window. Allocation is
/// fixed for the worker and Drop wipes every slot, including an unused tail.
struct NoteRowBlockV1 {
    base: ZeroizingBaseFieldValuesV1,
    aux: ZeroizingBaseFieldValuesV1,
    fixed: ZeroizingBaseFieldValuesV1,
    widths: (usize, usize, usize),
    shift: usize,
    rows: usize,
}
impl NoteRowBlockV1 {
    fn new(
        prepared: &PreparedNoteProfileV1,
        stride: usize,
        next_stride: usize,
    ) -> Result<Self, ProofManagedNoteStarkErrorV1> {
        if stride == 0 {
            return Err(ProofManagedNoteStarkErrorV1::InvalidTrace);
        }
        let shift = if next_stride.is_multiple_of(stride) {
            (next_stride / stride).min(NOTE_ROW_BLOCK_V1)
        } else {
            NOTE_ROW_BLOCK_V1
        };
        let zeroed = |width: usize, extra: usize| {
            let slots = width
                .checked_mul(NOTE_ROW_BLOCK_V1 + extra)
                .ok_or(ProofManagedNoteStarkErrorV1::Resource)?;
            let mut values = ZeroizingBaseFieldValuesV1::from(Vec::new());
            values
                .0
                .try_reserve_exact(slots)
                .map_err(|_| ProofManagedNoteStarkErrorV1::Resource)?;
            values.0.resize(slots, F::ZERO);
            Ok::<_, ProofManagedNoteStarkErrorV1>(values)
        };
        Ok(Self {
            base: zeroed(prepared.base_width, shift)?,
            aux: zeroed(prepared.aux_width, shift)?,
            fixed: zeroed(prepared.fixed_width, 0)?,
            widths: (
                prepared.base_width,
                prepared.aux_width,
                prepared.fixed_width,
            ),
            shift,
            rows: 0,
        })
    }
    /// Composition evaluates fixed policy on its smaller quotient subgroup.
    fn gather(
        &mut self,
        (base, aux, fixed): NoteLdeColumnsV1<'_>,
        current: &[usize],
        next: &[usize],
        fixed_current: &[usize],
    ) -> Result<(), ProofManagedNoteStarkErrorV1> {
        self.rows = 0;
        let count = current.len();
        if count != next.len() || count != fixed_current.len() || count > NOTE_ROW_BLOCK_V1 {
            return Err(ProofManagedNoteStarkErrorV1::Internal);
        }
        let offset = self.shift.min(count);
        let overlap = count - offset;
        if current[offset..] != next[..overlap] {
            return Err(ProofManagedNoteStarkErrorV1::Internal);
        }
        let mut indices = [0; 2 * NOTE_ROW_BLOCK_V1];
        indices[..count].copy_from_slice(current);
        indices[count..count + offset].copy_from_slice(&next[overlap..]);
        let indices = &indices[..count + offset];
        let (base_width, aux_width, fixed_width) = self.widths;
        transpose_rows_v1(base, base_width, indices, &mut self.base)?;
        transpose_rows_v1(aux, aux_width, indices, &mut self.aux)?;
        transpose_rows_v1(fixed, fixed_width, fixed_current, &mut self.fixed)?;
        self.rows = count;
        Ok(())
    }
    fn residues<A: ProofManagedNoteStarkAdapterV1>(
        &self,
        row: usize,
        adapter: &A,
        prepared: &PreparedNoteProfileV1,
        copy_challenges: NoteCopyChallengesV1,
        profile_challenges: &A::ProfileChallenges,
    ) -> Result<NoteConstraintResiduesV1, ProofManagedNoteStarkErrorV1> {
        if row >= self.rows {
            return Err(ProofManagedNoteStarkErrorV1::Internal);
        }
        let (base_width, aux_width, fixed_width) = self.widths;
        all_constraint_residues_v1(
            adapter,
            prepared,
            (
                row_window_v1(&self.base, row, base_width),
                row_window_v1(&self.base, row + self.shift.min(self.rows), base_width),
            ),
            (
                row_window_v1(&self.aux, row, aux_width),
                row_window_v1(&self.aux, row + self.shift.min(self.rows), aux_width),
            ),
            row_window_v1(&self.fixed, row, fixed_width),
            copy_challenges,
            profile_challenges,
        )
    }
}
/// Copy rows `rows[k]` of `width` column-major columns to `target[k * width + column]`.
fn transpose_rows_v1(
    columns: &[Vec<F>],
    width: usize,
    rows: &[usize],
    target: &mut [F],
) -> Result<(), ProofManagedNoteStarkErrorV1> {
    if columns.len() != width
        || rows
            .len()
            .checked_mul(width)
            .is_none_or(|needed| needed > target.len())
    {
        return Err(ProofManagedNoteStarkErrorV1::InvalidTrace);
    }
    for (column_index, column) in columns.iter().enumerate() {
        for (row_offset, row) in rows.iter().enumerate() {
            target[row_offset * width + column_index] = column
                .get(*row)
                .copied()
                .ok_or(ProofManagedNoteStarkErrorV1::InvalidTrace)?;
        }
    }
    Ok(())
}
/// Row `row` of a row-major window whose rows hold `width` values.
fn row_window_v1(values: &[F], row: usize, width: usize) -> &[F] {
    &values[row * width..(row + 1) * width]
}
/// The rows of positions `first..last` scaled by `stride`, and their successors on `size` rows.
fn block_rows_v1(
    first: usize,
    last: usize,
    stride: usize,
    next_stride: usize,
    size: usize,
) -> (
    [usize; NOTE_ROW_BLOCK_V1],
    [usize; NOTE_ROW_BLOCK_V1],
    usize,
) {
    let mut current = [0_usize; NOTE_ROW_BLOCK_V1];
    let mut next = [0_usize; NOTE_ROW_BLOCK_V1];
    let count = last.saturating_sub(first).min(NOTE_ROW_BLOCK_V1);
    for offset in 0..count {
        let row = (first + offset) * stride;
        current[offset] = row;
        next[offset] = (row + next_stride) % size;
    }
    (current, next, count)
}
struct ZeroizingBaseFieldValuesV1(Vec<F>);
impl From<Vec<F>> for ZeroizingBaseFieldValuesV1 {
    fn from(values: Vec<F>) -> Self {
        Self(values)
    }
}
impl ZeroizingBaseFieldValuesV1 {
    fn into_inner(mut self) -> Vec<F> {
        core::mem::take(&mut self.0)
    }

    fn zeroize_v1(&mut self) {
        // Keep volatile writes for every word with one compiler fence per slice.
        goldilocks_words_mut_v1(&mut self.0).zeroize();
    }
}
impl core::ops::Deref for ZeroizingBaseFieldValuesV1 {
    type Target = [F];

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl core::ops::DerefMut for ZeroizingBaseFieldValuesV1 {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}
impl Drop for ZeroizingBaseFieldValuesV1 {
    fn drop(&mut self) {
        self.zeroize_v1();
    }
}
struct ZeroizingBaseFieldMatrixV1(Vec<Vec<F>>);
impl From<Vec<Vec<F>>> for ZeroizingBaseFieldMatrixV1 {
    fn from(values: Vec<Vec<F>>) -> Self {
        Self(values)
    }
}
impl ZeroizingBaseFieldMatrixV1 {
    fn into_inner(mut self) -> Vec<Vec<F>> {
        core::mem::take(&mut self.0)
    }

    fn append(&mut self, other: &mut Self) {
        self.0.append(&mut other.0);
    }

    fn zeroize_v1(&mut self) {
        for column in &mut self.0 {
            goldilocks_words_mut_v1(column).zeroize();
        }
    }
}
impl core::ops::Deref for ZeroizingBaseFieldMatrixV1 {
    type Target = Vec<Vec<F>>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl core::ops::DerefMut for ZeroizingBaseFieldMatrixV1 {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}
impl Drop for ZeroizingBaseFieldMatrixV1 {
    fn drop(&mut self) {
        self.zeroize_v1();
    }
}
struct ZeroizingExtensionFieldValuesV1(Vec<E>);
impl From<Vec<E>> for ZeroizingExtensionFieldValuesV1 {
    fn from(values: Vec<E>) -> Self {
        Self(values)
    }
}
impl ZeroizingExtensionFieldValuesV1 {
    fn into_inner(mut self) -> Vec<E> {
        core::mem::take(&mut self.0)
    }

    fn zeroize_v1(&mut self) {
        for value in &mut self.0 {
            value.zeroize_v1();
        }
    }
}
impl core::ops::Deref for ZeroizingExtensionFieldValuesV1 {
    type Target = [E];

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl core::ops::DerefMut for ZeroizingExtensionFieldValuesV1 {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}
impl Drop for ZeroizingExtensionFieldValuesV1 {
    fn drop(&mut self) {
        self.zeroize_v1();
    }
}
struct ZeroizingExtensionFieldMatrixV1(Vec<Vec<E>>);
impl From<Vec<Vec<E>>> for ZeroizingExtensionFieldMatrixV1 {
    fn from(values: Vec<Vec<E>>) -> Self {
        Self(values)
    }
}
impl ZeroizingExtensionFieldMatrixV1 {
    fn zeroize_v1(&mut self) {
        for column in &mut self.0 {
            for value in column {
                value.zeroize_v1();
            }
        }
    }
}
impl core::ops::Deref for ZeroizingExtensionFieldMatrixV1 {
    type Target = Vec<Vec<E>>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl core::ops::DerefMut for ZeroizingExtensionFieldMatrixV1 {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}
impl Drop for ZeroizingExtensionFieldMatrixV1 {
    fn drop(&mut self) {
        self.zeroize_v1();
    }
}
struct ZeroizingExtensionFieldCubeV1(Vec<Vec<Vec<E>>>);
impl From<Vec<Vec<Vec<E>>>> for ZeroizingExtensionFieldCubeV1 {
    fn from(values: Vec<Vec<Vec<E>>>) -> Self {
        Self(values)
    }
}
impl ZeroizingExtensionFieldCubeV1 {
    fn into_inner(mut self) -> Vec<Vec<Vec<E>>> {
        core::mem::take(&mut self.0)
    }

    fn zeroize_v1(&mut self) {
        for matrix in &mut self.0 {
            for column in matrix {
                for value in column {
                    value.zeroize_v1();
                }
            }
        }
    }
}
impl core::ops::Deref for ZeroizingExtensionFieldCubeV1 {
    type Target = Vec<Vec<Vec<E>>>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl core::ops::DerefMut for ZeroizingExtensionFieldCubeV1 {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}
impl Drop for ZeroizingExtensionFieldCubeV1 {
    fn drop(&mut self) {
        self.zeroize_v1();
    }
}
struct ZeroizingExtensionFieldRowV1<const N: usize>([E; N]);
impl<const N: usize> ZeroizingExtensionFieldRowV1<N> {
    fn iter(&self) -> core::slice::Iter<'_, E> {
        self.0.iter()
    }

    fn zeroize_v1(&mut self) {
        for value in &mut self.0 {
            value.zeroize_v1();
        }
    }
}
impl<const N: usize> Drop for ZeroizingExtensionFieldRowV1<N> {
    fn drop(&mut self) {
        self.zeroize_v1();
    }
}
/// Exact maximum number of note column transforms resident in one parallel dispatch.
///
/// Each transform runs on one worker with shared public tables, so one dispatch must hold enough
/// columns to occupy the whole pool. Besides its retained output, an in-flight transform holds one
/// interpolation-sized scratch vector; source-ordered dispatches keep that count independent of
/// the process-global Rayon width.
const NOTE_COLUMN_TRANSFORM_BATCH_V1: usize = 64;
fn collect_bounded_parallel_columns_v1<T, Transform>(
    column_count: usize,
    transform: Transform,
) -> Result<Vec<T>, ProofManagedNoteStarkErrorV1>
where
    T: Send,
    Transform: Fn(usize) -> Result<T, ProofManagedNoteStarkErrorV1> + Sync,
{
    let mut output = Vec::new();
    output
        .try_reserve_exact(column_count)
        .map_err(|_| ProofManagedNoteStarkErrorV1::Resource)?;
    // Sequential source-ordered batches make the resident transform count independent of the
    // process-global Rayon width. Indexed collection and serial reduction preserve both output
    // order and the lowest-column error.
    for batch_start in (0..column_count).step_by(NOTE_COLUMN_TRANSFORM_BATCH_V1) {
        let batch_end = batch_start
            .checked_add(NOTE_COLUMN_TRANSFORM_BATCH_V1)
            .map_or(column_count, |end| end.min(column_count));
        let batch = (batch_start..batch_end)
            .into_par_iter()
            .map(&transform)
            .collect::<Vec<_>>();
        for transformed in batch {
            output.push(transformed?);
        }
    }
    Ok(output)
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
    let tables = GoldilocksColumnLdeTablesV1::new_v1(trace_log2, lde_log2, 0)
        .map_err(map_transparent_error_v1)?;
    collect_bounded_parallel_columns_v1(columns.len(), |column_index| {
        tables
            .public_lde_column_v1(&columns[column_index])
            .map_err(map_transparent_error_v1)
    })
}
fn masked_lde_columns_v1<R: TryRng>(
    columns: &[Vec<F>],
    trace_log2: u8,
    lde_log2: u8,
    rng: &mut R,
) -> Result<(ZeroizingBaseFieldMatrixV1, ZeroizingBaseFieldMatrixV1), ProofManagedNoteStarkErrorV1>
{
    if columns.is_empty() {
        return Err(ProofManagedNoteStarkErrorV1::InvalidTrace);
    }
    // Reject every semantic transform failure before consuming masking entropy. Once these
    // checks pass, the generated masks are canonical and every worker has the same valid FFT/coset
    // geometry; only a bounded allocation failure can still stop an individual transform.
    let trace_size = checked_trace_size_v1(trace_log2)?;
    let lde_size = checked_trace_size_v1(lde_log2)?;
    let mask_len = PROOF_MANAGED_NOTE_MASK_DEGREE_V1
        .checked_add(1)
        .ok_or(ProofManagedNoteStarkErrorV1::InvalidProfile)?;
    let coefficient_count = trace_size
        .checked_add(mask_len)
        .ok_or(ProofManagedNoteStarkErrorV1::InvalidProfile)?;
    if lde_size <= trace_size
        || coefficient_count > lde_size
        || columns.iter().any(|column| column.len() != trace_size)
    {
        return Err(map_transparent_error_v1(
            TransparentStarkErrorV1::InvalidDomain,
        ));
    }
    if columns
        .iter()
        .flatten()
        .any(|value| F::canonical(value.0).is_none())
    {
        return Err(map_transparent_error_v1(
            TransparentStarkErrorV1::NonCanonicalField,
        ));
    }
    // Root and coset geometry are checked here, still before any entropy is consumed.
    let tables = GoldilocksColumnLdeTablesV1::new_v1(trace_log2, lde_log2, mask_len)
        .map_err(map_transparent_error_v1)?;
    let mut masks = Vec::new();
    masks
        .try_reserve_exact(columns.len())
        .map_err(|_| ProofManagedNoteStarkErrorV1::Resource)?;
    // Preserve the exact canonical RNG-consumption order before any parallel work begins.
    for _ in columns {
        masks.push(
            sample_trace_mask_v1(PROOF_MANAGED_NOTE_MASK_DEGREE_V1, rng)
                .map_err(map_transparent_error_v1)?,
        );
    }
    // Masks live until every bounded transform succeeds, so their Drop implementation wipes the
    // sampled coefficients on success, ordinary error, and unwind. The transform itself likewise
    // guards and wipes the witness-interpolating coefficient vector.
    let columns = collect_bounded_parallel_columns_v1(columns.len(), |column_index| {
        tables
            .masked_lde_with_coefficients_v1(
                &columns[column_index],
                masks[column_index].coefficients(),
            )
            .map(|(rows, coefficients)| {
                (
                    ZeroizingBaseFieldValuesV1::from(rows),
                    ZeroizingBaseFieldValuesV1::from(coefficients),
                )
            })
            .map_err(map_transparent_error_v1)
    })?;
    let mut evaluations = ZeroizingBaseFieldMatrixV1(Vec::new());
    let mut coefficients = ZeroizingBaseFieldMatrixV1(Vec::new());
    for matrix in [&mut evaluations, &mut coefficients] {
        matrix
            .try_reserve_exact(columns.len())
            .map_err(|_| ProofManagedNoteStarkErrorV1::Resource)?;
    }
    for (rows, values) in columns {
        evaluations.push(rows.into_inner());
        coefficients.push(values.into_inner());
    }
    Ok((evaluations, coefficients))
}
/// `point^0, ..., point^(count - 1)`.
fn fp4_powers_v1(point: E, count: usize) -> Result<Vec<E>, ProofManagedNoteStarkErrorV1> {
    let mut powers = Vec::new();
    powers
        .try_reserve_exact(count)
        .map_err(|_| ProofManagedNoteStarkErrorV1::Resource)?;
    let mut power = E::ONE;
    for _ in 0..count {
        powers.push(power);
        power = power.mul(point);
    }
    Ok(powers)
}
/// `sum_j coefficients[j] * point^j` from a table of at least `coefficients.len()` powers.
fn evaluate_base_coefficients_with_powers_v1(coefficients: &[F], powers: &[E]) -> E {
    debug_assert!(powers.len() >= coefficients.len());
    let mut value = GoldilocksFp4DotV1::default();
    value.add_products(powers, coefficients);
    value.finish()
}
/// Open both trace groups at z and zh using the same public powers.
/// The two groups have the same mask length and native domain. Their output order
/// is part of the transcript even if auxiliary columns finish first.
fn evaluate_masked_coefficients_at_deep_v1(
    base: &[Vec<F>],
    aux: &[Vec<F>],
    trace_log2: u8,
    point: E,
) -> Result<[(Vec<E>, Vec<E>); 2], ProofManagedNoteStarkErrorV1> {
    let length = base
        .first()
        .map(Vec::len)
        .ok_or(ProofManagedNoteStarkErrorV1::InvalidTrace)?;
    if length == 0 || aux.is_empty() || base.iter().chain(aux).any(|column| column.len() != length)
    {
        return Err(ProofManagedNoteStarkErrorV1::InvalidTrace);
    }
    let native_root = goldilocks_primitive_root_v1(trace_log2).map_err(map_transparent_error_v1)?;
    let (current, next) = rayon::join(
        || fp4_powers_v1(point, length),
        || fp4_powers_v1(point.mul_base(native_root), length),
    );
    let powers = [current?, next?];
    let open = |columns: &[Vec<F>]| -> Result<_, ProofManagedNoteStarkErrorV1> {
        let mut current = Vec::new();
        let mut next = Vec::new();
        for output in [&mut current, &mut next] {
            output
                .try_reserve_exact(columns.len())
                .map_err(|_| ProofManagedNoteStarkErrorV1::Resource)?;
            output.resize(columns.len(), E::ZERO);
        }
        columns
            .par_iter()
            .zip(current.par_iter_mut().zip(next.par_iter_mut()))
            .for_each(|(column, (at_z, at_zh))| {
                *at_z = evaluate_base_coefficients_with_powers_v1(column, &powers[0]);
                *at_zh = evaluate_base_coefficients_with_powers_v1(column, &powers[1]);
            });
        Ok((current, next))
    };
    let (base, aux) = rayon::join(|| open(base), || open(aux));
    Ok([base?, aux?])
}
fn new_note_transcript_v1(
    prepared: &PreparedNoteProfileV1,
    public_digest: &PrivacyOuterDigestV1,
) -> Result<TransparentTranscriptV1, ProofManagedNoteStarkErrorV1> {
    let profile_digest = proof_managed_note_stark_profile_digest_v1(
        &prepared.protocol.domains,
        prepared.protocol.profile_descriptor,
    )?;
    let geometry_digest = proof_managed_note_stark_geometry_digest_v1(&prepared.protocol.domains)?;
    let geometry_digest = geometry_digest.to_bytes();
    let mut transcript = TransparentTranscriptV1::new(
        prepared.protocol.domains.digest_context,
        PROOF_MANAGED_NOTE_STARK_SUITE_V1,
        &profile_digest,
        public_digest,
    )
    .map_err(map_transparent_error_v1)?;
    let maximum_constraint_degree = [prepared.protocol.maximum_constraint_degree];
    transcript
        .absorb(
            NOTE_SHARED_PROFILE_BINDING_LABEL_V1,
            &[
                PROOF_MANAGED_NOTE_STARK_GEOMETRY_DESCRIPTOR_V1,
                &geometry_digest,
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
        &prepared.protocol.domains,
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
    transcript
        .challenge_fp4_sequence(label, count)
        .map_err(map_transparent_error_v1)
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
/// Keep the two secret-bearing buffers in their original owners. The transcript
/// assigns coefficients to the shared copy constraints first, then to the profile.
struct NoteConstraintResiduesV1 {
    shared: ZeroizingBaseFieldValuesV1,
    profile: ZeroizingBaseFieldValuesV1,
}
impl NoteConstraintResiduesV1 {
    fn iter(&self) -> impl Iterator<Item = &F> {
        self.shared.iter().chain(self.profile.iter())
    }

    fn weighted_sum(&self, alphas: &[E]) -> Result<E, ProofManagedNoteStarkErrorV1> {
        // The dot product zips its inputs. Reject either mismatch before it
        // can truncate a constraint or silently leave a coefficient unused.
        let (shared, profile) = alphas
            .split_at_checked(self.shared.len())
            .filter(|(_, tail)| tail.len() == self.profile.len())
            .ok_or(ProofManagedNoteStarkErrorV1::InvalidProfile)?;
        let mut numerator = GoldilocksFp4DotV1::default();
        numerator.add_products(shared, &self.shared);
        numerator.add_products(profile, &self.profile);
        Ok(numerator.finish())
    }
}

fn all_constraint_residues_v1<A: ProofManagedNoteStarkAdapterV1>(
    adapter: &A,
    prepared: &PreparedNoteProfileV1,
    base_rows: (&[F], &[F]),
    auxiliary_rows: (&[F], &[F]),
    fixed: &[F],
    copy_challenges: NoteCopyChallengesV1,
    profile_challenges: &A::ProfileChallenges,
) -> Result<NoteConstraintResiduesV1, ProofManagedNoteStarkErrorV1> {
    let (current_base, next_base) = base_rows;
    let (current_aux, next_aux) = auxiliary_rows;
    if current_base.len() != prepared.base_width
        || next_base.len() != prepared.base_width
        || current_aux.len() != prepared.aux_width
        || next_aux.len() != prepared.aux_width
        || fixed.len() != prepared.fixed_width
    {
        return Err(ProofManagedNoteStarkErrorV1::InvalidTrace);
    }
    let shared = ZeroizingBaseFieldValuesV1::from(note_copy_constraint_residues_v1(
        current_base,
        current_aux,
        next_aux,
        fixed,
        copy_challenges,
    )?);
    let profile = ZeroizingBaseFieldValuesV1::from(adapter.profile_constraint_residues_v1(
        (current_base, next_base),
        current_aux,
        next_aux,
        fixed,
        copy_challenges,
        profile_challenges,
    )?);
    if profile.len()
        != prepared
            .constraint_count
            .checked_sub(NOTE_COPY_CONSTRAINT_COUNT_V1)
            .ok_or(ProofManagedNoteStarkErrorV1::Internal)?
    {
        return Err(ProofManagedNoteStarkErrorV1::InvalidProfile);
    }
    // note_copy_constraint_residues_v1 checks the shared count on construction.
    Ok(NoteConstraintResiduesV1 { shared, profile })
}
fn validate_native_constraints_v1<A: ProofManagedNoteStarkAdapterV1>(
    adapter: &A,
    prepared: &PreparedNoteProfileV1,
    base_columns: &[Vec<F>],
    aux_columns: &[Vec<F>],
    copy_challenges: NoteCopyChallengesV1,
    profile_challenges: &A::ProfileChallenges,
) -> Result<(), ProofManagedNoteStarkErrorV1> {
    // Native rows are immutable and independently constrained. Indexed collection plus serial
    // reduction retains the lowest-row error while successful validation has no output ordering
    // to perturb.
    let columns = (base_columns, aux_columns, prepared.fixed_columns.as_slice());
    let results = (0..prepared.trace_size)
        .into_par_iter()
        .step_by(NOTE_ROW_BLOCK_V1)
        .map_init(
            || NoteRowBlockV1::new(prepared, 1, 1),
            |block, first| -> Result<(), ProofManagedNoteStarkErrorV1> {
                let block = block.as_mut().map_err(|error| *error)?;
                let last = first
                    .saturating_add(NOTE_ROW_BLOCK_V1)
                    .min(prepared.trace_size);
                let (current, next, count) = block_rows_v1(first, last, 1, 1, prepared.trace_size);
                block.gather(
                    columns,
                    &current[..count],
                    &next[..count],
                    &current[..count],
                )?;
                for row in 0..count {
                    let residues = block.residues(
                        row,
                        adapter,
                        prepared,
                        copy_challenges,
                        profile_challenges,
                    )?;
                    if residues.iter().any(|residue| *residue != F::ZERO) {
                        return Err(ProofManagedNoteStarkErrorV1::Constraint);
                    }
                }
                Ok(())
            },
        )
        .collect::<Vec<_>>();
    results.into_iter().collect()
}
type NoteLdeColumnsV1<'a> = (&'a [Vec<F>], &'a [Vec<F>], &'a [Vec<F>]);

/// Each candidate uses fresh source bytes whitened by a profile-specific
/// stream from a separate secret draw. Even conditioned on that stream, XOR
/// preserves independent uniform source draws for canonical rejection sampling.
struct NoteQuotientMaskRngV1<'a, R> {
    source: &'a mut R,
    stream: shake::Shake256Reader,
    poisoned: bool,
}

impl<'a, R: TryRng> NoteQuotientMaskRngV1<'a, R> {
    fn new(source: &'a mut R, domain: &[u8]) -> Result<Self, ProofManagedNoteStarkErrorV1> {
        use shake::{ExtendableOutput, Shake256, Update};
        let mut seed = zeroize::Zeroizing::new([0_u8; 64]);
        source
            .try_fill_bytes(seed.as_mut())
            .map_err(|_| ProofManagedNoteStarkErrorV1::Randomness)?;
        let mut state = Shake256::default();
        state.update(domain);
        state.update(seed.as_slice());
        Ok(Self {
            source,
            stream: state.finalize_xof(),
            poisoned: false,
        })
    }
}

impl<R: TryRng> TryRng for NoteQuotientMaskRngV1<'_, R> {
    type Error = ProofManagedNoteStarkErrorV1;
    fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
        let mut bytes = zeroize::Zeroizing::new([0_u8; 4]);
        self.try_fill_bytes(bytes.as_mut())?;
        Ok(u32::from_le_bytes(*bytes))
    }
    fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
        let mut bytes = zeroize::Zeroizing::new([0_u8; 8]);
        self.try_fill_bytes(bytes.as_mut())?;
        Ok(u64::from_le_bytes(*bytes))
    }
    fn try_fill_bytes(&mut self, output: &mut [u8]) -> Result<(), Self::Error> {
        use shake::XofReader;
        // Keep one source call and one uninterrupted XOF stream on success.
        // A partial draw must not leave bytes in the destination or allow an
        // interrupted stream to be reused after an error or caught unwind.
        super::prover_randomness::guarded_entropy_write_v1(output, |output| {
            if self.poisoned {
                return Err(ProofManagedNoteStarkErrorV1::Randomness);
            }
            self.poisoned = true;
            self.source
                .try_fill_bytes(output)
                .map_err(|_| ProofManagedNoteStarkErrorV1::Randomness)?;
            let mut pad = zeroize::Zeroizing::new([0_u8; 64]);
            for chunk in output.chunks_mut(pad.len()) {
                self.stream.read(&mut pad[..chunk.len()]);
                for (byte, tweak) in chunk.iter_mut().zip(pad.iter()) {
                    *byte ^= *tweak;
                }
            }
            self.poisoned = false;
            Ok(())
        })
    }
}

#[allow(clippy::too_many_arguments)]
fn composition_lane_coefficients_v1<A: ProofManagedNoteStarkAdapterV1>(
    adapter: &A,
    prepared: &PreparedNoteProfileV1,
    lde_columns: NoteLdeColumnsV1<'_>,
    copy_challenges: NoteCopyChallengesV1,
    profile_challenges: &A::ProfileChallenges,
    alphas: &[Vec<E>],
    rng: &mut impl TryRng,
    boundary_draws: mask_inventory::Draws,
    mode: NoteProverModeV1,
) -> Result<Vec<Vec<Vec<E>>>, ProofManagedNoteStarkErrorV1> {
    let (base_lde, aux_lde, fixed_lde) = lde_columns;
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
    let evaluation_log2 = quotient_evaluation_log2_v1(prepared)?;
    let evaluation_size = checked_trace_size_v1(evaluation_log2)?;
    canonical_columns_v1(fixed_lde, prepared.fixed_width, evaluation_size)?;
    let inverse_vanishing_period = aggregate::trace_vanishing_inverse_period_v1(
        prepared.trace_log2,
        prepared.layout.common_lde_log2(),
        F(GOLDILOCKS_GENERATOR_V1),
    )
    .map_err(map_aggregate_error_v1)?;
    let next_stride = prepared
        .layout
        .trace_groups()
        .first()
        .ok_or(ProofManagedNoteStarkErrorV1::Internal)?
        .next_stride(prepared.layout.common_lde_log2())
        .map_err(map_aggregate_error_v1)?;
    // The quotient is a polynomial of degree at most `maximum_quotient_degree_v1`, so its
    // values on the LDE points whose index is a multiple of `stride` determine every chunk.
    let stride = lde_size / evaluation_size;
    let mut lanes = ZeroizingExtensionFieldMatrixV1::from(
        (0..PROOF_MANAGED_NOTE_SECURITY_LANES_V1)
            .map(|_| Vec::new())
            .collect::<Vec<_>>(),
    );
    for lane in lanes.iter_mut() {
        lane.try_reserve_exact(evaluation_size)
            .map_err(|_| ProofManagedNoteStarkErrorV1::Resource)?;
    }
    // Keep one canonical row batch at a time. The shared vanishing table has
    // one entry per blowup coordinate; every row retains the same quotient
    // divisor without a domain-point buffer or per-row exponentiation/inversion.
    // Indexed collection and serial reduction preserve lane and error order.
    for batch_start in (0..evaluation_size).step_by(aggregate::DEEP_FRI_BASE_BATCH_ROWS_V1) {
        let batch_end = batch_start
            .checked_add(aggregate::DEEP_FRI_BASE_BATCH_ROWS_V1)
            .map_or(evaluation_size, |end| end.min(evaluation_size));
        let blocks = (batch_start..batch_end)
            .into_par_iter()
            .step_by(NOTE_ROW_BLOCK_V1)
            .map_init(
                || NoteRowBlockV1::new(prepared, stride, next_stride),
                |block, first| {
                    let block = block.as_mut().map_err(|error| *error)?;
                    let last = first.saturating_add(NOTE_ROW_BLOCK_V1).min(batch_end);
                    let (current, next, count) =
                        block_rows_v1(first, last, stride, next_stride, lde_size);
                    let fixed_current = current.map(|index| index / stride);
                    block.gather(
                        lde_columns,
                        &current[..count],
                        &next[..count],
                        &fixed_current[..count],
                    )?;
                    let mut values = Vec::new();
                    values
                        .try_reserve_exact(count)
                        .map_err(|_| ProofManagedNoteStarkErrorV1::Resource)?;
                    for (row, index) in current[..count].iter().enumerate() {
                        let residues = block.residues(
                            row,
                            adapter,
                            prepared,
                            copy_challenges,
                            profile_challenges,
                        )?;
                        let inverse_vanishing =
                            inverse_vanishing_period[index % inverse_vanishing_period.len()];
                        let mut value = [E::ZERO; PROOF_MANAGED_NOTE_SECURITY_LANES_V1];
                        for (lane, slot) in value.iter_mut().enumerate() {
                            *slot = residues
                                .weighted_sum(&alphas[lane])?
                                .mul_base(inverse_vanishing);
                        }
                        values.push(ZeroizingExtensionFieldRowV1(value));
                    }
                    Ok(values)
                },
            )
            .collect::<Vec<Result<_, ProofManagedNoteStarkErrorV1>>>();
        for block in blocks {
            for row in block? {
                for (lane, value) in lanes.iter_mut().zip(row.iter().copied()) {
                    lane.push(value);
                }
            }
        }
    }
    mode.admit_quotient_v1(&mut lanes, evaluation_log2, prepared)?;
    let mut compositions = ZeroizingExtensionFieldCubeV1(Vec::new());
    compositions
        .try_reserve_exact(lanes.len())
        .map_err(|_| ProofManagedNoteStarkErrorV1::Resource)?;
    let parameters = prepared.protocol.parameters;
    // Tests build an unmasked control proof under a reserved prefix; no other build has it.
    #[cfg(test)]
    if parameters.proof_magic == quotient_mask_audit::UNMASKED_CONTROL_MAGIC_V1 {
        for lane in lanes.iter() {
            compositions.push(
                aggregate::split_composition_subgroup_coefficients_v1(
                    lane,
                    evaluation_log2,
                    parameters,
                    &prepared.layout,
                )
                .map_err(map_aggregate_error_v1)?,
            );
        }
        return Ok(compositions.into_inner());
    }
    let domain = parameters
        .quotient_mask_domain
        .ok_or(ProofManagedNoteStarkErrorV1::InvalidProfile)?;
    let geometry =
        super::composition_masking::QuotientChunkGeometryV1::new_v1(&prepared.layout, parameters)
            .map_err(map_aggregate_error_v1)?;
    let mut mask_rng = NoteQuotientMaskRngV1::new(rng, domain)?;
    boundary_draws.sample(&mut mask_rng, |counted| {
        for lane in lanes.iter_mut() {
            compositions.push(
                geometry
                    .blinded_subgroup_coefficients_v1(
                        core::mem::take(lane),
                        evaluation_log2,
                        counted,
                    )
                    .map_err(map_aggregate_error_v1)?,
            );
        }
        Ok(())
    })?;
    Ok(compositions.into_inner())
}
/// The verifier opens codewords, while the DEEP builder works on their exact coefficients.
fn evaluate_composition_lanes_v1(
    coefficients: &[Vec<Vec<E>>],
    lde_log2: u8,
) -> Result<ZeroizingExtensionFieldCubeV1, ProofManagedNoteStarkErrorV1> {
    let mut lanes = ZeroizingExtensionFieldCubeV1(Vec::new());
    lanes
        .try_reserve_exact(coefficients.len())
        .map_err(|_| ProofManagedNoteStarkErrorV1::Resource)?;
    for lane in coefficients {
        lanes.push(
            aggregate::evaluate_composition_coefficients_v1(lane, lde_log2)
                .map_err(map_aggregate_error_v1)?,
        );
    }
    Ok(lanes)
}

/// Smallest LDE subgroup that determines the quotient: more points than its maximum degree,
/// and at least the native trace, so every next-row index of a point is again a point.
fn quotient_evaluation_log2_v1(
    prepared: &PreparedNoteProfileV1,
) -> Result<u8, ProofManagedNoteStarkErrorV1> {
    let points = maximum_quotient_degree_v1(
        prepared.trace_size,
        prepared.protocol.maximum_constraint_degree,
    )?
    .checked_add(1)
    .and_then(usize::checked_next_power_of_two)
    .ok_or(ProofManagedNoteStarkErrorV1::InvalidProfile)?
    .max(prepared.trace_size);
    let log2 = u8::try_from(points.trailing_zeros())
        .map_err(|_| ProofManagedNoteStarkErrorV1::InvalidProfile)?;
    if log2 > prepared.layout.common_lde_log2() {
        return Err(ProofManagedNoteStarkErrorV1::InvalidProfile);
    }
    Ok(log2)
}
/// Degrees combined per task when mixing column coefficients.
const MIXED_COEFFICIENT_CHUNK_V1: usize = 1 << 8;
/// Build one lane's DEEP-ALI/FRI base codeword from the masked column polynomials.
///
/// `base_coefficients` and `aux_coefficients` are the coefficients of the polynomials whose
/// coset evaluations the trace commitments hold. Mix by degree, divide at the two DEEP points,
/// and evaluate the sum of the two quotients with a single forward coset FFT.
fn mixed_deep_fri_base_v1(
    base_coefficients: &[Vec<F>],
    aux_coefficients: &[Vec<F>],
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
    let rows = layout.common_lde_size();
    let trace_len = base_coefficients
        .first()
        .map(Vec::len)
        .ok_or(ProofManagedNoteStarkErrorV1::Internal)?;
    if base_coefficients.len() != trace_mix.base_current.len()
        || base_coefficients.len() != trace_mix.base_next.len()
        || aux_coefficients.len() != trace_mix.aux_current.len()
        || aux_coefficients.len() != trace_mix.aux_next.len()
        || composition.len() != mix.composition.len()
        || deep_trace.base_current.len() != base_coefficients.len()
        || deep_trace.base_next.len() != base_coefficients.len()
        || deep_trace.aux_current.len() != aux_coefficients.len()
        || deep_trace.aux_next.len() != aux_coefficients.len()
        || deep_composition.len() != composition.len()
        || trace_len == 0
        || trace_len > rows
        || composition.iter().any(|chunk| chunk.len() > rows)
        || base_coefficients
            .iter()
            .chain(aux_coefficients)
            .any(|column| column.len() != trace_len)
    {
        return Err(ProofManagedNoteStarkErrorV1::Internal);
    }
    let trace_group = layout
        .trace_groups()
        .first()
        .filter(|_| layout.trace_groups().len() == 1)
        .ok_or(ProofManagedNoteStarkErrorV1::InvalidProfile)?;
    let lde_log2 = layout.common_lde_log2();
    let native_root = goldilocks_primitive_root_v1(trace_group.native_trace_log2)
        .map_err(map_transparent_error_v1)?;
    let lde_root = goldilocks_primitive_root_v1(lde_log2).map_err(map_transparent_error_v1)?;
    let length = composition.iter().map(Vec::len).fold(trace_len, usize::max);
    let mut current_coefficients = ZeroizingExtensionFieldValuesV1(Vec::new());
    let mut next_coefficients = ZeroizingExtensionFieldValuesV1(Vec::new());
    for coefficients in [&mut current_coefficients, &mut next_coefficients] {
        coefficients
            .0
            .try_reserve_exact(length)
            .map_err(|_| ProofManagedNoteStarkErrorV1::Resource)?;
        coefficients.0.resize(length, E::ZERO);
    }
    current_coefficients
        .0
        .par_chunks_mut(MIXED_COEFFICIENT_CHUNK_V1)
        .zip(
            next_coefficients
                .0
                .par_chunks_mut(MIXED_COEFFICIENT_CHUNK_V1),
        )
        .enumerate()
        .for_each(|(chunk, (current, next))| {
            let first = chunk * MIXED_COEFFICIENT_CHUNK_V1;
            for (offset, (current, next)) in current.iter_mut().zip(next).enumerate() {
                let degree = first + offset;
                let mut current_sum = GoldilocksFp4DotV1::default();
                let mut next_sum = GoldilocksFp4DotV1::default();
                if degree < trace_len {
                    for (column_index, column) in base_coefficients.iter().enumerate() {
                        let value = column[degree];
                        current_sum.add_product(trace_mix.base_current[column_index], value);
                        next_sum.add_product(trace_mix.base_next[column_index], value);
                    }
                    for (column_index, column) in aux_coefficients.iter().enumerate() {
                        let value = column[degree];
                        current_sum.add_product(trace_mix.aux_current[column_index], value);
                        next_sum.add_product(trace_mix.aux_next[column_index], value);
                    }
                }
                *current = current_sum.finish();
                for (chunk, weight) in composition.iter().zip(&mix.composition) {
                    if let Some(&coefficient) = chunk.get(degree) {
                        *current = current.add(coefficient.mul(*weight));
                    }
                }
                *next = next_sum.finish();
            }
        });
    let current_offset = deep_trace
        .base_current
        .iter()
        .zip(&trace_mix.base_current)
        .chain(deep_trace.aux_current.iter().zip(&trace_mix.aux_current))
        .chain(deep_composition.iter().zip(&mix.composition))
        .fold(E::ZERO, |sum, (value, coefficient)| {
            sum.add(value.mul(*coefficient))
        });
    let next_offset = deep_trace
        .base_next
        .iter()
        .zip(&trace_mix.base_next)
        .chain(deep_trace.aux_next.iter().zip(&trace_mix.aux_next))
        .fold(E::ZERO, |sum, (value, coefficient)| {
            sum.add(value.mul(*coefficient))
        });
    // Linearity moves the random mix ahead of division. The two remainders
    // must be the same openings already absorbed into the transcript.
    let current_remainder = divide_by_linear_v1(&mut current_coefficients.0, deep_point);
    let next_remainder =
        divide_by_linear_v1(&mut next_coefficients.0, deep_point.mul_base(native_root));
    if current_remainder != current_offset || next_remainder != next_offset {
        return Err(ProofManagedNoteStarkErrorV1::Composition);
    }
    for (current, next) in current_coefficients.0.iter_mut().zip(&next_coefficients.0) {
        *current = current.add(*next);
    }
    goldilocks_fp4_evaluate_coset_v1(
        &current_coefficients.0,
        rows,
        lde_root,
        F(GOLDILOCKS_GENERATOR_V1),
    )
    .map_err(map_transparent_error_v1)
}
/// Replace the coefficients of P by those of (P(X)-P(z))/(X-z), returning P(z).
/// The high slot becomes zero. The loop length depends only on public geometry.
fn divide_by_linear_v1(coefficients: &mut [E], z: E) -> E {
    let mut carry = E::ZERO;
    for slot in coefficients.iter_mut().rev() {
        let coefficient = *slot;
        *slot = carry;
        carry = coefficient.add(carry.mul(z));
    }
    carry
}

fn absorb_grinding_nonce_v1(
    transcript: &mut TransparentTranscriptV1,
    nonce: u64,
) -> Result<(), ProofManagedNoteStarkErrorV1> {
    transcript
        .absorb(NOTE_GRINDING_LABEL_V1, &[&nonce.to_be_bytes()])
        .map_err(map_transparent_error_v1)
}
/// Whether the prover may commit to columns that violate the AIR.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NoteProverModeV1 {
    /// Refuse any constraint or copy violation before the first commitment.
    Honest,
    /// Test-only dishonest prover: skip the native pre-check, build the copy products even
    /// when they do not close, and drop the quotient coefficients above the admitted degree
    /// instead of refusing them. The verifier alone must then refuse the proof.
    #[cfg(test)]
    Forged,
}
impl NoteProverModeV1 {
    /// Fit each composition lane (values on the quotient subgroup) to the admitted degree.
    /// An honest quotient already fits; the split that follows refuses any excess.
    fn admit_quotient_v1(
        self,
        lanes: &mut [Vec<E>],
        evaluation_log2: u8,
        prepared: &PreparedNoteProfileV1,
    ) -> Result<(), ProofManagedNoteStarkErrorV1> {
        match self {
            Self::Honest => {
                let _ = (lanes, evaluation_log2, prepared);
                Ok(())
            }
            #[cfg(test)]
            Self::Forged => truncate_forged_quotient_v1(lanes, evaluation_log2, prepared),
        }
    }
}
/// Test-only: replace each lane by the lowest admitted coefficients of its interpolant.
#[cfg(test)]
fn truncate_forged_quotient_v1(
    lanes: &mut [Vec<E>],
    evaluation_log2: u8,
    prepared: &PreparedNoteProfileV1,
) -> Result<(), ProofManagedNoteStarkErrorV1> {
    let parameters = prepared.protocol.parameters;
    let admitted = if parameters.masked_note_quotient_v1() {
        super::composition_masking::QuotientChunkGeometryV1::new_v1(&prepared.layout, parameters)
            .map_err(map_aggregate_error_v1)?
            .stride_v1()
    } else {
        prepared
            .layout
            .fri_degree_cap(parameters)
            .map_err(map_aggregate_error_v1)?
    }
    .checked_mul(parameters.composition_degree_chunks)
    .ok_or(ProofManagedNoteStarkErrorV1::Internal)?;
    let size = checked_trace_size_v1(evaluation_log2)?;
    let root = goldilocks_primitive_root_v1(evaluation_log2).map_err(map_transparent_error_v1)?;
    let shift = F(GOLDILOCKS_GENERATOR_V1);
    let inverse_shift = shift.inv().ok_or(ProofManagedNoteStarkErrorV1::Internal)?;
    for lane in lanes {
        super::transparent_stark::goldilocks_fp4_ifft_v1(lane, root)
            .map_err(map_transparent_error_v1)?;
        let mut power = F::ONE;
        for coefficient in lane.iter_mut() {
            *coefficient = coefficient.mul_base(power);
            power = power.mul(inverse_shift);
        }
        lane.truncate(admitted.min(size));
        *lane = goldilocks_fp4_evaluate_coset_v1(lane, size, root, shift)
            .map_err(map_transparent_error_v1)?;
    }
    Ok(())
}
/// Opaque proof construction output that has not passed independent verification.
///
/// Only the shared builder can create this value. Releasing its owned wire bytes
/// consumes it and runs the complete verifier against the caller's public adapter.
pub struct ProofManagedNoteCandidateV1 {
    // Rejection, cancellation and unwinding must erase unpublished wire bytes.
    encoded: zeroize::Zeroizing<Vec<u8>>,
}
impl core::fmt::Debug for ProofManagedNoteCandidateV1 {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter
            .debug_struct("ProofManagedNoteCandidateV1")
            .field("encoded_len", &self.encoded.len())
            .finish_non_exhaustive()
    }
}
impl ProofManagedNoteCandidateV1 {
    /// Verify the candidate against independently reconstructed public inputs.
    ///
    /// No bytes are returned on failure. This is the sole owned-byte extraction
    /// operation, with no unchecked conversion or verification skip mode.
    pub(crate) fn verify_into_bytes_v1<A: ProofManagedNoteStarkAdapterV1>(
        mut self,
        adapter: &A,
    ) -> Result<Vec<u8>, ProofManagedNoteStarkErrorV1> {
        verify_proof_managed_note_stark_v1(adapter, &self.encoded)?;
        Ok(core::mem::take(&mut *self.encoded))
    }
}
/// Test-only dishonest prover: commit to `base_columns` as they are and return the wire
/// without verifying it (see [`NoteProverModeV1::Forged`]).
#[cfg(test)]
pub(crate) fn prove_forged_proof_managed_note_stark_v1_with_rng<
    A: ProofManagedNoteStarkAdapterV1,
    R: TryRng,
>(
    adapter: &A,
    base_columns: &[Vec<F>],
    rng: &mut R,
) -> Result<Vec<u8>, ProofManagedNoteStarkErrorV1> {
    prove_note_stark_v1(adapter, base_columns, rng, NoteProverModeV1::Forged)
        .map(|mut candidate| core::mem::take(&mut *candidate.encoded))
}
/// Construct an opaque canonical proof candidate with injected masking entropy.
///
/// The caller supplies exact native base columns; the adapter reconstructs all
/// statement-derived fixed policy and deterministic auxiliary columns. The
/// emitted candidate must pass independent verification before owned bytes can be extracted.
pub fn prove_proof_managed_note_stark_v1_with_rng<A: ProofManagedNoteStarkAdapterV1, R: TryRng>(
    adapter: &A,
    base_columns: &[Vec<F>],
    rng: &mut R,
) -> Result<ProofManagedNoteCandidateV1, ProofManagedNoteStarkErrorV1> {
    prove_note_stark_v1(adapter, base_columns, rng, NoteProverModeV1::Honest)
}
fn prove_note_stark_v1<A: ProofManagedNoteStarkAdapterV1, R: TryRng>(
    adapter: &A,
    base_columns: &[Vec<F>],
    rng: &mut R,
    mode: NoteProverModeV1,
) -> Result<ProofManagedNoteCandidateV1, ProofManagedNoteStarkErrorV1> {
    let phase_invocation = ProofPhaseInvocationV1::new_managed_note();
    let mut phases = ManagedNotePhaseCursorV1::new(phase_invocation.as_ref());
    // Keep the original statement, RNG and ownership order in one synchronous scope.
    let result = (|| {
        phases.advance(ProofPhaseV1::ProfilePreparation);
        let prepared = prepare_note_profile_v1(adapter)?;
        canonical_columns_v1(base_columns, prepared.base_width, prepared.trace_size)?;
        let public_digest = adapter.public_input_digest_v1()?;
        let lde_log2 = prepared.layout.common_lde_log2();
        let lde_size = prepared.layout.common_lde_size();
        phases.advance(ProofPhaseV1::BaseLde);
        let inventory = prepared.mask_inventory_v1()?;
        let (base_lde, base_coefficients) = inventory.base.sample(rng, |counted| {
            masked_lde_columns_v1(base_columns, prepared.trace_log2, lde_log2, counted)
        })?;
        phases.advance(ProofPhaseV1::BaseCommitment);
        let base_tree = aggregate::row_tree_v1(
            prepared.protocol.domains.digest_context,
            prepared.protocol.domains.base_leaf,
            prepared.protocol.domains.base_node,
            0,
            &base_lde,
            lde_size,
        )
        .map_err(map_aggregate_error_v1)?;
        phases.advance(ProofPhaseV1::AuxiliaryConstruction);
        let mut transcript = new_note_transcript_v1(&prepared, &public_digest)?;
        let mut trace_group_proofs = vec![aggregate::AggregateTraceGroupProofV1 {
            base_root: base_tree.root(),
            aux_root: PrivacyOuterDigestV1::default(),
            base_frontier: Vec::new(),
            aux_frontier: Vec::new(),
        }];
        aggregate::absorb_base_roots_v1(
            &mut transcript,
            &prepared.protocol.domains,
            &trace_group_proofs,
        )
        .map_err(map_aggregate_error_v1)?;
        let copy_challenges = derive_note_copy_challenges_v1(&mut transcript)?;
        let profile_challenges =
            adapter.derive_profile_challenges_v1(&mut transcript, copy_challenges)?;
        let copy_aux = match mode {
            NoteProverModeV1::Honest => {
                ZeroizingBaseFieldMatrixV1::from(build_note_copy_aux_columns_v1(
                    base_columns,
                    &prepared.fixed_columns,
                    copy_challenges,
                    prepared.trace_size,
                )?)
            }
            // A forger commits to the products whether or not they close.
            #[cfg(test)]
            NoteProverModeV1::Forged => {
                let (rows, _balanced) = note_copy_aux_rows_v1(
                    base_columns,
                    &prepared.fixed_columns,
                    copy_challenges,
                    prepared.trace_size,
                )?;
                ZeroizingBaseFieldMatrixV1::from(rows_to_columns_v1(&rows, NOTE_COPY_AUX_WIDTH_V1)?)
            }
        };
        let mut profile_aux =
            ZeroizingBaseFieldMatrixV1::from(adapter.build_profile_aux_columns_v1(
                base_columns,
                &copy_aux,
                &prepared.fixed_columns,
                copy_challenges,
                &profile_challenges,
            )?);
        canonical_columns_v1(
            &profile_aux,
            adapter.profile_aux_width_v1(),
            prepared.trace_size,
        )?;
        let mut aux_columns = copy_aux;
        aux_columns.append(&mut profile_aux);
        canonical_columns_v1(&aux_columns, prepared.aux_width, prepared.trace_size)?;
        phases.advance(ProofPhaseV1::NativeConstraints);
        if mode == NoteProverModeV1::Honest {
            validate_native_constraints_v1(
                adapter,
                &prepared,
                base_columns,
                &aux_columns,
                copy_challenges,
                &profile_challenges,
            )?;
        }
        phases.advance(ProofPhaseV1::AuxiliaryLde);
        let (aux_lde, aux_coefficients) = inventory.aux.sample(rng, |counted| {
            masked_lde_columns_v1(&aux_columns, prepared.trace_log2, lde_log2, counted)
        })?;
        phases.advance(ProofPhaseV1::AuxiliaryCommitment);
        let aux_tree = aggregate::row_tree_v1(
            prepared.protocol.domains.digest_context,
            prepared.protocol.domains.aux_leaf,
            prepared.protocol.domains.aux_node,
            0,
            &aux_lde,
            lde_size,
        )
        .map_err(map_aggregate_error_v1)?;
        phases.advance(ProofPhaseV1::FixedLdeAndChallenges);
        trace_group_proofs[0].aux_root = aux_tree.root();
        aggregate::absorb_aux_roots_v1(
            &mut transcript,
            &prepared.protocol.domains,
            &trace_group_proofs,
        )
        .map_err(map_aggregate_error_v1)?;
        let alphas = derive_constraint_alphas_v1(&mut transcript, prepared.constraint_count)?;
        // Fixed policy has no commitment or opening on the full LDE. Evaluate only the
        // subgroup consumed by the quotient; its point i equals full-domain point i * stride.
        let fixed_lde = fixed_lde_columns_v1(
            &prepared.fixed_columns,
            prepared.trace_log2,
            quotient_evaluation_log2_v1(&prepared)?,
        )?;
        phases.advance(ProofPhaseV1::CompositionValues);
        let composition_coefficients =
            ZeroizingExtensionFieldCubeV1::from(composition_lane_coefficients_v1(
                adapter,
                &prepared,
                (&base_lde, &aux_lde, &fixed_lde),
                copy_challenges,
                &profile_challenges,
                &alphas,
                rng,
                inventory.boundary,
                mode,
            )?);
        drop(fixed_lde);
        let compositions = evaluate_composition_lanes_v1(&composition_coefficients, lde_log2)?;
        phases.advance(ProofPhaseV1::CompositionCommitments);
        let mut composition_trees = Vec::with_capacity(PROOF_MANAGED_NOTE_SECURITY_LANES_V1);
        let mut composition_roots = Vec::with_capacity(PROOF_MANAGED_NOTE_SECURITY_LANES_V1);
        for lane in 0..PROOF_MANAGED_NOTE_SECURITY_LANES_V1 {
            let tree = aggregate::composition_tree_v1(
                &prepared.protocol.domains,
                lane,
                &compositions[lane],
            )
            .map_err(map_aggregate_error_v1)?;
            composition_roots.push(tree.root());
            composition_trees.push(tree);
        }
        aggregate::absorb_composition_roots_v1(
            &mut transcript,
            prepared.protocol.parameters,
            &prepared.protocol.domains,
            &composition_roots,
        )
        .map_err(map_aggregate_error_v1)?;
        phases.advance(ProofPhaseV1::FriMaskOracles);
        let fri_masks = inventory.fri.sample(rng, |counted| {
            aggregate::build_fri_mask_oracles_v1(
                prepared.protocol.parameters,
                &prepared.protocol.domains,
                &prepared.layout,
                counted,
            )
            .map_err(map_aggregate_error_v1)
        })?;
        let fri_mask_roots = fri_masks
            .iter()
            .map(|mask| mask.tree.root())
            .collect::<Vec<_>>();
        aggregate::absorb_fri_mask_roots_v1(
            &mut transcript,
            prepared.protocol.parameters,
            &prepared.protocol.domains,
            &fri_mask_roots,
        )
        .map_err(map_aggregate_error_v1)?;
        phases.advance(ProofPhaseV1::DeepEvaluations);
        let trace_materials = vec![aggregate::AggregateTraceGroupMaterialV1 {
            base_lde: base_lde.into_inner(),
            aux_lde: aux_lde.into_inner(),
            base_tree,
            aux_tree,
        }];
        let deep_point = aggregate::derive_deep_point_v1(
            &mut transcript,
            prepared.protocol.parameters,
            &prepared.layout,
        )
        .map_err(map_aggregate_error_v1)?;
        let [(base_current, base_next), (aux_current, aux_next)] =
            evaluate_masked_coefficients_at_deep_v1(
                &base_coefficients,
                &aux_coefficients,
                prepared.trace_log2,
                deep_point,
            )?;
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
            composition_values: composition_coefficients
                .iter()
                .map(|lane| {
                    lane.iter()
                        .map(|chunk| {
                            aggregate::evaluate_fp4_coefficients_at_fp4_v1(chunk, deep_point)
                                .coefficients()
                                .map(F::value)
                        })
                        .collect()
                })
                .collect(),
        };
        aggregate::validate_deep_proof_shape_v1(
            &deep,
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
        phases.advance(ProofPhaseV1::FriLayers);
        let mut fri_lanes = Vec::with_capacity(PROOF_MANAGED_NOTE_SECURITY_LANES_V1);
        for lane in 0..PROOF_MANAGED_NOTE_SECURITY_LANES_V1 {
            let mut fri_base = ZeroizingExtensionFieldValuesV1::from(mixed_deep_fri_base_v1(
                &base_coefficients,
                &aux_coefficients,
                &composition_coefficients[lane],
                &deep,
                deep_point,
                &mixes[lane],
                lane,
                prepared.protocol.parameters,
                &prepared.layout,
            )?);
            aggregate::add_fri_mask_oracle_v1(&mut fri_base, &fri_masks[lane])
                .map_err(map_aggregate_error_v1)?;
            fri_lanes.push(
                aggregate::build_fri_lane_v1(
                    prepared.protocol.parameters,
                    &prepared.protocol.domains,
                    &prepared.layout,
                    lane,
                    fri_base.into_inner(),
                    &mut transcript,
                )
                .map_err(map_aggregate_error_v1)?,
            );
        }
        phases.advance(ProofPhaseV1::Nonce);
        let grinding_state = transcript.state();
        let grinding_nonce = grind_nonce_v1(
            prepared.protocol.domains.digest_context,
            &grinding_state,
            PROOF_MANAGED_NOTE_GRINDING_BITS_V1,
        )
        .map_err(map_transparent_error_v1)?;
        absorb_grinding_nonce_v1(&mut transcript, grinding_nonce)?;
        phases.advance(ProofPhaseV1::Openings);
        let query_indices = aggregate::query_indices_v1(
            &transcript,
            prepared.protocol.parameters,
            &prepared.protocol.domains,
            &prepared.layout,
        )
        .map_err(map_aggregate_error_v1)?;
        inventory.openings.check(&query_indices)?;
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
        for (group, (base_frontier, aux_frontier)) in
            trace_group_proofs.iter_mut().zip(trace_frontiers)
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
        phases.advance(ProofPhaseV1::Encode);
        let encoded = aggregate::encode_proof_with_deep_v1(
            &proof,
            &deep,
            prepared.protocol.parameters,
            &prepared.layout,
        )
        .map_err(map_aggregate_error_v1)?;
        let candidate = ProofManagedNoteCandidateV1 {
            encoded: zeroize::Zeroizing::new(encoded),
        };
        phases.finish(true);
        Ok(candidate)
    })();
    if result.is_err() {
        // Normal failure includes cleanup of the closure's locals. Unwind stays incomplete.
        phases.finish(false);
    }
    result
}
/// Class of an opened-row residue failure, as the aggregate callback reports it.
///
/// Classification only: every failure stays a failure. `map_aggregate_error_v1`
/// maps the returned value back, so a failed allocation stays `Resource`, a
/// broken local invariant `Internal` and a broken profile `InvalidProfile`.
/// In `all_constraint_residues_v1` and the compiled adapters these three come
/// from allocation and from the compiled profile, never from opened values.
/// Every other failure stays a constraint opening that the proof does not
/// satisfy, as before.
fn opened_row_residue_error_v1(
    error: ProofManagedNoteStarkErrorV1,
) -> aggregate::AggregateStarkErrorV1 {
    match error {
        ProofManagedNoteStarkErrorV1::Resource => {
            aggregate::AggregateStarkErrorV1::AllocationFailure
        }
        ProofManagedNoteStarkErrorV1::Internal => {
            aggregate::AggregateStarkErrorV1::InternalInvariant
        }
        ProofManagedNoteStarkErrorV1::InvalidProfile => {
            aggregate::AggregateStarkErrorV1::InvalidLayout
        }
        ProofManagedNoteStarkErrorV1::InvalidTrace
        | ProofManagedNoteStarkErrorV1::Copy
        | ProofManagedNoteStarkErrorV1::Constraint
        | ProofManagedNoteStarkErrorV1::ProofWire
        | ProofManagedNoteStarkErrorV1::TraceOpening
        | ProofManagedNoteStarkErrorV1::Composition
        | ProofManagedNoteStarkErrorV1::Fri
        | ProofManagedNoteStarkErrorV1::Transcript
        | ProofManagedNoteStarkErrorV1::Randomness => {
            aggregate::AggregateStarkErrorV1::ConstraintOpening
        }
    }
}
struct NoteOpenedRowEvaluatorV1<'a, A: ProofManagedNoteStarkAdapterV1> {
    adapter: &'a A,
    prepared: &'a PreparedNoteProfileV1,
    fixed_openings: &'a std::collections::BTreeMap<usize, Vec<F>>,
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
        let fixed = self
            .fixed_openings
            .get(&query_index)
            .ok_or(aggregate::AggregateStarkErrorV1::ConstraintOpening)?;
        let residues = all_constraint_residues_v1(
            self.adapter,
            self.prepared,
            (&opening.base_current, &opening.base_next),
            (&opening.aux_current, &opening.aux_next),
            fixed,
            self.copy_challenges,
            self.profile_challenges,
        )
        .map_err(opened_row_residue_error_v1)?;
        let x = F(GOLDILOCKS_GENERATOR_V1).mul(self.lde_root.pow(query_index as u128));
        let inverse_vanishing = x
            .pow(self.prepared.trace_size as u128)
            .sub(F::ONE)
            .inv()
            .ok_or(aggregate::AggregateStarkErrorV1::ConstraintOpening)?;
        let composition = residues
            .weighted_sum(alphas)
            .map_err(opened_row_residue_error_v1)?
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
/// Degree of the base-field curve that carries one Fp4 vector.
///
/// Every Fp4 value is `c0 + c1*theta + c2*theta^2 + c3*theta^3` with base-field `c_i`
/// and `theta^4 = 7`, so an opened row is a cubic in `theta` with base-field
/// coefficient vectors.
const NOTE_DEEP_POINT_CURVE_DEGREE_V1: usize = 3;
/// Evaluate the cubic through one Fp4 vector at a base-field node.
fn deep_point_curve_row_v1(values: &[E], node: F) -> Result<Vec<F>, ProofManagedNoteStarkErrorV1> {
    let mut row = Vec::new();
    row.try_reserve_exact(values.len())
        .map_err(|_| ProofManagedNoteStarkErrorV1::Resource)?;
    row.extend(values.iter().map(|value| {
        value
            .coefficients()
            .iter()
            .rev()
            .fold(F::ZERO, |sum, coefficient| sum.mul(node).add(*coefficient))
    }));
    Ok(row)
}
/// Lagrange weights at the Fp4 generator for the base-field nodes `0..node_count`.
fn deep_point_curve_weights_v1(node_count: usize) -> Result<Vec<E>, ProofManagedNoteStarkErrorV1> {
    let theta = E::from_coefficients([F::ZERO, F::ONE, F::ZERO, F::ZERO])
        .ok_or(ProofManagedNoteStarkErrorV1::Internal)?;
    let nodes = (0..node_count)
        .map(|node| u64::try_from(node).map(F))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| ProofManagedNoteStarkErrorV1::InvalidProfile)?;
    nodes
        .iter()
        .enumerate()
        .map(|(index, node)| {
            let mut numerator = E::ONE;
            let mut denominator = F::ONE;
            for (other_index, other) in nodes.iter().enumerate() {
                if other_index != index {
                    numerator = numerator.mul(theta.sub(E::from_base(*other)));
                    denominator = denominator.mul(node.sub(*other));
                }
            }
            denominator
                .inv()
                .map(|inverse| numerator.mul_base(inverse))
                .ok_or(ProofManagedNoteStarkErrorV1::Internal)
        })
        .collect()
}
/// Highest-order finite difference of values taken at consecutive integer nodes.
///
/// It is zero exactly when the values lie on a polynomial of degree below
/// `values.len() - 1`.
fn highest_finite_difference_v1(values: &[E]) -> E {
    let mut differences = values.to_vec();
    while differences.len() > 1 {
        for index in 0..differences.len() - 1 {
            differences[index] = differences[index + 1].sub(differences[index]);
        }
        differences.pop();
    }
    differences.first().copied().unwrap_or(E::ZERO)
}
/// Check the complete AIR at the transcript-derived out-of-domain point.
///
/// The per-query callback checks the constraint quotient only on sampled rows of the
/// evaluation domain, where a quotient that merely interpolates an invalid trace passes
/// each query with constant probability. This check evaluates the same residues at the
/// DEEP point `z`, from the openings that the DEEP quotient binds to the committed
/// low-degree polynomials, and requires
///
/// ```text
/// sum_j z^(j*stride) * H_j(z) = (sum_i alpha_i * C_i(T(z), T(z*omega_H), fixed(z))) / (z^n - 1)
/// ```
///
/// The residue evaluator is written over the base field. An opened Fp4 row is a cubic
/// in the extension generator with base-field coefficient vectors, so a residue of total
/// degree `d` restricted to that cubic has degree at most `3d`. It is evaluated at
/// `3d + 1` base-field nodes and interpolated at the generator; one further node
/// rejects an evaluator that exceeds the profile's declared degree.
#[allow(clippy::too_many_arguments)]
fn verify_deep_point_relation_v1<A: ProofManagedNoteStarkAdapterV1>(
    adapter: &A,
    prepared: &PreparedNoteProfileV1,
    deep: &aggregate::AggregateDeepProofV1,
    deep_point: E,
    fixed_at_deep_point: &[E],
    copy_challenges: NoteCopyChallengesV1,
    profile_challenges: &A::ProfileChallenges,
    alphas: &[Vec<E>],
) -> Result<(), ProofManagedNoteStarkErrorV1> {
    let parameters = prepared.protocol.parameters;
    let groups = aggregate::canonical_deep_trace_groups_v1(deep, parameters, &prepared.layout)
        .map_err(map_aggregate_error_v1)?;
    let opening = groups
        .first()
        .filter(|_| groups.len() == 1)
        .ok_or(ProofManagedNoteStarkErrorV1::Composition)?;
    if opening.base_current.len() != prepared.base_width
        || opening.base_next.len() != prepared.base_width
        || opening.aux_current.len() != prepared.aux_width
        || opening.aux_next.len() != prepared.aux_width
        || fixed_at_deep_point.len() != prepared.fixed_width
        || alphas.len() != parameters.security_lanes
        || deep.composition_values.len() != parameters.security_lanes
        || alphas
            .iter()
            .any(|lane| lane.len() != prepared.constraint_count)
    {
        return Err(ProofManagedNoteStarkErrorV1::Composition);
    }
    let interpolation_nodes = usize::from(prepared.protocol.maximum_constraint_degree)
        .checked_mul(NOTE_DEEP_POINT_CURVE_DEGREE_V1)
        .and_then(|degree| degree.checked_add(1))
        .ok_or(ProofManagedNoteStarkErrorV1::InvalidProfile)?;
    // The last node is redundant for interpolation and checks the declared degree.
    let mut lane_sums = vec![Vec::<E>::new(); parameters.security_lanes];
    for node in 0..=interpolation_nodes {
        let node =
            F(u64::try_from(node).map_err(|_| ProofManagedNoteStarkErrorV1::InvalidProfile)?);
        let base_current = deep_point_curve_row_v1(&opening.base_current, node)?;
        let base_next = deep_point_curve_row_v1(&opening.base_next, node)?;
        let aux_current = deep_point_curve_row_v1(&opening.aux_current, node)?;
        let aux_next = deep_point_curve_row_v1(&opening.aux_next, node)?;
        let fixed = deep_point_curve_row_v1(fixed_at_deep_point, node)?;
        let residues = all_constraint_residues_v1(
            adapter,
            prepared,
            (&base_current, &base_next),
            (&aux_current, &aux_next),
            &fixed,
            copy_challenges,
            profile_challenges,
        )?;
        for (sums, lane_alphas) in lane_sums.iter_mut().zip(alphas) {
            sums.push(residues.weighted_sum(lane_alphas)?);
        }
    }
    let weights = deep_point_curve_weights_v1(interpolation_nodes)?;
    let inverse_vanishing = deep_point
        .pow(prepared.trace_size as u128)
        .sub(E::ONE)
        .inv()
        .ok_or(ProofManagedNoteStarkErrorV1::Composition)?;
    for (sums, composition_values) in lane_sums.iter().zip(&deep.composition_values) {
        if highest_finite_difference_v1(sums) != E::ZERO {
            return Err(ProofManagedNoteStarkErrorV1::InvalidProfile);
        }
        // `zip` stops at the interpolation nodes; the redundant last value is unused here.
        let expected = sums
            .iter()
            .zip(&weights)
            .fold(E::ZERO, |sum, (value, weight)| sum.add(value.mul(*weight)))
            .mul(inverse_vanishing);
        let chunks = aggregate::canonical_fp4_fields_v1(
            composition_values,
            parameters.composition_degree_chunks,
        )
        .map_err(map_aggregate_error_v1)?;
        let composition = aggregate::recompose_deep_composition_value_v1(
            &chunks,
            deep_point,
            parameters,
            &prepared.layout,
        )
        .map_err(map_aggregate_error_v1)?;
        if composition != expected {
            return Err(ProofManagedNoteStarkErrorV1::Composition);
        }
    }
    Ok(())
}
/// Exact canonical wire length of every proof of one adapter's profile.
///
/// The encoder pads to this length and the decoder refuses any other length,
/// so it depends only on the profile parameters and trace layout.
pub(crate) fn proof_managed_note_stark_wire_bytes_v1<A: ProofManagedNoteStarkAdapterV1>(
    adapter: &A,
) -> Result<usize, ProofManagedNoteStarkErrorV1> {
    let prepared = prepare_note_profile_with_fixed_v1(adapter, false)?;
    aggregate::maximum_encoded_proof_with_deep_bytes_v1(
        prepared.protocol.parameters,
        &prepared.layout,
    )
    .map_err(map_aggregate_error_v1)
}
/// Verify the exact canonical proof wire against one statement-derived adapter.
pub fn verify_proof_managed_note_stark_v1<A: ProofManagedNoteStarkAdapterV1>(
    adapter: &A,
    proof_bytes: &[u8],
) -> Result<(), ProofManagedNoteStarkErrorV1> {
    // Fixed columns come only from the compiled adapter. Reject malformed wire,
    // transcript and Merkle openings before reconstructing their native matrix;
    // all profiles then evaluate exactly the authenticated query positions.
    let prepared = prepare_note_profile_with_fixed_v1(adapter, false)?;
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
        &prepared.protocol.domains,
        &proof.trace_groups,
    )
    .map_err(map_aggregate_error_v1)?;
    let copy_challenges = derive_note_copy_challenges_v1(&mut transcript)?;
    let profile_challenges =
        adapter.derive_profile_challenges_v1(&mut transcript, copy_challenges)?;
    aggregate::absorb_aux_roots_v1(
        &mut transcript,
        &prepared.protocol.domains,
        &proof.trace_groups,
    )
    .map_err(map_aggregate_error_v1)?;
    let alphas = derive_constraint_alphas_v1(&mut transcript, prepared.constraint_count)?;
    aggregate::absorb_composition_roots_v1(
        &mut transcript,
        prepared.protocol.parameters,
        &prepared.protocol.domains,
        &proof.composition_roots,
    )
    .map_err(map_aggregate_error_v1)?;
    aggregate::absorb_fri_mask_roots_v1(
        &mut transcript,
        prepared.protocol.parameters,
        &prepared.protocol.domains,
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
        &prepared.protocol.domains,
        &prepared.layout,
        &mut transcript,
    )
    .map_err(map_aggregate_error_v1)?;
    let grinding_state = transcript.state();
    verify_grinding_nonce_v1(
        prepared.protocol.domains.digest_context,
        &grinding_state,
        PROOF_MANAGED_NOTE_GRINDING_BITS_V1,
        proof.grinding_nonce,
    )
    .map_err(|_| ProofManagedNoteStarkErrorV1::Transcript)?;
    absorb_grinding_nonce_v1(&mut transcript, proof.grinding_nonce)?;
    let expected_indices = aggregate::query_indices_v1(
        &transcript,
        prepared.protocol.parameters,
        &prepared.protocol.domains,
        &prepared.layout,
    )
    .map_err(map_aggregate_error_v1)?;
    prepared
        .mask_inventory_v1()?
        .openings
        .check(&expected_indices)?;
    aggregate::verify_all_merkle_openings_v1(
        &proof,
        prepared.protocol.parameters,
        &prepared.protocol.domains,
        &prepared.layout,
        &expected_indices,
    )
    .map_err(map_aggregate_error_v1)?;
    let (fixed_openings, fixed_at_deep_point) = fixed_queries::query_rows_and_deep_point_v1(
        prepare_fixed_columns_v1(adapter, prepared.trace_size, prepared.fixed_width)?,
        prepared.trace_log2,
        prepared.layout.common_lde_log2(),
        &expected_indices,
        deep_point,
    )?;
    verify_deep_point_relation_v1(
        adapter,
        &prepared,
        &deep,
        deep_point,
        &fixed_at_deep_point,
        copy_challenges,
        &profile_challenges,
        &alphas,
    )?;
    let lde_root = goldilocks_primitive_root_v1(prepared.layout.common_lde_log2())
        .map_err(map_transparent_error_v1)?;
    let mut evaluator = NoteOpenedRowEvaluatorV1 {
        adapter,
        prepared: &prepared,
        fixed_openings: &fixed_openings,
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
/// Independent full-LDE oracles and explicitly selected component measurements.
#[cfg(test)]
pub mod fixed_query_audit {
    use super::*;
    use std::{collections::BTreeMap, time::Duration};

    /// Replay the verified proof's transcript through the DEEP point for an
    /// independent check of its openings under the supplied public profile.
    pub(in crate::privacy_engines) fn replay_deep_challenges_v1<
        A: ProofManagedNoteStarkAdapterV1,
    >(
        adapter: &A,
        decoded: &aggregate::AggregateStarkProofV1,
    ) -> (E, NoteCopyChallengesV1, Vec<Vec<E>>) {
        let prepared = prepare_note_profile_with_fixed_v1(adapter, false).expect("geometry");
        let parameters = prepared.protocol.parameters;
        let domains = &prepared.protocol.domains;
        let public_digest = adapter.public_input_digest_v1().expect("public digest");
        let mut transcript = new_note_transcript_v1(&prepared, &public_digest).expect("transcript");
        aggregate::absorb_base_roots_v1(&mut transcript, domains, &decoded.trace_groups)
            .expect("base roots");
        let copy_challenges =
            derive_note_copy_challenges_v1(&mut transcript).expect("copy challenges");
        adapter
            .derive_profile_challenges_v1(&mut transcript, copy_challenges)
            .expect("profile challenges");
        aggregate::absorb_aux_roots_v1(&mut transcript, domains, &decoded.trace_groups)
            .expect("aux roots");
        let alphas = derive_constraint_alphas_v1(&mut transcript, prepared.constraint_count)
            .expect("constraint alphas");
        aggregate::absorb_composition_roots_v1(
            &mut transcript,
            parameters,
            domains,
            &decoded.composition_roots,
        )
        .expect("composition roots");
        aggregate::absorb_fri_mask_roots_v1(
            &mut transcript,
            parameters,
            domains,
            &decoded.fri_mask_roots,
        )
        .expect("FRI mask roots");
        let deep_point =
            aggregate::derive_deep_point_v1(&mut transcript, parameters, &prepared.layout)
                .expect("DEEP point");
        (deep_point, copy_challenges, alphas)
    }

    fn fixture_geometry<A: ProofManagedNoteStarkAdapterV1>(
        adapter: &A,
    ) -> (PreparedNoteProfileV1, Vec<usize>) {
        let prepared = prepare_note_profile_with_fixed_v1(adapter, false).expect("real geometry");
        let seed = adapter
            .public_input_digest_v1()
            .expect("real public binding");
        // These are deterministic component-test coordinates derived from the
        // actual statement. They are not represented as an authenticated proof.
        let indices = crate::privacy_engines::transparent_stark::derive_unique_query_indices_v1(
            prepared.protocol.domains.digest_context,
            &seed,
            prepared.layout.common_lde_size(),
            prepared.protocol.parameters.query_count,
        )
        .expect("complete legal query set");
        assert_eq!(indices.len(), PROOF_MANAGED_NOTE_QUERY_COUNT_V1);
        (prepared, indices)
    }

    fn assert_rows<A: ProofManagedNoteStarkAdapterV1>(
        adapter: &A,
        prepared: &PreparedNoteProfileV1,
        indices: &[usize],
    ) {
        let columns = prepare_fixed_columns_v1(adapter, prepared.trace_size, prepared.fixed_width)
            .expect("actual adapter fixed columns");
        let reference = fixed_lde_columns_v1(
            &columns,
            prepared.trace_log2,
            prepared.layout.common_lde_log2(),
        )
        .expect("unchanged full-LDE oracle");
        let selected = fixed_queries::query_rows_v1(
            columns.clone(),
            prepared.trace_log2,
            prepared.layout.common_lde_log2(),
            indices,
        )
        .expect("selected fixed rows");
        assert_eq!(selected.len(), indices.len());
        for index in indices {
            assert_eq!(
                selected[index],
                row_at_columns_v1(&reference, *index).expect("full oracle row")
            );
        }
        let boundaries = [0, prepared.layout.common_lde_size() - 1];
        let selected = fixed_queries::query_rows_v1(
            columns,
            prepared.trace_log2,
            prepared.layout.common_lde_log2(),
            &boundaries,
        )
        .expect("legal boundary rows");
        for index in boundaries {
            assert_eq!(
                selected[&index],
                row_at_columns_v1(&reference, index).expect("boundary oracle row")
            );
        }
    }

    /// Compare all fixed columns at 136 public fixture coordinates and both ends.
    pub fn assert_profile_matches_full_lde_v1<A: ProofManagedNoteStarkAdapterV1>(adapter: &A) {
        let (prepared, indices) = fixture_geometry(adapter);
        assert_rows(adapter, &prepared, &indices);
    }

    /// Authenticate an actual proof, then compare every opened fixed row to the oracle.
    pub fn assert_proof_queries_match_full_lde_v1<A: ProofManagedNoteStarkAdapterV1>(
        adapter: &A,
        proof: &[u8],
    ) {
        verify_proof_managed_note_stark_v1(adapter, proof).expect("authenticated proof");
        let prepared = prepare_note_profile_with_fixed_v1(adapter, false).expect("geometry");
        let (decoded, _) = aggregate::decode_proof_with_deep_v1(
            proof,
            prepared.protocol.parameters,
            &prepared.layout,
        )
        .expect("exact proof wire");
        let indices = decoded
            .queries
            .iter()
            .map(|query| query.index as usize)
            .collect::<Vec<_>>();
        assert_eq!(indices.len(), PROOF_MANAGED_NOTE_QUERY_COUNT_V1);
        assert_rows(adapter, &prepared, &indices);
    }

    struct RejectFixed<'a, A>(&'a A);
    impl<A: ProofManagedNoteStarkAdapterV1> ProofManagedNoteStarkAdapterV1 for RejectFixed<'_, A> {
        type ProfileChallenges = A::ProfileChallenges;
        fn protocol_v1(&self) -> ProofManagedNoteStarkProtocolV1 {
            self.0.protocol_v1()
        }
        fn public_input_digest_v1(
            &self,
        ) -> Result<PrivacyOuterDigestV1, ProofManagedNoteStarkErrorV1> {
            self.0.public_input_digest_v1()
        }
        fn trace_log2_v1(&self) -> u8 {
            self.0.trace_log2_v1()
        }
        fn base_width_v1(&self) -> usize {
            self.0.base_width_v1()
        }
        fn profile_aux_width_v1(&self) -> usize {
            self.0.profile_aux_width_v1()
        }
        fn profile_fixed_width_v1(&self) -> usize {
            self.0.profile_fixed_width_v1()
        }
        fn profile_constraint_count_v1(&self) -> usize {
            self.0.profile_constraint_count_v1()
        }
        fn copy_schedule_v1(&self) -> Result<NoteCopyScheduleV1, ProofManagedNoteStarkErrorV1> {
            panic!("malformed proof reached actual adapter copy-schedule allocation")
        }
        fn profile_fixed_columns_v1(&self) -> Result<Vec<Vec<F>>, ProofManagedNoteStarkErrorV1> {
            panic!("malformed proof reached actual adapter fixed-column allocation")
        }
        fn derive_profile_challenges_v1(
            &self,
            transcript: &mut TransparentTranscriptV1,
            copy: NoteCopyChallengesV1,
        ) -> Result<Self::ProfileChallenges, ProofManagedNoteStarkErrorV1> {
            self.0.derive_profile_challenges_v1(transcript, copy)
        }
        fn build_profile_aux_columns_v1(
            &self,
            base: &[Vec<F>],
            copy_aux: &[Vec<F>],
            fixed: &[Vec<F>],
            copy: NoteCopyChallengesV1,
            profile: &Self::ProfileChallenges,
        ) -> Result<Vec<Vec<F>>, ProofManagedNoteStarkErrorV1> {
            self.0
                .build_profile_aux_columns_v1(base, copy_aux, fixed, copy, profile)
        }
        fn profile_constraint_residues_v1(
            &self,
            base_rows: (&[F], &[F]),
            aux: &[F],
            next_aux: &[F],
            fixed: &[F],
            copy: NoteCopyChallengesV1,
            profile: &Self::ProfileChallenges,
        ) -> Result<Vec<F>, ProofManagedNoteStarkErrorV1> {
            self.0
                .profile_constraint_residues_v1(base_rows, aux, next_aux, fixed, copy, profile)
        }
    }

    /// Prove a real adapter's malformed-wire path does not construct its fixed matrix.
    pub fn assert_malformed_rejected_before_fixed_v1<A: ProofManagedNoteStarkAdapterV1>(
        adapter: &A,
    ) {
        adapter
            .public_input_digest_v1()
            .expect("valid real public binding");
        let guarded = RejectFixed(adapter);
        for bytes in [
            vec![],
            adapter.protocol_v1().parameters.proof_magic.to_vec(),
            vec![0; 32],
        ] {
            assert_eq!(
                verify_proof_managed_note_stark_v1(&guarded, &bytes),
                Err(ProofManagedNoteStarkErrorV1::ProofWire)
            );
        }
    }

    struct MeasuredRows {
        rows: BTreeMap<usize, Vec<F>>,
        prepare: Duration,
        evaluate: Duration,
        complete: Duration,
    }
    fn full_rows<A: ProofManagedNoteStarkAdapterV1>(
        adapter: &A,
        prepared: &PreparedNoteProfileV1,
        indices: &[usize],
    ) -> MeasuredRows {
        let started = std::time::Instant::now();
        let columns = prepare_fixed_columns_v1(adapter, prepared.trace_size, prepared.fixed_width)
            .expect("fixed preparation");
        let prepare = started.elapsed();
        let begin = std::time::Instant::now();
        let full = fixed_lde_columns_v1(
            &columns,
            prepared.trace_log2,
            prepared.layout.common_lde_log2(),
        )
        .expect("full LDE");
        let evaluate = begin.elapsed();
        // Reference row extraction and equality checking are outside measured FFT work.
        let rows = indices
            .iter()
            .map(|index| {
                (
                    *index,
                    row_at_columns_v1(&full, *index).expect("reference row"),
                )
            })
            .collect();
        // Both variants finish with only their selected rows retained.
        // Include extraction and full/native matrix release in this common span.
        drop(full);
        drop(columns);
        let complete = started.elapsed();
        MeasuredRows {
            rows,
            prepare,
            evaluate,
            complete,
        }
    }
    fn selected_rows<A: ProofManagedNoteStarkAdapterV1>(
        adapter: &A,
        prepared: &PreparedNoteProfileV1,
        indices: &[usize],
    ) -> MeasuredRows {
        let started = std::time::Instant::now();
        let columns = prepare_fixed_columns_v1(adapter, prepared.trace_size, prepared.fixed_width)
            .expect("fixed preparation");
        let prepare = started.elapsed();
        let begin = std::time::Instant::now();
        let rows = fixed_queries::query_rows_v1(
            columns,
            prepared.trace_log2,
            prepared.layout.common_lde_log2(),
            indices,
        )
        .expect("selected rows");
        let evaluate = begin.elapsed();
        // query_rows_v1 has returned and released its consumed oracle/scratch.
        let complete = started.elapsed();
        MeasuredRows {
            rows,
            prepare,
            evaluate,
            complete,
        }
    }

    /// Print four alternating matched component pairs in one private eight-worker pool.
    ///
    /// No proof is generated and these spans are not whole-verifier or prover times.
    /// Preparation is reconstructed for each path; no cache flush or warm-up is hidden.
    /// `complete` covers preparation through selected-row output with all other
    /// buffers released, providing the same physical completion boundary.
    pub fn measure_profile_eight_workers_v1<A: ProofManagedNoteStarkAdapterV1>(
        adapter: &A,
        label: &str,
    ) {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(8)
            .build()
            .expect("eight-worker measurement pool");
        pool.install(|| {
            assert_eq!(rayon::current_num_threads(), 8);
            let (prepared, indices) = fixture_geometry(adapter);
            for sample in 0..4 {
                let (full, selected) = if sample % 2 == 0 {
                    let full = full_rows(adapter, &prepared, &indices);
                    (full, selected_rows(adapter, &prepared, &indices))
                } else {
                    let selected = selected_rows(adapter, &prepared, &indices);
                    (full_rows(adapter, &prepared, &indices), selected)
                };
                assert_eq!(full.rows, selected.rows);
                std::hint::black_box((&full.rows, &selected.rows));
                eprintln!("bck26_fixed_query_component_v1 profile={label} workers=8 sample={sample} full_first={} trace_log2={} lde_log2={} fixed_columns={} queries={} full_prepare_ns={} full_evaluate_ns={} selected_prepare_ns={} selected_evaluate_ns={} full_complete_ns={} selected_complete_ns={} proof_generated=false",
                    sample % 2 == 0, prepared.trace_log2, prepared.layout.common_lde_log2(), prepared.fixed_width, indices.len(), full.prepare.as_nanos(), full.evaluate.as_nanos(), selected.prepare.as_nanos(), selected.evaluate.as_nanos(), full.complete.as_nanos(), selected.complete.as_nanos());
            }
        });
    }
}

/// Deterministic affine-line audits for declared AIR polynomial degrees.
///
/// This test-only helper varies every evaluator input independently along
/// random affine lines and computes finite differences over the Goldilocks
/// field.  A polynomial of declared degree `d` must have an identically zero
/// `(d + 1)`st difference on every sampled line.  Callers separately assert
/// that degree `d` is actually observed, preventing a stale overstatement as
/// well as an unsound understatement.
#[cfg(test)]
pub mod degree_audit {
    use super::F;
    use core::fmt::Debug;
    use rand::{SeedableRng as _, TryRng as _};
    use rand_chacha::ChaCha12Rng;
    fn random_field_v1(rng: &mut ChaCha12Rng) -> F {
        F::reduce(u128::from(
            rng.try_next_u64().expect("test RNG draw succeeds"),
        ))
    }
    fn random_nonzero_field_v1(rng: &mut ChaCha12Rng) -> F {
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
    pub fn measured_maximum_affine_degree_v1<E>(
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
        let mut rng = ChaCha12Rng::from_seed(seed);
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
    use super::super::transparent_stark::goldilocks_ifft_v1;
    use super::*;

    #[test]
    fn copy_schedule_validation_requires_one_policy_respecting_permutation() {
        const ROWS: usize = 4;
        let label = |row: usize, column: usize| {
            u32::try_from(row * NOTE_COPY_WIDTH_V1 + column + 1).expect("small label")
        };
        let identity = NoteCopyScheduleV1 {
            policies: vec![[NoteCopyCellPolicyV1::Variable; NOTE_COPY_WIDTH_V1]; ROWS],
            sigma: (0..ROWS)
                .map(|row| core::array::from_fn(|column| label(row, column)))
                .collect(),
        };
        identity.validate(ROWS).expect("identity permutation");
        let mut cycle = identity.clone();
        cycle.sigma[0][0] = label(1, 2);
        cycle.sigma[1][2] = label(0, 0);
        cycle.validate(ROWS).expect("two-cell variable cycle");
        let beyond = u32::try_from(ROWS * NOTE_COPY_WIDTH_V1 + 1).expect("small label");
        for target in [0, beyond, label(0, 1)] {
            let mut malformed = identity.clone();
            malformed.sigma[0][0] = target;
            assert_eq!(
                malformed.validate(ROWS),
                Err(ProofManagedNoteStarkErrorV1::Copy),
                "target {target}"
            );
        }
        let mut moved_constant = cycle.clone();
        moved_constant.policies[0][0] = NoteCopyCellPolicyV1::Constant(7);
        assert_eq!(
            moved_constant.validate(ROWS),
            Err(ProofManagedNoteStarkErrorV1::Copy)
        );
        let mut inactive_target = cycle.clone();
        inactive_target.policies[1][2] = NoteCopyCellPolicyV1::Inactive;
        assert_eq!(
            inactive_target.validate(ROWS),
            Err(ProofManagedNoteStarkErrorV1::Copy)
        );
        assert_eq!(
            identity.validate(ROWS * 2),
            Err(ProofManagedNoteStarkErrorV1::Copy)
        );
    }
    #[test]
    fn power_table_evaluation_matches_horner_for_every_prefix() {
        use super::super::transparent_stark::GOLDILOCKS_MODULUS_V1;
        let point = E::canonical([0x1234_5678, 0x9abc_def0, 17, GOLDILOCKS_MODULUS_V1 - 2])
            .expect("canonical point");
        let powers = fp4_powers_v1(point, 1_000).expect("power table");
        assert_eq!(powers[0], E::ONE);
        assert_eq!(powers[1], point);
        let mut random = 0x0dd5_eed5_1234_9876_u64;
        let coefficients = (0..1_000)
            .map(|_| {
                random = random
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                F(random % GOLDILOCKS_MODULUS_V1)
            })
            .collect::<Vec<_>>();
        for length in [0, 1, 2, 975, 976, 1_000] {
            let horner = coefficients[..length]
                .iter()
                .rev()
                .fold(E::ZERO, |value, coefficient| {
                    value.mul(point).add(E::from_base(*coefficient))
                });
            assert_eq!(
                evaluate_base_coefficients_with_powers_v1(&coefficients[..length], &powers),
                horner,
                "{length} coefficients"
            );
        }
    }
    #[test]
    fn row_block_shares_only_exact_successors_and_handles_wrapped_tails() {
        let prepared = prepare_note_profile_v1(&MockAdapterV1::default()).unwrap();
        let columns = |width: usize| {
            (0..width)
                .map(|i| {
                    (0..256)
                        .map(|j| F((256 * i + j) as u64))
                        .collect::<Vec<_>>()
                })
                .collect::<Vec<_>>()
        };
        let base = columns(prepared.base_width);
        let aux = columns(prepared.aux_width);
        let fixed = columns(prepared.fixed_width);
        for (stride, next_stride) in [(1, 1), (2, 8), (2, 3), (1, 96), (1, 0)] {
            let mut block = NoteRowBlockV1::new(&prepared, stride, next_stride).unwrap();
            for count in [64, 1, 3, 0, 63] {
                let end = 256 / stride;
                let (current, mut next, _) =
                    block_rows_v1(end - count, end, stride, next_stride, 256);
                let rows = &current[..count];
                block
                    .gather((&base, &aux, &fixed), rows, &next[..count], rows)
                    .unwrap();
                for row in 0..count {
                    for (window, source) in [(&block.base, &base), (&block.aux, &aux)] {
                        let width = source.len();
                        for (slot, index) in [
                            (row, current[row]),
                            (row + block.shift.min(count), next[row]),
                        ] {
                            assert!(
                                row_window_v1(window, slot, width)
                                    .iter()
                                    .copied()
                                    .eq(source.iter().map(|column| column[index]))
                            );
                        }
                    }
                }
                if block.shift < count {
                    next[0] ^= 1;
                    assert!(
                        block
                            .gather((&base, &aux, &fixed), rows, &next[..count], rows)
                            .is_err()
                    );
                    assert_eq!(block.rows, 0);
                }
            }
        }
    }
    #[test]
    fn row_blocks_transpose_exact_rows_and_reject_mismatched_shapes() {
        let columns = (0..3_u64)
            .map(|column| {
                (0..8_u64)
                    .map(|row| F(10 * column + row))
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        let mut target = vec![F::ZERO; 3 * 3];
        transpose_rows_v1(&columns, 3, &[2, 7, 0], &mut target).expect("three rows");
        assert_eq!(
            target,
            [2, 12, 22, 7, 17, 27, 0, 10, 20].map(F).to_vec(),
            "row-major rows in the requested order"
        );
        assert_eq!(row_window_v1(&target, 1, 3), [7, 17, 27].map(F).as_slice());
        assert_eq!(
            transpose_rows_v1(&columns, 3, &[8], &mut target),
            Err(ProofManagedNoteStarkErrorV1::InvalidTrace)
        );
        assert_eq!(
            transpose_rows_v1(&columns, 2, &[0], &mut target),
            Err(ProofManagedNoteStarkErrorV1::InvalidTrace)
        );
        assert_eq!(
            transpose_rows_v1(&columns, 3, &[0, 1, 2, 3], &mut target),
            Err(ProofManagedNoteStarkErrorV1::InvalidTrace)
        );
        let (current, next, count) = block_rows_v1(3, 6, 2, 8, 16);
        assert_eq!(count, 3);
        assert_eq!(&current[..count], &[6, 8, 10]);
        assert_eq!(&next[..count], &[14, 0, 2]);
        assert_eq!(block_rows_v1(5, 5, 2, 8, 16).2, 0);
        assert_eq!(
            block_rows_v1(0, 1_000, 1, 1, 1_024).2,
            NOTE_ROW_BLOCK_V1,
            "a block never exceeds its fixed capacity"
        );
    }
    use rand::{Rng, SeedableRng as _};
    use rand_chacha::ChaCha12Rng;
    use std::sync::OnceLock;
    const MOCK_PROFILE_DESCRIPTOR_V1: &[u8] = b"proof-managed-note-mock-relation-v1:wire=PMN1-v1:trace=2^13:base=8:profile-aux=0:profile-fixed=0:profile-constraints=1:constraint-degree=2:quotient=adjacent-masked-monomial-blocks:blocks=4:cap=9216:stride=9078:boundary-mask=138-fp4:max-proof=4194304";
    const MOCK_TRACE_LOG2_V1: u8 = 13;
    const MOCK_DOMAINS_V1: aggregate::AggregateStarkDomainsV1 =
        aggregate::AggregateStarkDomainsV1 {
            digest_context: super::super::transparent_stark::TransparentStarkDigestContextV1::new(
                PrivacyRuntimeProtocolIdV1::PqMaspStarkV1,
                b"proof-managed-note-mock-profile-v1",
            ),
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
            quotient_mask_domain: Some(b"proof-managed-note-mock-quotient-boundary-masks-v1"),
            proof_version: 1,
            fri_commitment_layout: aggregate::AggregateFriCommitmentLayoutV1::Scalar,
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
        public_digest: PrivacyOuterDigestV1,
        corrupt_schedule: bool,
        reject_fixed_materialization: bool,
        public_input_reads: Option<std::sync::Arc<std::sync::atomic::AtomicUsize>>,
    }
    impl Default for MockAdapterV1 {
        fn default() -> Self {
            Self {
                parameters: mock_parameters_v1(),
                maximum_constraint_degree: NOTE_COPY_CONSTRAINT_DEGREE_V1,
                public_digest: PrivacyOuterDigestV1::from_bytes([0x24; 48]),
                corrupt_schedule: false,
                reject_fixed_materialization: false,
                public_input_reads: None,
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
                profile_binding_label: b"proof-managed-note-mock-profile-binding-v1",
                profile_descriptor: MOCK_PROFILE_DESCRIPTOR_V1,
                relation_layout_domain: b"proof-managed-note-mock-relation-layout-v1",
            }
        }
        fn public_input_digest_v1(
            &self,
        ) -> Result<PrivacyOuterDigestV1, ProofManagedNoteStarkErrorV1> {
            if let Some(reads) = &self.public_input_reads {
                reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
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
            assert!(
                !self.reject_fixed_materialization,
                "fixed trace must not be materialized before proof admission"
            );
            let trace_size = 1_usize << self.trace_log2_v1();
            let policies = vec![[NoteCopyCellPolicyV1::Variable; NOTE_COPY_WIDTH_V1]; trace_size];
            let mut sigma = vec![[0_u32; NOTE_COPY_WIDTH_V1]; trace_size];
            for (row, sigma_row) in sigma.iter_mut().enumerate() {
                for (column, value) in sigma_row.iter_mut().enumerate() {
                    let next_row = (row + 1) % trace_size;
                    *value = u32::try_from(next_row * NOTE_COPY_WIDTH_V1 + column + 1)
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
            base_rows: (&[F], &[F]),
            _current_aux: &[F],
            _next_aux: &[F],
            _fixed: &[F],
            _copy_challenges: NoteCopyChallengesV1,
            _profile_challenges: &Self::ProfileChallenges,
        ) -> Result<Vec<F>, ProofManagedNoteStarkErrorV1> {
            let (current_base, _next_base) = base_rows;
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

    #[test]
    fn privacy_rejects_malformed_wire_before_any_fixed_trace_allocation() {
        let adapter = MockAdapterV1 {
            reject_fixed_materialization: true,
            ..MockAdapterV1::default()
        };
        let geometry =
            prepare_note_profile_with_fixed_v1(&adapter, false).expect("fixed-free geometry");
        assert!(geometry.fixed_columns.is_empty());
        for bytes in [vec![], b"PMN1".to_vec(), vec![0; 32]] {
            assert_eq!(
                verify_proof_managed_note_stark_v1(&adapter, &bytes),
                Err(ProofManagedNoteStarkErrorV1::ProofWire)
            );
        }
    }

    #[test]
    fn authenticated_proof_still_rejects_invalid_fixed_copy_schedule() {
        let (adapter, _, proof) = proof_fixture_v1();
        let invalid = MockAdapterV1 {
            corrupt_schedule: true,
            ..adapter.clone()
        };
        assert_eq!(
            verify_proof_managed_note_stark_v1(&invalid, proof),
            Err(ProofManagedNoteStarkErrorV1::Copy)
        );
    }

    #[test]
    fn privacy_rejects_invalid_merkle_opening_before_fixed_trace_allocation() {
        let (adapter, _, proof) = proof_fixture_v1();
        let prepared = prepare_note_profile_with_fixed_v1(adapter, false).expect("geometry");
        let (mut changed, deep) = aggregate::decode_proof_with_deep_v1(
            proof,
            prepared.protocol.parameters,
            &prepared.layout,
        )
        .expect("canonical proof");
        let value = &mut changed.queries[0].trace_groups[0].base_current[0];
        *value = F(*value).add(F::ONE).value();
        let changed = aggregate::encode_proof_with_deep_v1(
            &changed,
            &deep,
            prepared.protocol.parameters,
            &prepared.layout,
        )
        .expect("same transcript and canonical shape, substituted opening");
        let guarded = MockAdapterV1 {
            reject_fixed_materialization: true,
            ..adapter.clone()
        };
        assert_eq!(
            verify_proof_managed_note_stark_v1(&guarded, &changed),
            Err(ProofManagedNoteStarkErrorV1::TraceOpening)
        );
    }

    #[test]
    fn column_stage_orchestration_is_identical_across_rayon_widths() {
        // One more than the source-fixed resident-column bound forces two canonical dispatches.
        // TODO: add whole-proof fixed-RNG byte equality to the slow release suite; repeating the
        // protocol-mandated 20-bit SHA3-384 grind is intentionally outside this unit test.
        assert_eq!(NOTE_COLUMN_TRANSFORM_BATCH_V1, 64);
        let columns = (0..=NOTE_COLUMN_TRANSFORM_BATCH_V1)
            .map(|column| {
                (0..8)
                    .map(|row| {
                        F::reduce(
                            u128::try_from(column + 3).expect("small column")
                                * u128::try_from(row + 11).expect("small row"),
                        )
                    })
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        let run = |threads| {
            rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .expect("private test thread pool")
                .install(|| {
                    let mut rng = ChaCha12Rng::from_seed([0x9B; 32]);
                    let (masked, coefficients) = masked_lde_columns_v1(&columns, 3, 10, &mut rng)
                        .expect("masked LDE columns");
                    let fixed = fixed_lde_columns_v1(&columns, 3, 10).expect("fixed LDE columns");
                    let deep = evaluate_masked_coefficients_at_deep_v1(
                        &coefficients[..1],
                        &coefficients[1..],
                        3,
                        E::from_base(F(19)),
                    )
                    .expect("deep column openings");
                    (masked.into_inner(), fixed, deep, coefficients.into_inner())
                })
        };
        assert_eq!(run(1), run(4));

        let mut rejected_rng = ChaCha12Rng::from_seed([0xC7; 32]);
        let mut untouched_rng = rejected_rng.clone();
        let malformed = vec![vec![F::ZERO; 7]];
        assert!(matches!(
            masked_lde_columns_v1(&malformed, 3, 10, &mut rejected_rng),
            Err(ProofManagedNoteStarkErrorV1::Internal)
        ));
        assert_eq!(
            rejected_rng.try_next_u64().expect("test RNG draw succeeds"),
            untouched_rng
                .try_next_u64()
                .expect("test RNG draw succeeds"),
            "semantic transform rejection must happen before mask sampling"
        );
    }

    #[test]
    fn fixed_lde_in_place_matches_allocating_reference_and_secret_owners_wipe() {
        let columns = (0..=NOTE_COLUMN_TRANSFORM_BATCH_V1)
            .map(|column| {
                (0..8)
                    .map(|row| {
                        F::reduce(
                            u128::try_from(column + 5).expect("small column")
                                * u128::try_from(row + 13).expect("small row"),
                        )
                    })
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        let actual = fixed_lde_columns_v1(&columns, 3, 10).expect("in-place fixed LDE");
        let trace_root = goldilocks_primitive_root_v1(3).expect("trace root");
        let lde_root = goldilocks_primitive_root_v1(10).expect("LDE root");
        let expected = columns
            .iter()
            .map(|column| {
                let mut coefficients = column.clone();
                goldilocks_ifft_v1(&mut coefficients, trace_root).expect("reference IFFT");
                coefficients.resize(1 << 10, F::ZERO);
                super::super::transparent_stark::goldilocks_evaluate_coset_v1(
                    &coefficients,
                    1 << 10,
                    lde_root,
                    F(GOLDILOCKS_GENERATOR_V1),
                )
                .expect("allocating fixed-LDE reference")
            })
            .collect::<Vec<_>>();
        assert_eq!(actual, expected);

        let max = F::ZERO.sub(F::ONE);
        for len in [0, 1, 3, NOTE_COPY_CONSTRAINT_COUNT_V1] {
            let mut base_values = ZeroizingBaseFieldValuesV1::from(vec![max; len]);
            base_values.zeroize_v1();
            assert_eq!(base_values.len(), len);
            assert!(base_values.iter().all(|value| *value == F::ZERO));
        }
        let mut base_matrix =
            ZeroizingBaseFieldMatrixV1::from(vec![vec![F::ONE; 3], vec![], vec![max; 65]]);
        base_matrix.zeroize_v1();
        assert!(base_matrix.iter().map(Vec::len).eq([3, 0, 65]));
        assert!(base_matrix.iter().flatten().all(|value| *value == F::ZERO));
        let mut extension_values = ZeroizingExtensionFieldValuesV1::from(vec![E::ONE; 3]);
        extension_values.zeroize_v1();
        assert!(extension_values.iter().all(|value| *value == E::ZERO));
        let mut extension_matrix = ZeroizingExtensionFieldMatrixV1::from(vec![vec![E::ONE; 3]; 2]);
        extension_matrix.zeroize_v1();
        assert!(
            extension_matrix
                .iter()
                .flatten()
                .all(|value| *value == E::ZERO)
        );
        let mut extension_cube =
            ZeroizingExtensionFieldCubeV1::from(vec![vec![vec![E::ONE; 3]; 2]; 2]);
        extension_cube.zeroize_v1();
        assert!(
            extension_cube
                .iter()
                .flatten()
                .flatten()
                .all(|value| *value == E::ZERO)
        );
        let mut extension_row = ZeroizingExtensionFieldRowV1([E::ONE; 3]);
        extension_row.zeroize_v1();
        assert!(extension_row.iter().all(|value| *value == E::ZERO));
        assert!(core::mem::needs_drop::<ZeroizingBaseFieldMatrixV1>());
        assert!(core::mem::needs_drop::<ZeroizingExtensionFieldCubeV1>());
    }

    #[test]
    fn bounded_column_dispatch_preserves_order_and_lowest_error() {
        struct DropProbe {
            dropped: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        }
        impl Drop for DropProbe {
            fn drop(&mut self) {
                self.dropped
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
        }

        let column_count = NOTE_COLUMN_TRANSFORM_BATCH_V1 * 2 + 1;
        let active = std::sync::atomic::AtomicUsize::new(0);
        let peak = std::sync::atomic::AtomicUsize::new(0);
        let ordered = rayon::ThreadPoolBuilder::new()
            .num_threads(16)
            .build()
            .expect("private test thread pool")
            .install(|| {
                collect_bounded_parallel_columns_v1(column_count, |column| {
                    let resident = active.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                    peak.fetch_max(resident, std::sync::atomic::Ordering::SeqCst);
                    std::thread::yield_now();
                    active.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
                    Ok(column)
                })
                .expect("bounded ordered dispatch")
            });
        assert_eq!(ordered, (0..column_count).collect::<Vec<_>>());
        assert!(
            peak.load(std::sync::atomic::Ordering::SeqCst) <= NOTE_COLUMN_TRANSFORM_BATCH_V1,
            "resident column transforms must stay inside the source-fixed bound"
        );

        let later_batch_visited = std::sync::atomic::AtomicBool::new(false);
        let error = rayon::ThreadPoolBuilder::new()
            .num_threads(16)
            .build()
            .expect("private test thread pool")
            .install(|| {
                collect_bounded_parallel_columns_v1(column_count, |column| {
                    if column >= NOTE_COLUMN_TRANSFORM_BATCH_V1 {
                        later_batch_visited.store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                    match column {
                        3 => Err(ProofManagedNoteStarkErrorV1::InvalidTrace),
                        5 => Err(ProofManagedNoteStarkErrorV1::InvalidProfile),
                        _ => Ok(column),
                    }
                })
            });
        assert_eq!(error, Err(ProofManagedNoteStarkErrorV1::InvalidTrace));
        assert!(
            !later_batch_visited.load(std::sync::atomic::Ordering::Relaxed),
            "a failing canonical batch must stop before the next batch is dispatched"
        );

        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(16)
            .build()
            .expect("private drop-probe pool");
        let created = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let dropped = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let error = pool.install(|| {
            collect_bounded_parallel_columns_v1(NOTE_COLUMN_TRANSFORM_BATCH_V1, |column| {
                if column == 3 {
                    return Err(ProofManagedNoteStarkErrorV1::InvalidTrace);
                }
                created.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Ok(DropProbe {
                    dropped: std::sync::Arc::clone(&dropped),
                })
            })
        });
        assert!(matches!(
            error,
            Err(ProofManagedNoteStarkErrorV1::InvalidTrace)
        ));
        assert_eq!(
            created.load(std::sync::atomic::Ordering::SeqCst),
            dropped.load(std::sync::atomic::Ordering::SeqCst),
            "every successful sibling output must drop when its batch fails"
        );

        let created = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let dropped = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let unwind = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            pool.install(|| {
                let _ = collect_bounded_parallel_columns_v1(
                    NOTE_COLUMN_TRANSFORM_BATCH_V1,
                    |column| -> Result<DropProbe, ProofManagedNoteStarkErrorV1> {
                        assert!(column != 3, "injected transform unwind");
                        created.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        Ok(DropProbe {
                            dropped: std::sync::Arc::clone(&dropped),
                        })
                    },
                );
            });
        }));
        assert!(unwind.is_err());
        assert_eq!(
            created.load(std::sync::atomic::Ordering::SeqCst),
            dropped.load(std::sync::atomic::Ordering::SeqCst),
            "every constructed worker output must drop during unwind"
        );
    }

    #[test]
    fn synthetic_division_matches_the_divided_difference_at_every_test_point() {
        let z = E::canonical([2, 3, 5, 7]).unwrap();
        for n in [0, 1, 2, 25] {
            let original = (0..n)
                .map(|i| E::canonical([i, 17, 3 * i, 2]).unwrap())
                .collect::<Vec<_>>();
            let mut quotient = original.clone();
            let value = divide_by_linear_v1(&mut quotient, z);
            assert_eq!(
                value,
                aggregate::evaluate_fp4_coefficients_at_fp4_v1(&original, z)
            );
            for i in 0..32 {
                let x = E::from_base(F(i));
                assert_eq!(
                    aggregate::evaluate_fp4_coefficients_at_fp4_v1(&quotient, x)
                        .mul(x.sub(z))
                        .add(value),
                    aggregate::evaluate_fp4_coefficients_at_fp4_v1(&original, x)
                );
            }
        }
    }

    #[test]
    fn native_constraint_validation_is_identical_across_rayon_widths() {
        let adapter = MockAdapterV1::default();
        let prepared = prepare_note_profile_v1(&adapter).expect("mock profile");
        let base = mock_base_columns_v1();
        let challenges = NoteCopyChallengesV1 {
            lanes: std::array::from_fn(|lane| NoteCopyLaneChallengesV1 {
                beta: F(u64::try_from(lane + 2).expect("small challenge")),
                gamma: F(u64::try_from(lane + 11).expect("small challenge")),
            }),
        };
        let aux = build_note_copy_aux_columns_v1(
            &base,
            &prepared.fixed_columns,
            challenges,
            prepared.trace_size,
        )
        .expect("mock copy auxiliary columns");
        let run = |threads, candidate: &[Vec<F>]| {
            rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .expect("private test thread pool")
                .install(|| {
                    validate_native_constraints_v1(
                        &adapter,
                        &prepared,
                        candidate,
                        &aux,
                        challenges,
                        &(),
                    )
                })
        };
        assert_eq!(run(1, &base), Ok(()));
        assert_eq!(run(4, &base), Ok(()));
        let mut invalid = base;
        invalid[0][0] = F::ONE;
        assert_eq!(
            run(1, &invalid),
            Err(ProofManagedNoteStarkErrorV1::Constraint)
        );
        assert_eq!(
            run(4, &invalid),
            Err(ProofManagedNoteStarkErrorV1::Constraint)
        );
    }

    /// The same prepared profile under the test-only unmasked control prefix.
    fn unmasked_control_v1(prepared: &PreparedNoteProfileV1) -> PreparedNoteProfileV1 {
        let mut control = prepared.clone();
        control.protocol.parameters.proof_magic = quotient_mask_audit::UNMASKED_CONTROL_MAGIC_V1;
        control.protocol.parameters.quotient_mask_domain = None;
        control
    }

    #[test]
    fn unmasked_quotient_split_is_reachable_only_under_the_test_control_prefix() {
        let adapter = MockAdapterV1::default();
        let mut prepared = prepare_note_profile_v1(&adapter).expect("mock profile");
        prepared.protocol.parameters.quotient_mask_domain = None;
        let lde_size = prepared.layout.common_lde_size();
        let (base, aux) = (
            vec![vec![F::ZERO; lde_size]; NOTE_COPY_WIDTH_V1],
            vec![vec![F::ZERO; lde_size]; NOTE_COPY_AUX_WIDTH_V1],
        );
        let evaluation_log2 = quotient_evaluation_log2_v1(&prepared).expect("quotient subgroup");
        let fixed = fixed_lde_columns_v1(
            &prepared.fixed_columns,
            prepared.trace_log2,
            evaluation_log2,
        )
        .expect("fixed subgroup");
        let copy = NoteCopyChallengesV1 {
            lanes: std::array::from_fn(|_| NoteCopyLaneChallengesV1 {
                beta: F(3),
                gamma: F(5),
            }),
        };
        let alphas = vec![vec![E::ONE; prepared.constraint_count]];
        // Supply the same valid draw budget even for a malformed protocol:
        // this control must still reach the quotient builder's own refusal.
        let masked = prepare_note_profile_v1(&adapter).expect("mock profile");
        let compose = |prepared: &PreparedNoteProfileV1| {
            composition_lane_coefficients_v1(
                &adapter,
                prepared,
                (&base, &aux, &fixed),
                copy,
                &(),
                &alphas,
                &mut ChaCha12Rng::from_seed([0x6e; 32]),
                masked.mask_inventory_v1()?.boundary,
                NoteProverModeV1::Honest,
            )
            .map(|_| ())
        };
        assert_eq!(compose(&masked), Ok(()));
        // A profile without masks that reaches the quotient builder is refused unless it
        // carries the test-only control prefix.
        assert_eq!(
            compose(&prepared),
            Err(ProofManagedNoteStarkErrorV1::InvalidProfile)
        );
        assert_eq!(compose(&unmasked_control_v1(&prepared)), Ok(()));
    }

    #[test]
    fn note_profiles_without_their_masked_quotient_geometry_are_refused() {
        let adapter = MockAdapterV1::default();
        let protocol = adapter.protocol_v1();
        assert_eq!(protocol.validate(), Ok(()));
        assert_eq!(
            protocol.masked_quotient_geometry_v1(),
            Ok((9_216, 9_078, 138))
        );
        let refused = |protocol: ProofManagedNoteStarkProtocolV1| {
            assert_eq!(
                protocol.validate(),
                Err(ProofManagedNoteStarkErrorV1::InvalidProfile)
            );
        };
        let mut unmasked = protocol;
        unmasked.parameters.quotient_mask_domain = None;
        refused(unmasked);
        // One clause names one geometry, so a profile admits exactly one trace size.
        let mut ranged = protocol;
        ranged.parameters.minimum_trace_log2 -= 1;
        refused(ranged);
        assert_eq!(
            masked_quotient_descriptor_clause_v1(4, 9_216, 9_078),
            ":quotient=adjacent-masked-monomial-blocks:blocks=4:cap=9216:stride=9078:boundary-mask=138-fp4:"
        );
        let clause = "quotient=adjacent-masked-monomial-blocks:blocks=4:cap=9216:stride=9078:boundary-mask=138-fp4:";
        let descriptor =
            core::str::from_utf8(MOCK_PROFILE_DESCRIPTOR_V1).expect("ASCII descriptor");
        for replacement in [
            // The pre-repair APX1 statement of the geometry.
            "quotient=4-masked-blocks:cap9216:stride9079:boundary137fp4:",
            "quotient=adjacent-masked-monomial-blocks:blocks=4:cap=9216:stride=9079:boundary-mask=137-fp4:",
            "quotient=adjacent-masked-monomial-blocks:blocks=4:cap=9216:stride=9078:boundary-mask=139-fp4:",
            "quotient=adjacent-masked-monomial-blocks:blocks=3:cap=9216:stride=9078:boundary-mask=138-fp4:",
            "",
        ] {
            let mut stale = protocol;
            stale.profile_descriptor = Box::leak(
                descriptor
                    .replace(clause, replacement)
                    .into_bytes()
                    .into_boxed_slice(),
            );
            assert_ne!(stale.profile_descriptor, MOCK_PROFILE_DESCRIPTOR_V1);
            refused(stale);
        }
        // Every proving and verifying entry point validates the profile first.
        let mut unmasked_adapter = adapter.clone();
        unmasked_adapter.parameters.quotient_mask_domain = None;
        assert!(matches!(
            prepare_note_profile_v1(&unmasked_adapter),
            Err(ProofManagedNoteStarkErrorV1::InvalidProfile)
        ));
        assert!(matches!(
            prove_proof_managed_note_stark_v1_with_rng(
                &unmasked_adapter,
                &mock_base_columns_v1(),
                &mut ChaCha12Rng::from_seed([0x6f; 32]),
            ),
            Err(ProofManagedNoteStarkErrorV1::InvalidProfile)
        ));
        let (_, _, proof) = proof_fixture_v1();
        assert_eq!(
            verify_proof_managed_note_stark_v1(&unmasked_adapter, proof),
            Err(ProofManagedNoteStarkErrorV1::InvalidProfile)
        );
        // The unmasked control exists only in test builds and only under its reserved prefix.
        let mut control = unmasked;
        control.parameters.proof_magic = quotient_mask_audit::UNMASKED_CONTROL_MAGIC_V1;
        assert_eq!(control.validate(), Ok(()));
    }

    // Independent coefficient oracle for the masked note split. Work in a
    // rectangular coefficient matrix and explicitly place both signed terms.
    fn reference_masked_quotient_v1(
        evaluations: &[E],
        prepared: &PreparedNoteProfileV1,
    ) -> Vec<Vec<E>> {
        use crate::privacy_engines::transparent_stark::{
            goldilocks_fp4_ifft_v1, random_goldilocks_fp4_v1,
        };
        let mut coefficients = evaluations.to_vec();
        let log = u8::try_from(evaluations.len().ilog2()).unwrap();
        goldilocks_fp4_ifft_v1(
            &mut coefficients,
            goldilocks_primitive_root_v1(log).unwrap(),
        )
        .unwrap();
        let shift = F(GOLDILOCKS_GENERATOR_V1);
        let inverse = shift.inv().unwrap();
        let mut power = F::ONE;
        let parameters = prepared.protocol.parameters;
        let cap = prepared.layout.fri_degree_cap(parameters).unwrap();
        // Every note profile reserves one coefficient for the DEEP opening and one unopened mask.
        let reserve = parameters.query_count + 2;
        let stride = cap - reserve;
        let mut blocks = vec![vec![E::ZERO; cap]; parameters.composition_degree_chunks];
        for (degree, coefficient) in coefficients.into_iter().enumerate() {
            if degree / stride < blocks.len() {
                blocks[degree / stride][degree % stride] = coefficient.mul_base(power);
            } else {
                assert_eq!(coefficient, E::ZERO);
            }
            power = power.mul(inverse);
        }
        let mut source = ChaCha12Rng::from_seed([0x6d; 32]);
        let mut rng = NoteQuotientMaskRngV1::new(
            &mut source,
            parameters.quotient_mask_domain.expect("masked profile"),
        )
        .unwrap();
        for boundary in 1..blocks.len() {
            for term in 0..reserve {
                let mask = random_goldilocks_fp4_v1(&mut rng).unwrap();
                blocks[boundary - 1][stride + term] = mask;
                blocks[boundary][term] = blocks[boundary][term].sub(mask);
            }
        }
        let root = goldilocks_primitive_root_v1(prepared.layout.common_lde_log2()).unwrap();
        blocks
            .into_iter()
            .map(|block| {
                goldilocks_fp4_evaluate_coset_v1(
                    &block,
                    prepared.layout.common_lde_size(),
                    root,
                    shift,
                )
                .unwrap()
            })
            .collect()
    }

    fn composition_lanes_v1<A: ProofManagedNoteStarkAdapterV1>(
        adapter: &A,
        prepared: &PreparedNoteProfileV1,
        columns: NoteLdeColumnsV1<'_>,
        copy: NoteCopyChallengesV1,
        challenges: &A::ProfileChallenges,
        alphas: &[Vec<E>],
        rng: &mut impl TryRng,
    ) -> Result<Vec<Vec<Vec<E>>>, ProofManagedNoteStarkErrorV1> {
        let coefficients = ZeroizingExtensionFieldCubeV1::from(composition_lane_coefficients_v1(
            adapter,
            prepared,
            columns,
            copy,
            challenges,
            alphas,
            rng,
            prepared.mask_inventory_v1()?.boundary,
            NoteProverModeV1::Honest,
        )?);
        Ok(
            evaluate_composition_lanes_v1(&coefficients, prepared.layout.common_lde_log2())?
                .into_inner(),
        )
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn composition_lanes_are_identical_to_serial_across_rayon_widths() {
        const TRACE_LOG2: u8 = PROOF_MANAGED_NOTE_TERMINAL_LOG2_V1;
        let adapter = MockAdapterV1::default();
        let mut protocol = adapter.protocol_v1();
        protocol.parameters.minimum_trace_log2 = TRACE_LOG2;
        protocol.parameters.maximum_trace_log2 = TRACE_LOG2;
        // This focused quotient-scheduling test does not construct a proof. Widen its terminal
        // degree cap only enough to admit the smaller domain; release-profile geometry remains
        // pinned and is covered separately by the Protocol-2 dimension tests.
        protocol.parameters.terminal_degree_bound = (1_usize << 8) - 1;
        let layout = aggregate::AggregateProofLayoutV1::new(
            protocol.parameters,
            vec![aggregate::AggregateTraceGroupLayoutV1 {
                native_trace_log2: TRACE_LOG2,
                segment_instances: 1,
                base_width: NOTE_COPY_WIDTH_V1,
                aux_width: NOTE_COPY_AUX_WIDTH_V1,
            }],
        )
        .expect("focused composition layout");
        let trace_size = 1_usize << TRACE_LOG2;
        let lde_size = layout.common_lde_size();
        let prepared = PreparedNoteProfileV1 {
            protocol,
            trace_log2: TRACE_LOG2,
            trace_size,
            base_width: NOTE_COPY_WIDTH_V1,
            aux_width: NOTE_COPY_AUX_WIDTH_V1,
            fixed_width: NOTE_COPY_FIXED_WIDTH_V1,
            constraint_count: NOTE_COPY_CONSTRAINT_COUNT_V1 + 1,
            layout,
            fixed_columns: Vec::new(),
        };
        let synthetic_columns = |width: usize, salt: u64| {
            (0..width)
                .map(|column| {
                    (0..lde_size)
                        .map(|row| {
                            F::reduce(
                                u128::from(salt + 1)
                                    * u128::try_from(column + 3).expect("small column")
                                    * u128::try_from(row + 5).expect("small row"),
                            )
                        })
                        .collect::<Vec<_>>()
                })
                .collect::<Vec<_>>()
        };
        let base_lde = synthetic_columns(NOTE_COPY_WIDTH_V1, 11);
        let aux_lde = synthetic_columns(NOTE_COPY_AUX_WIDTH_V1, 17);
        let fixed_lde = synthetic_columns(NOTE_COPY_FIXED_WIDTH_V1, 23);
        let copy_challenges = NoteCopyChallengesV1 {
            lanes: std::array::from_fn(|lane| NoteCopyLaneChallengesV1 {
                beta: F(u64::try_from(lane + 29).expect("small beta")),
                gamma: F(u64::try_from(lane + 41).expect("small gamma")),
            }),
        };
        let alphas = (0..PROOF_MANAGED_NOTE_SECURITY_LANES_V1)
            .map(|lane| {
                (0..prepared.constraint_count)
                    .map(|constraint| {
                        E::from_base(F::reduce(
                            u128::try_from(lane + 2).expect("small lane")
                                * u128::try_from(constraint + 7).expect("small constraint"),
                        ))
                    })
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        let evaluation_log2 = quotient_evaluation_log2_v1(&prepared).expect("quotient subgroup");
        let evaluation_size = 1_usize << evaluation_log2;
        let stride = lde_size / evaluation_size;
        let fixed_subgroup = fixed_lde
            .iter()
            .map(|column| column.iter().step_by(stride).copied().collect::<Vec<_>>())
            .collect::<Vec<_>>();
        let run = |threads, prepared: &PreparedNoteProfileV1| {
            rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .expect("private test thread pool")
                .install(|| {
                    composition_lanes_v1(
                        &adapter,
                        prepared,
                        (&base_lde, &aux_lde, &fixed_subgroup),
                        copy_challenges,
                        &(),
                        &alphas,
                        &mut ChaCha12Rng::from_seed([0x6d; 32]),
                    )
                    .expect("parallel composition lanes")
                })
        };

        let lde_root = goldilocks_primitive_root_v1(prepared.layout.common_lde_log2())
            .expect("composition LDE root");
        let next_stride = prepared.layout.trace_groups()[0]
            .next_stride(prepared.layout.common_lde_log2())
            .expect("composition next-row stride");
        // Synthetic columns are not low degree, so the serial oracle evaluates the same
        // quotient subgroup as the driver; full-domain equality is checked on a genuine trace.
        let mut serial_lanes = (0..PROOF_MANAGED_NOTE_SECURITY_LANES_V1)
            .map(|_| Vec::with_capacity(evaluation_size))
            .collect::<Vec<_>>();
        let step = lde_root.pow(stride as u128);
        let mut x = F(GOLDILOCKS_GENERATOR_V1);
        for index in (0..lde_size).step_by(stride) {
            let next = (index + next_stride) % lde_size;
            let residues = all_constraint_residues_v1(
                &adapter,
                &prepared,
                (
                    &row_at_columns_v1(&base_lde, index).expect("serial current base"),
                    &row_at_columns_v1(&base_lde, next).expect("serial next base"),
                ),
                (
                    &row_at_columns_v1(&aux_lde, index).expect("serial current auxiliary"),
                    &row_at_columns_v1(&aux_lde, next).expect("serial next auxiliary"),
                ),
                &row_at_columns_v1(&fixed_lde, index).expect("serial fixed"),
                copy_challenges,
                &(),
            )
            .expect("serial constraint residues");
            let inverse_vanishing = x
                .pow(trace_size as u128)
                .sub(F::ONE)
                .inv()
                .expect("composition coset is disjoint from the trace domain");
            for (lane, values) in serial_lanes.iter_mut().enumerate() {
                let numerator = residues
                    .iter()
                    .zip(&alphas[lane])
                    .fold(E::ZERO, |sum, (residue, alpha)| {
                        sum.add(alpha.mul_base(*residue))
                    });
                values.push(numerator.mul_base(inverse_vanishing));
            }
            x = x.mul(step);
        }
        let control = unmasked_control_v1(&prepared);
        let serial = serial_lanes
            .iter()
            .map(|lane| {
                aggregate::split_composition_subgroup_evaluations_v1(
                    lane,
                    evaluation_log2,
                    control.protocol.parameters,
                    &control.layout,
                )
                .expect("serial composition split")
            })
            .collect::<Vec<_>>();
        assert_eq!(run(1, &control), serial);
        assert_eq!(run(4, &control), serial);
        let expected = vec![reference_masked_quotient_v1(&serial_lanes[0], &prepared)];
        assert_eq!(run(1, &prepared), expected);
        assert_eq!(run(4, &prepared), expected);
        let mut settlement = prepared.clone();
        settlement.protocol.parameters.proof_magic = *b"APZ1";
        settlement.protocol.parameters.quotient_mask_domain =
            Some(b"iroha.privacy.atomic-private-settlement.quotient-boundary-masks.v1");
        let expected = vec![reference_masked_quotient_v1(&serial_lanes[0], &settlement)];
        assert_eq!(run(1, &settlement), expected);
        assert_eq!(run(4, &settlement), expected);
    }

    #[test]
    fn quotient_subgroup_composition_equals_the_full_domain_split() {
        let adapter = MockAdapterV1::default();
        let prepared = prepare_note_profile_v1(&adapter).expect("mock profile");
        let lde_log2 = prepared.layout.common_lde_log2();
        let lde_size = prepared.layout.common_lde_size();
        let evaluation_log2 = quotient_evaluation_log2_v1(&prepared).expect("quotient subgroup");
        assert!(
            evaluation_log2 < lde_log2,
            "the genuine mock quotient is determined by a proper LDE subgroup"
        );
        let base = mock_base_columns_v1();
        let mut rng = ChaCha12Rng::from_seed([0x5A; 32]);
        let (base_lde, _base_coefficients) =
            masked_lde_columns_v1(&base, prepared.trace_log2, lde_log2, &mut rng)
                .expect("masked base LDE");
        let copy_challenges = NoteCopyChallengesV1 {
            lanes: std::array::from_fn(|lane| NoteCopyLaneChallengesV1 {
                beta: F(u64::try_from(lane + 29).expect("small beta")),
                gamma: F(u64::try_from(lane + 41).expect("small gamma")),
            }),
        };
        let aux = build_note_copy_aux_columns_v1(
            &base,
            &prepared.fixed_columns,
            copy_challenges,
            prepared.trace_size,
        )
        .expect("copy auxiliary columns");
        let (aux_lde, _aux_coefficients) =
            masked_lde_columns_v1(&aux, prepared.trace_log2, lde_log2, &mut rng)
                .expect("masked auxiliary LDE");
        let fixed_lde =
            fixed_lde_columns_v1(&prepared.fixed_columns, prepared.trace_log2, lde_log2)
                .expect("fixed LDE");
        let fixed_subgroup = fixed_lde_columns_v1(
            &prepared.fixed_columns,
            prepared.trace_log2,
            evaluation_log2,
        )
        .expect("quotient-subgroup fixed LDE");
        let stride = lde_size / (1_usize << evaluation_log2);
        for (full, selected) in fixed_lde.iter().zip(&fixed_subgroup) {
            assert_eq!(
                selected,
                &full.iter().step_by(stride).copied().collect::<Vec<_>>(),
                "fixed-policy subgroup values match the full-domain oracle exactly",
            );
        }
        let alphas = vec![
            (0..prepared.constraint_count)
                .map(|constraint| {
                    let constraint = u64::try_from(constraint).expect("small constraint");
                    E::canonical([
                        constraint + 3,
                        2 * constraint + 5,
                        3 * constraint + 7,
                        5 * constraint + 11,
                    ])
                    .expect("canonical alpha")
                })
                .collect::<Vec<_>>(),
        ];
        let control = unmasked_control_v1(&prepared);
        let subgroup = composition_lanes_v1(
            &adapter,
            &control,
            (&base_lde, &aux_lde, &fixed_subgroup),
            copy_challenges,
            &(),
            &alphas,
            &mut ChaCha12Rng::from_seed([0x6d; 32]),
        )
        .expect("subgroup composition");
        let inverse_vanishing = aggregate::trace_vanishing_inverse_period_v1(
            prepared.trace_log2,
            lde_log2,
            F(GOLDILOCKS_GENERATOR_V1),
        )
        .expect("vanishing period");
        let next_stride = prepared.layout.trace_groups()[0]
            .next_stride(lde_log2)
            .expect("next stride");
        let full = (0..lde_size)
            .map(|index| {
                let next = (index + next_stride) % lde_size;
                let residues = all_constraint_residues_v1(
                    &adapter,
                    &prepared,
                    (
                        &row_at_columns_v1(&base_lde, index).expect("current base"),
                        &row_at_columns_v1(&base_lde, next).expect("next base"),
                    ),
                    (
                        &row_at_columns_v1(&aux_lde, index).expect("current auxiliary"),
                        &row_at_columns_v1(&aux_lde, next).expect("next auxiliary"),
                    ),
                    &row_at_columns_v1(&fixed_lde, index).expect("fixed"),
                    copy_challenges,
                    &(),
                )
                .expect("full-domain residues");
                residues
                    .iter()
                    .zip(&alphas[0])
                    .fold(E::ZERO, |sum, (residue, alpha)| {
                        sum.add(alpha.mul_base(*residue))
                    })
                    .mul_base(inverse_vanishing[index % inverse_vanishing.len()])
            })
            .collect::<Vec<_>>();
        let expected = aggregate::split_composition_evaluations_v1(
            &full,
            control.protocol.parameters,
            &control.layout,
        )
        .expect("full-domain split");
        assert_eq!(subgroup, vec![expected]);
        let masked = prepared;
        let subgroup = composition_lanes_v1(
            &adapter,
            &masked,
            (&base_lde, &aux_lde, &fixed_subgroup),
            copy_challenges,
            &(),
            &alphas,
            &mut ChaCha12Rng::from_seed([0x6d; 32]),
        )
        .expect("masked subgroup composition");
        assert_eq!(subgroup, vec![reference_masked_quotient_v1(&full, &masked)]);
    }

    fn proof_fixture_v1() -> &'static (MockAdapterV1, Vec<Vec<F>>, Vec<u8>) {
        static FIXTURE: OnceLock<(MockAdapterV1, Vec<Vec<F>>, Vec<u8>)> = OnceLock::new();
        FIXTURE.get_or_init(|| {
            let adapter = MockAdapterV1::default();
            let base = mock_base_columns_v1();
            let mut rng = ChaCha12Rng::from_seed([0xA5; 32]);
            let proof = prove_proof_managed_note_stark_v1_with_rng(&adapter, &base, &mut rng)
                .expect("canonical mock candidate")
                .verify_into_bytes_v1(&adapter)
                .expect("independently verified mock proof");
            (adapter, base, proof)
        })
    }
    struct MaxValueRng;
    impl rand::TryRng for MaxValueRng {
        type Error = core::convert::Infallible;
        fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
            Ok(u32::MAX)
        }
        fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
            Ok(u64::MAX)
        }
        fn try_fill_bytes(&mut self, destination: &mut [u8]) -> Result<(), Self::Error> {
            destination.fill(0xFF);
            Ok(())
        }
    }
    #[test]
    fn note_mask_partial_source_failure_erases_and_quarantines_the_attempt() {
        struct Fault {
            calls: usize,
            unwind: bool,
        }
        impl TryRng for Fault {
            type Error = std::io::Error;
            fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
                unreachable!("the source only supplies canonical bytes")
            }
            fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
                unreachable!("the source only supplies canonical bytes")
            }
            fn try_fill_bytes(&mut self, out: &mut [u8]) -> Result<(), Self::Error> {
                self.calls += 1;
                if self.calls < 3 {
                    out.fill(0x51);
                    return Ok(());
                }
                out[..3].fill(0x57);
                assert!(!self.unwind, "injected public test failure");
                Err(std::io::Error::other("SOURCE_DETAIL_SENTINEL"))
            }
        }
        for unwind in [false, true] {
            let mut source = Fault { calls: 0, unwind };
            let mut stream = NoteQuotientMaskRngV1::new(&mut source, b"test").unwrap();
            let mut out = [0xEE; 83];
            stream.try_fill_bytes(&mut out).unwrap();
            assert!(out.iter().any(|v| *v != 0));
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                stream.try_fill_bytes(&mut out)
            }));
            assert!(out.iter().all(|byte| *byte == 0));
            if unwind {
                assert!(result.is_err());
            } else {
                let refusal = result.unwrap().unwrap_err();
                assert_eq!(refusal, ProofManagedNoteStarkErrorV1::Randomness);
                assert!(!format!("{refusal:?} {refusal}").contains("SOURCE_DETAIL_SENTINEL"));
            }
            out.fill(0xEE);
            assert!(stream.try_fill_bytes(&mut out).is_err());
            assert!(out.iter().all(|byte| *byte == 0));
            assert!(stream.try_next_u32().is_err());
            assert!(stream.try_next_u64().is_err());
            assert_eq!(source.calls, 3, "a failed source must never be retried");
        }
    }

    #[test]
    fn settlement_quotient_mask_rng_matches_domain_separated_shake_and_fresh_draws() {
        // SHAKE256(label || [0xff; 64]), XOR the separate all-ff candidate bytes.
        // The test source is deterministic so the purpose string and both word
        // encodings are independently pinned.
        let mut source = MaxValueRng;
        let domain =
            crate::privacy_engines::atomic_private_settlement::stark::SETTLEMENT_PARAMETERS_V1
                .quotient_mask_domain
                .expect("APZ1 masks the quotient");
        let mut rng = NoteQuotientMaskRngV1::new(&mut source, domain).unwrap();
        assert_eq!(rng.try_next_u32().unwrap(), 0x87a2_7ec1);
        assert_eq!(rng.try_next_u64().unwrap(), 0x4f80_ceb4_fbb1_aad6);
        let mut tail = [0_u8; 8];
        rng.try_fill_bytes(&mut tail).unwrap();
        assert_eq!(tail, [0xa9, 0xb5, 0xbd, 0xaf, 0x4b, 0x5a, 0x0e, 0xde]);
    }
    /// Pin each SHAKE domain independently using a synthetic all-ff source. Then run
    /// fresh test streams concurrently and compare each with its serial sequence.
    /// A replay of an RNG snapshot *does* repeat masks. Prefix checks cannot detect it.
    #[test]
    fn note_boundary_streams_are_invocation_local_and_domain_separated() {
        use crate::privacy_engines::prover_randomness::HealthCheckedTryCryptoRngV1;
        use crate::privacy_engines::{
            atomic_private_settlement, ivm_private_note, pq_masp, private_swap,
        };
        for (profile, expected) in [
            (
                ivm_private_note::stark::private_note_protocol_v1(),
                0xe442_24ea_0641_8913,
            ),
            (pq_masp::stark::pq_masp_protocol_v1(), 0x672a_3c79_36a1_16d2),
            (
                atomic_private_settlement::stark::settlement_protocol_v1(),
                0xfbb1_aad6_87a2_7ec1,
            ),
            (
                private_swap::private_swap_stark_protocol_v1(),
                0x3ef9_369f_5e62_56b8,
            ),
        ] {
            let domain = profile.parameters.quotient_mask_domain.unwrap();
            let mut synthetic = MaxValueRng;
            let mut pinned = NoteQuotientMaskRngV1::new(&mut synthetic, domain).unwrap();
            assert_eq!(pinned.try_next_u64().unwrap(), expected);
            let run = |seed: u64| {
                let mut source = ChaCha12Rng::seed_from_u64(seed);
                std::array::from_fn::<_, 2, _>(|_| {
                    let mut checked = HealthCheckedTryCryptoRngV1::new(&mut source).unwrap();
                    let mut masks = NoteQuotientMaskRngV1::new(&mut checked, domain).unwrap();
                    let mut out = [0; 64];
                    masks.try_fill_bytes(&mut out).unwrap();
                    out
                })
            };
            let (a, b) = rayon::join(|| run(741), || run(742));
            assert!(a == run(741) && b == run(742));
            assert!(a[0] != a[1] && b[0] != b[1] && a.iter().all(|v| !b.contains(v)));
        }
    }

    #[test]
    fn candidate_debug_exposes_length_without_encoded_bytes() {
        let candidate = ProofManagedNoteCandidateV1 {
            encoded: zeroize::Zeroizing::new(b"OPAQUE_PROOF_SENTINEL".to_vec()),
        };
        let debug = format!("{candidate:?}");
        assert!(debug.contains("encoded_len: 21"));
        assert!(!debug.contains("OPAQUE_PROOF_SENTINEL"));
        assert!(!debug.contains("79, 80, 65, 81"));
    }
    #[test]
    fn candidate_releases_bytes_only_after_one_complete_public_input_verification() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        let (adapter, _, bytes) = proof_fixture_v1();
        let reads = Arc::new(AtomicUsize::new(0));
        let mut public_adapter = adapter.clone();
        public_adapter.public_input_reads = Some(reads.clone());
        let candidate = ProofManagedNoteCandidateV1 {
            encoded: zeroize::Zeroizing::new(bytes.clone()),
        };
        let original = candidate.encoded.as_ptr();
        let verified = candidate
            .verify_into_bytes_v1(&public_adapter)
            .expect("valid candidate releases bytes");
        assert_eq!(original, verified.as_ptr());
        assert_eq!(&verified, bytes);
        assert_eq!(reads.load(Ordering::SeqCst), 1);

        let mut corrupted = bytes.clone();
        corrupted[0] ^= 1;
        assert!(
            ProofManagedNoteCandidateV1 {
                encoded: zeroize::Zeroizing::new(corrupted)
            }
            .verify_into_bytes_v1(&public_adapter)
            .is_err()
        );
        public_adapter.public_digest = PrivacyOuterDigestV1::from_bytes([0x25; 48]);
        assert!(
            ProofManagedNoteCandidateV1 {
                encoded: zeroize::Zeroizing::new(bytes.clone())
            }
            .verify_into_bytes_v1(&public_adapter)
            .is_err()
        );
    }
    #[test]
    fn shared_geometry_descriptor_and_digest_match_every_driver_constant() {
        let expected = format!(
            "proof-managed-note-stark-geometry-v1:proof={}:base-field=goldilocks:challenge-field=goldilocks-fp4:merkle=sha3-384:transcript=sha3-384:copy-width={}:copy-lanes={}:copy-aux-width={}:copy-fixed-width={}:copy-constraints={}:copy-constraint-degree={}:security-lanes={}:queries={}:lde-blowup={}:composition-degree-chunks={}:deep-points={}:deep-openings=base-current,base-next,aux-current,aux-next,composition:deep-mixes=independent:max-native-trace-log2={}:trace-mask-degree={}:trace-mask-coefficients={}:max-constraint-degree={}:fri-terminal={}:fri-degree={}:fri-input=deep-ali:fri-theorem=affine-batched-theorem2:affine-batching-coefficient=3/2:batching-m={}:rho-upper-bound={}/{}:binary-fold-arity={}:extension-field-lower-bound-bits={}:query-error-bits={}:fri-algebraic-commitment-error-bits-min={}:target-soundness-bits={}:grinding={}-nonadditive:frame=privacy-sha3-384-be-v1:scalar-fp4=bounded-be-u64-rejection:query-source=2^64:codec=fixed-public-profile-length-opaque-digest48-canonical-be-fields:frontiers=canonical-minimal:padding=required-zero-tail-to-maximum-encoded-proof-with-deep-v1",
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
            PROOF_MANAGED_NOTE_FRI_BINARY_FOLD_ARITY_V1,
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
        let digest = proof_managed_note_stark_profile_digest_v1(
            &MOCK_DOMAINS_V1,
            MOCK_PROFILE_DESCRIPTOR_V1,
        )
        .expect("profile digest");
        assert_eq!(
            digest,
            proof_managed_note_stark_profile_digest_v1(
                &MOCK_DOMAINS_V1,
                MOCK_PROFILE_DESCRIPTOR_V1,
            )
            .expect("replayed profile digest"),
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
                commitment_error_bits: 199,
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
        // Use a smaller native domain with a test-only terminal bound that
        // still satisfies the Protocol-2 FRI-mask inequality. The production
        // parameter certificate is exercised separately; this test isolates
        // the DEEP materialization/opening differential.
        const DIFFERENTIAL_TRACE_LOG2_V1: u8 = 9;
        let mut parameters = mock_parameters_v1();
        parameters.minimum_trace_log2 = DIFFERENTIAL_TRACE_LOG2_V1;
        parameters.maximum_trace_log2 = DIFFERENTIAL_TRACE_LOG2_V1;
        parameters.terminal_degree_bound = 255;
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
        // Committed columns are coset evaluations of genuine polynomials; the codeword builder
        // receives those polynomials' coefficients and the opened-row verifier their evaluations.
        let lde_root = goldilocks_primitive_root_v1(layout.common_lde_log2()).expect("LDE root");
        let polynomial = |seed: u64| {
            (0..48_u64)
                .map(|degree| F((seed + 1) * (degree + 3) * (degree + 5) % 1_000_003))
                .collect::<Vec<_>>()
        };
        let lde = |coefficients: &Vec<F>| {
            super::super::transparent_stark::goldilocks_evaluate_coset_v1(
                coefficients,
                rows,
                lde_root,
                F(GOLDILOCKS_GENERATOR_V1),
            )
            .expect("coset evaluation")
        };
        let base_coefficients = vec![polynomial(3), polynomial(7)];
        let aux_coefficients = vec![polynomial(13)];
        let base_lde = base_coefficients.iter().map(lde).collect::<Vec<_>>();
        let aux_lde = aux_coefficients.iter().map(lde).collect::<Vec<_>>();
        let composition_coefficients = (0..parameters.composition_degree_chunks)
            .map(|chunk| {
                (0..32 + chunk * 8)
                    .map(|i| E::canonical([i as u64, chunk as u64, 3 * i as u64 + 7, 19]).unwrap())
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        let compositions = vec![
            aggregate::evaluate_composition_coefficients_v1(
                &composition_coefficients,
                layout.common_lde_log2(),
            )
            .expect("composition codewords"),
        ];
        let base_tree = aggregate::row_tree_v1(
            MOCK_DOMAINS_V1.digest_context,
            MOCK_DOMAINS_V1.base_leaf,
            MOCK_DOMAINS_V1.base_node,
            0,
            &base_lde,
            rows,
        )
        .expect("base tree");
        let aux_tree = aggregate::row_tree_v1(
            MOCK_DOMAINS_V1.digest_context,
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
        let deep_point = E::canonical([2, 3, 5, 7]).expect("canonical nonzero DEEP point");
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
                base_current: vec![
                    E::canonical([23, 71, 73, 79]).unwrap(),
                    E::canonical([29, 83, 89, 97]).unwrap(),
                ],
                base_next: vec![
                    E::canonical([31, 101, 103, 107]).unwrap(),
                    E::canonical([37, 109, 113, 127]).unwrap(),
                ],
                aux_current: vec![E::canonical([41, 131, 137, 139]).unwrap()],
                aux_next: vec![E::canonical([43, 149, 151, 157]).unwrap()],
            }],
            composition: vec![
                E::canonical([47, 64, 78, 90]).unwrap(),
                E::canonical([53, 70, 84, 96]).unwrap(),
                E::canonical([59, 76, 90, 102]).unwrap(),
                E::canonical([61, 78, 92, 104]).unwrap(),
            ],
        };
        aggregate::validate_deep_lane_mixes_v1(core::slice::from_ref(&mix), parameters, &layout)
            .expect("DEEP mix");
        let build_codeword = |threads| {
            rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .expect("private test thread pool")
                .install(|| {
                    mixed_deep_fri_base_v1(
                        &base_coefficients,
                        &aux_coefficients,
                        &composition_coefficients,
                        &deep,
                        deep_point,
                        &mix,
                        0,
                        parameters,
                        &layout,
                    )
                    .expect("DEEP codeword")
                })
        };
        let codeword = build_codeword(1);
        assert_eq!(codeword, build_codeword(4));
        assert_eq!(codeword, build_codeword(8));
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
        for index in 0..rows {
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
                (query_point, deep_point),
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
    fn shared_deep_powers_reject_empty_and_mismatched_trace_columns() {
        let base = [vec![F(1), F(2)]];
        let short = [vec![F(3)]];
        let empty: &[Vec<F>] = &[];
        for (left, right) in [
            (base.as_slice(), short.as_slice()),
            (empty, &base),
            (&base, empty),
        ] {
            assert!(matches!(
                evaluate_masked_coefficients_at_deep_v1(left, right, 3, E::from_base(F(19))),
                Err(ProofManagedNoteStarkErrorV1::InvalidTrace)
            ));
        }
    }

    #[test]
    fn retained_masked_coefficients_match_materialized_lde_at_both_deep_points() {
        // Match the valid, bounded differential geometry used immediately
        // above to check the retained coefficients against both materialized openings.
        const MASK_DIFFERENTIAL_TRACE_LOG2_V1: u8 = 9;
        let trace_log2 = MASK_DIFFERENTIAL_TRACE_LOG2_V1;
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
        let mut rng = ChaCha12Rng::from_seed([0xD4; 32]);
        let (lde, coefficients) =
            masked_lde_columns_v1(&columns, trace_log2, lde_log2, &mut rng).expect("masked LDE");
        let deep_point = E::canonical([7, 3, 1, 0]).expect("canonical extension-field DEEP point");
        let mut parameters = mock_parameters_v1();
        parameters.minimum_trace_log2 = trace_log2;
        parameters.maximum_trace_log2 = trace_log2;
        parameters.terminal_degree_bound = 255;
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
        let openings = evaluate_masked_coefficients_at_deep_v1(
            &coefficients[..1],
            &coefficients[1..],
            trace_log2,
            deep_point,
        )
        .expect("retained masked coefficients");
        let native_root = goldilocks_primitive_root_v1(trace_log2).expect("native root");
        let next_point = deep_point.mul_base(native_root);
        for (column_index, codeword) in lde.iter().enumerate() {
            let materialized = aggregate::evaluate_base_coset_polynomial_at_fp4_points_v1(
                codeword,
                lde_log2,
                &[deep_point, next_point],
            )
            .expect("materialized LDE interpolation");
            assert_eq!(openings[column_index].0, [materialized[0]]);
            assert_eq!(openings[column_index].1, [materialized[1]]);
        }
    }
    // Frozen pre-optimization row-matrix algorithm, kept only as an equivalence oracle.
    fn transposed_copy_aux_reference_v1(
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
        let base_rows =
            ZeroizingBaseFieldMatrixV1::from(columns_to_rows_v1(base_columns, trace_size)?);
        let fixed_rows = columns_to_rows_v1(fixed_columns, trace_size)?;
        let mut rows = ZeroizingBaseFieldMatrixV1::from(vec![
            vec![F::ZERO; NOTE_COPY_AUX_WIDTH_V1];
            trace_size
        ]);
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
        let columns =
            ZeroizingBaseFieldMatrixV1::from(rows_to_columns_v1(&rows, NOTE_COPY_AUX_WIDTH_V1)?);
        Ok(columns.into_inner())
    }

    #[test]
    fn copy_aux_direct_columns_match_transposed_reference_and_refusals() {
        let adapter = MockAdapterV1::default();
        let prepared = prepare_note_profile_v1(&adapter).expect("profile");
        let mut base = mock_base_columns_v1();
        let mut fixed = prepared.fixed_columns.clone();
        // Unrelated profile columns remain shape-checked but cannot influence the copy chip.
        base.extend((0..16).map(|index| vec![F(index + 257); prepared.trace_size]));
        fixed.extend((0..4).map(|index| vec![F(index + 521); prepared.trace_size]));
        let challenges = NoteCopyChallengesV1 {
            lanes: std::array::from_fn(|lane| NoteCopyLaneChallengesV1 {
                beta: F(u64::try_from(lane + 2).expect("small beta")),
                gamma: F(u64::try_from(lane + 11).expect("small gamma")),
            }),
        };
        let compare = |base: &[Vec<F>], fixed: &[Vec<F>], challenges| {
            let actual =
                build_note_copy_aux_columns_v1(base, fixed, challenges, prepared.trace_size);
            assert_eq!(
                actual,
                transposed_copy_aux_reference_v1(base, fixed, challenges, prepared.trace_size),
            );
            actual
        };
        compare(&base, &fixed, challenges).expect("same exact auxiliary matrix");
        let mut collision = challenges;
        collision.lanes[0].gamma = F::ZERO.sub(
            base[0][0].add(
                collision.lanes[0]
                    .beta
                    .mul(fixed[COPY_FIXED_IDENTITY_OFFSET][0]),
            ),
        );
        compare(&base, &fixed, collision).expect("same total zero-factor behavior");
        let mut bad_base = base.clone();
        bad_base[0][0] = F(256);
        assert_eq!(
            compare(&bad_base, &fixed, challenges),
            Err(ProofManagedNoteStarkErrorV1::Copy)
        );
        let mut bad_fixed = fixed.clone();
        bad_fixed[COPY_FIXED_SIGMA_OFFSET][0] = bad_fixed[COPY_FIXED_SIGMA_OFFSET][0].add(F::ONE);
        assert_eq!(
            compare(&base, &bad_fixed, challenges),
            Err(ProofManagedNoteStarkErrorV1::Copy)
        );
        bad_base = base.clone();
        bad_base.last_mut().expect("unrelated base column").pop();
        assert_eq!(
            compare(&bad_base, &fixed, challenges),
            Err(ProofManagedNoteStarkErrorV1::InvalidTrace)
        );
        bad_fixed = fixed;
        bad_fixed.last_mut().expect("unrelated fixed column").pop();
        assert_eq!(
            compare(&base, &bad_fixed, challenges),
            Err(ProofManagedNoteStarkErrorV1::InvalidTrace)
        );
    }

    #[test]
    fn split_residues_match_ordered_fold_and_refuse_wrong_alpha_counts() {
        let adapter = MockAdapterV1::default();
        let mut prepared = prepare_note_profile_v1(&adapter).unwrap();
        let max = F::ZERO.sub(F::ONE);
        let base = [max; NOTE_COPY_WIDTH_V1];
        let aux = [max; NOTE_COPY_AUX_WIDTH_V1];
        let fixed = [F(23); NOTE_COPY_FIXED_WIDTH_V1];
        let challenges = NoteCopyChallengesV1 {
            lanes: core::array::from_fn(|i| NoteCopyLaneChallengesV1 {
                beta: F(13 + i as u64),
                gamma: F(47 + i as u64),
            }),
        };
        let row = |profile: &PreparedNoteProfileV1| {
            all_constraint_residues_v1(
                &adapter,
                profile,
                (&base, &base),
                (&aux, &aux),
                &fixed,
                challenges,
                &(),
            )
        };
        let residues = row(&prepared).unwrap();
        let mut expected =
            note_copy_constraint_residues_v1(&base, &aux, &aux, &fixed, challenges).unwrap();
        expected.push(base[0]); // The mock profile contributes one final constraint.
        assert!(residues.iter().eq(&expected));
        let alphas = (0..=expected.len())
            .map(|i| E::canonical([i as u64, max.0, 5, 7]).unwrap())
            .collect::<Vec<_>>();
        let scalar = expected
            .iter()
            .zip(&alphas)
            .fold(E::ZERO, |sum, (r, a)| sum.add(a.mul_base(*r)));
        assert_eq!(residues.weighted_sum(&alphas[..expected.len()]), Ok(scalar));
        for n in [
            0,
            NOTE_COPY_CONSTRAINT_COUNT_V1 - 1,
            expected.len() - 1,
            alphas.len(),
        ] {
            assert_eq!(
                residues.weighted_sum(&alphas[..n]),
                Err(ProofManagedNoteStarkErrorV1::InvalidProfile)
            );
        }
        prepared.constraint_count += 1;
        assert!(matches!(
            row(&prepared),
            Err(ProofManagedNoteStarkErrorV1::InvalidProfile)
        ));
    }

    #[test]
    fn copy_byte_packing_matches_termwise_sum_off_the_trace() {
        let challenges = NoteCopyChallengesV1 {
            lanes: core::array::from_fn(|i| NoteCopyLaneChallengesV1 {
                beta: F(13 + i as u64),
                gamma: F(47 + i as u64),
            }),
        };
        let max = F::ZERO.sub(F::ONE);
        let base = [max; NOTE_COPY_WIDTH_V1];
        let fixed = [F::ZERO; NOTE_COPY_FIXED_WIDTH_V1];
        let mut aux = [max; NOTE_COPY_AUX_WIDTH_V1];
        let mut rng = ChaCha12Rng::from_seed([0x56; 32]);
        for _ in 0..8 {
            let residues =
                note_copy_constraint_residues_v1(&base, &aux, &aux, &fixed, challenges).unwrap();
            for (cell, bits) in aux[..NOTE_COPY_BIT_COLUMNS_V1].chunks_exact(8).enumerate() {
                let value = bits
                    .iter()
                    .enumerate()
                    .fold(F::ZERO, |sum, (i, bit)| sum.add(bit.mul(F(1_u64 << i))));
                // Eight Boolean checks, one packing check and two policy checks per cell.
                assert_eq!(residues[11 * cell + 8], base[cell].sub(value));
            }
            for value in &mut aux[..NOTE_COPY_BIT_COLUMNS_V1] {
                *value = F::reduce(u128::from(rng.try_next_u64().unwrap()));
            }
        }
    }

    #[test]
    fn copy_schedule_and_residues_are_exact() {
        let adapter = MockAdapterV1::default();
        let prepared = prepare_note_profile_v1(&adapter).expect("profile");
        let mut transcript =
            new_note_transcript_v1(&prepared, &adapter.public_digest).expect("transcript");
        let dummy_groups = [aggregate::AggregateTraceGroupProofV1 {
            base_root: PrivacyOuterDigestV1::from_bytes([7; 48]),
            aux_root: PrivacyOuterDigestV1::default(),
            base_frontier: Vec::new(),
            aux_frontier: Vec::new(),
        }];
        aggregate::absorb_base_roots_v1(&mut transcript, &prepared.protocol.domains, &dummy_groups)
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
        let duplicate = MockAdapterV1 {
            corrupt_schedule: true,
            ..MockAdapterV1::default()
        };
        assert!(matches!(
            prepare_note_profile_v1(&duplicate),
            Err(ProofManagedNoteStarkErrorV1::Copy)
        ));
        let adapter = MockAdapterV1::default();
        let prepared = prepare_note_profile_v1(&adapter).expect("profile");
        let mut transcript =
            new_note_transcript_v1(&prepared, &adapter.public_digest).expect("transcript");
        let groups = [aggregate::AggregateTraceGroupProofV1 {
            base_root: PrivacyOuterDigestV1::from_bytes([9; 48]),
            aux_root: PrivacyOuterDigestV1::default(),
            base_frontier: Vec::new(),
            aux_frontier: Vec::new(),
        }];
        aggregate::absorb_base_roots_v1(&mut transcript, &prepared.protocol.domains, &groups)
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
    /// The validator runs verification outside Rayon. Exercise that exact
    /// caller with the only global worker occupied by an independent prover.
    #[test]
    fn verification_progresses_while_the_only_rayon_worker_is_busy() {
        use std::{sync::mpsc, time::Duration};
        const CHILD: &str = "IROHA_TEST_SINGLE_WORKER_VERIFIER";
        if std::env::var_os(CHILD).is_none() {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .arg("verification_progresses_while_the_only_rayon_worker_is_busy")
                .arg("--test-threads=1")
                .env(CHILD, "1")
                .env("RAYON_NUM_THREADS", "1")
                .output()
                .unwrap();
            assert!(
                output.status.success()
                    && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
                "child verifier failed: {} {}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }
        assert_eq!(rayon::current_num_threads(), 1);
        assert!(rayon::current_thread_index().is_none());
        let (adapter, _, proof) = proof_fixture_v1();
        let (ready, started) = mpsc::sync_channel(0);
        let (release, gate) = mpsc::sync_channel(0);
        let (done, result) = mpsc::sync_channel(1);
        rayon::spawn(move || {
            ready.send(()).unwrap();
            // A regression must fail instead of hanging the test process.
            let released = gate.recv_timeout(Duration::from_secs(10)).is_ok();
            done.send(released).unwrap();
        });
        started.recv().unwrap();
        verify_proof_managed_note_stark_v1(adapter, proof).expect("canonical proof verifies");
        let _ = release.send(());
        assert!(
            result.recv().unwrap(),
            "verification waited for the occupied pool"
        );
    }

    #[test]
    fn canonical_proof_roundtrips_and_is_statement_bound() {
        let (adapter, _base, proof) = proof_fixture_v1();
        verify_proof_managed_note_stark_v1(adapter, proof).expect("canonical proof verifies");
        assert_eq!(&proof[..4], b"PMN1");
        assert!(proof.len() < adapter.parameters.maximum_proof_bytes);
        let digest = privacy_outer_digest_frame_v1(
            MOCK_DOMAINS_V1.digest_context,
            b"proof-managed-note-test-proof",
            b"complete-wire",
            0,
            0,
            0,
            &[proof],
        )
        .expect("proof digest");
        assert_ne!(digest, PrivacyOuterDigestV1::default());
        let mut wrong_public = adapter.clone();
        let mut wrong_public_words = wrong_public.public_digest.to_bytes();
        wrong_public_words[0] ^= 1;
        wrong_public.public_digest = PrivacyOuterDigestV1::from_bytes(wrong_public_words);
        assert!(verify_proof_managed_note_stark_v1(&wrong_public, proof).is_err());
    }
    #[test]
    fn exact_wire_and_committed_values_reject_adversarial_mutations() {
        use crate::privacy_engines::privacy_outer_hash::PRIVACY_OUTER_DIGEST_BYTES_V1;

        let (adapter, _base, proof) = proof_fixture_v1();
        assert!(verify_proof_managed_note_stark_v1(adapter, &[]).is_err());
        for length in [1, 4, 7, proof.len() / 4, proof.len() / 2, proof.len() - 1] {
            assert!(verify_proof_managed_note_stark_v1(adapter, &proof[..length]).is_err());
        }
        let mut trailing = proof.clone();
        trailing.push(0);
        assert!(verify_proof_managed_note_stark_v1(adapter, &trailing).is_err());
        let header_bytes = 8;
        let digest_bytes = PRIVACY_OUTER_DIGEST_BYTES_V1;
        // The header is followed by base/aux roots and composition/mask roots.
        // Opaque SHA3 digests have no Goldilocks canonical-field restriction.
        for offset in [0_usize, 4, 6].into_iter().chain(
            (0..2 + 2 * PROOF_MANAGED_NOTE_SECURITY_LANES_V1)
                .map(|root| header_bytes + root * digest_bytes),
        ) {
            let mut changed = proof.clone();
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
        let deep_insertion =
            header_bytes + (2 + PROOF_MANAGED_NOTE_SECURITY_LANES_V1 * 2) * digest_bytes;
        let deep_bytes =
            aggregate::exact_deep_opening_bytes_v1(parameters, &layout).expect("DEEP byte length");
        let deep_end = deep_insertion + deep_bytes;
        let (decoded, deep) =
            aggregate::decode_proof_with_deep_v1(proof, parameters, &layout).expect("DEEP proof");
        assert_eq!(
            aggregate::encode_proof_with_deep_v1(&decoded, &deep, parameters, &layout)
                .expect("canonical DEEP re-encoding"),
            proof.clone()
        );
        assert!(
            aggregate::decode_proof_v1(proof, parameters, &layout).is_err(),
            "the non-DEEP codec must not reinterpret a release proof"
        );
        let mut omitted_deep = proof.clone();
        omitted_deep.drain(deep_insertion..deep_end);
        assert!(verify_proof_managed_note_stark_v1(adapter, &omitted_deep).is_err());
        let mut duplicated_deep = proof.clone();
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
            let mut changed = proof.clone();
            changed[offset + extension_bytes - 1] ^= 1;
            assert!(
                verify_proof_managed_note_stark_v1(adapter, &changed).is_err(),
                "mutated DEEP {label} opening must be rejected"
            );
            for invalid in [
                super::super::transparent_stark::GOLDILOCKS_MODULUS_V1,
                u64::MAX,
            ] {
                for coefficient in 0..4 {
                    let mut noncanonical = proof.clone();
                    let start = offset + coefficient * core::mem::size_of::<u64>();
                    noncanonical[start..start + 8].copy_from_slice(&invalid.to_be_bytes());
                    assert!(
                        matches!(
                            verify_proof_managed_note_stark_v1(adapter, &noncanonical),
                            Err(ProofManagedNoteStarkErrorV1::ProofWire)
                        ),
                        "noncanonical DEEP {label} coefficient {coefficient} must fail decoding"
                    );
                }
            }
        }
        let mut reordered_deep = proof.clone();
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
        let first_terminal =
            deep_end + PROOF_MANAGED_NOTE_SECURITY_LANES_V1 * (fri_rounds + 1) * digest_bytes;
        let mut noncanonical = proof.clone();
        noncanonical[first_terminal..first_terminal + 8].copy_from_slice(&u64::MAX.to_be_bytes());
        assert!(matches!(
            verify_proof_managed_note_stark_v1(adapter, &noncanonical),
            Err(ProofManagedNoteStarkErrorV1::ProofWire)
        ));
        let grinding = first_terminal
            + PROOF_MANAGED_NOTE_SECURITY_LANES_V1
                * (1 << PROOF_MANAGED_NOTE_TERMINAL_LOG2_V1)
                * core::mem::size_of::<[u64; 4]>();
        let mut wrong_nonce = proof.clone();
        wrong_nonce[grinding + 7] ^= 1;
        assert!(verify_proof_managed_note_stark_v1(adapter, &wrong_nonce).is_err());
    }

    #[test]
    fn phase_diagnostics_close_real_profile_entropy_and_constraint_failures() {
        use crate::privacy_engines::proof_phase_diagnostics::test_support::CaptureV1;
        let adapter = MockAdapterV1::default();
        let base = mock_base_columns_v1();
        let capture = CaptureV1::new(false, true);
        let mut invalid = adapter.clone();
        invalid.parameters.query_count -= 1;
        let result = capture.with_default(|| {
            prove_proof_managed_note_stark_v1_with_rng(
                &invalid,
                &base,
                &mut ChaCha12Rng::from_seed([0xD1; 32]),
            )
        });
        assert!(matches!(
            result,
            Err(ProofManagedNoteStarkErrorV1::InvalidProfile)
        ));
        capture.assert_note_prefix(1, "failed", 0);

        let capture = CaptureV1::new(false, true);
        let result = capture.with_default(|| {
            prove_proof_managed_note_stark_v1_with_rng(&adapter, &base, &mut MaxValueRng)
        });
        assert!(matches!(
            result,
            Err(ProofManagedNoteStarkErrorV1::Randomness)
        ));
        capture.assert_note_prefix(2, "failed", 0);

        // Change the entire first column to preserve its copy multiset while violating
        // the mock profile's first-cell constraint. This reaches native validation.
        let mut invalid_base = base;
        invalid_base[0].fill(F::ONE);
        let capture = CaptureV1::new(false, true);
        let result = capture.with_default(|| {
            prove_proof_managed_note_stark_v1_with_rng(
                &adapter,
                &invalid_base,
                &mut ChaCha12Rng::from_seed([0xD1; 32]),
            )
        });
        assert!(matches!(
            result,
            Err(ProofManagedNoteStarkErrorV1::Constraint)
        ));
        capture.assert_note_prefix(5, "failed", 0);
    }

    #[test]
    #[ignore = "two full canonical grinds require the owned release prover slot"]
    fn phase_diagnostics_preserve_seeded_candidate_bytes_and_rng_position() {
        use crate::privacy_engines::proof_phase_diagnostics::test_support::CaptureV1;
        let adapter = MockAdapterV1::default();
        let base = mock_base_columns_v1();
        let mut disabled_rng = ChaCha12Rng::from_seed([0xA5; 32]);
        let mut enabled_rng = ChaCha12Rng::from_seed([0xA5; 32]);
        let disabled = CaptureV1::new(false, false);
        let baseline = disabled
            .with_default(|| {
                prove_proof_managed_note_stark_v1_with_rng(&adapter, &base, &mut disabled_rng)
            })
            .expect("uninstrumented canonical candidate")
            .verify_into_bytes_v1(&adapter)
            .expect("independent baseline verification");
        let enabled = CaptureV1::new(false, true);
        let observed = enabled
            .with_default(|| {
                prove_proof_managed_note_stark_v1_with_rng(&adapter, &base, &mut enabled_rng)
            })
            .expect("instrumented canonical candidate")
            .verify_into_bytes_v1(&adapter)
            .expect("independent observed verification");
        assert_eq!(baseline, observed);
        let mut disabled_tail = [0_u8; 64];
        let mut enabled_tail = [0_u8; 64];
        disabled_rng.fill_bytes(&mut disabled_tail);
        enabled_rng.fill_bytes(&mut enabled_tail);
        assert_eq!(disabled_tail, enabled_tail);
        assert!(disabled.events().is_empty());
        enabled.assert_note_prefix(16, "succeeded", 0);
    }

    #[test]
    fn malformed_trace_and_entropy_never_emit_a_proof() {
        let adapter = MockAdapterV1::default();
        let mut changed = mock_base_columns_v1();
        changed[0][5] = F::ONE;
        let mut rng = ChaCha12Rng::from_seed([3; 32]);
        assert!(prove_proof_managed_note_stark_v1_with_rng(&adapter, &changed, &mut rng,).is_err());
        assert!(matches!(
            prove_proof_managed_note_stark_v1_with_rng(
                &adapter,
                &mock_base_columns_v1(),
                &mut MaxValueRng,
            ),
            Err(ProofManagedNoteStarkErrorV1::Randomness)
        ));
    }
    #[test]
    fn malformed_profiles_are_rejected_before_proving() {
        let adapter = MockAdapterV1::default();
        for degree in [0, 1, 5, u8::MAX] {
            let mut invalid = adapter.protocol_v1();
            invalid.maximum_constraint_degree = degree;
            assert_eq!(
                invalid.validate(),
                Err(ProofManagedNoteStarkErrorV1::InvalidProfile)
            );
        }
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
        for reserved in aggregate::aggregate_stark_reserved_domains_v1() {
            let mut reserved_aggregate_domain = adapter.protocol_v1();
            reserved_aggregate_domain.profile_binding_label = reserved;
            assert_eq!(
                reserved_aggregate_domain.validate(),
                Err(ProofManagedNoteStarkErrorV1::InvalidProfile),
                "outer profile labels must not reuse aggregate-core roles"
            );
            reserved_aggregate_domain = adapter.protocol_v1();
            reserved_aggregate_domain.relation_layout_domain = reserved;
            assert_eq!(
                reserved_aggregate_domain.validate(),
                Err(ProofManagedNoteStarkErrorV1::InvalidProfile),
                "relation layout domains must not reuse aggregate-core roles"
            );
        }
        let mut oversized_profile_domain = adapter.protocol_v1();
        oversized_profile_domain.profile_binding_label =
            Box::leak(vec![0_u8; usize::from(u16::MAX) + 1].into_boxed_slice());
        assert_eq!(
            oversized_profile_domain.validate(),
            Err(ProofManagedNoteStarkErrorV1::InvalidProfile),
            "profile domains must fit the canonical u16-framed transcript"
        );
        let mut degree_four = adapter.clone();
        degree_four.maximum_constraint_degree = PROOF_MANAGED_NOTE_MAX_CONSTRAINT_DEGREE_V1;
        prepare_note_profile_v1(&degree_four)
            .expect("the canonical four composition chunks admit degree-four quotients");
        let mut empty_profile = adapter.protocol_v1();
        empty_profile.profile_descriptor = b"";
        assert_eq!(
            empty_profile.validate(),
            Err(ProofManagedNoteStarkErrorV1::InvalidProfile),
        );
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
        // n = 8192, mask degree = 975, terminal degree = 143, six folds.
        // Quotients span four coefficient chunks; their combined degree is
        // compared with the composition capacity, not one FRI input chunk.
        // Masked blocks start every 9,216 - 138 = 9,078 coefficients.
        let maximum_composition_degree = prepared
            .layout
            .maximum_composition_degree(prepared.protocol.parameters)
            .expect("composition capacity");
        assert_eq!(maximum_trace_degree, 9_167);
        assert_eq!(maximum_quotient_degree, 10_142);
        assert_eq!(maximum_fri_input_degree, 9_215);
        assert_eq!(maximum_composition_degree, 4 * 9_078 - 1);
        assert!(maximum_trace_degree <= maximum_fri_input_degree);
        assert!(maximum_quotient_degree > maximum_fri_input_degree);
        assert!(maximum_quotient_degree <= maximum_composition_degree);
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
        let degree_nine_quotient =
            maximum_quotient_degree_v1(production_trace_size, 9).expect("degree-nine quotient");
        let production_fri_input_capacity =
            maximum_fri_input_degree_v1(&production_layout, production_parameters)
                .expect("production FRI capacity");
        let production_composition_capacity = production_layout
            .maximum_composition_degree(production_parameters)
            .expect("production composition capacity");
        assert_eq!(degree_four_quotient, 53_052);
        assert_eq!(degree_nine_quotient, 139_847);
        assert_eq!(production_fri_input_capacity, 18_431);
        // Masked blocks start every 18,432 - 138 = 18,294 coefficients.
        assert_eq!(production_composition_capacity, 4 * 18_294 - 1);
        assert!(
            maximum_masked_trace_degree_v1(production_trace_size).expect("production trace degree")
                <= production_fri_input_capacity
        );
        assert!(degree_four_quotient <= production_composition_capacity);
        assert!(degree_nine_quotient > production_composition_capacity);
    }

    /// Verifier inputs of the fixture proof at its out-of-domain relation.
    struct DeepPointRelationFixtureV1 {
        prepared: PreparedNoteProfileV1,
        deep: aggregate::AggregateDeepProofV1,
        deep_point: E,
        fixed_at_deep_point: Vec<E>,
        copy_challenges: NoteCopyChallengesV1,
        alphas: Vec<Vec<E>>,
    }
    /// Replay the verifier transcript of the fixture proof up to its DEEP point.
    fn deep_point_relation_fixture_v1() -> DeepPointRelationFixtureV1 {
        let (adapter, _, proof) = proof_fixture_v1();
        let prepared = prepare_note_profile_with_fixed_v1(adapter, false).expect("geometry");
        let (decoded, deep) = aggregate::decode_proof_with_deep_v1(
            proof,
            prepared.protocol.parameters,
            &prepared.layout,
        )
        .expect("exact proof wire");
        let (deep_point, copy_challenges, alphas) =
            fixed_query_audit::replay_deep_challenges_v1(adapter, &decoded);
        let (_, fixed_at_deep_point) = fixed_queries::query_rows_and_deep_point_v1(
            prepare_fixed_columns_v1(adapter, prepared.trace_size, prepared.fixed_width)
                .expect("fixed columns"),
            prepared.trace_log2,
            prepared.layout.common_lde_log2(),
            &[0],
            deep_point,
        )
        .expect("fixed columns at the DEEP point");
        DeepPointRelationFixtureV1 {
            prepared,
            deep,
            deep_point,
            fixed_at_deep_point,
            copy_challenges,
            alphas,
        }
    }
    /// Add one to a canonical Fp4 wire value without leaving the field.
    fn bump_fp4_words_v1(words: &mut [u64; 4]) {
        let value = E::canonical(*words).expect("canonical opening").add(E::ONE);
        *words = value.coefficients().map(F::value);
    }
    #[test]
    fn deep_point_relation_accepts_authenticated_openings_and_rejects_each_changed_value() {
        let (adapter, _, _) = proof_fixture_v1();
        let fixture = deep_point_relation_fixture_v1();
        let check = |deep: &aggregate::AggregateDeepProofV1, fixed: &[E], alphas: &[Vec<E>]| {
            verify_deep_point_relation_v1(
                adapter,
                &fixture.prepared,
                deep,
                fixture.deep_point,
                fixed,
                fixture.copy_challenges,
                &(),
                alphas,
            )
        };
        assert_eq!(
            check(&fixture.deep, &fixture.fixed_at_deep_point, &fixture.alphas),
            Ok(())
        );
        let rejected = Err(ProofManagedNoteStarkErrorV1::Composition);
        // Every class of opened value takes part in at least one residue: the profile
        // residue reads base column zero, the first auxiliary cell is a constrained bit,
        // and the first running-product column appears in a transition residue.
        let transition_cell = COPY_AUX_PRODUCTS_OFFSET + COPY_NUMERATOR_BEFORE;
        let mutations: [fn(&mut aggregate::AggregateDeepProofV1, usize); 4] = [
            |deep, _| bump_fp4_words_v1(&mut deep.trace_groups[0].base_current[0]),
            |deep, _| bump_fp4_words_v1(&mut deep.trace_groups[0].aux_current[0]),
            |deep, cell| bump_fp4_words_v1(&mut deep.trace_groups[0].aux_next[cell]),
            |deep, _| bump_fp4_words_v1(&mut deep.composition_values[0][0]),
        ];
        for (index, mutate) in mutations.into_iter().enumerate() {
            let mut changed = fixture.deep.clone();
            mutate(&mut changed, transition_cell);
            assert_eq!(
                check(&changed, &fixture.fixed_at_deep_point, &fixture.alphas),
                rejected,
                "changed opening class {index} must fail the out-of-domain relation"
            );
        }
        let mut fixed = fixture.fixed_at_deep_point.clone();
        fixed[COPY_FIXED_TRANSITION] = fixed[COPY_FIXED_TRANSITION].add(E::ONE);
        assert_eq!(check(&fixture.deep, &fixed, &fixture.alphas), rejected);
        let mut alphas = fixture.alphas.clone();
        alphas[0][0] = alphas[0][0].add(E::ONE);
        assert_eq!(
            check(&fixture.deep, &fixture.fixed_at_deep_point, &alphas),
            rejected
        );
        for (fixed, alphas) in [
            (&fixture.fixed_at_deep_point[1..], &fixture.alphas[..]),
            (&fixture.fixed_at_deep_point[..], &fixture.alphas[..0]),
        ] {
            assert_eq!(check(&fixture.deep, fixed, alphas), rejected);
        }
    }

    /// What a probe does to the one residue evaluation it faults.
    #[derive(Clone, Copy, Debug)]
    enum ResidueFaultV1 {
        /// Return this error, as a failed allocation, a broken invariant or a
        /// broken profile would.
        Error(ProofManagedNoteStarkErrorV1),
        /// Add one to the first profile residue, as an opened row that does not
        /// satisfy the AIR would.
        Mismatch,
    }
    /// Fixture adapter that observes, and can change, the first residue evaluations.
    struct ResidueProbeV1<'a> {
        inner: &'a MockAdapterV1,
        calls: std::sync::atomic::AtomicUsize,
        /// Evaluations, counted from the first, whose profile residue is changed.
        changed_calls: usize,
        /// Power of base column one added to a changed residue; zero adds one.
        added_power: u128,
        /// The evaluation, counted from zero, that is faulted, and how.
        fault: Option<(usize, ResidueFaultV1)>,
    }
    impl<'a> ResidueProbeV1<'a> {
        fn new(inner: &'a MockAdapterV1, changed_calls: usize, added_power: u128) -> Self {
            Self {
                inner,
                calls: std::sync::atomic::AtomicUsize::new(0),
                changed_calls,
                added_power,
                fault: None,
            }
        }
        fn with_fault(mut self, call: usize, fault: ResidueFaultV1) -> Self {
            self.fault = Some((call, fault));
            self
        }
    }
    impl ProofManagedNoteStarkAdapterV1 for ResidueProbeV1<'_> {
        type ProfileChallenges = ();
        fn protocol_v1(&self) -> ProofManagedNoteStarkProtocolV1 {
            self.inner.protocol_v1()
        }
        fn public_input_digest_v1(
            &self,
        ) -> Result<PrivacyOuterDigestV1, ProofManagedNoteStarkErrorV1> {
            self.inner.public_input_digest_v1()
        }
        fn trace_log2_v1(&self) -> u8 {
            self.inner.trace_log2_v1()
        }
        fn base_width_v1(&self) -> usize {
            self.inner.base_width_v1()
        }
        fn profile_aux_width_v1(&self) -> usize {
            self.inner.profile_aux_width_v1()
        }
        fn profile_fixed_width_v1(&self) -> usize {
            self.inner.profile_fixed_width_v1()
        }
        fn profile_constraint_count_v1(&self) -> usize {
            self.inner.profile_constraint_count_v1()
        }
        fn copy_schedule_v1(&self) -> Result<NoteCopyScheduleV1, ProofManagedNoteStarkErrorV1> {
            self.inner.copy_schedule_v1()
        }
        fn profile_fixed_columns_v1(&self) -> Result<Vec<Vec<F>>, ProofManagedNoteStarkErrorV1> {
            self.inner.profile_fixed_columns_v1()
        }
        fn derive_profile_challenges_v1(
            &self,
            transcript: &mut TransparentTranscriptV1,
            copy_challenges: NoteCopyChallengesV1,
        ) -> Result<Self::ProfileChallenges, ProofManagedNoteStarkErrorV1> {
            self.inner
                .derive_profile_challenges_v1(transcript, copy_challenges)
        }
        fn build_profile_aux_columns_v1(
            &self,
            base_columns: &[Vec<F>],
            copy_aux_columns: &[Vec<F>],
            fixed_columns: &[Vec<F>],
            copy_challenges: NoteCopyChallengesV1,
            profile_challenges: &Self::ProfileChallenges,
        ) -> Result<Vec<Vec<F>>, ProofManagedNoteStarkErrorV1> {
            self.inner.build_profile_aux_columns_v1(
                base_columns,
                copy_aux_columns,
                fixed_columns,
                copy_challenges,
                profile_challenges,
            )
        }
        fn profile_constraint_residues_v1(
            &self,
            base_rows: (&[F], &[F]),
            current_aux: &[F],
            next_aux: &[F],
            fixed: &[F],
            copy_challenges: NoteCopyChallengesV1,
            profile_challenges: &Self::ProfileChallenges,
        ) -> Result<Vec<F>, ProofManagedNoteStarkErrorV1> {
            let call = self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let fault = self
                .fault
                .filter(|(faulted, _)| *faulted == call)
                .map(|(_, fault)| fault);
            if let Some(ResidueFaultV1::Error(error)) = fault {
                return Err(error);
            }
            let mut residues = self.inner.profile_constraint_residues_v1(
                base_rows,
                current_aux,
                next_aux,
                fixed,
                copy_challenges,
                profile_challenges,
            )?;
            if call < self.changed_calls {
                residues[0] = residues[0].add(base_rows.0[1].pow(self.added_power));
            }
            if let Some(ResidueFaultV1::Mismatch) = fault {
                residues[0] = residues[0].add(F::ONE);
            }
            Ok(residues)
        }
    }
    /// Residue evaluations spent on the out-of-domain relation by the mock profile.
    fn mock_deep_point_evaluations_v1() -> usize {
        usize::from(NOTE_COPY_CONSTRAINT_DEGREE_V1) * NOTE_DEEP_POINT_CURVE_DEGREE_V1 + 2
    }
    #[test]
    fn verifier_checks_the_air_at_the_deep_point_before_any_opened_row() {
        let (adapter, _, proof) = proof_fixture_v1();
        let deep_point_evaluations = mock_deep_point_evaluations_v1();
        let honest = ResidueProbeV1::new(adapter, 0, 0);
        verify_proof_managed_note_stark_v1(&honest, proof).expect("canonical proof verifies");
        assert_eq!(
            honest.calls.load(std::sync::atomic::Ordering::SeqCst),
            deep_point_evaluations
                + PROOF_MANAGED_NOTE_QUERY_COUNT_V1 * PROOF_MANAGED_NOTE_SECURITY_LANES_V1,
            "one curve per DEEP point, then one evaluation per opened row and lane"
        );
        // Only the DEEP-point evaluations differ here; every opened row would still
        // satisfy its quotient. The proof is rejected before any row is read.
        let changed = ResidueProbeV1::new(adapter, deep_point_evaluations, 0);
        assert_eq!(
            verify_proof_managed_note_stark_v1(&changed, proof),
            Err(ProofManagedNoteStarkErrorV1::Composition)
        );
        assert_eq!(
            changed.calls.load(std::sync::atomic::Ordering::SeqCst),
            deep_point_evaluations
        );
    }
    #[test]
    fn deep_point_relation_rejects_a_residue_above_the_declared_degree() {
        let (adapter, _, proof) = proof_fixture_v1();
        // A cube of an opened column has total degree three; the mock declares two.
        let overdegree = ResidueProbeV1::new(adapter, mock_deep_point_evaluations_v1(), 3);
        assert_eq!(
            verify_proof_managed_note_stark_v1(&overdegree, proof),
            Err(ProofManagedNoteStarkErrorV1::InvalidProfile)
        );
    }
    /// The opened-row callback keeps a local fault a local fault. Each fault is
    /// injected into the adapter's residues of the first and of the last opened
    /// row, after the DEEP-point relation has passed, so it goes through the
    /// callback's conversion to an aggregate error and back. A failed
    /// allocation, a broken invariant and a broken profile reach the caller as
    /// `Resource`, `Internal` and `InvalidProfile`; the settlement facade maps
    /// them to `ResourceLimit` and `ProverInvariant`, which sidecar admission
    /// does not remember. An opened row that does not satisfy the AIR, and a
    /// row of the wrong shape, stay `Composition`: an invalid proof. The
    /// verifier keeps no state, so the identical proof verifies right after
    /// every fault.
    #[test]
    fn opened_row_faults_keep_their_class_and_the_same_proof_verifies_after_them() {
        use ProofManagedNoteStarkErrorV1::{
            Composition, Internal, InvalidProfile, InvalidTrace, Resource,
        };

        let (adapter, _, proof) = proof_fixture_v1();
        let first_row = mock_deep_point_evaluations_v1();
        let last_row = first_row
            + PROOF_MANAGED_NOTE_QUERY_COUNT_V1 * PROOF_MANAGED_NOTE_SECURITY_LANES_V1
            - 1;
        let cases = [
            (ResidueFaultV1::Error(Resource), Resource),
            (ResidueFaultV1::Error(Internal), Internal),
            (ResidueFaultV1::Error(InvalidProfile), InvalidProfile),
            (ResidueFaultV1::Error(InvalidTrace), Composition),
            (ResidueFaultV1::Mismatch, Composition),
        ];
        for call in [first_row, last_row] {
            for (fault, expected) in cases {
                let faulted = ResidueProbeV1::new(adapter, 0, 0).with_fault(call, fault);
                assert_eq!(
                    verify_proof_managed_note_stark_v1(&faulted, proof),
                    Err(expected),
                    "{fault:?} at residue evaluation {call}"
                );
                assert_eq!(
                    faulted.calls.load(std::sync::atomic::Ordering::SeqCst),
                    call + 1,
                    "verification stops at the faulted opened row"
                );
                verify_proof_managed_note_stark_v1(&ResidueProbeV1::new(adapter, 0, 0), proof)
                    .expect("the identical proof verifies once the fault is gone");
            }
        }
    }
    #[test]
    fn deep_point_curve_interpolates_base_field_residues_at_extension_values() {
        let values = [
            E::canonical([3, 5, 7, 11]).unwrap(),
            E::canonical([13, 17, 19, 23]).unwrap(),
            E::canonical([29, 31, 37, 41]).unwrap(),
            E::canonical([43, 47, 53, 59]).unwrap(),
        ];
        // a*b*c*d + 7*a*b + c + 5 has total degree four.
        let expected = values[0]
            .mul(values[1])
            .mul(values[2])
            .mul(values[3])
            .add(values[0].mul(values[1]).mul_base(F(7)))
            .add(values[2])
            .add(E::from_base(F(5)));
        let degree_four = |row: &[F]| {
            row[0]
                .mul(row[1])
                .mul(row[2])
                .mul(row[3])
                .add(F(7).mul(row[0]).mul(row[1]))
                .add(row[2])
                .add(F(5))
        };
        let node_count = 4 * NOTE_DEEP_POINT_CURVE_DEGREE_V1 + 1;
        let evaluate = |residue: &dyn Fn(&[F]) -> F| {
            (0..=node_count)
                .map(|node| {
                    let row = deep_point_curve_row_v1(&values, F(node as u64)).expect("curve row");
                    E::from_base(residue(&row))
                })
                .collect::<Vec<_>>()
        };
        let weights = deep_point_curve_weights_v1(node_count).expect("curve weights");
        assert_eq!(weights.len(), node_count);
        let samples = evaluate(&degree_four);
        assert_eq!(highest_finite_difference_v1(&samples), E::ZERO);
        assert_eq!(
            samples
                .iter()
                .zip(&weights)
                .fold(E::ZERO, |sum, (sample, weight)| sum
                    .add(sample.mul(*weight))),
            expected
        );
        // One more factor exceeds the degree the nodes can carry, and is detected.
        let degree_five = |row: &[F]| degree_four(row).mul(row[0]);
        assert_ne!(
            highest_finite_difference_v1(&evaluate(&degree_five)),
            E::ZERO
        );
        assert_eq!(highest_finite_difference_v1(&[]), E::ZERO);
    }
}

#[cfg(test)]
#[path = "apz1_simulator.rs"]
pub(in crate::privacy_engines) mod apz1_simulator;

#[cfg(test)]
#[path = "quotient_mask_audit.rs"]
pub(in crate::privacy_engines) mod quotient_mask_audit;
