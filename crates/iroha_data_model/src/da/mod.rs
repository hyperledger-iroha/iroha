//! Data availability (DA) data model scaffolding.
//!
//! This module hosts forward-looking types for the DA ingest pipeline (Torii blob submission,
//! manifest generation, replication metadata) described in `specs/da/ingest_plan.md`. The actual
//! networking/storage plumbing lives outside the data model; these structures exist purely for
//! Norito encoding, schema documentation, and cross-crate integration.
/// Compute how many samples should be taken for the given payload size.
///
/// The window scales with the payload size but is clamped to `[32, 256]`.
#[must_use]
pub fn compute_sample_window(total_size: u64) -> u16 {
    const CHUNK_UNIT: u64 = 64 * 1024 * 1024;
    const MIN_SAMPLES: u64 = 32;
    const MAX_SAMPLES: u64 = 256;
    if total_size == 0 {
        return u16::try_from(MIN_SAMPLES).expect("min samples fits in u16");
    }
    let buckets = total_size.div_ceil(CHUNK_UNIT);
    let clamped = buckets.clamp(MIN_SAMPLES, MAX_SAMPLES);
    u16::try_from(clamped).unwrap_or(u16::MAX)
}
/// Protocol geometry shared by DA manifests, transport and proof verification.
pub use sorafs_manifest::da::{
    MAX_CHUNK_SIZE_BYTES, MAX_DATA_CHUNKS, MAX_PAYLOAD_BYTES, MIN_CHUNK_SIZE_BYTES,
};

/// Commitment structures embedded into blocks and RPC responses.
pub mod commitment;
/// Confidential-compute lane policies.
pub mod confidential_compute;
/// Norito request/receipt payloads for the Torii DA ingest API.
pub mod ingest;
/// Canonical manifest structure emitted after chunking/replication.
pub mod manifest;
mod merkle;
/// Intent records used to populate the `SoraFS` registry from DA ingest artefacts.
pub mod pin_intent;
/// Common DA type aliases and shared structs (blob identifiers, policies, etc.).
pub mod types;
/// Convenience re-export of frequently used DA types.
pub mod prelude {
    pub use super::{
        commitment::{
            DaCommitmentBundle, DaCommitmentKey, DaCommitmentLocation, DaCommitmentProof,
            DaCommitmentRecord, DaCommitmentWithLocation, DaProofPolicy, DaProofPolicyBundle,
            DaProofScheme, MerkleDirection, MerklePathItem, RetentionClass,
        },
        confidential_compute::{ConfidentialComputeMechanism, ConfidentialComputePolicy},
        ingest::{
            DA_INGEST_REQUEST_CONTENT_DOMAIN_V1, DA_INGEST_REQUEST_SIGNING_DOMAIN_V1,
            DA_PIN_SCOPE_SIGNING_DOMAIN_V1, DaIngestAdmissionLaneV1, DaIngestAdmissionPolicyError,
            DaIngestAdmissionPolicyV1, DaIngestAuthorizationV1, DaIngestReceipt, DaIngestRequest,
            DaIngestRequestIntentV1, DaIngestSignatureV1, DaPinScopeAuthorizationV1,
            DaPinScopeProposalV1, DaPinScopeSignatureV1, DaPinScopeV1, DaStripeLayout,
            MAX_DA_INGEST_ADMISSION_LANES_V1, MAX_DA_INGEST_ADMISSION_PRODUCERS_V1,
            MAX_DA_INGEST_ADMISSION_WINDOWS_V1,
        },
        manifest::{ChunkCommitment, ChunkRole, DaManifestV1},
        pin_intent::{DaPinIntent, DaPinIntentBundle, DaPinIntentWithLocation},
        types::{
            BlobClass, BlobCodec, BlobDigest, ChunkDigest, Compression, DaRentError,
            DaRentLedgerProjection, DaRentPolicyV1, DaRentQuote, ErasureProfile, ExtraMetadata,
            FecScheme, GovernanceTag, MetadataCipherEnvelope, MetadataEncryption, MetadataEntry,
            MetadataVisibility, RetentionPolicy, StorageTicketId,
        },
    };
}
