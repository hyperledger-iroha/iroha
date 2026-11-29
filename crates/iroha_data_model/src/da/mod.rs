//! Data availability (DA) data model scaffolding.
//!
//! This module hosts forward-looking types for the DA ingest pipeline (Torii blob submission,
//! manifest generation, replication metadata) described in `specs/da/ingest_plan.md`. The actual
//! networking/storage plumbing lives outside the data model; these structures exist purely for
//! Norito encoding, schema documentation, and cross-crate integration.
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
