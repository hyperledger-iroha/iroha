//! Durable, payload-free state machine for finalized-ledger provider ingest.
//!
//! The checkpoint deliberately excludes payload bytes, staging paths, source
//! URLs, credentials, and signer material. It retains the immutable ledger
//! binding, source-delivery crash state, and the exact signed completion
//! transaction required for reconciliation.

use std::{
    collections::BTreeSet,
    fmt,
    fs::{self, File},
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, SyncSender, TrySendError},
    },
    thread,
    time::{Duration, Instant},
};

#[cfg(unix)]
use std::os::unix::fs::{
    DirBuilderExt as _, MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _,
};

use iroha_config::parameters::{
    defaults::sorafs::storage::provider_ingest_runtime::outbox as provider_ingest_outbox_defaults,
    is_production_runtime_handle,
};
use iroha_data_model::{
    ChainId,
    account::AccountId,
    isi::sorafs::CompleteReplicationOrder,
    sorafs::pin_registry::{
        ProviderIngestCompletionAuthorityV1, ProviderIngestCompletionSignerPolicyV1,
        ProviderIngestFinalizedAnchorV1,
    },
    transaction::{Executable, SignedTransaction, TransactionPayload},
};
use norito::derive::{NoritoDeserialize, NoritoSerialize};
use thiserror::Error;

use crate::{
    durable_transaction_forwarder::{
        self as durable, DeliveryRecord, DeliveryTransitionError, FinalizedCursorV1,
        RetryBoundOutcome, StoredDeliveryStateV1,
    },
    read_local_checkpoint_bounded, write_local_checkpoint_atomic_bounded,
};

// Internal persisted-layout revision. The product/wire contract remains V1,
// while pre-release checkpoint layouts are intentionally rejected and reseeded.
const PROVIDER_INGEST_OUTBOX_LAYOUT_VERSION_V2: u8 = 2;
const PROVIDER_INGEST_CHECKPOINT_MAGIC_V2: [u8; 16] = *b"SORAFSINGESTV2\0\0";
const PROVIDER_INGEST_JOB_ID_DOMAIN_V1: &[u8] = b"sorafs.provider.ingest.job.v1\0";
const PROVIDER_INGEST_LEASE_TOKEN_DOMAIN_V1: &[u8] = b"sorafs.provider.ingest.source-lease.v1\0";
const PROVIDER_INGEST_SIGNING_TOKEN_DOMAIN_V1: &[u8] =
    b"sorafs.provider.ingest.completion-signing.v1\0";
const PROVIDER_INGEST_OUTBOX_LOCK_SUFFIX_V1: &str = ".lock";
const PROVIDER_INGEST_CHECKPOINT_PROVIDER_QUALIFICATION_VERSION_V1: u8 = 1;
const PROVIDER_INGEST_SEALED_CHECKPOINT_RECORD_VERSION_V1: u8 = 1;
const PROVIDER_INGEST_SEALED_CHECKPOINT_NAMESPACE_V1: [u8; 32] =
    *b"sorafs.provider.ingest.outbox.v1";
const PROVIDER_INGEST_SEALED_CHECKPOINT_REVISION_DOMAIN_V1: &[u8] =
    b"sorafs.provider.ingest.sealed-checkpoint.revision.v1\0";
/// Maximum canonical sealed-record bytes surrounding one provider-ingest checkpoint.
///
/// Runtime transports use this public V1 bound in addition to the configured
/// checkpoint limit so a maximum-sized valid record is never rejected at the
/// deployment-provider boundary.
pub const PROVIDER_INGEST_SEALED_CHECKPOINT_RECORD_MAX_OVERHEAD_BYTES_V1: u64 = 1_024;
const PROVIDER_INGEST_CHECKPOINT_REQUEST_CAPACITY_V1: usize = 1;
const PROVIDER_INGEST_CHECKPOINT_OPERATION_TIMEOUT_MAX_MS_V1: u64 = 24 * 60 * 60 * 1_000;
const MAX_MANIFEST_CID_BYTES_V1: usize = 256;
const MAX_CHUNKER_HANDLE_BYTES_V1: usize = 128;
const MAX_MANIFEST_ID_BYTES_V1: usize = 128;

static PROVIDER_INGEST_PROCESS_LOCKS: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

/// File name used for the provider-ingest outbox checkpoint.
pub const PROVIDER_INGEST_OUTBOX_FILE_V1: &str = "provider_ingest_outbox_v1.to";
/// Protocol ceiling for one payload-free status page.
pub const PROVIDER_INGEST_STATUS_PAGE_MAX_V1: usize = 1_000;

/// Non-secret configured identity of the production sealed checkpoint store.
///
/// Credentials, authentication tokens, private keys, and vendor diagnostics
/// are runtime-only and are never represented by this binding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderIngestCheckpointProviderBindingV1 {
    /// Stable opaque deployment handle.
    pub handle: String,
    /// Exact non-zero adapter and public-policy revision.
    pub revision: u64,
    /// Exact non-zero digest of the provider's public policy.
    pub policy_digest: [u8; 32],
}

impl ProviderIngestCheckpointProviderBindingV1 {
    /// Return the exact qualification required from the injected provider.
    #[must_use]
    pub const fn qualification(&self) -> ProviderIngestCheckpointProviderQualificationV1 {
        ProviderIngestCheckpointProviderQualificationV1::new(self.revision, self.policy_digest)
    }

    /// Validate the complete canonical finalized authorization binding.
    ///
    /// This is exposed for authenticated runtime boundaries that decode the
    /// authorization outside the outbox crate and must reject substituted or
    /// noncanonical job identities before performing I/O.
    pub fn validate(&self) -> Result<(), ProviderIngestOutboxError> {
        validate_provider_ingest_runtime_handle(&self.handle)?;
        self.qualification().validate()
    }
}

/// Payload-free public qualification returned by the sealed checkpoint store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProviderIngestCheckpointProviderQualificationV1 {
    /// Qualification schema version.
    pub version: u8,
    /// Non-zero adapter and public-policy revision.
    pub revision: u64,
    /// Non-zero digest of the exact public provider policy.
    pub policy_digest: [u8; 32],
}

impl ProviderIngestCheckpointProviderQualificationV1 {
    /// Construct a first-release provider qualification.
    #[must_use]
    pub const fn new(revision: u64, policy_digest: [u8; 32]) -> Self {
        Self {
            version: PROVIDER_INGEST_CHECKPOINT_PROVIDER_QUALIFICATION_VERSION_V1,
            revision,
            policy_digest,
        }
    }

    /// Validate the qualification schema and non-zero binding.
    ///
    /// # Errors
    ///
    /// Returns an error for an unsupported schema or zero revision/digest.
    pub fn validate(self) -> Result<(), ProviderIngestOutboxError> {
        if self.version != PROVIDER_INGEST_CHECKPOINT_PROVIDER_QUALIFICATION_VERSION_V1
            || self.revision == 0
            || self.policy_digest == [0; 32]
        {
            return Err(ProviderIngestOutboxError::InvalidCheckpointProviderBinding);
        }
        Ok(())
    }
}

/// Fixed payload-free failure classes returned by an external sealed store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderIngestCheckpointExternalErrorV1 {
    /// The external store is unavailable.
    Unavailable,
    /// The external store rejected the exact request.
    Rejected,
    /// A compare-and-swap may have committed and requires authoritative readback.
    Ambiguous,
}

/// Canonical external authority record for one provider-ingest checkpoint.
#[derive(Debug, Clone, PartialEq, Eq, NoritoSerialize, NoritoDeserialize)]
pub struct ProviderIngestSealedCheckpointRecordV1 {
    /// Fixed provider-ingest checkpoint namespace.
    pub namespace: [u8; 32],
    /// Record schema version.
    pub version: u8,
    /// Monotonic sequence of the authoritative checkpoint.
    pub checkpoint_sequence: u64,
    /// Exact predecessor CAS revision, absent only for sequence one.
    pub predecessor_revision: Option<[u8; 32]>,
    /// Exact predecessor checkpoint digest, absent only for sequence one.
    pub predecessor_checkpoint_digest: Option<[u8; 32]>,
    /// Digest of the exact canonical checkpoint bytes.
    pub checkpoint_digest: [u8; 32],
    /// Exact canonical bounded provider-ingest checkpoint.
    pub checkpoint_bytes: Vec<u8>,
    /// Deterministic content-addressed compare-and-swap revision.
    pub revision: [u8; 32],
}

impl ProviderIngestSealedCheckpointRecordV1 {
    fn new(
        checkpoint_sequence: u64,
        predecessor_revision: Option<[u8; 32]>,
        predecessor_checkpoint_digest: Option<[u8; 32]>,
        checkpoint_bytes: Vec<u8>,
    ) -> Self {
        let checkpoint_digest = *blake3::hash(&checkpoint_bytes).as_bytes();
        let mut record = Self {
            namespace: PROVIDER_INGEST_SEALED_CHECKPOINT_NAMESPACE_V1,
            version: PROVIDER_INGEST_SEALED_CHECKPOINT_RECORD_VERSION_V1,
            checkpoint_sequence,
            predecessor_revision,
            predecessor_checkpoint_digest,
            checkpoint_digest,
            checkpoint_bytes,
            revision: [0; 32],
        };
        record.revision = provider_ingest_sealed_checkpoint_revision(&record);
        record
    }

    /// Validate namespace, schema, lineage, bounds, bytes, and deterministic revision.
    ///
    /// # Errors
    ///
    /// Returns an error for malformed, oversized, substituted, or noncanonical state.
    pub fn validate(&self, checkpoint_max_bytes: u64) -> Result<(), ProviderIngestOutboxError> {
        let valid_lineage = if self.checkpoint_sequence == 1 {
            self.predecessor_revision.is_none() && self.predecessor_checkpoint_digest.is_none()
        } else {
            self.predecessor_revision
                .is_some_and(|revision| revision != [0; 32])
                && self
                    .predecessor_checkpoint_digest
                    .is_some_and(|digest| digest != [0; 32])
        };
        if checkpoint_max_bytes == 0
            || self.namespace != PROVIDER_INGEST_SEALED_CHECKPOINT_NAMESPACE_V1
            || self.version != PROVIDER_INGEST_SEALED_CHECKPOINT_RECORD_VERSION_V1
            || self.checkpoint_sequence == 0
            || !valid_lineage
            || self.checkpoint_bytes.is_empty()
            || u64::try_from(self.checkpoint_bytes.len()).unwrap_or(u64::MAX) > checkpoint_max_bytes
            || self.checkpoint_digest == [0; 32]
            || self.checkpoint_digest != *blake3::hash(&self.checkpoint_bytes).as_bytes()
            || self.revision != provider_ingest_sealed_checkpoint_revision(self)
        {
            return Err(ProviderIngestOutboxError::InvalidSealedCheckpoint);
        }
        Ok(())
    }

    /// Encode the exact bounded canonical Norito record used by the provider and cache.
    ///
    /// # Errors
    ///
    /// Returns an error when validation, encoding, or the byte bound fails.
    pub fn to_canonical_bytes(
        &self,
        checkpoint_max_bytes: u64,
    ) -> Result<Vec<u8>, ProviderIngestOutboxError> {
        self.validate(checkpoint_max_bytes)?;
        let max_record_bytes =
            provider_ingest_sealed_checkpoint_record_max_bytes(checkpoint_max_bytes)?;
        let bytes = norito::to_bytes(self)
            .map_err(|error| ProviderIngestOutboxError::CanonicalEncoding(error.to_string()))?;
        if bytes.is_empty() || u64::try_from(bytes.len()).unwrap_or(u64::MAX) > max_record_bytes {
            return Err(ProviderIngestOutboxError::InvalidSealedCheckpoint);
        }
        Ok(bytes)
    }

    /// Decode one exact bounded canonical record from sealed storage or local cache.
    ///
    /// # Errors
    ///
    /// Returns an error before installation for oversized, malformed,
    /// noncanonical, or substituted bytes.
    pub fn from_canonical_bytes(
        bytes: &[u8],
        checkpoint_max_bytes: u64,
    ) -> Result<Self, ProviderIngestOutboxError> {
        let max_record_bytes =
            provider_ingest_sealed_checkpoint_record_max_bytes(checkpoint_max_bytes)?;
        if bytes.is_empty() || u64::try_from(bytes.len()).unwrap_or(u64::MAX) > max_record_bytes {
            return Err(ProviderIngestOutboxError::InvalidSealedCheckpoint);
        }
        let element_limit = bytes
            .len()
            .checked_mul(4)
            .ok_or(ProviderIngestOutboxError::CheckpointTooLarge)?
            .max(1);
        let record: Self =
            crate::decode_local_checkpoint_canonical(bytes, max_record_bytes, element_limit)
                .map_err(|_| ProviderIngestOutboxError::InvalidSealedCheckpoint)?;
        record.validate(checkpoint_max_bytes)?;
        Ok(record)
    }
}

/// Runtime-only sealed, monotonic provider-ingest checkpoint authority.
///
/// Implementations must preserve exact canonical records across restarts and
/// enforce a linearizable compare-and-swap over `revision`. Credentials and
/// private provider state must never be exposed through this trait.
pub trait ProviderIngestCheckpointRuntimeV1: Send + Sync + fmt::Debug {
    /// Return the stable opaque production handle.
    fn handle(&self) -> &str;

    /// Return the current payload-free provider qualification.
    ///
    /// # Errors
    ///
    /// Returns a fixed payload-free provider failure.
    fn qualification(
        &self,
    ) -> Result<
        ProviderIngestCheckpointProviderQualificationV1,
        ProviderIngestCheckpointExternalErrorV1,
    >;

    /// Load the exact latest authoritative record.
    ///
    /// # Errors
    ///
    /// Returns a fixed payload-free provider failure.
    fn load_latest(
        &self,
    ) -> Result<
        Option<ProviderIngestSealedCheckpointRecordV1>,
        ProviderIngestCheckpointExternalErrorV1,
    >;

    /// Replace the exact latest record if its deterministic revision is unchanged.
    ///
    /// A write whose commit outcome is unknown must return
    /// [`ProviderIngestCheckpointExternalErrorV1::Ambiguous`].
    ///
    /// # Errors
    ///
    /// Returns a fixed payload-free provider failure.
    fn compare_and_swap_latest(
        &self,
        expected_revision: Option<[u8; 32]>,
        next: &ProviderIngestSealedCheckpointRecordV1,
    ) -> Result<(), ProviderIngestCheckpointExternalErrorV1>;
}

/// Finalized block identity used by provider-ingest reconciliation.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, NoritoSerialize, NoritoDeserialize,
)]
pub struct ProviderIngestFinalizedCursorV1 {
    /// Finalized block height.
    pub height: u64,
    /// Finalized block hash at `height`.
    pub block_hash: [u8; 32],
}

impl ProviderIngestFinalizedCursorV1 {
    fn validate(self) -> Result<(), ProviderIngestOutboxError> {
        if self.height == 0 || self.block_hash == [0; 32] {
            return Err(ProviderIngestOutboxError::InvalidFinalizedCursor);
        }
        Ok(())
    }
}

/// Dedicated bounded policy for the provider-ingest outbox.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProviderIngestOutboxPolicyV1 {
    /// Maximum non-terminal jobs. Active work is never pruned.
    pub max_active_entries: usize,
    /// Maximum retained terminal tombstones.
    pub max_terminal_entries: usize,
    /// Maximum failures or completion delivery attempts.
    pub max_attempts: u32,
    /// Maximum canonical checkpoint bytes.
    pub checkpoint_max_bytes: u64,
    /// Deadline for one external sealed-checkpoint operation, in milliseconds.
    pub checkpoint_operation_timeout_ms: u64,
    /// Source-claim lease duration in milliseconds.
    pub source_lease_ttl_ms: u64,
    /// Initial retry delay in milliseconds.
    pub retry_base_delay_ms: u64,
    /// Maximum retry delay in milliseconds.
    pub retry_max_delay_ms: u64,
    /// Maximum finalized-block age of a terminal tombstone.
    pub terminal_retention_blocks: u64,
    /// Maximum canonical bytes for one retained signed completion transaction.
    pub max_signed_transaction_bytes: u64,
    /// Maximum rows returned by one status page.
    pub max_status_page_size: usize,
}

impl Default for ProviderIngestOutboxPolicyV1 {
    fn default() -> Self {
        Self {
            max_active_entries: provider_ingest_outbox_defaults::MAX_ACTIVE_ENTRIES,
            max_terminal_entries: provider_ingest_outbox_defaults::MAX_TERMINAL_ENTRIES,
            max_attempts: provider_ingest_outbox_defaults::MAX_ATTEMPTS,
            checkpoint_max_bytes: provider_ingest_outbox_defaults::CHECKPOINT_MAX_BYTES.0,
            checkpoint_operation_timeout_ms:
                provider_ingest_outbox_defaults::CHECKPOINT_OPERATION_TIMEOUT_MS,
            source_lease_ttl_ms: provider_ingest_outbox_defaults::SOURCE_LEASE_TTL_MS,
            retry_base_delay_ms: provider_ingest_outbox_defaults::RETRY_BASE_DELAY_MS,
            retry_max_delay_ms: provider_ingest_outbox_defaults::RETRY_MAX_DELAY_MS,
            terminal_retention_blocks: provider_ingest_outbox_defaults::TERMINAL_RETENTION_BLOCKS,
            max_signed_transaction_bytes:
                provider_ingest_outbox_defaults::MAX_SIGNED_TRANSACTION_BYTES.0,
            max_status_page_size: provider_ingest_outbox_defaults::MAX_STATUS_PAGE_SIZE,
        }
    }
}

impl ProviderIngestOutboxPolicyV1 {
    /// Validate all first-release resource and timing bounds.
    pub fn validate(self) -> Result<(), ProviderIngestOutboxError> {
        let max_checkpoint_usize = usize::try_from(self.checkpoint_max_bytes)
            .map_err(|_| ProviderIngestOutboxError::InvalidPolicy)?;
        let entry_capacity = self
            .max_active_entries
            .checked_add(self.max_terminal_entries)
            .ok_or(ProviderIngestOutboxError::InvalidPolicy)?;
        let worst_case_checkpoint_bytes =
            provider_ingest_outbox_defaults::worst_case_checkpoint_bytes_v1(
                self.max_active_entries,
                self.max_terminal_entries,
                self.max_signed_transaction_bytes,
            )
            .ok_or(ProviderIngestOutboxError::InvalidPolicy)?;
        if self.max_active_entries == 0
            || self.max_terminal_entries == 0
            || self.max_attempts == 0
            || self.checkpoint_max_bytes == 0
            || self.checkpoint_max_bytes
                > provider_ingest_outbox_defaults::CHECKPOINT_MAX_BYTES_LIMIT
            || self.checkpoint_operation_timeout_ms == 0
            || self.checkpoint_operation_timeout_ms
                > PROVIDER_INGEST_CHECKPOINT_OPERATION_TIMEOUT_MAX_MS_V1
            || self.source_lease_ttl_ms == 0
            || self.source_lease_ttl_ms.checked_mul(2).is_none()
            || self.retry_base_delay_ms == 0
            || self.retry_max_delay_ms < self.retry_base_delay_ms
            || self.terminal_retention_blocks == 0
            || self.max_signed_transaction_bytes
                < provider_ingest_outbox_defaults::MAX_SIGNED_TRANSACTION_BYTES_MIN
            || self.max_signed_transaction_bytes
                > provider_ingest_outbox_defaults::MAX_SIGNED_TRANSACTION_BYTES_LIMIT
            || self.max_signed_transaction_bytes > self.checkpoint_max_bytes
            || self.max_status_page_size == 0
            || self.max_status_page_size > PROVIDER_INGEST_STATUS_PAGE_MAX_V1
            || entry_capacity > max_checkpoint_usize
            || worst_case_checkpoint_bytes > self.checkpoint_max_bytes
        {
            return Err(ProviderIngestOutboxError::InvalidPolicy);
        }
        Ok(())
    }
}

/// Payload-free retry classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, NoritoSerialize, NoritoDeserialize)]
pub enum ProviderIngestFailureClassV1 {
    /// No admitted source was reachable.
    SourceUnavailable,
    /// A source returned malformed or cryptographically mismatched material.
    SourceRejected,
    /// A source worker lost its durable lease before committing a result.
    LeaseExpired,
    /// Local storage returned a retryable failure.
    StorageRejected,
    /// The runtime signer was temporarily unavailable.
    SignerUnavailable,
    /// Fee quoting or exact completion-payload construction failed.
    PayloadPreparationFailed,
    /// The queue definitely rejected the transaction before admission.
    SubmissionUnavailable,
    /// The exact transaction was terminally rejected and must be re-signed.
    TransactionRejected,
    /// Finalized provider ownership changed after completion preparation.
    ProviderOwnerChanged,
    /// A later finalized view proved the exact transaction absent.
    FinalizedAbsent,
    /// Immutable finalized ledger or manifest material conflicted.
    BindingMismatch,
    /// Governed completion-signer policy changed or was revoked.
    SignerPolicyChanged,
}

impl ProviderIngestFailureClassV1 {
    const fn is_source_retryable(self) -> bool {
        matches!(
            self,
            Self::SourceUnavailable
                | Self::SourceRejected
                | Self::LeaseExpired
                | Self::StorageRejected
        )
    }

    const fn is_retry_exhaustible(self) -> bool {
        !matches!(self, Self::BindingMismatch)
    }
}

/// Payload-free terminal dead-letter reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq, NoritoSerialize, NoritoDeserialize)]
pub enum ProviderIngestDeadLetterReasonV1 {
    /// Immutable finalized binding validation failed.
    BindingMismatch,
    /// Local storage permanently rejected the exact payload.
    StorageRejected,
    /// The governed retry bound was consumed.
    RetryExhausted,
}

/// Finalized-chain reason for cancelling active work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, NoritoSerialize, NoritoDeserialize)]
pub enum ProviderIngestCancellationReasonV1 {
    /// The replication order expired.
    OrderExpired,
    /// The order reached its target before this provider completed.
    OrderCompletedByOther,
    /// The manifest was retired.
    ManifestRetired,
}

/// Opaque runtime identity owning one source lease.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, NoritoSerialize, NoritoDeserialize,
)]
pub struct ProviderIngestClaimOwnerV1([u8; 32]);

impl ProviderIngestClaimOwnerV1 {
    /// Construct a runtime owner from non-zero runtime entropy.
    pub fn new(bytes: [u8; 32]) -> Result<Self, ProviderIngestOutboxError> {
        if bytes == [0; 32] {
            return Err(ProviderIngestOutboxError::InvalidClaimOwner);
        }
        Ok(Self(bytes))
    }
}

/// Immutable authorization derived from exact finalized ledger state.
#[derive(Debug, Clone, PartialEq, Eq, NoritoSerialize, NoritoDeserialize)]
pub struct FinalizedProviderIngestAuthorizationV1 {
    job_id: [u8; 32],
    admission_finalized_cursor: ProviderIngestFinalizedCursorV1,
    provider_id: [u8; 32],
    order_id: [u8; 32],
    manifest_digest: [u8; 32],
    manifest_cid: Vec<u8>,
    chunker_handle: String,
    chunk_digest_sha3_256: [u8; 32],
    por_root: [u8; 32],
    content_length: u64,
}

impl FinalizedProviderIngestAuthorizationV1 {
    #[allow(clippy::too_many_arguments)]
    /// Construct and validate the immutable authorization captured from one
    /// exact finalized ledger view.
    ///
    /// Callers remain responsible for obtaining these values from an
    /// authoritative finalized query; the value itself contains no capability,
    /// credential, or mutable authority.
    ///
    /// # Errors
    ///
    /// Returns an error when any finalized field is zero, malformed, out of
    /// bounds, or inconsistent with the deterministically derived job ID.
    pub fn from_finalized_state(
        finalized_height: u64,
        finalized_block_hash: [u8; 32],
        provider_id: [u8; 32],
        order_id: [u8; 32],
        manifest_digest: [u8; 32],
        manifest_cid: Vec<u8>,
        chunker_handle: String,
        chunk_digest_sha3_256: [u8; 32],
        por_root: [u8; 32],
        content_length: u64,
    ) -> Result<Self, ProviderIngestOutboxError> {
        let mut authorization = Self {
            job_id: [0; 32],
            admission_finalized_cursor: ProviderIngestFinalizedCursorV1 {
                height: finalized_height,
                block_hash: finalized_block_hash,
            },
            provider_id,
            order_id,
            manifest_digest,
            manifest_cid,
            chunker_handle,
            chunk_digest_sha3_256,
            por_root,
            content_length,
        };
        authorization.job_id = authorization.derived_job_id();
        authorization.validate()?;
        Ok(authorization)
    }

    /// Stable job identity derived from provider, order, and manifest binding.
    ///
    /// The admission cursor is intentionally excluded so an unchanged pending
    /// assignment remains replayable after the finalized head advances.
    #[must_use]
    pub const fn job_id(&self) -> [u8; 32] {
        self.job_id
    }

    /// Original finalized cursor that admitted this job.
    #[must_use]
    pub const fn admission_finalized_cursor(&self) -> ProviderIngestFinalizedCursorV1 {
        self.admission_finalized_cursor
    }

    /// Original finalized admission height.
    #[must_use]
    pub const fn finalized_height(&self) -> u64 {
        self.admission_finalized_cursor.height
    }

    /// Original finalized admission block hash.
    #[must_use]
    pub const fn finalized_block_hash(&self) -> [u8; 32] {
        self.admission_finalized_cursor.block_hash
    }

    /// Configured provider identity.
    #[must_use]
    pub const fn provider_id(&self) -> [u8; 32] {
        self.provider_id
    }

    /// Replication order identity.
    #[must_use]
    pub const fn order_id(&self) -> [u8; 32] {
        self.order_id
    }

    /// Canonical manifest digest.
    #[must_use]
    pub const fn manifest_digest(&self) -> [u8; 32] {
        self.manifest_digest
    }

    /// Canonical manifest CID.
    #[must_use]
    pub fn manifest_cid(&self) -> &[u8] {
        &self.manifest_cid
    }

    /// Canonical chunker profile handle.
    #[must_use]
    pub fn chunker_handle(&self) -> &str {
        &self.chunker_handle
    }

    /// Finalized chunk-plan commitment.
    #[must_use]
    pub const fn chunk_digest_sha3_256(&self) -> [u8; 32] {
        self.chunk_digest_sha3_256
    }

    /// Finalized PoR root.
    #[must_use]
    pub const fn por_root(&self) -> [u8; 32] {
        self.por_root
    }

    /// Finalized payload length.
    #[must_use]
    pub const fn content_length(&self) -> u64 {
        self.content_length
    }

    fn derived_job_id(&self) -> [u8; 32] {
        let mut hasher = blake3::Hasher::new();
        hasher.update(PROVIDER_INGEST_JOB_ID_DOMAIN_V1);
        hasher.update(&self.provider_id);
        hasher.update(&self.order_id);
        hasher.update(&self.manifest_digest);
        hash_length_prefixed(&mut hasher, &self.manifest_cid);
        hash_length_prefixed(&mut hasher, self.chunker_handle.as_bytes());
        hasher.update(&self.chunk_digest_sha3_256);
        hasher.update(&self.por_root);
        hasher.update(&self.content_length.to_le_bytes());
        *hasher.finalize().as_bytes()
    }

    fn same_binding(&self, other: &Self) -> bool {
        self.provider_id == other.provider_id
            && self.order_id == other.order_id
            && self.manifest_digest == other.manifest_digest
            && self.manifest_cid == other.manifest_cid
            && self.chunker_handle == other.chunker_handle
            && self.chunk_digest_sha3_256 == other.chunk_digest_sha3_256
            && self.por_root == other.por_root
            && self.content_length == other.content_length
    }

    /// Validate the complete canonical finalized authorization binding.
    ///
    /// This is exposed for authenticated runtime boundaries that decode the
    /// authorization outside the outbox crate and must reject substituted or
    /// noncanonical job identities before performing I/O.
    ///
    /// # Errors
    ///
    /// Returns an error when any field or the derived job identity is invalid.
    pub fn validate(&self) -> Result<(), ProviderIngestOutboxError> {
        self.admission_finalized_cursor.validate()?;
        if self.provider_id == [0; 32]
            || self.order_id == [0; 32]
            || self.manifest_digest == [0; 32]
            || self.manifest_cid.is_empty()
            || self.manifest_cid.len() > MAX_MANIFEST_CID_BYTES_V1
            || self.chunker_handle.is_empty()
            || self.chunker_handle.len() > MAX_CHUNKER_HANDLE_BYTES_V1
            || self.chunker_handle.trim() != self.chunker_handle
            || self.chunker_handle.chars().any(char::is_control)
            || self.chunk_digest_sha3_256 == [0; 32]
            || self.por_root == [0; 32]
            || self.content_length == 0
            || self.job_id != self.derived_job_id()
        {
            return Err(ProviderIngestOutboxError::InvalidAuthorization);
        }
        Ok(())
    }
}

fn hash_length_prefixed(hasher: &mut blake3::Hasher, bytes: &[u8]) {
    hasher.update(&u64::try_from(bytes.len()).unwrap_or(u64::MAX).to_le_bytes());
    hasher.update(bytes);
}

/// Opaque, leased source claim returned to one worker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderIngestSourceClaimV1 {
    job_id: [u8; 32],
    owner: ProviderIngestClaimOwnerV1,
    generation: u64,
    lease_token: [u8; 32],
    lease_expires_at_ms: u64,
    authorization: FinalizedProviderIngestAuthorizationV1,
}

impl ProviderIngestSourceClaimV1 {
    /// Stable job identity.
    #[must_use]
    pub const fn job_id(&self) -> [u8; 32] {
        self.job_id
    }

    /// Lease expiry in runtime milliseconds.
    #[must_use]
    pub const fn lease_expires_at_ms(&self) -> u64 {
        self.lease_expires_at_ms
    }

    /// Immutable payload-free ledger authorization.
    #[must_use]
    pub fn authorization(&self) -> &FinalizedProviderIngestAuthorizationV1 {
        &self.authorization
    }
}

/// Public completion-delivery state without retained transaction bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderIngestCompletionStateV1 {
    /// Local storage is complete and no signer owns the completion operation.
    Ready {
        /// Failed signing/submission attempts consumed.
        attempts: u32,
        /// Earliest runtime time for the next signing claim.
        next_attempt_at_ms: u64,
        /// Last payload-free failure class, when retry-delayed.
        last_failure_class: Option<ProviderIngestFailureClassV1>,
    },
    /// An isolated signer owns the semantic completion operation.
    Signing {
        /// Attempts consumed before this signer claim.
        attempts: u32,
        /// Finalized baseline preceding the signer call.
        baseline_finalized_cursor: ProviderIngestFinalizedCursorV1,
        /// Provider-specific completion epoch being signed.
        completion_epoch: u64,
    },
    /// Exact signed bytes are durable for first exposure or safe same-byte
    /// resubmission after finalized absence.
    Signed {
        /// Attempts consumed.
        attempts: u32,
        /// Finalized baseline preceding submission.
        baseline_finalized_cursor: ProviderIngestFinalizedCursorV1,
        /// Provider-specific completion epoch.
        completion_epoch: u64,
        /// Exact signed transaction hash.
        transaction_hash: [u8; 32],
        /// Whether these exact bytes crossed the durable exposure boundary.
        ever_exposed: bool,
        /// Earliest runtime time for a proven-safe resubmission.
        next_attempt_at_ms: u64,
    },
    /// Submission may have occurred and requires finalized reconciliation.
    Ambiguous {
        /// Attempts consumed.
        attempts: u32,
        /// Finalized baseline preceding submission.
        baseline_finalized_cursor: ProviderIngestFinalizedCursorV1,
        /// Provider-specific completion epoch.
        completion_epoch: u64,
        /// Exact signed transaction hash.
        transaction_hash: [u8; 32],
    },
    /// The exact transaction is known pending or applied but not finalized.
    Submitted {
        /// Attempts consumed.
        attempts: u32,
        /// Finalized baseline preceding submission.
        baseline_finalized_cursor: ProviderIngestFinalizedCursorV1,
        /// Provider-specific completion epoch.
        completion_epoch: u64,
        /// Exact signed transaction hash.
        transaction_hash: [u8; 32],
    },
}

/// Payload-free runtime status for one provider-ingest job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderIngestDeliveryStateV1 {
    /// Awaiting an admitted payload source.
    PendingSource {
        /// Source failures consumed.
        attempts: u32,
    },
    /// One worker owns a bounded source lease.
    SourceClaimed {
        /// Source failures consumed.
        attempts: u32,
        /// Monotonic claim generation.
        generation: u64,
        /// Lease expiry in runtime milliseconds.
        lease_expires_at_ms: u64,
    },
    /// Source/storage work is durably delayed.
    RetryScheduled {
        /// Source failures consumed.
        attempts: u32,
        /// Earliest runtime retry time.
        next_attempt_at_ms: u64,
        /// Fixed payload-free failure class.
        failure_class: ProviderIngestFailureClassV1,
    },
    /// Exact manifest bytes are present in local storage.
    LocalStored {
        /// Canonical local manifest identifier.
        manifest_id: String,
        /// Provider-specific completion transaction delivery.
        completion: ProviderIngestCompletionStateV1,
    },
    /// This provider's completion is committed in finalized chain state.
    FinalizedCompleted {
        /// Canonical local manifest identifier, when this replica stored it.
        manifest_id: Option<String>,
        /// Provider-specific completion epoch.
        completion_epoch: u64,
        /// Ledger account that committed the provider completion.
        completed_by: AccountId,
        /// Committed transaction hash, when exposed by the finalized reader.
        committed_transaction_hash: Option<[u8; 32]>,
        /// Finalized cursor proving completion.
        finalized_cursor: ProviderIngestFinalizedCursorV1,
    },
    /// Finalized chain state made the job inapplicable.
    Cancelled {
        /// Authoritative cancellation class.
        reason: ProviderIngestCancellationReasonV1,
        /// Finalized cursor proving cancellation.
        observed_finalized_cursor: ProviderIngestFinalizedCursorV1,
    },
    /// Work stopped after a permanent failure or bounded retry exhaustion.
    DeadLetter {
        /// Attempts consumed.
        attempts: u32,
        /// Terminal reason.
        reason: ProviderIngestDeadLetterReasonV1,
        /// Last fixed payload-free failure class.
        last_failure_class: ProviderIngestFailureClassV1,
        /// Finalized cursor observed at terminal transition.
        observed_finalized_cursor: ProviderIngestFinalizedCursorV1,
    },
}

/// Payload-free status row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderIngestStatusV1 {
    /// Stable provider-ingest job identity.
    pub job_id: [u8; 32],
    /// Original finalized admission cursor.
    pub admission_finalized_cursor: ProviderIngestFinalizedCursorV1,
    /// Provider identity.
    pub provider_id: [u8; 32],
    /// Replication order identity.
    pub order_id: [u8; 32],
    /// Canonical manifest digest.
    pub manifest_digest: [u8; 32],
    /// Current durable state without payload or signed transaction bytes.
    pub state: ProviderIngestDeliveryStateV1,
}

/// Bounded deterministic status page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderIngestStatusPageV1 {
    /// Rows in stable job-id order.
    pub rows: Vec<ProviderIngestStatusV1>,
    /// Pass this value as `after_job_id` to read the next page.
    pub next_after_job_id: Option<[u8; 32]>,
}

/// Constant-time payload-free aggregate counts for daemon readiness.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProviderIngestOutboxCountsV1 {
    /// Non-terminal durable jobs.
    pub active: usize,
    /// Retained terminal tombstones, including dead letters.
    pub terminal: usize,
    /// Retained terminal dead letters.
    pub dead_letters: usize,
}

/// Result of idempotently admitting one finalized provider-ingest job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderIngestEnqueueResultV1 {
    /// A new active job was durably inserted.
    Inserted {
        /// Stable job identity.
        job_id: [u8; 32],
    },
    /// The same immutable binding is already active.
    ExistingActive {
        /// Stable job identity.
        job_id: [u8; 32],
    },
    /// The same immutable binding is retained as terminal.
    ExistingTerminal {
        /// Stable job identity.
        job_id: [u8; 32],
    },
}

impl ProviderIngestEnqueueResultV1 {
    /// Return the stable job identity.
    #[must_use]
    pub const fn job_id(self) -> [u8; 32] {
        match self {
            Self::Inserted { job_id }
            | Self::ExistingActive { job_id }
            | Self::ExistingTerminal { job_id } => job_id,
        }
    }
}

/// Outcome of a bounded retry transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderIngestRetryOutcomeV1 {
    /// The job remains active after a durable delay.
    RetryScheduled {
        /// Failures consumed.
        attempts: u32,
        /// Earliest runtime retry time.
        next_attempt_at_ms: u64,
    },
    /// The job moved to terminal retry exhaustion.
    DeadLettered,
}

fn validate_completion_signer_policy(
    policy: ProviderIngestCompletionSignerPolicyV1,
) -> Result<(), ProviderIngestOutboxError> {
    if !policy.is_valid() {
        return Err(ProviderIngestOutboxError::InvalidSignerPolicy);
    }
    Ok(())
}

/// Current finalized observation used to reconcile a prepared signer policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, NoritoSerialize, NoritoDeserialize)]
pub(crate) enum ProviderIngestSignerPolicyObservationV1 {
    /// Only provider ownership was checked; signer policy was not queried.
    NotChecked,
    /// The finalized policy resolver proves no eligible signer policy exists.
    Missing,
    /// Exact active finalized signer policy.
    Active(ProviderIngestCompletionSignerPolicyV1),
}

/// Exact evidence and timing inputs required to expire one exposed completion.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ProviderIngestExposedCompletionExpiryV1<'a> {
    /// Durable provider-ingest job identity.
    pub(crate) job_id: [u8; 32],
    /// Hash of the exact signed transaction retained by the outbox.
    pub(crate) expected_transaction_hash: [u8; 32],
    /// Current finalized owner of the configured provider identity.
    pub(crate) current_provider_owner: Option<&'a AccountId>,
    /// Current finalized signer-policy observation for that owner.
    pub(crate) current_signer_policy: ProviderIngestSignerPolicyObservationV1,
    /// Runtime clock used only to schedule a bounded retry.
    pub(crate) runtime_now_ms: u64,
    /// Finalized block time proving the retained transaction has expired.
    pub(crate) finalized_block_time_ms: u64,
    /// Finalized cursor at which absence and authority were observed.
    pub(crate) observed_finalized_cursor: ProviderIngestFinalizedCursorV1,
}

#[derive(Debug, Clone, PartialEq, Eq, NoritoSerialize, NoritoDeserialize)]
struct StoredFinalizedCompletionAuthorityObservationV1 {
    cursor: ProviderIngestFinalizedCursorV1,
    provider_owner: Option<AccountId>,
    signer_policy: ProviderIngestSignerPolicyObservationV1,
}

/// Exact finalized and fee-quoted payload handed to an isolated signer.
#[derive(Clone, PartialEq, Eq, NoritoSerialize, NoritoDeserialize)]
pub struct ProviderIngestCompletionSigningContextV1 {
    /// Finalized baseline preceding payload construction and signing.
    pub baseline_finalized_cursor: ProviderIngestFinalizedCursorV1,
    /// Exact chain to which the completion may be submitted.
    pub chain_id: ChainId,
    /// Current finalized owner of the configured provider identity.
    pub provider_owner: AccountId,
    /// Exact governed signer policy resolved at the finalized baseline.
    pub signer_policy: ProviderIngestCompletionSignerPolicyV1,
    /// Exact order-scoped assignment revision at the finalized baseline.
    pub assignment_revision: u64,
    /// Provider-specific completion epoch.
    pub completion_epoch: u64,
    /// Exact fee-quoted payload that the isolated signer must sign.
    pub expected_payload: TransactionPayload,
}

impl fmt::Debug for ProviderIngestCompletionSigningContextV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProviderIngestCompletionSigningContextV1")
            .field("baseline_finalized_cursor", &self.baseline_finalized_cursor)
            .field("chain_id", &self.chain_id)
            .field("provider_owner", &self.provider_owner)
            .field("signer_policy", &self.signer_policy)
            .field("assignment_revision", &self.assignment_revision)
            .field("completion_epoch", &self.completion_epoch)
            .field("expected_payload", &"<redacted>")
            .finish()
    }
}

/// Opaque claim handed to the isolated completion signer.
#[derive(Clone, PartialEq, Eq)]
pub struct ProviderIngestCompletionSigningClaimV1 {
    job_id: [u8; 32],
    generation: u64,
    signing_token: [u8; 32],
    context: ProviderIngestCompletionSigningContextV1,
}

impl fmt::Debug for ProviderIngestCompletionSigningClaimV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProviderIngestCompletionSigningClaimV1")
            .field("job_id", &hex::encode(self.job_id))
            .field("generation", &self.generation)
            .field("signing_token", &"<redacted>")
            .field("context", &self.context)
            .finish()
    }
}

impl ProviderIngestCompletionSigningClaimV1 {
    /// Stable job identity.
    #[must_use]
    pub const fn job_id(&self) -> [u8; 32] {
        self.job_id
    }

    /// Monotonic signer-claim generation.
    #[must_use]
    pub const fn generation(&self) -> u64 {
        self.generation
    }

    /// Exact prepared context that the isolated signer must sign.
    #[must_use]
    pub const fn context(&self) -> &ProviderIngestCompletionSigningContextV1 {
        &self.context
    }
}

/// Exact transaction returned only after the ambiguous state is durable.
#[derive(Clone, PartialEq, Eq)]
pub struct ProviderIngestCompletionSubmissionV1 {
    /// Stable job identity.
    pub job_id: [u8; 32],
    /// Exact signed transaction hash.
    pub transaction_hash: [u8; 32],
    /// Exact signed provider-specific completion transaction.
    pub signed_transaction: SignedTransaction,
}

impl fmt::Debug for ProviderIngestCompletionSubmissionV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProviderIngestCompletionSubmissionV1")
            .field("job_id", &hex::encode(self.job_id))
            .field("transaction_hash", &hex::encode(self.transaction_hash))
            .field("signed_transaction", &"<redacted>")
            .finish()
    }
}

/// Typed committed-state evidence for this provider's completion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderIngestFinalizedCompletionV1 {
    /// Finalized cursor containing the committed completion.
    pub finalized_cursor: ProviderIngestFinalizedCursorV1,
    /// Provider identity whose completion was committed.
    pub provider_id: [u8; 32],
    /// Replication order identity.
    pub order_id: [u8; 32],
    /// Manifest identity resolved from the same finalized order view.
    pub manifest_digest: [u8; 32],
    /// Provider-specific completion epoch.
    pub completion_epoch: u64,
    /// Ledger account that committed the provider completion.
    pub completed_by: AccountId,
    /// Committed transaction hash, when exposed by the finalized reader.
    pub committed_transaction_hash: Option<[u8; 32]>,
}

/// Typed finalized-state evidence proving that active work is inapplicable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProviderIngestFinalizedCancellationV1 {
    /// Finalized cursor proving cancellation.
    pub finalized_cursor: ProviderIngestFinalizedCursorV1,
    /// Provider identity whose work is cancelled.
    pub provider_id: [u8; 32],
    /// Replication order identity.
    pub order_id: [u8; 32],
    /// Manifest identity resolved from the same finalized order view.
    pub manifest_digest: [u8; 32],
    /// Authoritative cancellation class.
    pub reason: ProviderIngestCancellationReasonV1,
}

#[derive(Debug, Clone, PartialEq, Eq, NoritoSerialize, NoritoDeserialize)]
struct StoredCompletionDeliveryV1 {
    state: StoredDeliveryStateV1,
    attempts: u32,
    signing_generation: u64,
    signing_claimed_at_ms: u64,
    baseline_finalized_height: u64,
    baseline_finalized_block_hash: [u8; 32],
    completion_epoch: Option<u64>,
    finalized_authority_observation: Option<StoredFinalizedCompletionAuthorityObservationV1>,
    signer_policy_owner: Option<AccountId>,
    signer_policy_floor: Option<ProviderIngestCompletionSignerPolicyV1>,
    signer_policy_successor_required: bool,
    signing_context: Option<ProviderIngestCompletionSigningContextV1>,
    transaction_hash: Option<[u8; 32]>,
    signed_transaction: Option<SignedTransaction>,
    ever_exposed: bool,
    next_attempt_at_ms: u64,
    last_failure_class: Option<ProviderIngestFailureClassV1>,
}

impl Default for StoredCompletionDeliveryV1 {
    fn default() -> Self {
        Self {
            state: StoredDeliveryStateV1::Ready,
            attempts: 0,
            signing_generation: 0,
            signing_claimed_at_ms: 0,
            baseline_finalized_height: 0,
            baseline_finalized_block_hash: [0; 32],
            completion_epoch: None,
            finalized_authority_observation: None,
            signer_policy_owner: None,
            signer_policy_floor: None,
            signer_policy_successor_required: false,
            signing_context: None,
            transaction_hash: None,
            signed_transaction: None,
            ever_exposed: false,
            next_attempt_at_ms: 0,
            last_failure_class: None,
        }
    }
}

impl DeliveryRecord for StoredCompletionDeliveryV1 {
    type Transaction = SignedTransaction;

    fn delivery_state(&self) -> StoredDeliveryStateV1 {
        self.state
    }

    fn set_delivery_state(&mut self, state: StoredDeliveryStateV1) {
        self.state = state;
    }

    fn attempts(&self) -> u32 {
        self.attempts
    }

    fn set_attempts(&mut self, attempts: u32) {
        self.attempts = attempts;
    }

    fn baseline_finalized_height(&self) -> u64 {
        self.baseline_finalized_height
    }

    fn set_baseline_finalized_height(&mut self, height: u64) {
        self.baseline_finalized_height = height;
    }

    fn baseline_finalized_block_hash(&self) -> [u8; 32] {
        self.baseline_finalized_block_hash
    }

    fn set_baseline_finalized_block_hash(&mut self, block_hash: [u8; 32]) {
        self.baseline_finalized_block_hash = block_hash;
    }

    fn signed_transaction(&self) -> Option<&Self::Transaction> {
        self.signed_transaction.as_ref()
    }

    fn set_signed_transaction(&mut self, transaction: Option<Self::Transaction>) {
        self.signed_transaction = transaction;
    }
}

/// Pointer-sized completion storage that preserves the prior canonical codec.
///
/// Norito's generic `Box<T>` codec adds owned-value framing, so forwarding the
/// inner codec explicitly keeps the durable checkpoint bytes unchanged.
#[repr(transparent)]
#[derive(Debug, Clone, PartialEq, Eq)]
struct BoxedStoredCompletionDeliveryV1(Box<StoredCompletionDeliveryV1>);

impl BoxedStoredCompletionDeliveryV1 {
    fn new(completion: StoredCompletionDeliveryV1) -> Self {
        Self(Box::new(completion))
    }
}

impl AsRef<StoredCompletionDeliveryV1> for BoxedStoredCompletionDeliveryV1 {
    fn as_ref(&self) -> &StoredCompletionDeliveryV1 {
        self.0.as_ref()
    }
}

impl std::ops::Deref for BoxedStoredCompletionDeliveryV1 {
    type Target = StoredCompletionDeliveryV1;

    fn deref(&self) -> &Self::Target {
        self.0.as_ref()
    }
}

impl std::ops::DerefMut for BoxedStoredCompletionDeliveryV1 {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.0.as_mut()
    }
}

impl norito::core::NoritoSerialize for BoxedStoredCompletionDeliveryV1 {
    fn schema_hash() -> [u8; 16] {
        <StoredCompletionDeliveryV1 as norito::core::NoritoSerialize>::schema_hash()
    }

    fn serialize(&self, writer: &mut norito::core::Encoder<'_>) -> Result<(), norito::core::Error> {
        norito::core::NoritoSerialize::serialize(self.0.as_ref(), writer)
    }

    fn encoded_len_hint(&self) -> Option<usize> {
        norito::core::NoritoSerialize::encoded_len_hint(self.0.as_ref())
    }

    fn encoded_len_exact(&self) -> Option<usize> {
        norito::core::NoritoSerialize::encoded_len_exact(self.0.as_ref())
    }
}

impl<'a> norito::core::NoritoDeserialize<'a> for BoxedStoredCompletionDeliveryV1 {
    fn schema_hash() -> [u8; 16] {
        <StoredCompletionDeliveryV1 as norito::core::NoritoDeserialize<'a>>::schema_hash()
    }

    fn deserialize(archived: &'a norito::core::Archived<Self>) -> Self {
        Self::try_deserialize(archived).expect("boxed provider-ingest completion decode")
    }

    fn try_deserialize(
        archived: &'a norito::core::Archived<Self>,
    ) -> Result<Self, norito::core::Error> {
        let completion =
            <StoredCompletionDeliveryV1 as norito::core::NoritoDeserialize<'a>>::try_deserialize(
                archived.cast::<StoredCompletionDeliveryV1>(),
            )?;
        Ok(Self::new(completion))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, NoritoSerialize, NoritoDeserialize)]
enum StoredProviderIngestStateV1 {
    PendingSource,
    SourceClaimed {
        owner: ProviderIngestClaimOwnerV1,
        generation: u64,
        lease_token: [u8; 32],
        lease_expires_at_ms: u64,
    },
    RetryScheduled {
        next_attempt_at_ms: u64,
        failure_class: ProviderIngestFailureClassV1,
    },
    LocalStored {
        manifest_id: String,
        completion: BoxedStoredCompletionDeliveryV1,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, NoritoSerialize, NoritoDeserialize)]
struct StoredActiveProviderIngestV1 {
    sequence: u64,
    authorization: FinalizedProviderIngestAuthorizationV1,
    source_attempts: u32,
    claim_generation: u64,
    state: StoredProviderIngestStateV1,
}

#[derive(Debug, Clone, PartialEq, Eq, NoritoSerialize, NoritoDeserialize)]
enum StoredProviderIngestTerminalOutcomeV1 {
    FinalizedCompleted {
        manifest_id: Option<String>,
        completion_epoch: u64,
        completed_by: AccountId,
        committed_transaction_hash: Option<[u8; 32]>,
        finalized_cursor: ProviderIngestFinalizedCursorV1,
    },
    Cancelled {
        reason: ProviderIngestCancellationReasonV1,
        observed_finalized_cursor: ProviderIngestFinalizedCursorV1,
    },
    DeadLetter {
        attempts: u32,
        reason: ProviderIngestDeadLetterReasonV1,
        last_failure_class: ProviderIngestFailureClassV1,
        observed_finalized_cursor: ProviderIngestFinalizedCursorV1,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, NoritoSerialize, NoritoDeserialize)]
struct StoredTerminalProviderIngestV1 {
    sequence: u64,
    authorization: FinalizedProviderIngestAuthorizationV1,
    outcome: StoredProviderIngestTerminalOutcomeV1,
}

#[derive(Debug, Clone, PartialEq, Eq, NoritoSerialize, NoritoDeserialize)]
struct ProviderIngestOutboxCheckpointV1 {
    magic: [u8; 16],
    version: u8,
    next_sequence: u64,
    finalized_cursor_high_water: Option<ProviderIngestFinalizedCursorV1>,
    finalized_block_time_ms_high_water: Option<u64>,
    active: Vec<StoredActiveProviderIngestV1>,
    terminal: Vec<StoredTerminalProviderIngestV1>,
}

impl Default for ProviderIngestOutboxCheckpointV1 {
    fn default() -> Self {
        Self {
            magic: PROVIDER_INGEST_CHECKPOINT_MAGIC_V2,
            version: PROVIDER_INGEST_OUTBOX_LAYOUT_VERSION_V2,
            next_sequence: 1,
            finalized_cursor_high_water: None,
            finalized_block_time_ms_high_water: None,
            active: Vec::new(),
            terminal: Vec::new(),
        }
    }
}

#[derive(Debug, Clone)]
struct ProviderIngestOutboxState {
    checkpoint: ProviderIngestOutboxCheckpointV1,
    sealed_record: Option<ProviderIngestSealedCheckpointRecordV1>,
    aggregate_counts: ProviderIngestOutboxCountsV1,
    durability_failure: Option<String>,
}

enum ProviderIngestCheckpointWorkerOperation {
    Qualification,
    LoadLatest,
    CompareAndSwap {
        expected_revision: Option<[u8; 32]>,
        next: Box<ProviderIngestSealedCheckpointRecordV1>,
    },
}

struct ProviderIngestCheckpointIdentityResponse {
    handle_before: String,
    qualification: ProviderIngestCheckpointProviderQualificationV1,
    handle_after: String,
}

enum ProviderIngestCheckpointWorkerResponse {
    Qualification(
        Result<ProviderIngestCheckpointIdentityResponse, ProviderIngestCheckpointExternalErrorV1>,
    ),
    LoadLatest(
        Box<
            Result<
                Option<ProviderIngestSealedCheckpointRecordV1>,
                ProviderIngestCheckpointExternalErrorV1,
            >,
        >,
    ),
    CompareAndSwap(Result<(), ProviderIngestCheckpointExternalErrorV1>),
    Panicked,
    TimedOut,
}

struct ProviderIngestCheckpointWorkerCall {
    operation: ProviderIngestCheckpointWorkerOperation,
    deadline: Instant,
    cancelled: Arc<AtomicBool>,
    response: SyncSender<ProviderIngestCheckpointWorkerResponse>,
}

enum ProviderIngestCheckpointWorkerRequest {
    Call(ProviderIngestCheckpointWorkerCall),
    Shutdown(SyncSender<()>),
}

struct ProviderIngestCheckpointWorker {
    requests: SyncSender<ProviderIngestCheckpointWorkerRequest>,
    operation_timeout: Duration,
    timed_out: Arc<AtomicBool>,
    call_active: Mutex<bool>,
    call_available: Condvar,
}

struct ProviderIngestCheckpointCallAdmission<'worker> {
    worker: &'worker ProviderIngestCheckpointWorker,
}

impl ProviderIngestCheckpointWorker {
    fn try_new(
        runtime: Arc<dyn ProviderIngestCheckpointRuntimeV1>,
        operation_timeout: Duration,
        writer_lock_lease: Arc<ProviderIngestWriterLock>,
    ) -> Result<Self, ProviderIngestOutboxError> {
        if operation_timeout.is_zero() {
            return Err(ProviderIngestOutboxError::InvalidPolicy);
        }
        let (requests, receiver) =
            mpsc::sync_channel(PROVIDER_INGEST_CHECKPOINT_REQUEST_CAPACITY_V1);
        let timed_out = Arc::new(AtomicBool::new(false));
        let worker_timed_out = Arc::clone(&timed_out);
        // Detach deliberately: shutdown must never join a provider call that
        // exceeded its deadline and may remain blocked inside vendor code.
        let _worker_thread = thread::Builder::new()
            .name("sorafs-provider-ingest-checkpoint-v1".to_owned())
            .spawn(move || {
                provider_ingest_checkpoint_worker(
                    runtime,
                    receiver,
                    worker_timed_out,
                    writer_lock_lease,
                );
            })
            .map_err(|_| ProviderIngestOutboxError::CheckpointProviderUnavailable)?;
        Ok(Self {
            requests,
            operation_timeout,
            timed_out,
            call_active: Mutex::new(false),
            call_available: Condvar::new(),
        })
    }

    fn acquire_call(
        &self,
        deadline: Instant,
    ) -> Result<ProviderIngestCheckpointCallAdmission<'_>, ProviderIngestOutboxError> {
        let mut call_active = self
            .call_active
            .lock()
            .map_err(|_| ProviderIngestOutboxError::CheckpointProviderUnavailable)?;
        loop {
            if self.timed_out.load(Ordering::Acquire) {
                return Err(ProviderIngestOutboxError::CheckpointProviderTimeout);
            }
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                return Err(ProviderIngestOutboxError::CheckpointProviderBusy);
            };
            if !*call_active {
                *call_active = true;
                drop(call_active);
                return Ok(ProviderIngestCheckpointCallAdmission { worker: self });
            }
            let (next, wait) = self
                .call_available
                .wait_timeout(call_active, remaining)
                .map_err(|_| ProviderIngestOutboxError::CheckpointProviderUnavailable)?;
            call_active = next;
            if wait.timed_out() && *call_active {
                return Err(ProviderIngestOutboxError::CheckpointProviderBusy);
            }
        }
    }

    fn call(
        &self,
        operation: ProviderIngestCheckpointWorkerOperation,
    ) -> Result<ProviderIngestCheckpointWorkerResponse, ProviderIngestOutboxError> {
        if self.timed_out.load(Ordering::Acquire) {
            return Err(ProviderIngestOutboxError::CheckpointProviderTimeout);
        }
        let deadline = Instant::now()
            .checked_add(self.operation_timeout)
            .ok_or(ProviderIngestOutboxError::InvalidPolicy)?;
        let _admission = self.acquire_call(deadline)?;
        if Instant::now() >= deadline {
            return Err(ProviderIngestOutboxError::CheckpointProviderBusy);
        }
        let cancelled = Arc::new(AtomicBool::new(false));
        let (response, response_receiver) = mpsc::sync_channel(1);
        let request =
            ProviderIngestCheckpointWorkerRequest::Call(ProviderIngestCheckpointWorkerCall {
                operation,
                deadline,
                cancelled: Arc::clone(&cancelled),
                response,
            });
        match self.requests.try_send(request) {
            Ok(()) => {}
            Err(TrySendError::Full(ProviderIngestCheckpointWorkerRequest::Call(call))) => {
                call.cancelled.store(true, Ordering::Release);
                return Err(ProviderIngestOutboxError::CheckpointProviderUnavailable);
            }
            Err(TrySendError::Disconnected(ProviderIngestCheckpointWorkerRequest::Call(call))) => {
                call.cancelled.store(true, Ordering::Release);
                return Err(ProviderIngestOutboxError::CheckpointProviderUnavailable);
            }
            Err(TrySendError::Full(ProviderIngestCheckpointWorkerRequest::Shutdown(_)))
            | Err(TrySendError::Disconnected(ProviderIngestCheckpointWorkerRequest::Shutdown(_))) =>
            {
                return Err(ProviderIngestOutboxError::CheckpointProviderUnavailable);
            }
        }
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            cancelled.store(true, Ordering::Release);
            self.timed_out.store(true, Ordering::Release);
            return Err(ProviderIngestOutboxError::CheckpointProviderTimeout);
        };
        match response_receiver.recv_timeout(remaining) {
            Ok(ProviderIngestCheckpointWorkerResponse::TimedOut) => {
                cancelled.store(true, Ordering::Release);
                Err(ProviderIngestOutboxError::CheckpointProviderBusy)
            }
            Ok(ProviderIngestCheckpointWorkerResponse::Panicked) => {
                Err(ProviderIngestOutboxError::CheckpointProviderResponseLost)
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                cancelled.store(true, Ordering::Release);
                self.timed_out.store(true, Ordering::Release);
                Err(ProviderIngestOutboxError::CheckpointProviderTimeout)
            }
            Ok(response)
                if !self.timed_out.load(Ordering::Acquire) && Instant::now() < deadline =>
            {
                Ok(response)
            }
            Ok(_) => {
                cancelled.store(true, Ordering::Release);
                self.timed_out.store(true, Ordering::Release);
                Err(ProviderIngestOutboxError::CheckpointProviderTimeout)
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                Err(ProviderIngestOutboxError::CheckpointProviderResponseLost)
            }
        }
    }
}

impl Drop for ProviderIngestCheckpointCallAdmission<'_> {
    fn drop(&mut self) {
        if let Ok(mut call_active) = self.worker.call_active.lock() {
            *call_active = false;
        }
        self.worker.call_available.notify_one();
    }
}

impl Drop for ProviderIngestCheckpointWorker {
    fn drop(&mut self) {
        let timed_out = self.timed_out.swap(true, Ordering::AcqRel);
        let (acknowledge, acknowledged) = mpsc::sync_channel(1);
        if self
            .requests
            .try_send(ProviderIngestCheckpointWorkerRequest::Shutdown(acknowledge))
            .is_ok()
            && !timed_out
        {
            let _ = acknowledged.recv_timeout(self.operation_timeout.min(Duration::from_secs(1)));
        }
    }
}

fn provider_ingest_checkpoint_worker(
    runtime: Arc<dyn ProviderIngestCheckpointRuntimeV1>,
    receiver: mpsc::Receiver<ProviderIngestCheckpointWorkerRequest>,
    timed_out: Arc<AtomicBool>,
    writer_lock_lease: Arc<ProviderIngestWriterLock>,
) {
    while let Ok(request) = receiver.recv() {
        let call = match request {
            ProviderIngestCheckpointWorkerRequest::Call(call) => call,
            ProviderIngestCheckpointWorkerRequest::Shutdown(acknowledge) => {
                drop(writer_lock_lease);
                let _ = acknowledge.send(());
                return;
            }
        };
        if timed_out.load(Ordering::Acquire)
            || call.cancelled.load(Ordering::Acquire)
            || Instant::now() >= call.deadline
        {
            let _ = call
                .response
                .send(ProviderIngestCheckpointWorkerResponse::TimedOut);
            continue;
        }
        let response =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match call.operation {
                ProviderIngestCheckpointWorkerOperation::Qualification => {
                    let handle_before = runtime.handle().to_owned();
                    let qualification = runtime.qualification();
                    let handle_after = runtime.handle().to_owned();
                    ProviderIngestCheckpointWorkerResponse::Qualification(qualification.map(
                        |qualification| ProviderIngestCheckpointIdentityResponse {
                            handle_before,
                            qualification,
                            handle_after,
                        },
                    ))
                }
                ProviderIngestCheckpointWorkerOperation::LoadLatest => {
                    ProviderIngestCheckpointWorkerResponse::LoadLatest(Box::new(
                        runtime.load_latest(),
                    ))
                }
                ProviderIngestCheckpointWorkerOperation::CompareAndSwap {
                    expected_revision,
                    next,
                } => ProviderIngestCheckpointWorkerResponse::CompareAndSwap(
                    runtime.compare_and_swap_latest(expected_revision, &next),
                ),
            }));
        match response {
            Ok(response) => {
                let _ = call.response.send(response);
            }
            Err(_) => {
                let _ = call
                    .response
                    .send(ProviderIngestCheckpointWorkerResponse::Panicked);
                return;
            }
        }
    }
}

#[derive(Clone)]
struct ProviderIngestCheckpointAuthority {
    binding: ProviderIngestCheckpointProviderBindingV1,
    worker: Arc<ProviderIngestCheckpointWorker>,
}

impl fmt::Debug for ProviderIngestCheckpointAuthority {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProviderIngestCheckpointAuthority")
            .field("handle", &self.binding.handle)
            .finish_non_exhaustive()
    }
}

/// Durable payload-free outbox for provider-internal finalized-ledger ingest.
#[derive(Clone)]
pub struct ProviderIngestOutbox {
    path: Option<Arc<PathBuf>>,
    writer_lock: Option<Arc<ProviderIngestWriterLock>>,
    checkpoint_authority: Option<ProviderIngestCheckpointAuthority>,
    policy: ProviderIngestOutboxPolicyV1,
    state: Arc<Mutex<ProviderIngestOutboxState>>,
}

impl fmt::Debug for ProviderIngestOutbox {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProviderIngestOutbox")
            .field("persistent", &self.path.is_some())
            .field("sealed_authoritative", &self.checkpoint_authority.is_some())
            .field("policy", &self.policy)
            .field("state", &"<redacted>")
            .finish()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct ProviderIngestDirectoryIdentity {
    #[cfg(unix)]
    device: u64,
    #[cfg(unix)]
    inode: u64,
}

struct ProviderIngestWriterLock {
    _process_guard: ProviderIngestProcessLock,
    _file: File,
    lock_path: PathBuf,
    parent_path: PathBuf,
    parent_identity: ProviderIngestDirectoryIdentity,
}

impl ProviderIngestWriterLock {
    fn acquire(checkpoint_path: &Path) -> Result<Self, ProviderIngestOutboxError> {
        let parent = checkpoint_path.parent().ok_or_else(|| {
            ProviderIngestOutboxError::Checkpoint(
                "provider-ingest checkpoint has no parent directory".to_owned(),
            )
        })?;
        let parent_path = fs::canonicalize(parent)
            .map_err(|error| ProviderIngestOutboxError::Checkpoint(error.to_string()))?;
        let parent_identity = provider_ingest_directory_identity(&parent_path)?;
        let lock_path = provider_ingest_lock_path(checkpoint_path)?;
        crate::reject_unsafe_checkpoint_ancestors(&lock_path)
            .map_err(|error| ProviderIngestOutboxError::Checkpoint(error.to_string()))?;
        let process_guard = ProviderIngestProcessLock::acquire(&lock_path)?;
        let before_open = match fs::symlink_metadata(&lock_path) {
            Ok(metadata) => {
                validate_provider_ingest_lock_metadata(&lock_path, &metadata)?;
                Some(metadata)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => {
                return Err(ProviderIngestOutboxError::Checkpoint(error.to_string()));
            }
        };
        let mut options = fs::OpenOptions::new();
        options.read(true).write(true).create(true);
        crate::set_local_no_follow_flag(&mut options);
        #[cfg(unix)]
        options.mode(0o600);
        let file = options
            .open(&lock_path)
            .map_err(|error| ProviderIngestOutboxError::Checkpoint(error.to_string()))?;
        let opened = file
            .metadata()
            .map_err(|error| ProviderIngestOutboxError::Checkpoint(error.to_string()))?;
        validate_provider_ingest_lock_metadata(&lock_path, &opened)?;
        if before_open
            .as_ref()
            .is_some_and(|before| !crate::same_local_file_identity(before, &opened))
        {
            return Err(ProviderIngestOutboxError::Checkpoint(
                "provider-ingest writer lock changed while opening".to_owned(),
            ));
        }
        let linked = fs::symlink_metadata(&lock_path)
            .map_err(|error| ProviderIngestOutboxError::Checkpoint(error.to_string()))?;
        validate_provider_ingest_lock_metadata(&lock_path, &linked)?;
        if !crate::same_local_file_identity(&opened, &linked) {
            return Err(ProviderIngestOutboxError::Checkpoint(
                "provider-ingest writer lock path changed while opening".to_owned(),
            ));
        }
        crate::reject_unsafe_checkpoint_ancestors(&lock_path)
            .map_err(|error| ProviderIngestOutboxError::Checkpoint(error.to_string()))?;
        match file.try_lock() {
            Ok(()) => {}
            Err(fs::TryLockError::WouldBlock) => {
                return Err(ProviderIngestOutboxError::CheckpointBusy);
            }
            Err(fs::TryLockError::Error(error)) => {
                return Err(ProviderIngestOutboxError::Checkpoint(error.to_string()));
            }
        }
        let locked = fs::symlink_metadata(&lock_path)
            .map_err(|error| ProviderIngestOutboxError::Checkpoint(error.to_string()))?;
        validate_provider_ingest_lock_metadata(&lock_path, &locked)?;
        if !crate::same_local_file_identity(&opened, &locked) {
            return Err(ProviderIngestOutboxError::Checkpoint(
                "provider-ingest writer lock path changed while locking".to_owned(),
            ));
        }
        crate::reject_unsafe_checkpoint_ancestors(&lock_path)
            .map_err(|error| ProviderIngestOutboxError::Checkpoint(error.to_string()))?;
        let writer_lock = Self {
            _process_guard: process_guard,
            _file: file,
            lock_path,
            parent_path,
            parent_identity,
        };
        writer_lock.validate_live(checkpoint_path)?;
        Ok(writer_lock)
    }

    fn validate_live(&self, checkpoint_path: &Path) -> Result<(), ProviderIngestOutboxError> {
        crate::reject_unsafe_checkpoint_ancestors(checkpoint_path)
            .map_err(|error| ProviderIngestOutboxError::Checkpoint(error.to_string()))?;
        let parent = checkpoint_path.parent().ok_or_else(|| {
            ProviderIngestOutboxError::Checkpoint(
                "provider-ingest checkpoint has no parent directory".to_owned(),
            )
        })?;
        let parent_path = fs::canonicalize(parent)
            .map_err(|error| ProviderIngestOutboxError::Checkpoint(error.to_string()))?;
        if parent_path != self.parent_path
            || provider_ingest_directory_identity(&parent_path)? != self.parent_identity
        {
            return Err(ProviderIngestOutboxError::Checkpoint(
                "provider-ingest checkpoint parent changed identity".to_owned(),
            ));
        }
        if provider_ingest_lock_path(checkpoint_path)? != self.lock_path {
            return Err(ProviderIngestOutboxError::Checkpoint(
                "provider-ingest writer lock path changed".to_owned(),
            ));
        }
        let opened = self
            ._file
            .metadata()
            .map_err(|error| ProviderIngestOutboxError::Checkpoint(error.to_string()))?;
        validate_provider_ingest_lock_metadata(&self.lock_path, &opened)?;
        let linked = fs::symlink_metadata(&self.lock_path)
            .map_err(|error| ProviderIngestOutboxError::Checkpoint(error.to_string()))?;
        validate_provider_ingest_lock_metadata(&self.lock_path, &linked)?;
        if !crate::same_local_file_identity(&opened, &linked) {
            return Err(ProviderIngestOutboxError::Checkpoint(
                "provider-ingest writer lock changed identity".to_owned(),
            ));
        }
        Ok(())
    }
}

struct ProviderIngestProcessLock {
    path: PathBuf,
}

impl ProviderIngestProcessLock {
    fn acquire(path: &Path) -> Result<Self, ProviderIngestOutboxError> {
        let parent = path.parent().ok_or_else(|| {
            ProviderIngestOutboxError::Checkpoint(
                "provider-ingest writer lock has no parent".to_owned(),
            )
        })?;
        let file_name = path.file_name().ok_or_else(|| {
            ProviderIngestOutboxError::Checkpoint(
                "provider-ingest writer lock has no file name".to_owned(),
            )
        })?;
        let path = fs::canonicalize(parent)
            .map_err(|error| ProviderIngestOutboxError::Checkpoint(error.to_string()))?
            .join(file_name);
        let mut held = PROVIDER_INGEST_PROCESS_LOCKS
            .lock()
            .map_err(|_| ProviderIngestOutboxError::StateUnavailable)?;
        if !held.insert(path.clone()) {
            return Err(ProviderIngestOutboxError::CheckpointBusy);
        }
        drop(held);
        Ok(Self { path })
    }
}

impl Drop for ProviderIngestProcessLock {
    fn drop(&mut self) {
        if let Ok(mut held) = PROVIDER_INGEST_PROCESS_LOCKS.lock() {
            held.remove(&self.path);
        }
    }
}

fn prepare_provider_ingest_checkpoint_path(
    path: PathBuf,
) -> Result<PathBuf, ProviderIngestOutboxError> {
    let path = crate::absolute_local_checkpoint_path(&path)
        .map_err(|error| ProviderIngestOutboxError::Checkpoint(error.to_string()))?;
    crate::reject_unsafe_checkpoint_ancestors(&path)
        .map_err(|error| ProviderIngestOutboxError::Checkpoint(error.to_string()))?;
    let parent = path.parent().ok_or_else(|| {
        ProviderIngestOutboxError::Checkpoint(
            "provider-ingest checkpoint has no parent directory".to_owned(),
        )
    })?;
    match fs::symlink_metadata(parent) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
            return Err(ProviderIngestOutboxError::Checkpoint(
                "provider-ingest checkpoint parent must be a real directory".to_owned(),
            ));
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let mut builder = fs::DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            builder.mode(0o700);
            builder
                .create(parent)
                .map_err(|error| ProviderIngestOutboxError::Checkpoint(error.to_string()))?;
        }
        Err(error) => {
            return Err(ProviderIngestOutboxError::Checkpoint(error.to_string()));
        }
    }
    crate::reject_unsafe_checkpoint_ancestors(&path)
        .map_err(|error| ProviderIngestOutboxError::Checkpoint(error.to_string()))?;
    Ok(path)
}

fn provider_ingest_lock_path(checkpoint_path: &Path) -> Result<PathBuf, ProviderIngestOutboxError> {
    let mut file_name = checkpoint_path
        .file_name()
        .ok_or_else(|| {
            ProviderIngestOutboxError::Checkpoint(
                "provider-ingest checkpoint has no file name".to_owned(),
            )
        })?
        .to_os_string();
    file_name.push(PROVIDER_INGEST_OUTBOX_LOCK_SUFFIX_V1);
    Ok(checkpoint_path.with_file_name(file_name))
}

fn provider_ingest_directory_identity(
    path: &Path,
) -> Result<ProviderIngestDirectoryIdentity, ProviderIngestOutboxError> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| ProviderIngestOutboxError::Checkpoint(error.to_string()))?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(ProviderIngestOutboxError::Checkpoint(format!(
            "provider-ingest checkpoint parent `{}` must be a real directory",
            path.display()
        )));
    }
    Ok(ProviderIngestDirectoryIdentity {
        #[cfg(unix)]
        device: metadata.dev(),
        #[cfg(unix)]
        inode: metadata.ino(),
    })
}

fn validate_provider_ingest_lock_metadata(
    path: &Path,
    metadata: &fs::Metadata,
) -> Result<(), ProviderIngestOutboxError> {
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(ProviderIngestOutboxError::Checkpoint(format!(
            "provider-ingest writer lock `{}` must be a non-symlink regular file",
            path.display()
        )));
    }
    #[cfg(unix)]
    {
        if metadata.nlink() != 1 {
            return Err(ProviderIngestOutboxError::Checkpoint(format!(
                "provider-ingest writer lock `{}` must have exactly one hard link",
                path.display()
            )));
        }
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err(ProviderIngestOutboxError::Checkpoint(format!(
                "provider-ingest writer lock `{}` must not be accessible by group or other users",
                path.display()
            )));
        }
    }
    Ok(())
}

fn validate_provider_ingest_runtime_handle(value: &str) -> Result<(), ProviderIngestOutboxError> {
    if !is_production_runtime_handle(value) {
        return Err(ProviderIngestOutboxError::InvalidCheckpointProviderBinding);
    }
    Ok(())
}

fn provider_ingest_sealed_checkpoint_revision(
    record: &ProviderIngestSealedCheckpointRecordV1,
) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(PROVIDER_INGEST_SEALED_CHECKPOINT_REVISION_DOMAIN_V1);
    hasher.update(&record.namespace);
    hasher.update(&[record.version]);
    hasher.update(&record.checkpoint_sequence.to_le_bytes());
    match record.predecessor_revision {
        Some(revision) => {
            hasher.update(&[1]);
            hasher.update(&revision);
        }
        None => {
            hasher.update(&[0]);
        }
    }
    match record.predecessor_checkpoint_digest {
        Some(digest) => {
            hasher.update(&[1]);
            hasher.update(&digest);
        }
        None => {
            hasher.update(&[0]);
        }
    }
    hasher.update(&record.checkpoint_digest);
    hasher.update(
        &u64::try_from(record.checkpoint_bytes.len())
            .unwrap_or(u64::MAX)
            .to_le_bytes(),
    );
    hasher.update(&record.checkpoint_bytes);
    *hasher.finalize().as_bytes()
}

fn provider_ingest_sealed_checkpoint_record_max_bytes(
    checkpoint_max_bytes: u64,
) -> Result<u64, ProviderIngestOutboxError> {
    if checkpoint_max_bytes == 0 {
        return Err(ProviderIngestOutboxError::InvalidPolicy);
    }
    checkpoint_max_bytes
        .checked_add(PROVIDER_INGEST_SEALED_CHECKPOINT_RECORD_MAX_OVERHEAD_BYTES_V1)
        .ok_or(ProviderIngestOutboxError::CheckpointTooLarge)
}

fn encode_provider_ingest_checkpoint(
    checkpoint: &ProviderIngestOutboxCheckpointV1,
    policy: ProviderIngestOutboxPolicyV1,
) -> Result<Vec<u8>, ProviderIngestOutboxError> {
    validate_checkpoint(checkpoint, policy)?;
    let bytes = norito::to_bytes(checkpoint)
        .map_err(|error| ProviderIngestOutboxError::CanonicalEncoding(error.to_string()))?;
    if bytes.is_empty()
        || u64::try_from(bytes.len()).unwrap_or(u64::MAX) > policy.checkpoint_max_bytes
    {
        return Err(ProviderIngestOutboxError::CheckpointTooLarge);
    }
    Ok(bytes)
}

fn decode_provider_ingest_checkpoint(
    bytes: &[u8],
    policy: ProviderIngestOutboxPolicyV1,
) -> Result<ProviderIngestOutboxCheckpointV1, ProviderIngestOutboxError> {
    if bytes.is_empty()
        || u64::try_from(bytes.len()).unwrap_or(u64::MAX) > policy.checkpoint_max_bytes
    {
        return Err(ProviderIngestOutboxError::CheckpointTooLarge);
    }
    let element_limit = bytes
        .len()
        .checked_mul(4)
        .ok_or(ProviderIngestOutboxError::CheckpointTooLarge)?
        .max(1);
    let checkpoint =
        crate::decode_local_checkpoint_canonical(bytes, policy.checkpoint_max_bytes, element_limit)
            .map_err(|_| ProviderIngestOutboxError::InvalidCheckpoint)?;
    validate_checkpoint(&checkpoint, policy)?;
    Ok(checkpoint)
}

impl ProviderIngestCheckpointAuthority {
    fn try_new(
        binding: ProviderIngestCheckpointProviderBindingV1,
        runtime: Arc<dyn ProviderIngestCheckpointRuntimeV1>,
        operation_timeout: Duration,
        writer_lock_lease: Arc<ProviderIngestWriterLock>,
    ) -> Result<Self, ProviderIngestOutboxError> {
        binding.validate()?;
        let worker = Arc::new(ProviderIngestCheckpointWorker::try_new(
            runtime,
            operation_timeout,
            writer_lock_lease,
        )?);
        let authority = Self { binding, worker };
        authority.assert_identity()?;
        authority.assert_identity()?;
        Ok(authority)
    }

    fn assert_identity(&self) -> Result<(), ProviderIngestOutboxError> {
        self.binding.validate()?;
        let response = self
            .worker
            .call(ProviderIngestCheckpointWorkerOperation::Qualification)?;
        let ProviderIngestCheckpointWorkerResponse::Qualification(qualification) = response else {
            return Err(ProviderIngestOutboxError::CheckpointProviderUnavailable);
        };
        let identity = qualification?;
        validate_provider_ingest_runtime_handle(&identity.handle_before)
            .map_err(|_| ProviderIngestOutboxError::CheckpointProviderIdentityMismatch)?;
        validate_provider_ingest_runtime_handle(&identity.handle_after)
            .map_err(|_| ProviderIngestOutboxError::CheckpointProviderIdentityMismatch)?;
        identity
            .qualification
            .validate()
            .map_err(|_| ProviderIngestOutboxError::CheckpointProviderIdentityMismatch)?;
        if identity.handle_before != self.binding.handle
            || identity.handle_after != self.binding.handle
            || identity.handle_before != identity.handle_after
            || identity.qualification != self.binding.qualification()
        {
            return Err(ProviderIngestOutboxError::CheckpointProviderIdentityMismatch);
        }
        Ok(())
    }

    fn load_latest(
        &self,
        checkpoint_max_bytes: u64,
    ) -> Result<Option<ProviderIngestSealedCheckpointRecordV1>, ProviderIngestOutboxError> {
        self.assert_identity()?;
        let response = self
            .worker
            .call(ProviderIngestCheckpointWorkerOperation::LoadLatest)?;
        self.assert_identity()?;
        let ProviderIngestCheckpointWorkerResponse::LoadLatest(result) = response else {
            return Err(ProviderIngestOutboxError::CheckpointProviderUnavailable);
        };
        let record = (*result)?;
        if let Some(record) = &record {
            let canonical = record.to_canonical_bytes(checkpoint_max_bytes)?;
            if ProviderIngestSealedCheckpointRecordV1::from_canonical_bytes(
                &canonical,
                checkpoint_max_bytes,
            )? != *record
            {
                return Err(ProviderIngestOutboxError::InvalidSealedCheckpoint);
            }
        }
        Ok(record)
    }

    fn compare_and_swap(
        &self,
        checkpoint_max_bytes: u64,
        expected: Option<&ProviderIngestSealedCheckpointRecordV1>,
        next: &ProviderIngestSealedCheckpointRecordV1,
    ) -> Result<(), ProviderIngestOutboxError> {
        next.to_canonical_bytes(checkpoint_max_bytes)?;
        self.assert_identity()?;
        let current = self.load_latest(checkpoint_max_bytes)?;
        if current.as_ref() != expected {
            return Err(ProviderIngestOutboxError::CheckpointFork);
        }
        let expected_revision = expected.map(|record| record.revision);
        let result = self
            .worker
            .call(ProviderIngestCheckpointWorkerOperation::CompareAndSwap {
                expected_revision,
                next: Box::new(next.clone()),
            });
        let result = match result {
            Ok(ProviderIngestCheckpointWorkerResponse::CompareAndSwap(result)) => result,
            Ok(_) => return Err(ProviderIngestOutboxError::CheckpointProviderUnavailable),
            Err(ProviderIngestOutboxError::CheckpointProviderResponseLost) => {
                return Err(ProviderIngestOutboxError::CheckpointAuthorityAmbiguous);
            }
            Err(error) => return Err(error),
        };
        if let Err(identity_error) = self.assert_identity() {
            if identity_error == ProviderIngestOutboxError::CheckpointProviderTimeout {
                return Err(identity_error);
            }
            return Err(
                if matches!(
                    result,
                    Ok(()) | Err(ProviderIngestCheckpointExternalErrorV1::Ambiguous)
                ) {
                    ProviderIngestOutboxError::CheckpointAuthorityAmbiguous
                } else {
                    identity_error
                },
            );
        }
        match result {
            Err(ProviderIngestCheckpointExternalErrorV1::Unavailable) => {
                return Err(ProviderIngestOutboxError::CheckpointProviderUnavailable);
            }
            Err(ProviderIngestCheckpointExternalErrorV1::Rejected) => {
                return Err(ProviderIngestOutboxError::CheckpointProviderRejected);
            }
            Ok(()) | Err(ProviderIngestCheckpointExternalErrorV1::Ambiguous) => {}
        }
        let readback = match self.load_latest(checkpoint_max_bytes) {
            Ok(readback) => readback,
            Err(ProviderIngestOutboxError::CheckpointProviderTimeout) => {
                return Err(ProviderIngestOutboxError::CheckpointProviderTimeout);
            }
            Err(_) => return Err(ProviderIngestOutboxError::CheckpointAuthorityAmbiguous),
        };
        if readback.as_ref() == Some(next) {
            return Ok(());
        }
        if readback.as_ref() == expected {
            return Err(ProviderIngestOutboxError::CheckpointCasUnchanged);
        }
        Err(ProviderIngestOutboxError::CheckpointAuthorityAmbiguous)
    }
}

impl ProviderIngestOutbox {
    /// Construct a non-persistent outbox for crate-internal composition tests.
    #[cfg(test)]
    pub(crate) fn in_memory(
        policy: ProviderIngestOutboxPolicyV1,
    ) -> Result<Self, ProviderIngestOutboxError> {
        policy.validate()?;
        Ok(Self {
            path: None,
            writer_lock: None,
            checkpoint_authority: None,
            policy,
            state: Arc::new(Mutex::new(ProviderIngestOutboxState {
                checkpoint: ProviderIngestOutboxCheckpointV1::default(),
                sealed_record: None,
                aggregate_counts: ProviderIngestOutboxCountsV1::default(),
                durability_failure: None,
            })),
        })
    }

    /// Open a local-only bounded checkpoint for crate-internal composition tests.
    ///
    /// The standard daemon never selects this constructor. Production provider
    /// ingest must use [`Self::open_with_checkpoint_authority`].
    #[cfg(test)]
    pub(crate) fn open(
        path: impl Into<PathBuf>,
        policy: ProviderIngestOutboxPolicyV1,
    ) -> Result<Self, ProviderIngestOutboxError> {
        policy.validate()?;
        let path = prepare_provider_ingest_checkpoint_path(path.into())?;
        let writer_lock = Arc::new(ProviderIngestWriterLock::acquire(&path)?);
        let checkpoint = match read_local_checkpoint_bounded(&path, policy.checkpoint_max_bytes)
            .map_err(|error| ProviderIngestOutboxError::Checkpoint(error.to_string()))?
        {
            Some(bytes) => decode_provider_ingest_checkpoint(&bytes, policy)?,
            None => ProviderIngestOutboxCheckpointV1::default(),
        };
        let aggregate_counts = checkpoint_counts(&checkpoint);
        Ok(Self {
            path: Some(Arc::new(path)),
            writer_lock: Some(writer_lock),
            checkpoint_authority: None,
            policy,
            state: Arc::new(Mutex::new(ProviderIngestOutboxState {
                checkpoint,
                sealed_record: None,
                aggregate_counts,
                durability_failure: None,
            })),
        })
    }

    /// Open a production outbox whose external sealed head is authoritative.
    ///
    /// The local file is only a revalidated cache. It may be absent or exactly
    /// one committed predecessor behind the sealed head, but it can never seed,
    /// replace, or override external state.
    ///
    /// # Errors
    ///
    /// Fails closed for missing, stale, substituted, test-marked, unavailable,
    /// forked, rolled-back, malformed, or durability-ambiguous state.
    pub fn open_with_checkpoint_authority(
        path: impl Into<PathBuf>,
        policy: ProviderIngestOutboxPolicyV1,
        binding: ProviderIngestCheckpointProviderBindingV1,
        runtime: Arc<dyn ProviderIngestCheckpointRuntimeV1>,
    ) -> Result<Self, ProviderIngestOutboxError> {
        policy.validate()?;
        let path = prepare_provider_ingest_checkpoint_path(path.into())?;
        let writer_lock = Arc::new(ProviderIngestWriterLock::acquire(&path)?);
        let authority = ProviderIngestCheckpointAuthority::try_new(
            binding,
            runtime,
            Duration::from_millis(policy.checkpoint_operation_timeout_ms),
            Arc::clone(&writer_lock),
        )?;
        let record_max_bytes =
            provider_ingest_sealed_checkpoint_record_max_bytes(policy.checkpoint_max_bytes)?;
        let local_record = read_local_checkpoint_bounded(&path, record_max_bytes)
            .map_err(|error| ProviderIngestOutboxError::Checkpoint(error.to_string()))?
            .map(|bytes| {
                ProviderIngestSealedCheckpointRecordV1::from_canonical_bytes(
                    &bytes,
                    policy.checkpoint_max_bytes,
                )
            })
            .transpose()?;
        let sealed_record = authority.load_latest(policy.checkpoint_max_bytes)?;
        let (sealed_record, checkpoint, rewrite_cache) =
            match (local_record.as_ref(), sealed_record) {
                (Some(_), None) => {
                    return Err(ProviderIngestOutboxError::CheckpointRollback);
                }
                (None, None) => {
                    let checkpoint = ProviderIngestOutboxCheckpointV1::default();
                    let checkpoint_bytes = encode_provider_ingest_checkpoint(&checkpoint, policy)?;
                    let record = ProviderIngestSealedCheckpointRecordV1::new(
                        1,
                        None,
                        None,
                        checkpoint_bytes,
                    );
                    authority.compare_and_swap(policy.checkpoint_max_bytes, None, &record)?;
                    (record, checkpoint, true)
                }
                (local, Some(record)) => {
                    let checkpoint =
                        decode_provider_ingest_checkpoint(&record.checkpoint_bytes, policy)?;
                    let rewrite_cache = match local {
                        None => true,
                        Some(local) if local == &record => false,
                        Some(local)
                            if record.checkpoint_sequence.checked_sub(1)
                                == Some(local.checkpoint_sequence)
                                && record.predecessor_revision == Some(local.revision)
                                && record.predecessor_checkpoint_digest
                                    == Some(local.checkpoint_digest) =>
                        {
                            true
                        }
                        Some(local) if local.checkpoint_sequence == record.checkpoint_sequence => {
                            return Err(ProviderIngestOutboxError::CheckpointFork);
                        }
                        Some(local) if local.checkpoint_sequence > record.checkpoint_sequence => {
                            return Err(ProviderIngestOutboxError::CheckpointRollback);
                        }
                        Some(_) => {
                            return Err(ProviderIngestOutboxError::CheckpointRollback);
                        }
                    };
                    (record, checkpoint, rewrite_cache)
                }
            };
        if rewrite_cache {
            let bytes = sealed_record.to_canonical_bytes(policy.checkpoint_max_bytes)?;
            write_local_checkpoint_atomic_bounded(&path, &bytes, record_max_bytes).map_err(
                |error| {
                    if error.committed {
                        ProviderIngestOutboxError::DurabilityUncertain
                    } else {
                        ProviderIngestOutboxError::Checkpoint(error.to_string())
                    }
                },
            )?;
        }
        writer_lock.validate_live(&path)?;
        authority.assert_identity()?;
        let aggregate_counts = checkpoint_counts(&checkpoint);
        Ok(Self {
            path: Some(Arc::new(path)),
            writer_lock: Some(writer_lock),
            checkpoint_authority: Some(authority),
            policy,
            state: Arc::new(Mutex::new(ProviderIngestOutboxState {
                checkpoint,
                sealed_record: Some(sealed_record),
                aggregate_counts,
                durability_failure: None,
            })),
        })
    }

    /// Return the validated policy.
    #[must_use]
    pub const fn policy(&self) -> ProviderIngestOutboxPolicyV1 {
        self.policy
    }

    /// Return the greatest finalized cursor durably observed by this outbox.
    pub fn finalized_cursor_high_water(
        &self,
    ) -> Result<Option<ProviderIngestFinalizedCursorV1>, ProviderIngestOutboxError> {
        let state = self.lock_state()?;
        Ok(
            validate_retained_finalized_snapshot(&state.checkpoint, None)?
                .map(|(cursor, _)| cursor),
        )
    }

    /// Return the finalized cursor and block time durably bound as one snapshot.
    pub fn finalized_snapshot_high_water(
        &self,
    ) -> Result<Option<(ProviderIngestFinalizedCursorV1, u64)>, ProviderIngestOutboxError> {
        let state = self.lock_state()?;
        validate_retained_finalized_snapshot(&state.checkpoint, None)
    }

    /// Durably advance one finalized cursor/time snapshot, rejecting regression,
    /// block substitution, or time equivocation for the same finalized block.
    pub fn observe_finalized_snapshot(
        &self,
        cursor: ProviderIngestFinalizedCursorV1,
        finalized_block_time_ms: u64,
    ) -> Result<(), ProviderIngestOutboxError> {
        cursor.validate()?;
        if finalized_block_time_ms == 0 {
            return Err(ProviderIngestOutboxError::InvalidFinalizedBlockTime);
        }
        let mut state = self.lock_state()?;
        if let Some((retained_cursor, retained_block_time_ms)) =
            validate_retained_finalized_snapshot(&state.checkpoint, None)?
        {
            validate_cursor_not_before(retained_cursor, cursor)?;
            if retained_cursor == cursor {
                return if retained_block_time_ms == finalized_block_time_ms {
                    Ok(())
                } else {
                    Err(ProviderIngestOutboxError::FinalizedSnapshotConflict)
                };
            }
            if finalized_block_time_ms <= retained_block_time_ms {
                return Err(ProviderIngestOutboxError::FinalizedSnapshotConflict);
            }
        }
        let mut candidate = state.checkpoint.clone();
        candidate.finalized_cursor_high_water = Some(cursor);
        candidate.finalized_block_time_ms_high_water = Some(finalized_block_time_ms);
        self.persist_candidate(&mut state, candidate)
    }

    /// Durably admit one immutable provider/order/manifest binding.
    pub fn enqueue(
        &self,
        authorization: FinalizedProviderIngestAuthorizationV1,
    ) -> Result<ProviderIngestEnqueueResultV1, ProviderIngestOutboxError> {
        authorization.validate()?;
        let job_id = authorization.job_id;
        let mut state = self.lock_state()?;
        if let Some(existing) = state
            .checkpoint
            .active
            .iter()
            .find(|entry| entry.authorization.job_id == job_id)
        {
            validate_replayed_authorization(&existing.authorization, &authorization)?;
            return Ok(ProviderIngestEnqueueResultV1::ExistingActive { job_id });
        }
        if let Some(existing) = state
            .checkpoint
            .terminal
            .iter()
            .find(|entry| entry.authorization.job_id == job_id)
        {
            validate_replayed_authorization(&existing.authorization, &authorization)?;
            return Ok(ProviderIngestEnqueueResultV1::ExistingTerminal { job_id });
        }
        if state
            .checkpoint
            .active
            .iter()
            .map(|entry| &entry.authorization)
            .chain(
                state
                    .checkpoint
                    .terminal
                    .iter()
                    .map(|entry| &entry.authorization),
            )
            .any(|existing| {
                existing.provider_id == authorization.provider_id
                    && existing.order_id == authorization.order_id
                    && !existing.same_binding(&authorization)
            })
        {
            return Err(ProviderIngestOutboxError::OrderBindingConflict);
        }

        let mut candidate = state.checkpoint.clone();
        prune_terminal_entries(
            &mut candidate,
            authorization.admission_finalized_cursor.height,
            self.policy,
        );
        if candidate.active.len() >= self.policy.max_active_entries {
            return Err(ProviderIngestOutboxError::CapacityExhausted);
        }
        let sequence = candidate.next_sequence;
        candidate.next_sequence = sequence
            .checked_add(1)
            .ok_or(ProviderIngestOutboxError::SequenceExhausted)?;
        candidate.active.push(StoredActiveProviderIngestV1 {
            sequence,
            authorization,
            source_attempts: 0,
            claim_generation: 0,
            state: StoredProviderIngestStateV1::PendingSource,
        });
        candidate.active.sort_by_key(|entry| entry.sequence);
        self.persist_candidate(&mut state, candidate)?;
        Ok(ProviderIngestEnqueueResultV1::Inserted { job_id })
    }

    /// Atomically claim the next eligible source job in admission sequence.
    pub fn claim_next_source(
        &self,
        owner: ProviderIngestClaimOwnerV1,
        now_ms: u64,
        observed_finalized_cursor: ProviderIngestFinalizedCursorV1,
    ) -> Result<Option<ProviderIngestSourceClaimV1>, ProviderIngestOutboxError> {
        observed_finalized_cursor.validate()?;
        let mut state = self.lock_state()?;
        let mut candidate = state.checkpoint.clone();
        let mut changed = prune_terminal_entries(
            &mut candidate,
            observed_finalized_cursor.height,
            self.policy,
        ) != 0;
        let mut position = 0;
        while position < candidate.active.len() {
            let eligibility = match &candidate.active[position].state {
                StoredProviderIngestStateV1::PendingSource => SourceEligibility::Eligible,
                StoredProviderIngestStateV1::RetryScheduled {
                    next_attempt_at_ms, ..
                } if now_ms >= *next_attempt_at_ms => SourceEligibility::Eligible,
                StoredProviderIngestStateV1::SourceClaimed {
                    lease_expires_at_ms,
                    ..
                } if now_ms >= *lease_expires_at_ms => SourceEligibility::ExpiredLease,
                StoredProviderIngestStateV1::RetryScheduled { .. }
                | StoredProviderIngestStateV1::SourceClaimed { .. }
                | StoredProviderIngestStateV1::LocalStored { .. } => SourceEligibility::Skip,
            };
            if eligibility == SourceEligibility::Skip {
                position += 1;
                continue;
            }
            validate_cursor_after_admission(
                &candidate.active[position].authorization,
                observed_finalized_cursor,
            )?;
            if eligibility == SourceEligibility::ExpiredLease {
                let attempts = increment_attempt(candidate.active[position].source_attempts)?;
                candidate.active[position].source_attempts = attempts;
                changed = true;
                if attempts >= self.policy.max_attempts {
                    move_active_to_dead_letter(
                        &mut candidate,
                        position,
                        attempts,
                        ProviderIngestDeadLetterReasonV1::RetryExhausted,
                        ProviderIngestFailureClassV1::LeaseExpired,
                        observed_finalized_cursor,
                        self.policy,
                    )?;
                    continue;
                }
            }
            let claim = install_source_claim(
                &mut candidate.active[position],
                owner,
                now_ms,
                self.policy.source_lease_ttl_ms,
            )?;
            self.persist_candidate(&mut state, candidate)?;
            return Ok(Some(claim));
        }
        if changed {
            self.persist_candidate(&mut state, candidate)?;
        }
        Ok(None)
    }

    /// Claim one exact source job, reclaiming an expired lease when bounded.
    pub fn claim_source(
        &self,
        job_id: [u8; 32],
        owner: ProviderIngestClaimOwnerV1,
        now_ms: u64,
        observed_finalized_cursor: ProviderIngestFinalizedCursorV1,
    ) -> Result<ProviderIngestSourceClaimV1, ProviderIngestOutboxError> {
        observed_finalized_cursor.validate()?;
        let mut state = self.lock_state()?;
        let mut candidate = state.checkpoint.clone();
        let position = active_position(&candidate, job_id)?;
        validate_cursor_after_admission(
            &candidate.active[position].authorization,
            observed_finalized_cursor,
        )?;
        let eligibility = match &candidate.active[position].state {
            StoredProviderIngestStateV1::PendingSource => ExactSourceEligibility::Eligible,
            StoredProviderIngestStateV1::RetryScheduled {
                next_attempt_at_ms, ..
            } if now_ms >= *next_attempt_at_ms => ExactSourceEligibility::Eligible,
            StoredProviderIngestStateV1::RetryScheduled { .. } => {
                ExactSourceEligibility::RetryNotDue
            }
            StoredProviderIngestStateV1::SourceClaimed {
                lease_expires_at_ms,
                ..
            } if now_ms >= *lease_expires_at_ms => ExactSourceEligibility::ExpiredLease,
            StoredProviderIngestStateV1::SourceClaimed { .. } => ExactSourceEligibility::LeaseHeld,
            StoredProviderIngestStateV1::LocalStored { .. } => ExactSourceEligibility::LocalStored,
        };
        match eligibility {
            ExactSourceEligibility::Eligible => {}
            ExactSourceEligibility::RetryNotDue => {
                return Err(ProviderIngestOutboxError::RetryNotDue);
            }
            ExactSourceEligibility::ExpiredLease => {
                let attempts = increment_attempt(candidate.active[position].source_attempts)?;
                candidate.active[position].source_attempts = attempts;
                if attempts >= self.policy.max_attempts {
                    move_active_to_dead_letter(
                        &mut candidate,
                        position,
                        attempts,
                        ProviderIngestDeadLetterReasonV1::RetryExhausted,
                        ProviderIngestFailureClassV1::LeaseExpired,
                        observed_finalized_cursor,
                        self.policy,
                    )?;
                    self.persist_candidate(&mut state, candidate)?;
                    return Err(ProviderIngestOutboxError::RetryExhausted);
                }
            }
            ExactSourceEligibility::LeaseHeld => {
                return Err(ProviderIngestOutboxError::LeaseAlreadyHeld);
            }
            ExactSourceEligibility::LocalStored => {
                return Err(ProviderIngestOutboxError::InvalidTransition);
            }
        }
        let claim = install_source_claim(
            &mut candidate.active[position],
            owner,
            now_ms,
            self.policy.source_lease_ttl_ms,
        )?;
        self.persist_candidate(&mut state, candidate)?;
        Ok(claim)
    }

    /// Renew one exact live source claim without changing its owner or generation.
    ///
    /// The returned claim replaces the caller's previous claim. Any transition
    /// attempted with the previous lease token is rejected.
    pub fn renew_source_claim(
        &self,
        claim: &ProviderIngestSourceClaimV1,
        now_ms: u64,
        observed_finalized_cursor: ProviderIngestFinalizedCursorV1,
    ) -> Result<ProviderIngestSourceClaimV1, ProviderIngestOutboxError> {
        observed_finalized_cursor.validate()?;
        let mut state = self.lock_state()?;
        let mut candidate = state.checkpoint.clone();
        let position = active_position(&candidate, claim.job_id)?;
        validate_cursor_after_admission(
            &candidate.active[position].authorization,
            observed_finalized_cursor,
        )?;
        validate_live_claim(&candidate.active[position], claim, now_ms)?;
        let requested_expiry = now_ms
            .checked_add(self.policy.source_lease_ttl_ms)
            .ok_or(ProviderIngestOutboxError::TimestampOverflow)?;
        let lease_expires_at_ms = requested_expiry.max(
            claim
                .lease_expires_at_ms
                .checked_add(1)
                .ok_or(ProviderIngestOutboxError::TimestampOverflow)?,
        );
        let lease_token = derive_lease_token(
            claim.job_id,
            claim.owner,
            claim.generation,
            lease_expires_at_ms,
        );
        candidate.active[position].state = StoredProviderIngestStateV1::SourceClaimed {
            owner: claim.owner,
            generation: claim.generation,
            lease_token,
            lease_expires_at_ms,
        };
        let renewed = ProviderIngestSourceClaimV1 {
            job_id: claim.job_id,
            owner: claim.owner,
            generation: claim.generation,
            lease_token,
            lease_expires_at_ms,
            authorization: claim.authorization.clone(),
        };
        self.persist_candidate(&mut state, candidate)?;
        Ok(renewed)
    }

    /// Persist a retryable source/storage failure under the exact live lease.
    pub fn schedule_source_retry(
        &self,
        claim: &ProviderIngestSourceClaimV1,
        now_ms: u64,
        observed_finalized_cursor: ProviderIngestFinalizedCursorV1,
        failure_class: ProviderIngestFailureClassV1,
    ) -> Result<ProviderIngestRetryOutcomeV1, ProviderIngestOutboxError> {
        if !failure_class.is_source_retryable() {
            return Err(ProviderIngestOutboxError::InvalidFailureClass);
        }
        observed_finalized_cursor.validate()?;
        let mut state = self.lock_state()?;
        let mut candidate = state.checkpoint.clone();
        let position = active_position(&candidate, claim.job_id)?;
        validate_cursor_after_admission(
            &candidate.active[position].authorization,
            observed_finalized_cursor,
        )?;
        validate_live_claim(&candidate.active[position], claim, now_ms)?;
        let attempts = increment_attempt(candidate.active[position].source_attempts)?;
        candidate.active[position].source_attempts = attempts;
        if attempts >= self.policy.max_attempts {
            move_active_to_dead_letter(
                &mut candidate,
                position,
                attempts,
                ProviderIngestDeadLetterReasonV1::RetryExhausted,
                failure_class,
                observed_finalized_cursor,
                self.policy,
            )?;
            self.persist_candidate(&mut state, candidate)?;
            return Ok(ProviderIngestRetryOutcomeV1::DeadLettered);
        }
        let next_attempt_at_ms = retry_at(now_ms, attempts, self.policy)?;
        candidate.active[position].state = StoredProviderIngestStateV1::RetryScheduled {
            next_attempt_at_ms,
            failure_class,
        };
        self.persist_candidate(&mut state, candidate)?;
        Ok(ProviderIngestRetryOutcomeV1::RetryScheduled {
            attempts,
            next_attempt_at_ms,
        })
    }

    /// Move a source claim to a permanent payload-free dead letter.
    pub fn dead_letter_source(
        &self,
        claim: &ProviderIngestSourceClaimV1,
        now_ms: u64,
        observed_finalized_cursor: ProviderIngestFinalizedCursorV1,
        reason: ProviderIngestDeadLetterReasonV1,
        failure_class: ProviderIngestFailureClassV1,
    ) -> Result<(), ProviderIngestOutboxError> {
        if !valid_permanent_failure_pair(reason, failure_class) {
            return Err(ProviderIngestOutboxError::InvalidTransition);
        }
        observed_finalized_cursor.validate()?;
        let mut state = self.lock_state()?;
        let mut candidate = state.checkpoint.clone();
        let position = active_position(&candidate, claim.job_id)?;
        validate_cursor_after_admission(
            &candidate.active[position].authorization,
            observed_finalized_cursor,
        )?;
        validate_live_claim(&candidate.active[position], claim, now_ms)?;
        let attempts = increment_attempt(candidate.active[position].source_attempts)?;
        move_active_to_dead_letter(
            &mut candidate,
            position,
            attempts,
            reason,
            failure_class,
            observed_finalized_cursor,
            self.policy,
        )?;
        self.persist_candidate(&mut state, candidate)
    }

    /// Record that exact verified bytes are present in local storage.
    pub fn mark_local_stored(
        &self,
        claim: &ProviderIngestSourceClaimV1,
        now_ms: u64,
        manifest_id: String,
    ) -> Result<(), ProviderIngestOutboxError> {
        let mut state = self.lock_state()?;
        let mut candidate = state.checkpoint.clone();
        let position = active_position(&candidate, claim.job_id)?;
        validate_manifest_id(&candidate.active[position].authorization, &manifest_id)?;
        if let StoredProviderIngestStateV1::LocalStored {
            manifest_id: existing,
            ..
        } = &candidate.active[position].state
        {
            return if existing == &manifest_id {
                Ok(())
            } else {
                Err(ProviderIngestOutboxError::InvalidManifestId)
            };
        }
        validate_live_claim(&candidate.active[position], claim, now_ms)?;
        candidate.active[position].state = StoredProviderIngestStateV1::LocalStored {
            manifest_id,
            completion: BoxedStoredCompletionDeliveryV1::new(StoredCompletionDeliveryV1::default()),
        };
        self.persist_candidate(&mut state, candidate)
    }

    /// Durably back off a failed fee quote or completion-payload construction.
    pub fn record_completion_preparation_failure(
        &self,
        job_id: [u8; 32],
        now_ms: u64,
        observed_finalized_cursor: ProviderIngestFinalizedCursorV1,
    ) -> Result<ProviderIngestRetryOutcomeV1, ProviderIngestOutboxError> {
        self.record_completion_ready_failure(
            job_id,
            now_ms,
            observed_finalized_cursor,
            ProviderIngestFailureClassV1::PayloadPreparationFailed,
            None,
        )
    }

    /// Durably back off unavailable or rejected governed signer resolution.
    pub fn record_completion_signer_resolution_failure(
        &self,
        job_id: [u8; 32],
        now_ms: u64,
        observed_finalized_cursor: ProviderIngestFinalizedCursorV1,
    ) -> Result<ProviderIngestRetryOutcomeV1, ProviderIngestOutboxError> {
        self.record_completion_ready_failure(
            job_id,
            now_ms,
            observed_finalized_cursor,
            ProviderIngestFailureClassV1::SignerUnavailable,
            None,
        )
    }

    /// Durably record a proved missing or revoked signer policy.
    ///
    /// When the same finalized owner previously used a governed policy, the
    /// next signing claim must carry a strict successor. A changed owner clears
    /// the prior owner's policy lineage before applying bounded backoff.
    pub(crate) fn record_completion_signer_policy_missing(
        &self,
        job_id: [u8; 32],
        current_provider_owner: &AccountId,
        now_ms: u64,
        observed_finalized_cursor: ProviderIngestFinalizedCursorV1,
    ) -> Result<ProviderIngestRetryOutcomeV1, ProviderIngestOutboxError> {
        self.record_completion_ready_failure(
            job_id,
            now_ms,
            observed_finalized_cursor,
            ProviderIngestFailureClassV1::SignerPolicyChanged,
            Some(current_provider_owner),
        )
    }

    fn record_completion_ready_failure(
        &self,
        job_id: [u8; 32],
        now_ms: u64,
        observed_finalized_cursor: ProviderIngestFinalizedCursorV1,
        failure_class: ProviderIngestFailureClassV1,
        missing_policy_owner: Option<&AccountId>,
    ) -> Result<ProviderIngestRetryOutcomeV1, ProviderIngestOutboxError> {
        if now_ms == 0 {
            return Err(ProviderIngestOutboxError::InvalidRuntimeTimestamp);
        }
        if !matches!(
            failure_class,
            ProviderIngestFailureClassV1::PayloadPreparationFailed
                | ProviderIngestFailureClassV1::SignerUnavailable
                | ProviderIngestFailureClassV1::SignerPolicyChanged
        ) || (failure_class == ProviderIngestFailureClassV1::SignerPolicyChanged)
            != missing_policy_owner.is_some()
        {
            return Err(ProviderIngestOutboxError::InvalidFailureClass);
        }
        observed_finalized_cursor.validate()?;
        let mut state = self.lock_state()?;
        let mut candidate = state.checkpoint.clone();
        if candidate.finalized_cursor_high_water != Some(observed_finalized_cursor) {
            return Err(ProviderIngestOutboxError::StaleFinalizedCursor);
        }
        let position = active_position(&candidate, job_id)?;
        validate_cursor_after_admission(
            &candidate.active[position].authorization,
            observed_finalized_cursor,
        )?;
        let attempts = {
            let completion = local_completion_mut(&mut candidate.active[position])?;
            if completion.state != StoredDeliveryStateV1::Ready {
                return Err(ProviderIngestOutboxError::InvalidTransition);
            }
            if let Some(current_owner) = missing_policy_owner {
                observe_finalized_completion_authority(
                    completion,
                    Some(current_owner),
                    ProviderIngestSignerPolicyObservationV1::Missing,
                    observed_finalized_cursor,
                )?;
                match completion.signer_policy_owner.as_ref() {
                    Some(retained_owner) if retained_owner == current_owner => {
                        if completion.signer_policy_floor.is_some() {
                            completion.signer_policy_successor_required = true;
                        }
                    }
                    Some(_) => {
                        completion.signer_policy_owner = Some(current_owner.clone());
                        completion.signer_policy_floor = None;
                        completion.signer_policy_successor_required = false;
                    }
                    None => {
                        completion.signer_policy_owner = Some(current_owner.clone());
                    }
                }
            }
            completion.attempts =
                consume_bounded_attempt(completion.attempts, self.policy.max_attempts)?;
            completion.attempts
        };
        if attempts >= self.policy.max_attempts {
            move_active_to_dead_letter(
                &mut candidate,
                position,
                attempts,
                ProviderIngestDeadLetterReasonV1::RetryExhausted,
                failure_class,
                observed_finalized_cursor,
                self.policy,
            )?;
            self.persist_candidate(&mut state, candidate)?;
            return Ok(ProviderIngestRetryOutcomeV1::DeadLettered);
        }
        let next_attempt_at_ms = retry_at(now_ms, attempts, self.policy)?;
        let completion = local_completion_mut(&mut candidate.active[position])?;
        completion.next_attempt_at_ms = next_attempt_at_ms;
        completion.last_failure_class = Some(failure_class);
        self.persist_candidate(&mut state, candidate)?;
        Ok(ProviderIngestRetryOutcomeV1::RetryScheduled {
            attempts,
            next_attempt_at_ms,
        })
    }

    /// Reconcile the finalized owner before resolving or constructing a new
    /// Ready-state completion.
    ///
    /// Policy lineages are scoped to one provider owner. A finalized owner
    /// change therefore clears the prior floor and revocation latch atomically;
    /// an unchanged owner is an idempotent no-op.
    pub(crate) fn reconcile_ready_completion_owner(
        &self,
        job_id: [u8; 32],
        current_provider_owner: &AccountId,
        observed_finalized_cursor: ProviderIngestFinalizedCursorV1,
    ) -> Result<bool, ProviderIngestOutboxError> {
        observed_finalized_cursor.validate()?;
        let mut state = self.lock_state()?;
        let mut candidate = state.checkpoint.clone();
        if candidate.finalized_cursor_high_water != Some(observed_finalized_cursor) {
            return Err(ProviderIngestOutboxError::StaleFinalizedCursor);
        }
        let position = active_position(&candidate, job_id)?;
        validate_cursor_after_admission(
            &candidate.active[position].authorization,
            observed_finalized_cursor,
        )?;
        let completion = local_completion_mut(&mut candidate.active[position])?;
        if completion.state != StoredDeliveryStateV1::Ready {
            return Err(ProviderIngestOutboxError::InvalidTransition);
        }
        let observation_changed = observe_finalized_completion_authority(
            completion,
            Some(current_provider_owner),
            ProviderIngestSignerPolicyObservationV1::NotChecked,
            observed_finalized_cursor,
        )?;
        let owner_changed = completion
            .signer_policy_owner
            .as_ref()
            .is_some_and(|owner| owner != current_provider_owner);
        if owner_changed {
            completion.signer_policy_owner = None;
            completion.signer_policy_floor = None;
            completion.signer_policy_successor_required = false;
            completion.next_attempt_at_ms = 0;
            completion.last_failure_class =
                Some(ProviderIngestFailureClassV1::ProviderOwnerChanged);
        }
        if observation_changed || owner_changed {
            self.persist_candidate(&mut state, candidate)?;
        }
        Ok(owner_changed)
    }

    /// Validate the exact active signer policy for a Ready entry before fee
    /// quoting or payload construction performs any work.
    pub(crate) fn validate_ready_completion_signer_policy(
        &self,
        job_id: [u8; 32],
        current_provider_owner: &AccountId,
        current_signer_policy: ProviderIngestCompletionSignerPolicyV1,
        observed_finalized_cursor: ProviderIngestFinalizedCursorV1,
    ) -> Result<(), ProviderIngestOutboxError> {
        validate_completion_signer_policy(current_signer_policy)?;
        observed_finalized_cursor.validate()?;
        let mut state = self.lock_state()?;
        let mut candidate = state.checkpoint.clone();
        if candidate.finalized_cursor_high_water != Some(observed_finalized_cursor) {
            return Err(ProviderIngestOutboxError::StaleFinalizedCursor);
        }
        let position = active_position(&candidate, job_id)?;
        validate_cursor_after_admission(
            &candidate.active[position].authorization,
            observed_finalized_cursor,
        )?;
        let completion = local_completion_mut(&mut candidate.active[position])?;
        if completion.state != StoredDeliveryStateV1::Ready
            || completion
                .signer_policy_owner
                .as_ref()
                .is_some_and(|owner| owner != current_provider_owner)
        {
            return Err(ProviderIngestOutboxError::InvalidTransition);
        }
        validate_signer_policy_progress(
            completion.signer_policy_floor,
            completion.signer_policy_successor_required,
            current_signer_policy,
        )?;
        let observation_changed = observe_finalized_completion_authority(
            completion,
            Some(current_provider_owner),
            ProviderIngestSignerPolicyObservationV1::Active(current_signer_policy),
            observed_finalized_cursor,
        )?;
        let lineage_changed = completion.signer_policy_owner.as_ref()
            != Some(current_provider_owner)
            || completion.signer_policy_floor != Some(current_signer_policy)
            || completion.signer_policy_successor_required;
        completion.signer_policy_owner = Some(current_provider_owner.clone());
        completion.signer_policy_floor = Some(current_signer_policy);
        completion.signer_policy_successor_required = false;
        if observation_changed || lineage_changed {
            self.persist_candidate(&mut state, candidate)?;
        }
        Ok(())
    }

    /// Durably claim a local-stored job for isolated completion signing.
    pub(crate) fn claim_completion_signing(
        &self,
        job_id: [u8; 32],
        context: ProviderIngestCompletionSigningContextV1,
        now_ms: u64,
    ) -> Result<ProviderIngestCompletionSigningClaimV1, ProviderIngestOutboxError> {
        if now_ms == 0 {
            return Err(ProviderIngestOutboxError::InvalidRuntimeTimestamp);
        }
        completion_signing_recover_at_ms(now_ms, self.policy)?;
        let mut state = self.lock_state()?;
        let mut candidate = state.checkpoint.clone();
        let finalized_cursor_high_water = candidate.finalized_cursor_high_water;
        let entry = find_active_mut(&mut candidate, job_id)?;
        validate_completion_signing_context(&entry.authorization, &context, self.policy)?;
        validate_cursor_after_admission(&entry.authorization, context.baseline_finalized_cursor)?;
        let completion = local_completion_mut(entry)?;
        if completion.state != StoredDeliveryStateV1::Ready {
            return Err(ProviderIngestOutboxError::InvalidTransition);
        }
        if finalized_cursor_high_water != Some(context.baseline_finalized_cursor) {
            return Err(ProviderIngestOutboxError::StaleFinalizedCursor);
        }
        if now_ms < completion.next_attempt_at_ms {
            return Err(ProviderIngestOutboxError::RetryNotDue);
        }
        if completion
            .signer_policy_owner
            .as_ref()
            .is_some_and(|owner| owner != &context.provider_owner)
        {
            return Err(ProviderIngestOutboxError::InvalidSigningContext);
        }
        validate_signer_policy_progress(
            completion.signer_policy_floor,
            completion.signer_policy_successor_required,
            context.signer_policy,
        )?;
        observe_finalized_completion_authority(
            completion,
            Some(&context.provider_owner),
            ProviderIngestSignerPolicyObservationV1::Active(context.signer_policy),
            context.baseline_finalized_cursor,
        )?;
        let generation = completion
            .signing_generation
            .checked_add(1)
            .ok_or(ProviderIngestOutboxError::SigningGenerationExhausted)?;
        completion.signing_generation = generation;
        completion.signing_claimed_at_ms = now_ms;
        completion.completion_epoch = Some(context.completion_epoch);
        completion.signer_policy_owner = Some(context.provider_owner.clone());
        completion.signer_policy_floor = Some(context.signer_policy);
        completion.signer_policy_successor_required = false;
        completion.signing_context = Some(context.clone());
        completion.last_failure_class = None;
        completion.next_attempt_at_ms = 0;
        durable::claim_for_signing(
            completion,
            finalized_cursor(context.baseline_finalized_cursor),
            self.policy.max_attempts,
        )?;
        let signing_token = derive_signing_token(job_id, generation, &context)?;
        let claim = ProviderIngestCompletionSigningClaimV1 {
            job_id,
            generation,
            signing_token,
            context,
        };
        self.persist_candidate(&mut state, candidate)?;
        Ok(claim)
    }

    /// Release a signer-only claim and durably apply bounded backoff.
    pub(crate) fn release_completion_signing(
        &self,
        claim: &ProviderIngestCompletionSigningClaimV1,
        now_ms: u64,
        observed_finalized_cursor: ProviderIngestFinalizedCursorV1,
    ) -> Result<ProviderIngestRetryOutcomeV1, ProviderIngestOutboxError> {
        observed_finalized_cursor.validate()?;
        let mut state = self.lock_state()?;
        let mut candidate = state.checkpoint.clone();
        let position = active_position(&candidate, claim.job_id)?;
        validate_cursor_after_admission(
            &candidate.active[position].authorization,
            observed_finalized_cursor,
        )?;
        let attempts = {
            let completion = local_completion_mut(&mut candidate.active[position])?;
            validate_signing_claim(completion, claim)?;
            durable::release_signing_claim(completion)?;
            completion.completion_epoch = None;
            completion.signing_context = None;
            completion.transaction_hash = None;
            completion.signing_claimed_at_ms = 0;
            completion.attempts =
                consume_bounded_attempt(completion.attempts, self.policy.max_attempts)?;
            completion.attempts
        };
        if attempts >= self.policy.max_attempts {
            move_active_to_dead_letter(
                &mut candidate,
                position,
                attempts,
                ProviderIngestDeadLetterReasonV1::RetryExhausted,
                ProviderIngestFailureClassV1::SignerUnavailable,
                observed_finalized_cursor,
                self.policy,
            )?;
            self.persist_candidate(&mut state, candidate)?;
            return Ok(ProviderIngestRetryOutcomeV1::DeadLettered);
        }
        let next_attempt_at_ms = retry_at(now_ms, attempts, self.policy)?;
        let completion = local_completion_mut(&mut candidate.active[position])?;
        completion.next_attempt_at_ms = next_attempt_at_ms;
        completion.last_failure_class = Some(ProviderIngestFailureClassV1::SignerUnavailable);
        self.persist_candidate(&mut state, candidate)?;
        Ok(ProviderIngestRetryOutcomeV1::RetryScheduled {
            attempts,
            next_attempt_at_ms,
        })
    }

    /// Invalidate completion material prepared by a superseded provider owner
    /// or governed signer policy.
    ///
    /// `current_provider_owner` is `None` when finalized state no longer has an
    /// owner for the provider. `current_signer_policy` distinguishes a policy
    /// that was not queried from a proved revocation and an exact active
    /// policy. `observed_finalized_cursor` must be strictly newer than the
    /// retained preparation baseline when ownership or signer policy differs
    /// or is absent. Only signer-owned or provably unexposed signed material may
    /// be discarded. Ambiguous, submitted, and previously exposed signed bytes
    /// remain retained for exact-hash reconciliation. A signing-only claim
    /// consumes one attempt here; signed states have already consumed their
    /// current attempt. Matching authority, an exposed entry, or a ready entry
    /// without signing context is an idempotent no-op.
    #[allow(clippy::too_many_lines)]
    pub(crate) fn invalidate_stale_completion_authority(
        &self,
        job_id: [u8; 32],
        current_provider_owner: Option<&AccountId>,
        current_signer_policy: ProviderIngestSignerPolicyObservationV1,
        now_ms: u64,
        observed_finalized_cursor: ProviderIngestFinalizedCursorV1,
    ) -> Result<Option<ProviderIngestRetryOutcomeV1>, ProviderIngestOutboxError> {
        if now_ms == 0 {
            return Err(ProviderIngestOutboxError::InvalidRuntimeTimestamp);
        }
        observed_finalized_cursor.validate()?;
        let mut state = self.lock_state()?;
        let mut candidate = state.checkpoint.clone();
        if candidate.finalized_cursor_high_water != Some(observed_finalized_cursor) {
            return Err(ProviderIngestOutboxError::StaleFinalizedCursor);
        }
        let position = active_position(&candidate, job_id)?;
        validate_cursor_after_admission(
            &candidate.active[position].authorization,
            observed_finalized_cursor,
        )?;
        let completion = local_completion_mut(&mut candidate.active[position])?;
        let Some(signing_context) = completion.signing_context.clone() else {
            return Ok(None);
        };
        let authority_observation_changed = observe_finalized_completion_authority(
            completion,
            current_provider_owner,
            current_signer_policy,
            observed_finalized_cursor,
        )?;
        let owner_matches = current_provider_owner == Some(&signing_context.provider_owner);
        let policy_matches = match current_signer_policy {
            ProviderIngestSignerPolicyObservationV1::NotChecked => true,
            ProviderIngestSignerPolicyObservationV1::Missing => false,
            ProviderIngestSignerPolicyObservationV1::Active(policy) => {
                validate_completion_signer_policy(policy)?;
                policy == signing_context.signer_policy
            }
        };
        if owner_matches && policy_matches {
            match current_signer_policy {
                ProviderIngestSignerPolicyObservationV1::NotChecked => {
                    if authority_observation_changed {
                        self.persist_candidate(&mut state, candidate)?;
                    }
                    return Ok(None);
                }
                ProviderIngestSignerPolicyObservationV1::Active(policy)
                    if completion.signer_policy_owner.as_ref()
                        == Some(&signing_context.provider_owner)
                        && completion.signer_policy_floor == Some(policy)
                        && !completion.signer_policy_successor_required =>
                {
                    if authority_observation_changed {
                        self.persist_candidate(&mut state, candidate)?;
                    }
                    return Ok(None);
                }
                ProviderIngestSignerPolicyObservationV1::Active(_)
                | ProviderIngestSignerPolicyObservationV1::Missing => {}
            }
        }
        validate_cursor_after_baseline(completion, observed_finalized_cursor)?;
        if matches!(
            completion.state,
            StoredDeliveryStateV1::Ambiguous | StoredDeliveryStateV1::Submitted
        ) || (completion.state == StoredDeliveryStateV1::Signed && completion.ever_exposed)
        {
            let retained = (
                completion.signer_policy_owner.clone(),
                completion.signer_policy_floor,
                completion.signer_policy_successor_required,
            );
            match current_provider_owner {
                None => {
                    completion.signer_policy_owner = None;
                    completion.signer_policy_floor = None;
                    completion.signer_policy_successor_required = false;
                }
                Some(owner) if owner == &signing_context.provider_owner => {
                    match current_signer_policy {
                        ProviderIngestSignerPolicyObservationV1::NotChecked => {}
                        ProviderIngestSignerPolicyObservationV1::Missing => {
                            let floor = if completion.signer_policy_owner.as_ref() == Some(owner) {
                                completion
                                    .signer_policy_floor
                                    .or(Some(signing_context.signer_policy))
                            } else {
                                Some(signing_context.signer_policy)
                            };
                            completion.signer_policy_owner = Some(owner.clone());
                            completion.signer_policy_floor = floor;
                            completion.signer_policy_successor_required = true;
                        }
                        ProviderIngestSignerPolicyObservationV1::Active(policy) => {
                            let same_latched_owner =
                                completion.signer_policy_owner.as_ref() == Some(owner);
                            validate_signer_policy_progress(
                                same_latched_owner
                                    .then_some(completion.signer_policy_floor)
                                    .flatten(),
                                same_latched_owner && completion.signer_policy_successor_required,
                                policy,
                            )?;
                            completion.signer_policy_owner = Some(owner.clone());
                            completion.signer_policy_floor = Some(policy);
                            completion.signer_policy_successor_required = false;
                        }
                    }
                }
                Some(owner) => match current_signer_policy {
                    ProviderIngestSignerPolicyObservationV1::Active(policy) => {
                        let same_latched_owner =
                            completion.signer_policy_owner.as_ref() == Some(owner);
                        validate_signer_policy_progress(
                            same_latched_owner
                                .then_some(completion.signer_policy_floor)
                                .flatten(),
                            same_latched_owner && completion.signer_policy_successor_required,
                            policy,
                        )?;
                        completion.signer_policy_owner = Some(owner.clone());
                        completion.signer_policy_floor = Some(policy);
                        completion.signer_policy_successor_required = false;
                    }
                    ProviderIngestSignerPolicyObservationV1::Missing => {
                        let same_latched_owner =
                            completion.signer_policy_owner.as_ref() == Some(owner);
                        if !same_latched_owner {
                            completion.signer_policy_owner = Some(owner.clone());
                            completion.signer_policy_floor = None;
                        }
                        completion.signer_policy_successor_required =
                            same_latched_owner && completion.signer_policy_floor.is_some();
                    }
                    ProviderIngestSignerPolicyObservationV1::NotChecked
                        if completion.signer_policy_owner.as_ref() == Some(owner) => {}
                    ProviderIngestSignerPolicyObservationV1::NotChecked => {
                        completion.signer_policy_owner = Some(owner.clone());
                        completion.signer_policy_floor = None;
                        completion.signer_policy_successor_required = false;
                    }
                },
            }
            if authority_observation_changed
                || retained
                    != (
                        completion.signer_policy_owner.clone(),
                        completion.signer_policy_floor,
                        completion.signer_policy_successor_required,
                    )
            {
                self.persist_candidate(&mut state, candidate)?;
            }
            return Ok(None);
        }
        let failure_class = if owner_matches {
            ProviderIngestFailureClassV1::SignerPolicyChanged
        } else {
            ProviderIngestFailureClassV1::ProviderOwnerChanged
        };
        let (next_signer_policy_floor, signer_policy_successor_required) = if owner_matches {
            match current_signer_policy {
                ProviderIngestSignerPolicyObservationV1::Active(policy) => {
                    validate_signer_policy_progress(
                        Some(signing_context.signer_policy),
                        true,
                        policy,
                    )?;
                    (Some(policy), false)
                }
                ProviderIngestSignerPolicyObservationV1::Missing => {
                    (Some(signing_context.signer_policy), true)
                }
                ProviderIngestSignerPolicyObservationV1::NotChecked => {
                    return Err(ProviderIngestOutboxError::InvalidCheckpoint);
                }
            }
        } else {
            (None, false)
        };

        let attempts = match completion.state {
            StoredDeliveryStateV1::Signing => {
                durable::release_signing_claim(completion)?;
                completion.attempts =
                    consume_bounded_attempt(completion.attempts, self.policy.max_attempts)?;
                completion.attempts
            }
            StoredDeliveryStateV1::Signed => {
                let attempts = completion.attempts;
                let _ = durable::mark_transaction_rejected(completion, self.policy.max_attempts);
                attempts
            }
            StoredDeliveryStateV1::Ready
            | StoredDeliveryStateV1::Ambiguous
            | StoredDeliveryStateV1::Submitted => {
                return Err(ProviderIngestOutboxError::InvalidCheckpoint);
            }
        };
        clear_completion_signing_material(completion);
        completion.signer_policy_owner = if owner_matches {
            current_provider_owner.cloned()
        } else {
            None
        };
        completion.signer_policy_floor = next_signer_policy_floor;
        completion.signer_policy_successor_required = signer_policy_successor_required;

        if attempts >= self.policy.max_attempts {
            move_active_to_dead_letter(
                &mut candidate,
                position,
                attempts,
                ProviderIngestDeadLetterReasonV1::RetryExhausted,
                failure_class,
                observed_finalized_cursor,
                self.policy,
            )?;
            self.persist_candidate(&mut state, candidate)?;
            return Ok(Some(ProviderIngestRetryOutcomeV1::DeadLettered));
        }
        let next_attempt_at_ms = retry_at(now_ms, attempts, self.policy)?;
        let completion = local_completion_mut(&mut candidate.active[position])?;
        completion.next_attempt_at_ms = next_attempt_at_ms;
        completion.last_failure_class = Some(failure_class);
        self.persist_candidate(&mut state, candidate)?;
        Ok(Some(ProviderIngestRetryOutcomeV1::RetryScheduled {
            attempts,
            next_attempt_at_ms,
        }))
    }

    /// Recover signer-only claims whose bounded in-process lease elapsed.
    ///
    /// This is safe after a worker task is aborted because signer-only claims
    /// cannot submit. A live claim remains protected until twice the source
    /// lease TTL, which is longer than the default resolver-plus-signer budget.
    pub fn recover_expired_completion_signing(
        &self,
        now_ms: u64,
        observed_finalized_cursor: ProviderIngestFinalizedCursorV1,
    ) -> Result<usize, ProviderIngestOutboxError> {
        if now_ms == 0 {
            return Err(ProviderIngestOutboxError::InvalidRuntimeTimestamp);
        }
        observed_finalized_cursor.validate()?;
        let mut state = self.lock_state()?;
        let mut candidate = state.checkpoint.clone();
        let mut recovered = 0usize;
        let mut position = 0usize;
        while position < candidate.active.len() {
            let recover_at_ms = match &candidate.active[position].state {
                StoredProviderIngestStateV1::LocalStored { completion, .. }
                    if completion.state == StoredDeliveryStateV1::Signing =>
                {
                    completion_signing_recover_at_ms(completion.signing_claimed_at_ms, self.policy)?
                }
                StoredProviderIngestStateV1::PendingSource
                | StoredProviderIngestStateV1::SourceClaimed { .. }
                | StoredProviderIngestStateV1::RetryScheduled { .. }
                | StoredProviderIngestStateV1::LocalStored { .. } => {
                    position += 1;
                    continue;
                }
            };
            if now_ms < recover_at_ms {
                position += 1;
                continue;
            }
            validate_cursor_after_admission(
                &candidate.active[position].authorization,
                observed_finalized_cursor,
            )?;
            let attempts = {
                let completion = local_completion_mut(&mut candidate.active[position])?;
                if !durable::recover_interrupted_signing(completion) {
                    return Err(ProviderIngestOutboxError::InvalidTransition);
                }
                completion.completion_epoch = None;
                completion.signing_context = None;
                completion.transaction_hash = None;
                completion.ever_exposed = false;
                normalize_signer_policy_lineage(completion);
                completion.signing_claimed_at_ms = 0;
                completion.attempts =
                    consume_bounded_attempt(completion.attempts, self.policy.max_attempts)?;
                completion.attempts
            };
            recovered = recovered.saturating_add(1);
            if attempts >= self.policy.max_attempts {
                move_active_to_dead_letter(
                    &mut candidate,
                    position,
                    attempts,
                    ProviderIngestDeadLetterReasonV1::RetryExhausted,
                    ProviderIngestFailureClassV1::SignerUnavailable,
                    observed_finalized_cursor,
                    self.policy,
                )?;
                continue;
            }
            let next_attempt_at_ms = retry_at(now_ms, attempts, self.policy)?;
            let completion = local_completion_mut(&mut candidate.active[position])?;
            completion.next_attempt_at_ms = next_attempt_at_ms;
            completion.last_failure_class = Some(ProviderIngestFailureClassV1::SignerUnavailable);
            position += 1;
        }
        if recovered != 0 {
            self.persist_candidate(&mut state, candidate)?;
        }
        Ok(recovered)
    }

    /// Persist the exact provider-specific signed completion transaction.
    pub fn store_completion_transaction(
        &self,
        claim: &ProviderIngestCompletionSigningClaimV1,
        transaction: SignedTransaction,
    ) -> Result<[u8; 32], ProviderIngestOutboxError> {
        let mut state = self.lock_state()?;
        let mut candidate = state.checkpoint.clone();
        let entry = find_active_mut(&mut candidate, claim.job_id)?;
        let authorization = entry.authorization.clone();
        let completion = local_completion_mut(entry)?;
        validate_signing_claim(completion, claim)?;
        let transaction_hash = validate_completion_transaction(
            &authorization,
            &claim.context,
            &transaction,
            self.policy,
        )?;
        durable::store_signed_transaction(completion, transaction)?;
        completion.signing_claimed_at_ms = 0;
        completion.transaction_hash = Some(transaction_hash);
        completion.next_attempt_at_ms = 0;
        completion.last_failure_class = None;
        self.persist_candidate(&mut state, candidate)?;
        Ok(transaction_hash)
    }

    /// Read exact bytes for preflight only when their retained signing context
    /// still matches the current finalized owner and governed signer policy.
    ///
    /// The exposure transition repeats these checks atomically after preflight
    /// so authority changes during an async queue preparation remain fail-closed.
    pub(crate) fn completion_transaction_for_authorized_preflight(
        &self,
        job_id: [u8; 32],
        current_provider_owner: &AccountId,
        current_signer_policy: ProviderIngestCompletionSignerPolicyV1,
        checked_finalized_cursor: ProviderIngestFinalizedCursorV1,
        now_ms: u64,
    ) -> Result<ProviderIngestCompletionSubmissionV1, ProviderIngestOutboxError> {
        if now_ms == 0 {
            return Err(ProviderIngestOutboxError::InvalidRuntimeTimestamp);
        }
        validate_completion_signer_policy(current_signer_policy)?;
        checked_finalized_cursor.validate()?;
        let state = self.lock_state()?;
        if state.checkpoint.finalized_cursor_high_water != Some(checked_finalized_cursor) {
            return Err(ProviderIngestOutboxError::StaleFinalizedCursor);
        }
        let entry = state
            .checkpoint
            .active
            .iter()
            .find(|entry| entry.authorization.job_id == job_id)
            .ok_or(ProviderIngestOutboxError::UnknownJob)?;
        validate_cursor_after_admission(&entry.authorization, checked_finalized_cursor)?;
        let StoredProviderIngestStateV1::LocalStored { completion, .. } = &entry.state else {
            return Err(ProviderIngestOutboxError::InvalidTransition);
        };
        validate_completion_submission_authority(
            completion,
            current_provider_owner,
            current_signer_policy,
            checked_finalized_cursor,
        )?;
        if now_ms < completion.next_attempt_at_ms {
            return Err(ProviderIngestOutboxError::RetryNotDue);
        }
        let transaction_hash = completion
            .transaction_hash
            .ok_or(ProviderIngestOutboxError::InvalidCheckpoint)?;
        let signed_transaction = completion
            .signed_transaction
            .clone()
            .ok_or(ProviderIngestOutboxError::InvalidCheckpoint)?;
        Ok(ProviderIngestCompletionSubmissionV1 {
            job_id,
            transaction_hash,
            signed_transaction,
        })
    }

    /// Durably back off an ingress preflight that failed before exposure.
    pub(crate) fn mark_completion_preflight_unavailable(
        &self,
        job_id: [u8; 32],
        expected_transaction_hash: [u8; 32],
        now_ms: u64,
        observed_finalized_cursor: ProviderIngestFinalizedCursorV1,
    ) -> Result<ProviderIngestRetryOutcomeV1, ProviderIngestOutboxError> {
        if now_ms == 0 {
            return Err(ProviderIngestOutboxError::InvalidRuntimeTimestamp);
        }
        observed_finalized_cursor.validate()?;
        let mut state = self.lock_state()?;
        let mut candidate = state.checkpoint.clone();
        if candidate.finalized_cursor_high_water != Some(observed_finalized_cursor) {
            return Err(ProviderIngestOutboxError::StaleFinalizedCursor);
        }
        let position = active_position(&candidate, job_id)?;
        validate_cursor_after_admission(
            &candidate.active[position].authorization,
            observed_finalized_cursor,
        )?;
        let attempts = {
            let completion = local_completion_mut(&mut candidate.active[position])?;
            require_transaction_hash(completion, expected_transaction_hash)?;
            if completion.state != StoredDeliveryStateV1::Signed {
                return Err(ProviderIngestOutboxError::InvalidTransition);
            }
            completion.attempts =
                consume_bounded_attempt(completion.attempts, self.policy.max_attempts)?;
            completion.attempts
        };
        if attempts >= self.policy.max_attempts {
            move_active_to_dead_letter(
                &mut candidate,
                position,
                attempts,
                ProviderIngestDeadLetterReasonV1::RetryExhausted,
                ProviderIngestFailureClassV1::SubmissionUnavailable,
                observed_finalized_cursor,
                self.policy,
            )?;
            self.persist_candidate(&mut state, candidate)?;
            return Ok(ProviderIngestRetryOutcomeV1::DeadLettered);
        }
        let next_attempt_at_ms = retry_at(now_ms, attempts, self.policy)?;
        let completion = local_completion_mut(&mut candidate.active[position])?;
        completion.next_attempt_at_ms = next_attempt_at_ms;
        completion.last_failure_class = Some(ProviderIngestFailureClassV1::SubmissionUnavailable);
        self.persist_candidate(&mut state, candidate)?;
        Ok(ProviderIngestRetryOutcomeV1::RetryScheduled {
            attempts,
            next_attempt_at_ms,
        })
    }

    /// Handle terminal rejection in queue preflight.
    ///
    /// Never-exposed bytes may be discarded and re-signed. Bytes exposed by an
    /// earlier attempt remain quarantined under their exact hash and receive
    /// bounded backoff instead.
    pub(crate) fn mark_completion_preflight_rejected(
        &self,
        job_id: [u8; 32],
        expected_transaction_hash: [u8; 32],
        now_ms: u64,
        observed_finalized_cursor: ProviderIngestFinalizedCursorV1,
    ) -> Result<ProviderIngestRetryOutcomeV1, ProviderIngestOutboxError> {
        if now_ms == 0 {
            return Err(ProviderIngestOutboxError::InvalidRuntimeTimestamp);
        }
        observed_finalized_cursor.validate()?;
        let mut state = self.lock_state()?;
        let mut candidate = state.checkpoint.clone();
        if candidate.finalized_cursor_high_water != Some(observed_finalized_cursor) {
            return Err(ProviderIngestOutboxError::StaleFinalizedCursor);
        }
        let position = active_position(&candidate, job_id)?;
        validate_cursor_after_admission(
            &candidate.active[position].authorization,
            observed_finalized_cursor,
        )?;
        let attempts = {
            let completion = local_completion_mut(&mut candidate.active[position])?;
            require_transaction_hash(completion, expected_transaction_hash)?;
            if completion.state != StoredDeliveryStateV1::Signed {
                return Err(ProviderIngestOutboxError::InvalidTransition);
            }
            if completion.ever_exposed {
                completion.attempts =
                    consume_bounded_attempt(completion.attempts, self.policy.max_attempts)?;
                completion.attempts
            } else {
                let attempts = completion.attempts;
                if durable::mark_transaction_rejected(completion, self.policy.max_attempts)
                    == RetryBoundOutcome::Pending
                {
                    completion.completion_epoch = None;
                    completion.signing_context = None;
                    completion.transaction_hash = None;
                    completion.ever_exposed = false;
                    normalize_signer_policy_lineage(completion);
                }
                attempts
            }
        };
        if attempts >= self.policy.max_attempts {
            move_active_to_dead_letter(
                &mut candidate,
                position,
                attempts,
                ProviderIngestDeadLetterReasonV1::RetryExhausted,
                ProviderIngestFailureClassV1::TransactionRejected,
                observed_finalized_cursor,
                self.policy,
            )?;
            self.persist_candidate(&mut state, candidate)?;
            return Ok(ProviderIngestRetryOutcomeV1::DeadLettered);
        }
        let next_attempt_at_ms = retry_at(now_ms, attempts, self.policy)?;
        let completion = local_completion_mut(&mut candidate.active[position])?;
        completion.next_attempt_at_ms = next_attempt_at_ms;
        completion.last_failure_class = Some(ProviderIngestFailureClassV1::TransactionRejected);
        self.persist_candidate(&mut state, candidate)?;
        Ok(ProviderIngestRetryOutcomeV1::RetryScheduled {
            attempts,
            next_attempt_at_ms,
        })
    }

    /// Atomically authorize current finalized signing authority and enter the
    /// ambiguous crash state before exposing exact bytes to a queue.
    pub(crate) fn authorize_and_begin_completion_submission(
        &self,
        job_id: [u8; 32],
        expected_transaction_hash: [u8; 32],
        current_provider_owner: &AccountId,
        current_signer_policy: ProviderIngestCompletionSignerPolicyV1,
        checked_finalized_cursor: ProviderIngestFinalizedCursorV1,
        now_ms: u64,
    ) -> Result<ProviderIngestCompletionSubmissionV1, ProviderIngestOutboxError> {
        if now_ms == 0 {
            return Err(ProviderIngestOutboxError::InvalidRuntimeTimestamp);
        }
        validate_completion_signer_policy(current_signer_policy)?;
        checked_finalized_cursor.validate()?;
        let mut state = self.lock_state()?;
        let mut candidate = state.checkpoint.clone();
        if candidate.finalized_cursor_high_water != Some(checked_finalized_cursor) {
            return Err(ProviderIngestOutboxError::StaleFinalizedCursor);
        }
        let entry = find_active_mut(&mut candidate, job_id)?;
        validate_cursor_after_admission(&entry.authorization, checked_finalized_cursor)?;
        let completion = local_completion_mut(entry)?;
        require_transaction_hash(completion, expected_transaction_hash)?;
        validate_completion_submission_authority(
            completion,
            current_provider_owner,
            current_signer_policy,
            checked_finalized_cursor,
        )?;
        if now_ms < completion.next_attempt_at_ms {
            return Err(ProviderIngestOutboxError::RetryNotDue);
        }
        let signed_transaction = durable::begin_submission(completion)?;
        completion.ever_exposed = true;
        completion.next_attempt_at_ms = 0;
        completion.last_failure_class = None;
        self.persist_candidate(&mut state, candidate)?;
        Ok(ProviderIngestCompletionSubmissionV1 {
            job_id,
            transaction_hash: expected_transaction_hash,
            signed_transaction,
        })
    }

    /// Record that the exact transaction is known pending or applied.
    pub(crate) fn mark_completion_submitted(
        &self,
        job_id: [u8; 32],
        expected_transaction_hash: [u8; 32],
    ) -> Result<(), ProviderIngestOutboxError> {
        let mut state = self.lock_state()?;
        let mut candidate = state.checkpoint.clone();
        let completion = local_completion_mut(find_active_mut(&mut candidate, job_id)?)?;
        require_transaction_hash(completion, expected_transaction_hash)?;
        if completion.state == StoredDeliveryStateV1::Submitted {
            return Ok(());
        }
        durable::mark_submitted(completion)?;
        self.persist_candidate(&mut state, candidate)
    }

    /// Retain an already-exposed exact transaction after observation proves it
    /// pending or committed at the transaction layer.
    pub(crate) fn mark_exposed_completion_observed(
        &self,
        job_id: [u8; 32],
        expected_transaction_hash: [u8; 32],
    ) -> Result<(), ProviderIngestOutboxError> {
        let mut state = self.lock_state()?;
        let mut candidate = state.checkpoint.clone();
        let completion = local_completion_mut(find_active_mut(&mut candidate, job_id)?)?;
        require_transaction_hash(completion, expected_transaction_hash)?;
        if completion.state == StoredDeliveryStateV1::Submitted {
            return Ok(());
        }
        match completion.state {
            StoredDeliveryStateV1::Ambiguous => {
                durable::mark_submitted(completion)?;
            }
            StoredDeliveryStateV1::Signed if completion.ever_exposed => {
                completion.state = StoredDeliveryStateV1::Submitted;
                completion.next_attempt_at_ms = 0;
                completion.last_failure_class = None;
            }
            StoredDeliveryStateV1::Ready
            | StoredDeliveryStateV1::Signing
            | StoredDeliveryStateV1::Signed => {
                return Err(ProviderIngestOutboxError::InvalidTransition);
            }
            StoredDeliveryStateV1::Submitted => return Ok(()),
        }
        self.persist_candidate(&mut state, candidate)
    }

    /// Discard a previously exposed signed transaction only after its signed
    /// TTL elapsed and a strictly newer finalized cursor still proves it
    /// absent. This is the safe rotation escape hatch for quarantined bytes.
    #[allow(clippy::too_many_lines)]
    pub(crate) fn expire_absent_exposed_completion(
        &self,
        request: ProviderIngestExposedCompletionExpiryV1<'_>,
    ) -> Result<Option<ProviderIngestRetryOutcomeV1>, ProviderIngestOutboxError> {
        let ProviderIngestExposedCompletionExpiryV1 {
            job_id,
            expected_transaction_hash,
            current_provider_owner,
            current_signer_policy,
            runtime_now_ms,
            finalized_block_time_ms,
            observed_finalized_cursor,
        } = request;
        if runtime_now_ms == 0 || finalized_block_time_ms == 0 {
            return Err(ProviderIngestOutboxError::InvalidRuntimeTimestamp);
        }
        observed_finalized_cursor.validate()?;
        let mut state = self.lock_state()?;
        let mut candidate = state.checkpoint.clone();
        if candidate.finalized_cursor_high_water != Some(observed_finalized_cursor) {
            return Err(ProviderIngestOutboxError::StaleFinalizedCursor);
        }
        if candidate.finalized_block_time_ms_high_water != Some(finalized_block_time_ms) {
            return Err(ProviderIngestOutboxError::FinalizedSnapshotConflict);
        }
        let position = active_position(&candidate, job_id)?;
        validate_cursor_after_admission(
            &candidate.active[position].authorization,
            observed_finalized_cursor,
        )?;
        let (attempts, next_signer_policy_owner, next_signer_policy_floor, successor_required) = {
            let completion = local_completion_mut(&mut candidate.active[position])?;
            require_transaction_hash(completion, expected_transaction_hash)?;
            if completion.state != StoredDeliveryStateV1::Signed || !completion.ever_exposed {
                return Err(ProviderIngestOutboxError::InvalidTransition);
            }
            validate_finalized_completion_authority_matches(
                completion,
                current_provider_owner,
                current_signer_policy,
                observed_finalized_cursor,
            )?;
            if observed_finalized_cursor.height <= completion.baseline_finalized_height {
                return Ok(None);
            }
            let transaction = completion
                .signed_transaction
                .as_ref()
                .ok_or(ProviderIngestOutboxError::InvalidCheckpoint)?;
            let creation_ms = u64::try_from(transaction.creation_time().as_millis())
                .map_err(|_| ProviderIngestOutboxError::TimestampOverflow)?;
            let ttl_ms = u64::try_from(
                transaction
                    .time_to_live()
                    .ok_or(ProviderIngestOutboxError::InvalidCheckpoint)?
                    .as_millis(),
            )
            .map_err(|_| ProviderIngestOutboxError::TimestampOverflow)?;
            let expires_at_ms = creation_ms
                .checked_add(ttl_ms)
                .ok_or(ProviderIngestOutboxError::TimestampOverflow)?;
            if finalized_block_time_ms <= expires_at_ms {
                return Ok(None);
            }
            let context = completion
                .signing_context
                .as_ref()
                .ok_or(ProviderIngestOutboxError::InvalidCheckpoint)?
                .clone();
            let (next_owner, next_floor, successor_required) = match current_provider_owner {
                None => (None, None, false),
                Some(owner) => {
                    let same_latched_owner = completion.signer_policy_owner.as_ref() == Some(owner);
                    match current_signer_policy {
                        ProviderIngestSignerPolicyObservationV1::Active(policy) => {
                            validate_signer_policy_progress(
                                if same_latched_owner {
                                    completion.signer_policy_floor
                                } else {
                                    None
                                },
                                same_latched_owner && completion.signer_policy_successor_required,
                                policy,
                            )?;
                            (Some(owner.clone()), Some(policy), false)
                        }
                        ProviderIngestSignerPolicyObservationV1::Missing => {
                            let floor = if same_latched_owner {
                                completion.signer_policy_floor
                            } else if owner == &context.provider_owner {
                                Some(context.signer_policy)
                            } else {
                                None
                            };
                            (floor.map(|_| owner.clone()), floor, floor.is_some())
                        }
                        ProviderIngestSignerPolicyObservationV1::NotChecked => {
                            return Err(ProviderIngestOutboxError::InvalidCheckpoint);
                        }
                    }
                }
            };
            let attempts = completion.attempts;
            if durable::mark_transaction_rejected(completion, self.policy.max_attempts)
                == RetryBoundOutcome::Pending
            {
                completion.completion_epoch = None;
                completion.signing_context = None;
                completion.transaction_hash = None;
                completion.ever_exposed = false;
                normalize_signer_policy_lineage(completion);
            }
            (attempts, next_owner, next_floor, successor_required)
        };
        if attempts >= self.policy.max_attempts {
            move_active_to_dead_letter(
                &mut candidate,
                position,
                attempts,
                ProviderIngestDeadLetterReasonV1::RetryExhausted,
                ProviderIngestFailureClassV1::SignerPolicyChanged,
                observed_finalized_cursor,
                self.policy,
            )?;
            self.persist_candidate(&mut state, candidate)?;
            return Ok(Some(ProviderIngestRetryOutcomeV1::DeadLettered));
        }
        let next_attempt_at_ms = retry_at(runtime_now_ms, attempts, self.policy)?;
        let completion = local_completion_mut(&mut candidate.active[position])?;
        completion.signer_policy_owner = next_signer_policy_owner;
        completion.signer_policy_floor = next_signer_policy_floor;
        completion.signer_policy_successor_required = successor_required;
        completion.next_attempt_at_ms = next_attempt_at_ms;
        completion.last_failure_class = Some(ProviderIngestFailureClassV1::SignerPolicyChanged);
        self.persist_candidate(&mut state, candidate)?;
        Ok(Some(ProviderIngestRetryOutcomeV1::RetryScheduled {
            attempts,
            next_attempt_at_ms,
        }))
    }

    /// Record a failure proven to have occurred before queue admission.
    pub(crate) fn mark_completion_not_submitted(
        &self,
        job_id: [u8; 32],
        expected_transaction_hash: [u8; 32],
        now_ms: u64,
        observed_finalized_cursor: ProviderIngestFinalizedCursorV1,
    ) -> Result<ProviderIngestRetryOutcomeV1, ProviderIngestOutboxError> {
        if now_ms == 0 {
            return Err(ProviderIngestOutboxError::InvalidRuntimeTimestamp);
        }
        observed_finalized_cursor.validate()?;
        let mut state = self.lock_state()?;
        let mut candidate = state.checkpoint.clone();
        if candidate.finalized_cursor_high_water != Some(observed_finalized_cursor) {
            return Err(ProviderIngestOutboxError::StaleFinalizedCursor);
        }
        let position = active_position(&candidate, job_id)?;
        validate_cursor_after_admission(
            &candidate.active[position].authorization,
            observed_finalized_cursor,
        )?;
        let (attempts, exhausted) = {
            let completion = local_completion_mut(&mut candidate.active[position])?;
            require_transaction_hash(completion, expected_transaction_hash)?;
            durable::mark_not_submitted(completion)?;
            if completion.attempts >= self.policy.max_attempts {
                (completion.attempts, true)
            } else {
                completion.attempts = increment_attempt(completion.attempts)?;
                (completion.attempts, false)
            }
        };
        if exhausted {
            move_active_to_dead_letter(
                &mut candidate,
                position,
                attempts,
                ProviderIngestDeadLetterReasonV1::RetryExhausted,
                ProviderIngestFailureClassV1::SubmissionUnavailable,
                observed_finalized_cursor,
                self.policy,
            )?;
            self.persist_candidate(&mut state, candidate)?;
            return Ok(ProviderIngestRetryOutcomeV1::DeadLettered);
        }
        let next_attempt_at_ms = retry_at(now_ms, attempts, self.policy)?;
        let completion = local_completion_mut(&mut candidate.active[position])?;
        completion.next_attempt_at_ms = next_attempt_at_ms;
        completion.last_failure_class = Some(ProviderIngestFailureClassV1::SubmissionUnavailable);
        self.persist_candidate(&mut state, candidate)?;
        Ok(ProviderIngestRetryOutcomeV1::RetryScheduled {
            attempts,
            next_attempt_at_ms,
        })
    }

    /// Retry the same exact transaction only after finalized absence is proven.
    pub(crate) fn mark_completion_finalized_absent(
        &self,
        job_id: [u8; 32],
        expected_transaction_hash: [u8; 32],
        now_ms: u64,
        observed_finalized_cursor: ProviderIngestFinalizedCursorV1,
    ) -> Result<ProviderIngestRetryOutcomeV1, ProviderIngestOutboxError> {
        observed_finalized_cursor.validate()?;
        let mut state = self.lock_state()?;
        let mut candidate = state.checkpoint.clone();
        if candidate.finalized_cursor_high_water != Some(observed_finalized_cursor) {
            return Err(ProviderIngestOutboxError::StaleFinalizedCursor);
        }
        let position = active_position(&candidate, job_id)?;
        validate_cursor_after_admission(
            &candidate.active[position].authorization,
            observed_finalized_cursor,
        )?;
        let outcome = {
            let completion = local_completion_mut(&mut candidate.active[position])?;
            require_transaction_hash(completion, expected_transaction_hash)?;
            durable::mark_finalized_absent(
                completion,
                finalized_cursor(observed_finalized_cursor),
                self.policy.max_attempts,
            )?
        };
        if outcome == RetryBoundOutcome::Exhausted {
            let attempts = local_completion_mut(&mut candidate.active[position])?.attempts;
            move_active_to_dead_letter(
                &mut candidate,
                position,
                attempts,
                ProviderIngestDeadLetterReasonV1::RetryExhausted,
                ProviderIngestFailureClassV1::FinalizedAbsent,
                observed_finalized_cursor,
                self.policy,
            )?;
            self.persist_candidate(&mut state, candidate)?;
            return Ok(ProviderIngestRetryOutcomeV1::DeadLettered);
        }
        let attempts = local_completion_mut(&mut candidate.active[position])?.attempts;
        let next_attempt_at_ms = retry_at(now_ms, attempts, self.policy)?;
        let completion = local_completion_mut(&mut candidate.active[position])?;
        completion.next_attempt_at_ms = next_attempt_at_ms;
        completion.last_failure_class = Some(ProviderIngestFailureClassV1::FinalizedAbsent);
        self.persist_candidate(&mut state, candidate)?;
        Ok(ProviderIngestRetryOutcomeV1::RetryScheduled {
            attempts,
            next_attempt_at_ms,
        })
    }

    /// Re-sign after a terminal pipeline rejection, or dead-letter at the bound.
    ///
    /// The rejection cursor must exactly match a prior durable
    /// [`Self::observe_finalized_snapshot`] observation.
    pub(crate) fn mark_completion_transaction_rejected(
        &self,
        job_id: [u8; 32],
        expected_transaction_hash: [u8; 32],
        now_ms: u64,
        observed_finalized_cursor: ProviderIngestFinalizedCursorV1,
    ) -> Result<ProviderIngestRetryOutcomeV1, ProviderIngestOutboxError> {
        observed_finalized_cursor.validate()?;
        let mut state = self.lock_state()?;
        validate_retained_finalized_snapshot(&state.checkpoint, Some(observed_finalized_cursor))?;
        let mut candidate = state.checkpoint.clone();
        let position = active_position(&candidate, job_id)?;
        validate_cursor_after_admission(
            &candidate.active[position].authorization,
            observed_finalized_cursor,
        )?;
        let attempts = {
            let completion = local_completion_mut(&mut candidate.active[position])?;
            require_transaction_hash(completion, expected_transaction_hash)?;
            if !(matches!(
                completion.state,
                StoredDeliveryStateV1::Ambiguous | StoredDeliveryStateV1::Submitted
            ) || completion.state == StoredDeliveryStateV1::Signed && completion.ever_exposed)
            {
                return Err(ProviderIngestOutboxError::InvalidTransition);
            }
            let attempts = completion.attempts;
            if durable::mark_transaction_rejected(completion, self.policy.max_attempts)
                == RetryBoundOutcome::Pending
            {
                completion.completion_epoch = None;
                completion.signing_context = None;
                completion.transaction_hash = None;
                completion.ever_exposed = false;
                normalize_signer_policy_lineage(completion);
            }
            attempts
        };
        if attempts >= self.policy.max_attempts {
            move_active_to_dead_letter(
                &mut candidate,
                position,
                attempts,
                ProviderIngestDeadLetterReasonV1::RetryExhausted,
                ProviderIngestFailureClassV1::TransactionRejected,
                observed_finalized_cursor,
                self.policy,
            )?;
            self.persist_candidate(&mut state, candidate)?;
            return Ok(ProviderIngestRetryOutcomeV1::DeadLettered);
        }
        let next_attempt_at_ms = retry_at(now_ms, attempts, self.policy)?;
        let completion = local_completion_mut(&mut candidate.active[position])?;
        completion.next_attempt_at_ms = next_attempt_at_ms;
        completion.last_failure_class = Some(ProviderIngestFailureClassV1::TransactionRejected);
        self.persist_candidate(&mut state, candidate)?;
        Ok(ProviderIngestRetryOutcomeV1::RetryScheduled {
            attempts,
            next_attempt_at_ms,
        })
    }

    /// Mark this provider complete only after exact committed-state confirmation.
    ///
    /// The evidence cursor must exactly match a prior durable
    /// [`Self::observe_finalized_snapshot`] observation.
    #[allow(clippy::too_many_lines)]
    pub fn mark_finalized_complete(
        &self,
        job_id: [u8; 32],
        evidence: ProviderIngestFinalizedCompletionV1,
    ) -> Result<(), ProviderIngestOutboxError> {
        validate_finalized_completion_evidence(&evidence)?;
        let mut state = self.lock_state()?;
        validate_retained_finalized_snapshot(&state.checkpoint, Some(evidence.finalized_cursor))?;
        if let Some(position) = state
            .checkpoint
            .terminal
            .iter()
            .position(|entry| entry.authorization.job_id == job_id)
        {
            let existing = &state.checkpoint.terminal[position];
            validate_completion_binding(&existing.authorization, &evidence)?;
            validate_cursor_after_admission(&existing.authorization, evidence.finalized_cursor)?;
            match &existing.outcome {
                StoredProviderIngestTerminalOutcomeV1::FinalizedCompleted {
                    completion_epoch,
                    completed_by,
                    committed_transaction_hash,
                    finalized_cursor,
                    ..
                } => {
                    validate_cursor_not_before(*finalized_cursor, evidence.finalized_cursor)?;
                    if *completion_epoch != evidence.completion_epoch
                        || completed_by != &evidence.completed_by
                        || committed_hashes_conflict(
                            *committed_transaction_hash,
                            evidence.committed_transaction_hash,
                        )
                    {
                        return Err(ProviderIngestOutboxError::AlreadyTerminal);
                    }
                    if committed_transaction_hash.is_some()
                        || evidence.committed_transaction_hash.is_none()
                    {
                        return Ok(());
                    }
                    let mut candidate = state.checkpoint.clone();
                    let StoredProviderIngestTerminalOutcomeV1::FinalizedCompleted {
                        committed_transaction_hash,
                        ..
                    } = &mut candidate.terminal[position].outcome
                    else {
                        unreachable!("matched finalized completion above");
                    };
                    *committed_transaction_hash = evidence.committed_transaction_hash;
                    return self.persist_candidate(&mut state, candidate);
                }
                StoredProviderIngestTerminalOutcomeV1::Cancelled {
                    observed_finalized_cursor,
                    ..
                }
                | StoredProviderIngestTerminalOutcomeV1::DeadLetter {
                    observed_finalized_cursor,
                    ..
                } => {
                    validate_cursor_not_before(
                        *observed_finalized_cursor,
                        evidence.finalized_cursor,
                    )?;
                    let mut candidate = state.checkpoint.clone();
                    let terminal = &mut candidate.terminal[position];
                    terminal.outcome = StoredProviderIngestTerminalOutcomeV1::FinalizedCompleted {
                        manifest_id: None,
                        completion_epoch: evidence.completion_epoch,
                        completed_by: evidence.completed_by,
                        committed_transaction_hash: evidence.committed_transaction_hash,
                        finalized_cursor: evidence.finalized_cursor,
                    };
                    prune_terminal_entries(
                        &mut candidate,
                        evidence.finalized_cursor.height,
                        self.policy,
                    );
                    return self.persist_candidate(&mut state, candidate);
                }
            }
        }
        let mut candidate = state.checkpoint.clone();
        let position = active_position(&candidate, job_id)?;
        let authorization = &candidate.active[position].authorization;
        validate_cursor_after_admission(authorization, evidence.finalized_cursor)?;
        validate_completion_binding(authorization, &evidence)?;
        let manifest_id = match &candidate.active[position].state {
            StoredProviderIngestStateV1::LocalStored {
                manifest_id,
                completion,
            } => {
                if completion.baseline_finalized_height != 0 {
                    validate_cursor_after_baseline(completion, evidence.finalized_cursor)?;
                }
                Some(manifest_id.clone())
            }
            StoredProviderIngestStateV1::PendingSource
            | StoredProviderIngestStateV1::SourceClaimed { .. }
            | StoredProviderIngestStateV1::RetryScheduled { .. } => None,
        };
        prune_terminal_entries(
            &mut candidate,
            evidence.finalized_cursor.height,
            self.policy,
        );
        ensure_terminal_slot(&candidate, self.policy)?;
        let active = candidate.active.remove(position);
        candidate.terminal.push(StoredTerminalProviderIngestV1 {
            sequence: active.sequence,
            authorization: active.authorization,
            outcome: StoredProviderIngestTerminalOutcomeV1::FinalizedCompleted {
                manifest_id,
                completion_epoch: evidence.completion_epoch,
                completed_by: evidence.completed_by,
                committed_transaction_hash: evidence.committed_transaction_hash,
                finalized_cursor: evidence.finalized_cursor,
            },
        });
        candidate
            .terminal
            .sort_by_key(|entry| entry.authorization.job_id);
        self.persist_candidate(&mut state, candidate)
    }

    /// Reconcile finalized completion, including an absent local job.
    ///
    /// An absent completion is written directly as a terminal tombstone. It
    /// therefore never consumes active capacity or exposes already-completed
    /// source work between admission and finalization.
    ///
    /// The evidence cursor must exactly match a prior durable
    /// [`Self::observe_finalized_snapshot`] observation, including when no
    /// local job is retained.
    pub fn reconcile_finalized_completion(
        &self,
        authorization: FinalizedProviderIngestAuthorizationV1,
        evidence: ProviderIngestFinalizedCompletionV1,
    ) -> Result<(), ProviderIngestOutboxError> {
        authorization.validate()?;
        validate_finalized_completion_evidence(&evidence)?;
        validate_cursor_after_admission(&authorization, evidence.finalized_cursor)?;
        validate_completion_binding(&authorization, &evidence)?;
        let job_id = authorization.job_id;
        let mut state = self.lock_state()?;
        validate_retained_finalized_snapshot(&state.checkpoint, Some(evidence.finalized_cursor))?;
        if let Some(existing) = state
            .checkpoint
            .active
            .iter()
            .map(|entry| &entry.authorization)
            .chain(
                state
                    .checkpoint
                    .terminal
                    .iter()
                    .map(|entry| &entry.authorization),
            )
            .find(|existing| existing.job_id == job_id)
        {
            validate_replayed_authorization(existing, &authorization)?;
            drop(state);
            return self.mark_finalized_complete(job_id, evidence);
        }
        if state
            .checkpoint
            .active
            .iter()
            .map(|entry| &entry.authorization)
            .chain(
                state
                    .checkpoint
                    .terminal
                    .iter()
                    .map(|entry| &entry.authorization),
            )
            .any(|existing| {
                existing.provider_id == authorization.provider_id
                    && existing.order_id == authorization.order_id
            })
        {
            return Err(ProviderIngestOutboxError::OrderBindingConflict);
        }
        let mut candidate = state.checkpoint.clone();
        prune_terminal_entries(
            &mut candidate,
            evidence.finalized_cursor.height,
            self.policy,
        );
        ensure_terminal_slot(&candidate, self.policy)?;
        let sequence = candidate.next_sequence;
        candidate.next_sequence = sequence
            .checked_add(1)
            .ok_or(ProviderIngestOutboxError::SequenceExhausted)?;
        candidate.terminal.push(StoredTerminalProviderIngestV1 {
            sequence,
            authorization,
            outcome: StoredProviderIngestTerminalOutcomeV1::FinalizedCompleted {
                manifest_id: None,
                completion_epoch: evidence.completion_epoch,
                completed_by: evidence.completed_by,
                committed_transaction_hash: evidence.committed_transaction_hash,
                finalized_cursor: evidence.finalized_cursor,
            },
        });
        candidate
            .terminal
            .sort_by_key(|entry| entry.authorization.job_id);
        self.persist_candidate(&mut state, candidate)
    }

    /// Reconcile finalized cancellation, including an absent local job.
    ///
    /// An absent job is written directly as a terminal tombstone so a crash
    /// cannot expose cancelled source work between admission and cancellation.
    ///
    /// The evidence cursor must exactly match a prior durable
    /// [`Self::observe_finalized_snapshot`] observation, including when no
    /// local job is retained.
    pub fn reconcile_finalized_cancellation(
        &self,
        authorization: FinalizedProviderIngestAuthorizationV1,
        evidence: ProviderIngestFinalizedCancellationV1,
    ) -> Result<(), ProviderIngestOutboxError> {
        authorization.validate()?;
        validate_finalized_cancellation_evidence(&evidence)?;
        validate_cursor_after_admission(&authorization, evidence.finalized_cursor)?;
        validate_cancellation_binding(&authorization, &evidence)?;
        let job_id = authorization.job_id;
        let mut state = self.lock_state()?;
        validate_retained_finalized_snapshot(&state.checkpoint, Some(evidence.finalized_cursor))?;
        if let Some(existing) = state
            .checkpoint
            .active
            .iter()
            .map(|entry| &entry.authorization)
            .chain(
                state
                    .checkpoint
                    .terminal
                    .iter()
                    .map(|entry| &entry.authorization),
            )
            .find(|existing| existing.job_id == job_id)
        {
            validate_replayed_authorization(existing, &authorization)?;
            drop(state);
            return self.cancel(job_id, evidence);
        }
        if state
            .checkpoint
            .active
            .iter()
            .map(|entry| &entry.authorization)
            .chain(
                state
                    .checkpoint
                    .terminal
                    .iter()
                    .map(|entry| &entry.authorization),
            )
            .any(|existing| {
                existing.provider_id == authorization.provider_id
                    && existing.order_id == authorization.order_id
            })
        {
            return Err(ProviderIngestOutboxError::OrderBindingConflict);
        }
        let mut candidate = state.checkpoint.clone();
        prune_terminal_entries(
            &mut candidate,
            evidence.finalized_cursor.height,
            self.policy,
        );
        ensure_terminal_slot(&candidate, self.policy)?;
        let sequence = candidate.next_sequence;
        candidate.next_sequence = sequence
            .checked_add(1)
            .ok_or(ProviderIngestOutboxError::SequenceExhausted)?;
        candidate.terminal.push(StoredTerminalProviderIngestV1 {
            sequence,
            authorization,
            outcome: StoredProviderIngestTerminalOutcomeV1::Cancelled {
                reason: evidence.reason,
                observed_finalized_cursor: evidence.finalized_cursor,
            },
        });
        candidate
            .terminal
            .sort_by_key(|entry| entry.authorization.job_id);
        self.persist_candidate(&mut state, candidate)
    }

    /// Cancel active work after finalized chain state proves it inapplicable.
    ///
    /// The evidence cursor must exactly match a prior durable
    /// [`Self::observe_finalized_snapshot`] observation.
    pub fn cancel(
        &self,
        job_id: [u8; 32],
        evidence: ProviderIngestFinalizedCancellationV1,
    ) -> Result<(), ProviderIngestOutboxError> {
        validate_finalized_cancellation_evidence(&evidence)?;
        let mut state = self.lock_state()?;
        validate_retained_finalized_snapshot(&state.checkpoint, Some(evidence.finalized_cursor))?;
        if let Some(position) = state
            .checkpoint
            .terminal
            .iter()
            .position(|entry| entry.authorization.job_id == job_id)
        {
            let existing = &state.checkpoint.terminal[position];
            validate_cancellation_binding(&existing.authorization, &evidence)?;
            return match &existing.outcome {
                StoredProviderIngestTerminalOutcomeV1::DeadLetter {
                    observed_finalized_cursor,
                    ..
                } => {
                    validate_cursor_not_before(
                        *observed_finalized_cursor,
                        evidence.finalized_cursor,
                    )?;
                    let mut candidate = state.checkpoint.clone();
                    candidate.terminal[position].outcome =
                        StoredProviderIngestTerminalOutcomeV1::Cancelled {
                            reason: evidence.reason,
                            observed_finalized_cursor: evidence.finalized_cursor,
                        };
                    self.persist_candidate(&mut state, candidate)
                }
                StoredProviderIngestTerminalOutcomeV1::Cancelled {
                    reason,
                    observed_finalized_cursor,
                } if *reason == evidence.reason
                    && validate_cursor_not_before(
                        *observed_finalized_cursor,
                        evidence.finalized_cursor,
                    )
                    .is_ok() =>
                {
                    Ok(())
                }
                StoredProviderIngestTerminalOutcomeV1::FinalizedCompleted { .. }
                | StoredProviderIngestTerminalOutcomeV1::Cancelled { .. } => {
                    Err(ProviderIngestOutboxError::AlreadyTerminal)
                }
            };
        }
        let mut candidate = state.checkpoint.clone();
        let position = active_position(&candidate, job_id)?;
        validate_cursor_after_admission(
            &candidate.active[position].authorization,
            evidence.finalized_cursor,
        )?;
        validate_cancellation_binding(&candidate.active[position].authorization, &evidence)?;
        prune_terminal_entries(
            &mut candidate,
            evidence.finalized_cursor.height,
            self.policy,
        );
        ensure_terminal_slot(&candidate, self.policy)?;
        let active = candidate.active.remove(position);
        candidate.terminal.push(StoredTerminalProviderIngestV1 {
            sequence: active.sequence,
            authorization: active.authorization,
            outcome: StoredProviderIngestTerminalOutcomeV1::Cancelled {
                reason: evidence.reason,
                observed_finalized_cursor: evidence.finalized_cursor,
            },
        });
        candidate
            .terminal
            .sort_by_key(|entry| entry.authorization.job_id);
        self.persist_candidate(&mut state, candidate)
    }

    /// Deterministically prune only governed terminal tombstones.
    pub fn prune_terminal(
        &self,
        observed_finalized_cursor: ProviderIngestFinalizedCursorV1,
    ) -> Result<usize, ProviderIngestOutboxError> {
        observed_finalized_cursor.validate()?;
        let mut state = self.lock_state()?;
        let mut candidate = state.checkpoint.clone();
        let removed = prune_terminal_entries(
            &mut candidate,
            observed_finalized_cursor.height,
            self.policy,
        );
        if removed != 0 {
            self.persist_candidate(&mut state, candidate)?;
        }
        Ok(removed)
    }

    /// Return constant-time payload-free aggregate counts under one state lock.
    ///
    /// Checkpoints are exhaustively validated before installation. This
    /// accessor revalidates the installed checkpoint's constant-time
    /// structural/count seal before returning the cached exact counts, so
    /// daemon readiness does not need to allocate, sort, or page status rows.
    pub fn aggregate_counts(
        &self,
    ) -> Result<ProviderIngestOutboxCountsV1, ProviderIngestOutboxError> {
        let state = self.lock_state()?;
        validate_checkpoint_count_snapshot(&state.checkpoint, state.aggregate_counts, self.policy)?;
        Ok(state.aggregate_counts)
    }

    /// Return one payload-free status by stable job identity.
    pub fn status(
        &self,
        job_id: [u8; 32],
    ) -> Result<ProviderIngestStatusV1, ProviderIngestOutboxError> {
        let state = self.lock_state()?;
        if let Some(entry) = state
            .checkpoint
            .active
            .iter()
            .find(|entry| entry.authorization.job_id == job_id)
        {
            return Ok(active_status(entry));
        }
        state
            .checkpoint
            .terminal
            .iter()
            .find(|entry| entry.authorization.job_id == job_id)
            .map(terminal_status)
            .ok_or(ProviderIngestOutboxError::UnknownJob)
    }

    /// Return a bounded payload-free page in stable job-id order.
    pub fn statuses_page(
        &self,
        after_job_id: Option<[u8; 32]>,
        limit: usize,
    ) -> Result<ProviderIngestStatusPageV1, ProviderIngestOutboxError> {
        if limit == 0 || limit > self.policy.max_status_page_size {
            return Err(ProviderIngestOutboxError::InvalidPageLimit);
        }
        let state = self.lock_state()?;
        let mut rows = state
            .checkpoint
            .active
            .iter()
            .map(active_status)
            .chain(state.checkpoint.terminal.iter().map(terminal_status))
            .filter(|row| after_job_id.is_none_or(|after| row.job_id > after))
            .collect::<Vec<_>>();
        rows.sort_by_key(|row| row.job_id);
        let has_more = rows.len() > limit;
        rows.truncate(limit);
        let next_after_job_id = has_more.then(|| {
            rows.last()
                .expect("has_more implies at least one returned row")
                .job_id
        });
        Ok(ProviderIngestStatusPageV1 {
            rows,
            next_after_job_id,
        })
    }

    fn lock_state(
        &self,
    ) -> Result<std::sync::MutexGuard<'_, ProviderIngestOutboxState>, ProviderIngestOutboxError>
    {
        self.lock_state_after_authoritative_load(|| {})
    }

    fn lock_state_after_authoritative_load(
        &self,
        authoritative_loaded: impl FnOnce(),
    ) -> Result<std::sync::MutexGuard<'_, ProviderIngestOutboxState>, ProviderIngestOutboxError>
    {
        match (&self.path, &self.writer_lock) {
            (Some(path), Some(writer_lock)) => writer_lock.validate_live(path.as_path())?,
            (None, None) => {}
            (Some(_), None) | (None, Some(_)) => {
                return Err(ProviderIngestOutboxError::InvalidCheckpoint);
            }
        }
        // Retain the local mutex across the authoritative read and comparison:
        // every local persist advances `sealed_record` under this same lock.
        let state = self
            .state
            .lock()
            .map_err(|_| ProviderIngestOutboxError::StateUnavailable)?;
        if state.durability_failure.is_some() {
            return Err(ProviderIngestOutboxError::DurabilityPoisoned);
        }
        let authoritative_record = self
            .checkpoint_authority
            .as_ref()
            .map(|authority| authority.load_latest(self.policy.checkpoint_max_bytes))
            .transpose()?;
        authoritative_loaded();
        if authoritative_record.as_ref().is_some_and(Option::is_none) {
            return Err(ProviderIngestOutboxError::CheckpointRollback);
        }
        if let Some(authoritative_record) = authoritative_record.flatten()
            && state.sealed_record.as_ref() != Some(&authoritative_record)
        {
            return Err(match state.sealed_record.as_ref() {
                Some(local)
                    if local.checkpoint_sequence > authoritative_record.checkpoint_sequence =>
                {
                    ProviderIngestOutboxError::CheckpointRollback
                }
                _ => ProviderIngestOutboxError::CheckpointFork,
            });
        }
        Ok(state)
    }

    fn persist_candidate(
        &self,
        live: &mut ProviderIngestOutboxState,
        candidate: ProviderIngestOutboxCheckpointV1,
    ) -> Result<(), ProviderIngestOutboxError> {
        validate_checkpoint(&candidate, self.policy)?;
        let aggregate_counts = checkpoint_counts(&candidate);
        let Some(path) = &self.path else {
            if self.checkpoint_authority.is_some() || live.sealed_record.is_some() {
                return Err(ProviderIngestOutboxError::InvalidCheckpoint);
            }
            live.checkpoint = candidate;
            live.aggregate_counts = aggregate_counts;
            return Ok(());
        };
        let writer_lock = self
            .writer_lock
            .as_ref()
            .ok_or(ProviderIngestOutboxError::InvalidCheckpoint)?;
        writer_lock.validate_live(path.as_path())?;
        let checkpoint_bytes = encode_provider_ingest_checkpoint(&candidate, self.policy)?;
        let (bytes, max_bytes, next_sealed_record) = if let Some(authority) =
            &self.checkpoint_authority
        {
            let current = live
                .sealed_record
                .as_ref()
                .ok_or(ProviderIngestOutboxError::InvalidSealedCheckpoint)?;
            let live_bytes = encode_provider_ingest_checkpoint(&live.checkpoint, self.policy)?;
            if current.checkpoint_bytes != live_bytes
                || current.checkpoint_digest != *blake3::hash(&live_bytes).as_bytes()
            {
                live.durability_failure =
                    Some("sealed provider-ingest state diverged from memory".to_owned());
                return Err(ProviderIngestOutboxError::CheckpointFork);
            }
            let next_sequence = current
                .checkpoint_sequence
                .checked_add(1)
                .ok_or(ProviderIngestOutboxError::SequenceExhausted)?;
            let next = ProviderIngestSealedCheckpointRecordV1::new(
                next_sequence,
                Some(current.revision),
                Some(current.checkpoint_digest),
                checkpoint_bytes,
            );
            let next_bytes = next.to_canonical_bytes(self.policy.checkpoint_max_bytes)?;
            let record_max_bytes = provider_ingest_sealed_checkpoint_record_max_bytes(
                self.policy.checkpoint_max_bytes,
            )?;
            if let Err(error) =
                authority.compare_and_swap(self.policy.checkpoint_max_bytes, Some(current), &next)
            {
                // A timed-out worker is already sticky and preserves the typed
                // timeout until this outbox is reopened. Poison only response
                // loss whose ambiguity is not represented by worker state.
                if error == ProviderIngestOutboxError::CheckpointAuthorityAmbiguous {
                    live.durability_failure =
                        Some("sealed provider-ingest commit outcome is ambiguous".to_owned());
                }
                return Err(error);
            }
            (next_bytes, record_max_bytes, Some(next))
        } else {
            if live.sealed_record.is_some() {
                return Err(ProviderIngestOutboxError::InvalidSealedCheckpoint);
            }
            (checkpoint_bytes, self.policy.checkpoint_max_bytes, None)
        };
        match write_local_checkpoint_atomic_bounded(path.as_path(), &bytes, max_bytes) {
            Ok(()) => {
                if let Err(error) = writer_lock.validate_live(path.as_path()) {
                    live.checkpoint = candidate;
                    live.sealed_record = next_sealed_record;
                    live.aggregate_counts = aggregate_counts;
                    live.durability_failure = Some(error.to_string());
                    return Err(ProviderIngestOutboxError::DurabilityUncertain);
                }
                live.checkpoint = candidate;
                live.sealed_record = next_sealed_record;
                live.aggregate_counts = aggregate_counts;
                Ok(())
            }
            Err(error) if error.committed => {
                live.checkpoint = candidate;
                live.sealed_record = next_sealed_record;
                live.aggregate_counts = aggregate_counts;
                live.durability_failure = Some(error.to_string());
                Err(ProviderIngestOutboxError::DurabilityUncertain)
            }
            Err(error) => {
                if next_sealed_record.is_some() {
                    live.checkpoint = candidate;
                    live.sealed_record = next_sealed_record;
                    live.aggregate_counts = aggregate_counts;
                    live.durability_failure = Some(error.to_string());
                    Err(ProviderIngestOutboxError::DurabilityUncertain)
                } else {
                    Err(ProviderIngestOutboxError::Checkpoint(error.to_string()))
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SourceEligibility {
    Eligible,
    ExpiredLease,
    Skip,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExactSourceEligibility {
    Eligible,
    ExpiredLease,
    RetryNotDue,
    LeaseHeld,
    LocalStored,
}

fn install_source_claim(
    entry: &mut StoredActiveProviderIngestV1,
    owner: ProviderIngestClaimOwnerV1,
    now_ms: u64,
    lease_ttl_ms: u64,
) -> Result<ProviderIngestSourceClaimV1, ProviderIngestOutboxError> {
    let generation = entry
        .claim_generation
        .checked_add(1)
        .ok_or(ProviderIngestOutboxError::LeaseGenerationExhausted)?;
    let lease_expires_at_ms = now_ms
        .checked_add(lease_ttl_ms)
        .ok_or(ProviderIngestOutboxError::TimestampOverflow)?;
    let lease_token = derive_lease_token(
        entry.authorization.job_id,
        owner,
        generation,
        lease_expires_at_ms,
    );
    entry.claim_generation = generation;
    entry.state = StoredProviderIngestStateV1::SourceClaimed {
        owner,
        generation,
        lease_token,
        lease_expires_at_ms,
    };
    Ok(ProviderIngestSourceClaimV1 {
        job_id: entry.authorization.job_id,
        owner,
        generation,
        lease_token,
        lease_expires_at_ms,
        authorization: entry.authorization.clone(),
    })
}

fn derive_lease_token(
    job_id: [u8; 32],
    owner: ProviderIngestClaimOwnerV1,
    generation: u64,
    lease_expires_at_ms: u64,
) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(PROVIDER_INGEST_LEASE_TOKEN_DOMAIN_V1);
    hasher.update(&job_id);
    hasher.update(&owner.0);
    hasher.update(&generation.to_le_bytes());
    hasher.update(&lease_expires_at_ms.to_le_bytes());
    *hasher.finalize().as_bytes()
}

fn validate_live_claim(
    entry: &StoredActiveProviderIngestV1,
    claim: &ProviderIngestSourceClaimV1,
    now_ms: u64,
) -> Result<(), ProviderIngestOutboxError> {
    let StoredProviderIngestStateV1::SourceClaimed {
        owner,
        generation,
        lease_token,
        lease_expires_at_ms,
    } = &entry.state
    else {
        return Err(ProviderIngestOutboxError::InvalidSourceClaim);
    };
    if now_ms >= *lease_expires_at_ms {
        return Err(ProviderIngestOutboxError::SourceClaimExpired);
    }
    if claim.job_id != entry.authorization.job_id
        || claim.authorization != entry.authorization
        || claim.owner != *owner
        || claim.generation != *generation
        || claim.lease_token != *lease_token
        || claim.lease_expires_at_ms != *lease_expires_at_ms
    {
        return Err(ProviderIngestOutboxError::InvalidSourceClaim);
    }
    Ok(())
}

fn validate_replayed_authorization(
    retained: &FinalizedProviderIngestAuthorizationV1,
    replayed: &FinalizedProviderIngestAuthorizationV1,
) -> Result<(), ProviderIngestOutboxError> {
    if !retained.same_binding(replayed) || retained.job_id != replayed.job_id {
        return Err(ProviderIngestOutboxError::IdempotencyConflict);
    }
    if retained.admission_finalized_cursor.height == replayed.admission_finalized_cursor.height
        && retained.admission_finalized_cursor.block_hash
            != replayed.admission_finalized_cursor.block_hash
    {
        return Err(ProviderIngestOutboxError::AdmissionEvidenceConflict);
    }
    Ok(())
}

fn active_position(
    checkpoint: &ProviderIngestOutboxCheckpointV1,
    job_id: [u8; 32],
) -> Result<usize, ProviderIngestOutboxError> {
    checkpoint
        .active
        .iter()
        .position(|entry| entry.authorization.job_id == job_id)
        .ok_or(ProviderIngestOutboxError::UnknownJob)
}

fn find_active_mut(
    checkpoint: &mut ProviderIngestOutboxCheckpointV1,
    job_id: [u8; 32],
) -> Result<&mut StoredActiveProviderIngestV1, ProviderIngestOutboxError> {
    checkpoint
        .active
        .iter_mut()
        .find(|entry| entry.authorization.job_id == job_id)
        .ok_or(ProviderIngestOutboxError::UnknownJob)
}

fn local_completion_mut(
    entry: &mut StoredActiveProviderIngestV1,
) -> Result<&mut StoredCompletionDeliveryV1, ProviderIngestOutboxError> {
    let StoredProviderIngestStateV1::LocalStored { completion, .. } = &mut entry.state else {
        return Err(ProviderIngestOutboxError::InvalidTransition);
    };
    Ok(completion)
}

fn clear_completion_signing_material(completion: &mut StoredCompletionDeliveryV1) {
    completion.state = StoredDeliveryStateV1::Ready;
    completion.signing_claimed_at_ms = 0;
    completion.baseline_finalized_height = 0;
    completion.baseline_finalized_block_hash = [0; 32];
    completion.completion_epoch = None;
    completion.signing_context = None;
    completion.transaction_hash = None;
    completion.signed_transaction = None;
    completion.ever_exposed = false;
    completion.next_attempt_at_ms = 0;
    completion.last_failure_class = None;
}

fn normalize_signer_policy_lineage(completion: &mut StoredCompletionDeliveryV1) {
    if completion.signer_policy_floor.is_none() {
        completion.signer_policy_owner = None;
        completion.signer_policy_successor_required = false;
    }
}

fn validate_manifest_id(
    authorization: &FinalizedProviderIngestAuthorizationV1,
    manifest_id: &str,
) -> Result<(), ProviderIngestOutboxError> {
    if manifest_id.is_empty()
        || manifest_id.len() > MAX_MANIFEST_ID_BYTES_V1
        || manifest_id.trim() != manifest_id
        || manifest_id.chars().any(char::is_control)
        || manifest_id != hex::encode(authorization.manifest_digest)
    {
        return Err(ProviderIngestOutboxError::InvalidManifestId);
    }
    Ok(())
}

fn increment_attempt(attempts: u32) -> Result<u32, ProviderIngestOutboxError> {
    attempts
        .checked_add(1)
        .ok_or(ProviderIngestOutboxError::AttemptOverflow)
}

fn consume_bounded_attempt(
    attempts: u32,
    max_attempts: u32,
) -> Result<u32, ProviderIngestOutboxError> {
    if attempts >= max_attempts {
        Ok(attempts)
    } else {
        increment_attempt(attempts)
    }
}

const fn valid_permanent_failure_pair(
    reason: ProviderIngestDeadLetterReasonV1,
    failure_class: ProviderIngestFailureClassV1,
) -> bool {
    matches!(
        (reason, failure_class),
        (
            ProviderIngestDeadLetterReasonV1::BindingMismatch,
            ProviderIngestFailureClassV1::BindingMismatch,
        ) | (
            ProviderIngestDeadLetterReasonV1::StorageRejected,
            ProviderIngestFailureClassV1::StorageRejected,
        )
    )
}

fn retry_at(
    now_ms: u64,
    attempts: u32,
    policy: ProviderIngestOutboxPolicyV1,
) -> Result<u64, ProviderIngestOutboxError> {
    let shift = attempts.saturating_sub(1).min(63);
    let multiplier = 1_u64.checked_shl(shift).unwrap_or(u64::MAX);
    let delay = policy
        .retry_base_delay_ms
        .saturating_mul(multiplier)
        .min(policy.retry_max_delay_ms);
    now_ms
        .checked_add(delay)
        .ok_or(ProviderIngestOutboxError::TimestampOverflow)
}

fn completion_signing_recover_at_ms(
    claimed_at_ms: u64,
    policy: ProviderIngestOutboxPolicyV1,
) -> Result<u64, ProviderIngestOutboxError> {
    if claimed_at_ms == 0 {
        return Err(ProviderIngestOutboxError::InvalidRuntimeTimestamp);
    }
    let recovery_delay = policy
        .source_lease_ttl_ms
        .checked_mul(2)
        .ok_or(ProviderIngestOutboxError::TimestampOverflow)?;
    claimed_at_ms
        .checked_add(recovery_delay)
        .ok_or(ProviderIngestOutboxError::TimestampOverflow)
}

fn validate_cursor_after_admission(
    authorization: &FinalizedProviderIngestAuthorizationV1,
    observed: ProviderIngestFinalizedCursorV1,
) -> Result<(), ProviderIngestOutboxError> {
    observed.validate()?;
    let admission = authorization.admission_finalized_cursor;
    if observed.height < admission.height
        || (observed.height == admission.height && observed.block_hash != admission.block_hash)
    {
        return Err(ProviderIngestOutboxError::StaleFinalizedCursor);
    }
    Ok(())
}

fn validate_cursor_after_baseline(
    completion: &StoredCompletionDeliveryV1,
    observed: ProviderIngestFinalizedCursorV1,
) -> Result<(), ProviderIngestOutboxError> {
    if observed.height <= completion.baseline_finalized_height {
        return Err(ProviderIngestOutboxError::StaleFinalizedCursor);
    }
    Ok(())
}

const fn finalized_cursor(cursor: ProviderIngestFinalizedCursorV1) -> FinalizedCursorV1 {
    FinalizedCursorV1 {
        height: cursor.height,
        block_hash: cursor.block_hash,
    }
}

fn move_active_to_dead_letter(
    checkpoint: &mut ProviderIngestOutboxCheckpointV1,
    position: usize,
    attempts: u32,
    reason: ProviderIngestDeadLetterReasonV1,
    last_failure_class: ProviderIngestFailureClassV1,
    observed_finalized_cursor: ProviderIngestFinalizedCursorV1,
    policy: ProviderIngestOutboxPolicyV1,
) -> Result<(), ProviderIngestOutboxError> {
    prune_terminal_entries(checkpoint, observed_finalized_cursor.height, policy);
    ensure_terminal_slot(checkpoint, policy)?;
    let active = checkpoint.active.remove(position);
    checkpoint.terminal.push(StoredTerminalProviderIngestV1 {
        sequence: active.sequence,
        authorization: active.authorization,
        outcome: StoredProviderIngestTerminalOutcomeV1::DeadLetter {
            attempts,
            reason,
            last_failure_class,
            observed_finalized_cursor,
        },
    });
    checkpoint
        .terminal
        .sort_by_key(|entry| entry.authorization.job_id);
    Ok(())
}

fn terminal_observed_height(entry: &StoredTerminalProviderIngestV1) -> u64 {
    match &entry.outcome {
        StoredProviderIngestTerminalOutcomeV1::FinalizedCompleted {
            finalized_cursor, ..
        } => finalized_cursor.height,
        StoredProviderIngestTerminalOutcomeV1::Cancelled {
            observed_finalized_cursor,
            ..
        }
        | StoredProviderIngestTerminalOutcomeV1::DeadLetter {
            observed_finalized_cursor,
            ..
        } => observed_finalized_cursor.height,
    }
}

fn prune_terminal_entries(
    checkpoint: &mut ProviderIngestOutboxCheckpointV1,
    observed_finalized_height: u64,
    policy: ProviderIngestOutboxPolicyV1,
) -> usize {
    let before = checkpoint.terminal.len();
    checkpoint.terminal.retain(|entry| {
        observed_finalized_height.saturating_sub(terminal_observed_height(entry))
            <= policy.terminal_retention_blocks
    });
    checkpoint
        .terminal
        .sort_by_key(|entry| entry.authorization.job_id);
    before - checkpoint.terminal.len()
}

fn ensure_terminal_slot(
    checkpoint: &ProviderIngestOutboxCheckpointV1,
    policy: ProviderIngestOutboxPolicyV1,
) -> Result<(), ProviderIngestOutboxError> {
    if checkpoint.terminal.len() >= policy.max_terminal_entries {
        return Err(ProviderIngestOutboxError::CapacityExhausted);
    }
    Ok(())
}

fn require_transaction_hash(
    completion: &StoredCompletionDeliveryV1,
    expected: [u8; 32],
) -> Result<(), ProviderIngestOutboxError> {
    if expected == [0; 32] || completion.transaction_hash != Some(expected) {
        return Err(ProviderIngestOutboxError::TransactionHashMismatch);
    }
    Ok(())
}

fn validate_completion_submission_authority(
    completion: &StoredCompletionDeliveryV1,
    current_provider_owner: &AccountId,
    current_signer_policy: ProviderIngestCompletionSignerPolicyV1,
    checked_finalized_cursor: ProviderIngestFinalizedCursorV1,
) -> Result<(), ProviderIngestOutboxError> {
    if completion.state != StoredDeliveryStateV1::Signed {
        return Err(ProviderIngestOutboxError::InvalidTransition);
    }
    let context = completion
        .signing_context
        .as_ref()
        .ok_or(ProviderIngestOutboxError::InvalidCheckpoint)?;
    validate_cursor_not_before(context.baseline_finalized_cursor, checked_finalized_cursor)?;
    if &context.provider_owner != current_provider_owner
        || completion.signer_policy_owner.as_ref() != Some(current_provider_owner)
    {
        return Err(ProviderIngestOutboxError::InvalidSigningContext);
    }
    if context.signer_policy != current_signer_policy
        || completion.signer_policy_floor != Some(current_signer_policy)
        || completion.signer_policy_successor_required
    {
        return Err(ProviderIngestOutboxError::SignerPolicyRollback);
    }
    let observation = completion
        .finalized_authority_observation
        .as_ref()
        .ok_or(ProviderIngestOutboxError::InvalidCheckpoint)?;
    if observation.cursor != checked_finalized_cursor {
        return Err(ProviderIngestOutboxError::StaleFinalizedCursor);
    }
    if observation.provider_owner.as_ref() != Some(current_provider_owner) {
        return Err(ProviderIngestOutboxError::InvalidSigningContext);
    }
    if observation.signer_policy
        != ProviderIngestSignerPolicyObservationV1::Active(current_signer_policy)
    {
        return Err(ProviderIngestOutboxError::SignerPolicyRollback);
    }
    Ok(())
}

fn derive_signing_token(
    job_id: [u8; 32],
    generation: u64,
    context: &ProviderIngestCompletionSigningContextV1,
) -> Result<[u8; 32], ProviderIngestOutboxError> {
    let encoded = norito::to_bytes(context)
        .map_err(|error| ProviderIngestOutboxError::CanonicalEncoding(error.to_string()))?;
    let mut hasher = blake3::Hasher::new();
    hasher.update(PROVIDER_INGEST_SIGNING_TOKEN_DOMAIN_V1);
    hasher.update(&job_id);
    hasher.update(&generation.to_le_bytes());
    hash_length_prefixed(&mut hasher, &encoded);
    Ok(*hasher.finalize().as_bytes())
}

fn validate_signing_claim(
    completion: &StoredCompletionDeliveryV1,
    claim: &ProviderIngestCompletionSigningClaimV1,
) -> Result<(), ProviderIngestOutboxError> {
    if completion.state != StoredDeliveryStateV1::Signing
        || claim.generation == 0
        || completion.signing_generation != claim.generation
        || completion.signing_context.as_ref() != Some(&claim.context)
        || completion.completion_epoch != Some(claim.context.completion_epoch)
        || completion.baseline_finalized_height != claim.context.baseline_finalized_cursor.height
        || completion.baseline_finalized_block_hash
            != claim.context.baseline_finalized_cursor.block_hash
        || claim.signing_token
            != derive_signing_token(claim.job_id, claim.generation, &claim.context)?
    {
        return Err(ProviderIngestOutboxError::InvalidSigningClaim);
    }
    Ok(())
}

fn validate_completion_signing_context(
    authorization: &FinalizedProviderIngestAuthorizationV1,
    context: &ProviderIngestCompletionSigningContextV1,
    policy: ProviderIngestOutboxPolicyV1,
) -> Result<(), ProviderIngestOutboxError> {
    context.baseline_finalized_cursor.validate()?;
    validate_completion_signer_policy(context.signer_policy)?;
    if context.assignment_revision == 0
        || context.completion_epoch == 0
        || context.chain_id.as_str().is_empty()
        || context.chain_id.as_str().len()
            > provider_ingest_outbox_defaults::COMPLETION_CHAIN_ID_MAX_BYTES_V1
        || !completion_account_id_fits_canonical_bound(&context.provider_owner)
        || context.expected_payload.chain() != &context.chain_id
        || context.expected_payload.authority() != &context.provider_owner
        || context.expected_payload.time_to_live().is_none()
    {
        return Err(ProviderIngestOutboxError::InvalidSigningContext);
    }
    let encoded = norito::to_bytes(&context.expected_payload)
        .map_err(|error| ProviderIngestOutboxError::CanonicalEncoding(error.to_string()))?;
    if encoded.is_empty()
        || u64::try_from(encoded.len()).unwrap_or(u64::MAX) > policy.max_signed_transaction_bytes
    {
        return Err(ProviderIngestOutboxError::InvalidSigningContext);
    }
    validate_completion_instruction(
        authorization,
        context,
        context.expected_payload.instructions(),
    )
    .map_err(|_| ProviderIngestOutboxError::InvalidSigningContext)
}

fn completion_account_id_fits_canonical_bound(account_id: &AccountId) -> bool {
    norito::to_bytes(account_id).is_ok_and(|encoded| {
        !encoded.is_empty()
            && u64::try_from(encoded.len()).is_ok_and(|length| {
                length
                    <= provider_ingest_outbox_defaults::COMPLETION_ACCOUNT_ID_MAX_CANONICAL_BYTES_V1
            })
    })
}

fn validate_signer_policy_progress(
    retained: Option<ProviderIngestCompletionSignerPolicyV1>,
    successor_required: bool,
    candidate: ProviderIngestCompletionSignerPolicyV1,
) -> Result<(), ProviderIngestOutboxError> {
    validate_completion_signer_policy(candidate)?;
    let Some(retained) = retained else {
        return if successor_required {
            Err(ProviderIngestOutboxError::InvalidCheckpoint)
        } else {
            Ok(())
        };
    };
    validate_completion_signer_policy(retained)?;
    if candidate == retained {
        return if successor_required {
            Err(ProviderIngestOutboxError::SignerPolicyRollback)
        } else {
            Ok(())
        };
    }
    if candidate.policy_id == retained.policy_id {
        let expected_revision = retained
            .revision
            .checked_add(1)
            .ok_or(ProviderIngestOutboxError::SignerPolicyRollback)?;
        if candidate.revision != expected_revision
            || candidate.predecessor_digest != Some(retained.policy_digest)
            || candidate.policy_digest == retained.policy_digest
        {
            return Err(ProviderIngestOutboxError::SignerPolicyRollback);
        }
    } else if candidate.revision != 1 || candidate.predecessor_digest.is_some() {
        return Err(ProviderIngestOutboxError::SignerPolicyRollback);
    }
    Ok(())
}

fn observe_finalized_completion_authority(
    completion: &mut StoredCompletionDeliveryV1,
    provider_owner: Option<&AccountId>,
    signer_policy: ProviderIngestSignerPolicyObservationV1,
    cursor: ProviderIngestFinalizedCursorV1,
) -> Result<bool, ProviderIngestOutboxError> {
    cursor.validate()?;
    if let ProviderIngestSignerPolicyObservationV1::Active(policy) = signer_policy {
        validate_completion_signer_policy(policy)?;
    }
    if provider_owner.is_none()
        && signer_policy != ProviderIngestSignerPolicyObservationV1::NotChecked
    {
        return Err(ProviderIngestOutboxError::InvalidFinalizedAuthorityObservation);
    }
    let incoming = StoredFinalizedCompletionAuthorityObservationV1 {
        cursor,
        provider_owner: provider_owner.cloned(),
        signer_policy,
    };
    let Some(retained) = completion.finalized_authority_observation.as_mut() else {
        completion.finalized_authority_observation = Some(incoming);
        return Ok(true);
    };
    validate_finalized_completion_authority_observation(retained)?;
    validate_cursor_not_before(retained.cursor, cursor)?;
    if retained.cursor != cursor {
        *retained = incoming;
        return Ok(true);
    }
    if retained.provider_owner != incoming.provider_owner {
        return Err(ProviderIngestOutboxError::FinalizedAuthorityConflict);
    }
    match (retained.signer_policy, incoming.signer_policy) {
        (
            ProviderIngestSignerPolicyObservationV1::NotChecked,
            ProviderIngestSignerPolicyObservationV1::NotChecked,
        )
        | (
            ProviderIngestSignerPolicyObservationV1::Missing,
            ProviderIngestSignerPolicyObservationV1::Missing,
        ) => Ok(false),
        (
            ProviderIngestSignerPolicyObservationV1::Active(left),
            ProviderIngestSignerPolicyObservationV1::Active(right),
        ) => {
            if left == right {
                Ok(false)
            } else {
                Err(ProviderIngestOutboxError::FinalizedAuthorityConflict)
            }
        }
        (
            ProviderIngestSignerPolicyObservationV1::NotChecked,
            ProviderIngestSignerPolicyObservationV1::Missing
            | ProviderIngestSignerPolicyObservationV1::Active(_),
        ) => {
            retained.signer_policy = incoming.signer_policy;
            Ok(true)
        }
        (
            ProviderIngestSignerPolicyObservationV1::Missing
            | ProviderIngestSignerPolicyObservationV1::Active(_),
            ProviderIngestSignerPolicyObservationV1::NotChecked,
        ) => Ok(false),
        (
            ProviderIngestSignerPolicyObservationV1::Missing,
            ProviderIngestSignerPolicyObservationV1::Active(_),
        )
        | (
            ProviderIngestSignerPolicyObservationV1::Active(_),
            ProviderIngestSignerPolicyObservationV1::Missing,
        ) => Err(ProviderIngestOutboxError::FinalizedAuthorityConflict),
    }
}

fn validate_finalized_completion_authority_observation(
    observation: &StoredFinalizedCompletionAuthorityObservationV1,
) -> Result<(), ProviderIngestOutboxError> {
    observation
        .cursor
        .validate()
        .map_err(|_| ProviderIngestOutboxError::InvalidCheckpoint)?;
    if observation
        .provider_owner
        .as_ref()
        .is_some_and(|owner| !completion_account_id_fits_canonical_bound(owner))
        || (observation.provider_owner.is_none()
            && observation.signer_policy != ProviderIngestSignerPolicyObservationV1::NotChecked)
    {
        return Err(ProviderIngestOutboxError::InvalidCheckpoint);
    }
    if let ProviderIngestSignerPolicyObservationV1::Active(policy) = observation.signer_policy {
        validate_completion_signer_policy(policy)
            .map_err(|_| ProviderIngestOutboxError::InvalidCheckpoint)?;
    }
    Ok(())
}

fn validate_finalized_completion_authority_matches(
    completion: &StoredCompletionDeliveryV1,
    provider_owner: Option<&AccountId>,
    signer_policy: ProviderIngestSignerPolicyObservationV1,
    cursor: ProviderIngestFinalizedCursorV1,
) -> Result<(), ProviderIngestOutboxError> {
    let observation = completion
        .finalized_authority_observation
        .as_ref()
        .ok_or(ProviderIngestOutboxError::InvalidCheckpoint)?;
    if observation.cursor != cursor
        || observation.provider_owner.as_ref() != provider_owner
        || observation.signer_policy != signer_policy
    {
        return Err(ProviderIngestOutboxError::FinalizedAuthorityConflict);
    }
    Ok(())
}

fn validate_completion_instruction(
    authorization: &FinalizedProviderIngestAuthorizationV1,
    context: &ProviderIngestCompletionSigningContextV1,
    executable: &Executable,
) -> Result<(), ProviderIngestOutboxError> {
    let Executable::Instructions(instructions) = executable else {
        return Err(ProviderIngestOutboxError::InvalidSignedTransaction);
    };
    if instructions.len() != 1 {
        return Err(ProviderIngestOutboxError::InvalidSignedTransaction);
    }
    let completion = instructions[0]
        .as_any()
        .downcast_ref::<CompleteReplicationOrder>()
        .ok_or(ProviderIngestOutboxError::InvalidSignedTransaction)?;
    if completion.order_id().as_bytes() != &authorization.order_id
        || completion.provider_id().as_bytes() != &authorization.provider_id
        || *completion.completion_epoch() != context.completion_epoch
        || completion.expected_authority()
            != &ProviderIngestCompletionAuthorityV1::new(
                context.provider_owner.clone(),
                context.signer_policy,
            )
        || *completion.expected_assignment_revision() != context.assignment_revision
        || *completion.finalized_anchor()
            != (ProviderIngestFinalizedAnchorV1 {
                height: context.baseline_finalized_cursor.height,
                block_hash: context.baseline_finalized_cursor.block_hash,
            })
    {
        return Err(ProviderIngestOutboxError::InvalidSignedTransaction);
    }
    Ok(())
}

fn validate_completion_transaction(
    authorization: &FinalizedProviderIngestAuthorizationV1,
    context: &ProviderIngestCompletionSigningContextV1,
    transaction: &SignedTransaction,
    policy: ProviderIngestOutboxPolicyV1,
) -> Result<[u8; 32], ProviderIngestOutboxError> {
    validate_completion_signing_context(authorization, context, policy)
        .map_err(|_| ProviderIngestOutboxError::InvalidSignedTransaction)?;
    let encoded = norito::to_bytes(transaction)
        .map_err(|error| ProviderIngestOutboxError::CanonicalEncoding(error.to_string()))?;
    if encoded.is_empty()
        || u64::try_from(encoded.len()).unwrap_or(u64::MAX) > policy.max_signed_transaction_bytes
    {
        return Err(ProviderIngestOutboxError::InvalidSignedTransaction);
    }
    if transaction.payload() != &context.expected_payload
        || transaction.chain() != &context.chain_id
        || transaction.authority() != &context.provider_owner
        || transaction.attachments().is_some()
        || transaction.multisig_signatures().is_some()
        || transaction.verify_signature().is_err()
    {
        return Err(ProviderIngestOutboxError::InvalidSignedTransaction);
    }
    validate_completion_instruction(authorization, context, transaction.instructions())?;
    let transaction_hash = *transaction.hash().as_ref();
    if transaction_hash == [0; 32] {
        return Err(ProviderIngestOutboxError::InvalidSignedTransaction);
    }
    Ok(transaction_hash)
}

fn validate_finalized_completion_evidence(
    evidence: &ProviderIngestFinalizedCompletionV1,
) -> Result<(), ProviderIngestOutboxError> {
    evidence.finalized_cursor.validate()?;
    if evidence.provider_id == [0; 32]
        || evidence.order_id == [0; 32]
        || evidence.manifest_digest == [0; 32]
        || evidence.completion_epoch == 0
        || evidence
            .committed_transaction_hash
            .is_some_and(|hash| hash == [0; 32])
    {
        return Err(ProviderIngestOutboxError::InvalidCompletionEvidence);
    }
    Ok(())
}

fn validate_completion_binding(
    authorization: &FinalizedProviderIngestAuthorizationV1,
    evidence: &ProviderIngestFinalizedCompletionV1,
) -> Result<(), ProviderIngestOutboxError> {
    if evidence.provider_id != authorization.provider_id
        || evidence.order_id != authorization.order_id
        || evidence.manifest_digest != authorization.manifest_digest
    {
        return Err(ProviderIngestOutboxError::InvalidCompletionEvidence);
    }
    Ok(())
}

fn validate_finalized_cancellation_evidence(
    evidence: &ProviderIngestFinalizedCancellationV1,
) -> Result<(), ProviderIngestOutboxError> {
    evidence.finalized_cursor.validate()?;
    if evidence.provider_id == [0; 32]
        || evidence.order_id == [0; 32]
        || evidence.manifest_digest == [0; 32]
    {
        return Err(ProviderIngestOutboxError::InvalidCancellationEvidence);
    }
    Ok(())
}

fn validate_retained_finalized_snapshot(
    checkpoint: &ProviderIngestOutboxCheckpointV1,
    required_finalized_cursor: Option<ProviderIngestFinalizedCursorV1>,
) -> Result<Option<(ProviderIngestFinalizedCursorV1, u64)>, ProviderIngestOutboxError> {
    let retained_snapshot = match (
        checkpoint.finalized_cursor_high_water,
        checkpoint.finalized_block_time_ms_high_water,
    ) {
        (Some(cursor), Some(finalized_block_time_ms)) => {
            cursor
                .validate()
                .map_err(|_| ProviderIngestOutboxError::InvalidCheckpoint)?;
            if finalized_block_time_ms == 0 {
                return Err(ProviderIngestOutboxError::InvalidCheckpoint);
            }
            Some((cursor, finalized_block_time_ms))
        }
        (None, None) => None,
        (None, Some(_)) | (Some(_), None) => {
            return Err(ProviderIngestOutboxError::InvalidCheckpoint);
        }
    };
    if let Some(required_finalized_cursor) = required_finalized_cursor
        && retained_snapshot.map(|(cursor, _)| cursor) != Some(required_finalized_cursor)
    {
        return Err(ProviderIngestOutboxError::StaleFinalizedCursor);
    }
    Ok(retained_snapshot)
}

fn validate_cancellation_binding(
    authorization: &FinalizedProviderIngestAuthorizationV1,
    evidence: &ProviderIngestFinalizedCancellationV1,
) -> Result<(), ProviderIngestOutboxError> {
    if evidence.provider_id != authorization.provider_id
        || evidence.order_id != authorization.order_id
        || evidence.manifest_digest != authorization.manifest_digest
    {
        return Err(ProviderIngestOutboxError::InvalidCancellationEvidence);
    }
    Ok(())
}

fn validate_cursor_not_before(
    retained: ProviderIngestFinalizedCursorV1,
    observed: ProviderIngestFinalizedCursorV1,
) -> Result<(), ProviderIngestOutboxError> {
    if observed.height < retained.height
        || (observed.height == retained.height && observed.block_hash != retained.block_hash)
    {
        return Err(ProviderIngestOutboxError::StaleFinalizedCursor);
    }
    Ok(())
}

fn committed_hashes_conflict(retained: Option<[u8; 32]>, observed: Option<[u8; 32]>) -> bool {
    matches!((retained, observed), (Some(left), Some(right)) if left != right)
}

fn completion_status(completion: &StoredCompletionDeliveryV1) -> ProviderIngestCompletionStateV1 {
    let baseline = ProviderIngestFinalizedCursorV1 {
        height: completion.baseline_finalized_height,
        block_hash: completion.baseline_finalized_block_hash,
    };
    match completion.state {
        StoredDeliveryStateV1::Ready => ProviderIngestCompletionStateV1::Ready {
            attempts: completion.attempts,
            next_attempt_at_ms: completion.next_attempt_at_ms,
            last_failure_class: completion.last_failure_class,
        },
        StoredDeliveryStateV1::Signing => ProviderIngestCompletionStateV1::Signing {
            attempts: completion.attempts,
            baseline_finalized_cursor: baseline,
            completion_epoch: completion
                .completion_epoch
                .expect("validated signing state has completion epoch"),
        },
        StoredDeliveryStateV1::Signed => ProviderIngestCompletionStateV1::Signed {
            attempts: completion.attempts,
            baseline_finalized_cursor: baseline,
            completion_epoch: completion
                .completion_epoch
                .expect("validated signed state has completion epoch"),
            transaction_hash: completion
                .transaction_hash
                .expect("validated signed state has transaction hash"),
            ever_exposed: completion.ever_exposed,
            next_attempt_at_ms: completion.next_attempt_at_ms,
        },
        StoredDeliveryStateV1::Ambiguous => ProviderIngestCompletionStateV1::Ambiguous {
            attempts: completion.attempts,
            baseline_finalized_cursor: baseline,
            completion_epoch: completion
                .completion_epoch
                .expect("validated ambiguous state has completion epoch"),
            transaction_hash: completion
                .transaction_hash
                .expect("validated ambiguous state has transaction hash"),
        },
        StoredDeliveryStateV1::Submitted => ProviderIngestCompletionStateV1::Submitted {
            attempts: completion.attempts,
            baseline_finalized_cursor: baseline,
            completion_epoch: completion
                .completion_epoch
                .expect("validated submitted state has completion epoch"),
            transaction_hash: completion
                .transaction_hash
                .expect("validated submitted state has transaction hash"),
        },
    }
}

fn active_status(entry: &StoredActiveProviderIngestV1) -> ProviderIngestStatusV1 {
    let state = match &entry.state {
        StoredProviderIngestStateV1::PendingSource => {
            ProviderIngestDeliveryStateV1::PendingSource {
                attempts: entry.source_attempts,
            }
        }
        StoredProviderIngestStateV1::SourceClaimed {
            generation,
            lease_expires_at_ms,
            ..
        } => ProviderIngestDeliveryStateV1::SourceClaimed {
            attempts: entry.source_attempts,
            generation: *generation,
            lease_expires_at_ms: *lease_expires_at_ms,
        },
        StoredProviderIngestStateV1::RetryScheduled {
            next_attempt_at_ms,
            failure_class,
        } => ProviderIngestDeliveryStateV1::RetryScheduled {
            attempts: entry.source_attempts,
            next_attempt_at_ms: *next_attempt_at_ms,
            failure_class: *failure_class,
        },
        StoredProviderIngestStateV1::LocalStored {
            manifest_id,
            completion,
        } => ProviderIngestDeliveryStateV1::LocalStored {
            manifest_id: manifest_id.clone(),
            completion: completion_status(completion),
        },
    };
    status_row(&entry.authorization, state)
}

fn terminal_status(entry: &StoredTerminalProviderIngestV1) -> ProviderIngestStatusV1 {
    let state = match &entry.outcome {
        StoredProviderIngestTerminalOutcomeV1::FinalizedCompleted {
            manifest_id,
            completion_epoch,
            completed_by,
            committed_transaction_hash,
            finalized_cursor,
        } => ProviderIngestDeliveryStateV1::FinalizedCompleted {
            manifest_id: manifest_id.clone(),
            completion_epoch: *completion_epoch,
            completed_by: completed_by.clone(),
            committed_transaction_hash: *committed_transaction_hash,
            finalized_cursor: *finalized_cursor,
        },
        StoredProviderIngestTerminalOutcomeV1::Cancelled {
            reason,
            observed_finalized_cursor,
        } => ProviderIngestDeliveryStateV1::Cancelled {
            reason: *reason,
            observed_finalized_cursor: *observed_finalized_cursor,
        },
        StoredProviderIngestTerminalOutcomeV1::DeadLetter {
            attempts,
            reason,
            last_failure_class,
            observed_finalized_cursor,
        } => ProviderIngestDeliveryStateV1::DeadLetter {
            attempts: *attempts,
            reason: *reason,
            last_failure_class: *last_failure_class,
            observed_finalized_cursor: *observed_finalized_cursor,
        },
    };
    status_row(&entry.authorization, state)
}

fn status_row(
    authorization: &FinalizedProviderIngestAuthorizationV1,
    state: ProviderIngestDeliveryStateV1,
) -> ProviderIngestStatusV1 {
    ProviderIngestStatusV1 {
        job_id: authorization.job_id,
        admission_finalized_cursor: authorization.admission_finalized_cursor,
        provider_id: authorization.provider_id,
        order_id: authorization.order_id,
        manifest_digest: authorization.manifest_digest,
        state,
    }
}

fn checkpoint_counts(
    checkpoint: &ProviderIngestOutboxCheckpointV1,
) -> ProviderIngestOutboxCountsV1 {
    ProviderIngestOutboxCountsV1 {
        active: checkpoint.active.len(),
        terminal: checkpoint.terminal.len(),
        dead_letters: checkpoint
            .terminal
            .iter()
            .filter(|entry| {
                matches!(
                    &entry.outcome,
                    StoredProviderIngestTerminalOutcomeV1::DeadLetter { .. }
                )
            })
            .count(),
    }
}

fn validate_checkpoint_count_snapshot(
    checkpoint: &ProviderIngestOutboxCheckpointV1,
    counts: ProviderIngestOutboxCountsV1,
    policy: ProviderIngestOutboxPolicyV1,
) -> Result<(), ProviderIngestOutboxError> {
    let retained_entries = counts
        .active
        .checked_add(counts.terminal)
        .and_then(|count| u64::try_from(count).ok())
        .ok_or(ProviderIngestOutboxError::InvalidCheckpoint)?;
    if checkpoint.magic != PROVIDER_INGEST_CHECKPOINT_MAGIC_V2
        || checkpoint.version != PROVIDER_INGEST_OUTBOX_LAYOUT_VERSION_V2
        || checkpoint.next_sequence == 0
        || counts.active != checkpoint.active.len()
        || counts.terminal != checkpoint.terminal.len()
        || counts.active > policy.max_active_entries
        || counts.terminal > policy.max_terminal_entries
        || counts.dead_letters > counts.terminal
        || retained_entries >= checkpoint.next_sequence
    {
        return Err(ProviderIngestOutboxError::InvalidCheckpoint);
    }
    validate_retained_finalized_snapshot(checkpoint, None)?;
    Ok(())
}

fn validate_checkpoint(
    checkpoint: &ProviderIngestOutboxCheckpointV1,
    policy: ProviderIngestOutboxPolicyV1,
) -> Result<(), ProviderIngestOutboxError> {
    validate_checkpoint_count_snapshot(checkpoint, checkpoint_counts(checkpoint), policy)?;
    let mut job_ids = BTreeSet::new();
    let mut order_bindings = BTreeSet::new();
    let mut sequences = BTreeSet::new();
    let mut previous_sequence = 0;
    for entry in &checkpoint.active {
        entry.authorization.validate()?;
        if entry.sequence == 0
            || entry.sequence <= previous_sequence
            || entry.sequence >= checkpoint.next_sequence
            || entry.source_attempts >= policy.max_attempts
            || !job_ids.insert(entry.authorization.job_id)
            || !order_bindings.insert((
                entry.authorization.provider_id,
                entry.authorization.order_id,
            ))
            || !sequences.insert(entry.sequence)
        {
            return Err(ProviderIngestOutboxError::InvalidCheckpoint);
        }
        validate_active_state(entry, policy)?;
        previous_sequence = entry.sequence;
    }
    let mut previous_terminal_job = None;
    for entry in &checkpoint.terminal {
        entry.authorization.validate()?;
        if entry.sequence == 0
            || entry.sequence >= checkpoint.next_sequence
            || previous_terminal_job.is_some_and(|previous| previous >= entry.authorization.job_id)
            || !job_ids.insert(entry.authorization.job_id)
            || !order_bindings.insert((
                entry.authorization.provider_id,
                entry.authorization.order_id,
            ))
            || !sequences.insert(entry.sequence)
        {
            return Err(ProviderIngestOutboxError::InvalidCheckpoint);
        }
        validate_terminal(entry, policy)?;
        previous_terminal_job = Some(entry.authorization.job_id);
    }
    validate_checkpoint_finalized_high_water(checkpoint)?;
    Ok(())
}

fn validate_checkpoint_finalized_high_water(
    checkpoint: &ProviderIngestOutboxCheckpointV1,
) -> Result<(), ProviderIngestOutboxError> {
    let Some((high_water, _)) = validate_retained_finalized_snapshot(checkpoint, None)? else {
        return Ok(());
    };
    for entry in &checkpoint.active {
        validate_cursor_not_before(entry.authorization.admission_finalized_cursor, high_water)
            .map_err(|_| ProviderIngestOutboxError::InvalidCheckpoint)?;
        if let StoredProviderIngestStateV1::LocalStored { completion, .. } = &entry.state
            && completion.baseline_finalized_height != 0
        {
            validate_cursor_not_before(
                ProviderIngestFinalizedCursorV1 {
                    height: completion.baseline_finalized_height,
                    block_hash: completion.baseline_finalized_block_hash,
                },
                high_water,
            )
            .map_err(|_| ProviderIngestOutboxError::InvalidCheckpoint)?;
        }
        if let StoredProviderIngestStateV1::LocalStored { completion, .. } = &entry.state
            && let Some(observation) = &completion.finalized_authority_observation
        {
            validate_cursor_not_before(observation.cursor, high_water)
                .map_err(|_| ProviderIngestOutboxError::InvalidCheckpoint)?;
        }
    }
    for entry in &checkpoint.terminal {
        validate_cursor_not_before(entry.authorization.admission_finalized_cursor, high_water)
            .map_err(|_| ProviderIngestOutboxError::InvalidCheckpoint)?;
        let terminal_cursor = match &entry.outcome {
            StoredProviderIngestTerminalOutcomeV1::FinalizedCompleted {
                finalized_cursor, ..
            } => *finalized_cursor,
            StoredProviderIngestTerminalOutcomeV1::Cancelled {
                observed_finalized_cursor,
                ..
            }
            | StoredProviderIngestTerminalOutcomeV1::DeadLetter {
                observed_finalized_cursor,
                ..
            } => *observed_finalized_cursor,
        };
        validate_cursor_not_before(terminal_cursor, high_water)
            .map_err(|_| ProviderIngestOutboxError::InvalidCheckpoint)?;
    }
    Ok(())
}

fn validate_active_state(
    entry: &StoredActiveProviderIngestV1,
    policy: ProviderIngestOutboxPolicyV1,
) -> Result<(), ProviderIngestOutboxError> {
    match &entry.state {
        StoredProviderIngestStateV1::PendingSource => {}
        StoredProviderIngestStateV1::SourceClaimed {
            owner,
            generation,
            lease_token,
            lease_expires_at_ms,
        } => {
            if *generation == 0
                || *generation != entry.claim_generation
                || *lease_expires_at_ms == 0
                || *lease_token
                    != derive_lease_token(
                        entry.authorization.job_id,
                        *owner,
                        *generation,
                        *lease_expires_at_ms,
                    )
            {
                return Err(ProviderIngestOutboxError::InvalidCheckpoint);
            }
        }
        StoredProviderIngestStateV1::RetryScheduled {
            next_attempt_at_ms,
            failure_class,
        } => {
            if entry.source_attempts == 0
                || *next_attempt_at_ms == 0
                || !failure_class.is_source_retryable()
            {
                return Err(ProviderIngestOutboxError::InvalidCheckpoint);
            }
        }
        StoredProviderIngestStateV1::LocalStored {
            manifest_id,
            completion,
        } => {
            validate_manifest_id(&entry.authorization, manifest_id)?;
            validate_completion_delivery(&entry.authorization, completion, policy)?;
        }
    }
    Ok(())
}

#[allow(clippy::too_many_lines)]
fn validate_completion_delivery(
    authorization: &FinalizedProviderIngestAuthorizationV1,
    completion: &StoredCompletionDeliveryV1,
    policy: ProviderIngestOutboxPolicyV1,
) -> Result<(), ProviderIngestOutboxError> {
    if !durable::validate_delivery(completion, policy.max_attempts) {
        return Err(ProviderIngestOutboxError::InvalidCheckpoint);
    }
    if completion
        .signer_policy_owner
        .as_ref()
        .is_some_and(|owner| !completion_account_id_fits_canonical_bound(owner))
    {
        return Err(ProviderIngestOutboxError::InvalidCheckpoint);
    }
    let is_exposed = matches!(
        completion.state,
        StoredDeliveryStateV1::Ambiguous | StoredDeliveryStateV1::Submitted
    ) || (completion.state == StoredDeliveryStateV1::Signed
        && completion.ever_exposed);
    if let Some(observation) = &completion.finalized_authority_observation {
        validate_finalized_completion_authority_observation(observation)?;
        validate_cursor_after_admission(authorization, observation.cursor)
            .map_err(|_| ProviderIngestOutboxError::InvalidCheckpoint)?;
    }
    match (
        completion.signer_policy_owner.as_ref(),
        completion.signer_policy_floor,
    ) {
        (Some(_), Some(policy)) => validate_completion_signer_policy(policy)
            .map_err(|_| ProviderIngestOutboxError::InvalidCheckpoint)?,
        (None, None) if completion.signer_policy_successor_required => {
            return Err(ProviderIngestOutboxError::InvalidCheckpoint);
        }
        (None, None) => {}
        (Some(_), None) if is_exposed => {}
        (Some(owner), None)
            if completion.state == StoredDeliveryStateV1::Ready
                && !completion.signer_policy_successor_required
                && completion
                    .finalized_authority_observation
                    .as_ref()
                    .is_some_and(|observation| {
                        observation.provider_owner.as_ref() == Some(owner)
                    }) => {}
        (Some(_), None) | (None, Some(_)) => {
            return Err(ProviderIngestOutboxError::InvalidCheckpoint);
        }
    }
    match completion.state {
        StoredDeliveryStateV1::Ready => {
            if completion.completion_epoch.is_some()
                || completion.signing_context.is_some()
                || completion.transaction_hash.is_some()
                || completion.signed_transaction.is_some()
                || completion.signing_claimed_at_ms != 0
                || completion.ever_exposed
            {
                return Err(ProviderIngestOutboxError::InvalidCheckpoint);
            }
        }
        StoredDeliveryStateV1::Signing => {
            let context = completion
                .signing_context
                .as_ref()
                .ok_or(ProviderIngestOutboxError::InvalidCheckpoint)?;
            if completion.signing_generation == 0
                || completion.signing_claimed_at_ms == 0
                || completion.completion_epoch != Some(context.completion_epoch)
                || completion.signer_policy_owner.as_ref() != Some(&context.provider_owner)
                || completion.signer_policy_floor != Some(context.signer_policy)
                || completion.signer_policy_successor_required
                || completion.baseline_finalized_height != context.baseline_finalized_cursor.height
                || completion.baseline_finalized_block_hash
                    != context.baseline_finalized_cursor.block_hash
                || completion.transaction_hash.is_some()
                || completion.next_attempt_at_ms != 0
                || completion.ever_exposed
            {
                return Err(ProviderIngestOutboxError::InvalidCheckpoint);
            }
            validate_unexposed_completion_authority_observation(completion, context)?;
            completion_signing_recover_at_ms(completion.signing_claimed_at_ms, policy)
                .map_err(|_| ProviderIngestOutboxError::InvalidCheckpoint)?;
            validate_completion_signing_context(authorization, context, policy)
                .map_err(|_| ProviderIngestOutboxError::InvalidCheckpoint)?;
        }
        StoredDeliveryStateV1::Signed
        | StoredDeliveryStateV1::Ambiguous
        | StoredDeliveryStateV1::Submitted => {
            let context = completion
                .signing_context
                .as_ref()
                .ok_or(ProviderIngestOutboxError::InvalidCheckpoint)?;
            if completion.signing_generation == 0
                || completion.signing_claimed_at_ms != 0
                || completion.completion_epoch != Some(context.completion_epoch)
                || (!is_exposed
                    && (completion.signer_policy_owner.as_ref() != Some(&context.provider_owner)
                        || completion.signer_policy_floor != Some(context.signer_policy)
                        || completion.signer_policy_successor_required))
                || (matches!(
                    completion.state,
                    StoredDeliveryStateV1::Ambiguous | StoredDeliveryStateV1::Submitted
                ) && !completion.ever_exposed)
            {
                return Err(ProviderIngestOutboxError::InvalidCheckpoint);
            }
            if !is_exposed {
                validate_unexposed_completion_authority_observation(completion, context)?;
            }
            validate_cursor_not_before(
                context.baseline_finalized_cursor,
                ProviderIngestFinalizedCursorV1 {
                    height: completion.baseline_finalized_height,
                    block_hash: completion.baseline_finalized_block_hash,
                },
            )
            .map_err(|_| ProviderIngestOutboxError::InvalidCheckpoint)?;
            let transaction = completion
                .signed_transaction
                .as_ref()
                .ok_or(ProviderIngestOutboxError::InvalidCheckpoint)?;
            let transaction_hash =
                validate_completion_transaction(authorization, context, transaction, policy)?;
            if completion.transaction_hash != Some(transaction_hash)
                || (matches!(
                    completion.state,
                    StoredDeliveryStateV1::Ambiguous | StoredDeliveryStateV1::Submitted
                ) && completion.next_attempt_at_ms != 0)
            {
                return Err(ProviderIngestOutboxError::InvalidCheckpoint);
            }
        }
    }
    Ok(())
}

fn validate_unexposed_completion_authority_observation(
    completion: &StoredCompletionDeliveryV1,
    context: &ProviderIngestCompletionSigningContextV1,
) -> Result<(), ProviderIngestOutboxError> {
    let observation = completion
        .finalized_authority_observation
        .as_ref()
        .ok_or(ProviderIngestOutboxError::InvalidCheckpoint)?;
    validate_cursor_not_before(context.baseline_finalized_cursor, observation.cursor)
        .map_err(|_| ProviderIngestOutboxError::InvalidCheckpoint)?;
    let signer_policy_matches = match observation.signer_policy {
        ProviderIngestSignerPolicyObservationV1::NotChecked => true,
        ProviderIngestSignerPolicyObservationV1::Missing => false,
        ProviderIngestSignerPolicyObservationV1::Active(policy) => policy == context.signer_policy,
    };
    if observation.provider_owner.as_ref() != Some(&context.provider_owner)
        || !signer_policy_matches
    {
        return Err(ProviderIngestOutboxError::InvalidCheckpoint);
    }
    Ok(())
}

fn validate_terminal(
    entry: &StoredTerminalProviderIngestV1,
    policy: ProviderIngestOutboxPolicyV1,
) -> Result<(), ProviderIngestOutboxError> {
    match &entry.outcome {
        StoredProviderIngestTerminalOutcomeV1::FinalizedCompleted {
            manifest_id,
            completion_epoch,
            completed_by,
            committed_transaction_hash,
            finalized_cursor,
        } => {
            if let Some(manifest_id) = manifest_id {
                validate_manifest_id(&entry.authorization, manifest_id)?;
            }
            validate_cursor_after_admission(&entry.authorization, *finalized_cursor)?;
            if *completion_epoch == 0
                || !completion_account_id_fits_canonical_bound(completed_by)
                || committed_transaction_hash.is_some_and(|hash| hash == [0; 32])
            {
                return Err(ProviderIngestOutboxError::InvalidCheckpoint);
            }
        }
        StoredProviderIngestTerminalOutcomeV1::Cancelled {
            observed_finalized_cursor,
            ..
        } => {
            validate_cursor_after_admission(&entry.authorization, *observed_finalized_cursor)?;
        }
        StoredProviderIngestTerminalOutcomeV1::DeadLetter {
            attempts,
            reason,
            last_failure_class,
            observed_finalized_cursor,
            ..
        } => {
            validate_cursor_after_admission(&entry.authorization, *observed_finalized_cursor)?;
            if *attempts == 0
                || (*reason == ProviderIngestDeadLetterReasonV1::RetryExhausted
                    && (*attempts < policy.max_attempts
                        || !last_failure_class.is_retry_exhaustible()))
                || (*reason != ProviderIngestDeadLetterReasonV1::RetryExhausted
                    && *attempts > policy.max_attempts)
                || (*reason != ProviderIngestDeadLetterReasonV1::RetryExhausted
                    && !valid_permanent_failure_pair(*reason, *last_failure_class))
            {
                return Err(ProviderIngestOutboxError::InvalidCheckpoint);
            }
        }
    }
    Ok(())
}

/// Durable provider-ingest state-machine errors.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ProviderIngestOutboxError {
    /// Dedicated policy is zero, inconsistent, or unrepresentable.
    #[error("provider-ingest outbox policy is invalid")]
    InvalidPolicy,
    /// Finalized authorization is malformed or self-inconsistent.
    #[error("provider-ingest authorization is invalid")]
    InvalidAuthorization,
    /// Canonical encoding failed.
    #[error("provider-ingest canonical encoding failed: {0}")]
    CanonicalEncoding(String),
    /// Checkpoint I/O failed before commit.
    #[error("provider-ingest checkpoint failed: {0}")]
    Checkpoint(String),
    /// Another live runtime owns this persistent outbox.
    #[error("provider-ingest checkpoint writer is busy")]
    CheckpointBusy,
    /// Checkpoint is malformed, noncanonical, or from a retired layout.
    #[error("provider-ingest checkpoint is invalid")]
    InvalidCheckpoint,
    /// Configured external checkpoint provider identity or qualification is invalid.
    #[error("provider-ingest checkpoint provider binding is invalid")]
    InvalidCheckpointProviderBinding,
    /// Injected provider identity or qualification differs from configuration.
    #[error("provider-ingest checkpoint provider identity does not match configuration")]
    CheckpointProviderIdentityMismatch,
    /// External sealed checkpoint provider is unavailable.
    #[error("provider-ingest checkpoint provider is unavailable")]
    CheckpointProviderUnavailable,
    /// External sealed checkpoint provider rejected the exact operation.
    #[error("provider-ingest checkpoint provider rejected the operation")]
    CheckpointProviderRejected,
    /// The bounded checkpoint worker could not admit an operation before its deadline.
    #[error("provider-ingest checkpoint provider worker is busy")]
    CheckpointProviderBusy,
    /// A dispatched checkpoint operation lost its worker response.
    #[error("provider-ingest checkpoint provider response was lost")]
    CheckpointProviderResponseLost,
    /// External sealed checkpoint operation exceeded its configured deadline.
    #[error("provider-ingest checkpoint provider operation timed out")]
    CheckpointProviderTimeout,
    /// CAS readback proves that the exact predecessor remains authoritative.
    #[error("provider-ingest sealed checkpoint compare-and-swap left the predecessor unchanged")]
    CheckpointCasUnchanged,
    /// External sealed checkpoint commit cannot be established safely.
    #[error("provider-ingest sealed checkpoint outcome is ambiguous")]
    CheckpointAuthorityAmbiguous,
    /// External sealed checkpoint record is malformed or substituted.
    #[error("provider-ingest sealed checkpoint is invalid")]
    InvalidSealedCheckpoint,
    /// Local/cache state is ahead of, absent from, or too far behind sealed state.
    #[error("provider-ingest checkpoint rollback was detected")]
    CheckpointRollback,
    /// Local/cache and sealed checkpoint histories conflict.
    #[error("provider-ingest checkpoint fork was detected")]
    CheckpointFork,
    /// Canonical checkpoint or signed transaction exceeds its bound.
    #[error("provider-ingest checkpoint exceeds its configured bound")]
    CheckpointTooLarge,
    /// Active capacity or protected terminal-tombstone capacity is exhausted.
    #[error("provider-ingest active or protected terminal capacity is exhausted")]
    CapacityExhausted,
    /// Stable job identity conflicts with different immutable material.
    #[error("provider-ingest job identity conflicts with retained material")]
    IdempotencyConflict,
    /// The same finalized height was presented with another block hash.
    #[error("provider-ingest admission evidence conflicts at the same finalized height")]
    AdmissionEvidenceConflict,
    /// A provider/order identity was reused for different manifest material.
    #[error("provider-ingest provider/order binding conflicts with retained state")]
    OrderBindingConflict,
    /// Sequence allocation overflowed.
    #[error("provider-ingest sequence is exhausted")]
    SequenceExhausted,
    /// Stable job identity is not retained as active.
    #[error("provider-ingest job is unknown or not active")]
    UnknownJob,
    /// An opaque claim owner was zero.
    #[error("provider-ingest source claim owner is invalid")]
    InvalidClaimOwner,
    /// Another unexpired source lease is active.
    #[error("provider-ingest source lease is already held")]
    LeaseAlreadyHeld,
    /// Source claim generation overflowed.
    #[error("provider-ingest source claim generation is exhausted")]
    LeaseGenerationExhausted,
    /// Source claim does not match the exact durable lease.
    #[error("provider-ingest source claim is invalid")]
    InvalidSourceClaim,
    /// Source claim lease expired.
    #[error("provider-ingest source claim expired")]
    SourceClaimExpired,
    /// Retry backoff has not elapsed.
    #[error("provider-ingest retry is not due")]
    RetryNotDue,
    /// Failure class is not valid for the requested transition.
    #[error("provider-ingest failure class is invalid for this transition")]
    InvalidFailureClass,
    /// Canonical manifest identifier is invalid.
    #[error("provider-ingest manifest identifier is invalid")]
    InvalidManifestId,
    /// Attempt accounting overflowed.
    #[error("provider-ingest attempt counter overflowed")]
    AttemptOverflow,
    /// Retry attempts reached the governed bound.
    #[error("provider-ingest retry bound is exhausted")]
    RetryExhausted,
    /// Timestamp arithmetic overflowed.
    #[error("provider-ingest timestamp arithmetic overflowed")]
    TimestampOverflow,
    /// Runtime time must be non-zero for a durable retry or lease transition.
    #[error("provider-ingest runtime timestamp is invalid")]
    InvalidRuntimeTimestamp,
    /// Finalized cursor is zero.
    #[error("provider-ingest finalized cursor is invalid")]
    InvalidFinalizedCursor,
    /// Finalized block creation time is zero and cannot prove transaction expiry.
    #[error("provider-ingest finalized block time is invalid")]
    InvalidFinalizedBlockTime,
    /// Finalized cursor predates or forks retained evidence.
    #[error("provider-ingest finalized cursor is stale or conflicting")]
    StaleFinalizedCursor,
    /// The same finalized cursor was presented with another block creation time.
    #[error("provider-ingest finalized cursor/time snapshot conflicts with retained evidence")]
    FinalizedSnapshotConflict,
    /// Finalized owner/policy observation is internally inconsistent.
    #[error("provider-ingest finalized completion authority observation is invalid")]
    InvalidFinalizedAuthorityObservation,
    /// One finalized cursor was presented with conflicting provider authority.
    #[error("provider-ingest finalized completion authority conflicts at one cursor")]
    FinalizedAuthorityConflict,
    /// Signed transaction is not the exact provider-specific completion.
    #[error("provider-ingest signed completion transaction is invalid")]
    InvalidSignedTransaction,
    /// Prepared completion signing context is malformed or mismatched.
    #[error("provider-ingest completion signing context is invalid")]
    InvalidSigningContext,
    /// Governed completion-signer policy identity, revision, or digest is invalid.
    #[error("provider-ingest completion signer policy is invalid")]
    InvalidSignerPolicy,
    /// Governed signer policy regressed, equivocated, or changed identity.
    #[error("provider-ingest completion signer policy is not a canonical successor")]
    SignerPolicyRollback,
    /// Signer claim does not match the exact durable prepared operation.
    #[error("provider-ingest completion signing claim is invalid")]
    InvalidSigningClaim,
    /// Completion signer-claim generation overflowed.
    #[error("provider-ingest completion signing generation is exhausted")]
    SigningGenerationExhausted,
    /// Caller referenced a different exact transaction.
    #[error("provider-ingest completion transaction hash does not match")]
    TransactionHashMismatch,
    /// Committed-state evidence does not match the retained provider completion.
    #[error("provider-ingest finalized completion evidence is invalid")]
    InvalidCompletionEvidence,
    /// Finalized cancellation evidence does not match the retained binding.
    #[error("provider-ingest finalized cancellation evidence is invalid")]
    InvalidCancellationEvidence,
    /// Requested transition is unsafe from the current crash state.
    #[error("provider-ingest state transition is invalid")]
    InvalidTransition,
    /// Job is already terminal with another outcome.
    #[error("provider-ingest job is already terminal")]
    AlreadyTerminal,
    /// Status page limit is outside the governed bound.
    #[error("provider-ingest status page limit is invalid")]
    InvalidPageLimit,
    /// Runtime mutex was poisoned.
    #[error("provider-ingest outbox state is unavailable")]
    StateUnavailable,
    /// Atomic rename committed but directory durability is uncertain.
    #[error("provider-ingest checkpoint durability is uncertain")]
    DurabilityUncertain,
    /// A prior uncertain write poisoned all further mutation/readback.
    #[error("provider-ingest outbox durability is poisoned")]
    DurabilityPoisoned,
}

impl From<DeliveryTransitionError> for ProviderIngestOutboxError {
    fn from(error: DeliveryTransitionError) -> Self {
        match error {
            DeliveryTransitionError::InvalidFinalizedCursor => Self::InvalidFinalizedCursor,
            DeliveryTransitionError::InvalidTransition => Self::InvalidTransition,
            DeliveryTransitionError::RetryExhausted => Self::RetryExhausted,
        }
    }
}

impl From<ProviderIngestCheckpointExternalErrorV1> for ProviderIngestOutboxError {
    fn from(error: ProviderIngestCheckpointExternalErrorV1) -> Self {
        match error {
            ProviderIngestCheckpointExternalErrorV1::Unavailable => {
                Self::CheckpointProviderUnavailable
            }
            ProviderIngestCheckpointExternalErrorV1::Rejected => Self::CheckpointProviderRejected,
            ProviderIngestCheckpointExternalErrorV1::Ambiguous => {
                Self::CheckpointAuthorityAmbiguous
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::too_many_lines)]
mod tests;
