//! Priced manifest, phase certificates, Prepare barrier and terminal records.
//!
//! Arrays are in canonical route order; the swap term's direction and ordinals
//! determine the economic roles. A phase certificate signs
//! `"iroha:nexus:priced-private-settlement:phase-signature:v1\0" || le64(n) ||
//! canonical(body)`. The prepared-bundle digest `D` covers the manifest, the
//! authority catalog, both deltas and both certified Prepare bodies with their
//! catalog indices; signer bitmaps and aggregate signatures are excluded, so
//! two valid three-of-four subsets certify the same registration.

use super::{
    LedgerPositionV1, PRICED_PRIVATE_SETTLEMENT_VERSION_V1,
    PRICED_SETTLEMENT_MAX_CONTINUATION_TRANSACTION_BYTES_V1, PricedBundleIdV1,
    PricedSettlementIntentV1, PrivateSwapValidationErrorV1, SwapBookRootV1, SwapConfigDigestV1,
    SwapDirectionV1, SwapOrderCommitmentV1, SwapPoolHeadV1, SwapPoolIdV1, SwapProofDigestV1,
    SwapStatementDigestV1, priced_canonical_hash, priced_signature_preimage,
    private_swap_visit_count_v1,
};
use crate::{
    NetworkId,
    nexus::{
        PrivateSettlementAuthorityCatalogV1, PrivateSettlementDeltaV1,
        PrivateSettlementLegCommitmentV1, PrivateSettlementPhaseV1, PrivateSettlementRouteV1,
    },
    privacy::PrivacyCommitmentV1,
};
use iroha_crypto::Hash;
use iroha_model_base::peer::PeerId;
use iroha_schema::IntoSchema;
use norito::codec::{Decode, Encode};

const MANIFEST_DIGEST_DOMAIN_V1: &[u8] = b"iroha:nexus:priced-private-settlement:manifest:v1\0";
const RECEIPT_DIGEST_DOMAIN_V1: &[u8] = b"iroha:nexus:priced-private-settlement:receipt:v1\0";
const PHASE_SIGNATURE_DOMAIN_V1: &[u8] =
    b"iroha:nexus:priced-private-settlement:phase-signature:v1\0";
const PHASE_BODY_DIGEST_DOMAIN_V1: &[u8] = b"iroha:nexus:priced-private-settlement:phase-body:v1\0";
const PREPARED_DIGEST_DOMAIN_V1: &[u8] = b"iroha:nexus:priced-private-settlement:prepared:v1\0";

/// Certified public slot-zero output of one settlement leg.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Decode,
    Encode,
    IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito(deny_unknown_fields)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::nexus::private_swap::SwapSlotV1")]
pub struct SwapSlotV1 {
    /// Slot-zero output commitment of the leg statement.
    pub commitment: PrivacyCommitmentV1,
    /// The exact bytes of the leg statement's audit-plaintext commitment.
    #[norito(json = "crate::json_helpers::fixed_bytes_hex")]
    pub memo: [u8; 32],
}

/// Public statement of the swap proof, as the ledger resolves it.
///
/// The proof system certifies the 48-byte public-input digest of this
/// statement. `expiry_height` is always derived by the ledger from the
/// bundle's ordinary material: the order deadline is protocol-enforced.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Decode,
    Encode,
    IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito(deny_unknown_fields)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::nexus::private_swap::LedgerSwapStatementV1")]
pub struct LedgerSwapStatementV1 {
    /// Swap protocol identifier; [`super::PRIVATE_SWAP_PROTOCOL_V1`].
    pub protocol: u8,
    /// Proof profile identifier; [`super::PRIVATE_SWAP_PROFILE_APX1`].
    #[norito(json = "crate::json_helpers::fixed_bytes_hex")]
    pub profile: [u8; 4],
    /// Genesis-derived network identity.
    pub network_id: NetworkId,
    /// Swap pool.
    pub pool_id: SwapPoolIdV1,
    /// Digest of the pool's authenticated configuration.
    pub config_digest: SwapConfigDigestV1,
    /// Which asset the payer supplies.
    pub direction: SwapDirectionV1,
    /// Head the transition starts from.
    pub old: SwapPoolHeadV1,
    /// Active rank after the swap.
    pub new_active_rank: u32,
    /// Book root after the swap.
    pub new_root: SwapBookRootV1,
    /// Slot zero of the paying leg.
    pub paying: SwapSlotV1,
    /// Slot zero of the delivering leg.
    pub delivering: SwapSlotV1,
    /// Commitment to the payer's private order.
    pub order_cm: SwapOrderCommitmentV1,
    /// The leg proof-binding digest `I` of the intent.
    pub intent_digest: Hash,
    /// Last admissible settlement height; equal to the intent's expiry.
    pub expiry_height: u64,
}

impl LedgerSwapStatementV1 {
    /// The pool head the statement installs.
    ///
    /// Returns `None` when the epoch would overflow.
    #[must_use]
    pub fn successor(&self) -> Option<SwapPoolHeadV1> {
        self.old.successor(self.new_active_rank, self.new_root)
    }

    /// Number of visits the public rank interval declares.
    ///
    /// Returns `None` when the move is against the direction.
    #[must_use]
    pub fn visit_count(&self) -> Option<u32> {
        private_swap_visit_count_v1(self.direction, self.old.active_rank, self.new_active_rank)
    }

    /// Validate the statement against the intent it prices.
    ///
    /// # Errors
    ///
    /// Returns [`PrivateSwapValidationErrorV1::InvalidSwapStatement`] when a
    /// field disagrees with the intent, the rank moves against the direction
    /// or a digest is the reserved zero value.
    pub fn validate_against_intent(
        &self,
        intent: &PricedSettlementIntentV1,
    ) -> Result<(), PrivateSwapValidationErrorV1> {
        let invalid = PrivateSwapValidationErrorV1::InvalidSwapStatement;
        let intent_digest = intent
            .proof_binding_digest()
            .map_err(|_| PrivateSwapValidationErrorV1::CanonicalEncoding)?;
        if self.protocol != super::PRIVATE_SWAP_PROTOCOL_V1
            || self.profile != super::PRIVATE_SWAP_PROFILE_APX1
            || self.network_id != intent.material.network_id
            || self.pool_id != intent.swap.pool_id
            || self.config_digest != intent.swap.config_digest
            || self.direction != intent.swap.direction
            || self.old != intent.swap.predecessor
            || self.order_cm != intent.swap.order_cm
            || self.intent_digest != intent_digest
            || self.expiry_height != intent.material.expiry_height
            || self.new_root.is_zero()
            || self.paying.commitment.is_zero()
            || self.delivering.commitment.is_zero()
            || self.paying.commitment == self.delivering.commitment
            || self.visit_count().is_none()
            || self.successor().is_none()
        {
            return Err(invalid);
        }
        Ok(())
    }
}

/// Public manifest of one priced private settlement.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Decode,
    Encode,
    IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito(deny_unknown_fields)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::nexus::private_swap::PricedPrivateSettlementV1")]
pub struct PricedPrivateSettlementV1 {
    /// Public pre-proof terms.
    pub intent: PricedSettlementIntentV1,
    /// Public leg commitments in canonical route order.
    #[norito(json = "crate::nexus::private_swap::two_items_json")]
    pub legs: [PrivateSettlementLegCommitmentV1; 2],
    /// Digest of each leg's proof statement, in the same order.
    #[norito(json = "crate::nexus::private_swap::two_items_json")]
    pub leg_statement_digests: [Hash; 2],
    /// Resolved public statement of the swap proof.
    pub swap_statement: LedgerSwapStatementV1,
    /// The swap proof's public-input digest `S`.
    pub swap_statement_digest: SwapStatementDigestV1,
    /// Digest `P` of the exact accepted swap proof wire.
    pub swap_proof_digest: SwapProofDigestV1,
    /// Address of the evidence object both committees received.
    pub shared_evidence_digest: Hash,
}

impl PricedPrivateSettlementV1 {
    /// The manifest digest `M`.
    ///
    /// # Errors
    ///
    /// Returns a Norito error when the manifest cannot be encoded.
    pub fn manifest_digest(&self) -> Result<Hash, norito::Error> {
        priced_canonical_hash(MANIFEST_DIGEST_DOMAIN_V1, self)
    }

    /// The two leg routes in canonical order.
    #[must_use]
    pub fn routes(&self) -> [PrivateSettlementRouteV1; 2] {
        [self.legs[0].route, self.legs[1].route]
    }
}

/// Context bound by a participant committee's priced phase certificate.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Decode,
    Encode,
    IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito(deny_unknown_fields)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::nexus::private_swap::PricedPhaseBodyV1")]
pub struct PricedPhaseBodyV1 {
    /// Genesis-derived network identity.
    pub network_id: NetworkId,
    /// Priced bundle identifier `B`.
    pub bundle_id: PricedBundleIdV1,
    /// Manifest digest `M`.
    pub manifest_digest: Hash,
    /// Swap statement digest `S`: both committees certify the same swap.
    pub swap_statement_digest: SwapStatementDigestV1,
    /// Canonical leg ordinal.
    pub leg_ordinal: u8,
    /// Exact participant route.
    pub route: PrivateSettlementRouteV1,
    /// Digest of the leg's fixed-shape state delta.
    pub delta_digest: Hash,
    /// Digest of the route-bound committee authority.
    pub authority_digest: Hash,
    /// Height used to resolve routes, policies and keys.
    pub authority_context_height: u64,
    /// Last admissible settlement height.
    pub expiry_height: u64,
    /// Certified phase.
    pub phase: PrivateSettlementPhaseV1,
    /// `None` for Prepare; `Some(D)` for Commit.
    #[norito(required)]
    pub prepared_bundle_digest: Option<Hash>,
}

impl PricedPhaseBodyV1 {
    /// Purpose-separated bytes signed by one committee validator.
    ///
    /// # Errors
    ///
    /// Returns a Norito error when the body cannot be encoded.
    pub fn signature_preimage(&self) -> Result<Vec<u8>, norito::Error> {
        priced_signature_preimage(PHASE_SIGNATURE_DOMAIN_V1, self)
    }

    /// Digest of the body, reported by the `CommitRecorded` event.
    ///
    /// # Errors
    ///
    /// Returns a Norito error when the body cannot be encoded.
    pub fn digest(&self) -> Result<Hash, norito::Error> {
        priced_canonical_hash(PHASE_BODY_DIGEST_DOMAIN_V1, self)
    }

    fn shape_is_valid(&self) -> bool {
        !super::hash_is_zero(&self.bundle_id.0)
            && !super::hash_is_zero(&self.manifest_digest)
            && !self.swap_statement_digest.is_zero()
            && !super::hash_is_zero(&self.delta_digest)
            && !super::hash_is_zero(&self.authority_digest)
            && match (self.phase, self.prepared_bundle_digest) {
                (PrivateSettlementPhaseV1::Prepare, None) => true,
                (PrivateSettlementPhaseV1::Commit, Some(digest)) => !super::hash_is_zero(&digest),
                _ => false,
            }
    }
}

/// One committee validator's priced phase vote before aggregation.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Decode,
    Encode,
    IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito(deny_unknown_fields)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::nexus::private_swap::PricedPhaseVoteV1")]
pub struct PricedPhaseVoteV1 {
    /// Exact signed phase body.
    pub body: PricedPhaseBodyV1,
    /// The committee validator that signed.
    pub signer: PeerId,
    /// Compressed BLS-normal signature over the body's signature preimage.
    #[norito(json = "crate::json_helpers::base64_vec")]
    pub signature: Vec<u8>,
}

impl PricedPhaseVoteV1 {
    /// Validate the fixed vote shape before roster and signature checks.
    ///
    /// # Errors
    ///
    /// Returns [`PrivateSwapValidationErrorV1::InvalidPhaseVote`].
    pub fn validate_shape(&self) -> Result<(), PrivateSwapValidationErrorV1> {
        if self.signature.len() != crate::nexus::PRIVATE_SETTLEMENT_BLS_BYTES_V1
            || !self.body.shape_is_valid()
        {
            return Err(PrivateSwapValidationErrorV1::InvalidPhaseVote);
        }
        Ok(())
    }
}

/// Priced phase certificate of one leg's committee.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Decode,
    Encode,
    IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito(deny_unknown_fields)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::nexus::private_swap::PricedPhaseCertificateV1")]
pub struct PricedPhaseCertificateV1 {
    /// Exact signed phase body.
    pub body: PricedPhaseBodyV1,
    /// Logical leg slot; the catalog maps it to a roster.
    pub authority_catalog_index: u8,
    /// Four-bit LSB-first signer bitmap with exactly three bits set.
    pub signers_bitmap: u8,
    /// Compressed aggregate BLS-normal signature.
    #[norito(json = "crate::json_helpers::base64_vec")]
    pub aggregate_signature: Vec<u8>,
}

impl PricedPhaseCertificateV1 {
    /// Validate bitmap, aggregate width and body shape.
    ///
    /// The aggregate itself is verified by core against the pinned authority.
    ///
    /// # Errors
    ///
    /// Returns [`PrivateSwapValidationErrorV1::InvalidPhaseCertificate`].
    pub fn validate_shape(&self) -> Result<(), PrivateSwapValidationErrorV1> {
        if self.signers_bitmap & !0x0f != 0
            || self.signers_bitmap.count_ones()
                != u32::from(crate::nexus::PRIVATE_SETTLEMENT_COMMITTEE_QUORUM_V1)
            || self.aggregate_signature.len() != crate::nexus::PRIVATE_SETTLEMENT_BLS_BYTES_V1
            || self.authority_catalog_index != self.body.leg_ordinal
            || !self.body.shape_is_valid()
        {
            return Err(PrivateSwapValidationErrorV1::InvalidPhaseCertificate);
        }
        Ok(())
    }
}

/// One certified Prepare statement inside the prepared-bundle digest.
#[derive(Clone, Debug, PartialEq, Eq, Decode, Encode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::nexus::private_swap::PricedCertifiedPrepareV1")]
struct PricedCertifiedPrepareV1 {
    body: PricedPhaseBodyV1,
    authority_catalog_index: u8,
}

/// Preimage record of the prepared-bundle digest `D`.
#[derive(Clone, Debug, PartialEq, Eq, Decode, Encode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::nexus::private_swap::PricedPreparedMaterialV1")]
struct PricedPreparedMaterialV1 {
    manifest: PricedPrivateSettlementV1,
    authorities: PrivateSettlementAuthorityCatalogV1,
    deltas: [PrivateSettlementDeltaV1; 2],
    prepares: [PricedCertifiedPrepareV1; 2],
}

/// Complete all-Prepare barrier of one priced settlement.
///
/// Registration stores it whole: both certified leg deltas, the certified
/// swap transition and everything needed to derive the lock set. A recorder
/// later supplies one Commit certificate and nothing else.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Decode,
    Encode,
    IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito(deny_unknown_fields)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::nexus::private_swap::PricedPrepareBarrierV1")]
pub struct PricedPrepareBarrierV1 {
    /// Wire version; must be [`PRICED_PRIVATE_SETTLEMENT_VERSION_V1`].
    pub version: u8,
    /// Exact final public manifest.
    pub manifest: PricedPrivateSettlementV1,
    /// Compact committee catalog with one logical slot per leg.
    pub authorities: PrivateSettlementAuthorityCatalogV1,
    /// Both fixed-shape deltas in canonical route order.
    #[norito(json = "crate::nexus::private_swap::two_items_json")]
    pub deltas: [PrivateSettlementDeltaV1; 2],
    /// Both Prepare certificates in canonical route order.
    #[norito(json = "crate::nexus::private_swap::two_items_json")]
    pub prepares: [PricedPhaseCertificateV1; 2],
    /// The prepared-bundle digest `D`.
    pub prepared_bundle_digest: Hash,
}

impl PricedPrepareBarrierV1 {
    /// Recompute the prepared-bundle digest `D`.
    ///
    /// `H("iroha:nexus:priced-private-settlement:prepared:v1\0", { manifest,
    /// authorities, deltas, prepares: [{ body, authority_catalog_index }; 2]
    /// })`. Signer bitmaps and aggregate signatures are excluded.
    ///
    /// # Errors
    ///
    /// Returns a Norito error when the material cannot be encoded.
    pub fn computed_prepared_bundle_digest(&self) -> Result<Hash, norito::Error> {
        let certified = |certificate: &PricedPhaseCertificateV1| PricedCertifiedPrepareV1 {
            body: certificate.body,
            authority_catalog_index: certificate.authority_catalog_index,
        };
        priced_canonical_hash(
            PREPARED_DIGEST_DOMAIN_V1,
            &PricedPreparedMaterialV1 {
                manifest: self.manifest.clone(),
                authorities: self.authorities.clone(),
                deltas: self.deltas.clone(),
                prepares: [certified(&self.prepares[0]), certified(&self.prepares[1])],
            },
        )
    }

    /// Whether two barriers carry the same certified statements.
    ///
    /// Bitmaps and aggregates may differ. The comparison is structural: the
    /// caller verifies every presented signature independently before it
    /// treats two barriers as equivalent.
    #[must_use]
    pub fn quorum_equivalent_to(&self, other: &Self) -> bool {
        self.version == other.version
            && self.manifest == other.manifest
            && self.authorities == other.authorities
            && self.deltas == other.deltas
            && self.prepared_bundle_digest == other.prepared_bundle_digest
            && self
                .prepares
                .iter()
                .zip(&other.prepares)
                .all(|(left, right)| {
                    left.body == right.body
                        && left.authority_catalog_index == right.authority_catalog_index
                })
    }

    /// Exact canonical frame length of the barrier.
    ///
    /// # Errors
    ///
    /// Returns a Norito error when the barrier cannot be encoded.
    pub fn canonical_bytes_len(&self) -> Result<usize, norito::Error> {
        norito::canonical_frame_len(self)
    }
}

/// One accepted Commit certificate and the position that recorded it.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Decode,
    Encode,
    IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito(deny_unknown_fields)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::nexus::private_swap::PricedCommitRecordV1")]
pub struct PricedCommitRecordV1 {
    /// The first accepted certificate encoding for its ordinal.
    pub certificate: PricedPhaseCertificateV1,
    /// Position of the transaction that recorded it.
    pub recorded_at: LedgerPositionV1,
}

/// Prerequisites pinned at registration for the bundle's continuations.
///
/// Recording a Commit certificate and releasing after expiry are bounded
/// continuations any fee-paying account may run. They are checked against
/// this record and the registered barrier, never against the admission
/// policy in force when they execute.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Decode,
    Encode,
    IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito(deny_unknown_fields)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::nexus::private_swap::PricedCompletionCaptureV1")]
pub struct PricedCompletionCaptureV1 {
    /// Capture version; must be [`PRICED_PRIVATE_SETTLEMENT_VERSION_V1`].
    pub version: u8,
    /// Largest canonical signed-transaction frame of a continuation carrier.
    pub max_continuation_transaction_bytes: u64,
}

impl PricedCompletionCaptureV1 {
    /// The capture of the first release.
    #[must_use]
    pub const fn protocol_default() -> Self {
        Self {
            version: PRICED_PRIVATE_SETTLEMENT_VERSION_V1,
            max_continuation_transaction_bytes:
                PRICED_SETTLEMENT_MAX_CONTINUATION_TRANSACTION_BYTES_V1,
        }
    }

    /// Whether the capture is the one the first release pins.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        *self == Self::protocol_default()
    }
}

/// Live registration of one priced bundle.
///
/// A row never holds both Commit slots: the transaction that records the last
/// certificate completes the settlement and replaces the row by its receipt.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Decode,
    Encode,
    IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito(deny_unknown_fields)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::nexus::private_swap::PricedRegistrationV1")]
pub struct PricedRegistrationV1 {
    /// The registered barrier, exactly as its sponsor signed it.
    pub barrier: PricedPrepareBarrierV1,
    /// Position of the registering transaction.
    pub registered_at: LedgerPositionV1,
    /// Recorded Commit certificates by leg ordinal.
    #[norito(json = "crate::nexus::private_swap::two_items_json")]
    pub recorded: [Option<PricedCommitRecordV1>; 2],
    /// Pinned prerequisites of the continuations.
    pub completion_capture: PricedCompletionCaptureV1,
    /// Governance digest of each leg's note pool in force at registration.
    #[norito(json = "crate::nexus::private_swap::two_items_json")]
    pub note_policy_revisions: [Hash; 2],
}

/// Terminal receipt of a completed priced settlement.
///
/// It never contains its own digest or its containing block hash.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Decode,
    Encode,
    IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito(deny_unknown_fields)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::nexus::private_swap::PricedSettlementReceiptV1")]
pub struct PricedSettlementReceiptV1 {
    /// Wire version; must be [`PRICED_PRIVATE_SETTLEMENT_VERSION_V1`].
    pub version: u8,
    /// The registered barrier.
    pub barrier: PricedPrepareBarrierV1,
    /// Position of the registering transaction.
    pub registered_at: LedgerPositionV1,
    /// Both accepted Commit certificates by leg ordinal.
    #[norito(json = "crate::nexus::private_swap::two_items_json")]
    pub commits: [PricedCommitRecordV1; 2],
    /// Position of the transaction that recorded the last certificate.
    pub finalized_at: LedgerPositionV1,
    /// Head the swap pool advanced to.
    pub successor: SwapPoolHeadV1,
    /// Governance digest of each leg's note pool the settlement applied under.
    #[norito(json = "crate::nexus::private_swap::two_items_json")]
    pub note_policy_revisions: [Hash; 2],
}

impl PricedSettlementReceiptV1 {
    /// The receipt digest `R`.
    ///
    /// # Errors
    ///
    /// Returns a Norito error when the receipt cannot be encoded.
    pub fn digest(&self) -> Result<Hash, norito::Error> {
        priced_canonical_hash(RECEIPT_DIGEST_DOMAIN_V1, self)
    }

    /// Exact canonical frame length of the receipt.
    ///
    /// # Errors
    ///
    /// Returns a Norito error when the receipt cannot be encoded.
    pub fn canonical_bytes_len(&self) -> Result<usize, norito::Error> {
        norito::canonical_frame_len(self)
    }
}

/// Terminal record of a registration released after expiry.
///
/// It creates no note, receipt or pool transition. A certificate recorded
/// before expiry is retained.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Decode,
    Encode,
    IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito(deny_unknown_fields)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::nexus::private_swap::PricedSettlementReleaseV1")]
pub struct PricedSettlementReleaseV1 {
    /// Wire version; must be [`PRICED_PRIVATE_SETTLEMENT_VERSION_V1`].
    pub version: u8,
    /// The registered barrier.
    pub barrier: PricedPrepareBarrierV1,
    /// Position of the registering transaction.
    pub registered_at: LedgerPositionV1,
    /// Commit certificates recorded before expiry, by leg ordinal.
    #[norito(json = "crate::nexus::private_swap::two_items_json")]
    pub recorded: [Option<PricedCommitRecordV1>; 2],
    /// Position of the releasing transaction.
    pub released_at: LedgerPositionV1,
    /// Governance digest of each leg's note pool pinned at registration.
    #[norito(json = "crate::nexus::private_swap::two_items_json")]
    pub note_policy_revisions: [Hash; 2],
}

/// Canonical value of `world.priced_settlement_bundles`.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Decode,
    Encode,
    IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito(
    tag = "state",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::nexus::private_swap::PricedBundleStateV1")]
pub enum PricedBundleStateV1 {
    /// Registered, holding its locks, with at most one Commit recorded.
    Registered(PricedRegistrationV1),
    /// Both legs and the swap transition were applied.
    Completed(PricedSettlementReceiptV1),
    /// The locks were released after expiry; nothing was applied.
    Released(PricedSettlementReleaseV1),
}

impl PricedBundleStateV1 {
    /// The registered barrier of any state.
    #[must_use]
    pub const fn barrier(&self) -> &PricedPrepareBarrierV1 {
        match self {
            Self::Registered(registration) => &registration.barrier,
            Self::Completed(receipt) => &receipt.barrier,
            Self::Released(release) => &release.barrier,
        }
    }

    /// Whether the bundle reached a terminal state.
    #[must_use]
    pub const fn is_terminal(&self) -> bool {
        !matches!(self, Self::Registered(_))
    }
}

/// Whether `statement`'s slots are the slot-zero outputs of the role legs.
pub(super) fn slots_match_deltas(
    manifest: &PricedPrivateSettlementV1,
    deltas: &[PrivateSettlementDeltaV1; 2],
) -> bool {
    let slot_zero = |ordinal: u8| {
        deltas
            .get(usize::from(ordinal))
            .and_then(|delta| delta.output_commitments.first())
            .copied()
    };
    let swap = &manifest.intent.swap;
    slot_zero(swap.paying_ordinal) == Some(manifest.swap_statement.paying.commitment)
        && slot_zero(swap.delivering_ordinal) == Some(manifest.swap_statement.delivering.commitment)
}
