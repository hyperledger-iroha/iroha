//! Supervised runtime wiring for the committed SoraFS reputation projector.
//!
//! The parent module deliberately owns only deterministic projection. This
//! module supplies the production-side boundaries around it:
//!
//! - exact-anchor native finalized-query polling;
//! - externally sealed durable PoR and provider-attributable stream-token
//!   journal production;
//! - external threshold-signer and Governance DAG acknowledgement
//!   reconciliation;
//! - a bounded durable read projection populated only after authoritative
//!   Governance DAG readback and projector acknowledgement.
//!
//! Every external dependency is identity pinned. No implementation in this
//! module accepts a private key, mutates a local reputation authority, or
//! treats submission success as finality.

#[cfg(test)]
use std::sync::atomic::AtomicU64;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use iroha_config::parameters::validate_production_runtime_handle;
use iroha_data_model::{
    ChainId,
    account::AccountId,
    isi::sorafs::{
        AppendSorafsPorReputationJournalEntry, AppendSorafsStreamTokenReputationJournalEntry,
    },
    query::sorafs::prelude::{
        FindSorafsReputationJournalAuthorityPolicy, FindSorafsReputationJournalEventBySourceId,
    },
    sorafs::{
        capacity::ProviderId,
        moderation_ledger::{
            REPAIR_QUERY_MAX_ITEMS_V1, RepairFinalizedEventCursorV1, RepairFinalizedEventPageV1,
        },
        orderbook::{
            ORDERBOOK_QUERY_MAX_ITEMS_V1, OrderbookFinalizedEventCursorV1,
            OrderbookFinalizedEventPageV1,
        },
        proof_ledger::{
            PROOF_OUTCOME_QUERY_MAX_ITEMS_V1, ProofOutcomeFinalizedEventCursorV1,
            ProofOutcomeFinalizedEventPageV1,
        },
        reputation::{
            PorTerminalOutcomeV1, REPUTATION_JOURNAL_QUERY_MAX_ITEMS_V1,
            ReputationJournalAuthorityPolicyRecordV1, ReputationJournalAuthorityPolicyV1,
            ReputationJournalEntryV1, ReputationJournalEventIdV1,
            ReputationJournalFinalizedCursorV1, ReputationJournalFinalizedEventCursorV1,
            ReputationJournalFinalizedEventPageV1, ReputationJournalFinalizedEventV1,
            ReputationJournalPayloadV1, ReputationJournalSourceIdV1, ReputationJournalSourceKindV1,
            StreamTokenValidationBindingV1, StreamTokenValidationOutcomeV1,
        },
        reserve::{
            RESERVE_QUERY_MAX_ITEMS_V1, ReserveFinalizedEventCursorV1, ReserveFinalizedEventPageV1,
            ReserveProviderAccountPageV1,
        },
    },
};
use norito::{
    DecodeLimits, decode_from_bytes_with_limits,
    derive::{NoritoDeserialize, NoritoSerialize},
};
use sorafs_manifest::{
    GOVERNANCE_DAG_BLOCK_VERSION_V1, GOVERNANCE_LOG_VERSION_V1, GovernanceDagBlockV1,
    GovernanceDagHeadV1, GovernanceLogNodeV1, GovernanceLogPayloadV1, GovernanceLogSignatureV1,
    ReputationSnapshotEventV1, ReputationSnapshotV1,
    reputation::signed::{ReputationSnapshotTrustPolicyV1, SignedReputationSnapshotV1},
    validate_governance_dag_chain_v1,
};
use thiserror::Error;

use super::{
    REPUTATION_INGEST_MAX_PAGES_PER_BATCH_V1, ReputationCommittedEventIdentityV1,
    ReputationCommittedFeedCursorV1, ReputationCommittedFeedV1, ReputationFinalizedBatchV1,
    ReputationFinalizedIdentityV1, ReputationIngestError, ReputationIngestOutcomeV1,
    ReputationIngestPolicyV1, ReputationIngestService, ReputationUnsignedMaterialDeliveryStateV1,
    ReputationUnsignedMaterialDeliveryV1, ReputationUnsignedSigningMaterialV1,
};

use crate::durable_transaction_forwarder::{AtomicCheckpointStore, CheckpointStoreError};
#[cfg(test)]
use iroha_data_model::sorafs::reputation::{
    StreamTokenValidationRequestContextV1, StreamTokenValidationStatusV1,
};

/// Runtime finalized-query policy version.
pub const REPUTATION_FINALIZED_QUERY_POLICY_VERSION_V1: u8 = 1;
/// Journal-producer checkpoint version.
pub const REPUTATION_JOURNAL_PRODUCER_CHECKPOINT_VERSION_V1: u8 = 1;
/// Externally sealed journal-producer checkpoint record version.
pub const REPUTATION_JOURNAL_SEALED_CHECKPOINT_RECORD_VERSION_V1: u8 = 1;
/// Journal transaction-delivery worker policy version.
pub const REPUTATION_JOURNAL_DELIVERY_POLICY_VERSION_V1: u8 = 1;
/// Publication-reconciler checkpoint version.
pub const REPUTATION_PUBLICATION_CHECKPOINT_VERSION_V1: u8 = 1;
/// Governance DAG acknowledgement version.
pub const REPUTATION_GOVERNANCE_DAG_ACKNOWLEDGEMENT_VERSION_V1: u8 = 1;
/// Governance DAG signed-head inclusion readback version.
pub const REPUTATION_GOVERNANCE_DAG_READBACK_VERSION_V1: u8 = 1;
/// Maximum signed Governance DAG blocks accepted in one inclusion readback.
pub const REPUTATION_GOVERNANCE_DAG_MAX_INCLUSION_BLOCKS_V1: usize =
    sorafs_manifest::GOVERNANCE_DAG_CHECKPOINT_WINDOW_BLOCKS_V1;
/// Committed reputation read-projection version.
pub const REPUTATION_COMMITTED_READ_PROJECTION_VERSION_V1: u8 = 1;
/// Maximum authoritative snapshots and matching events retained by the read projection.
pub const REPUTATION_COMMITTED_READ_MAX_EVENTS_V1: usize = 1_024;
/// Maximum independently sequenced gateways retained by the token outbox.
pub const REPUTATION_STREAM_TOKEN_GATEWAY_HEADS_MAX_V1: usize = 1_024;
/// Maximum canonical counted-token admissions retained for bounded replay.
///
/// The dedicated 4,096-row cap is large enough to pin one authenticated head
/// for every allowed gateway while bounding the complete canonical entries
/// retained behind those heads. It is intentionally independent of the much
/// larger generic completed-tombstone limit.
pub const REPUTATION_STREAM_TOKEN_GATEWAY_ADMISSIONS_MAX_V1: usize = 4_096;
/// Canonical durable journal-producer checkpoint file.
pub const REPUTATION_JOURNAL_PRODUCER_CHECKPOINT_FILE_NAME_V1: &str =
    "reputation-journal-producer-v1.to";
/// Canonical durable journal-producer lock file.
pub const REPUTATION_JOURNAL_PRODUCER_LOCK_FILE_NAME_V1: &str =
    "reputation-journal-producer-v1.lock";
/// Canonical durable publication-reconciler checkpoint file.
pub const REPUTATION_PUBLICATION_CHECKPOINT_FILE_NAME_V1: &str =
    "reputation-publication-reconciler-v1.to";
/// Canonical durable publication-reconciler lock file.
pub const REPUTATION_PUBLICATION_LOCK_FILE_NAME_V1: &str =
    "reputation-publication-reconciler-v1.lock";

/// Exact public provider-contract revision accepted by the V1 runtime.
pub const REPUTATION_RUNTIME_PROVIDER_QUALIFICATION_REVISION_V1: u64 = 1;
/// Maximum bytes in a pinned Governance DAG peer identity.
pub const REPUTATION_RUNTIME_MAX_GOVERNANCE_PEER_ID_BYTES_V1: usize = 128;
/// Default hard pending-operation ceiling for the journal producer.
pub const REPUTATION_JOURNAL_PRODUCER_MAX_PENDING_V1: u32 = 65_536;
/// Default hard completed-tombstone ceiling for the journal producer.
pub const REPUTATION_JOURNAL_PRODUCER_MAX_COMPLETED_V1: u32 = 262_144;
/// Default hard dead-letter ceiling for the journal producer.
pub const REPUTATION_JOURNAL_PRODUCER_MAX_DEAD_LETTERS_V1: u32 = 65_536;
/// Default retry ceiling for one journal append.
pub const REPUTATION_JOURNAL_PRODUCER_MAX_ATTEMPTS_V1: u32 = 16;
/// Default hard journal pages consumed by one delivery tick.
pub const REPUTATION_JOURNAL_DELIVERY_MAX_PAGES_PER_TICK_V1: u32 = 64;
/// Default hard submissions begun by one delivery tick.
pub const REPUTATION_JOURNAL_DELIVERY_MAX_SUBMISSIONS_PER_TICK_V1: u32 = 256;
/// Maximum retained recorder-policy revisions in one producer checkpoint.
pub const REPUTATION_JOURNAL_PRODUCER_MAX_POLICY_REVISIONS_V1: usize = 1_024;
/// Maximum canonical journal-producer checkpoint bytes.
pub const REPUTATION_JOURNAL_PRODUCER_MAX_CHECKPOINT_BYTES_V1: u64 = 64 * 1024 * 1024;
/// Maximum canonical framing overhead above the sealed checkpoint bytes.
pub const REPUTATION_JOURNAL_SEALED_CHECKPOINT_MAX_OVERHEAD_BYTES_V1: u64 = 4 * 1024;
/// Maximum fresh finalized source lookups after concurrent outbox mutation.
const NATIVE_SOURCE_REPLAY_MAX_QUERY_ATTEMPTS_V1: usize = 3;
/// Maximum canonical publication-reconciler checkpoint bytes.
pub const REPUTATION_PUBLICATION_MAX_CHECKPOINT_BYTES_V1: u64 = 32 * 1024 * 1024;
/// Minimum accepted checkpoint ceiling for either runtime store.
pub const REPUTATION_RUNTIME_MIN_CHECKPOINT_BYTES_V1: u64 = 64 * 1024;

const RUNTIME_CHECKPOINT_ELEMENT_AMPLIFICATION_LIMIT: usize = 16;
const RUNTIME_CHECKPOINT_ALLOCATION_AMPLIFICATION_LIMIT: usize = 20;
const RUNTIME_CHECKPOINT_ALLOCATION_FIXED_OVERHEAD_BYTES: usize = 2 * 1024 * 1024;
const RUNTIME_CHECKPOINT_MAX_NESTING_DEPTH: usize = 96;
const REPUTATION_JOURNAL_SEALED_CHECKPOINT_REVISION_DOMAIN_V1: &[u8] =
    b"sorafs-reputation-journal-sealed-checkpoint-revision-v1";
const REPUTATION_JOURNAL_CHECKPOINT_DIGEST_DOMAIN_V1: &[u8] =
    b"sorafs-reputation-journal-checkpoint-v1";

/// Payload-free failure returned by an injected runtime dependency.
///
/// The receipt must be stable for an exact failed attempt. It is retained only
/// as an idempotency digest and is safe to expose in status or logs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("external reputation dependency failed")]
pub struct ReputationExternalFailureV1 {
    receipt: [u8; 32],
}

impl ReputationExternalFailureV1 {
    /// Construct a non-inert payload-free failure receipt.
    ///
    /// # Errors
    ///
    /// Returns [`ReputationRuntimeError::InvalidExternalReceipt`] for zero.
    pub fn try_new(receipt: [u8; 32]) -> Result<Self, ReputationRuntimeError> {
        if receipt == [0; 32] {
            return Err(ReputationRuntimeError::InvalidExternalReceipt);
        }
        Ok(Self { receipt })
    }

    /// Return the stable payload-free failure receipt.
    #[must_use]
    pub const fn receipt(self) -> [u8; 32] {
        self.receipt
    }
}

/// Public, non-secret qualification for one reputation runtime provider.
///
/// The revision identifies the V1 provider contract. The digest is supplied
/// by an independently constructed runtime policy rather than learned from the
/// provider at first use. Runtime components require both values to match
/// before and after every external operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReputationRuntimeProviderQualificationV1 {
    revision: u64,
    policy_digest: [u8; 32],
}

impl ReputationRuntimeProviderQualificationV1 {
    /// Construct one provider qualification observation.
    #[must_use]
    pub const fn new(revision: u64, policy_digest: [u8; 32]) -> Self {
        Self {
            revision,
            policy_digest,
        }
    }

    /// Return the exact public provider-contract revision.
    #[must_use]
    pub const fn revision(self) -> u64 {
        self.revision
    }

    /// Return the digest of the independently governed public policy.
    #[must_use]
    pub const fn policy_digest(self) -> [u8; 32] {
        self.policy_digest
    }

    fn is_valid(self) -> bool {
        self.revision != 0 && self.policy_digest != [0; 32]
    }
}

/// Stable identity and qualification shared by every reputation provider.
///
/// Implementations retain credentials, key identifiers, and vendor
/// diagnostics inside their protected boundary. Qualification must fail for
/// unavailable, revoked, stale, or otherwise ineligible providers.
pub trait ReputationRuntimeProviderV1: Send + Sync + fmt::Debug {
    /// Opaque deployment handle, stable for the provider lifetime.
    fn handle(&self) -> &str;

    /// Observe the active public provider revision and policy digest.
    ///
    /// # Errors
    ///
    /// Returns a payload-free receipt when the provider is unavailable,
    /// revoked, stale, or otherwise cannot prove the active qualification.
    fn qualification(
        &self,
    ) -> Result<ReputationRuntimeProviderQualificationV1, ReputationExternalFailureV1>;
}

/// Configured identity of the monotonic journal-checkpoint sealing provider.
///
/// Only the credential-free deployment handle, public contract revision, and
/// public-policy digest cross the configuration boundary. Provider
/// credentials and storage identities remain inside the injected runtime.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReputationJournalCheckpointSealingPolicyV1 {
    provider_handle: String,
    provider_qualification: ReputationRuntimeProviderQualificationV1,
}

impl ReputationJournalCheckpointSealingPolicyV1 {
    /// Construct an exact V1 provider binding.
    ///
    /// # Errors
    ///
    /// Rejects a test-marked or malformed handle, a non-V1 revision, or a zero
    /// public-policy digest.
    pub fn try_new(
        provider_handle: String,
        provider_revision: u64,
        provider_policy_digest: [u8; 32],
    ) -> Result<Self, ReputationRuntimeError> {
        let provider_handle = validate_runtime_handle(provider_handle)?;
        let provider_qualification = ReputationRuntimeProviderQualificationV1::new(
            provider_revision,
            provider_policy_digest,
        );
        if !provider_qualification.is_valid()
            || provider_revision != REPUTATION_RUNTIME_PROVIDER_QUALIFICATION_REVISION_V1
        {
            return Err(ReputationRuntimeError::InvalidRuntimePolicy);
        }
        Ok(Self {
            provider_handle,
            provider_qualification,
        })
    }

    /// Return the stable credential-free provider handle.
    #[must_use]
    pub fn provider_handle(&self) -> &str {
        &self.provider_handle
    }

    /// Return the exact expected public provider qualification.
    #[must_use]
    pub const fn provider_qualification(&self) -> ReputationRuntimeProviderQualificationV1 {
        self.provider_qualification
    }

    /// Revalidate an injected provider against the exact configured identity.
    ///
    /// # Errors
    ///
    /// Fails when the handle, revision, policy digest, or provider readiness
    /// changed.
    pub fn revalidate_provider(
        &self,
        provider: &dyn ReputationJournalCheckpointRuntimeV1,
    ) -> Result<(), ReputationRuntimeError> {
        assert_runtime_provider_qualification(
            self.provider_handle(),
            self.provider_qualification(),
            provider,
        )
    }

    fn validate(&self) -> Result<(), ReputationRuntimeError> {
        Self::try_new(
            self.provider_handle.clone(),
            self.provider_qualification.revision(),
            self.provider_qualification.policy_digest(),
        )
        .map(|_| ())
    }
}

/// Fixed payload-free failure classes for the external sealed checkpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReputationJournalCheckpointExternalErrorV1 {
    /// The sealed checkpoint authority is temporarily unavailable.
    Unavailable,
    /// The authority definitively rejected the exact request.
    Rejected,
    /// The compare-and-swap may have committed.
    Ambiguous,
}

/// Canonical externally sealed record for one complete journal checkpoint.
///
/// The record carries the exact canonical checkpoint bytes rather than a
/// local-store fingerprint. Its deterministic revision authenticates the
/// sequence, predecessor, checkpoint digest, and every checkpoint field,
/// including the compacted replay floor and cumulative eviction count.
#[derive(Debug, Clone, PartialEq, Eq, NoritoSerialize, NoritoDeserialize)]
pub struct ReputationJournalSealedCheckpointRecordV1 {
    version: u8,
    checkpoint_sequence: u64,
    predecessor_checkpoint_digest: Option<[u8; 32]>,
    checkpoint_digest: [u8; 32],
    checkpoint_bytes: Vec<u8>,
    revision: [u8; 32],
}

impl ReputationJournalSealedCheckpointRecordV1 {
    fn new(
        checkpoint_sequence: u64,
        predecessor_checkpoint_digest: Option<[u8; 32]>,
        checkpoint_bytes: Vec<u8>,
    ) -> Result<Self, ReputationRuntimeError> {
        let checkpoint_digest = journal_checkpoint_digest(&checkpoint_bytes)?;
        let mut record = Self {
            version: REPUTATION_JOURNAL_SEALED_CHECKPOINT_RECORD_VERSION_V1,
            checkpoint_sequence,
            predecessor_checkpoint_digest,
            checkpoint_digest,
            checkpoint_bytes,
            revision: [0; 32],
        };
        record.revision = journal_sealed_checkpoint_revision(&record);
        Ok(record)
    }

    /// Return the deterministic compare-and-swap revision.
    #[must_use]
    pub const fn revision(&self) -> [u8; 32] {
        self.revision
    }

    /// Return the authenticated checkpoint sequence.
    #[must_use]
    pub const fn checkpoint_sequence(&self) -> u64 {
        self.checkpoint_sequence
    }

    /// Return the authenticated predecessor checkpoint digest.
    #[must_use]
    pub const fn predecessor_checkpoint_digest(&self) -> Option<[u8; 32]> {
        self.predecessor_checkpoint_digest
    }

    /// Return the digest of the exact canonical checkpoint bytes.
    #[must_use]
    pub const fn checkpoint_digest(&self) -> [u8; 32] {
        self.checkpoint_digest
    }

    /// Return the exact canonical checkpoint bytes.
    #[must_use]
    pub fn checkpoint_bytes(&self) -> &[u8] {
        &self.checkpoint_bytes
    }

    /// Validate bounds, sequence lineage, canonical checkpoint identity, and
    /// the deterministic compare-and-swap revision.
    ///
    /// # Errors
    ///
    /// Rejects malformed, oversized, inert, or substituted records.
    pub fn validate(&self, checkpoint_max_bytes: u64) -> Result<(), ReputationRuntimeError> {
        let valid_lineage = if self.checkpoint_sequence == 1 {
            self.predecessor_checkpoint_digest.is_none()
        } else {
            self.predecessor_checkpoint_digest
                .is_some_and(|digest| digest != [0; 32])
        };
        if checkpoint_max_bytes == 0
            || self.version != REPUTATION_JOURNAL_SEALED_CHECKPOINT_RECORD_VERSION_V1
            || self.checkpoint_sequence == 0
            || !valid_lineage
            || self.checkpoint_digest == [0; 32]
            || self.checkpoint_bytes.is_empty()
            || u64::try_from(self.checkpoint_bytes.len()).unwrap_or(u64::MAX) > checkpoint_max_bytes
            || journal_checkpoint_digest(&self.checkpoint_bytes)? != self.checkpoint_digest
            || journal_sealed_checkpoint_revision(self) != self.revision
        {
            return Err(ReputationRuntimeError::InvalidSealedCheckpoint);
        }
        Ok(())
    }

    /// Encode the bounded canonical Norito record for external storage.
    ///
    /// # Errors
    ///
    /// Rejects malformed records or a wrapper above its hard byte ceiling.
    pub fn to_canonical_bytes(
        &self,
        checkpoint_max_bytes: u64,
    ) -> Result<Vec<u8>, ReputationRuntimeError> {
        self.validate(checkpoint_max_bytes)?;
        let maximum = journal_sealed_checkpoint_max_bytes(checkpoint_max_bytes)?;
        let bytes =
            norito::to_bytes(self).map_err(|_| ReputationRuntimeError::CanonicalEncoding)?;
        if bytes.is_empty() || u64::try_from(bytes.len()).unwrap_or(u64::MAX) > maximum {
            return Err(ReputationRuntimeError::InvalidSealedCheckpoint);
        }
        Ok(bytes)
    }

    /// Decode one bounded exact canonical record returned by external storage.
    ///
    /// # Errors
    ///
    /// Rejects malformed, noncanonical, oversized, or substituted records.
    pub fn from_canonical_bytes(
        bytes: &[u8],
        checkpoint_max_bytes: u64,
    ) -> Result<Self, ReputationRuntimeError> {
        let maximum = journal_sealed_checkpoint_max_bytes(checkpoint_max_bytes)?;
        if bytes.is_empty() || u64::try_from(bytes.len()).unwrap_or(u64::MAX) > maximum {
            return Err(ReputationRuntimeError::InvalidSealedCheckpoint);
        }
        norito::core::from_bytes_view(bytes)
            .map_err(|_| ReputationRuntimeError::InvalidSealedCheckpoint)?;
        let record =
            decode_from_bytes_with_limits::<Self>(bytes, runtime_decode_limits(bytes.len())?)
                .map_err(|_| ReputationRuntimeError::InvalidSealedCheckpoint)?;
        if norito::to_bytes(&record).map_err(|_| ReputationRuntimeError::CanonicalEncoding)?
            != bytes
        {
            return Err(ReputationRuntimeError::InvalidSealedCheckpoint);
        }
        record.validate(checkpoint_max_bytes)?;
        Ok(record)
    }
}

/// Identity-pinned linearizable provider for the journal checkpoint seal.
///
/// Implementations must keep credentials and vendor diagnostics inside their
/// protected boundary, preserve the exact latest canonical record across
/// restarts, and implement a linearizable compare-and-swap on `revision`.
pub trait ReputationJournalCheckpointRuntimeV1: ReputationRuntimeProviderV1 {
    /// Load the exact latest externally sealed record.
    ///
    /// # Errors
    ///
    /// Returns only a fixed payload-free external failure class.
    fn load_latest(
        &self,
    ) -> Result<
        Option<ReputationJournalSealedCheckpointRecordV1>,
        ReputationJournalCheckpointExternalErrorV1,
    >;

    /// Replace the sealed head only if the exact revision is unchanged.
    ///
    /// An uncertain write must return
    /// [`ReputationJournalCheckpointExternalErrorV1::Ambiguous`].
    ///
    /// # Errors
    ///
    /// Returns only a fixed payload-free external failure class.
    fn compare_and_swap_latest(
        &self,
        expected_revision: Option<[u8; 32]>,
        next: &ReputationJournalSealedCheckpointRecordV1,
    ) -> Result<(), ReputationJournalCheckpointExternalErrorV1>;
}

/// One immutable finalized chain view selected for a runtime poll.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReputationFinalizedAnchorV1 {
    /// Exact active chain.
    pub chain_id: ChainId,
    /// Finalized height and hash.
    pub identity: ReputationFinalizedIdentityV1,
    /// Timestamp of that exact finalized block in Unix milliseconds.
    pub finalized_at_unix_ms: u64,
}

impl ReputationFinalizedAnchorV1 {
    fn validate(&self) -> Result<(), ReputationRuntimeError> {
        self.identity
            .validate()
            .map_err(ReputationRuntimeError::Projector)?;
        if self.chain_id.as_str().is_empty()
            || self.finalized_at_unix_ms == 0
            || self.finalized_at_unix_ms == u64::MAX
        {
            return Err(ReputationRuntimeError::InvalidFinalizedAnchor);
        }
        Ok(())
    }
}

/// One source-indexed journal lookup resolved from an immutable finalized view.
///
/// `event = None` is authoritative only when the query provider can prove that
/// the complete source index was available at `anchor`. Providers whose
/// retained archive cannot distinguish absence from pruned history must fail
/// externally instead of returning this view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReputationJournalSourceFinalizedViewV1 {
    /// Exact chain, block identity, and block timestamp of the immutable view.
    pub anchor: ReputationFinalizedAnchorV1,
    /// Latest chain-authoritative event for the requested source, when present.
    pub event: Option<ReputationJournalFinalizedEventV1>,
}

impl ReputationJournalSourceFinalizedViewV1 {
    /// Validate this response against the exact source lookup request.
    ///
    /// # Errors
    ///
    /// Rejects an inert request, another chain or finalized cursor, an anchor
    /// beyond the requested upper bound, or a malformed/substituted event.
    pub fn validate_for_request(
        &self,
        chain_id: &ChainId,
        maximum_height: u64,
        query: FindSorafsReputationJournalEventBySourceId,
    ) -> Result<(), ReputationRuntimeError> {
        if chain_id.as_str().is_empty()
            || maximum_height == 0
            || query.source_id() == ReputationJournalSourceIdV1::ZERO
        {
            return Err(ReputationRuntimeError::InvalidQueryPage);
        }
        self.anchor.validate()?;
        if &self.anchor.chain_id != chain_id {
            return Err(ReputationRuntimeError::ChainIdMismatch);
        }
        if self.anchor.identity.height > maximum_height {
            return Err(ReputationRuntimeError::FinalizedAnchorPastTarget);
        }
        let finalized_cursor = ReputationJournalFinalizedCursorV1 {
            height: self.anchor.identity.height,
            block_hash: self.anchor.identity.block_hash,
            finalized_at_unix_ms: self.anchor.finalized_at_unix_ms,
        };
        finalized_cursor
            .validate()
            .map_err(|_| ReputationRuntimeError::InvalidQueryPage)?;
        if let Some(expected) = query.expected_finalized_cursor() {
            expected
                .validate()
                .map_err(|_| ReputationRuntimeError::InvalidQueryPage)?;
            if expected != finalized_cursor {
                return Err(ReputationRuntimeError::InvalidQueryPage);
            }
        }
        let Some(event) = &self.event else {
            return Ok(());
        };
        event
            .validate(finalized_cursor)
            .map_err(|_| ReputationRuntimeError::InvalidQueryPage)?;
        if event.entry.source_id != query.source_id() {
            return Err(ReputationRuntimeError::InvalidQueryPage);
        }
        Ok(())
    }
}

/// Policy and journal page read from one immutable finalized state view.
///
/// The query adapter must execute
/// [`FindSorafsReputationJournalAuthorityPolicy`] and the journal event query
/// before releasing the same state-view guard. Echoing the finalized cursor
/// makes an accidental current-head/historical-page mix detectable by the
/// worker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReputationJournalDeliveryFinalizedViewV1 {
    /// Exact chain, block identity, and block timestamp of the immutable view.
    pub anchor: ReputationFinalizedAnchorV1,
    /// Complete bounded recorder-policy predecessor chain from revision one
    /// through `authority_policy`, read under the same immutable view guard.
    pub authority_policy_history: Vec<ReputationJournalAuthorityPolicyRecordV1>,
    /// Result of the typed active-policy query at `anchor`.
    pub authority_policy: ReputationJournalAuthorityPolicyRecordV1,
    /// Result of the typed committed-event query at `anchor`.
    pub journal_page: ReputationJournalFinalizedEventPageV1,
}

impl ReputationJournalDeliveryFinalizedViewV1 {
    /// Validate this response against the exact immutable query request.
    ///
    /// This checks the chain and upper-height selection, active authority
    /// policy, finalized block time, journal continuation, requested row
    /// bound, and the journal page's exact finalized cursor as one unit.
    ///
    /// # Errors
    ///
    /// Returns a fail-closed runtime error when any response field is
    /// malformed or does not match the exact request.
    pub fn validate_for_request(
        &self,
        chain_id: &ChainId,
        requested_after: Option<ReputationJournalFinalizedEventCursorV1>,
        requested_limit: u32,
        maximum_height: u64,
    ) -> Result<(), ReputationRuntimeError> {
        let requested_limit = usize::try_from(requested_limit)
            .map_err(|_| ReputationRuntimeError::QueryResourceExhausted)?;
        if requested_limit == 0 || requested_limit > REPUTATION_JOURNAL_QUERY_MAX_ITEMS_V1 {
            return Err(ReputationRuntimeError::QueryResourceExhausted);
        }
        self.anchor.validate()?;
        if &self.anchor.chain_id != chain_id {
            return Err(ReputationRuntimeError::ChainIdMismatch);
        }
        if self.anchor.identity.height > maximum_height {
            return Err(ReputationRuntimeError::FinalizedAnchorPastTarget);
        }
        self.authority_policy
            .validate()
            .map_err(|_| ReputationRuntimeError::InvalidAuthorityPolicy)?;
        if self.authority_policy.activated_at_unix_ms > self.anchor.finalized_at_unix_ms {
            return Err(ReputationRuntimeError::InvalidAuthorityPolicy);
        }
        validate_authority_policy_history(
            &self.authority_policy_history,
            &self.authority_policy,
            self.anchor.finalized_at_unix_ms,
        )?;
        self.journal_page
            .validate_after(requested_after)
            .map_err(|_| ReputationRuntimeError::InvalidQueryPage)?;
        if self.journal_page.events.len() > requested_limit
            || self.journal_page.finalized_cursor.height != self.anchor.identity.height
            || self.journal_page.finalized_cursor.block_hash != self.anchor.identity.block_hash
            || self.journal_page.finalized_cursor.finalized_at_unix_ms
                != self.anchor.finalized_at_unix_ms
        {
            return Err(ReputationRuntimeError::InvalidQueryPage);
        }
        Ok(())
    }
}

fn validate_authority_policy_history(
    history: &[ReputationJournalAuthorityPolicyRecordV1],
    active: &ReputationJournalAuthorityPolicyRecordV1,
    finalized_at_unix_ms: u64,
) -> Result<(), ReputationRuntimeError> {
    if history.is_empty()
        || history.len() > REPUTATION_JOURNAL_PRODUCER_MAX_POLICY_REVISIONS_V1
        || history.last() != Some(active)
    {
        return Err(ReputationRuntimeError::AuthorityPolicyLineage);
    }
    let mut previous: Option<&ReputationJournalAuthorityPolicyRecordV1> = None;
    for record in history {
        record
            .validate()
            .map_err(|_| ReputationRuntimeError::InvalidAuthorityPolicy)?;
        if record.activated_at_unix_ms > finalized_at_unix_ms {
            return Err(ReputationRuntimeError::InvalidAuthorityPolicy);
        }
        match previous {
            None => {
                if record.policy.revision != 1 || record.policy.predecessor_policy_digest.is_some()
                {
                    return Err(ReputationRuntimeError::AuthorityPolicyLineage);
                }
            }
            Some(predecessor)
                if predecessor.policy.revision.checked_add(1) == Some(record.policy.revision)
                    && record.policy.predecessor_policy_digest
                        == Some(predecessor.policy_digest)
                    && predecessor.activated_at_unix_ms <= record.activated_at_unix_ms => {}
            Some(_) => return Err(ReputationRuntimeError::AuthorityPolicyLineage),
        }
        previous = Some(record);
    }
    Ok(())
}

/// Identity-pinned source for all native finalized reputation queries.
///
/// Implementations must execute every page method against the exact `anchor`
/// supplied by the caller. A node that cannot serve the requested immutable
/// view must return a failure rather than silently selecting a newer view.
pub trait ReputationFinalizedQueryV1: ReputationRuntimeProviderV1 {
    /// Return the highest finalized anchor at or below `maximum_height`.
    ///
    /// Once the chain has finalized `maximum_height`, the implementation must
    /// return that exact historical anchor rather than the current head.
    fn finalized_at_or_before(
        &self,
        chain_id: &ChainId,
        maximum_height: u64,
    ) -> Result<ReputationFinalizedAnchorV1, ReputationExternalFailureV1>;

    /// Execute the typed active-policy, complete bounded policy-history, and
    /// journal-page queries in one view.
    ///
    /// Implementations must hold one immutable state-view/archive-generation
    /// guard while resolving all three projections. They must not assemble
    /// this response from separate current-head reads, even when those reads
    /// report the same height.
    fn reputation_journal_delivery_view(
        &self,
        chain_id: &ChainId,
        maximum_height: u64,
        _policy_query: FindSorafsReputationJournalAuthorityPolicy,
        after: Option<ReputationJournalFinalizedEventCursorV1>,
        limit: u32,
    ) -> Result<ReputationJournalDeliveryFinalizedViewV1, ReputationExternalFailureV1>;

    /// Resolve the latest event for one source together with its immutable
    /// finalized anchor.
    ///
    /// The source lookup and anchor selection must occur under one immutable
    /// state-view/archive-generation guard. A provider that cannot prove
    /// authoritative absence because history was pruned must fail.
    fn reputation_journal_event_by_source_id(
        &self,
        chain_id: &ChainId,
        maximum_height: u64,
        query: FindSorafsReputationJournalEventBySourceId,
    ) -> Result<ReputationJournalSourceFinalizedViewV1, ReputationExternalFailureV1>;

    /// Fetch one proof-outcome page after the exclusive cursor.
    fn proof_outcome_page(
        &self,
        anchor: &ReputationFinalizedAnchorV1,
        after: Option<ProofOutcomeFinalizedEventCursorV1>,
        limit: u32,
    ) -> Result<ProofOutcomeFinalizedEventPageV1, ReputationExternalFailureV1>;

    /// Fetch one unified PoR/dispute/token journal page.
    fn reputation_journal_page(
        &self,
        anchor: &ReputationFinalizedAnchorV1,
        after: Option<ReputationJournalFinalizedEventCursorV1>,
        limit: u32,
    ) -> Result<ReputationJournalFinalizedEventPageV1, ReputationExternalFailureV1>;

    /// Fetch one native repair-event page.
    fn repair_page(
        &self,
        anchor: &ReputationFinalizedAnchorV1,
        after: Option<RepairFinalizedEventCursorV1>,
        limit: u32,
    ) -> Result<RepairFinalizedEventPageV1, ReputationExternalFailureV1>;

    /// Fetch one native orderbook-event page.
    fn orderbook_page(
        &self,
        anchor: &ReputationFinalizedAnchorV1,
        after: Option<OrderbookFinalizedEventCursorV1>,
        limit: u32,
    ) -> Result<OrderbookFinalizedEventPageV1, ReputationExternalFailureV1>;

    /// Fetch one native reserve-event page.
    fn reserve_page(
        &self,
        anchor: &ReputationFinalizedAnchorV1,
        after: Option<ReserveFinalizedEventCursorV1>,
        limit: u32,
    ) -> Result<ReserveFinalizedEventPageV1, ReputationExternalFailureV1>;

    /// Fetch one authoritative reserve-provider projection page.
    fn reserve_provider_page(
        &self,
        anchor: &ReputationFinalizedAnchorV1,
        after_provider_id: Option<ProviderId>,
        limit: u32,
    ) -> Result<ReserveProviderAccountPageV1, ReputationExternalFailureV1>;
}

/// Strict construction policy for exact-anchor finalized polling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReputationFinalizedQueryPolicyV1 {
    version: u8,
    chain_id: ChainId,
    window_end_height: u64,
    ingest_policy_digest: [u8; 32],
    query_handle: String,
    query_qualification: ReputationRuntimeProviderQualificationV1,
    page_items: u32,
    max_pages_per_batch: u32,
}

impl ReputationFinalizedQueryPolicyV1 {
    /// Construct the strict V1 polling policy from the exact ingest policy.
    ///
    /// # Errors
    ///
    /// Rejects an invalid ingest policy, handle, page size, or page budget.
    pub fn try_new(
        ingest_policy: &ReputationIngestPolicyV1,
        query_handle: impl Into<String>,
        page_items: u32,
        max_pages_per_batch: u32,
    ) -> Result<Self, ReputationRuntimeError> {
        ingest_policy.validate()?;
        let query_handle = validate_runtime_handle(query_handle.into())?;
        let native_page_ceiling = [
            u32::try_from(PROOF_OUTCOME_QUERY_MAX_ITEMS_V1)
                .map_err(|_| ReputationRuntimeError::InvalidRuntimePolicy)?,
            u32::try_from(REPUTATION_JOURNAL_QUERY_MAX_ITEMS_V1)
                .map_err(|_| ReputationRuntimeError::InvalidRuntimePolicy)?,
            REPAIR_QUERY_MAX_ITEMS_V1,
            ORDERBOOK_QUERY_MAX_ITEMS_V1,
            RESERVE_QUERY_MAX_ITEMS_V1,
        ]
        .into_iter()
        .min()
        .ok_or(ReputationRuntimeError::InvalidRuntimePolicy)?;
        let reserve_projection_pages = ingest_policy
            .max_providers
            .checked_add(RESERVE_QUERY_MAX_ITEMS_V1.saturating_sub(1))
            .and_then(|count| count.checked_div(RESERVE_QUERY_MAX_ITEMS_V1))
            .ok_or(ReputationRuntimeError::InvalidRuntimePolicy)?;
        let minimum_complete_batch_pages = reserve_projection_pages
            .checked_add(5)
            .ok_or(ReputationRuntimeError::InvalidRuntimePolicy)?;
        if page_items == 0
            || page_items > native_page_ceiling
            || max_pages_per_batch < minimum_complete_batch_pages
            || max_pages_per_batch > ingest_policy.max_pages_per_batch
            || max_pages_per_batch > REPUTATION_INGEST_MAX_PAGES_PER_BATCH_V1
        {
            return Err(ReputationRuntimeError::InvalidRuntimePolicy);
        }
        let ingest_policy_digest = ingest_policy.canonical_digest()?;
        Ok(Self {
            version: REPUTATION_FINALIZED_QUERY_POLICY_VERSION_V1,
            chain_id: ingest_policy.chain_id.clone(),
            window_end_height: ingest_policy.window_end_height,
            ingest_policy_digest,
            query_handle,
            query_qualification: ReputationRuntimeProviderQualificationV1::new(
                REPUTATION_RUNTIME_PROVIDER_QUALIFICATION_REVISION_V1,
                ingest_policy_digest,
            ),
            page_items,
            max_pages_per_batch,
        })
    }

    /// Exact active chain selected by the policy.
    #[must_use]
    pub const fn chain_id(&self) -> &ChainId {
        &self.chain_id
    }

    /// Inclusive finalized target for this immutable release window.
    #[must_use]
    pub const fn window_end_height(&self) -> u64 {
        self.window_end_height
    }

    /// Return the independently derived finalized-query qualification.
    #[must_use]
    pub const fn query_qualification(&self) -> ReputationRuntimeProviderQualificationV1 {
        self.query_qualification
    }

    /// Qualify or revalidate the exact finalized-query provider.
    ///
    /// # Errors
    ///
    /// Rejects malformed, test-marked, substituted, stale, or policy-mismatched
    /// providers without exposing provider diagnostics.
    pub fn revalidate_provider(
        &self,
        query: &dyn ReputationFinalizedQueryV1,
    ) -> Result<(), ReputationRuntimeError> {
        assert_runtime_provider_qualification(&self.query_handle, self.query_qualification, query)
    }
}

/// Result of one exact-anchor projector poll.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReputationFinalizedPollOutcomeV1 {
    /// The projector already completed the governed release target.
    Complete,
    /// A coherent batch was durably applied.
    Applied {
        /// Number of new committed events.
        events: u32,
    },
    /// The exact coherent batch was already durable.
    ExactReplay,
}

/// Payload-free status of the supervised finalized-query runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReputationFinalizedRuntimeStatusV1 {
    /// Whether the runtime has completed at least one successful poll.
    pub live: bool,
    /// Whether every required source is complete at the release target.
    pub ready: bool,
    /// Consecutive failed polls since the latest success.
    pub consecutive_failures: u64,
    /// Latest successfully selected finalized identity.
    pub latest_anchor: Option<ReputationFinalizedIdentityV1>,
    /// Payload-free receipt from the latest external query failure.
    pub latest_failure_receipt: Option<[u8; 32]>,
}

#[derive(Debug, Default)]
struct FinalizedSupervisorState {
    live: bool,
    ready: bool,
    consecutive_failures: u64,
    latest_anchor: Option<ReputationFinalizedIdentityV1>,
    latest_failure_receipt: Option<[u8; 32]>,
}

/// Supervised exact-anchor query runner around [`ReputationIngestService`].
#[derive(Debug)]
pub struct ReputationCommittedProjectorRuntimeV1 {
    projector: Arc<ReputationIngestService>,
    policy: ReputationFinalizedQueryPolicyV1,
    query: Arc<dyn ReputationFinalizedQueryV1>,
    state: Mutex<FinalizedSupervisorState>,
    reconcile_lock: Mutex<()>,
}

impl ReputationCommittedProjectorRuntimeV1 {
    /// Bind the exact ingest policy, projector, and identity-pinned query source.
    ///
    /// # Errors
    ///
    /// Construction fails before polling if any policy digest or runtime handle
    /// differs from the supplied production contract.
    pub fn new(
        projector: Arc<ReputationIngestService>,
        ingest_policy: &ReputationIngestPolicyV1,
        policy: ReputationFinalizedQueryPolicyV1,
        query: Arc<dyn ReputationFinalizedQueryV1>,
    ) -> Result<Self, ReputationRuntimeError> {
        ingest_policy.validate()?;
        if policy.version != REPUTATION_FINALIZED_QUERY_POLICY_VERSION_V1
            || policy.chain_id != ingest_policy.chain_id
            || policy.window_end_height != ingest_policy.window_end_height
            || policy.ingest_policy_digest != ingest_policy.canonical_digest()?
            || projector.status()?.policy_digest != policy.ingest_policy_digest
        {
            return Err(ReputationRuntimeError::RuntimeBindingMismatch);
        }
        qualify_runtime_provider(
            &policy.query_handle,
            policy.query_qualification,
            query.as_ref(),
        )?;
        Ok(Self {
            projector,
            policy,
            query,
            state: Mutex::new(FinalizedSupervisorState::default()),
            reconcile_lock: Mutex::new(()),
        })
    }

    /// Poll every physical committed feed through one immutable finalized view.
    ///
    /// This is the unit scheduled by the deployment supervisor. It performs no
    /// sleeping and holds no runtime-state lock while invoking the query source.
    ///
    /// # Errors
    ///
    /// Fails closed for handle substitution, anchor rollback/fork, missed
    /// release target, malformed continuation, resource exhaustion, external
    /// query failure, or projector rejection.
    pub fn reconcile_once(
        &self,
    ) -> Result<ReputationFinalizedPollOutcomeV1, ReputationRuntimeError> {
        let _guard = self
            .reconcile_lock
            .lock()
            .map_err(|_| ReputationRuntimeError::RuntimePoisoned)?;
        let result = self.reconcile_once_inner();
        let mut state = self
            .state
            .lock()
            .map_err(|_| ReputationRuntimeError::RuntimePoisoned)?;
        match &result {
            Ok(outcome) => {
                state.live = true;
                state.consecutive_failures = 0;
                state.latest_failure_receipt = None;
                state.ready = matches!(outcome, ReputationFinalizedPollOutcomeV1::Complete)
                    || projector_ready_at(&self.projector, self.policy.window_end_height)?;
            }
            Err(error) => {
                state.ready = false;
                state.consecutive_failures = state.consecutive_failures.saturating_add(1);
                state.latest_failure_receipt = error.external_receipt();
            }
        }
        result
    }

    /// Return payload-free liveness/readiness state.
    ///
    /// # Errors
    ///
    /// Returns a runtime-lock error if the supervisor state was poisoned.
    pub fn status(&self) -> Result<ReputationFinalizedRuntimeStatusV1, ReputationRuntimeError> {
        let state = self
            .state
            .lock()
            .map_err(|_| ReputationRuntimeError::RuntimePoisoned)?;
        Ok(ReputationFinalizedRuntimeStatusV1 {
            live: state.live,
            ready: state.ready,
            consecutive_failures: state.consecutive_failures,
            latest_anchor: state.latest_anchor,
            latest_failure_receipt: state.latest_failure_receipt,
        })
    }

    fn reconcile_once_inner(
        &self,
    ) -> Result<ReputationFinalizedPollOutcomeV1, ReputationRuntimeError> {
        self.ensure_query_binding()?;
        if projector_ready_at(&self.projector, self.policy.window_end_height)? {
            return Ok(ReputationFinalizedPollOutcomeV1::Complete);
        }

        self.ensure_query_binding()?;
        let anchor_result = self
            .query
            .finalized_at_or_before(&self.policy.chain_id, self.policy.window_end_height);
        self.ensure_query_binding()?;
        let anchor = anchor_result?;
        anchor.validate()?;
        if anchor.chain_id != self.policy.chain_id {
            return Err(ReputationRuntimeError::ChainIdMismatch);
        }
        if anchor.identity.height > self.policy.window_end_height {
            return Err(ReputationRuntimeError::FinalizedAnchorPastTarget);
        }
        self.validate_anchor_progress(&anchor)?;

        let cursors = committed_cursor_inventory(&self.projector)?;
        let mut page_budget = PageBudget::new(self.policy.max_pages_per_batch);
        let proof_pages = self.collect_proof_pages(
            &anchor,
            cursor_after(&cursors, ReputationCommittedFeedV1::Proof)?,
            &mut page_budget,
        )?;
        let journal_pages = self.collect_journal_pages(
            &anchor,
            cursor_after(&cursors, ReputationCommittedFeedV1::Journal)?,
            &mut page_budget,
        )?;
        let repair_pages = self.collect_repair_pages(
            &anchor,
            cursor_after(&cursors, ReputationCommittedFeedV1::Repair)?,
            &mut page_budget,
        )?;
        let orderbook_pages = self.collect_orderbook_pages(
            &anchor,
            cursor_after(&cursors, ReputationCommittedFeedV1::Orderbook)?,
            &mut page_budget,
        )?;
        let reserve_pages = self.collect_reserve_pages(
            &anchor,
            cursor_after(&cursors, ReputationCommittedFeedV1::Reserve)?,
            &mut page_budget,
        )?;
        let reserve_provider_pages = if reserve_pages.last().is_some_and(|page| !page.has_more) {
            self.collect_reserve_provider_pages(&anchor, &mut page_budget)?
        } else {
            Vec::new()
        };

        let outcome = self
            .projector
            .ingest_finalized_batch(ReputationFinalizedBatchV1 {
                chain_id: self.policy.chain_id.clone(),
                finalized_at_unix_ms: anchor.finalized_at_unix_ms,
                proof_pages,
                journal_pages,
                repair_pages,
                orderbook_pages,
                reserve_pages,
                reserve_provider_pages,
            })?;
        let mut state = self
            .state
            .lock()
            .map_err(|_| ReputationRuntimeError::RuntimePoisoned)?;
        state.latest_anchor = Some(anchor.identity);
        drop(state);
        Ok(match outcome {
            ReputationIngestOutcomeV1::Applied { events } => {
                ReputationFinalizedPollOutcomeV1::Applied { events }
            }
            ReputationIngestOutcomeV1::ExactReplay => ReputationFinalizedPollOutcomeV1::ExactReplay,
        })
    }

    fn ensure_query_binding(&self) -> Result<(), ReputationRuntimeError> {
        self.policy.revalidate_provider(self.query.as_ref())
    }

    fn validate_anchor_progress(
        &self,
        anchor: &ReputationFinalizedAnchorV1,
    ) -> Result<(), ReputationRuntimeError> {
        let status = self.projector.status()?;
        if status.policy_digest != self.policy.ingest_policy_digest {
            return Err(ReputationRuntimeError::RuntimeBindingChanged);
        }
        if let Some(previous) = status.latest_finalized {
            if anchor.identity.height < previous.height
                || anchor.finalized_at_unix_ms < status.latest_finalized_at_unix_ms
            {
                return Err(ReputationRuntimeError::FinalizedRollback);
            }
            if anchor.identity.height == previous.height
                && (anchor.identity.block_hash != previous.block_hash
                    || anchor.finalized_at_unix_ms != status.latest_finalized_at_unix_ms)
            {
                return Err(ReputationRuntimeError::FinalizedFork);
            }
        }
        Ok(())
    }

    fn collect_proof_pages(
        &self,
        anchor: &ReputationFinalizedAnchorV1,
        after: Option<ReputationCommittedEventIdentityV1>,
        budget: &mut PageBudget,
    ) -> Result<Vec<ProofOutcomeFinalizedEventPageV1>, ReputationRuntimeError> {
        let after = after.map(proof_cursor);
        budget.take()?;
        self.ensure_query_binding()?;
        let page_result = self
            .query
            .proof_outcome_page(anchor, after, self.policy.page_items);
        self.ensure_query_binding()?;
        let page = page_result?;
        validate_event_page(
            anchor.identity,
            after.map(committed_from_proof_cursor),
            page.events.len(),
            page.has_more,
            page.next_after.map(committed_from_proof_cursor),
            page.events
                .last()
                .map(|event| committed_from_proof_cursor(event.cursor())),
            page.finalized_cursor.height,
            page.finalized_cursor.block_hash,
            self.policy.page_items,
        )?;
        Ok(vec![page])
    }

    fn collect_journal_pages(
        &self,
        anchor: &ReputationFinalizedAnchorV1,
        after: Option<ReputationCommittedEventIdentityV1>,
        budget: &mut PageBudget,
    ) -> Result<Vec<ReputationJournalFinalizedEventPageV1>, ReputationRuntimeError> {
        let after = after.map(journal_cursor);
        budget.take()?;
        self.ensure_query_binding()?;
        let page_result = self
            .query
            .reputation_journal_page(anchor, after, self.policy.page_items);
        self.ensure_query_binding()?;
        let page = page_result?;
        page.validate_after(after)
            .map_err(|_| ReputationRuntimeError::InvalidQueryPage)?;
        if page.finalized_cursor
            != (ReputationJournalFinalizedCursorV1 {
                height: anchor.identity.height,
                block_hash: anchor.identity.block_hash,
                finalized_at_unix_ms: anchor.finalized_at_unix_ms,
            })
            || page.events.len()
                > usize::try_from(self.policy.page_items)
                    .map_err(|_| ReputationRuntimeError::QueryResourceExhausted)?
        {
            return Err(ReputationRuntimeError::InvalidQueryPage);
        }
        Ok(vec![page])
    }

    fn collect_repair_pages(
        &self,
        anchor: &ReputationFinalizedAnchorV1,
        after: Option<ReputationCommittedEventIdentityV1>,
        budget: &mut PageBudget,
    ) -> Result<Vec<RepairFinalizedEventPageV1>, ReputationRuntimeError> {
        let after = after.map(repair_cursor);
        budget.take()?;
        self.ensure_query_binding()?;
        let page_result = self
            .query
            .repair_page(anchor, after, self.policy.page_items);
        self.ensure_query_binding()?;
        let page = page_result?;
        validate_event_page(
            anchor.identity,
            after.map(committed_from_repair_cursor),
            page.events.len(),
            page.has_more,
            page.next_after.map(committed_from_repair_cursor),
            page.events
                .last()
                .map(|event| committed_from_repair_cursor(event.cursor())),
            page.finalized_cursor.height,
            page.finalized_cursor.block_hash,
            self.policy.page_items,
        )?;
        Ok(vec![page])
    }

    fn collect_orderbook_pages(
        &self,
        anchor: &ReputationFinalizedAnchorV1,
        after: Option<ReputationCommittedEventIdentityV1>,
        budget: &mut PageBudget,
    ) -> Result<Vec<OrderbookFinalizedEventPageV1>, ReputationRuntimeError> {
        let after = after.map(orderbook_cursor);
        budget.take()?;
        self.ensure_query_binding()?;
        let page_result = self
            .query
            .orderbook_page(anchor, after, self.policy.page_items);
        self.ensure_query_binding()?;
        let page = page_result?;
        validate_event_page(
            anchor.identity,
            after.map(committed_from_orderbook_cursor),
            page.events.len(),
            page.has_more,
            page.next_after.map(committed_from_orderbook_cursor),
            page.events
                .last()
                .map(|event| committed_from_orderbook_cursor(event.cursor())),
            page.finalized_cursor.height,
            page.finalized_cursor.block_hash,
            self.policy.page_items,
        )?;
        Ok(vec![page])
    }

    fn collect_reserve_pages(
        &self,
        anchor: &ReputationFinalizedAnchorV1,
        after: Option<ReputationCommittedEventIdentityV1>,
        budget: &mut PageBudget,
    ) -> Result<Vec<ReserveFinalizedEventPageV1>, ReputationRuntimeError> {
        let after = after.map(reserve_cursor);
        budget.take()?;
        self.ensure_query_binding()?;
        let page_result = self
            .query
            .reserve_page(anchor, after, self.policy.page_items);
        self.ensure_query_binding()?;
        let page = page_result?;
        validate_event_page(
            anchor.identity,
            after.map(committed_from_reserve_cursor),
            page.events.len(),
            page.has_more,
            page.next_after.map(committed_from_reserve_cursor),
            page.events
                .last()
                .map(|event| committed_from_reserve_cursor(event.cursor())),
            page.finalized_cursor.height,
            page.finalized_cursor.block_hash,
            self.policy.page_items,
        )?;
        Ok(vec![page])
    }

    fn collect_reserve_provider_pages(
        &self,
        anchor: &ReputationFinalizedAnchorV1,
        budget: &mut PageBudget,
    ) -> Result<Vec<ReserveProviderAccountPageV1>, ReputationRuntimeError> {
        let mut after = None;
        let mut pages = Vec::new();
        loop {
            budget.take()?;
            self.ensure_query_binding()?;
            let page_result =
                self.query
                    .reserve_provider_page(anchor, after, RESERVE_QUERY_MAX_ITEMS_V1);
            self.ensure_query_binding()?;
            let page = page_result?;
            if page.finalized_cursor.height != anchor.identity.height
                || page.finalized_cursor.block_hash != anchor.identity.block_hash
                || page.accounts.len()
                    > usize::try_from(RESERVE_QUERY_MAX_ITEMS_V1)
                        .map_err(|_| ReputationRuntimeError::QueryResourceExhausted)?
            {
                return Err(ReputationRuntimeError::InvalidQueryPage);
            }
            let last = page
                .accounts
                .last()
                .map(|account| account.terms.provider_id);
            match (page.has_more, page.next_after, last) {
                (true, Some(next), Some(last)) if Some(next) != after && next == last => {}
                (false, None, _) => {}
                _ => return Err(ReputationRuntimeError::InvalidQueryContinuation),
            }
            let has_more = page.has_more;
            after = page.next_after;
            pages.push(page);
            if !has_more {
                return Ok(pages);
            }
        }
    }
}

#[derive(Debug)]
struct PageBudget {
    remaining: u32,
}

impl PageBudget {
    const fn new(remaining: u32) -> Self {
        Self { remaining }
    }

    fn take(&mut self) -> Result<(), ReputationRuntimeError> {
        self.remaining = self
            .remaining
            .checked_sub(1)
            .ok_or(ReputationRuntimeError::QueryResourceExhausted)?;
        Ok(())
    }
}

#[allow(clippy::too_many_arguments)]
fn validate_event_page(
    target: ReputationFinalizedIdentityV1,
    requested_after: Option<ReputationCommittedEventIdentityV1>,
    event_count: usize,
    has_more: bool,
    next_after: Option<ReputationCommittedEventIdentityV1>,
    last_event: Option<ReputationCommittedEventIdentityV1>,
    page_height: u64,
    page_hash: [u8; 32],
    page_items: u32,
) -> Result<(), ReputationRuntimeError> {
    if page_height != target.height
        || page_hash != target.block_hash
        || event_count
            > usize::try_from(page_items)
                .map_err(|_| ReputationRuntimeError::QueryResourceExhausted)?
    {
        return Err(ReputationRuntimeError::InvalidQueryPage);
    }
    match (has_more, next_after, last_event) {
        (true, Some(next), Some(last))
            if next == last && requested_after.is_none_or(|after| next > after) => {}
        (false, None, _) => {}
        _ => return Err(ReputationRuntimeError::InvalidQueryContinuation),
    }
    Ok(())
}

fn committed_cursor_inventory(
    projector: &ReputationIngestService,
) -> Result<Vec<ReputationCommittedFeedCursorV1>, ReputationRuntimeError> {
    let cursors = projector.committed_feed_cursors()?;
    if cursors.len() != 5 {
        return Err(ReputationRuntimeError::InvalidCursorInventory);
    }
    let feeds = cursors
        .iter()
        .map(|cursor| cursor.feed)
        .collect::<BTreeSet<_>>();
    if feeds.len() != 5 {
        return Err(ReputationRuntimeError::InvalidCursorInventory);
    }
    Ok(cursors)
}

fn cursor_after(
    cursors: &[ReputationCommittedFeedCursorV1],
    feed: ReputationCommittedFeedV1,
) -> Result<Option<ReputationCommittedEventIdentityV1>, ReputationRuntimeError> {
    cursors
        .iter()
        .find(|cursor| cursor.feed == feed)
        .map(|cursor| cursor.after)
        .ok_or(ReputationRuntimeError::InvalidCursorInventory)
}

fn projector_ready_at(
    projector: &ReputationIngestService,
    target_height: u64,
) -> Result<bool, ReputationRuntimeError> {
    let status = projector.status()?;
    Ok(status
        .latest_finalized
        .is_some_and(|identity| identity.height == target_height)
        && status.missing_sources.is_empty())
}

const fn proof_cursor(
    cursor: ReputationCommittedEventIdentityV1,
) -> ProofOutcomeFinalizedEventCursorV1 {
    ProofOutcomeFinalizedEventCursorV1 {
        sequence: cursor.sequence,
        block_height: cursor.block_height,
        block_hash: cursor.block_hash,
        event_index: cursor.event_index,
    }
}

const fn journal_cursor(
    cursor: ReputationCommittedEventIdentityV1,
) -> ReputationJournalFinalizedEventCursorV1 {
    ReputationJournalFinalizedEventCursorV1 {
        sequence: cursor.sequence,
        block_height: cursor.block_height,
        block_hash: cursor.block_hash,
        event_index: cursor.event_index,
    }
}

const fn repair_cursor(cursor: ReputationCommittedEventIdentityV1) -> RepairFinalizedEventCursorV1 {
    RepairFinalizedEventCursorV1 {
        sequence: cursor.sequence,
        block_height: cursor.block_height,
        block_hash: cursor.block_hash,
        event_index: cursor.event_index,
    }
}

const fn orderbook_cursor(
    cursor: ReputationCommittedEventIdentityV1,
) -> OrderbookFinalizedEventCursorV1 {
    OrderbookFinalizedEventCursorV1 {
        sequence: cursor.sequence,
        block_height: cursor.block_height,
        block_hash: cursor.block_hash,
        event_index: cursor.event_index,
    }
}

const fn reserve_cursor(
    cursor: ReputationCommittedEventIdentityV1,
) -> ReserveFinalizedEventCursorV1 {
    ReserveFinalizedEventCursorV1 {
        sequence: cursor.sequence,
        block_height: cursor.block_height,
        block_hash: cursor.block_hash,
        event_index: cursor.event_index,
    }
}

const fn committed_from_proof_cursor(
    cursor: ProofOutcomeFinalizedEventCursorV1,
) -> ReputationCommittedEventIdentityV1 {
    ReputationCommittedEventIdentityV1 {
        sequence: cursor.sequence,
        block_height: cursor.block_height,
        block_hash: cursor.block_hash,
        event_index: cursor.event_index,
    }
}

const fn committed_from_journal_cursor(
    cursor: ReputationJournalFinalizedEventCursorV1,
) -> ReputationCommittedEventIdentityV1 {
    ReputationCommittedEventIdentityV1 {
        sequence: cursor.sequence,
        block_height: cursor.block_height,
        block_hash: cursor.block_hash,
        event_index: cursor.event_index,
    }
}

const fn committed_from_repair_cursor(
    cursor: RepairFinalizedEventCursorV1,
) -> ReputationCommittedEventIdentityV1 {
    ReputationCommittedEventIdentityV1 {
        sequence: cursor.sequence,
        block_height: cursor.block_height,
        block_hash: cursor.block_hash,
        event_index: cursor.event_index,
    }
}

const fn committed_from_orderbook_cursor(
    cursor: OrderbookFinalizedEventCursorV1,
) -> ReputationCommittedEventIdentityV1 {
    ReputationCommittedEventIdentityV1 {
        sequence: cursor.sequence,
        block_height: cursor.block_height,
        block_hash: cursor.block_hash,
        event_index: cursor.event_index,
    }
}

const fn committed_from_reserve_cursor(
    cursor: ReserveFinalizedEventCursorV1,
) -> ReputationCommittedEventIdentityV1 {
    ReputationCommittedEventIdentityV1 {
        sequence: cursor.sequence,
        block_height: cursor.block_height,
        block_hash: cursor.block_hash,
        event_index: cursor.event_index,
    }
}

/// Strict durable-outbox policy for native reputation-journal producers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReputationJournalProducerPolicyV1 {
    chain_id: ChainId,
    authority_policy: ReputationJournalAuthorityPolicyV1,
    authority_policy_digest: [u8; 32],
    max_pending: u32,
    max_completed: u32,
    max_dead_letters: u32,
    max_attempts: u32,
    checkpoint_max_bytes: u64,
}

impl ReputationJournalProducerPolicyV1 {
    /// Construct the bounded first-release producer policy.
    ///
    /// # Errors
    ///
    /// Rejects an inert chain, invalid recorder policy, or unsafe bound.
    pub fn strict_v1(
        chain_id: ChainId,
        authority_policy: ReputationJournalAuthorityPolicyV1,
    ) -> Result<Self, ReputationRuntimeError> {
        let authority_policy_digest = authority_policy
            .canonical_digest()
            .map_err(|_| ReputationRuntimeError::InvalidRuntimePolicy)?;
        let policy = Self {
            chain_id,
            authority_policy,
            authority_policy_digest,
            max_pending: REPUTATION_JOURNAL_PRODUCER_MAX_PENDING_V1,
            max_completed: REPUTATION_JOURNAL_PRODUCER_MAX_COMPLETED_V1,
            max_dead_letters: REPUTATION_JOURNAL_PRODUCER_MAX_DEAD_LETTERS_V1,
            max_attempts: REPUTATION_JOURNAL_PRODUCER_MAX_ATTEMPTS_V1,
            checkpoint_max_bytes: REPUTATION_JOURNAL_PRODUCER_MAX_CHECKPOINT_BYTES_V1,
        };
        policy.validate()?;
        Ok(policy)
    }

    fn validate(&self) -> Result<(), ReputationRuntimeError> {
        self.authority_policy
            .validate()
            .map_err(|_| ReputationRuntimeError::InvalidRuntimePolicy)?;
        if self.chain_id.as_str().is_empty()
            || self.chain_id.as_str().len() > super::REPUTATION_INGEST_MAX_CHAIN_ID_BYTES_V1
            || self.authority_policy_digest == [0; 32]
            || self.authority_policy.canonical_digest().ok() != Some(self.authority_policy_digest)
            || self.max_pending == 0
            || self.max_pending > REPUTATION_JOURNAL_PRODUCER_MAX_PENDING_V1
            || self.max_completed == 0
            || self.max_completed > REPUTATION_JOURNAL_PRODUCER_MAX_COMPLETED_V1
            || self.max_dead_letters == 0
            || self.max_dead_letters > REPUTATION_JOURNAL_PRODUCER_MAX_DEAD_LETTERS_V1
            || self.max_attempts == 0
            || self.max_attempts > REPUTATION_JOURNAL_PRODUCER_MAX_ATTEMPTS_V1
            || self.checkpoint_max_bytes < REPUTATION_RUNTIME_MIN_CHECKPOINT_BYTES_V1
            || self.checkpoint_max_bytes > REPUTATION_JOURNAL_PRODUCER_MAX_CHECKPOINT_BYTES_V1
        {
            return Err(ReputationRuntimeError::InvalidRuntimePolicy);
        }
        Ok(())
    }

    fn digest(&self) -> Result<[u8; 32], ReputationRuntimeError> {
        self.validate()?;
        hash_canonical(
            b"sorafs-reputation-journal-producer-policy-v1",
            &ReputationJournalProducerPolicyDigestMaterialV1 {
                chain_id: self.chain_id.clone(),
                max_pending: self.max_pending,
                max_completed: self.max_completed,
                max_dead_letters: self.max_dead_letters,
                max_attempts: self.max_attempts,
                checkpoint_max_bytes: self.checkpoint_max_bytes,
            },
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, NoritoSerialize, NoritoDeserialize)]
struct ReputationJournalProducerPolicyDigestMaterialV1 {
    chain_id: ChainId,
    max_pending: u32,
    max_completed: u32,
    max_dead_letters: u32,
    max_attempts: u32,
    checkpoint_max_bytes: u64,
}

/// Durable crash state of one native journal append.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, NoritoSerialize, NoritoDeserialize,
)]
pub enum ReputationJournalDeliveryStateV1 {
    /// No submission may have happened.
    Ready,
    /// Exact semantic material may have reached a submitter; query before retry.
    Ambiguous,
    /// A submitter accepted the exact append; finality remains authoritative.
    Submitted,
}

/// Exact native append exposed by the durable producer outbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReputationJournalAppendInstructionV1 {
    /// Native PoR terminal append.
    Por(AppendSorafsPorReputationJournalEntry),
    /// Native provider-attributable stream-token append.
    StreamToken(AppendSorafsStreamTokenReputationJournalEntry),
}

/// Durable journal submission projection returned to an external transaction worker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReputationJournalSubmissionV1 {
    /// Monotonic local outbox sequence.
    pub sequence: u64,
    /// Exact active chain.
    pub chain_id: ChainId,
    /// Exact governed transaction authority.
    pub authority: AccountId,
    /// Content-derived ledger event identity.
    pub event_id: ReputationJournalEventIdV1,
    /// Native source identity used for conflict rejection.
    pub source_id: ReputationJournalSourceIdV1,
    /// Current crash-safe delivery state.
    pub state: ReputationJournalDeliveryStateV1,
    /// Bounded attempts consumed.
    pub attempts: u32,
    /// Native typed instruction; an external signer builds the transaction.
    pub instruction: ReputationJournalAppendInstructionV1,
}

/// Payload-free journal outbox row safe to inspect before submission begins.
///
/// The native instruction is deliberately absent. Call
/// [`ReputationJournalProducerOutboxV1::begin_submission`] to durably enter
/// [`ReputationJournalDeliveryStateV1::Ambiguous`] before exact transaction
/// material is exposed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReputationJournalPendingV1 {
    /// Monotonic local outbox sequence.
    pub sequence: u64,
    /// Content-derived ledger event identity.
    pub event_id: ReputationJournalEventIdV1,
    /// Native source identity used for conflict rejection.
    pub source_id: ReputationJournalSourceIdV1,
    /// Current crash-safe delivery state.
    pub state: ReputationJournalDeliveryStateV1,
    /// Bounded attempts consumed.
    pub attempts: u32,
    /// Exact finalized identity captured before any submission material was exposed.
    pub baseline_finalized: Option<ReputationFinalizedIdentityV1>,
}

/// Payload-free terminal journal outbox row retained for operator recovery.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReputationJournalDeadLetterV1 {
    /// Monotonic local outbox sequence.
    pub sequence: u64,
    /// Content-derived ledger event identity.
    pub event_id: ReputationJournalEventIdV1,
    /// Native source identity used for conflict rejection.
    pub source_id: ReputationJournalSourceIdV1,
    /// Governed attempt ceiling consumed by this row.
    pub attempts: u32,
    /// Number of distinct payload-free failure receipts retained.
    pub failure_receipts: u32,
}

/// Payload-free durable journal producer status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReputationJournalProducerStatusV1 {
    /// Rows that can begin a bounded submission attempt.
    pub ready: u32,
    /// Rows requiring committed-state reconciliation before retry.
    pub ambiguous: u32,
    /// Rows accepted by a submitter but not yet observed finalized.
    pub submitted: u32,
    /// Exact committed tombstones retained in the bounded replay suffix.
    pub completed: u32,
    /// Terminal rows awaiting governed operator handling.
    pub dead_letters: u32,
    /// Next monotonic local outbox sequence.
    pub next_sequence: u64,
}

/// Payload-free durable position of the committed-journal scanner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReputationJournalScanStatusV1 {
    /// Exclusive committed-event cursor already reconciled.
    pub after: Option<ReputationJournalFinalizedEventCursorV1>,
    /// Latest exact finalized view durably scanned.
    pub finalized: Option<ReputationJournalFinalizedCursorV1>,
    /// Whether the scanner consumed the terminal page at `finalized`.
    pub caught_up: bool,
    /// Canonical digest of the policy currently used for new Ready rows.
    pub active_authority_policy_digest: [u8; 32],
    /// Active recorder-policy revision.
    pub active_authority_policy_revision: u64,
}

/// Result of binding the outbox to an exact finalized authority policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReputationJournalPolicySyncOutcomeV1 {
    /// The exact active record was already durable.
    ExactReplay,
    /// The configured bootstrap policy was bound to its first ledger record.
    Initialized,
    /// A direct successor was activated and unsigned Ready rows were rebound.
    Rotated {
        /// Number of never-exposed rows rebound to the successor.
        rebound_ready: u32,
    },
}

/// Result of durably enqueuing one canonical native journal append.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReputationJournalEnqueueOutcomeV1 {
    /// A new append was durably inserted.
    Inserted {
        /// Content-derived event identity.
        event_id: ReputationJournalEventIdV1,
    },
    /// The exact source event was already retained.
    ExactReplay {
        /// Content-derived event identity.
        event_id: ReputationJournalEventIdV1,
    },
}

/// Result of filtering and durably admitting one typed stream-token outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamTokenReputationAdmissionOutcomeV1 {
    /// A provider-attributable outcome entered the durable journal outbox.
    Enqueued(ReputationJournalEnqueueOutcomeV1),
    /// The typed outcome is intentionally excluded from provider reputation.
    NotCounted,
}

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct StreamTokenCountedValidationV1 {
    token_body_digest: [u8; 32],
    token_key_version: u32,
    validated_at_unix_ms: u64,
    status: StreamTokenValidationStatusV1,
}

/// Result of a durable journal-delivery transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReputationJournalDeliveryOutcomeV1 {
    /// The entry remains available for a bounded retry.
    RetryReady {
        /// Attempts already consumed.
        attempts: u32,
    },
    /// The entry reached its bounded terminal dead-letter state.
    DeadLettered {
        /// Attempts consumed.
        attempts: u32,
    },
    /// The exact transition receipt was already retained.
    ExactReplay,
    /// The exact committed event was acknowledged and tombstoned.
    Committed,
}

#[derive(Debug, Clone, PartialEq, Eq, NoritoSerialize, NoritoDeserialize)]
struct StoredReputationJournalDeliveryV1 {
    sequence: u64,
    entry_digest: [u8; 32],
    source_material_digest: [u8; 32],
    entry: ReputationJournalEntryV1,
    state: ReputationJournalDeliveryStateV1,
    attempts: u32,
    baseline_finalized: Option<ReputationFinalizedIdentityV1>,
    failure_receipts: Vec<[u8; 32]>,
}

impl StoredReputationJournalDeliveryV1 {
    const fn pending_status(&self) -> ReputationJournalPendingV1 {
        ReputationJournalPendingV1 {
            sequence: self.sequence,
            event_id: self.entry.event_id,
            source_id: self.entry.source_id,
            state: self.state,
            attempts: self.attempts,
            baseline_finalized: self.baseline_finalized,
        }
    }

    fn submission(
        &self,
        chain_id: &ChainId,
    ) -> Result<ReputationJournalSubmissionV1, ReputationRuntimeError> {
        Ok(ReputationJournalSubmissionV1 {
            sequence: self.sequence,
            chain_id: chain_id.clone(),
            authority: self.entry.recorded_by.clone(),
            event_id: self.entry.event_id,
            source_id: self.entry.source_id,
            state: self.state,
            attempts: self.attempts,
            instruction: instruction_for_entry(&self.entry)?,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, NoritoSerialize, NoritoDeserialize)]
struct StoredReputationJournalCompletionV1 {
    sequence: u64,
    event_id: ReputationJournalEventIdV1,
    source_id: ReputationJournalSourceIdV1,
    entry_digest: [u8; 32],
    source_material_digest: [u8; 32],
    committed: ReputationCommittedEventIdentityV1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, NoritoSerialize, NoritoDeserialize)]
struct StoredReputationJournalObservationV1 {
    event_id: ReputationJournalEventIdV1,
    source_id: ReputationJournalSourceIdV1,
    entry_digest: [u8; 32],
    source_material_digest: [u8; 32],
    committed: ReputationCommittedEventIdentityV1,
}

#[derive(Debug, Clone, PartialEq, Eq, NoritoSerialize, NoritoDeserialize)]
struct StoredReputationJournalDeadLetterV1 {
    sequence: u64,
    event_id: ReputationJournalEventIdV1,
    source_id: ReputationJournalSourceIdV1,
    entry_digest: [u8; 32],
    source_material_digest: [u8; 32],
    attempts: u32,
    failure_receipts: Vec<[u8; 32]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, NoritoSerialize, NoritoDeserialize)]
struct StoredStreamTokenGatewayHeadV1 {
    binding: StreamTokenValidationBindingV1,
    admission_digest: [u8; 32],
    event_id: ReputationJournalEventIdV1,
}

#[derive(Debug, Clone, PartialEq, Eq, NoritoSerialize, NoritoDeserialize)]
struct StoredStreamTokenGatewayAdmissionV1 {
    binding: StreamTokenValidationBindingV1,
    admission_digest: [u8; 32],
    event_id: ReputationJournalEventIdV1,
    entry: ReputationJournalEntryV1,
}

#[derive(Debug, Clone, PartialEq, Eq, NoritoSerialize, NoritoDeserialize)]
struct ReputationJournalProducerCheckpointV1 {
    version: u8,
    policy_digest: [u8; 32],
    authority_policies: Vec<ReputationJournalAuthorityPolicyV1>,
    authority_policy_records: Vec<ReputationJournalAuthorityPolicyRecordV1>,
    active_authority_policy_record: Option<ReputationJournalAuthorityPolicyRecordV1>,
    observed_journal_after: Option<ReputationJournalFinalizedEventCursorV1>,
    observed_finalized: Option<ReputationJournalFinalizedCursorV1>,
    journal_scan_caught_up: bool,
    // Exact newest committed identity removed by count compaction.
    source_replay_evicted_committed: Option<ReputationCommittedEventIdentityV1>,
    // Cumulative monotonic count of committed identities removed by compaction.
    source_replay_eviction_count: u64,
    last_assigned_sequence: u64,
    next_sequence: u64,
    pending: Vec<StoredReputationJournalDeliveryV1>,
    completed: Vec<StoredReputationJournalCompletionV1>,
    observed: Vec<StoredReputationJournalObservationV1>,
    dead_letters: Vec<StoredReputationJournalDeadLetterV1>,
    stream_token_gateway_heads: Vec<StoredStreamTokenGatewayHeadV1>,
    stream_token_gateway_admissions: Vec<StoredStreamTokenGatewayAdmissionV1>,
}

impl ReputationJournalProducerCheckpointV1 {
    fn empty(
        policy_digest: [u8; 32],
        authority_policy: ReputationJournalAuthorityPolicyV1,
    ) -> Self {
        Self {
            version: REPUTATION_JOURNAL_PRODUCER_CHECKPOINT_VERSION_V1,
            policy_digest,
            authority_policies: vec![authority_policy],
            authority_policy_records: Vec::new(),
            active_authority_policy_record: None,
            observed_journal_after: None,
            observed_finalized: None,
            journal_scan_caught_up: false,
            source_replay_evicted_committed: None,
            source_replay_eviction_count: 0,
            last_assigned_sequence: 0,
            next_sequence: 1,
            pending: Vec::new(),
            completed: Vec::new(),
            observed: Vec::new(),
            dead_letters: Vec::new(),
            stream_token_gateway_heads: Vec::new(),
            stream_token_gateway_admissions: Vec::new(),
        }
    }
}

#[derive(Debug)]
struct JournalProducerRuntimeState {
    checkpoint: ReputationJournalProducerCheckpointV1,
    fingerprint: Option<[u8; 32]>,
    // Process-local fence; restart safety comes from the externally sealed
    // complete checkpoint and its exact compacted identity.
    mutation_generation: u64,
    sealed_record: Option<ReputationJournalSealedCheckpointRecordV1>,
}

#[derive(Debug)]
struct ReputationJournalCheckpointSealingContextV1 {
    policy: ReputationJournalCheckpointSealingPolicyV1,
    runtime: Arc<dyn ReputationJournalCheckpointRuntimeV1>,
}

/// Durable native PoR and authenticated stream-token journal outbox.
///
/// Production stream-token admission consumes an externally authenticated,
/// already sequenced outcome. This outbox never allocates a gateway sequence;
/// it only advances the bounded per-gateway high-water mark inside the same
/// externally sealed checkpoint as the journal row.
#[derive(Debug)]
pub struct ReputationJournalProducerOutboxV1 {
    policy: ReputationJournalProducerPolicyV1,
    policy_digest: [u8; 32],
    store: AtomicCheckpointStore,
    state: Mutex<JournalProducerRuntimeState>,
    sealing: Option<ReputationJournalCheckpointSealingContextV1>,
    durability_poisoned: AtomicBool,
    #[cfg(test)]
    store_commit_calls: AtomicU64,
}

impl ReputationJournalProducerOutboxV1 {
    #[cfg(test)]
    /// Open or initialize the hardened single-writer producer checkpoint.
    ///
    /// # Errors
    ///
    /// Rejects invalid policy, unsafe paths, noncanonical state, policy
    /// substitution, and inconsistent crash states.
    pub fn open(
        root: &Path,
        policy: ReputationJournalProducerPolicyV1,
    ) -> Result<Self, ReputationRuntimeError> {
        policy.validate()?;
        let policy_digest = policy.digest()?;
        let store = AtomicCheckpointStore::new(
            root,
            REPUTATION_JOURNAL_PRODUCER_CHECKPOINT_FILE_NAME_V1,
            REPUTATION_JOURNAL_PRODUCER_LOCK_FILE_NAME_V1,
            policy.checkpoint_max_bytes,
        )?;
        let (bytes, fingerprint) = store.load_bytes()?;
        let checkpoint = match bytes {
            Some(bytes) => decode_journal_checkpoint(&bytes, &policy, policy_digest)?,
            None => ReputationJournalProducerCheckpointV1::empty(
                policy_digest,
                policy.authority_policy.clone(),
            ),
        };
        validate_journal_checkpoint(&checkpoint, &policy, policy_digest)?;
        Ok(Self {
            policy,
            policy_digest,
            store,
            state: Mutex::new(JournalProducerRuntimeState {
                checkpoint,
                fingerprint,
                mutation_generation: 0,
                sealed_record: None,
            }),
            sealing: None,
            durability_poisoned: AtomicBool::new(false),
            #[cfg(test)]
            store_commit_calls: AtomicU64::new(0),
        })
    }

    /// Open the production outbox against an identity-pinned externally
    /// sealed monotonic checkpoint.
    ///
    /// The external sealed record is authoritative. The local atomic file is
    /// only a recoverable cache and may be absent, exact, or the one direct
    /// predecessor named by the sealed head. A local file outside that suffix,
    /// a local fork, or a missing external head for existing local state fails
    /// closed.
    ///
    /// # Errors
    ///
    /// Rejects provider drift, malformed sealed or local state, rollback,
    /// fork, unsafe paths, ambiguous external CAS, or local cache failure.
    pub fn open_sealed(
        root: &Path,
        policy: ReputationJournalProducerPolicyV1,
        sealing_policy: ReputationJournalCheckpointSealingPolicyV1,
        sealing_runtime: Arc<dyn ReputationJournalCheckpointRuntimeV1>,
    ) -> Result<Self, ReputationRuntimeError> {
        let initial_authority_policy = policy.authority_policy.clone();
        Self::open_sealed_inner(
            root,
            policy,
            initial_authority_policy,
            false,
            sealing_policy,
            sealing_runtime,
        )
    }

    fn open_sealed_inner(
        root: &Path,
        policy: ReputationJournalProducerPolicyV1,
        initial_authority_policy: ReputationJournalAuthorityPolicyV1,
        policy_recovery: bool,
        sealing_policy: ReputationJournalCheckpointSealingPolicyV1,
        sealing_runtime: Arc<dyn ReputationJournalCheckpointRuntimeV1>,
    ) -> Result<Self, ReputationRuntimeError> {
        policy.validate()?;
        sealing_policy.validate()?;
        qualify_runtime_provider(
            sealing_policy.provider_handle(),
            sealing_policy.provider_qualification(),
            sealing_runtime.as_ref(),
        )?;
        let policy_digest = policy.digest()?;
        let store = AtomicCheckpointStore::new(
            root,
            REPUTATION_JOURNAL_PRODUCER_CHECKPOINT_FILE_NAME_V1,
            REPUTATION_JOURNAL_PRODUCER_LOCK_FILE_NAME_V1,
            policy.checkpoint_max_bytes,
        )?;
        let (local_bytes, local_fingerprint) = store.load_bytes()?;
        let decode_checkpoint = |bytes: &[u8]| {
            if policy_recovery {
                decode_journal_checkpoint_for_policy_recovery(bytes, &policy, policy_digest)
            } else {
                decode_journal_checkpoint(bytes, &policy, policy_digest)
            }
        };
        let local_checkpoint = local_bytes.as_deref().map(decode_checkpoint).transpose()?;
        let sealed_record = load_latest_journal_checkpoint_qualified(
            &sealing_policy,
            sealing_runtime.as_ref(),
            policy.checkpoint_max_bytes,
        )?;

        let mut recover_local = false;
        let (checkpoint, checkpoint_bytes, sealed_record) =
            match (local_checkpoint, local_bytes.as_deref(), sealed_record) {
                (Some(local), Some(local_bytes), Some(sealed_record)) => {
                    let sealed = decode_sealed_journal_checkpoint(
                        &sealed_record,
                        &policy,
                        policy_digest,
                        policy_recovery,
                    )?;
                    if local_bytes == sealed_record.checkpoint_bytes() {
                        (local, local_bytes.to_vec(), sealed_record)
                    } else {
                        let local_digest = journal_checkpoint_digest(local_bytes)?;
                        if sealed_record.checkpoint_sequence() > 1
                            && sealed_record.predecessor_checkpoint_digest() == Some(local_digest)
                        {
                            recover_local = true;
                            (
                                sealed,
                                sealed_record.checkpoint_bytes().to_vec(),
                                sealed_record,
                            )
                        } else {
                            return Err(classify_local_journal_checkpoint_divergence(
                                &local, &sealed,
                            ));
                        }
                    }
                }
                (None, None, Some(sealed_record)) => {
                    let sealed = decode_sealed_journal_checkpoint(
                        &sealed_record,
                        &policy,
                        policy_digest,
                        policy_recovery,
                    )?;
                    recover_local = true;
                    (
                        sealed,
                        sealed_record.checkpoint_bytes().to_vec(),
                        sealed_record,
                    )
                }
                (Some(_), Some(_), None) => {
                    return Err(ReputationRuntimeError::JournalCheckpointSealMissing);
                }
                (None, None, None) => {
                    let checkpoint = ReputationJournalProducerCheckpointV1::empty(
                        policy_digest,
                        initial_authority_policy,
                    );
                    if policy_recovery {
                        validate_journal_checkpoint_structure(&checkpoint, &policy, policy_digest)?;
                    } else {
                        validate_journal_checkpoint(&checkpoint, &policy, policy_digest)?;
                    }
                    let (checkpoint, checkpoint_bytes) = encode_bounded_journal_checkpoint(
                        checkpoint,
                        &policy,
                        policy_digest,
                        policy.checkpoint_max_bytes,
                    )?;
                    let sealed_record = ReputationJournalSealedCheckpointRecordV1::new(
                        1,
                        None,
                        checkpoint_bytes.clone(),
                    )?;
                    seal_journal_checkpoint_record(
                        &sealing_policy,
                        sealing_runtime.as_ref(),
                        policy.checkpoint_max_bytes,
                        None,
                        &sealed_record,
                    )?;
                    recover_local = true;
                    (checkpoint, checkpoint_bytes, sealed_record)
                }
                _ => return Err(ReputationRuntimeError::InvalidCheckpoint),
            };

        let fingerprint = if recover_local {
            Some(
                store
                    .commit_bytes(&checkpoint_bytes, local_fingerprint)
                    .map_err(|_| ReputationRuntimeError::JournalCheckpointLocalCacheFailed)?,
            )
        } else {
            local_fingerprint
        };
        assert_runtime_provider_qualification(
            sealing_policy.provider_handle(),
            sealing_policy.provider_qualification(),
            sealing_runtime.as_ref(),
        )?;
        Ok(Self {
            policy,
            policy_digest,
            store,
            state: Mutex::new(JournalProducerRuntimeState {
                checkpoint,
                fingerprint,
                mutation_generation: 0,
                sealed_record: Some(sealed_record),
            }),
            sealing: Some(ReputationJournalCheckpointSealingContextV1 {
                policy: sealing_policy,
                runtime: sealing_runtime,
            }),
            durability_poisoned: AtomicBool::new(false),
            #[cfg(test)]
            store_commit_calls: AtomicU64::new(0),
        })
    }

    #[cfg(test)]
    /// Open a retained checkpoint and atomically apply an immutable finalized
    /// authority-policy history before returning the outbox.
    ///
    /// Unlike [`Self::open`], this recovery entry point may decode a checkpoint
    /// whose retained active revision predates the supplied producer policy.
    /// It does not trust that difference: the bounded history must begin at
    /// revision one, contain the retained checkpoint lineage byte-for-byte,
    /// advance by direct revision and predecessor-digest links, and end at the
    /// exact policy configured for this process. Every missing successor is
    /// applied in one durable checkpoint commit before the caller can expose an
    /// active runtime.
    ///
    /// # Errors
    ///
    /// Rejects malformed or substituted history, a checkpoint that is not an
    /// exact prefix of that history, unsafe paths, or persistence failure.
    pub fn open_with_authority_policy_history(
        root: &Path,
        policy: ReputationJournalProducerPolicyV1,
        authority_policy_history: &[ReputationJournalAuthorityPolicyRecordV1],
        finalized: ReputationJournalFinalizedCursorV1,
    ) -> Result<Self, ReputationRuntimeError> {
        policy.validate()?;
        finalized
            .validate()
            .map_err(|_| ReputationRuntimeError::InvalidFinalizedAnchor)?;
        let active = authority_policy_history
            .last()
            .ok_or(ReputationRuntimeError::AuthorityPolicyLineage)?;
        validate_authority_policy_history(
            authority_policy_history,
            active,
            finalized.finalized_at_unix_ms,
        )?;
        if active.policy != policy.authority_policy {
            return Err(ReputationRuntimeError::AuthorityPolicyLineage);
        }
        let policy_digest = policy.digest()?;
        let store = AtomicCheckpointStore::new(
            root,
            REPUTATION_JOURNAL_PRODUCER_CHECKPOINT_FILE_NAME_V1,
            REPUTATION_JOURNAL_PRODUCER_LOCK_FILE_NAME_V1,
            policy.checkpoint_max_bytes,
        )?;
        let (bytes, fingerprint) = store.load_bytes()?;
        let checkpoint = match bytes {
            Some(bytes) => {
                decode_journal_checkpoint_for_policy_recovery(&bytes, &policy, policy_digest)?
            }
            None => ReputationJournalProducerCheckpointV1::empty(
                policy_digest,
                authority_policy_history
                    .first()
                    .ok_or(ReputationRuntimeError::AuthorityPolicyLineage)?
                    .policy
                    .clone(),
            ),
        };
        let outbox = Self {
            policy,
            policy_digest,
            store,
            state: Mutex::new(JournalProducerRuntimeState {
                checkpoint,
                fingerprint,
                mutation_generation: 0,
                sealed_record: None,
            }),
            sealing: None,
            durability_poisoned: AtomicBool::new(false),
            #[cfg(test)]
            store_commit_calls: AtomicU64::new(0),
        };
        outbox.synchronize_authority_policy_history(authority_policy_history, finalized)?;
        {
            let state = outbox
                .state
                .lock()
                .map_err(|_| ReputationRuntimeError::RuntimePoisoned)?;
            validate_journal_checkpoint(&state.checkpoint, &outbox.policy, outbox.policy_digest)?;
        }
        Ok(outbox)
    }

    /// Open the production sealed outbox and atomically apply an immutable
    /// finalized authority-policy history.
    ///
    /// # Errors
    ///
    /// Rejects malformed policy lineage, provider drift, rollback/fork,
    /// ambiguous sealing, or persistence failure.
    pub fn open_sealed_with_authority_policy_history(
        root: &Path,
        policy: ReputationJournalProducerPolicyV1,
        authority_policy_history: &[ReputationJournalAuthorityPolicyRecordV1],
        finalized: ReputationJournalFinalizedCursorV1,
        sealing_policy: ReputationJournalCheckpointSealingPolicyV1,
        sealing_runtime: Arc<dyn ReputationJournalCheckpointRuntimeV1>,
    ) -> Result<Self, ReputationRuntimeError> {
        policy.validate()?;
        finalized
            .validate()
            .map_err(|_| ReputationRuntimeError::InvalidFinalizedAnchor)?;
        let first = authority_policy_history
            .first()
            .ok_or(ReputationRuntimeError::AuthorityPolicyLineage)?;
        let active = authority_policy_history
            .last()
            .ok_or(ReputationRuntimeError::AuthorityPolicyLineage)?;
        validate_authority_policy_history(
            authority_policy_history,
            active,
            finalized.finalized_at_unix_ms,
        )?;
        if active.policy != policy.authority_policy {
            return Err(ReputationRuntimeError::AuthorityPolicyLineage);
        }
        let outbox = Self::open_sealed_inner(
            root,
            policy,
            first.policy.clone(),
            true,
            sealing_policy,
            sealing_runtime,
        )?;
        outbox.synchronize_authority_policy_history(authority_policy_history, finalized)?;
        {
            let state = outbox.lock_durable_state()?;
            validate_journal_checkpoint(&state.checkpoint, &outbox.policy, outbox.policy_digest)?;
        }
        Ok(outbox)
    }

    /// Return payload-free pending statuses in stable local sequence order.
    ///
    /// # Errors
    ///
    /// Rejects a zero/oversized request or poisoned durable state.
    pub fn pending(
        &self,
        limit: u32,
    ) -> Result<Vec<ReputationJournalPendingV1>, ReputationRuntimeError> {
        self.pending_matching(limit, |_| true)
    }

    fn pending_matching(
        &self,
        limit: u32,
        include: impl Fn(ReputationJournalDeliveryStateV1) -> bool,
    ) -> Result<Vec<ReputationJournalPendingV1>, ReputationRuntimeError> {
        if limit == 0 || limit > self.policy.max_pending {
            return Err(ReputationRuntimeError::InvalidScanLimit);
        }
        let state = self.lock_durable_state()?;
        Ok(state
            .checkpoint
            .pending
            .iter()
            .filter(|entry| include(entry.state))
            .take(
                usize::try_from(limit)
                    .map_err(|_| ReputationRuntimeError::JournalResourceExhausted)?,
            )
            .map(StoredReputationJournalDeliveryV1::pending_status)
            .collect())
    }

    /// Return payload-free durable producer status.
    ///
    /// # Errors
    ///
    /// Returns a resource, durability, or runtime-lock error.
    pub fn status(&self) -> Result<ReputationJournalProducerStatusV1, ReputationRuntimeError> {
        let state = self.lock_durable_state()?;
        let mut ready = 0_u32;
        let mut ambiguous = 0_u32;
        let mut submitted = 0_u32;
        for entry in &state.checkpoint.pending {
            let counter = match entry.state {
                ReputationJournalDeliveryStateV1::Ready => &mut ready,
                ReputationJournalDeliveryStateV1::Ambiguous => &mut ambiguous,
                ReputationJournalDeliveryStateV1::Submitted => &mut submitted,
            };
            *counter = counter
                .checked_add(1)
                .ok_or(ReputationRuntimeError::JournalResourceExhausted)?;
        }
        Ok(ReputationJournalProducerStatusV1 {
            ready,
            ambiguous,
            submitted,
            completed: u32::try_from(
                state
                    .checkpoint
                    .completed
                    .len()
                    .checked_add(state.checkpoint.observed.len())
                    .ok_or(ReputationRuntimeError::JournalResourceExhausted)?,
            )
            .map_err(|_| ReputationRuntimeError::JournalResourceExhausted)?,
            dead_letters: u32::try_from(state.checkpoint.dead_letters.len())
                .map_err(|_| ReputationRuntimeError::JournalResourceExhausted)?,
            next_sequence: state.checkpoint.next_sequence,
        })
    }

    /// Return the durable exact-view journal scan and active-policy position.
    ///
    /// # Errors
    ///
    /// Returns a durability, checkpoint, or runtime-lock error.
    pub fn scan_status(&self) -> Result<ReputationJournalScanStatusV1, ReputationRuntimeError> {
        let state = self.lock_durable_state()?;
        let active = state
            .checkpoint
            .authority_policies
            .last()
            .ok_or(ReputationRuntimeError::InvalidCheckpoint)?;
        Ok(ReputationJournalScanStatusV1 {
            after: state.checkpoint.observed_journal_after,
            finalized: state.checkpoint.observed_finalized,
            caught_up: state.checkpoint.journal_scan_caught_up,
            active_authority_policy_digest: active
                .canonical_digest()
                .map_err(|_| ReputationRuntimeError::InvalidCheckpoint)?,
            active_authority_policy_revision: active.revision,
        })
    }

    /// Bind new Ready material to the exact chain-authoritative recorder policy.
    ///
    /// Only a byte-identical record or the direct predecessor-bound successor
    /// is accepted. Ambiguous and submitted rows are immutable because exact
    /// signed bytes may already have escaped; they continue to reconcile under
    /// their captured authority and policy digest. Rotation fails closed if
    /// such bytes fall in the successor's source-time interval. Only
    /// never-exposed Ready rows are reconstructed under the successor.
    ///
    /// # Errors
    ///
    /// Rejects invalid records, skipped/rolled-back lineage, activation after
    /// the supplied finality point, collisions, or persistence failure.
    pub fn synchronize_authority_policy(
        &self,
        record: ReputationJournalAuthorityPolicyRecordV1,
        finalized: ReputationJournalFinalizedCursorV1,
    ) -> Result<ReputationJournalPolicySyncOutcomeV1, ReputationRuntimeError> {
        finalized
            .validate()
            .map_err(|_| ReputationRuntimeError::InvalidFinalizedAnchor)?;
        let mut state = self.lock_durable_state()?;
        let mut candidate = state.checkpoint.clone();
        let outcome =
            apply_authority_policy_record(&mut candidate, record, finalized.finalized_at_unix_ms)?;
        if outcome != ReputationJournalPolicySyncOutcomeV1::ExactReplay {
            self.commit_journal_candidate(&mut state, candidate)?;
        }
        Ok(outcome)
    }

    /// Atomically synchronize every missed recorder-policy revision from one
    /// immutable finalized view.
    ///
    /// The complete bounded history must start at revision one and end at the
    /// finalized active record. The retained checkpoint lineage must be an
    /// exact contiguous subrange of that history. Missing successors are
    /// applied to one candidate and persisted once, so startup never exposes a
    /// partially recovered policy head.
    ///
    /// Returns the number of direct rotations applied. Initial binding of an
    /// existing policy record is not counted as a rotation.
    ///
    /// # Errors
    ///
    /// Rejects missing, duplicated, skipped, substituted, rolled-back, or
    /// time-invalid history and every persistence failure.
    pub fn synchronize_authority_policy_history(
        &self,
        history: &[ReputationJournalAuthorityPolicyRecordV1],
        finalized: ReputationJournalFinalizedCursorV1,
    ) -> Result<u32, ReputationRuntimeError> {
        finalized
            .validate()
            .map_err(|_| ReputationRuntimeError::InvalidFinalizedAnchor)?;
        let terminal = history
            .last()
            .ok_or(ReputationRuntimeError::AuthorityPolicyLineage)?;
        validate_authority_policy_history(history, terminal, finalized.finalized_at_unix_ms)?;
        let mut state = self.lock_durable_state()?;
        let retained_policies = &state.checkpoint.authority_policies;
        let retained_records = &state.checkpoint.authority_policy_records;
        let first_retained = retained_policies
            .first()
            .ok_or(ReputationRuntimeError::InvalidCheckpoint)?;
        let retained_start = history
            .iter()
            .position(|record| &record.policy == first_retained)
            .ok_or(ReputationRuntimeError::AuthorityPolicyLineage)?;
        if (retained_records.is_empty() && retained_start != 0)
            || retained_start
                .checked_add(retained_policies.len())
                .is_none_or(|end| end > history.len())
            || retained_policies
                .iter()
                .zip(&history[retained_start..])
                .any(|(policy, record)| policy != &record.policy)
            || (!retained_records.is_empty()
                && retained_records
                    .iter()
                    .zip(&history[retained_start..])
                    .any(|(retained, authenticated)| retained != authenticated))
        {
            return Err(ReputationRuntimeError::AuthorityPolicyLineage);
        }
        let mut candidate = state.checkpoint.clone();
        let mut next_history_index = retained_start
            .checked_add(candidate.authority_policies.len())
            .ok_or(ReputationRuntimeError::AuthorityPolicyLineage)?;
        if candidate.active_authority_policy_record.is_none() {
            next_history_index = next_history_index
                .checked_sub(1)
                .ok_or(ReputationRuntimeError::AuthorityPolicyLineage)?;
        }
        let mut rotations = 0_u32;
        let mut changed = false;
        for record in &history[next_history_index..] {
            match apply_authority_policy_record(
                &mut candidate,
                record.clone(),
                finalized.finalized_at_unix_ms,
            )? {
                ReputationJournalPolicySyncOutcomeV1::ExactReplay => {}
                ReputationJournalPolicySyncOutcomeV1::Initialized => changed = true,
                ReputationJournalPolicySyncOutcomeV1::Rotated { .. } => {
                    changed = true;
                    rotations = rotations
                        .checked_add(1)
                        .ok_or(ReputationRuntimeError::JournalResourceExhausted)?;
                }
            }
        }
        if candidate.active_authority_policy_record.as_ref() != Some(terminal)
            || candidate.authority_policies.last() != Some(&terminal.policy)
        {
            return Err(ReputationRuntimeError::AuthorityPolicyLineage);
        }
        if changed {
            self.commit_journal_candidate(&mut state, candidate)?;
        }
        Ok(rotations)
    }

    /// Atomically reconcile one typed committed-event page and advance its cursor.
    ///
    /// Exact entries are tombstoned even when still Ready: finalized chain
    /// state is stronger evidence than a local delivery phase. A matching
    /// source with different canonical material fails closed.
    ///
    /// # Errors
    ///
    /// Rejects malformed/replayed pages, rollback/fork, source equivocation,
    /// acknowledgement conflict, or persistence failure.
    pub fn reconcile_finalized_journal_page(
        &self,
        page: ReputationJournalFinalizedEventPageV1,
    ) -> Result<u32, ReputationRuntimeError> {
        let mut state = self.lock_durable_state()?;
        page.validate_after(state.checkpoint.observed_journal_after)
            .map_err(|_| ReputationRuntimeError::InvalidQueryPage)?;
        validate_journal_scan_progress(&state.checkpoint, page.finalized_cursor)?;

        let mut candidate = state.checkpoint.clone();
        let mut acknowledged = 0_u32;
        for event in &page.events {
            let committed = committed_from_journal_cursor(event.cursor());
            let digest = journal_entry_digest(&event.entry)?;
            let source_material_digest = journal_source_material_digest(
                event.entry.provider_id,
                event.entry.source_time_unix_ms,
                event.entry.predecessor_event_id,
                &event.entry.payload,
            )?;
            reconcile_finalized_stream_token_gateway_admission(&mut candidate, &event.entry)?;
            if let Some(existing) = candidate.completed.iter().find(|entry| {
                entry.event_id == event.entry.event_id || entry.source_id == event.entry.source_id
            }) {
                if existing.event_id != event.entry.event_id
                    || existing.source_id != event.entry.source_id
                    || existing.entry_digest != digest
                    || existing.source_material_digest != source_material_digest
                    || existing.committed != committed
                {
                    return Err(ReputationRuntimeError::JournalAcknowledgementConflict);
                }
                continue;
            }
            if let Some(existing) = candidate.observed.iter().find(|entry| {
                entry.event_id == event.entry.event_id || entry.source_id == event.entry.source_id
            }) {
                if existing.event_id != event.entry.event_id
                    || existing.source_id != event.entry.source_id
                    || existing.entry_digest != digest
                    || existing.source_material_digest != source_material_digest
                    || existing.committed != committed
                {
                    return Err(ReputationRuntimeError::JournalAcknowledgementConflict);
                }
                continue;
            }
            validate_new_committed_identity(&candidate, committed)?;
            if let Some(position) = candidate.dead_letters.iter().position(|delivery| {
                delivery.event_id == event.entry.event_id
                    || delivery.source_id == event.entry.source_id
            }) {
                let delivery = &candidate.dead_letters[position];
                if delivery.event_id != event.entry.event_id
                    || delivery.source_id != event.entry.source_id
                    || delivery.entry_digest != digest
                    || delivery.source_material_digest != source_material_digest
                {
                    return Err(ReputationRuntimeError::JournalSourceConflict);
                }
                let delivery = candidate.dead_letters.remove(position);
                candidate
                    .completed
                    .push(StoredReputationJournalCompletionV1 {
                        sequence: delivery.sequence,
                        event_id: delivery.event_id,
                        source_id: delivery.source_id,
                        entry_digest: delivery.entry_digest,
                        source_material_digest: delivery.source_material_digest,
                        committed,
                    });
                acknowledged = acknowledged
                    .checked_add(1)
                    .ok_or(ReputationRuntimeError::JournalResourceExhausted)?;
                continue;
            }
            if let Some(position) = candidate.pending.iter().position(|delivery| {
                delivery.entry.event_id == event.entry.event_id
                    || delivery.entry.source_id == event.entry.source_id
            }) {
                let delivery = &candidate.pending[position];
                if delivery.entry.event_id != event.entry.event_id
                    || delivery.entry.source_id != event.entry.source_id
                    || delivery.entry_digest != digest
                    || delivery.source_material_digest != source_material_digest
                {
                    return Err(ReputationRuntimeError::JournalSourceConflict);
                }
                let delivery = candidate.pending.remove(position);
                candidate
                    .completed
                    .push(StoredReputationJournalCompletionV1 {
                        sequence: delivery.sequence,
                        event_id: delivery.entry.event_id,
                        source_id: delivery.entry.source_id,
                        entry_digest: delivery.entry_digest,
                        source_material_digest: delivery.source_material_digest,
                        committed,
                    });
                acknowledged = acknowledged
                    .checked_add(1)
                    .ok_or(ReputationRuntimeError::JournalResourceExhausted)?;
            } else {
                candidate
                    .observed
                    .push(StoredReputationJournalObservationV1 {
                        event_id: event.entry.event_id,
                        source_id: event.entry.source_id,
                        entry_digest: digest,
                        source_material_digest,
                        committed,
                    });
            }
        }
        candidate.completed.sort_by_key(|entry| entry.sequence);
        candidate
            .observed
            .sort_by_key(|entry| entry.committed.sequence);
        compact_journal_tombstones(&mut candidate, self.policy.max_completed)?;
        if let Some(last) = page.events.last() {
            candidate.observed_journal_after = Some(last.cursor());
        }
        candidate.observed_finalized = Some(page.finalized_cursor);
        candidate.journal_scan_caught_up = !page.has_more;
        self.commit_journal_candidate(&mut state, candidate)?;
        Ok(acknowledged)
    }

    /// Return payload-free dead letters in stable local sequence order.
    ///
    /// # Errors
    ///
    /// Rejects a zero/oversized request or poisoned durable state.
    pub fn dead_letters(
        &self,
        limit: u32,
    ) -> Result<Vec<ReputationJournalDeadLetterV1>, ReputationRuntimeError> {
        if limit == 0 || limit > self.policy.max_dead_letters {
            return Err(ReputationRuntimeError::InvalidScanLimit);
        }
        let state = self.lock_durable_state()?;
        state
            .checkpoint
            .dead_letters
            .iter()
            .take(
                usize::try_from(limit)
                    .map_err(|_| ReputationRuntimeError::JournalResourceExhausted)?,
            )
            .map(|entry| {
                Ok(ReputationJournalDeadLetterV1 {
                    sequence: entry.sequence,
                    event_id: entry.event_id,
                    source_id: entry.source_id,
                    attempts: entry.attempts,
                    failure_receipts: u32::try_from(entry.failure_receipts.len())
                        .map_err(|_| ReputationRuntimeError::JournalResourceExhausted)?,
                })
            })
            .collect()
    }

    /// Enter ambiguity before exact append material reaches a transaction worker.
    ///
    /// # Errors
    ///
    /// Rejects an invalid baseline, unknown event, unsafe state transition, or
    /// exhausted retry budget.
    #[cfg(test)]
    pub fn begin_submission(
        &self,
        event_id: ReputationJournalEventIdV1,
        baseline_finalized: ReputationFinalizedIdentityV1,
    ) -> Result<ReputationJournalSubmissionV1, ReputationRuntimeError> {
        baseline_finalized
            .validate()
            .map_err(ReputationRuntimeError::Projector)?;
        self.mutate_pending(event_id, |entry, policy| {
            if entry.state != ReputationJournalDeliveryStateV1::Ready
                || entry.baseline_finalized.is_some()
                || entry.attempts >= policy.max_attempts
            {
                return Err(ReputationRuntimeError::InvalidJournalTransition);
            }
            entry.attempts = entry
                .attempts
                .checked_add(1)
                .ok_or(ReputationRuntimeError::JournalRetryExhausted)?;
            entry.baseline_finalized = Some(baseline_finalized);
            entry.state = ReputationJournalDeliveryStateV1::Ambiguous;
            Ok(())
        })?;
        let state = self.lock_durable_state()?;
        let entry = state
            .checkpoint
            .pending
            .iter()
            .find(|entry| entry.entry.event_id == event_id)
            .ok_or(ReputationRuntimeError::UnknownJournalEvent)?;
        entry.submission(&self.policy.chain_id)
    }

    /// Bind one never-exposed Ready row to its source-time-valid policy and
    /// enter ambiguity.
    ///
    /// This is the rotation-safe worker entrypoint. The caller supplies the
    /// digest read from the same exact finalized view used as the absence
    /// baseline, including that view's authoritative block time. A source
    /// observation not strictly earlier than the finalized view is not exposed
    /// for signing; this ensures a later block with the same timestamp cannot
    /// rotate policy and retroactively invalidate Ambiguous bytes. Rows that
    /// have ever entered Ambiguous or Submitted are never rewritten. A row
    /// sourced before the active policy's activation retains its historical
    /// policy bytes; only source material in the active interval is rebound.
    ///
    /// # Errors
    ///
    /// Rejects a stale policy digest, invalid or source-incomplete baseline,
    /// non-Ready row, collision, exhausted retry budget, or persistence
    /// failure.
    pub fn begin_submission_against_active_policy(
        &self,
        event_id: ReputationJournalEventIdV1,
        active_policy_digest: [u8; 32],
        baseline_finalized: ReputationFinalizedIdentityV1,
        baseline_finalized_at_unix_ms: u64,
    ) -> Result<ReputationJournalSubmissionV1, ReputationRuntimeError> {
        baseline_finalized
            .validate()
            .map_err(ReputationRuntimeError::Projector)?;
        let mut state = self.lock_durable_state()?;
        let active = state
            .checkpoint
            .authority_policies
            .last()
            .ok_or(ReputationRuntimeError::InvalidCheckpoint)?;
        let active_record = state
            .checkpoint
            .active_authority_policy_record
            .as_ref()
            .ok_or(ReputationRuntimeError::AuthorityPolicyLineage)?;
        if baseline_finalized_at_unix_ms == 0
            || active
                .canonical_digest()
                .map_err(|_| ReputationRuntimeError::InvalidCheckpoint)?
                != active_policy_digest
            || active_record.policy_digest != active_policy_digest
            || active_record.activated_at_unix_ms > baseline_finalized_at_unix_ms
        {
            return Err(ReputationRuntimeError::AuthorityPolicyLineage);
        }
        let mut candidate = state.checkpoint.clone();
        let position = candidate
            .pending
            .iter()
            .position(|delivery| delivery.entry.event_id == event_id)
            .ok_or(ReputationRuntimeError::UnknownJournalEvent)?;
        let rebound = {
            let delivery = &mut candidate.pending[position];
            if delivery.state != ReputationJournalDeliveryStateV1::Ready
                || delivery.baseline_finalized.is_some()
                || delivery.attempts >= self.policy.max_attempts
            {
                return Err(ReputationRuntimeError::InvalidJournalTransition);
            }
            if delivery.entry.source_time_unix_ms >= baseline_finalized_at_unix_ms {
                return Err(ReputationRuntimeError::JournalSourceNotFinalized);
            }
            if delivery.entry.authority_policy_digest == active_policy_digest
                || delivery.entry.source_time_unix_ms < active_record.activated_at_unix_ms
            {
                false
            } else {
                let rebound = ReputationJournalEntryV1::try_new(
                    delivery.entry.provider_id,
                    active_policy_digest,
                    active
                        .recorder_authority(delivery.entry.source_kind())
                        .clone(),
                    delivery.entry.source_time_unix_ms,
                    delivery.entry.predecessor_event_id,
                    delivery.entry.payload.clone(),
                )
                .map_err(|_| ReputationRuntimeError::InvalidJournalEntry)?;
                delivery.entry_digest = journal_entry_digest(&rebound)?;
                delivery.entry = rebound;
                true
            }
        };
        if rebound {
            ensure_retained_journal_identities_unique(&candidate)?;
        }
        let delivery = &mut candidate.pending[position];
        delivery.attempts = delivery
            .attempts
            .checked_add(1)
            .ok_or(ReputationRuntimeError::JournalRetryExhausted)?;
        delivery.baseline_finalized = Some(baseline_finalized);
        delivery.state = ReputationJournalDeliveryStateV1::Ambiguous;
        let submission = delivery.submission(&self.policy.chain_id)?;
        self.commit_journal_candidate(&mut state, candidate)?;
        Ok(submission)
    }

    /// Record submitter acceptance while retaining finality as authoritative.
    ///
    /// # Errors
    ///
    /// Rejects an unknown event or non-ambiguous transition.
    pub fn mark_submitted(
        &self,
        event_id: ReputationJournalEventIdV1,
    ) -> Result<(), ReputationRuntimeError> {
        self.mutate_pending(event_id, |entry, _| {
            if entry.state != ReputationJournalDeliveryStateV1::Ambiguous
                || entry.baseline_finalized.is_none()
            {
                return Err(ReputationRuntimeError::InvalidJournalTransition);
            }
            entry.state = ReputationJournalDeliveryStateV1::Submitted;
            Ok(())
        })
    }

    /// Record a payload-free failure proven to precede queue submission.
    ///
    /// Replaying the same receipt is idempotent and never consumes another
    /// attempt.
    ///
    /// # Errors
    ///
    /// Rejects an inert receipt, unknown event, unsafe transition, or durable
    /// persistence failure.
    pub fn record_not_submitted(
        &self,
        event_id: ReputationJournalEventIdV1,
        failure_receipt: [u8; 32],
    ) -> Result<ReputationJournalDeliveryOutcomeV1, ReputationRuntimeError> {
        if failure_receipt == [0; 32] {
            return Err(ReputationRuntimeError::InvalidExternalReceipt);
        }
        self.transition_failed_attempt(event_id, failure_receipt, None)
    }

    /// Retry only after a later finalized view proves the event absent.
    ///
    /// # Errors
    ///
    /// Rejects a stale/forked observation, ready entry, exhausted retry budget,
    /// or durable persistence failure.
    pub fn mark_finalized_absent(
        &self,
        event_id: ReputationJournalEventIdV1,
        observed_finalized: ReputationFinalizedIdentityV1,
        absence_receipt: [u8; 32],
    ) -> Result<ReputationJournalDeliveryOutcomeV1, ReputationRuntimeError> {
        observed_finalized
            .validate()
            .map_err(ReputationRuntimeError::Projector)?;
        if absence_receipt == [0; 32] {
            return Err(ReputationRuntimeError::InvalidExternalReceipt);
        }
        self.transition_failed_attempt(event_id, absence_receipt, Some(observed_finalized))
    }

    /// Durably tombstone an exact finalized journal event.
    ///
    /// # Errors
    ///
    /// Rejects an invalid committed cursor, unknown/ready append, conflicting
    /// acknowledgement, completed-capacity exhaustion, or persistence failure.
    pub fn acknowledge_committed(
        &self,
        event_id: ReputationJournalEventIdV1,
        committed: ReputationCommittedEventIdentityV1,
    ) -> Result<ReputationJournalDeliveryOutcomeV1, ReputationRuntimeError> {
        committed
            .validate()
            .map_err(ReputationRuntimeError::Projector)?;
        let mut state = self.lock_durable_state()?;
        if let Some(existing) = state
            .checkpoint
            .completed
            .iter()
            .find(|entry| entry.event_id == event_id)
        {
            return if existing.committed == committed {
                Ok(ReputationJournalDeliveryOutcomeV1::ExactReplay)
            } else {
                Err(ReputationRuntimeError::JournalAcknowledgementConflict)
            };
        }
        if let Some(existing) = state
            .checkpoint
            .observed
            .iter()
            .find(|entry| entry.event_id == event_id)
        {
            return if existing.committed == committed {
                Ok(ReputationJournalDeliveryOutcomeV1::ExactReplay)
            } else {
                Err(ReputationRuntimeError::JournalAcknowledgementConflict)
            };
        }
        let position = state
            .checkpoint
            .pending
            .iter()
            .position(|entry| entry.entry.event_id == event_id)
            .ok_or(ReputationRuntimeError::UnknownJournalEvent)?;
        let entry = &state.checkpoint.pending[position];
        if !matches!(
            entry.state,
            ReputationJournalDeliveryStateV1::Ambiguous
                | ReputationJournalDeliveryStateV1::Submitted
        ) || entry.baseline_finalized.is_none()
        {
            return Err(ReputationRuntimeError::InvalidJournalTransition);
        }
        validate_new_committed_identity(&state.checkpoint, committed)?;
        let mut candidate = state.checkpoint.clone();
        let entry = candidate.pending.remove(position);
        candidate
            .completed
            .push(StoredReputationJournalCompletionV1 {
                sequence: entry.sequence,
                event_id: entry.entry.event_id,
                source_id: entry.entry.source_id,
                entry_digest: entry.entry_digest,
                source_material_digest: entry.source_material_digest,
                committed,
            });
        candidate.completed.sort_by_key(|entry| entry.sequence);
        compact_journal_tombstones(&mut candidate, self.policy.max_completed)?;
        self.commit_journal_candidate(&mut state, candidate)?;
        Ok(ReputationJournalDeliveryOutcomeV1::Committed)
    }

    #[cfg(test)]
    fn enqueue_payload(
        &self,
        provider_id: ProviderId,
        source_time_unix_ms: u64,
        payload: ReputationJournalPayloadV1,
    ) -> Result<ReputationJournalEnqueueOutcomeV1, ReputationRuntimeError> {
        if !matches!(
            payload.source_kind(),
            ReputationJournalSourceKindV1::Por | ReputationJournalSourceKindV1::StreamToken
        ) {
            return Err(ReputationRuntimeError::InvalidJournalEntry);
        }
        let mut state = self.lock_durable_state()?;
        self.enqueue_payload_locked(&mut state, provider_id, source_time_unix_ms, payload)
    }

    fn enqueue_payload_locked(
        &self,
        state: &mut JournalProducerRuntimeState,
        provider_id: ProviderId,
        source_time_unix_ms: u64,
        payload: ReputationJournalPayloadV1,
    ) -> Result<ReputationJournalEnqueueOutcomeV1, ReputationRuntimeError> {
        let source_id = payload.source_id();
        let source_material_digest =
            journal_source_material_digest(provider_id, source_time_unix_ms, None, &payload)?;
        if let Some(outcome) =
            retained_source_enqueue_outcome(&state.checkpoint, source_id, source_material_digest)
        {
            return outcome;
        }
        let entry = journal_entry_for_payload(
            &state.checkpoint,
            provider_id,
            source_time_unix_ms,
            payload,
        )?;
        let entry_digest = journal_entry_digest(&entry)?;
        if let Some(event_id) = inspect_stream_token_gateway_admission(&state.checkpoint, &entry)? {
            return Ok(ReputationJournalEnqueueOutcomeV1::ExactReplay { event_id });
        }
        for retained in retained_journal_identities(&state.checkpoint) {
            if retained.event_id == entry.event_id {
                return Err(ReputationRuntimeError::JournalSourceConflict);
            }
        }
        if state.checkpoint.pending.len()
            >= usize::try_from(self.policy.max_pending)
                .map_err(|_| ReputationRuntimeError::JournalResourceExhausted)?
        {
            return Err(ReputationRuntimeError::JournalResourceExhausted);
        }
        let sequence = state.checkpoint.next_sequence;
        let mut candidate = state.checkpoint.clone();
        candidate.last_assigned_sequence = sequence;
        candidate.next_sequence = sequence
            .checked_add(1)
            .ok_or(ReputationRuntimeError::JournalSequenceExhausted)?;
        let event_id = entry.event_id;
        retain_stream_token_gateway_admission(&mut candidate, &entry)?;
        candidate.pending.push(StoredReputationJournalDeliveryV1 {
            sequence,
            entry_digest,
            source_material_digest,
            entry,
            state: ReputationJournalDeliveryStateV1::Ready,
            attempts: 0,
            baseline_finalized: None,
            failure_receipts: Vec::new(),
        });
        candidate.pending.sort_by_key(|entry| entry.sequence);
        self.commit_journal_candidate(state, candidate)?;
        Ok(ReputationJournalEnqueueOutcomeV1::Inserted { event_id })
    }

    #[cfg(test)]
    fn enqueue_counted_stream_token_validation(
        &self,
        gateway_id: [u8; 32],
        context: &StreamTokenValidationRequestContextV1,
        validation: StreamTokenCountedValidationV1,
    ) -> Result<ReputationJournalEnqueueOutcomeV1, ReputationRuntimeError> {
        // This test-only local sequencing foundation is not deployed. Torii
        // capture remains disabled until a qualified policy-pinned gateway
        // adapter is bound, deployment-owned sealed CAS fences the checkpoint,
        // an efficient ordered outbox replaces full-checkpoint synchronous
        // rewrites, and quota admission is transactional and durable with the
        // journal row. Dual-gateway deployment capture also remains disabled
        // until request-context deduplication is chain-authoritative across
        // gateways.
        if !validation.status.counts_for_provider() {
            return Err(ReputationRuntimeError::InvalidJournalEntry);
        }
        let request_context_digest = context
            .digest()
            .map_err(|_| ReputationRuntimeError::InvalidJournalEntry)?;
        let provider_id = context.provider_id();
        let mut state = self.lock_durable_state()?;
        if let Some(retained) = state
            .checkpoint
            .stream_token_gateway_admissions
            .iter()
            .find(|retained| {
                retained.binding.gateway_id == gateway_id
                    && retained.binding.request_context_digest == request_context_digest
            })
        {
            let replay = StreamTokenValidationOutcomeV1 {
                binding: retained.binding,
                token_body_digest: Some(validation.token_body_digest),
                token_key_version: Some(validation.token_key_version),
                validated_at_unix_ms: validation.validated_at_unix_ms,
                status: validation.status,
            };
            return if retained.admission_digest
                == stream_token_admission_digest(provider_id, &replay)?
            {
                Ok(ReputationJournalEnqueueOutcomeV1::ExactReplay {
                    event_id: retained.event_id,
                })
            } else {
                Err(ReputationRuntimeError::JournalSourceConflict)
            };
        }
        // The replay suffix is deliberately bounded by the dedicated
        // counted-token admission cap. Deployment-owned archival replay lookup
        // remains required before indefinite idempotency can be claimed after
        // this local suffix compacts.
        let gateway_sequence = match state
            .checkpoint
            .stream_token_gateway_heads
            .iter()
            .find(|head| head.binding.gateway_id == gateway_id)
        {
            Some(head) => head
                .binding
                .gateway_sequence
                .checked_add(1)
                .ok_or(ReputationRuntimeError::JournalSequenceExhausted)?,
            None => 1,
        };
        let binding = StreamTokenValidationBindingV1::try_new(
            gateway_id,
            gateway_sequence,
            request_context_digest,
        )
        .map_err(|_| ReputationRuntimeError::InvalidJournalEntry)?;
        let outcome = StreamTokenValidationOutcomeV1 {
            binding,
            token_body_digest: Some(validation.token_body_digest),
            token_key_version: Some(validation.token_key_version),
            validated_at_unix_ms: validation.validated_at_unix_ms,
            status: validation.status,
        };
        self.enqueue_payload_locked(
            &mut state,
            provider_id,
            validation.validated_at_unix_ms,
            ReputationJournalPayloadV1::StreamTokenValidation(outcome),
        )
    }

    fn mutate_pending(
        &self,
        event_id: ReputationJournalEventIdV1,
        mutate: impl FnOnce(
            &mut StoredReputationJournalDeliveryV1,
            &ReputationJournalProducerPolicyV1,
        ) -> Result<(), ReputationRuntimeError>,
    ) -> Result<(), ReputationRuntimeError> {
        let mut state = self.lock_durable_state()?;
        let mut candidate = state.checkpoint.clone();
        let entry = candidate
            .pending
            .iter_mut()
            .find(|entry| entry.entry.event_id == event_id)
            .ok_or(ReputationRuntimeError::UnknownJournalEvent)?;
        mutate(entry, &self.policy)?;
        self.commit_journal_candidate(&mut state, candidate)
    }

    fn transition_failed_attempt(
        &self,
        event_id: ReputationJournalEventIdV1,
        failure_receipt: [u8; 32],
        observed_finalized: Option<ReputationFinalizedIdentityV1>,
    ) -> Result<ReputationJournalDeliveryOutcomeV1, ReputationRuntimeError> {
        let mut state = self.lock_durable_state()?;
        if let Some(observed) = observed_finalized {
            let scanned = state
                .checkpoint
                .observed_finalized
                .ok_or(ReputationRuntimeError::FinalizedAbsenceNotProven)?;
            if !state.checkpoint.journal_scan_caught_up
                || scanned.height != observed.height
                || scanned.block_hash != observed.block_hash
            {
                return Err(ReputationRuntimeError::FinalizedAbsenceNotProven);
            }
        }
        if let Some(dead_letter) = state
            .checkpoint
            .dead_letters
            .iter()
            .find(|entry| entry.event_id == event_id)
        {
            return if dead_letter.failure_receipts.contains(&failure_receipt) {
                Ok(ReputationJournalDeliveryOutcomeV1::ExactReplay)
            } else {
                Err(ReputationRuntimeError::JournalRetryExhausted)
            };
        }
        let position = state
            .checkpoint
            .pending
            .iter()
            .position(|entry| entry.entry.event_id == event_id)
            .ok_or(ReputationRuntimeError::UnknownJournalEvent)?;
        let entry = &state.checkpoint.pending[position];
        if entry.failure_receipts.contains(&failure_receipt) {
            return Ok(ReputationJournalDeliveryOutcomeV1::ExactReplay);
        }
        if entry.state != ReputationJournalDeliveryStateV1::Ambiguous {
            if observed_finalized.is_none()
                || entry.state != ReputationJournalDeliveryStateV1::Submitted
            {
                return Err(ReputationRuntimeError::InvalidJournalTransition);
            }
        }
        let baseline = entry
            .baseline_finalized
            .ok_or(ReputationRuntimeError::InvalidJournalTransition)?;
        if let Some(observed) = observed_finalized {
            if observed.height <= baseline.height {
                return Err(ReputationRuntimeError::FinalizedAbsenceNotProven);
            }
        }

        let mut candidate = state.checkpoint.clone();
        let entry = &mut candidate.pending[position];
        entry.failure_receipts.push(failure_receipt);
        entry.baseline_finalized = None;
        if entry.attempts >= self.policy.max_attempts {
            if candidate.dead_letters.len()
                >= usize::try_from(self.policy.max_dead_letters)
                    .map_err(|_| ReputationRuntimeError::JournalResourceExhausted)?
            {
                return Err(ReputationRuntimeError::JournalResourceExhausted);
            }
            let entry = candidate.pending.remove(position);
            let attempts = entry.attempts;
            candidate
                .dead_letters
                .push(StoredReputationJournalDeadLetterV1 {
                    sequence: entry.sequence,
                    event_id: entry.entry.event_id,
                    source_id: entry.entry.source_id,
                    entry_digest: entry.entry_digest,
                    source_material_digest: entry.source_material_digest,
                    attempts,
                    failure_receipts: entry.failure_receipts,
                });
            candidate.dead_letters.sort_by_key(|entry| entry.sequence);
            self.commit_journal_candidate(&mut state, candidate)?;
            Ok(ReputationJournalDeliveryOutcomeV1::DeadLettered { attempts })
        } else {
            entry.state = ReputationJournalDeliveryStateV1::Ready;
            let attempts = entry.attempts;
            self.commit_journal_candidate(&mut state, candidate)?;
            Ok(ReputationJournalDeliveryOutcomeV1::RetryReady { attempts })
        }
    }

    fn commit_journal_candidate(
        &self,
        state: &mut JournalProducerRuntimeState,
        candidate: ReputationJournalProducerCheckpointV1,
    ) -> Result<(), ReputationRuntimeError> {
        // The state mutex is held by every caller. Check the poison only after
        // acquiring that mutex so a waiter cannot pass an early check and then
        // mutate after another commit reports uncertain durability.
        self.ensure_durable()?;
        if candidate == state.checkpoint {
            return Ok(());
        }
        let next_mutation_generation = state
            .mutation_generation
            .checked_add(1)
            .ok_or(ReputationRuntimeError::JournalMutationGenerationExhausted)?;
        let (candidate, encoded) = encode_bounded_journal_checkpoint(
            candidate,
            &self.policy,
            self.policy_digest,
            self.policy.checkpoint_max_bytes,
        )?;
        let next_sealed_record = if let Some(sealing) = &self.sealing {
            let current = state
                .sealed_record
                .as_ref()
                .ok_or(ReputationRuntimeError::JournalCheckpointSealMissing)?;
            let checkpoint_sequence = current
                .checkpoint_sequence()
                .checked_add(1)
                .ok_or(ReputationRuntimeError::JournalSequenceExhausted)?;
            let next = ReputationJournalSealedCheckpointRecordV1::new(
                checkpoint_sequence,
                Some(current.checkpoint_digest()),
                encoded.clone(),
            )?;
            match seal_journal_checkpoint_record(
                &sealing.policy,
                sealing.runtime.as_ref(),
                self.policy.checkpoint_max_bytes,
                Some(current),
                &next,
            ) {
                Ok(()) => Some(next),
                Err(error @ ReputationRuntimeError::JournalCheckpointSealAmbiguous)
                | Err(error @ ReputationRuntimeError::RuntimeBindingChanged) => {
                    self.durability_poisoned.store(true, Ordering::Release);
                    return Err(error);
                }
                Err(error) => return Err(error),
            }
        } else {
            None
        };
        #[cfg(test)]
        self.store_commit_calls.fetch_add(1, Ordering::Relaxed);
        match self.store.commit_bytes(&encoded, state.fingerprint) {
            Ok(fingerprint) => {
                state.checkpoint = candidate;
                state.fingerprint = Some(fingerprint);
                state.mutation_generation = next_mutation_generation;
                if let Some(next) = next_sealed_record {
                    state.sealed_record = Some(next);
                }
                Ok(())
            }
            Err(_) if self.sealing.is_some() => {
                self.durability_poisoned.store(true, Ordering::Release);
                Err(ReputationRuntimeError::JournalCheckpointLocalCacheFailed)
            }
            Err(CheckpointStoreError::DurabilityUncertain) => {
                self.durability_poisoned.store(true, Ordering::Release);
                Err(ReputationRuntimeError::CheckpointDurabilityUncertain)
            }
            Err(error) => Err(error.into()),
        }
    }

    fn ensure_durable(&self) -> Result<(), ReputationRuntimeError> {
        if self.durability_poisoned.load(Ordering::Acquire) {
            return Err(ReputationRuntimeError::CheckpointDurabilityUncertain);
        }
        Ok(())
    }

    fn lock_durable_state(
        &self,
    ) -> Result<std::sync::MutexGuard<'_, JournalProducerRuntimeState>, ReputationRuntimeError>
    {
        let state = self
            .state
            .lock()
            .map_err(|_| ReputationRuntimeError::RuntimePoisoned)?;
        self.ensure_durable()?;
        Ok(state)
    }

    fn ensure_sealing_binding(&self) -> Result<(), ReputationRuntimeError> {
        if let Some(sealing) = &self.sealing {
            return sealing.policy.revalidate_provider(sealing.runtime.as_ref());
        }
        #[cfg(test)]
        {
            Ok(())
        }
        #[cfg(not(test))]
        {
            Err(ReputationRuntimeError::RuntimeBindingMismatch)
        }
    }
}

/// PoR terminal adapter that can only create the governed native append.
#[derive(Debug, Clone)]
pub struct PorReputationJournalProducerV1 {
    outbox: Arc<ReputationJournalProducerOutboxV1>,
    query: Arc<dyn ReputationFinalizedQueryV1>,
    query_policy: ReputationJournalDeliveryPolicyV1,
}

impl PorReputationJournalProducerV1 {
    /// Bind the adapter to the durable journal outbox and exact finalized query.
    ///
    /// # Errors
    ///
    /// Rejects a chain mismatch or a missing, substituted, stale, test-marked,
    /// or policy-mismatched finalized-query provider.
    pub fn new(
        outbox: Arc<ReputationJournalProducerOutboxV1>,
        query: Arc<dyn ReputationFinalizedQueryV1>,
        query_policy: ReputationJournalDeliveryPolicyV1,
    ) -> Result<Self, ReputationRuntimeError> {
        query_policy.validate()?;
        if outbox.policy.chain_id != query_policy.chain_id {
            return Err(ReputationRuntimeError::RuntimeBindingMismatch);
        }
        qualify_runtime_provider(
            &query_policy.finalized_query_handle,
            query_policy.finalized_query_qualification,
            query.as_ref(),
        )?;
        Ok(Self {
            outbox,
            query,
            query_policy,
        })
    }

    fn from_qualified_delivery_worker(
        outbox: Arc<ReputationJournalProducerOutboxV1>,
        query: Arc<dyn ReputationFinalizedQueryV1>,
        query_policy: ReputationJournalDeliveryPolicyV1,
    ) -> Self {
        Self {
            outbox,
            query,
            query_policy,
        }
    }

    /// Validate and durably enqueue one terminal PoR projection.
    ///
    /// The recorder authority, policy digest, and decision timestamp come only
    /// from the bound production policy and typed terminal.
    ///
    /// # Errors
    ///
    /// Rejects invalid terminal material, source conflicts, or persistence
    /// failures.
    pub fn enqueue_terminal(
        &self,
        provider_id: ProviderId,
        outcome: PorTerminalOutcomeV1,
    ) -> Result<ReputationJournalEnqueueOutcomeV1, ReputationRuntimeError> {
        let source_time_unix_ms = outcome.decided_at_unix_ms;
        enqueue_native_payload_with_finalized_replay(
            self.outbox.as_ref(),
            self.query.as_ref(),
            &self.query_policy,
            provider_id,
            source_time_unix_ms,
            ReputationJournalPayloadV1::PorTerminal(outcome),
        )
    }
}

/// Production adapter for authenticated, externally sequenced stream-token outcomes.
///
/// The gateway owner must verify the token result and allocate the non-zero
/// monotonic sequence from its deployment-owned sealed state before invoking
/// this adapter. This component never derives or rewrites a binding. It
/// atomically enforces the retained gateway high-water mark with the journal
/// row and consults the immutable finalized source index before admitting a
/// source whose local replay tombstone may have compacted.
#[derive(Debug, Clone)]
pub struct StreamTokenReputationJournalProducerV1 {
    outbox: Arc<ReputationJournalProducerOutboxV1>,
    query: Arc<dyn ReputationFinalizedQueryV1>,
    query_policy: ReputationJournalDeliveryPolicyV1,
}

impl StreamTokenReputationJournalProducerV1 {
    /// Bind the adapter to the sealed durable outbox and immutable finalized query.
    ///
    /// # Errors
    ///
    /// Rejects a chain mismatch or a missing, substituted, stale, test-marked,
    /// or policy-mismatched finalized-query/checkpoint provider.
    pub fn new(
        outbox: Arc<ReputationJournalProducerOutboxV1>,
        query: Arc<dyn ReputationFinalizedQueryV1>,
        query_policy: ReputationJournalDeliveryPolicyV1,
    ) -> Result<Self, ReputationRuntimeError> {
        query_policy.validate()?;
        if outbox.policy.chain_id != query_policy.chain_id {
            return Err(ReputationRuntimeError::RuntimeBindingMismatch);
        }
        outbox.ensure_sealing_binding()?;
        qualify_runtime_provider(
            &query_policy.finalized_query_handle,
            query_policy.finalized_query_qualification,
            query.as_ref(),
        )?;
        Ok(Self {
            outbox,
            query,
            query_policy,
        })
    }

    fn from_qualified_delivery_worker(
        outbox: Arc<ReputationJournalProducerOutboxV1>,
        query: Arc<dyn ReputationFinalizedQueryV1>,
        query_policy: ReputationJournalDeliveryPolicyV1,
    ) -> Self {
        Self {
            outbox,
            query,
            query_policy,
        }
    }

    /// Admit one already authenticated and externally sequenced validation.
    ///
    /// Non-attributable outcomes are validated but intentionally do not enter
    /// durable provider-reputation state. Provider-attributable outcomes use
    /// the caller-supplied gateway sequence exactly; this method never owns an
    /// allocator or accepts a request context from which it could invent one.
    ///
    /// # Errors
    ///
    /// Rejects malformed outcomes, gateway-sequence rollback/equivocation,
    /// finalized source conflicts, provider drift, or durable sealing failure.
    pub fn enqueue_authenticated_validation(
        &self,
        provider_id: ProviderId,
        outcome: StreamTokenValidationOutcomeV1,
    ) -> Result<StreamTokenReputationAdmissionOutcomeV1, ReputationRuntimeError> {
        if !outcome.status.counts_for_provider() {
            self.ensure_bindings()?;
            let state = self.outbox.lock_durable_state()?;
            journal_entry_for_payload(
                &state.checkpoint,
                provider_id,
                outcome.validated_at_unix_ms,
                ReputationJournalPayloadV1::StreamTokenValidation(outcome),
            )?;
            drop(state);
            self.ensure_bindings()?;
            return Ok(StreamTokenReputationAdmissionOutcomeV1::NotCounted);
        }
        let source_time_unix_ms = outcome.validated_at_unix_ms;
        enqueue_native_payload_with_finalized_replay(
            self.outbox.as_ref(),
            self.query.as_ref(),
            &self.query_policy,
            provider_id,
            source_time_unix_ms,
            ReputationJournalPayloadV1::StreamTokenValidation(outcome),
        )
        .map(StreamTokenReputationAdmissionOutcomeV1::Enqueued)
    }

    fn ensure_bindings(&self) -> Result<(), ReputationRuntimeError> {
        self.outbox.ensure_sealing_binding()?;
        self.query_policy
            .revalidate_query_provider(self.query.as_ref())
    }

    #[cfg(test)]
    fn enqueue_validation(
        &self,
        gateway_id: [u8; 32],
        context: &StreamTokenValidationRequestContextV1,
        validation: StreamTokenCountedValidationV1,
    ) -> Result<ReputationJournalEnqueueOutcomeV1, ReputationRuntimeError> {
        self.outbox
            .enqueue_counted_stream_token_validation(gateway_id, context, validation)
    }
}

fn enqueue_native_payload_with_finalized_replay(
    outbox: &ReputationJournalProducerOutboxV1,
    query: &dyn ReputationFinalizedQueryV1,
    query_policy: &ReputationJournalDeliveryPolicyV1,
    provider_id: ProviderId,
    source_time_unix_ms: u64,
    payload: ReputationJournalPayloadV1,
) -> Result<ReputationJournalEnqueueOutcomeV1, ReputationRuntimeError> {
    outbox.ensure_sealing_binding()?;
    query_policy.revalidate_query_provider(query)?;
    let result = (|| {
        let source_id = payload.source_id();
        let source_material_digest =
            journal_source_material_digest(provider_id, source_time_unix_ms, None, &payload)?;
        let source_query = FindSorafsReputationJournalEventBySourceId::new(source_id, None);

        for _ in 0..NATIVE_SOURCE_REPLAY_MAX_QUERY_ATTEMPTS_V1 {
            let (mutation_generation, evicted_committed_floor, observed_finalized) = {
                let state = outbox.lock_durable_state()?;
                if let Some(outcome) = retained_source_enqueue_outcome(
                    &state.checkpoint,
                    source_id,
                    source_material_digest,
                ) {
                    return outcome;
                }
                journal_entry_for_payload(
                    &state.checkpoint,
                    provider_id,
                    source_time_unix_ms,
                    payload.clone(),
                )?;
                (
                    state.mutation_generation,
                    state.checkpoint.source_replay_evicted_committed,
                    state.checkpoint.observed_finalized,
                )
            };

            query_policy.revalidate_query_provider(query)?;
            let view_result = query.reputation_journal_event_by_source_id(
                &query_policy.chain_id,
                u64::MAX,
                source_query,
            );
            query_policy.revalidate_query_provider(query)?;
            let view = view_result?;
            view.validate_for_request(&query_policy.chain_id, u64::MAX, source_query)?;
            validate_source_replay_anchor(
                &view.anchor,
                evicted_committed_floor,
                observed_finalized,
            )?;
            let finalized = view
                .event
                .map(|event| {
                    let digest = journal_source_material_digest(
                        event.entry.provider_id,
                        event.entry.source_time_unix_ms,
                        event.entry.predecessor_event_id,
                        &event.entry.payload,
                    )?;
                    Ok::<_, ReputationRuntimeError>((event.entry.event_id, digest))
                })
                .transpose()?;

            let mut state = outbox.lock_durable_state()?;
            if state.mutation_generation != mutation_generation {
                continue;
            }
            validate_source_replay_anchor(
                &view.anchor,
                state.checkpoint.source_replay_evicted_committed,
                state.checkpoint.observed_finalized,
            )?;
            if let Some(outcome) = retained_source_enqueue_outcome(
                &state.checkpoint,
                source_id,
                source_material_digest,
            ) {
                return outcome;
            }
            return match finalized {
                Some((event_id, digest)) if digest == source_material_digest => {
                    Ok(ReputationJournalEnqueueOutcomeV1::ExactReplay { event_id })
                }
                Some(_) => Err(ReputationRuntimeError::JournalSourceConflict),
                None => outbox.enqueue_payload_locked(
                    &mut state,
                    provider_id,
                    source_time_unix_ms,
                    payload,
                ),
            };
        }
        Err(ReputationRuntimeError::JournalReplayRaceExhausted)
    })();
    query_policy.revalidate_query_provider(query)?;
    outbox.ensure_sealing_binding()?;
    result
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RetainedJournalIdentity {
    event_id: ReputationJournalEventIdV1,
    source_id: ReputationJournalSourceIdV1,
    entry_digest: [u8; 32],
    source_material_digest: [u8; 32],
}

fn retained_journal_identities(
    checkpoint: &ReputationJournalProducerCheckpointV1,
) -> impl Iterator<Item = RetainedJournalIdentity> + '_ {
    checkpoint
        .pending
        .iter()
        .map(|entry| RetainedJournalIdentity {
            event_id: entry.entry.event_id,
            source_id: entry.entry.source_id,
            entry_digest: entry.entry_digest,
            source_material_digest: entry.source_material_digest,
        })
        .chain(
            checkpoint
                .completed
                .iter()
                .map(|entry| RetainedJournalIdentity {
                    event_id: entry.event_id,
                    source_id: entry.source_id,
                    entry_digest: entry.entry_digest,
                    source_material_digest: entry.source_material_digest,
                }),
        )
        .chain(
            checkpoint
                .observed
                .iter()
                .map(|entry| RetainedJournalIdentity {
                    event_id: entry.event_id,
                    source_id: entry.source_id,
                    entry_digest: entry.entry_digest,
                    source_material_digest: entry.source_material_digest,
                }),
        )
        .chain(
            checkpoint
                .dead_letters
                .iter()
                .map(|entry| RetainedJournalIdentity {
                    event_id: entry.event_id,
                    source_id: entry.source_id,
                    entry_digest: entry.entry_digest,
                    source_material_digest: entry.source_material_digest,
                }),
        )
}

fn retained_source_enqueue_outcome(
    checkpoint: &ReputationJournalProducerCheckpointV1,
    source_id: ReputationJournalSourceIdV1,
    source_material_digest: [u8; 32],
) -> Option<Result<ReputationJournalEnqueueOutcomeV1, ReputationRuntimeError>> {
    retained_journal_identities(checkpoint)
        .find(|retained| retained.source_id == source_id)
        .map(|retained| {
            if retained.source_material_digest == source_material_digest {
                Ok(ReputationJournalEnqueueOutcomeV1::ExactReplay {
                    event_id: retained.event_id,
                })
            } else {
                Err(ReputationRuntimeError::JournalSourceConflict)
            }
        })
}

fn ensure_retained_journal_identities_unique(
    checkpoint: &ReputationJournalProducerCheckpointV1,
) -> Result<(), ReputationRuntimeError> {
    let mut event_ids = BTreeSet::new();
    let mut source_ids = BTreeSet::new();
    for retained in retained_journal_identities(checkpoint) {
        if retained.event_id == ReputationJournalEventIdV1::ZERO
            || retained.source_id == ReputationJournalSourceIdV1::ZERO
            || retained.entry_digest == [0; 32]
            || retained.source_material_digest == [0; 32]
            || !event_ids.insert(retained.event_id)
            || !source_ids.insert(retained.source_id)
        {
            return Err(ReputationRuntimeError::JournalSourceConflict);
        }
    }
    Ok(())
}

fn retained_committed_identities(
    checkpoint: &ReputationJournalProducerCheckpointV1,
) -> impl Iterator<Item = ReputationCommittedEventIdentityV1> + '_ {
    checkpoint
        .completed
        .iter()
        .map(|entry| entry.committed)
        .chain(checkpoint.observed.iter().map(|entry| entry.committed))
}

fn validate_new_committed_identity(
    checkpoint: &ReputationJournalProducerCheckpointV1,
    committed: ReputationCommittedEventIdentityV1,
) -> Result<(), ReputationRuntimeError> {
    committed
        .validate()
        .map_err(ReputationRuntimeError::Projector)?;
    if checkpoint
        .source_replay_evicted_committed
        .is_some_and(|floor| !committed_identity_strictly_after(committed, floor))
    {
        return Err(ReputationRuntimeError::JournalAcknowledgementConflict);
    }
    for retained in retained_committed_identities(checkpoint) {
        let conflicts = if retained.sequence == committed.sequence {
            true
        } else if retained.sequence < committed.sequence {
            retained.block_height > committed.block_height
                || (retained.block_height == committed.block_height
                    && (retained.block_hash != committed.block_hash
                        || retained.event_index >= committed.event_index))
        } else {
            retained.block_height < committed.block_height
                || (retained.block_height == committed.block_height
                    && (retained.block_hash != committed.block_hash
                        || retained.event_index <= committed.event_index))
        };
        if conflicts {
            return Err(ReputationRuntimeError::JournalAcknowledgementConflict);
        }
    }
    Ok(())
}

fn committed_identity_strictly_after(
    current: ReputationCommittedEventIdentityV1,
    previous: ReputationCommittedEventIdentityV1,
) -> bool {
    current.sequence > previous.sequence
        && (current.block_height > previous.block_height
            || (current.block_height == previous.block_height
                && current.block_hash == previous.block_hash
                && current.event_index > previous.event_index))
}

fn validate_retained_committed_lineage(
    checkpoint: &ReputationJournalProducerCheckpointV1,
) -> Result<(), ReputationRuntimeError> {
    let mut retained = retained_committed_identities(checkpoint).collect::<Vec<_>>();
    retained.sort_by_key(|committed| committed.sequence);
    for pair in retained.windows(2) {
        let [previous, current] = pair else {
            unreachable!("windows(2) always contains two entries");
        };
        if !committed_identity_strictly_after(*current, *previous) {
            return Err(ReputationRuntimeError::InvalidCheckpoint);
        }
    }
    Ok(())
}

fn compact_journal_tombstones(
    checkpoint: &mut ReputationJournalProducerCheckpointV1,
    maximum: u32,
) -> Result<(), ReputationRuntimeError> {
    let tombstone_limit =
        usize::try_from(maximum).map_err(|_| ReputationRuntimeError::JournalResourceExhausted)?;
    while checkpoint
        .completed
        .len()
        .checked_add(checkpoint.observed.len())
        .ok_or(ReputationRuntimeError::JournalResourceExhausted)?
        > tombstone_limit
    {
        let evicted = evict_oldest_journal_tombstone(checkpoint)
            .ok_or(ReputationRuntimeError::JournalResourceExhausted)?;
        if checkpoint
            .source_replay_evicted_committed
            .is_some_and(|floor| !committed_identity_strictly_after(evicted, floor))
        {
            return Err(ReputationRuntimeError::JournalAcknowledgementConflict);
        }
        checkpoint.source_replay_evicted_committed = Some(evicted);
        checkpoint.source_replay_eviction_count = checkpoint
            .source_replay_eviction_count
            .checked_add(1)
            .ok_or(ReputationRuntimeError::JournalResourceExhausted)?;
    }
    Ok(())
}

fn evict_oldest_journal_tombstone(
    checkpoint: &mut ReputationJournalProducerCheckpointV1,
) -> Option<ReputationCommittedEventIdentityV1> {
    let completed_oldest = checkpoint
        .completed
        .iter()
        .enumerate()
        .min_by_key(|(_, entry)| entry.committed.sequence)
        .map(|(position, entry)| (position, entry.committed.sequence));
    let observed_oldest = checkpoint
        .observed
        .first()
        .map(|entry| entry.committed.sequence);
    match (completed_oldest, observed_oldest) {
        (Some((position, completed)), Some(observed)) if completed <= observed => {
            Some(checkpoint.completed.remove(position).committed)
        }
        (Some(_), Some(_)) | (None, Some(_)) => Some(checkpoint.observed.remove(0).committed),
        (Some((position, _)), None) => Some(checkpoint.completed.remove(position).committed),
        (None, None) => None,
    }
}

fn stream_token_admission_eviction_plan(
    checkpoint: &ReputationJournalProducerCheckpointV1,
) -> Vec<ReputationJournalEventIdV1> {
    let pinned_bindings = checkpoint
        .stream_token_gateway_heads
        .iter()
        .map(|head| head.binding)
        .collect::<BTreeSet<_>>();
    let mut candidates = checkpoint
        .stream_token_gateway_admissions
        .iter()
        .filter(|admission| !pinned_bindings.contains(&admission.binding))
        .map(|admission| {
            (
                (
                    admission.binding.gateway_sequence,
                    admission.binding.gateway_id,
                    admission.event_id,
                ),
                admission.event_id,
            )
        })
        .collect::<Vec<_>>();
    candidates.sort_by_key(|(age, _)| *age);
    candidates
        .into_iter()
        .map(|(_, event_id)| event_id)
        .collect()
}

struct JournalCheckpointEvictionProbe {
    checkpoint: ReputationJournalProducerCheckpointV1,
    removed: Vec<StoredStreamTokenGatewayAdmissionV1>,
    prefix: usize,
}

impl JournalCheckpointEvictionProbe {
    fn new(checkpoint: &ReputationJournalProducerCheckpointV1, plan_len: usize) -> Self {
        Self {
            checkpoint: checkpoint.clone(),
            removed: Vec::with_capacity(plan_len),
            prefix: 0,
        }
    }

    fn move_to_prefix(
        &mut self,
        plan: &[ReputationJournalEventIdV1],
        target: usize,
    ) -> Result<(), ReputationRuntimeError> {
        if target > plan.len() {
            return Err(ReputationRuntimeError::InvalidCheckpoint);
        }
        while self.prefix < target {
            let event_id = plan[self.prefix];
            let position = self
                .checkpoint
                .stream_token_gateway_admissions
                .iter()
                .position(|admission| admission.event_id == event_id)
                .ok_or(ReputationRuntimeError::InvalidCheckpoint)?;
            self.removed.push(
                self.checkpoint
                    .stream_token_gateway_admissions
                    .swap_remove(position),
            );
            self.prefix = self
                .prefix
                .checked_add(1)
                .ok_or(ReputationRuntimeError::InvalidCheckpoint)?;
        }
        while self.prefix > target {
            let admission = self
                .removed
                .pop()
                .ok_or(ReputationRuntimeError::InvalidCheckpoint)?;
            self.checkpoint
                .stream_token_gateway_admissions
                .push(admission);
            self.prefix -= 1;
        }
        self.checkpoint
            .stream_token_gateway_admissions
            .sort_by_key(|admission| {
                (
                    admission.binding.gateway_id,
                    admission.binding.gateway_sequence,
                )
            });
        Ok(())
    }

    fn encoded_frame_len(&self) -> Result<usize, ReputationRuntimeError> {
        // This avoids materializing the final output Vec for a probe. Norito's
        // field serializers may still use their normal staging allocations.
        norito::core::encoded_frame_len(&self.checkpoint)
            .map_err(|_| ReputationRuntimeError::CanonicalEncoding)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct JournalCheckpointEvictionSearch {
    prefix: usize,
    #[cfg(test)]
    probes: usize,
}

fn checkpoint_frame_fits(encoded_len: usize, checkpoint_max_bytes: u64) -> bool {
    u64::try_from(encoded_len).unwrap_or(u64::MAX) <= checkpoint_max_bytes
}

fn smallest_stream_token_admission_eviction_prefix(
    checkpoint: &ReputationJournalProducerCheckpointV1,
    plan: &[ReputationJournalEventIdV1],
    checkpoint_max_bytes: u64,
    original_encoded_len: usize,
) -> Result<JournalCheckpointEvictionSearch, ReputationRuntimeError> {
    if checkpoint_frame_fits(original_encoded_len, checkpoint_max_bytes) {
        return Ok(JournalCheckpointEvictionSearch {
            prefix: 0,
            #[cfg(test)]
            probes: 0,
        });
    }
    if plan.is_empty() {
        return Err(ReputationRuntimeError::CheckpointTooLarge);
    }

    let mut probe = JournalCheckpointEvictionProbe::new(checkpoint, plan.len());
    probe.move_to_prefix(plan, plan.len())?;
    #[cfg(test)]
    let mut probes = 1;
    if !checkpoint_frame_fits(probe.encoded_frame_len()?, checkpoint_max_bytes) {
        return Err(ReputationRuntimeError::CheckpointTooLarge);
    }

    // Prefix zero is already known to be too large and the full plan is known
    // to fit. The encoded size is monotonic because the plan only removes
    // complete admission rows, so a lower-bound search finds the unique
    // smallest fitting prefix.
    let mut lower = 1;
    let mut upper = plan.len();
    while lower < upper {
        let middle = lower + (upper - lower) / 2;
        probe.move_to_prefix(plan, middle)?;
        #[cfg(test)]
        {
            probes += 1;
        }
        if checkpoint_frame_fits(probe.encoded_frame_len()?, checkpoint_max_bytes) {
            upper = middle;
        } else {
            lower = middle
                .checked_add(1)
                .ok_or(ReputationRuntimeError::InvalidCheckpoint)?;
        }
    }
    Ok(JournalCheckpointEvictionSearch {
        prefix: lower,
        #[cfg(test)]
        probes,
    })
}

fn apply_stream_token_admission_eviction_prefix(
    checkpoint: &mut ReputationJournalProducerCheckpointV1,
    plan: &[ReputationJournalEventIdV1],
    prefix: usize,
) -> Result<(), ReputationRuntimeError> {
    let selected = plan
        .get(..prefix)
        .ok_or(ReputationRuntimeError::InvalidCheckpoint)?
        .iter()
        .copied()
        .collect::<BTreeSet<_>>();
    if selected.len() != prefix {
        return Err(ReputationRuntimeError::InvalidCheckpoint);
    }
    let original_len = checkpoint.stream_token_gateway_admissions.len();
    checkpoint
        .stream_token_gateway_admissions
        .retain(|admission| !selected.contains(&admission.event_id));
    if original_len.checked_sub(checkpoint.stream_token_gateway_admissions.len()) != Some(prefix) {
        return Err(ReputationRuntimeError::InvalidCheckpoint);
    }
    Ok(())
}

fn encode_bounded_journal_checkpoint(
    mut candidate: ReputationJournalProducerCheckpointV1,
    policy: &ReputationJournalProducerPolicyV1,
    policy_digest: [u8; 32],
    checkpoint_max_bytes: u64,
) -> Result<(ReputationJournalProducerCheckpointV1, Vec<u8>), ReputationRuntimeError> {
    validate_journal_checkpoint_structure(&candidate, policy, policy_digest)?;
    let original_encoded_len = norito::core::encoded_frame_len(&candidate)
        .map_err(|_| ReputationRuntimeError::CanonicalEncoding)?;
    let eviction_plan = stream_token_admission_eviction_plan(&candidate);
    let search = smallest_stream_token_admission_eviction_prefix(
        &candidate,
        &eviction_plan,
        checkpoint_max_bytes,
        original_encoded_len,
    )?;
    if search.prefix > 0 {
        apply_stream_token_admission_eviction_prefix(
            &mut candidate,
            &eviction_plan,
            search.prefix,
        )?;
        validate_journal_checkpoint_structure(&candidate, policy, policy_digest)?;
    }

    let encoded_len = if search.prefix == 0 {
        original_encoded_len
    } else {
        norito::core::encoded_frame_len(&candidate)
            .map_err(|_| ReputationRuntimeError::CanonicalEncoding)?
    };
    if !checkpoint_frame_fits(encoded_len, checkpoint_max_bytes) {
        return Err(ReputationRuntimeError::CheckpointTooLarge);
    }
    let encoded =
        norito::to_bytes(&candidate).map_err(|_| ReputationRuntimeError::CanonicalEncoding)?;
    if encoded.len() != encoded_len || !checkpoint_frame_fits(encoded.len(), checkpoint_max_bytes) {
        return Err(ReputationRuntimeError::CanonicalEncoding);
    }
    Ok((candidate, encoded))
}

fn validate_journal_scan_progress(
    checkpoint: &ReputationJournalProducerCheckpointV1,
    observed: ReputationJournalFinalizedCursorV1,
) -> Result<(), ReputationRuntimeError> {
    observed
        .validate()
        .map_err(|_| ReputationRuntimeError::InvalidQueryPage)?;
    if let Some(previous) = checkpoint.observed_finalized {
        if observed.height < previous.height
            || observed.finalized_at_unix_ms < previous.finalized_at_unix_ms
        {
            return Err(ReputationRuntimeError::FinalizedRollback);
        }
        if observed.height == previous.height
            && (observed.block_hash != previous.block_hash
                || observed.finalized_at_unix_ms != previous.finalized_at_unix_ms)
        {
            return Err(ReputationRuntimeError::FinalizedFork);
        }
    }
    Ok(())
}

fn validate_source_replay_anchor(
    anchor: &ReputationFinalizedAnchorV1,
    evicted_committed_floor: Option<ReputationCommittedEventIdentityV1>,
    observed_finalized: Option<ReputationJournalFinalizedCursorV1>,
) -> Result<(), ReputationRuntimeError> {
    anchor.validate()?;
    if let Some(floor) = evicted_committed_floor {
        floor
            .validate()
            .map_err(ReputationRuntimeError::Projector)?;
        if anchor.identity.height < floor.block_height {
            return Err(ReputationRuntimeError::FinalizedRollback);
        }
        if anchor.identity.height == floor.block_height
            && anchor.identity.block_hash != floor.block_hash
        {
            return Err(ReputationRuntimeError::FinalizedFork);
        }
    }
    if let Some(observed) = observed_finalized {
        observed
            .validate()
            .map_err(|_| ReputationRuntimeError::InvalidCheckpoint)?;
        if anchor.identity.height < observed.height {
            return Err(ReputationRuntimeError::FinalizedRollback);
        }
        if anchor.identity.height == observed.height
            && (anchor.identity.block_hash != observed.block_hash
                || anchor.finalized_at_unix_ms != observed.finalized_at_unix_ms)
        {
            return Err(ReputationRuntimeError::FinalizedFork);
        }
        if anchor.finalized_at_unix_ms < observed.finalized_at_unix_ms {
            return Err(ReputationRuntimeError::FinalizedRollback);
        }
    }
    Ok(())
}

fn instruction_for_entry(
    entry: &ReputationJournalEntryV1,
) -> Result<ReputationJournalAppendInstructionV1, ReputationRuntimeError> {
    match entry.source_kind() {
        ReputationJournalSourceKindV1::Por => Ok(ReputationJournalAppendInstructionV1::Por(
            AppendSorafsPorReputationJournalEntry::new(entry.clone()),
        )),
        ReputationJournalSourceKindV1::StreamToken => {
            Ok(ReputationJournalAppendInstructionV1::StreamToken(
                AppendSorafsStreamTokenReputationJournalEntry::new(entry.clone()),
            ))
        }
        ReputationJournalSourceKindV1::ProviderDispute => {
            Err(ReputationRuntimeError::InvalidCheckpoint)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, NoritoSerialize)]
struct ReputationJournalSourceMaterialV1 {
    provider_id: ProviderId,
    source_time_unix_ms: u64,
    predecessor_event_id: Option<ReputationJournalEventIdV1>,
    payload: ReputationJournalPayloadV1,
}

fn journal_source_material_digest(
    provider_id: ProviderId,
    source_time_unix_ms: u64,
    predecessor_event_id: Option<ReputationJournalEventIdV1>,
    payload: &ReputationJournalPayloadV1,
) -> Result<[u8; 32], ReputationRuntimeError> {
    hash_canonical(
        b"sorafs-reputation-journal-source-material-v1",
        &ReputationJournalSourceMaterialV1 {
            provider_id,
            source_time_unix_ms,
            predecessor_event_id,
            payload: payload.clone(),
        },
    )
}

fn journal_entry_digest(
    entry: &ReputationJournalEntryV1,
) -> Result<[u8; 32], ReputationRuntimeError> {
    hash_canonical(b"sorafs-reputation-journal-producer-entry-v1", entry)
}

fn stream_token_admission_digest(
    provider_id: ProviderId,
    outcome: &StreamTokenValidationOutcomeV1,
) -> Result<[u8; 32], ReputationRuntimeError> {
    // `validated_at_unix_ms` is intentionally excluded from allocator replay
    // identity. A retry of the same nonce-bound request may be observed later,
    // but must return the first durable event (whose original timestamp remains
    // authoritative) rather than manufacture another gateway sequence.
    let status_bytes =
        norito::to_bytes(&outcome.status).map_err(|_| ReputationRuntimeError::CanonicalEncoding)?;
    let status_len =
        u64::try_from(status_bytes.len()).map_err(|_| ReputationRuntimeError::CanonicalEncoding)?;
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"sorafs.reputation.stream-token.admission.v1");
    hasher.update(provider_id.as_bytes());
    hasher.update(&outcome.binding.gateway_id);
    hasher.update(&outcome.binding.gateway_sequence.to_le_bytes());
    hasher.update(&outcome.binding.request_context_digest);
    match outcome.token_body_digest {
        Some(digest) => {
            hasher.update(&[1]);
            hasher.update(&digest);
        }
        None => {
            hasher.update(&[0]);
        }
    }
    match outcome.token_key_version {
        Some(version) => {
            hasher.update(&[1]);
            hasher.update(&version.to_le_bytes());
        }
        None => {
            hasher.update(&[0]);
        }
    }
    hasher.update(&status_len.to_le_bytes());
    hasher.update(&status_bytes);
    Ok(*hasher.finalize().as_bytes())
}

fn inspect_stream_token_gateway_admission(
    checkpoint: &ReputationJournalProducerCheckpointV1,
    entry: &ReputationJournalEntryV1,
) -> Result<Option<ReputationJournalEventIdV1>, ReputationRuntimeError> {
    let ReputationJournalPayloadV1::StreamTokenValidation(outcome) = &entry.payload else {
        return Ok(None);
    };
    if !outcome.status.counts_for_provider() {
        return Err(ReputationRuntimeError::InvalidJournalEntry);
    }
    if let Some(retained) = checkpoint
        .stream_token_gateway_admissions
        .iter()
        .find(|retained| {
            retained.binding.gateway_id == outcome.binding.gateway_id
                && retained.binding.gateway_sequence == outcome.binding.gateway_sequence
        })
    {
        let admission_digest = stream_token_admission_digest(entry.provider_id, outcome)?;
        return if retained.binding == outcome.binding
            && retained.admission_digest == admission_digest
            && retained.event_id == entry.event_id
            && retained.entry == *entry
        {
            Ok(Some(retained.event_id))
        } else {
            Err(ReputationRuntimeError::JournalSourceConflict)
        };
    }
    let Some(head) = checkpoint
        .stream_token_gateway_heads
        .iter()
        .find(|head| head.binding.gateway_id == outcome.binding.gateway_id)
    else {
        return Ok(None);
    };
    if outcome.binding.gateway_sequence < head.binding.gateway_sequence {
        return Err(ReputationRuntimeError::JournalSourceConflict);
    }
    if outcome.binding.gateway_sequence > head.binding.gateway_sequence {
        return Ok(None);
    }
    let admission_digest = stream_token_admission_digest(entry.provider_id, outcome)?;
    if head.binding != outcome.binding || head.admission_digest != admission_digest {
        return Err(ReputationRuntimeError::JournalSourceConflict);
    }
    if head.event_id != entry.event_id {
        return Err(ReputationRuntimeError::JournalSourceConflict);
    }
    Ok(Some(head.event_id))
}

fn retain_stream_token_gateway_admission(
    checkpoint: &mut ReputationJournalProducerCheckpointV1,
    entry: &ReputationJournalEntryV1,
) -> Result<(), ReputationRuntimeError> {
    let ReputationJournalPayloadV1::StreamTokenValidation(outcome) = &entry.payload else {
        return Ok(());
    };
    if !outcome.status.counts_for_provider() {
        return Err(ReputationRuntimeError::InvalidJournalEntry);
    }
    let admission_digest = stream_token_admission_digest(entry.provider_id, outcome)?;
    let retained = StoredStreamTokenGatewayHeadV1 {
        binding: outcome.binding,
        admission_digest,
        event_id: entry.event_id,
    };
    match checkpoint
        .stream_token_gateway_heads
        .iter_mut()
        .find(|head| head.binding.gateway_id == outcome.binding.gateway_id)
    {
        Some(head) => {
            if outcome.binding.gateway_sequence <= head.binding.gateway_sequence {
                return Err(ReputationRuntimeError::JournalSourceConflict);
            }
            *head = retained;
        }
        None => {
            if checkpoint.stream_token_gateway_heads.len()
                >= REPUTATION_STREAM_TOKEN_GATEWAY_HEADS_MAX_V1
            {
                return Err(ReputationRuntimeError::JournalResourceExhausted);
            }
            checkpoint.stream_token_gateway_heads.push(retained);
        }
    }
    checkpoint
        .stream_token_gateway_heads
        .sort_by_key(|head| head.binding.gateway_id);
    retain_stream_token_gateway_admission_suffix(
        checkpoint,
        StoredStreamTokenGatewayAdmissionV1 {
            binding: outcome.binding,
            admission_digest,
            event_id: entry.event_id,
            entry: entry.clone(),
        },
        REPUTATION_STREAM_TOKEN_GATEWAY_ADMISSIONS_MAX_V1,
    )
}

fn reconcile_finalized_stream_token_gateway_admission(
    checkpoint: &mut ReputationJournalProducerCheckpointV1,
    entry: &ReputationJournalEntryV1,
) -> Result<(), ReputationRuntimeError> {
    let ReputationJournalPayloadV1::StreamTokenValidation(outcome) = &entry.payload else {
        return Ok(());
    };
    if !outcome.status.counts_for_provider() {
        // Chain-authoritative excluded outcomes remain in the generic
        // committed/observed reconciliation state, but they can never create
        // local replay admissions or advance a gateway allocator head.
        return Ok(());
    }
    let admission_digest = stream_token_admission_digest(entry.provider_id, outcome)?;
    let retained = StoredStreamTokenGatewayHeadV1 {
        binding: outcome.binding,
        admission_digest,
        event_id: entry.event_id,
    };
    match checkpoint
        .stream_token_gateway_heads
        .iter_mut()
        .find(|head| head.binding.gateway_id == outcome.binding.gateway_id)
    {
        Some(head) if outcome.binding.gateway_sequence < head.binding.gateway_sequence => {
            // A finalized scan may legitimately observe an older locally
            // pending sequence after a newer sequence was admitted. The typed
            // finalized page plus the event/source checks below authenticate
            // the row, while the durable local high-water mark never moves backwards.
        }
        Some(head) if outcome.binding.gateway_sequence == head.binding.gateway_sequence => {
            if *head != retained {
                return Err(ReputationRuntimeError::JournalSourceConflict);
            }
        }
        Some(head) => *head = retained,
        None => {
            if checkpoint.stream_token_gateway_heads.len()
                >= REPUTATION_STREAM_TOKEN_GATEWAY_HEADS_MAX_V1
            {
                return Err(ReputationRuntimeError::JournalResourceExhausted);
            }
            checkpoint.stream_token_gateway_heads.push(retained);
            checkpoint
                .stream_token_gateway_heads
                .sort_by_key(|head| head.binding.gateway_id);
        }
    }
    retain_stream_token_gateway_admission_suffix(
        checkpoint,
        StoredStreamTokenGatewayAdmissionV1 {
            binding: outcome.binding,
            admission_digest,
            event_id: entry.event_id,
            entry: entry.clone(),
        },
        REPUTATION_STREAM_TOKEN_GATEWAY_ADMISSIONS_MAX_V1,
    )
}

fn retain_stream_token_gateway_admission_suffix(
    checkpoint: &mut ReputationJournalProducerCheckpointV1,
    retained: StoredStreamTokenGatewayAdmissionV1,
    max_retained: usize,
) -> Result<(), ReputationRuntimeError> {
    if let Some(existing) = checkpoint
        .stream_token_gateway_admissions
        .iter()
        .find(|existing| {
            existing.binding.gateway_id == retained.binding.gateway_id
                && existing.binding.gateway_sequence == retained.binding.gateway_sequence
        })
    {
        return if *existing == retained {
            Ok(())
        } else {
            Err(ReputationRuntimeError::JournalSourceConflict)
        };
    }
    checkpoint.stream_token_gateway_admissions.push(retained);
    while checkpoint.stream_token_gateway_admissions.len() > max_retained {
        if !evict_oldest_non_head_stream_token_admission(checkpoint) {
            return Err(ReputationRuntimeError::JournalResourceExhausted);
        }
    }
    checkpoint
        .stream_token_gateway_admissions
        .sort_by_key(|admission| {
            (
                admission.binding.gateway_id,
                admission.binding.gateway_sequence,
            )
        });
    Ok(())
}

fn evict_oldest_non_head_stream_token_admission(
    checkpoint: &mut ReputationJournalProducerCheckpointV1,
) -> bool {
    let Some(position) = checkpoint
        .stream_token_gateway_admissions
        .iter()
        .enumerate()
        .filter_map(|(position, admission)| {
            let head = checkpoint
                .stream_token_gateway_heads
                .iter()
                .find(|head| head.binding.gateway_id == admission.binding.gateway_id)?;
            (head.binding != admission.binding).then_some((
                position,
                (
                    admission.binding.gateway_sequence,
                    admission.binding.gateway_id,
                    admission.event_id,
                ),
            ))
        })
        .min_by_key(|(_, age)| *age)
        .map(|(position, _)| position)
    else {
        return false;
    };
    checkpoint.stream_token_gateway_admissions.remove(position);
    true
}

fn apply_authority_policy_record(
    checkpoint: &mut ReputationJournalProducerCheckpointV1,
    record: ReputationJournalAuthorityPolicyRecordV1,
    finalized_at_unix_ms: u64,
) -> Result<ReputationJournalPolicySyncOutcomeV1, ReputationRuntimeError> {
    record
        .validate()
        .map_err(|_| ReputationRuntimeError::InvalidAuthorityPolicy)?;
    if record.activated_at_unix_ms > finalized_at_unix_ms {
        return Err(ReputationRuntimeError::InvalidAuthorityPolicy);
    }
    let active = checkpoint
        .authority_policies
        .last()
        .ok_or(ReputationRuntimeError::InvalidCheckpoint)?;
    let active_digest = active
        .canonical_digest()
        .map_err(|_| ReputationRuntimeError::InvalidCheckpoint)?;
    if record.policy_digest == active_digest {
        if record.policy != *active {
            return Err(ReputationRuntimeError::InvalidAuthorityPolicy);
        }
        return match &checkpoint.active_authority_policy_record {
            Some(existing) if existing == &record => {
                Ok(ReputationJournalPolicySyncOutcomeV1::ExactReplay)
            }
            Some(_) => Err(ReputationRuntimeError::AuthorityPolicyRecordConflict),
            None => {
                if checkpoint.pending.iter().any(|delivery| {
                    delivery.entry.source_time_unix_ms < record.activated_at_unix_ms
                }) {
                    return Err(ReputationRuntimeError::InvalidAuthorityPolicy);
                }
                checkpoint.authority_policy_records.push(record.clone());
                checkpoint.active_authority_policy_record = Some(record);
                Ok(ReputationJournalPolicySyncOutcomeV1::Initialized)
            }
        };
    }
    let expected_revision = active
        .revision
        .checked_add(1)
        .ok_or(ReputationRuntimeError::AuthorityPolicyLineage)?;
    if record.policy.revision != expected_revision
        || record.policy.predecessor_policy_digest != Some(active_digest)
        || checkpoint.authority_policies.len()
            >= REPUTATION_JOURNAL_PRODUCER_MAX_POLICY_REVISIONS_V1
        || checkpoint
            .active_authority_policy_record
            .as_ref()
            .is_none_or(|active_record| {
                active_record.policy_digest != active_digest
                    || active_record.activated_at_unix_ms > record.activated_at_unix_ms
            })
    {
        return Err(ReputationRuntimeError::AuthorityPolicyLineage);
    }

    checkpoint.authority_policies.push(record.policy.clone());
    checkpoint.authority_policy_records.push(record.clone());
    checkpoint.active_authority_policy_record = Some(record.clone());
    let mut rebound_ready = 0_u32;
    let (pending, stream_token_gateway_heads, stream_token_gateway_admissions) = (
        &mut checkpoint.pending,
        &mut checkpoint.stream_token_gateway_heads,
        &mut checkpoint.stream_token_gateway_admissions,
    );
    for delivery in pending {
        if delivery.state != ReputationJournalDeliveryStateV1::Ready
            || delivery.entry.source_time_unix_ms < record.activated_at_unix_ms
        {
            continue;
        }
        let rebound = ReputationJournalEntryV1::try_new(
            delivery.entry.provider_id,
            record.policy_digest,
            record
                .policy
                .recorder_authority(delivery.entry.source_kind())
                .clone(),
            delivery.entry.source_time_unix_ms,
            delivery.entry.predecessor_event_id,
            delivery.entry.payload.clone(),
        )
        .map_err(|_| ReputationRuntimeError::InvalidJournalEntry)?;
        delivery.entry_digest = journal_entry_digest(&rebound)?;
        if let ReputationJournalPayloadV1::StreamTokenValidation(outcome) = &rebound.payload {
            let admission_digest = stream_token_admission_digest(rebound.provider_id, outcome)?;
            let head = stream_token_gateway_heads
                .iter_mut()
                .find(|head| head.binding.gateway_id == outcome.binding.gateway_id)
                .ok_or(ReputationRuntimeError::InvalidCheckpoint)?;
            if outcome.binding.gateway_sequence > head.binding.gateway_sequence {
                return Err(ReputationRuntimeError::InvalidCheckpoint);
            }
            if outcome.binding.gateway_sequence == head.binding.gateway_sequence {
                if head.binding != outcome.binding || head.admission_digest != admission_digest {
                    return Err(ReputationRuntimeError::InvalidCheckpoint);
                }
                head.event_id = rebound.event_id;
            }
            if let Some(admission) = stream_token_gateway_admissions
                .iter_mut()
                .find(|admission| admission.binding == outcome.binding)
            {
                if admission.admission_digest != admission_digest
                    || admission.event_id != delivery.entry.event_id
                    || admission.entry != delivery.entry
                {
                    return Err(ReputationRuntimeError::InvalidCheckpoint);
                }
                admission.event_id = rebound.event_id;
                admission.entry = rebound.clone();
            }
        }
        delivery.entry = rebound;
        rebound_ready = rebound_ready
            .checked_add(1)
            .ok_or(ReputationRuntimeError::JournalResourceExhausted)?;
    }
    ensure_retained_journal_identities_unique(checkpoint)?;
    Ok(ReputationJournalPolicySyncOutcomeV1::Rotated { rebound_ready })
}

fn decode_journal_checkpoint(
    bytes: &[u8],
    policy: &ReputationJournalProducerPolicyV1,
    policy_digest: [u8; 32],
) -> Result<ReputationJournalProducerCheckpointV1, ReputationRuntimeError> {
    let checkpoint: ReputationJournalProducerCheckpointV1 =
        decode_runtime_checkpoint(bytes, policy.checkpoint_max_bytes)?;
    validate_journal_checkpoint(&checkpoint, policy, policy_digest)?;
    Ok(checkpoint)
}

fn decode_journal_checkpoint_for_policy_recovery(
    bytes: &[u8],
    policy: &ReputationJournalProducerPolicyV1,
    policy_digest: [u8; 32],
) -> Result<ReputationJournalProducerCheckpointV1, ReputationRuntimeError> {
    let checkpoint: ReputationJournalProducerCheckpointV1 =
        decode_runtime_checkpoint(bytes, policy.checkpoint_max_bytes)?;
    validate_journal_checkpoint_structure(&checkpoint, policy, policy_digest)?;
    Ok(checkpoint)
}

fn journal_authority_policy_at(
    checkpoint: &ReputationJournalProducerCheckpointV1,
    source_time_unix_ms: u64,
) -> Result<&ReputationJournalAuthorityPolicyV1, ReputationRuntimeError> {
    if checkpoint.authority_policy_records.is_empty() {
        return Err(ReputationRuntimeError::AuthorityPolicyLineage);
    }
    if checkpoint.authority_policy_records.len() != checkpoint.authority_policies.len() {
        return Err(ReputationRuntimeError::InvalidCheckpoint);
    }
    checkpoint
        .authority_policy_records
        .iter()
        .zip(&checkpoint.authority_policies)
        .rev()
        .find_map(|(record, policy)| {
            (source_time_unix_ms >= record.activated_at_unix_ms).then_some((record, policy))
        })
        .ok_or(ReputationRuntimeError::InvalidAuthorityPolicy)
        .and_then(|(record, policy)| {
            if record.policy == *policy {
                Ok(policy)
            } else {
                Err(ReputationRuntimeError::InvalidCheckpoint)
            }
        })
}

fn journal_entry_for_payload(
    checkpoint: &ReputationJournalProducerCheckpointV1,
    provider_id: ProviderId,
    source_time_unix_ms: u64,
    payload: ReputationJournalPayloadV1,
) -> Result<ReputationJournalEntryV1, ReputationRuntimeError> {
    let source_policy = journal_authority_policy_at(checkpoint, source_time_unix_ms)?;
    let source_policy_digest = source_policy
        .canonical_digest()
        .map_err(|_| ReputationRuntimeError::InvalidCheckpoint)?;
    ReputationJournalEntryV1::try_new(
        provider_id,
        source_policy_digest,
        source_policy
            .recorder_authority(payload.source_kind())
            .clone(),
        source_time_unix_ms,
        None,
        payload,
    )
    .map_err(|_| ReputationRuntimeError::InvalidJournalEntry)
}

fn validate_journal_checkpoint(
    checkpoint: &ReputationJournalProducerCheckpointV1,
    policy: &ReputationJournalProducerPolicyV1,
    policy_digest: [u8; 32],
) -> Result<(), ReputationRuntimeError> {
    validate_journal_checkpoint_structure(checkpoint, policy, policy_digest)?;
    if checkpoint.authority_policies.last() != Some(&policy.authority_policy) {
        return Err(ReputationRuntimeError::InvalidCheckpoint);
    }
    Ok(())
}

fn decode_sealed_journal_checkpoint(
    record: &ReputationJournalSealedCheckpointRecordV1,
    policy: &ReputationJournalProducerPolicyV1,
    policy_digest: [u8; 32],
    policy_recovery: bool,
) -> Result<ReputationJournalProducerCheckpointV1, ReputationRuntimeError> {
    record.validate(policy.checkpoint_max_bytes)?;
    let checkpoint = if policy_recovery {
        decode_journal_checkpoint_for_policy_recovery(
            record.checkpoint_bytes(),
            policy,
            policy_digest,
        )?
    } else {
        decode_journal_checkpoint(record.checkpoint_bytes(), policy, policy_digest)?
    };
    if journal_checkpoint_digest(record.checkpoint_bytes())? != record.checkpoint_digest() {
        return Err(ReputationRuntimeError::InvalidSealedCheckpoint);
    }
    Ok(checkpoint)
}

fn classify_local_journal_checkpoint_divergence(
    local: &ReputationJournalProducerCheckpointV1,
    sealed: &ReputationJournalProducerCheckpointV1,
) -> ReputationRuntimeError {
    let local_finalized_height = local.observed_finalized.map_or(0, |cursor| cursor.height);
    let sealed_finalized_height = sealed.observed_finalized.map_or(0, |cursor| cursor.height);
    if local.source_replay_eviction_count < sealed.source_replay_eviction_count
        || local_finalized_height < sealed_finalized_height
        || local.last_assigned_sequence < sealed.last_assigned_sequence
    {
        ReputationRuntimeError::JournalCheckpointRollback
    } else {
        ReputationRuntimeError::JournalCheckpointFork
    }
}

fn map_journal_checkpoint_external_error(
    error: ReputationJournalCheckpointExternalErrorV1,
) -> ReputationRuntimeError {
    match error {
        ReputationJournalCheckpointExternalErrorV1::Unavailable => {
            ReputationRuntimeError::JournalCheckpointSealUnavailable
        }
        ReputationJournalCheckpointExternalErrorV1::Rejected => {
            ReputationRuntimeError::JournalCheckpointSealRejected
        }
        ReputationJournalCheckpointExternalErrorV1::Ambiguous => {
            ReputationRuntimeError::JournalCheckpointSealAmbiguous
        }
    }
}

fn load_latest_journal_checkpoint_qualified(
    policy: &ReputationJournalCheckpointSealingPolicyV1,
    runtime: &dyn ReputationJournalCheckpointRuntimeV1,
    checkpoint_max_bytes: u64,
) -> Result<Option<ReputationJournalSealedCheckpointRecordV1>, ReputationRuntimeError> {
    assert_runtime_provider_qualification(
        policy.provider_handle(),
        policy.provider_qualification(),
        runtime,
    )?;
    let result = runtime.load_latest();
    assert_runtime_provider_qualification(
        policy.provider_handle(),
        policy.provider_qualification(),
        runtime,
    )?;
    let record = result.map_err(map_journal_checkpoint_external_error)?;
    if let Some(record) = &record {
        record.to_canonical_bytes(checkpoint_max_bytes)?;
    }
    Ok(record)
}

fn seal_journal_checkpoint_record(
    policy: &ReputationJournalCheckpointSealingPolicyV1,
    runtime: &dyn ReputationJournalCheckpointRuntimeV1,
    checkpoint_max_bytes: u64,
    expected: Option<&ReputationJournalSealedCheckpointRecordV1>,
    next: &ReputationJournalSealedCheckpointRecordV1,
) -> Result<(), ReputationRuntimeError> {
    next.to_canonical_bytes(checkpoint_max_bytes)?;
    let current = load_latest_journal_checkpoint_qualified(policy, runtime, checkpoint_max_bytes)?;
    if current.as_ref() != expected {
        return Err(if current.is_none() {
            ReputationRuntimeError::JournalCheckpointSealMissing
        } else {
            ReputationRuntimeError::JournalCheckpointFork
        });
    }
    let result = runtime.compare_and_swap_latest(
        expected.map(ReputationJournalSealedCheckpointRecordV1::revision),
        next,
    );
    let qualification = assert_runtime_provider_qualification(
        policy.provider_handle(),
        policy.provider_qualification(),
        runtime,
    );
    match result {
        Err(ReputationJournalCheckpointExternalErrorV1::Ambiguous) => {
            return Err(ReputationRuntimeError::JournalCheckpointSealAmbiguous);
        }
        Err(error) => {
            qualification?;
            return Err(map_journal_checkpoint_external_error(error));
        }
        Ok(()) => qualification?,
    }
    let readback = load_latest_journal_checkpoint_qualified(policy, runtime, checkpoint_max_bytes)
        .map_err(|_| ReputationRuntimeError::JournalCheckpointSealAmbiguous)?;
    if readback.as_ref() != Some(next) {
        return Err(ReputationRuntimeError::JournalCheckpointSealAmbiguous);
    }
    Ok(())
}

fn validate_journal_checkpoint_structure(
    checkpoint: &ReputationJournalProducerCheckpointV1,
    policy: &ReputationJournalProducerPolicyV1,
    policy_digest: [u8; 32],
) -> Result<(), ReputationRuntimeError> {
    policy.validate()?;
    if checkpoint.version != REPUTATION_JOURNAL_PRODUCER_CHECKPOINT_VERSION_V1
        || checkpoint.policy_digest != policy_digest
        || checkpoint.authority_policies.is_empty()
        || checkpoint.authority_policies.len() > REPUTATION_JOURNAL_PRODUCER_MAX_POLICY_REVISIONS_V1
        || checkpoint.authority_policy_records.len()
            > REPUTATION_JOURNAL_PRODUCER_MAX_POLICY_REVISIONS_V1
        || checkpoint.source_replay_eviction_count == u64::MAX
        || (checkpoint.source_replay_eviction_count == 0)
            != checkpoint.source_replay_evicted_committed.is_none()
        || checkpoint
            .source_replay_evicted_committed
            .is_some_and(|identity| identity.validate().is_err())
        || checkpoint.next_sequence == 0
        || checkpoint.last_assigned_sequence.checked_add(1) != Some(checkpoint.next_sequence)
        || checkpoint.pending.len()
            > usize::try_from(policy.max_pending)
                .map_err(|_| ReputationRuntimeError::InvalidCheckpoint)?
        || checkpoint
            .completed
            .len()
            .checked_add(checkpoint.observed.len())
            .ok_or(ReputationRuntimeError::InvalidCheckpoint)?
            > usize::try_from(policy.max_completed)
                .map_err(|_| ReputationRuntimeError::InvalidCheckpoint)?
        || checkpoint.dead_letters.len()
            > usize::try_from(policy.max_dead_letters)
                .map_err(|_| ReputationRuntimeError::InvalidCheckpoint)?
        || checkpoint.stream_token_gateway_heads.len()
            > REPUTATION_STREAM_TOKEN_GATEWAY_HEADS_MAX_V1
        || checkpoint.stream_token_gateway_admissions.len()
            > REPUTATION_STREAM_TOKEN_GATEWAY_ADMISSIONS_MAX_V1
    {
        return Err(ReputationRuntimeError::InvalidCheckpoint);
    }
    // Count ceilings remain independent logical resource bounds. Byte
    // compaction may prune only non-head stream-token admission cache rows.
    // Generic completed/observed identities remain exact-replay authorities
    // unless count compaction applies; irreducible byte pressure fails closed.
    let mut policy_positions_by_digest = BTreeMap::new();
    let mut policy_positions_by_revision = BTreeMap::new();
    let mut previous_policy: Option<(&ReputationJournalAuthorityPolicyV1, [u8; 32])> = None;
    for (position, authority_policy) in checkpoint.authority_policies.iter().enumerate() {
        authority_policy
            .validate()
            .map_err(|_| ReputationRuntimeError::InvalidCheckpoint)?;
        let digest = authority_policy
            .canonical_digest()
            .map_err(|_| ReputationRuntimeError::InvalidCheckpoint)?;
        if policy_positions_by_digest
            .insert(digest, position)
            .is_some()
            || policy_positions_by_revision
                .insert(authority_policy.revision, position)
                .is_some()
        {
            return Err(ReputationRuntimeError::InvalidCheckpoint);
        }
        match previous_policy {
            None if authority_policy.revision == 1
                && authority_policy.predecessor_policy_digest.is_none() => {}
            Some((previous, previous_digest))
                if previous.revision.checked_add(1) == Some(authority_policy.revision)
                    && authority_policy.predecessor_policy_digest == Some(previous_digest) => {}
            _ => return Err(ReputationRuntimeError::InvalidCheckpoint),
        }
        previous_policy = Some((authority_policy, digest));
    }
    let active_policy = checkpoint
        .authority_policies
        .last()
        .ok_or(ReputationRuntimeError::InvalidCheckpoint)?;
    if checkpoint.authority_policy_records.is_empty() {
        if checkpoint.active_authority_policy_record.is_some()
            || checkpoint.authority_policies.len() != 1
        {
            return Err(ReputationRuntimeError::InvalidCheckpoint);
        }
    } else {
        if checkpoint.authority_policy_records.len() != checkpoint.authority_policies.len()
            || checkpoint.active_authority_policy_record
                != checkpoint.authority_policy_records.last().cloned()
        {
            return Err(ReputationRuntimeError::InvalidCheckpoint);
        }
        let mut previous_activation = 0_u64;
        for (position, (record, authority_policy)) in checkpoint
            .authority_policy_records
            .iter()
            .zip(&checkpoint.authority_policies)
            .enumerate()
        {
            record
                .validate()
                .map_err(|_| ReputationRuntimeError::InvalidCheckpoint)?;
            if record.policy != *authority_policy
                || record.activated_at_unix_ms < previous_activation
                || policy_positions_by_revision.get(&record.policy.revision) != Some(&position)
                || policy_positions_by_digest.get(&record.policy_digest) != Some(&position)
            {
                return Err(ReputationRuntimeError::InvalidCheckpoint);
            }
            previous_activation = record.activated_at_unix_ms;
        }
        if checkpoint
            .active_authority_policy_record
            .as_ref()
            .is_none_or(|record| record.policy != *active_policy)
        {
            return Err(ReputationRuntimeError::InvalidCheckpoint);
        }
    }
    if checkpoint
        .observed_journal_after
        .is_some_and(|cursor| cursor.validate().is_err())
        || checkpoint
            .observed_finalized
            .is_some_and(|cursor| cursor.validate().is_err())
        || checkpoint.journal_scan_caught_up && checkpoint.observed_finalized.is_none()
        || matches!(
            (
                checkpoint.observed_journal_after,
                checkpoint.observed_finalized
            ),
            (Some(after), Some(finalized)) if after.block_height > finalized.height
        )
    {
        return Err(ReputationRuntimeError::InvalidCheckpoint);
    }
    let mut retained_by_event = BTreeMap::new();
    let mut retained_by_source = BTreeMap::new();
    for retained in retained_journal_identities(checkpoint) {
        if retained.event_id == ReputationJournalEventIdV1::ZERO
            || retained.source_id == ReputationJournalSourceIdV1::ZERO
            || retained.entry_digest == [0; 32]
            || retained.source_material_digest == [0; 32]
            || retained_by_event
                .insert(retained.event_id, retained)
                .is_some()
            || retained_by_source
                .insert(retained.source_id, retained)
                .is_some()
        {
            return Err(ReputationRuntimeError::InvalidCheckpoint);
        }
    }
    let mut pending_by_event = BTreeMap::new();
    for delivery in &checkpoint.pending {
        if pending_by_event
            .insert(delivery.entry.event_id, delivery)
            .is_some()
        {
            return Err(ReputationRuntimeError::InvalidCheckpoint);
        }
    }
    let mut sequences = BTreeSet::new();
    let mut committed_sequences = BTreeSet::new();
    let mut max_sequence = 0_u64;
    let mut previous_gateway_id = None;
    let mut gateway_heads_by_id = BTreeMap::new();
    for head in &checkpoint.stream_token_gateway_heads {
        if head.binding.gateway_id == [0; 32]
            || head.binding.gateway_sequence == 0
            || head.binding.request_context_digest == [0; 32]
            || head.binding.validation_id() == [0; 32]
            || head.admission_digest == [0; 32]
            || head.event_id == ReputationJournalEventIdV1::ZERO
            || previous_gateway_id.is_some_and(|previous| previous >= head.binding.gateway_id)
            || gateway_heads_by_id
                .insert(head.binding.gateway_id, head)
                .is_some()
        {
            return Err(ReputationRuntimeError::InvalidCheckpoint);
        }
        previous_gateway_id = Some(head.binding.gateway_id);
    }
    let mut admissions_by_sequence = BTreeMap::new();
    let mut admissions_by_binding = BTreeMap::new();
    let mut admissions_by_event = BTreeMap::new();
    let mut previous_admission_binding = None;
    for admission in &checkpoint.stream_token_gateway_admissions {
        let ReputationJournalPayloadV1::StreamTokenValidation(outcome) = &admission.entry.payload
        else {
            return Err(ReputationRuntimeError::InvalidCheckpoint);
        };
        let head = gateway_heads_by_id
            .get(&admission.binding.gateway_id)
            .copied()
            .ok_or(ReputationRuntimeError::InvalidCheckpoint)?;
        let entry_policy_position = policy_positions_by_digest
            .get(&admission.entry.authority_policy_digest)
            .copied()
            .ok_or(ReputationRuntimeError::InvalidCheckpoint)?;
        admission
            .entry
            .validate_against_policy(&checkpoint.authority_policies[entry_policy_position])
            .map_err(|_| ReputationRuntimeError::InvalidCheckpoint)?;
        if let Some(record) = checkpoint
            .authority_policy_records
            .get(entry_policy_position)
            && (admission.entry.source_time_unix_ms < record.activated_at_unix_ms
                || checkpoint
                    .authority_policy_records
                    .get(entry_policy_position.saturating_add(1))
                    .is_some_and(|successor| {
                        admission.entry.source_time_unix_ms >= successor.activated_at_unix_ms
                    }))
        {
            return Err(ReputationRuntimeError::InvalidCheckpoint);
        }
        let entry_digest = journal_entry_digest(&admission.entry)?;
        let source_material_digest = journal_source_material_digest(
            admission.entry.provider_id,
            admission.entry.source_time_unix_ms,
            admission.entry.predecessor_event_id,
            &admission.entry.payload,
        )?;
        if admission.binding.gateway_id == [0; 32]
            || admission.binding.gateway_sequence == 0
            || admission.binding.request_context_digest == [0; 32]
            || admission.admission_digest == [0; 32]
            || admission.event_id == ReputationJournalEventIdV1::ZERO
            || admission.entry.event_id != admission.event_id
            || admission.entry.source_kind() != ReputationJournalSourceKindV1::StreamToken
            || admission.binding != outcome.binding
            || !outcome.status.counts_for_provider()
            || stream_token_admission_digest(admission.entry.provider_id, outcome)?
                != admission.admission_digest
            || admission.binding.gateway_sequence > head.binding.gateway_sequence
            || previous_admission_binding.is_some_and(|previous| {
                previous
                    >= (
                        admission.binding.gateway_id,
                        admission.binding.gateway_sequence,
                    )
            })
            || admissions_by_sequence
                .insert(
                    (
                        admission.binding.gateway_id,
                        admission.binding.gateway_sequence,
                    ),
                    admission,
                )
                .is_some()
            || admissions_by_binding
                .insert(admission.binding, admission)
                .is_some()
            || admissions_by_event
                .insert(admission.event_id, admission)
                .is_some()
        {
            return Err(ReputationRuntimeError::InvalidCheckpoint);
        }
        let retained_event = retained_by_event.get(&admission.event_id).copied();
        let retained_source = retained_by_source.get(&admission.entry.source_id).copied();
        match (retained_event, retained_source) {
            (None, None) => {}
            (Some(by_event), Some(by_source))
                if by_event == by_source
                    && by_event.entry_digest == entry_digest
                    && by_event.source_material_digest == source_material_digest =>
            {
                if pending_by_event
                    .get(&admission.event_id)
                    .is_some_and(|delivery| delivery.entry != admission.entry)
                {
                    return Err(ReputationRuntimeError::InvalidCheckpoint);
                }
            }
            _ => return Err(ReputationRuntimeError::InvalidCheckpoint),
        }
        previous_admission_binding = Some((
            admission.binding.gateway_id,
            admission.binding.gateway_sequence,
        ));
    }
    for head in &checkpoint.stream_token_gateway_heads {
        let admission = admissions_by_binding
            .get(&head.binding)
            .copied()
            .ok_or(ReputationRuntimeError::InvalidCheckpoint)?;
        if admission.admission_digest != head.admission_digest
            || admission.event_id != head.event_id
            || admissions_by_event.get(&head.event_id).copied() != Some(admission)
        {
            return Err(ReputationRuntimeError::InvalidCheckpoint);
        }
    }
    let mut previous_pending = 0_u64;
    for entry in &checkpoint.pending {
        let entry_policy_position = policy_positions_by_digest
            .get(&entry.entry.authority_policy_digest)
            .copied()
            .ok_or(ReputationRuntimeError::InvalidCheckpoint)?;
        let entry_policy = &checkpoint.authority_policies[entry_policy_position];
        entry
            .entry
            .validate_against_policy(entry_policy)
            .map_err(|_| ReputationRuntimeError::InvalidCheckpoint)?;
        if let Some(record) = checkpoint
            .authority_policy_records
            .get(entry_policy_position)
        {
            if entry.entry.source_time_unix_ms < record.activated_at_unix_ms
                || checkpoint
                    .authority_policy_records
                    .get(entry_policy_position.saturating_add(1))
                    .is_some_and(|successor| {
                        entry.entry.source_time_unix_ms >= successor.activated_at_unix_ms
                    })
            {
                return Err(ReputationRuntimeError::InvalidCheckpoint);
            }
        }
        if let ReputationJournalPayloadV1::StreamTokenValidation(outcome) = &entry.entry.payload {
            let head = gateway_heads_by_id
                .get(&outcome.binding.gateway_id)
                .copied()
                .ok_or(ReputationRuntimeError::InvalidCheckpoint)?;
            let admission_digest = stream_token_admission_digest(entry.entry.provider_id, outcome)?;
            if outcome.binding.gateway_sequence > head.binding.gateway_sequence {
                return Err(ReputationRuntimeError::InvalidCheckpoint);
            }
            if outcome.binding.gateway_sequence == head.binding.gateway_sequence
                && (head.binding != outcome.binding
                    || head.admission_digest != admission_digest
                    || head.event_id != entry.entry.event_id)
            {
                return Err(ReputationRuntimeError::InvalidCheckpoint);
            }
            if let Some(admission) = admissions_by_binding.get(&outcome.binding).copied()
                && (admission.admission_digest != admission_digest
                    || admission.event_id != entry.entry.event_id
                    || admission.entry != entry.entry)
            {
                return Err(ReputationRuntimeError::InvalidCheckpoint);
            }
        }
        if !matches!(
            entry.entry.source_kind(),
            ReputationJournalSourceKindV1::Por | ReputationJournalSourceKindV1::StreamToken
        ) || entry.sequence == 0
            || entry.sequence <= previous_pending
            || entry.entry_digest == [0; 32]
            || journal_entry_digest(&entry.entry)? != entry.entry_digest
            || entry.source_material_digest == [0; 32]
            || journal_source_material_digest(
                entry.entry.provider_id,
                entry.entry.source_time_unix_ms,
                entry.entry.predecessor_event_id,
                &entry.entry.payload,
            )? != entry.source_material_digest
            || entry.attempts > policy.max_attempts
            || entry.failure_receipts.len()
                > usize::try_from(entry.attempts)
                    .map_err(|_| ReputationRuntimeError::InvalidCheckpoint)?
            || !valid_failure_receipts(&entry.failure_receipts)
            || !match entry.state {
                ReputationJournalDeliveryStateV1::Ready => entry.baseline_finalized.is_none(),
                ReputationJournalDeliveryStateV1::Ambiguous
                | ReputationJournalDeliveryStateV1::Submitted => entry
                    .baseline_finalized
                    .is_some_and(|cursor| cursor.validate().is_ok()),
            }
        {
            return Err(ReputationRuntimeError::InvalidCheckpoint);
        }
        previous_pending = entry.sequence;
        max_sequence = max_sequence.max(entry.sequence);
        if !sequences.insert(entry.sequence) {
            return Err(ReputationRuntimeError::InvalidCheckpoint);
        }
    }
    let mut previous_completed = 0_u64;
    for entry in &checkpoint.completed {
        if entry.sequence == 0
            || entry.sequence <= previous_completed
            || entry.event_id == ReputationJournalEventIdV1::ZERO
            || entry.source_id == ReputationJournalSourceIdV1::ZERO
            || entry.entry_digest == [0; 32]
            || entry.source_material_digest == [0; 32]
            || entry.committed.validate().is_err()
            || !committed_sequences.insert(entry.committed.sequence)
            || !sequences.insert(entry.sequence)
        {
            return Err(ReputationRuntimeError::InvalidCheckpoint);
        }
        previous_completed = entry.sequence;
        max_sequence = max_sequence.max(entry.sequence);
    }
    let mut previous_observed_sequence = 0_u64;
    for entry in &checkpoint.observed {
        if entry.event_id == ReputationJournalEventIdV1::ZERO
            || entry.source_id == ReputationJournalSourceIdV1::ZERO
            || entry.entry_digest == [0; 32]
            || entry.source_material_digest == [0; 32]
            || entry.committed.validate().is_err()
            || entry.committed.sequence <= previous_observed_sequence
            || !committed_sequences.insert(entry.committed.sequence)
        {
            return Err(ReputationRuntimeError::InvalidCheckpoint);
        }
        previous_observed_sequence = entry.committed.sequence;
    }
    validate_retained_committed_lineage(checkpoint)?;
    if let Some(floor) = checkpoint.source_replay_evicted_committed
        && retained_committed_identities(checkpoint)
            .any(|retained| !committed_identity_strictly_after(retained, floor))
    {
        return Err(ReputationRuntimeError::InvalidCheckpoint);
    }
    let mut previous_dead = 0_u64;
    for entry in &checkpoint.dead_letters {
        if entry.sequence == 0
            || entry.sequence <= previous_dead
            || entry.event_id == ReputationJournalEventIdV1::ZERO
            || entry.source_id == ReputationJournalSourceIdV1::ZERO
            || entry.entry_digest == [0; 32]
            || entry.source_material_digest == [0; 32]
            || entry.attempts != policy.max_attempts
            || entry.failure_receipts.len()
                > usize::try_from(entry.attempts)
                    .map_err(|_| ReputationRuntimeError::InvalidCheckpoint)?
            || !valid_failure_receipts(&entry.failure_receipts)
            || !sequences.insert(entry.sequence)
        {
            return Err(ReputationRuntimeError::InvalidCheckpoint);
        }
        previous_dead = entry.sequence;
        max_sequence = max_sequence.max(entry.sequence);
    }
    if max_sequence > checkpoint.last_assigned_sequence {
        return Err(ReputationRuntimeError::InvalidCheckpoint);
    }
    Ok(())
}

fn valid_failure_receipts(receipts: &[[u8; 32]]) -> bool {
    let mut unique = BTreeSet::new();
    receipts
        .iter()
        .all(|receipt| *receipt != [0; 32] && unique.insert(*receipt))
}

/// Strict bounded policy for native reputation-journal transaction delivery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReputationJournalDeliveryPolicyV1 {
    version: u8,
    chain_id: ChainId,
    finalized_query_handle: String,
    finalized_query_qualification: ReputationRuntimeProviderQualificationV1,
    transaction_submitter_handle: String,
    transaction_submitter_qualification: ReputationRuntimeProviderQualificationV1,
    page_items: u32,
    max_pages_per_tick: u32,
    max_submissions_per_tick: u32,
}

impl ReputationJournalDeliveryPolicyV1 {
    /// Construct the bounded first-release delivery policy.
    ///
    /// # Errors
    ///
    /// Rejects an inert chain or dependency handle.
    pub fn strict_v1(
        chain_id: ChainId,
        finalized_query_handle: impl Into<String>,
        finalized_query_qualification: ReputationRuntimeProviderQualificationV1,
        transaction_submitter_handle: impl Into<String>,
    ) -> Result<Self, ReputationRuntimeError> {
        let page_items = u32::try_from(REPUTATION_JOURNAL_QUERY_MAX_ITEMS_V1)
            .map_err(|_| ReputationRuntimeError::InvalidRuntimePolicy)?;
        let finalized_query_handle = validate_runtime_handle(finalized_query_handle.into())?;
        let transaction_submitter_handle =
            validate_runtime_handle(transaction_submitter_handle.into())?;
        let transaction_submitter_qualification = ReputationRuntimeProviderQualificationV1::new(
            REPUTATION_RUNTIME_PROVIDER_QUALIFICATION_REVISION_V1,
            reputation_journal_submitter_policy_digest_v1(
                &chain_id,
                &transaction_submitter_handle,
            )?,
        );
        let policy = Self {
            version: REPUTATION_JOURNAL_DELIVERY_POLICY_VERSION_V1,
            chain_id,
            finalized_query_handle,
            finalized_query_qualification,
            transaction_submitter_handle,
            transaction_submitter_qualification,
            page_items,
            max_pages_per_tick: REPUTATION_JOURNAL_DELIVERY_MAX_PAGES_PER_TICK_V1,
            max_submissions_per_tick: REPUTATION_JOURNAL_DELIVERY_MAX_SUBMISSIONS_PER_TICK_V1,
        };
        policy.validate()?;
        Ok(policy)
    }

    fn validate(&self) -> Result<(), ReputationRuntimeError> {
        if self.version != REPUTATION_JOURNAL_DELIVERY_POLICY_VERSION_V1
            || self.chain_id.as_str().is_empty()
            || self.chain_id.as_str().len() > super::REPUTATION_INGEST_MAX_CHAIN_ID_BYTES_V1
            || self.page_items == 0
            || usize::try_from(self.page_items)
                .map_or(true, |limit| limit > REPUTATION_JOURNAL_QUERY_MAX_ITEMS_V1)
            || self.max_pages_per_tick == 0
            || self.max_pages_per_tick > REPUTATION_JOURNAL_DELIVERY_MAX_PAGES_PER_TICK_V1
            || self.max_submissions_per_tick == 0
            || self.max_submissions_per_tick
                > REPUTATION_JOURNAL_DELIVERY_MAX_SUBMISSIONS_PER_TICK_V1
            || self.finalized_query_qualification.revision()
                != REPUTATION_RUNTIME_PROVIDER_QUALIFICATION_REVISION_V1
            || !self.finalized_query_qualification.is_valid()
            || self.transaction_submitter_qualification.revision()
                != REPUTATION_RUNTIME_PROVIDER_QUALIFICATION_REVISION_V1
            || !self.transaction_submitter_qualification.is_valid()
            || self.transaction_submitter_qualification.policy_digest()
                != reputation_journal_submitter_policy_digest_v1(
                    &self.chain_id,
                    &self.transaction_submitter_handle,
                )?
        {
            return Err(ReputationRuntimeError::InvalidRuntimePolicy);
        }
        validate_runtime_handle(self.finalized_query_handle.clone())?;
        validate_runtime_handle(self.transaction_submitter_handle.clone())?;
        Ok(())
    }

    /// Qualify or revalidate the exact finalized-query provider.
    ///
    /// # Errors
    ///
    /// Rejects a provider whose handle, revision, or public policy does not
    /// match the independently constructed delivery policy.
    pub fn revalidate_query_provider(
        &self,
        query: &dyn ReputationFinalizedQueryV1,
    ) -> Result<(), ReputationRuntimeError> {
        assert_runtime_provider_qualification(
            &self.finalized_query_handle,
            self.finalized_query_qualification,
            query,
        )
    }

    /// Qualify or revalidate the exact native transaction submitter.
    ///
    /// # Errors
    ///
    /// Rejects a provider whose handle, revision, or public policy does not
    /// match the independently constructed delivery policy.
    pub fn revalidate_submitter_provider(
        &self,
        submitter: &dyn ReputationJournalTransactionSubmitterV1,
    ) -> Result<(), ReputationRuntimeError> {
        assert_runtime_provider_qualification(
            &self.transaction_submitter_handle,
            self.transaction_submitter_qualification,
            submitter,
        )
    }
}

/// Derive the public V1 policy digest for a chain-bound journal submitter.
///
/// The handle remains an independently configured identity; including its
/// digest here prevents the same qualification from authorizing a substituted
/// submitter role.
///
/// # Errors
///
/// Rejects an invalid chain or malformed/test-marked runtime handle, or a
/// canonical digest failure.
pub fn reputation_journal_submitter_policy_digest_v1(
    chain_id: &ChainId,
    handle: &str,
) -> Result<[u8; 32], ReputationRuntimeError> {
    if chain_id.as_str().is_empty()
        || chain_id.as_str().len() > super::REPUTATION_INGEST_MAX_CHAIN_ID_BYTES_V1
    {
        return Err(ReputationRuntimeError::InvalidRuntimePolicy);
    }
    let handle = validate_runtime_handle(handle.to_owned())?;
    hash_canonical(
        b"sorafs-reputation-journal-submitter-policy-v1",
        &ReputationJournalSubmitterPolicyDigestMaterialV1 {
            chain_id: chain_id.clone(),
            handle_digest: domain_digest(
                b"sorafs-reputation-runtime-handle-v1",
                handle.as_bytes(),
            )?,
        },
    )
}

#[derive(Debug, Clone, PartialEq, Eq, NoritoSerialize)]
struct ReputationJournalSubmitterPolicyDigestMaterialV1 {
    chain_id: ChainId,
    handle_digest: [u8; 32],
}

/// Exact canonical append request sent to an injected transaction submitter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReputationJournalTransactionRequestV1 {
    /// Monotonic local producer sequence.
    pub sequence: u64,
    /// Exact active chain.
    pub chain_id: ChainId,
    /// Governed transaction authority captured by the typed append.
    pub authority: AccountId,
    /// Content-derived native journal event identity.
    pub event_id: ReputationJournalEventIdV1,
    /// Native source identity.
    pub source_id: ReputationJournalSourceIdV1,
    /// One-based bounded delivery attempt.
    pub attempt: u32,
    /// Domain-separated retry-safe operation key.
    pub idempotency_key: [u8; 32],
    /// Exact typed native append instruction.
    pub instruction: ReputationJournalAppendInstructionV1,
}

impl ReputationJournalTransactionRequestV1 {
    /// Validate the exact typed instruction and attempt-bound operation key.
    ///
    /// # Errors
    ///
    /// Rejects inert bounds, malformed native material, field substitution,
    /// or an idempotency key that was not derived from the exact request.
    pub fn validate(&self) -> Result<(), ReputationRuntimeError> {
        if self.sequence == 0
            || self.chain_id.as_str().is_empty()
            || self.chain_id.as_str().len() > super::REPUTATION_INGEST_MAX_CHAIN_ID_BYTES_V1
            || self.attempt == 0
            || self.attempt > REPUTATION_JOURNAL_PRODUCER_MAX_ATTEMPTS_V1
            || self.idempotency_key == [0; 32]
        {
            return Err(ReputationRuntimeError::InvalidJournalTransition);
        }
        let entry = match &self.instruction {
            ReputationJournalAppendInstructionV1::Por(instruction) => {
                if instruction.entry().source_kind() != ReputationJournalSourceKindV1::Por {
                    return Err(ReputationRuntimeError::InvalidJournalEntry);
                }
                instruction.entry()
            }
            ReputationJournalAppendInstructionV1::StreamToken(instruction) => {
                if instruction.entry().source_kind() != ReputationJournalSourceKindV1::StreamToken {
                    return Err(ReputationRuntimeError::InvalidJournalEntry);
                }
                instruction.entry()
            }
        };
        entry
            .validate()
            .map_err(|_| ReputationRuntimeError::InvalidJournalEntry)?;
        if entry.event_id != self.event_id
            || entry.source_id != self.source_id
            || entry.recorded_by != self.authority
        {
            return Err(ReputationRuntimeError::InvalidJournalEntry);
        }
        let instruction_digest = journal_entry_digest(entry)?;
        let expected = hash_canonical(
            b"sorafs-reputation-journal-transaction-operation-v1",
            &ReputationJournalTransactionIdempotencyMaterialV1 {
                sequence: self.sequence,
                chain_id: self.chain_id.clone(),
                authority: self.authority.clone(),
                event_id: self.event_id,
                source_id: self.source_id,
                attempt: self.attempt,
                instruction_digest,
            },
        )?;
        if self.idempotency_key != expected {
            return Err(ReputationRuntimeError::InvalidJournalTransition);
        }
        Ok(())
    }
}

/// Synchronous queue handoff result; none of these variants imply finality.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReputationJournalTransactionSubmitOutcomeV1 {
    /// The normal transaction queue accepted the exact signed transaction.
    Queued {
        /// Stable payload-free queue receipt.
        receipt: [u8; 32],
    },
    /// The submitter proves the transaction never entered the queue.
    NotQueued {
        /// Stable payload-free failed-attempt receipt.
        receipt: [u8; 32],
    },
    /// Queue ownership is uncertain; committed state must be queried.
    Ambiguous {
        /// Stable payload-free ambiguity receipt.
        receipt: [u8; 32],
    },
}

impl ReputationJournalTransactionSubmitOutcomeV1 {
    const fn receipt(self) -> [u8; 32] {
        match self {
            Self::Queued { receipt }
            | Self::NotQueued { receipt }
            | Self::Ambiguous { receipt } => receipt,
        }
    }
}

/// Identity-pinned runtime-only signer and normal-queue transaction submitter.
///
/// Implementations own or route to runtime-only signing identities. They must
/// reject any request whose `authority` is not the exact account derived from
/// the selected signing key. A queued receipt is only a handoff
/// acknowledgement; this interface has no method that can report finality.
pub trait ReputationJournalTransactionSubmitterV1: ReputationRuntimeProviderV1 {
    /// Return whether one exact governed authority has a runtime-only signer.
    fn supports_authority(&self, authority: &AccountId) -> bool;

    /// Sign and hand one exact typed append to the normal transaction queue.
    fn submit(
        &self,
        request: &ReputationJournalTransactionRequestV1,
    ) -> ReputationJournalTransactionSubmitOutcomeV1;
}

/// Payload-free result of one bounded journal-delivery tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReputationJournalDeliveryTickOutcomeV1 {
    /// Typed committed journal pages durably scanned.
    pub pages: u32,
    /// Exact local pending rows acknowledged from committed events.
    pub committed: u32,
    /// Rows proven absent at later finality and returned to Ready.
    pub retries_ready: u32,
    /// New queue handoffs accepted, still awaiting finality.
    pub queued: u32,
    /// New attempts whose queue ownership remains ambiguous.
    pub ambiguous: u32,
    /// Rows that reached the governed terminal retry ceiling in this tick.
    pub dead_lettered: u32,
    /// Whether the scanner consumed the terminal page of the selected view.
    pub caught_up: bool,
}

/// Payload-free supervised status of journal transaction delivery.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReputationJournalDeliveryRuntimeStatusV1 {
    /// Whether at least one complete worker tick succeeded.
    pub live: bool,
    /// Whether dependencies, scan, outbox, and dead-letter state are ready.
    pub ready: bool,
    /// Consecutive failed ticks since the latest success.
    pub consecutive_failures: u64,
    /// Latest exact finalized identity scanned to its terminal page.
    pub latest_finalized: Option<ReputationFinalizedIdentityV1>,
    /// Active recorder-policy digest bound from that view.
    pub active_authority_policy_digest: [u8; 32],
    /// Active recorder-policy revision.
    pub active_authority_policy_revision: u64,
    /// Payload-free durable producer counts.
    pub producer: ReputationJournalProducerStatusV1,
    /// Latest external failure receipt, if the latest tick failed externally.
    pub latest_failure_receipt: Option<[u8; 32]>,
}

/// Monotonic payload-free worker counters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ReputationJournalDeliveryMetricsV1 {
    /// Successful bounded ticks.
    pub successful_ticks: u64,
    /// Failed bounded ticks.
    pub failed_ticks: u64,
    /// Committed pages scanned.
    pub pages: u64,
    /// Exact pending rows acknowledged as committed.
    pub committed: u64,
    /// Queue handoffs accepted but not treated as final.
    pub queued: u64,
    /// Ambiguous queue handoffs.
    pub ambiguous: u64,
    /// Attempts returned to Ready.
    pub retries_ready: u64,
    /// Rows moved to terminal dead letter.
    pub dead_lettered: u64,
    /// Direct recorder-policy rotations accepted.
    pub policy_rotations: u64,
}

#[derive(Debug, Default)]
struct ReputationJournalDeliverySupervisorState {
    live: bool,
    consecutive_failures: u64,
    latest_failure_receipt: Option<[u8; 32]>,
    metrics: ReputationJournalDeliveryMetricsV1,
}

/// Supervised bounded worker for durable native reputation-journal appends.
#[derive(Debug)]
pub struct ReputationJournalDeliveryWorkerV1 {
    outbox: Arc<ReputationJournalProducerOutboxV1>,
    query: Arc<dyn ReputationFinalizedQueryV1>,
    submitter: Arc<dyn ReputationJournalTransactionSubmitterV1>,
    policy: ReputationJournalDeliveryPolicyV1,
    state: Mutex<ReputationJournalDeliverySupervisorState>,
    reconcile_lock: Mutex<()>,
}

impl ReputationJournalDeliveryWorkerV1 {
    /// Bind one outbox, exact finalized query, and runtime-only submitter.
    ///
    /// # Errors
    ///
    /// Rejects chain or dependency identity substitution.
    pub fn new(
        outbox: Arc<ReputationJournalProducerOutboxV1>,
        policy: ReputationJournalDeliveryPolicyV1,
        query: Arc<dyn ReputationFinalizedQueryV1>,
        submitter: Arc<dyn ReputationJournalTransactionSubmitterV1>,
    ) -> Result<Self, ReputationRuntimeError> {
        policy.validate()?;
        if outbox.policy.chain_id != policy.chain_id {
            return Err(ReputationRuntimeError::RuntimeBindingMismatch);
        }
        qualify_runtime_provider(
            &policy.finalized_query_handle,
            policy.finalized_query_qualification,
            query.as_ref(),
        )?;
        qualify_runtime_provider(
            &policy.transaction_submitter_handle,
            policy.transaction_submitter_qualification,
            submitter.as_ref(),
        )?;
        Ok(Self {
            outbox,
            query,
            submitter,
            policy,
            state: Mutex::new(ReputationJournalDeliverySupervisorState::default()),
            reconcile_lock: Mutex::new(()),
        })
    }

    /// Return a concrete production callback for native PoR terminal owners.
    #[must_use]
    pub fn por_producer(&self) -> PorReputationJournalProducerV1 {
        PorReputationJournalProducerV1::from_qualified_delivery_worker(
            Arc::clone(&self.outbox),
            Arc::clone(&self.query),
            self.policy.clone(),
        )
    }

    /// Return the callback for authenticated, externally sequenced token outcomes.
    #[must_use]
    pub fn stream_token_producer(&self) -> StreamTokenReputationJournalProducerV1 {
        StreamTokenReputationJournalProducerV1::from_qualified_delivery_worker(
            Arc::clone(&self.outbox),
            Arc::clone(&self.query),
            self.policy.clone(),
        )
    }

    /// Execute one bounded scan, retry, and queue-submission tick.
    ///
    /// # Errors
    ///
    /// Fails closed for dependency substitution, malformed exact views,
    /// rollback/fork, policy-lineage gaps, unknown signer authority, durable
    /// state failure, or resource exhaustion.
    pub fn reconcile_once(
        &self,
    ) -> Result<ReputationJournalDeliveryTickOutcomeV1, ReputationRuntimeError> {
        let _guard = self
            .reconcile_lock
            .lock()
            .map_err(|_| ReputationRuntimeError::RuntimePoisoned)?;
        let result = self.reconcile_once_inner();
        let mut state = self
            .state
            .lock()
            .map_err(|_| ReputationRuntimeError::RuntimePoisoned)?;
        match &result {
            Ok(outcome) => {
                state.live = true;
                state.consecutive_failures = 0;
                state.latest_failure_receipt = None;
                state.metrics.successful_ticks = state.metrics.successful_ticks.saturating_add(1);
                state.metrics.pages = state.metrics.pages.saturating_add(u64::from(outcome.pages));
                state.metrics.committed = state
                    .metrics
                    .committed
                    .saturating_add(u64::from(outcome.committed));
                state.metrics.queued = state
                    .metrics
                    .queued
                    .saturating_add(u64::from(outcome.queued));
                state.metrics.ambiguous = state
                    .metrics
                    .ambiguous
                    .saturating_add(u64::from(outcome.ambiguous));
                state.metrics.retries_ready = state
                    .metrics
                    .retries_ready
                    .saturating_add(u64::from(outcome.retries_ready));
                state.metrics.dead_lettered = state
                    .metrics
                    .dead_lettered
                    .saturating_add(u64::from(outcome.dead_lettered));
            }
            Err(error) => {
                state.consecutive_failures = state.consecutive_failures.saturating_add(1);
                state.latest_failure_receipt = error.external_receipt();
                state.metrics.failed_ticks = state.metrics.failed_ticks.saturating_add(1);
            }
        }
        result
    }

    /// Return payload-free worker health and durable queue state.
    ///
    /// # Errors
    ///
    /// Returns a checkpoint or runtime-lock error.
    pub fn status(
        &self,
    ) -> Result<ReputationJournalDeliveryRuntimeStatusV1, ReputationRuntimeError> {
        let producer = self.outbox.status()?;
        let scan = self.outbox.scan_status()?;
        let state = self
            .state
            .lock()
            .map_err(|_| ReputationRuntimeError::RuntimePoisoned)?;
        let pending = producer
            .ready
            .saturating_add(producer.ambiguous)
            .saturating_add(producer.submitted);
        let ready = state.live
            && state.consecutive_failures == 0
            && scan.caught_up
            && pending == 0
            && producer.dead_letters == 0;
        Ok(ReputationJournalDeliveryRuntimeStatusV1 {
            live: state.live,
            ready,
            consecutive_failures: state.consecutive_failures,
            latest_finalized: scan.finalized.map(|cursor| ReputationFinalizedIdentityV1 {
                height: cursor.height,
                block_hash: cursor.block_hash,
            }),
            active_authority_policy_digest: scan.active_authority_policy_digest,
            active_authority_policy_revision: scan.active_authority_policy_revision,
            producer,
            latest_failure_receipt: state.latest_failure_receipt,
        })
    }

    /// Return monotonic payload-free worker counters.
    ///
    /// # Errors
    ///
    /// Returns a runtime-lock error.
    pub fn metrics(&self) -> Result<ReputationJournalDeliveryMetricsV1, ReputationRuntimeError> {
        self.state
            .lock()
            .map(|state| state.metrics)
            .map_err(|_| ReputationRuntimeError::RuntimePoisoned)
    }

    fn reconcile_once_inner(
        &self,
    ) -> Result<ReputationJournalDeliveryTickOutcomeV1, ReputationRuntimeError> {
        self.ensure_bindings()?;

        let mut pages = 0_u32;
        let mut committed = 0_u32;
        let terminal_view = loop {
            if pages >= self.policy.max_pages_per_tick {
                return Err(ReputationRuntimeError::QueryResourceExhausted);
            }
            let scan = self.outbox.scan_status()?;
            let requested_after = scan.after;
            self.ensure_query_binding()?;
            let view_result = self.query.reputation_journal_delivery_view(
                &self.policy.chain_id,
                u64::MAX,
                FindSorafsReputationJournalAuthorityPolicy,
                requested_after,
                self.policy.page_items,
            );
            self.ensure_query_binding()?;
            let view = view_result?;
            view.validate_for_request(
                &self.policy.chain_id,
                requested_after,
                self.policy.page_items,
                u64::MAX,
            )?;
            let rotations = self.outbox.synchronize_authority_policy_history(
                &view.authority_policy_history,
                view.journal_page.finalized_cursor,
            )?;
            if rotations != 0 {
                let mut state = self
                    .state
                    .lock()
                    .map_err(|_| ReputationRuntimeError::RuntimePoisoned)?;
                state.metrics.policy_rotations = state
                    .metrics
                    .policy_rotations
                    .saturating_add(u64::from(rotations));
            }
            let has_more = view.journal_page.has_more;
            committed = committed
                .checked_add(
                    self.outbox
                        .reconcile_finalized_journal_page(view.journal_page.clone())?,
                )
                .ok_or(ReputationRuntimeError::JournalResourceExhausted)?;
            pages = pages
                .checked_add(1)
                .ok_or(ReputationRuntimeError::QueryResourceExhausted)?;
            if !has_more {
                break view;
            }
        };

        let current_identity = terminal_view.anchor.identity;
        let mut retries_ready = 0_u32;
        let mut dead_lettered = 0_u32;
        for pending in self
            .outbox
            .pending_matching(self.policy.max_submissions_per_tick, |state| {
                state != ReputationJournalDeliveryStateV1::Ready
            })?
        {
            if !matches!(
                pending.state,
                ReputationJournalDeliveryStateV1::Ambiguous
                    | ReputationJournalDeliveryStateV1::Submitted
            ) {
                continue;
            }
            let baseline = pending
                .baseline_finalized
                .ok_or(ReputationRuntimeError::InvalidCheckpoint)?;
            if current_identity.height <= baseline.height {
                continue;
            }
            let receipt = journal_absence_receipt(
                pending.event_id,
                pending.attempts,
                baseline,
                current_identity,
            )?;
            match self
                .outbox
                .mark_finalized_absent(pending.event_id, current_identity, receipt)?
            {
                ReputationJournalDeliveryOutcomeV1::RetryReady { .. } => {
                    retries_ready = retries_ready
                        .checked_add(1)
                        .ok_or(ReputationRuntimeError::JournalResourceExhausted)?;
                }
                ReputationJournalDeliveryOutcomeV1::DeadLettered { .. } => {
                    dead_lettered = dead_lettered
                        .checked_add(1)
                        .ok_or(ReputationRuntimeError::JournalResourceExhausted)?;
                }
                ReputationJournalDeliveryOutcomeV1::ExactReplay => {}
                ReputationJournalDeliveryOutcomeV1::Committed => {
                    return Err(ReputationRuntimeError::InvalidJournalTransition);
                }
            }
        }

        let mut queued = 0_u32;
        let mut ambiguous = 0_u32;
        let mut submissions = 0_u32;
        for pending in self
            .outbox
            .pending_matching(self.policy.max_submissions_per_tick, |state| {
                state == ReputationJournalDeliveryStateV1::Ready
            })?
        {
            if submissions >= self.policy.max_submissions_per_tick {
                break;
            }
            let submission = match self.outbox.begin_submission_against_active_policy(
                pending.event_id,
                terminal_view.authority_policy.policy_digest,
                current_identity,
                terminal_view.anchor.finalized_at_unix_ms,
            ) {
                Ok(submission) => submission,
                Err(ReputationRuntimeError::JournalSourceNotFinalized) => continue,
                Err(error) => return Err(error),
            };
            self.ensure_submitter_binding()?;
            let supports_authority = self.submitter.supports_authority(&submission.authority);
            self.ensure_submitter_binding()?;
            if !supports_authority {
                return Err(ReputationRuntimeError::JournalSubmitterAuthorityMismatch);
            }
            let request = journal_transaction_request(submission)?;
            self.ensure_submitter_binding()?;
            let outcome = self.submitter.submit(&request);
            self.ensure_submitter_binding()?;
            if outcome.receipt() == [0; 32] {
                return Err(ReputationRuntimeError::InvalidExternalReceipt);
            }
            match outcome {
                ReputationJournalTransactionSubmitOutcomeV1::Queued { .. } => {
                    self.outbox.mark_submitted(request.event_id)?;
                    queued = queued
                        .checked_add(1)
                        .ok_or(ReputationRuntimeError::JournalResourceExhausted)?;
                }
                ReputationJournalTransactionSubmitOutcomeV1::NotQueued { receipt } => {
                    if matches!(
                        self.outbox
                            .record_not_submitted(request.event_id, receipt)?,
                        ReputationJournalDeliveryOutcomeV1::DeadLettered { .. }
                    ) {
                        dead_lettered = dead_lettered
                            .checked_add(1)
                            .ok_or(ReputationRuntimeError::JournalResourceExhausted)?;
                    }
                }
                ReputationJournalTransactionSubmitOutcomeV1::Ambiguous { .. } => {
                    ambiguous = ambiguous
                        .checked_add(1)
                        .ok_or(ReputationRuntimeError::JournalResourceExhausted)?;
                }
            }
            submissions = submissions
                .checked_add(1)
                .ok_or(ReputationRuntimeError::JournalResourceExhausted)?;
        }
        Ok(ReputationJournalDeliveryTickOutcomeV1 {
            pages,
            committed,
            retries_ready,
            queued,
            ambiguous,
            dead_lettered,
            caught_up: true,
        })
    }

    fn ensure_bindings(&self) -> Result<(), ReputationRuntimeError> {
        self.outbox.ensure_sealing_binding()?;
        self.ensure_query_binding()?;
        self.ensure_submitter_binding()
    }

    fn ensure_query_binding(&self) -> Result<(), ReputationRuntimeError> {
        self.policy.revalidate_query_provider(self.query.as_ref())
    }

    fn ensure_submitter_binding(&self) -> Result<(), ReputationRuntimeError> {
        self.policy
            .revalidate_submitter_provider(self.submitter.as_ref())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, NoritoSerialize)]
struct ReputationJournalTransactionIdempotencyMaterialV1 {
    sequence: u64,
    chain_id: ChainId,
    authority: AccountId,
    event_id: ReputationJournalEventIdV1,
    source_id: ReputationJournalSourceIdV1,
    attempt: u32,
    instruction_digest: [u8; 32],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, NoritoSerialize)]
struct ReputationJournalAbsenceReceiptMaterialV1 {
    event_id: ReputationJournalEventIdV1,
    attempt: u32,
    baseline: ReputationFinalizedIdentityV1,
    observed: ReputationFinalizedIdentityV1,
}

fn journal_transaction_request(
    submission: ReputationJournalSubmissionV1,
) -> Result<ReputationJournalTransactionRequestV1, ReputationRuntimeError> {
    let instruction_digest = match &submission.instruction {
        ReputationJournalAppendInstructionV1::Por(instruction) => {
            journal_entry_digest(instruction.entry())?
        }
        ReputationJournalAppendInstructionV1::StreamToken(instruction) => {
            journal_entry_digest(instruction.entry())?
        }
    };
    let material = ReputationJournalTransactionIdempotencyMaterialV1 {
        sequence: submission.sequence,
        chain_id: submission.chain_id.clone(),
        authority: submission.authority.clone(),
        event_id: submission.event_id,
        source_id: submission.source_id,
        attempt: submission.attempts,
        instruction_digest,
    };
    let idempotency_key = hash_canonical(
        b"sorafs-reputation-journal-transaction-operation-v1",
        &material,
    )?;
    let request = ReputationJournalTransactionRequestV1 {
        sequence: submission.sequence,
        chain_id: submission.chain_id,
        authority: submission.authority,
        event_id: submission.event_id,
        source_id: submission.source_id,
        attempt: submission.attempts,
        idempotency_key,
        instruction: submission.instruction,
    };
    request.validate()?;
    Ok(request)
}

fn journal_absence_receipt(
    event_id: ReputationJournalEventIdV1,
    attempt: u32,
    baseline: ReputationFinalizedIdentityV1,
    observed: ReputationFinalizedIdentityV1,
) -> Result<[u8; 32], ReputationRuntimeError> {
    hash_canonical(
        b"sorafs-reputation-journal-finalized-absence-v1",
        &ReputationJournalAbsenceReceiptMaterialV1 {
            event_id,
            attempt,
            baseline,
            observed,
        },
    )
}

/// Exact idempotent request sent to the external threshold-signing service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReputationThresholdSigningRequestV1 {
    /// Stable release-window delivery sequence.
    pub sequence: u64,
    /// Exact projector material digest.
    pub material_digest: [u8; 32],
    /// Domain-separated idempotency key for the external service.
    pub idempotency_key: [u8; 32],
    /// Canonical immutable unsigned projector material.
    pub material: ReputationUnsignedSigningMaterialV1,
}

/// Identity-pinned external threshold-signing client.
///
/// The client must reconcile by `idempotency_key`: returning `None` means the
/// operation remains pending, and a later call must never sign different
/// material under the same key.
pub trait ReputationThresholdSignerClientV1: ReputationRuntimeProviderV1 {
    /// Submit or reconcile one exact unsigned-material operation.
    fn reconcile_signature(
        &self,
        request: &ReputationThresholdSigningRequestV1,
    ) -> Result<Option<SignedReputationSnapshotV1>, ReputationExternalFailureV1>;
}

/// Exact idempotent Governance DAG publication request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReputationGovernanceDagPublicationRequestV1 {
    /// Stable release-window delivery sequence.
    pub sequence: u64,
    /// Exact projector material digest.
    pub material_digest: [u8; 32],
    /// Digest of the canonical signed result.
    pub signed_result_digest: [u8; 32],
    /// Domain-separated publication idempotency key.
    pub idempotency_key: [u8; 32],
    /// Verified threshold-signed snapshot.
    pub signed_result: SignedReputationSnapshotV1,
    /// Exact canonical bytes of `signed_result`.
    pub canonical_signed_result: Vec<u8>,
}

/// Authenticated bounded proof that one publication is included below a signed
/// Governance DAG head.
///
/// `inclusion_path` is in ascending block order, contains the exact requested
/// snapshot exactly once, and ends at `head.head_block_cid`. After the first
/// acknowledgement, its first block must be the immediate successor of the
/// previously authenticated head.
#[derive(Debug, Clone, PartialEq, Eq, NoritoSerialize, NoritoDeserialize)]
pub struct ReputationGovernanceDagReadbackV1 {
    /// Schema version.
    pub version: u8,
    /// Pinned-publisher signed head manifest.
    pub head: GovernanceDagHeadV1,
    /// Bounded contiguous block suffix containing the requested snapshot.
    pub inclusion_path: Vec<GovernanceDagBlockV1>,
}

/// Identity-pinned Governance DAG publication and readback client.
///
/// A submitter-side success without a verified signed head and bounded
/// inclusion path remains pending.
pub trait ReputationGovernanceDagClientV1: ReputationRuntimeProviderV1 {
    /// Publish or reconcile the exact snapshot, returning an authenticated
    /// signed-head inclusion receipt only after readback.
    fn reconcile_publication(
        &self,
        request: &ReputationGovernanceDagPublicationRequestV1,
    ) -> Result<Option<ReputationGovernanceDagReadbackV1>, ReputationExternalFailureV1>;
}

/// Derive the payload-free public policy digest for one Governance DAG client.
///
/// The digest binds the configured publisher peer identity and exact Ed25519
/// public key under the reputation Governance DAG role. Runtime credentials,
/// private keys, endpoints, and publication payloads are deliberately absent.
///
/// # Errors
///
/// Rejects an empty or oversized peer identity and an inert or malformed
/// Ed25519 public key.
pub fn reputation_governance_dag_policy_digest_v1(
    publisher_peer_id: &[u8],
    publisher_public_key: [u8; 32],
) -> Result<[u8; 32], ReputationRuntimeError> {
    if publisher_peer_id.is_empty()
        || publisher_peer_id.len() > REPUTATION_RUNTIME_MAX_GOVERNANCE_PEER_ID_BYTES_V1
        || publisher_public_key == [0; 32]
        || !valid_ed25519_verifying_key(publisher_public_key)
    {
        return Err(ReputationRuntimeError::InvalidRuntimePolicy);
    }
    let peer_id_len = u64::try_from(publisher_peer_id.len())
        .map_err(|_| ReputationRuntimeError::InvalidRuntimePolicy)?;
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"sorafs-reputation-governance-dag-provider-ed25519-v1");
    hasher.update(&peer_id_len.to_le_bytes());
    hasher.update(publisher_peer_id);
    hasher.update(&publisher_public_key);
    Ok(*hasher.finalize().as_bytes())
}

/// Payload-free proof that the exact threshold result is in the Governance DAG.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, NoritoSerialize, NoritoDeserialize,
)]
pub struct ReputationGovernanceDagAcknowledgementV1 {
    /// Schema version.
    pub version: u8,
    /// Stable projector delivery sequence.
    pub sequence: u64,
    /// Exact unsigned-material digest.
    pub material_digest: [u8; 32],
    /// Digest of the exact signed result.
    pub signed_result_digest: [u8; 32],
    /// Governance DAG block sequence.
    pub dag_block_sequence: u64,
    /// Exact 32-byte signed block CID.
    pub dag_block_cid: [u8; 32],
    /// Exact 32-byte signed node CID.
    pub dag_node_cid: [u8; 32],
    /// Governance block publication time in Unix seconds.
    pub published_at_unix: u64,
    /// Digest of the pinned Governance DAG Ed25519 public key.
    pub publisher_key_digest: [u8; 32],
}

impl ReputationGovernanceDagAcknowledgementV1 {
    fn validate(&self) -> Result<(), ReputationRuntimeError> {
        if self.version != REPUTATION_GOVERNANCE_DAG_ACKNOWLEDGEMENT_VERSION_V1
            || self.sequence == 0
            || self.material_digest == [0; 32]
            || self.signed_result_digest == [0; 32]
            || self.dag_block_cid == [0; 32]
            || self.dag_node_cid == [0; 32]
            || self.published_at_unix == 0
            || self.publisher_key_digest == [0; 32]
        {
            return Err(ReputationRuntimeError::InvalidGovernanceAcknowledgement);
        }
        Ok(())
    }
}

/// Compact durable form of the exact target block in a Governance DAG path.
#[derive(Debug, Clone, PartialEq, Eq, NoritoSerialize, NoritoDeserialize)]
struct StoredReputationGovernanceDagTargetBlockV1 {
    block_cid: Vec<u8>,
    prev_block_cid: Option<Vec<u8>>,
    sequence: u64,
    timestamp: u64,
    publisher_peer_id: Vec<u8>,
    node_cid: Vec<u8>,
    prev_node_cid: Option<Vec<u8>>,
    node_timestamp: u64,
    node_publisher_signature: GovernanceLogSignatureV1,
    block_signature: GovernanceLogSignatureV1,
}

impl StoredReputationGovernanceDagTargetBlockV1 {
    fn from_block(block: &GovernanceDagBlockV1) -> Self {
        Self {
            block_cid: block.block_cid.clone(),
            prev_block_cid: block.prev_block_cid.clone(),
            sequence: block.sequence,
            timestamp: block.timestamp,
            publisher_peer_id: block.publisher_peer_id.clone(),
            node_cid: block.node.node_cid.clone(),
            prev_node_cid: block.node.prev_cid.clone(),
            node_timestamp: block.node.timestamp,
            node_publisher_signature: block.node.publisher_signature.clone(),
            block_signature: block.block_signature.clone(),
        }
    }

    fn reconstruct_block(
        &self,
        signed_result: &SignedReputationSnapshotV1,
    ) -> GovernanceDagBlockV1 {
        GovernanceDagBlockV1 {
            version: GOVERNANCE_DAG_BLOCK_VERSION_V1,
            block_cid: self.block_cid.clone(),
            prev_block_cid: self.prev_block_cid.clone(),
            sequence: self.sequence,
            timestamp: self.timestamp,
            publisher_peer_id: self.publisher_peer_id.clone(),
            node: GovernanceLogNodeV1 {
                version: GOVERNANCE_LOG_VERSION_V1,
                node_cid: self.node_cid.clone(),
                prev_cid: self.prev_node_cid.clone(),
                timestamp: self.node_timestamp,
                publisher_peer_id: self.publisher_peer_id.clone(),
                payload: GovernanceLogPayloadV1::SignedReputationSnapshot(signed_result.clone()),
                publisher_signature: self.node_publisher_signature.clone(),
            },
            block_signature: self.block_signature.clone(),
        }
    }
}

/// Durable signed-head readback with the exact target payload stored once.
///
/// Non-target path blocks and the signed head are retained verbatim. The
/// target block is reconstructed from the checkpoint's separately retained
/// signed reputation snapshot before every validation, including restart.
#[derive(Debug, Clone, PartialEq, Eq, NoritoSerialize, NoritoDeserialize)]
struct StoredReputationGovernanceDagReadbackV1 {
    version: u8,
    head: GovernanceDagHeadV1,
    path_before_target: Vec<GovernanceDagBlockV1>,
    target: StoredReputationGovernanceDagTargetBlockV1,
    path_after_target: Vec<GovernanceDagBlockV1>,
}

impl StoredReputationGovernanceDagReadbackV1 {
    fn from_readback(
        readback: &ReputationGovernanceDagReadbackV1,
        target_index: usize,
    ) -> Result<Self, ReputationRuntimeError> {
        let target = readback
            .inclusion_path
            .get(target_index)
            .ok_or(ReputationRuntimeError::InvalidGovernanceAcknowledgement)?;
        Ok(Self {
            version: readback.version,
            head: readback.head.clone(),
            path_before_target: readback.inclusion_path[..target_index].to_vec(),
            target: StoredReputationGovernanceDagTargetBlockV1::from_block(target),
            path_after_target: readback.inclusion_path[target_index + 1..].to_vec(),
        })
    }

    fn reconstruct_readback(
        &self,
        signed_result: &SignedReputationSnapshotV1,
    ) -> Result<ReputationGovernanceDagReadbackV1, ReputationRuntimeError> {
        let path_len = self
            .path_before_target
            .len()
            .checked_add(1)
            .and_then(|len| len.checked_add(self.path_after_target.len()))
            .ok_or(ReputationRuntimeError::InvalidCheckpoint)?;
        if path_len > REPUTATION_GOVERNANCE_DAG_MAX_INCLUSION_BLOCKS_V1 {
            return Err(ReputationRuntimeError::GovernanceReadbackPathTooLong {
                found: path_len,
                maximum: REPUTATION_GOVERNANCE_DAG_MAX_INCLUSION_BLOCKS_V1,
            });
        }
        let mut inclusion_path = Vec::with_capacity(path_len);
        inclusion_path.extend(self.path_before_target.iter().cloned());
        inclusion_path.push(self.target.reconstruct_block(signed_result));
        inclusion_path.extend(self.path_after_target.iter().cloned());
        Ok(ReputationGovernanceDagReadbackV1 {
            version: self.version,
            head: self.head.clone(),
            inclusion_path,
        })
    }
}

/// Strict external publication contract.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReputationPublicationPolicyV1 {
    trust_policy_digest: [u8; 32],
    threshold_signer_handle: String,
    threshold_signer_qualification: ReputationRuntimeProviderQualificationV1,
    governance_dag_handle: String,
    governance_dag_qualification: ReputationRuntimeProviderQualificationV1,
    governance_publisher_peer_id: Vec<u8>,
    governance_publisher_public_key: [u8; 32],
    governance_publisher_key_digest: [u8; 32],
    checkpoint_max_bytes: u64,
}

impl ReputationPublicationPolicyV1 {
    /// Construct a policy that pins public signer policy, external dependency
    /// identities, and the Governance DAG publisher.
    ///
    /// # Errors
    ///
    /// Rejects invalid trust material, handles, peer identity, key, or storage
    /// bound.
    pub fn try_new(
        trust_policy: &ReputationSnapshotTrustPolicyV1,
        threshold_signer_handle: impl Into<String>,
        governance_dag_handle: impl Into<String>,
        governance_publisher_peer_id: Vec<u8>,
        governance_publisher_public_key: [u8; 32],
        checkpoint_max_bytes: u64,
    ) -> Result<Self, ReputationRuntimeError> {
        trust_policy
            .validate()
            .map_err(|_| ReputationRuntimeError::InvalidRuntimePolicy)?;
        let trust_policy_digest = trust_policy
            .canonical_digest()
            .map_err(|_| ReputationRuntimeError::InvalidRuntimePolicy)?;
        let threshold_signer_handle = validate_runtime_handle(threshold_signer_handle.into())?;
        let governance_dag_handle = validate_runtime_handle(governance_dag_handle.into())?;
        if governance_publisher_peer_id.is_empty()
            || governance_publisher_peer_id.len()
                > REPUTATION_RUNTIME_MAX_GOVERNANCE_PEER_ID_BYTES_V1
            || governance_publisher_public_key == [0; 32]
            || !valid_ed25519_verifying_key(governance_publisher_public_key)
            || !(REPUTATION_RUNTIME_MIN_CHECKPOINT_BYTES_V1
                ..=REPUTATION_PUBLICATION_MAX_CHECKPOINT_BYTES_V1)
                .contains(&checkpoint_max_bytes)
        {
            return Err(ReputationRuntimeError::InvalidRuntimePolicy);
        }
        let governance_publisher_key_digest = domain_digest(
            b"sorafs-reputation-governance-publisher-key-v1",
            &governance_publisher_public_key,
        )?;
        let governance_dag_policy_digest = reputation_governance_dag_policy_digest_v1(
            &governance_publisher_peer_id,
            governance_publisher_public_key,
        )?;
        Ok(Self {
            trust_policy_digest,
            threshold_signer_handle,
            threshold_signer_qualification: ReputationRuntimeProviderQualificationV1::new(
                REPUTATION_RUNTIME_PROVIDER_QUALIFICATION_REVISION_V1,
                trust_policy_digest,
            ),
            governance_dag_handle,
            governance_dag_qualification: ReputationRuntimeProviderQualificationV1::new(
                REPUTATION_RUNTIME_PROVIDER_QUALIFICATION_REVISION_V1,
                governance_dag_policy_digest,
            ),
            governance_publisher_peer_id,
            governance_publisher_public_key,
            governance_publisher_key_digest,
            checkpoint_max_bytes,
        })
    }

    /// Return the independently governed threshold-signer qualification.
    #[must_use]
    pub const fn threshold_signer_qualification(&self) -> ReputationRuntimeProviderQualificationV1 {
        self.threshold_signer_qualification
    }

    /// Return the independently governed Governance DAG qualification.
    #[must_use]
    pub const fn governance_dag_qualification(&self) -> ReputationRuntimeProviderQualificationV1 {
        self.governance_dag_qualification
    }

    /// Qualify or revalidate the external threshold signer.
    ///
    /// # Errors
    ///
    /// Rejects a signer whose handle, revision, or trust-policy digest differs
    /// from the publication policy.
    pub fn revalidate_threshold_signer(
        &self,
        signer: &dyn ReputationThresholdSignerClientV1,
    ) -> Result<(), ReputationRuntimeError> {
        assert_runtime_provider_qualification(
            &self.threshold_signer_handle,
            self.threshold_signer_qualification,
            signer,
        )
    }

    /// Qualify or revalidate authenticated Governance DAG publication/readback.
    ///
    /// # Errors
    ///
    /// Rejects a client whose handle, revision, or governed publisher
    /// peer-and-key digest differs from the publication policy.
    pub fn revalidate_governance_dag(
        &self,
        governance_dag: &dyn ReputationGovernanceDagClientV1,
    ) -> Result<(), ReputationRuntimeError> {
        assert_runtime_provider_qualification(
            &self.governance_dag_handle,
            self.governance_dag_qualification,
            governance_dag,
        )
    }

    fn digest(&self) -> Result<[u8; 32], ReputationRuntimeError> {
        hash_canonical(
            b"sorafs-reputation-publication-policy-v1",
            &ReputationPublicationPolicyDigestMaterialV1 {
                trust_policy_digest: self.trust_policy_digest,
                threshold_signer_handle_digest: domain_digest(
                    b"sorafs-reputation-runtime-handle-v1",
                    self.threshold_signer_handle.as_bytes(),
                )?,
                governance_dag_handle_digest: domain_digest(
                    b"sorafs-reputation-runtime-handle-v1",
                    self.governance_dag_handle.as_bytes(),
                )?,
                governance_publisher_peer_id: self.governance_publisher_peer_id.clone(),
                governance_publisher_public_key: self.governance_publisher_public_key,
                checkpoint_max_bytes: self.checkpoint_max_bytes,
            },
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, NoritoSerialize, NoritoDeserialize)]
struct ReputationPublicationPolicyDigestMaterialV1 {
    trust_policy_digest: [u8; 32],
    threshold_signer_handle_digest: [u8; 32],
    governance_dag_handle_digest: [u8; 32],
    governance_publisher_peer_id: Vec<u8>,
    governance_publisher_public_key: [u8; 32],
    checkpoint_max_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, NoritoSerialize, NoritoDeserialize)]
struct StoredReputationPublicationV1 {
    sequence: u64,
    material_digest: [u8; 32],
    signed_result_digest: [u8; 32],
    signed_result: SignedReputationSnapshotV1,
    governance_acknowledgement: Option<ReputationGovernanceDagAcknowledgementV1>,
    governance_readback: Option<StoredReputationGovernanceDagReadbackV1>,
}

/// Exact threshold-signed snapshot proven present in the authoritative
/// Governance DAG.
#[derive(Debug, Clone, PartialEq, Eq, NoritoSerialize, NoritoDeserialize)]
pub struct ReputationCommittedSnapshotV1 {
    /// Stable projector delivery sequence.
    pub sequence: u64,
    /// Digest of the exact unsigned projector material.
    pub material_digest: [u8; 32],
    /// Digest of the exact canonical signed snapshot.
    pub signed_result_digest: [u8; 32],
    /// Exact threshold-signed snapshot and deterministic scoring evidence.
    pub signed_result: SignedReputationSnapshotV1,
    /// Authenticated Governance DAG readback acknowledgement.
    pub governance_acknowledgement: ReputationGovernanceDagAcknowledgementV1,
}

impl ReputationCommittedSnapshotV1 {
    fn from_pending(
        pending: &StoredReputationPublicationV1,
        acknowledgement: ReputationGovernanceDagAcknowledgementV1,
    ) -> Result<Self, ReputationRuntimeError> {
        if pending.governance_acknowledgement != Some(acknowledgement) {
            return Err(ReputationRuntimeError::PublicationCheckpointConflict);
        }
        Ok(Self {
            sequence: pending.sequence,
            material_digest: pending.material_digest,
            signed_result_digest: pending.signed_result_digest,
            signed_result: pending.signed_result.clone(),
            governance_acknowledgement: acknowledgement,
        })
    }

    fn validate(
        &self,
        policy: &ReputationPublicationPolicyV1,
        trust_policy: &ReputationSnapshotTrustPolicyV1,
        governance_readback: &StoredReputationGovernanceDagReadbackV1,
        previous_readback: Option<&ReputationGovernanceDagReadbackV1>,
    ) -> Result<ReputationGovernanceDagReadbackV1, ReputationRuntimeError> {
        verify_persisted_signed_result(&self.signed_result, trust_policy)?;
        if self.sequence == 0
            || self.material_digest == [0; 32]
            || self.signed_result_digest == [0; 32]
            || self.signed_result.policy_digest != policy.trust_policy_digest
            || signed_result_digest(&self.signed_result)? != self.signed_result_digest
        {
            return Err(ReputationRuntimeError::InvalidCheckpoint);
        }
        let readback = governance_readback
            .reconstruct_readback(&self.signed_result)
            .map_err(|_| ReputationRuntimeError::InvalidCheckpoint)?;
        let (expected_acknowledgement, _) = governance_acknowledgement_from_readback(
            policy,
            self.sequence,
            self.material_digest,
            self.signed_result_digest,
            &self.signed_result,
            &readback,
            previous_readback,
        )
        .map_err(|_| ReputationRuntimeError::InvalidCheckpoint)?;
        if expected_acknowledgement != self.governance_acknowledgement {
            return Err(ReputationRuntimeError::InvalidCheckpoint);
        }
        Ok(readback)
    }
}

/// Bounded durable public projection of authoritative reputation publication.
///
/// `latest` retains the exact signed snapshot and authenticated Governance DAG
/// acknowledgement. `events` is a consecutive retained suffix derived from
/// committed snapshots only; it never records signer submission or
/// submitter-side publication success.
#[derive(Debug, Clone, PartialEq, Eq, NoritoSerialize, NoritoDeserialize)]
pub struct ReputationCommittedReadProjectionV1 {
    /// Schema version.
    pub version: u8,
    /// Digest of the publication policy that owns this projection.
    pub publication_policy_digest: [u8; 32],
    /// Latest authoritative signed snapshot, when publication completed.
    pub latest: Option<ReputationCommittedSnapshotV1>,
    /// Bounded consecutive committed-event suffix in ascending sequence order.
    pub events: Vec<ReputationSnapshotEventV1>,
}

impl ReputationCommittedReadProjectionV1 {
    const fn empty(publication_policy_digest: [u8; 32]) -> Self {
        Self {
            version: REPUTATION_COMMITTED_READ_PROJECTION_VERSION_V1,
            publication_policy_digest,
            latest: None,
            events: Vec::new(),
        }
    }

    fn append(
        &mut self,
        committed: ReputationCommittedSnapshotV1,
        policy: &ReputationPublicationPolicyV1,
        trust_policy: &ReputationSnapshotTrustPolicyV1,
        governance_readback: &StoredReputationGovernanceDagReadbackV1,
        previous_readback: Option<&ReputationGovernanceDagReadbackV1>,
    ) -> Result<bool, ReputationRuntimeError> {
        if let Some(existing) = &self.latest {
            if existing == &committed {
                return Ok(false);
            }
        }
        committed.validate(policy, trust_policy, governance_readback, previous_readback)?;
        if self
            .events
            .iter()
            .any(|event| event.snapshot_id == committed.signed_result.snapshot.snapshot_id)
        {
            return Err(ReputationRuntimeError::PublicationCheckpointConflict);
        }
        let sequence = match self.events.last() {
            Some(event) => event
                .sequence
                .checked_add(1)
                .ok_or(ReputationRuntimeError::PublicationCheckpointConflict)?,
            None => 1,
        };
        let event =
            ReputationSnapshotEventV1::from_snapshot(sequence, &committed.signed_result.snapshot)
                .map_err(|_| ReputationRuntimeError::InvalidCheckpoint)?;
        if let Some(previous) = self.events.last()
            && (event.previous_snapshot_id != Some(previous.snapshot_id)
                || event.generated_at_unix <= previous.generated_at_unix)
        {
            return Err(ReputationRuntimeError::PublicationCheckpointConflict);
        }
        self.events.push(event);
        self.latest = Some(committed);
        Ok(true)
    }

    fn validate(&self, policy_digest: [u8; 32]) -> Result<(), ReputationRuntimeError> {
        if self.version != REPUTATION_COMMITTED_READ_PROJECTION_VERSION_V1
            || self.publication_policy_digest != policy_digest
            || self.events.len() > REPUTATION_COMMITTED_READ_MAX_EVENTS_V1
            || self.latest.is_none() != self.events.is_empty()
        {
            return Err(ReputationRuntimeError::InvalidCheckpoint);
        }
        let mut previous: Option<&ReputationSnapshotEventV1> = None;
        for event in &self.events {
            event
                .validate()
                .map_err(|_| ReputationRuntimeError::InvalidCheckpoint)?;
            if let Some(previous) = previous
                && (previous.sequence.checked_add(1) != Some(event.sequence)
                    || event.previous_snapshot_id != Some(previous.snapshot_id)
                    || event.generated_at_unix <= previous.generated_at_unix)
            {
                return Err(ReputationRuntimeError::InvalidCheckpoint);
            }
            previous = Some(event);
        }
        if let Some(latest) = &self.latest {
            let latest_event = self
                .events
                .last()
                .ok_or(ReputationRuntimeError::InvalidCheckpoint)?;
            let expected_event = ReputationSnapshotEventV1::from_snapshot(
                latest_event.sequence,
                &latest.signed_result.snapshot,
            )
            .map_err(|_| ReputationRuntimeError::InvalidCheckpoint)?;
            if latest_event != &expected_event {
                return Err(ReputationRuntimeError::InvalidCheckpoint);
            }
        }
        Ok(())
    }
}

/// Object-safe read boundary for the authoritative reputation projection.
///
/// Implementations must return only durable snapshots that completed
/// authenticated Governance DAG readback. The boundary intentionally exposes
/// no mutation or signing operation.
pub trait ReputationCommittedReadApiV1: Send + Sync + fmt::Debug {
    /// Return an exact clone of the durable committed projection.
    ///
    /// # Errors
    ///
    /// Returns a durable-state or runtime-lock error.
    fn committed_read_projection(
        &self,
    ) -> Result<ReputationCommittedReadProjectionV1, ReputationRuntimeError>;

    /// Return the exact retained authoritative snapshot identified by
    /// `snapshot_id`.
    ///
    /// Unknown and evicted identifiers return `None`; implementations must not
    /// substitute the latest snapshot.
    fn committed_snapshot_by_id(
        &self,
        snapshot_id: [u8; 16],
    ) -> Result<Option<ReputationSnapshotV1>, ReputationRuntimeError> {
        Ok(self
            .committed_read_projection()?
            .latest
            .filter(|committed| committed.signed_result.snapshot.snapshot_id == snapshot_id)
            .map(|committed| committed.signed_result.snapshot))
    }

    /// Return the retained committed events strictly after `sequence`.
    ///
    /// Implementations should override this method when they can clone the
    /// small event suffix without cloning the full provider projection.
    fn committed_events_after(
        &self,
        sequence: u64,
    ) -> Result<Vec<ReputationSnapshotEventV1>, ReputationRuntimeError> {
        Ok(self
            .committed_read_projection()?
            .events
            .into_iter()
            .filter(|event| event.sequence > sequence)
            .collect())
    }
}

/// Activation state of the durable native-outcome admission runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReputationNativeOutcomeAdmissionStateV1 {
    /// The configured runtime is waiting for its deployment-owned dependencies.
    Deferred,
    /// The runtime is active and every admission must succeed or fail closed.
    Active,
}

/// Object-safe durable admission boundary for native reputation outcomes.
///
/// Implementations must commit the native journal producer checkpoint before
/// returning success. Repeating the exact provider and typed source must return
/// [`ReputationJournalEnqueueOutcomeV1::ExactReplay`]; substituting payload
/// material for the same native source must fail closed.
pub trait ReputationNativeOutcomeAdmissionApiV1: Send + Sync + fmt::Debug {
    /// Return whether the configured runtime has completed activation.
    ///
    /// A supervised caller may idle while this reports
    /// [`ReputationNativeOutcomeAdmissionStateV1::Deferred`].
    /// Once active, dependency substitution, staleness, or unavailability must
    /// be returned as an error rather than downgraded to deferred.
    ///
    /// # Errors
    ///
    /// Returns a runtime-state error when activation state cannot be read.
    fn activation_state(
        &self,
    ) -> Result<ReputationNativeOutcomeAdmissionStateV1, ReputationRuntimeError>;

    /// Durably admit one retained PoR terminal.
    ///
    /// # Errors
    ///
    /// Returns a validation, source-conflict, runtime-binding, or durable
    /// checkpoint error. No success may be reported for best-effort admission.
    fn record_por_terminal(
        &self,
        provider_id: ProviderId,
        outcome: PorTerminalOutcomeV1,
    ) -> Result<ReputationJournalEnqueueOutcomeV1, ReputationRuntimeError>;

    /// Durably admit one authenticated, externally sequenced stream-token outcome.
    ///
    /// The caller owns gateway authentication and sealed monotonic sequence
    /// allocation. Implementations must use the supplied binding unchanged,
    /// reject rollback/equivocation, and never allocate a sequence locally.
    ///
    /// # Errors
    ///
    /// Returns a validation, source-conflict, runtime-binding, finalized-query,
    /// or durable checkpoint error. No success may be reported for best-effort
    /// admission.
    fn record_authenticated_stream_token_validation(
        &self,
        provider_id: ProviderId,
        outcome: StreamTokenValidationOutcomeV1,
    ) -> Result<StreamTokenReputationAdmissionOutcomeV1, ReputationRuntimeError>;
}

#[derive(Debug, Clone, PartialEq, Eq, NoritoSerialize, NoritoDeserialize)]
struct ReputationPublicationCheckpointV1 {
    version: u8,
    policy_digest: [u8; 32],
    pending: Option<StoredReputationPublicationV1>,
    committed_read: ReputationCommittedReadProjectionV1,
    committed_snapshots: Vec<ReputationCommittedSnapshotV1>,
    committed_governance_readbacks: Vec<StoredReputationGovernanceDagReadbackV1>,
}

impl ReputationPublicationCheckpointV1 {
    const fn empty(policy_digest: [u8; 32]) -> Self {
        Self {
            version: REPUTATION_PUBLICATION_CHECKPOINT_VERSION_V1,
            policy_digest,
            pending: None,
            committed_read: ReputationCommittedReadProjectionV1::empty(policy_digest),
            committed_snapshots: Vec::new(),
            committed_governance_readbacks: Vec::new(),
        }
    }

    fn commit_authoritative(
        &mut self,
        committed: ReputationCommittedSnapshotV1,
        policy: &ReputationPublicationPolicyV1,
        trust_policy: &ReputationSnapshotTrustPolicyV1,
        governance_readback: StoredReputationGovernanceDagReadbackV1,
    ) -> Result<(), ReputationRuntimeError> {
        self.commit_authoritative_with_retention_limit(
            committed,
            policy,
            trust_policy,
            governance_readback,
            REPUTATION_COMMITTED_READ_MAX_EVENTS_V1,
        )
    }

    fn commit_authoritative_with_retention_limit(
        &mut self,
        committed: ReputationCommittedSnapshotV1,
        policy: &ReputationPublicationPolicyV1,
        trust_policy: &ReputationSnapshotTrustPolicyV1,
        governance_readback: StoredReputationGovernanceDagReadbackV1,
        retention_limit: usize,
    ) -> Result<(), ReputationRuntimeError> {
        if retention_limit == 0 || retention_limit > REPUTATION_COMMITTED_READ_MAX_EVENTS_V1 {
            return Err(ReputationRuntimeError::PublicationCheckpointConflict);
        }
        let previous_readback = self
            .committed_snapshots
            .last()
            .zip(self.committed_governance_readbacks.last())
            .map(|(previous, readback)| readback.reconstruct_readback(&previous.signed_result))
            .transpose()?;
        let appended = self.committed_read.append(
            committed.clone(),
            policy,
            trust_policy,
            &governance_readback,
            previous_readback.as_ref(),
        )?;
        if !appended {
            return if self.committed_snapshots.last() == Some(&committed)
                && self.committed_governance_readbacks.last() == Some(&governance_readback)
            {
                Ok(())
            } else {
                Err(ReputationRuntimeError::PublicationCheckpointConflict)
            };
        }
        self.committed_snapshots.push(committed);
        self.committed_governance_readbacks
            .push(governance_readback);
        let overflow = self
            .committed_snapshots
            .len()
            .saturating_sub(retention_limit);
        if overflow != 0 {
            self.committed_snapshots.drain(..overflow);
            self.committed_governance_readbacks.drain(..overflow);
            self.committed_read.events.drain(..overflow);
        }
        Ok(())
    }

    fn evict_oldest_committed(&mut self) -> bool {
        if self.committed_snapshots.len() <= 1 {
            return false;
        }
        self.committed_snapshots.drain(..1);
        self.committed_governance_readbacks.drain(..1);
        self.committed_read.events.drain(..1);
        true
    }
}

#[derive(Debug)]
struct PublicationRuntimeState {
    checkpoint: ReputationPublicationCheckpointV1,
    fingerprint: Option<[u8; 32]>,
}

/// Result of one external signer/Governance DAG reconciliation tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReputationPublicationOutcomeV1 {
    /// The projector has not enqueued release material.
    Idle,
    /// The exact request is pending at the external threshold signer.
    AwaitingThresholdSignature,
    /// A verified signed result is durable and its DAG acknowledgement is pending.
    AwaitingGovernanceDag,
    /// Governance readback was durable and projector acknowledgement completed.
    Acknowledged,
    /// The exact completed acknowledgement was replayed.
    ExactReplay,
    /// The projector exhausted its external-delivery retry budget.
    DeadLetter,
}

/// Payload-free publication-reconciler status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReputationPublicationStatusV1 {
    /// Durable projector delivery state, when signing material is outstanding.
    pub delivery_state: Option<ReputationUnsignedMaterialDeliveryStateV1>,
    /// Distinct payload-free external failures retained by the projector.
    pub failed_attempts: u32,
    /// Whether a verified signed result is durably staged.
    pub signed_result_staged: bool,
    /// Whether authenticated Governance DAG readback is durable.
    pub governance_acknowledged: bool,
    /// Whether the projector and publication checkpoint both acknowledge the result.
    pub complete: bool,
    /// Signed result digest, when staged or complete.
    pub signed_result_digest: Option<[u8; 32]>,
}

/// Durable coordinator for external threshold signing and Governance DAG readback.
#[derive(Debug)]
pub struct ReputationPublicationReconcilerV1 {
    projector: Arc<ReputationIngestService>,
    trust_policy: ReputationSnapshotTrustPolicyV1,
    policy: ReputationPublicationPolicyV1,
    policy_digest: [u8; 32],
    threshold_signer: Arc<dyn ReputationThresholdSignerClientV1>,
    governance_dag: Arc<dyn ReputationGovernanceDagClientV1>,
    store: AtomicCheckpointStore,
    state: Mutex<PublicationRuntimeState>,
    reconcile_lock: Mutex<()>,
    durability_poisoned: AtomicBool,
}

impl ReputationPublicationReconcilerV1 {
    /// Open the publication checkpoint and bind every external identity.
    ///
    /// # Errors
    ///
    /// Fails before any external call for trust-policy substitution, handle
    /// mismatch, unsafe storage, or inconsistent durable state.
    #[allow(clippy::too_many_arguments)]
    pub fn open(
        root: &Path,
        projector: Arc<ReputationIngestService>,
        trust_policy: ReputationSnapshotTrustPolicyV1,
        policy: ReputationPublicationPolicyV1,
        threshold_signer: Arc<dyn ReputationThresholdSignerClientV1>,
        governance_dag: Arc<dyn ReputationGovernanceDagClientV1>,
    ) -> Result<Self, ReputationRuntimeError> {
        trust_policy
            .validate()
            .map_err(|_| ReputationRuntimeError::InvalidRuntimePolicy)?;
        if trust_policy.canonical_digest().ok() != Some(policy.trust_policy_digest)
            || projector.policy.snapshot_trust_policy_digest != policy.trust_policy_digest
        {
            return Err(ReputationRuntimeError::RuntimeBindingMismatch);
        }
        qualify_runtime_provider(
            &policy.threshold_signer_handle,
            policy.threshold_signer_qualification,
            threshold_signer.as_ref(),
        )?;
        qualify_runtime_provider(
            &policy.governance_dag_handle,
            policy.governance_dag_qualification,
            governance_dag.as_ref(),
        )?;
        let policy_digest = policy.digest()?;
        let store = AtomicCheckpointStore::new(
            root,
            REPUTATION_PUBLICATION_CHECKPOINT_FILE_NAME_V1,
            REPUTATION_PUBLICATION_LOCK_FILE_NAME_V1,
            policy.checkpoint_max_bytes,
        )?;
        let (bytes, fingerprint) = store.load_bytes()?;
        let checkpoint = match bytes {
            Some(bytes) => {
                decode_publication_checkpoint(&bytes, &policy, policy_digest, &trust_policy)?
            }
            None => ReputationPublicationCheckpointV1::empty(policy_digest),
        };
        Ok(Self {
            projector,
            trust_policy,
            policy,
            policy_digest,
            threshold_signer,
            governance_dag,
            store,
            state: Mutex::new(PublicationRuntimeState {
                checkpoint,
                fingerprint,
            }),
            reconcile_lock: Mutex::new(()),
            durability_poisoned: AtomicBool::new(false),
        })
    }

    /// Reconcile one material item through signing, signed DAG readback, and
    /// projector acknowledgement.
    ///
    /// The signed result is committed before publication. The signed DAG
    /// acknowledgement is committed before the projector outbox is removed.
    /// This ordering makes every crash point safely replayable.
    ///
    /// # Errors
    ///
    /// Rejects dependency identity changes, signer substitution, mismatched
    /// material, forged/wrong-publisher DAG blocks, durable conflicts, and
    /// persistence uncertainty.
    pub fn reconcile_once(&self) -> Result<ReputationPublicationOutcomeV1, ReputationRuntimeError> {
        let _guard = self
            .reconcile_lock
            .lock()
            .map_err(|_| ReputationRuntimeError::RuntimePoisoned)?;
        self.ensure_publication_durable()?;
        self.check_readiness()?;

        if let Some(projector_ack) = self.projector.unsigned_material_acknowledgement()? {
            return self.reconcile_completed_projector_ack(projector_ack);
        }
        let Some(delivery) = self.projector.unsigned_material_delivery()? else {
            return Ok(ReputationPublicationOutcomeV1::Idle);
        };
        if delivery.state == ReputationUnsignedMaterialDeliveryStateV1::DeadLetter {
            return Ok(ReputationPublicationOutcomeV1::DeadLetter);
        }
        self.validate_delivery_policy(&delivery)?;

        if self.pending_publication()?.is_none() {
            let request = threshold_signing_request(&delivery)?;
            self.ensure_threshold_signer_binding()?;
            let signed_result = self.threshold_signer.reconcile_signature(&request);
            self.ensure_threshold_signer_binding()?;
            let signed = match signed_result {
                Ok(Some(signed)) => signed,
                Ok(None) => return Ok(ReputationPublicationOutcomeV1::AwaitingThresholdSignature),
                Err(failure) => {
                    return self.record_external_failure(
                        &delivery,
                        request.idempotency_key,
                        failure,
                    );
                }
            };
            self.validate_signed_result(&delivery, &signed)?;
            self.store_signed_result(&delivery, signed)?;
        }

        let pending = self
            .pending_publication()?
            .ok_or(ReputationRuntimeError::PublicationCheckpointConflict)?;
        if pending.sequence != delivery.sequence
            || pending.material_digest != delivery.material_digest
        {
            return Err(ReputationRuntimeError::PublicationCheckpointConflict);
        }
        self.validate_signed_result(&delivery, &pending.signed_result)?;
        if pending.governance_acknowledgement.is_none() {
            let request = governance_publication_request(&pending)?;
            let readback_result = self.reconcile_governance_publication(&request)?;
            let readback = match readback_result {
                Ok(Some(readback)) => readback,
                Ok(None) => return Ok(ReputationPublicationOutcomeV1::AwaitingGovernanceDag),
                Err(failure) => {
                    return self.record_external_failure(
                        &delivery,
                        request.idempotency_key,
                        failure,
                    );
                }
            };
            let (acknowledgement, stored_readback) =
                self.validate_governance_readback(&pending, &readback)?;
            self.store_governance_readback(acknowledgement, stored_readback)?;
        }

        let pending = self
            .pending_publication()?
            .ok_or(ReputationRuntimeError::PublicationCheckpointConflict)?;
        let acknowledgement = pending
            .governance_acknowledgement
            .ok_or(ReputationRuntimeError::PublicationCheckpointConflict)?;
        self.projector.acknowledge_unsigned_material(
            pending.sequence,
            pending.material_digest,
            &pending.signed_result,
            &self.trust_policy,
        )?;
        self.complete_publication(acknowledgement)?;
        Ok(ReputationPublicationOutcomeV1::Acknowledged)
    }

    /// Return payload-free durable reconciliation status.
    ///
    /// # Errors
    ///
    /// Returns a durable-state or runtime-lock error.
    pub fn status(&self) -> Result<ReputationPublicationStatusV1, ReputationRuntimeError> {
        self.ensure_publication_durable()?;
        let delivery = self.projector.unsigned_material_delivery()?;
        let state = self
            .state
            .lock()
            .map_err(|_| ReputationRuntimeError::RuntimePoisoned)?;
        let pending = state.checkpoint.pending.as_ref();
        let completed = state.checkpoint.committed_read.latest.as_ref();
        Ok(ReputationPublicationStatusV1 {
            delivery_state: delivery.as_ref().map(|entry| entry.state),
            failed_attempts: delivery.map_or(0, |entry| entry.failed_attempts),
            signed_result_staged: pending.is_some(),
            governance_acknowledged: pending.map_or(completed.is_some(), |entry| {
                entry.governance_acknowledgement.is_some()
            }),
            complete: pending.is_none() && completed.is_some(),
            signed_result_digest: pending
                .map(|entry| entry.signed_result_digest)
                .or_else(|| completed.map(|entry| entry.signed_result_digest)),
        })
    }

    /// Return an exact clone of the durable authoritative read projection.
    ///
    /// The projection becomes visible only after authenticated Governance DAG
    /// readback and projector acknowledgement have both completed.
    ///
    /// # Errors
    ///
    /// Returns a durable-state or runtime-lock error.
    pub fn committed_read_projection(
        &self,
    ) -> Result<ReputationCommittedReadProjectionV1, ReputationRuntimeError> {
        self.ensure_publication_durable()?;
        let state = self
            .state
            .lock()
            .map_err(|_| ReputationRuntimeError::RuntimePoisoned)?;
        Ok(state.checkpoint.committed_read.clone())
    }

    /// Return one exact retained authoritative snapshot by its identifier.
    ///
    /// Unknown and evicted identifiers return `None`; the latest snapshot is
    /// never substituted for a miss.
    pub fn committed_snapshot_by_id(
        &self,
        snapshot_id: [u8; 16],
    ) -> Result<Option<ReputationSnapshotV1>, ReputationRuntimeError> {
        self.ensure_publication_durable()?;
        let state = self
            .state
            .lock()
            .map_err(|_| ReputationRuntimeError::RuntimePoisoned)?;
        Ok(state
            .checkpoint
            .committed_snapshots
            .iter()
            .find(|committed| committed.signed_result.snapshot.snapshot_id == snapshot_id)
            .map(|committed| committed.signed_result.snapshot.clone()))
    }

    /// Return only the bounded committed-event suffix after `sequence`.
    ///
    /// This avoids cloning the signed provider projection for every live-stream
    /// poll.
    pub fn committed_events_after(
        &self,
        sequence: u64,
    ) -> Result<Vec<ReputationSnapshotEventV1>, ReputationRuntimeError> {
        self.ensure_publication_durable()?;
        let state = self
            .state
            .lock()
            .map_err(|_| ReputationRuntimeError::RuntimePoisoned)?;
        Ok(state
            .checkpoint
            .committed_read
            .events
            .iter()
            .filter(|event| event.sequence > sequence)
            .cloned()
            .collect())
    }

    fn validate_delivery_policy(
        &self,
        delivery: &ReputationUnsignedMaterialDeliveryV1,
    ) -> Result<(), ReputationRuntimeError> {
        if delivery.sequence == 0
            || delivery.material_digest == [0; 32]
            || delivery.material.snapshot_trust_policy_digest != self.policy.trust_policy_digest
        {
            return Err(ReputationRuntimeError::PublicationMaterialMismatch);
        }
        Ok(())
    }

    fn validate_signed_result(
        &self,
        delivery: &ReputationUnsignedMaterialDeliveryV1,
        signed: &SignedReputationSnapshotV1,
    ) -> Result<(), ReputationRuntimeError> {
        let admitted_at_unix = delivery
            .material
            .target_finalized_at_unix_ms
            .checked_div(1_000)
            .filter(|value| *value != 0)
            .ok_or(ReputationRuntimeError::PublicationMaterialMismatch)?;
        signed
            .verify(&self.trust_policy, admitted_at_unix)
            .map_err(|_| ReputationRuntimeError::InvalidThresholdResult)?;
        if signed.policy_digest != delivery.material.snapshot_trust_policy_digest
            || signed.snapshot != delivery.material.snapshot
            || signed.scoring_evidence != delivery.material.scoring_evidence
            || signed.scoring_evidence_digest != delivery.material.scoring_evidence_digest
            || signed.signing_digest().ok() != Some(delivery.material.snapshot_signing_digest)
        {
            return Err(ReputationRuntimeError::PublicationMaterialMismatch);
        }
        Ok(())
    }

    fn reconcile_governance_publication(
        &self,
        request: &ReputationGovernanceDagPublicationRequestV1,
    ) -> Result<
        Result<Option<ReputationGovernanceDagReadbackV1>, ReputationExternalFailureV1>,
        ReputationRuntimeError,
    > {
        self.ensure_governance_dag_binding()?;
        let result = self.governance_dag.reconcile_publication(request);
        self.ensure_governance_dag_binding()?;
        Ok(result)
    }

    fn validate_governance_readback(
        &self,
        pending: &StoredReputationPublicationV1,
        readback: &ReputationGovernanceDagReadbackV1,
    ) -> Result<
        (
            ReputationGovernanceDagAcknowledgementV1,
            StoredReputationGovernanceDagReadbackV1,
        ),
        ReputationRuntimeError,
    > {
        let previous_readback = {
            let state = self
                .state
                .lock()
                .map_err(|_| ReputationRuntimeError::RuntimePoisoned)?;
            state
                .checkpoint
                .committed_snapshots
                .last()
                .zip(state.checkpoint.committed_governance_readbacks.last())
                .map(|(committed, stored)| stored.reconstruct_readback(&committed.signed_result))
                .transpose()?
        };
        let (acknowledgement, target_index) = governance_acknowledgement_from_readback(
            &self.policy,
            pending.sequence,
            pending.material_digest,
            pending.signed_result_digest,
            &pending.signed_result,
            readback,
            previous_readback.as_ref(),
        )?;
        Ok((
            acknowledgement,
            StoredReputationGovernanceDagReadbackV1::from_readback(readback, target_index)?,
        ))
    }

    fn store_signed_result(
        &self,
        delivery: &ReputationUnsignedMaterialDeliveryV1,
        signed_result: SignedReputationSnapshotV1,
    ) -> Result<(), ReputationRuntimeError> {
        let signed_result_digest = signed_result_digest(&signed_result)?;
        let mut state = self
            .state
            .lock()
            .map_err(|_| ReputationRuntimeError::RuntimePoisoned)?;
        if let Some(existing) = &state.checkpoint.pending {
            if existing.sequence == delivery.sequence
                && existing.material_digest == delivery.material_digest
                && existing.signed_result_digest == signed_result_digest
                && existing.signed_result == signed_result
            {
                return Ok(());
            }
            return Err(ReputationRuntimeError::PublicationCheckpointConflict);
        }
        if let Some(latest) = state.checkpoint.committed_read.latest.as_ref() {
            if signed_result.snapshot.previous_snapshot_id
                != Some(latest.signed_result.snapshot.snapshot_id)
                || signed_result.snapshot.generated_at_unix
                    <= latest.signed_result.snapshot.generated_at_unix
                || state
                    .checkpoint
                    .committed_snapshots
                    .iter()
                    .any(|committed| {
                        committed.signed_result.snapshot.snapshot_id
                            == signed_result.snapshot.snapshot_id
                    })
            {
                return Err(ReputationRuntimeError::PublicationCheckpointConflict);
            }
        } else if signed_result.snapshot.previous_snapshot_id.is_some() {
            return Err(ReputationRuntimeError::PublicationCheckpointConflict);
        }
        let mut candidate = state.checkpoint.clone();
        candidate.pending = Some(StoredReputationPublicationV1 {
            sequence: delivery.sequence,
            material_digest: delivery.material_digest,
            signed_result_digest,
            signed_result,
            governance_acknowledgement: None,
            governance_readback: None,
        });
        self.commit_publication_candidate(&mut state, candidate)
    }

    /// Verify both authenticated external publication dependencies.
    ///
    /// The identity check is repeated after the probes so an adapter cannot
    /// swap its governed binding during readiness validation.
    pub fn check_readiness(&self) -> Result<(), ReputationRuntimeError> {
        self.ensure_external_bindings()
    }

    fn store_governance_readback(
        &self,
        acknowledgement: ReputationGovernanceDagAcknowledgementV1,
        governance_readback: StoredReputationGovernanceDagReadbackV1,
    ) -> Result<(), ReputationRuntimeError> {
        acknowledgement.validate()?;
        let mut state = self
            .state
            .lock()
            .map_err(|_| ReputationRuntimeError::RuntimePoisoned)?;
        let pending = state
            .checkpoint
            .pending
            .as_ref()
            .ok_or(ReputationRuntimeError::PublicationCheckpointConflict)?;
        if pending.sequence != acknowledgement.sequence
            || pending.material_digest != acknowledgement.material_digest
            || pending.signed_result_digest != acknowledgement.signed_result_digest
        {
            return Err(ReputationRuntimeError::PublicationCheckpointConflict);
        }
        if let (Some(existing_acknowledgement), Some(existing_readback)) = (
            pending.governance_acknowledgement,
            pending.governance_readback.as_ref(),
        ) {
            return if existing_acknowledgement == acknowledgement
                && existing_readback == &governance_readback
            {
                Ok(())
            } else {
                Err(ReputationRuntimeError::PublicationCheckpointConflict)
            };
        }
        if pending.governance_acknowledgement.is_some() || pending.governance_readback.is_some() {
            return Err(ReputationRuntimeError::PublicationCheckpointConflict);
        }
        let mut candidate = state.checkpoint.clone();
        let candidate_pending = candidate
            .pending
            .as_mut()
            .ok_or(ReputationRuntimeError::PublicationCheckpointConflict)?;
        candidate_pending.governance_acknowledgement = Some(acknowledgement);
        candidate_pending.governance_readback = Some(governance_readback);
        self.commit_publication_candidate(&mut state, candidate)
    }

    fn complete_publication(
        &self,
        acknowledgement: ReputationGovernanceDagAcknowledgementV1,
    ) -> Result<(), ReputationRuntimeError> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| ReputationRuntimeError::RuntimePoisoned)?;
        if state.checkpoint.pending.is_none() {
            return if state
                .checkpoint
                .committed_snapshots
                .iter()
                .any(|existing| existing.governance_acknowledgement == acknowledgement)
            {
                Ok(())
            } else {
                Err(ReputationRuntimeError::PublicationCheckpointConflict)
            };
        }
        let pending = state
            .checkpoint
            .pending
            .as_ref()
            .ok_or(ReputationRuntimeError::PublicationCheckpointConflict)?;
        if pending.governance_acknowledgement != Some(acknowledgement) {
            return Err(ReputationRuntimeError::PublicationCheckpointConflict);
        }
        let governance_readback = pending
            .governance_readback
            .clone()
            .ok_or(ReputationRuntimeError::PublicationCheckpointConflict)?;
        let committed = ReputationCommittedSnapshotV1::from_pending(pending, acknowledgement)?;
        let mut candidate = state.checkpoint.clone();
        candidate.pending = None;
        candidate.commit_authoritative(
            committed,
            &self.policy,
            &self.trust_policy,
            governance_readback,
        )?;
        self.commit_publication_candidate(&mut state, candidate)
    }

    fn reconcile_completed_projector_ack(
        &self,
        projector_ack: super::ReputationUnsignedMaterialAcknowledgementV1,
    ) -> Result<ReputationPublicationOutcomeV1, ReputationRuntimeError> {
        let state = self
            .state
            .lock()
            .map_err(|_| ReputationRuntimeError::RuntimePoisoned)?;
        if state
            .checkpoint
            .committed_snapshots
            .iter()
            .any(|completed| {
                completed.sequence == projector_ack.sequence
                    && completed.material_digest == projector_ack.material_digest
                    && completed.signed_result_digest == projector_ack.signed_result_digest
            })
        {
            return Ok(ReputationPublicationOutcomeV1::ExactReplay);
        }
        let recover = state
            .checkpoint
            .pending
            .as_ref()
            .and_then(|pending| pending.governance_acknowledgement)
            .filter(|ack| {
                ack.sequence == projector_ack.sequence
                    && ack.material_digest == projector_ack.material_digest
                    && ack.signed_result_digest == projector_ack.signed_result_digest
            });
        drop(state);
        let acknowledgement =
            recover.ok_or(ReputationRuntimeError::PublicationCheckpointConflict)?;
        self.complete_publication(acknowledgement)?;
        Ok(ReputationPublicationOutcomeV1::ExactReplay)
    }

    fn record_external_failure(
        &self,
        delivery: &ReputationUnsignedMaterialDeliveryV1,
        operation_key: [u8; 32],
        failure: ReputationExternalFailureV1,
    ) -> Result<ReputationPublicationOutcomeV1, ReputationRuntimeError> {
        let failure_receipt = external_failure_receipt(operation_key, failure.receipt())?;
        let outcome = self.projector.record_unsigned_material_delivery_failure(
            delivery.sequence,
            delivery.material_digest,
            failure_receipt,
        )?;
        if matches!(
            outcome,
            super::ReputationMaterialFailureOutcomeV1::DeadLettered { .. }
        ) {
            Ok(ReputationPublicationOutcomeV1::DeadLetter)
        } else {
            Err(ReputationRuntimeError::External(failure))
        }
    }

    fn pending_publication(
        &self,
    ) -> Result<Option<StoredReputationPublicationV1>, ReputationRuntimeError> {
        self.ensure_publication_durable()?;
        let state = self
            .state
            .lock()
            .map_err(|_| ReputationRuntimeError::RuntimePoisoned)?;
        Ok(state.checkpoint.pending.clone())
    }

    fn ensure_external_bindings(&self) -> Result<(), ReputationRuntimeError> {
        self.ensure_threshold_signer_binding()?;
        self.ensure_governance_dag_binding()
    }

    fn ensure_threshold_signer_binding(&self) -> Result<(), ReputationRuntimeError> {
        self.policy
            .revalidate_threshold_signer(self.threshold_signer.as_ref())
    }

    fn ensure_governance_dag_binding(&self) -> Result<(), ReputationRuntimeError> {
        self.policy
            .revalidate_governance_dag(self.governance_dag.as_ref())
    }

    fn commit_publication_candidate(
        &self,
        state: &mut PublicationRuntimeState,
        candidate: ReputationPublicationCheckpointV1,
    ) -> Result<(), ReputationRuntimeError> {
        let (candidate, encoded) = encode_bounded_publication_checkpoint(
            candidate,
            &self.policy,
            self.policy_digest,
            &self.trust_policy,
            self.policy.checkpoint_max_bytes,
        )?;
        match self.store.commit_bytes(&encoded, state.fingerprint) {
            Ok(fingerprint) => {
                state.checkpoint = candidate;
                state.fingerprint = Some(fingerprint);
                Ok(())
            }
            Err(CheckpointStoreError::DurabilityUncertain) => {
                self.durability_poisoned.store(true, Ordering::Release);
                Err(ReputationRuntimeError::CheckpointDurabilityUncertain)
            }
            Err(error) => Err(error.into()),
        }
    }

    fn ensure_publication_durable(&self) -> Result<(), ReputationRuntimeError> {
        if self.durability_poisoned.load(Ordering::Acquire) {
            return Err(ReputationRuntimeError::CheckpointDurabilityUncertain);
        }
        Ok(())
    }
}

fn encode_bounded_publication_checkpoint(
    mut candidate: ReputationPublicationCheckpointV1,
    policy: &ReputationPublicationPolicyV1,
    policy_digest: [u8; 32],
    trust_policy: &ReputationSnapshotTrustPolicyV1,
    checkpoint_max_bytes: u64,
) -> Result<(ReputationPublicationCheckpointV1, Vec<u8>), ReputationRuntimeError> {
    loop {
        validate_publication_checkpoint(&candidate, policy, policy_digest, trust_policy)?;
        let encoded =
            norito::to_bytes(&candidate).map_err(|_| ReputationRuntimeError::CanonicalEncoding)?;
        if u64::try_from(encoded.len()).unwrap_or(u64::MAX) <= checkpoint_max_bytes {
            return Ok((candidate, encoded));
        }
        if !candidate.evict_oldest_committed() {
            return Err(ReputationRuntimeError::CheckpointTooLarge);
        }
    }
}

fn external_failure_receipt(
    operation_key: [u8; 32],
    dependency_receipt: [u8; 32],
) -> Result<[u8; 32], ReputationRuntimeError> {
    if operation_key == [0; 32] || dependency_receipt == [0; 32] {
        return Err(ReputationRuntimeError::InvalidExternalReceipt);
    }
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"sorafs-reputation-external-failure-receipt-v1");
    hasher.update(&operation_key);
    hasher.update(&dependency_receipt);
    Ok(*hasher.finalize().as_bytes())
}

fn threshold_signing_request(
    delivery: &ReputationUnsignedMaterialDeliveryV1,
) -> Result<ReputationThresholdSigningRequestV1, ReputationRuntimeError> {
    let idempotency_key = publication_idempotency_key(
        b"sorafs-reputation-threshold-signing-operation-v1",
        delivery.sequence,
        delivery.material_digest,
        None,
    )?;
    Ok(ReputationThresholdSigningRequestV1 {
        sequence: delivery.sequence,
        material_digest: delivery.material_digest,
        idempotency_key,
        material: delivery.material.clone(),
    })
}

fn governance_publication_request(
    pending: &StoredReputationPublicationV1,
) -> Result<ReputationGovernanceDagPublicationRequestV1, ReputationRuntimeError> {
    let canonical_signed_result = pending
        .signed_result
        .canonical_bytes()
        .map_err(|_| ReputationRuntimeError::InvalidThresholdResult)?;
    let idempotency_key = publication_idempotency_key(
        b"sorafs-reputation-governance-publication-operation-v1",
        pending.sequence,
        pending.material_digest,
        Some(pending.signed_result_digest),
    )?;
    Ok(ReputationGovernanceDagPublicationRequestV1 {
        sequence: pending.sequence,
        material_digest: pending.material_digest,
        signed_result_digest: pending.signed_result_digest,
        idempotency_key,
        signed_result: pending.signed_result.clone(),
        canonical_signed_result,
    })
}

fn publication_idempotency_key(
    domain: &'static [u8],
    sequence: u64,
    material_digest: [u8; 32],
    signed_result_digest: Option<[u8; 32]>,
) -> Result<[u8; 32], ReputationRuntimeError> {
    if sequence == 0 || material_digest == [0; 32] {
        return Err(ReputationRuntimeError::PublicationMaterialMismatch);
    }
    let mut hasher = blake3::Hasher::new();
    hasher.update(domain);
    hasher.update(&sequence.to_le_bytes());
    hasher.update(&material_digest);
    if let Some(digest) = signed_result_digest {
        if digest == [0; 32] {
            return Err(ReputationRuntimeError::PublicationMaterialMismatch);
        }
        hasher.update(&digest);
    }
    Ok(*hasher.finalize().as_bytes())
}

fn signed_result_digest(
    signed_result: &SignedReputationSnapshotV1,
) -> Result<[u8; 32], ReputationRuntimeError> {
    let bytes = signed_result
        .canonical_bytes()
        .map_err(|_| ReputationRuntimeError::InvalidThresholdResult)?;
    domain_digest(b"sorafs-reputation-signed-material-result-v1", &bytes)
}

fn verify_persisted_signed_result(
    signed_result: &SignedReputationSnapshotV1,
    trust_policy: &ReputationSnapshotTrustPolicyV1,
) -> Result<(), ReputationRuntimeError> {
    let admitted_at_unix = signed_result.snapshot.generated_at_unix;
    signed_result
        .verify(trust_policy, admitted_at_unix)
        .map_err(|_| ReputationRuntimeError::InvalidCheckpoint)
}

fn validate_governance_readback_envelope<'a>(
    policy: &ReputationPublicationPolicyV1,
    readback: &'a ReputationGovernanceDagReadbackV1,
) -> Result<(&'a GovernanceDagBlockV1, &'a GovernanceDagBlockV1), ReputationRuntimeError> {
    let path_len = readback.inclusion_path.len();
    if path_len > REPUTATION_GOVERNANCE_DAG_MAX_INCLUSION_BLOCKS_V1 {
        return Err(ReputationRuntimeError::GovernanceReadbackPathTooLong {
            found: path_len,
            maximum: REPUTATION_GOVERNANCE_DAG_MAX_INCLUSION_BLOCKS_V1,
        });
    }
    if path_len == 0 {
        return Err(ReputationRuntimeError::InvalidGovernanceAcknowledgement);
    }
    if readback.version != REPUTATION_GOVERNANCE_DAG_READBACK_VERSION_V1 {
        return Err(ReputationRuntimeError::InvalidGovernanceAcknowledgement);
    }

    readback
        .head
        .validate()
        .map_err(|_| ReputationRuntimeError::InvalidGovernanceAcknowledgement)?;
    if readback.head.publisher_peer_id != policy.governance_publisher_peer_id
        || readback.head.head_signature.public_key != policy.governance_publisher_public_key
    {
        return Err(ReputationRuntimeError::InvalidGovernanceAcknowledgement);
    }
    let maximum = u64::try_from(REPUTATION_GOVERNANCE_DAG_MAX_INCLUSION_BLOCKS_V1)
        .map_err(|_| ReputationRuntimeError::InvalidGovernanceAcknowledgement)?;
    if (readback.head.block_count <= maximum && readback.head.checkpoint_cid.is_some())
        || (readback.head.block_count > maximum && readback.head.checkpoint_cid.is_none())
    {
        return Err(ReputationRuntimeError::InvalidGovernanceAcknowledgement);
    }

    validate_governance_dag_chain_v1(
        &readback.inclusion_path,
        Some(readback.head.head_block_cid.as_slice()),
    )
    .map_err(|_| ReputationRuntimeError::InvalidGovernanceAcknowledgement)?;
    let first = readback
        .inclusion_path
        .first()
        .ok_or(ReputationRuntimeError::InvalidGovernanceAcknowledgement)?;
    let tip = readback
        .inclusion_path
        .last()
        .ok_or(ReputationRuntimeError::InvalidGovernanceAcknowledgement)?;
    if tip.sequence.checked_add(1) != Some(readback.head.block_count)
        || readback.head.generated_at < tip.timestamp
        || readback.inclusion_path.iter().any(|block| {
            block.publisher_peer_id != policy.governance_publisher_peer_id
                || block.node.publisher_peer_id != policy.governance_publisher_peer_id
                || block.block_signature.public_key != policy.governance_publisher_public_key
                || block.node.publisher_signature.public_key
                    != policy.governance_publisher_public_key
        })
    {
        return Err(ReputationRuntimeError::InvalidGovernanceAcknowledgement);
    }
    if readback.head.block_count > maximum
        && first.sequence == readback.head.block_count - maximum
        && readback.head.checkpoint_cid.as_deref() != Some(first.block_cid.as_slice())
    {
        return Err(ReputationRuntimeError::InvalidGovernanceAcknowledgement);
    }
    Ok((first, tip))
}

fn governance_acknowledgement_from_readback(
    policy: &ReputationPublicationPolicyV1,
    sequence: u64,
    material_digest: [u8; 32],
    expected_signed_result_digest: [u8; 32],
    signed_result: &SignedReputationSnapshotV1,
    readback: &ReputationGovernanceDagReadbackV1,
    previous_readback: Option<&ReputationGovernanceDagReadbackV1>,
) -> Result<(ReputationGovernanceDagAcknowledgementV1, usize), ReputationRuntimeError> {
    if sequence == 0
        || material_digest == [0; 32]
        || expected_signed_result_digest == [0; 32]
        || signed_result_digest(signed_result).ok() != Some(expected_signed_result_digest)
    {
        return Err(ReputationRuntimeError::InvalidGovernanceAcknowledgement);
    }
    let (first, _) = validate_governance_readback_envelope(policy, readback)?;
    if let Some(previous_readback) = previous_readback {
        let (_, previous_tip) = validate_governance_readback_envelope(policy, previous_readback)?;
        if first.prev_block_cid.as_deref() != Some(previous_tip.block_cid.as_slice())
            || first.node.prev_cid.as_deref() != Some(previous_tip.node.node_cid.as_slice())
            || previous_tip.sequence.checked_add(1) != Some(first.sequence)
            || first.timestamp < previous_tip.timestamp
            || first.node.timestamp < previous_tip.node.timestamp
            || first.timestamp < previous_readback.head.generated_at
            || first.node.timestamp < previous_readback.head.generated_at
            || readback.head.block_count <= previous_readback.head.block_count
            || readback.head.generated_at < previous_readback.head.generated_at
        {
            return Err(ReputationRuntimeError::InvalidGovernanceAcknowledgement);
        }
    }

    let target_payload = GovernanceLogPayloadV1::SignedReputationSnapshot(signed_result.clone());
    let mut target_index = None;
    for (index, block) in readback.inclusion_path.iter().enumerate() {
        if block.node.payload == target_payload {
            if target_index.replace(index).is_some() {
                return Err(ReputationRuntimeError::InvalidGovernanceAcknowledgement);
            }
        }
    }
    let target_index =
        target_index.ok_or(ReputationRuntimeError::InvalidGovernanceAcknowledgement)?;
    let block = &readback.inclusion_path[target_index];
    if block.node.timestamp < signed_result.snapshot.generated_at_unix
        || block.timestamp < signed_result.snapshot.generated_at_unix
    {
        return Err(ReputationRuntimeError::InvalidGovernanceAcknowledgement);
    }
    let acknowledgement = ReputationGovernanceDagAcknowledgementV1 {
        version: REPUTATION_GOVERNANCE_DAG_ACKNOWLEDGEMENT_VERSION_V1,
        sequence,
        material_digest,
        signed_result_digest: expected_signed_result_digest,
        dag_block_sequence: block.sequence,
        dag_block_cid: exact_32(&block.block_cid)
            .ok_or(ReputationRuntimeError::InvalidGovernanceAcknowledgement)?,
        dag_node_cid: exact_32(&block.node.node_cid)
            .ok_or(ReputationRuntimeError::InvalidGovernanceAcknowledgement)?,
        published_at_unix: block.timestamp,
        publisher_key_digest: policy.governance_publisher_key_digest,
    };
    acknowledgement.validate()?;
    Ok((acknowledgement, target_index))
}

fn decode_publication_checkpoint(
    bytes: &[u8],
    policy: &ReputationPublicationPolicyV1,
    policy_digest: [u8; 32],
    trust_policy: &ReputationSnapshotTrustPolicyV1,
) -> Result<ReputationPublicationCheckpointV1, ReputationRuntimeError> {
    let checkpoint: ReputationPublicationCheckpointV1 =
        decode_runtime_checkpoint(bytes, policy.checkpoint_max_bytes)?;
    validate_publication_checkpoint(&checkpoint, policy, policy_digest, trust_policy)?;
    Ok(checkpoint)
}

fn validate_publication_checkpoint(
    checkpoint: &ReputationPublicationCheckpointV1,
    policy: &ReputationPublicationPolicyV1,
    policy_digest: [u8; 32],
    trust_policy: &ReputationSnapshotTrustPolicyV1,
) -> Result<(), ReputationRuntimeError> {
    if trust_policy.canonical_digest().ok() != Some(policy.trust_policy_digest)
        || checkpoint.version != REPUTATION_PUBLICATION_CHECKPOINT_VERSION_V1
        || checkpoint.policy_digest != policy_digest
        || checkpoint.committed_snapshots.len() != checkpoint.committed_governance_readbacks.len()
        || checkpoint.committed_snapshots.len() != checkpoint.committed_read.events.len()
        || checkpoint.committed_snapshots.len() > REPUTATION_COMMITTED_READ_MAX_EVENTS_V1
        || checkpoint.committed_read.latest.as_ref() != checkpoint.committed_snapshots.last()
    {
        return Err(ReputationRuntimeError::InvalidCheckpoint);
    }
    checkpoint.committed_read.validate(policy_digest)?;
    let mut retained_snapshot_ids = BTreeSet::new();
    let mut previous_readback = None;
    for ((committed, governance_readback), event) in checkpoint
        .committed_snapshots
        .iter()
        .zip(&checkpoint.committed_governance_readbacks)
        .zip(&checkpoint.committed_read.events)
    {
        let readback = committed.validate(
            policy,
            trust_policy,
            governance_readback,
            previous_readback.as_ref(),
        )?;
        if !retained_snapshot_ids.insert(committed.signed_result.snapshot.snapshot_id) {
            return Err(ReputationRuntimeError::InvalidCheckpoint);
        }
        let expected_event = ReputationSnapshotEventV1::from_snapshot(
            event.sequence,
            &committed.signed_result.snapshot,
        )
        .map_err(|_| ReputationRuntimeError::InvalidCheckpoint)?;
        if event != &expected_event {
            return Err(ReputationRuntimeError::InvalidCheckpoint);
        }
        previous_readback = Some(readback);
    }
    if let Some(pending) = &checkpoint.pending {
        verify_persisted_signed_result(&pending.signed_result, trust_policy)?;
        if pending.sequence == 0
            || pending.material_digest == [0; 32]
            || pending.signed_result_digest == [0; 32]
            || pending.signed_result.policy_digest != policy.trust_policy_digest
            || signed_result_digest(&pending.signed_result)? != pending.signed_result_digest
            || retained_snapshot_ids.contains(&pending.signed_result.snapshot.snapshot_id)
        {
            return Err(ReputationRuntimeError::InvalidCheckpoint);
        }
        match checkpoint.committed_read.latest.as_ref() {
            Some(latest)
                if pending.signed_result.snapshot.previous_snapshot_id
                    == Some(latest.signed_result.snapshot.snapshot_id)
                    && pending.signed_result.snapshot.generated_at_unix
                        > latest.signed_result.snapshot.generated_at_unix => {}
            None if pending
                .signed_result
                .snapshot
                .previous_snapshot_id
                .is_none() => {}
            _ => return Err(ReputationRuntimeError::InvalidCheckpoint),
        }
        match (
            pending.governance_acknowledgement,
            pending.governance_readback.as_ref(),
        ) {
            (None, None) => {}
            (Some(acknowledgement), Some(readback)) => {
                let readback = readback
                    .reconstruct_readback(&pending.signed_result)
                    .map_err(|_| ReputationRuntimeError::InvalidCheckpoint)?;
                let (expected_acknowledgement, _) = governance_acknowledgement_from_readback(
                    policy,
                    pending.sequence,
                    pending.material_digest,
                    pending.signed_result_digest,
                    &pending.signed_result,
                    &readback,
                    previous_readback.as_ref(),
                )
                .map_err(|_| ReputationRuntimeError::InvalidCheckpoint)?;
                if acknowledgement != expected_acknowledgement {
                    return Err(ReputationRuntimeError::InvalidCheckpoint);
                }
            }
            _ => {
                return Err(ReputationRuntimeError::InvalidCheckpoint);
            }
        }
    }
    Ok(())
}

/// One supervised production tick across committed ingest and external publication.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReputationRuntimeTickOutcomeV1 {
    /// Exact-anchor finalized ingest outcome.
    pub finalized: ReputationFinalizedPollOutcomeV1,
    /// External signing/publication outcome, when the target became complete.
    pub publication: Option<ReputationPublicationOutcomeV1>,
    /// Native journal transaction-delivery outcome.
    pub journal_delivery: Option<ReputationJournalDeliveryTickOutcomeV1>,
    /// True only after both projector and Governance DAG acknowledgements are durable.
    pub ready: bool,
}

/// Payload-free health and readiness projection for the combined runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReputationRuntimeStatusV1 {
    /// Finalized-query supervisor health.
    pub finalized: ReputationFinalizedRuntimeStatusV1,
    /// External signer and Governance DAG reconciliation status.
    pub publication: ReputationPublicationStatusV1,
    /// Whether the projector durably acknowledged the exact signed result.
    pub material_acknowledged: bool,
    /// Native journal delivery status; absence is fail-closed.
    pub journal_delivery: Option<ReputationJournalDeliveryRuntimeStatusV1>,
    /// True only after all committed sources and both publication acknowledgements are durable.
    pub ready: bool,
}

/// Collision-minimizing production supervisor assembled without Torii/config wiring.
#[derive(Debug)]
pub struct ReputationRuntimeSupervisorV1 {
    projector: Arc<ReputationIngestService>,
    finalized: ReputationCommittedProjectorRuntimeV1,
    publication: ReputationPublicationReconcilerV1,
    journal_delivery: Option<ReputationJournalDeliveryWorkerV1>,
    target_height: u64,
}

impl ReputationRuntimeSupervisorV1 {
    /// Assemble the exact projector/query/publication runtime.
    ///
    /// # Errors
    ///
    /// Rejects components that do not share the identical projector instance.
    pub fn new(
        projector: Arc<ReputationIngestService>,
        finalized: ReputationCommittedProjectorRuntimeV1,
        publication: ReputationPublicationReconcilerV1,
    ) -> Result<Self, ReputationRuntimeError> {
        if !Arc::ptr_eq(&projector, &finalized.projector)
            || !Arc::ptr_eq(&projector, &publication.projector)
        {
            return Err(ReputationRuntimeError::RuntimeBindingMismatch);
        }
        let target_height = finalized.policy.window_end_height;
        Ok(Self {
            projector,
            finalized,
            publication,
            journal_delivery: None,
            target_height,
        })
    }

    /// Attach the required native journal transaction-delivery worker.
    ///
    /// # Errors
    ///
    /// Rejects a worker that uses another finalized-query instance.
    pub fn with_journal_delivery(
        mut self,
        journal_delivery: ReputationJournalDeliveryWorkerV1,
    ) -> Result<Self, ReputationRuntimeError> {
        if !Arc::ptr_eq(&self.finalized.query, &journal_delivery.query) {
            return Err(ReputationRuntimeError::RuntimeBindingMismatch);
        }
        self.journal_delivery = Some(journal_delivery);
        Ok(self)
    }

    /// Return the concrete callback injected into the PoR terminal owner.
    #[must_use]
    pub fn por_journal_producer(&self) -> Option<PorReputationJournalProducerV1> {
        self.journal_delivery
            .as_ref()
            .map(ReputationJournalDeliveryWorkerV1::por_producer)
    }

    /// Return the callback injected into an authenticated stream-token owner.
    ///
    /// The callback accepts only a complete externally sequenced typed outcome;
    /// it does not expose the retired process-local sequence allocator.
    #[must_use]
    pub fn stream_token_journal_producer(&self) -> Option<StreamTokenReputationJournalProducerV1> {
        self.journal_delivery
            .as_ref()
            .map(ReputationJournalDeliveryWorkerV1::stream_token_producer)
    }

    /// Revalidate every active deployment-owned dependency without advancing
    /// finalized, delivery, or publication state.
    ///
    /// # Errors
    ///
    /// Returns a fail-closed binding error for missing, stale, test-marked, or
    /// substituted active dependencies.
    pub fn check_external_bindings(&self) -> Result<(), ReputationRuntimeError> {
        self.finalized.ensure_query_binding()?;
        self.publication.check_readiness()?;
        self.journal_delivery
            .as_ref()
            .ok_or(ReputationRuntimeError::RuntimeBindingMismatch)?
            .ensure_bindings()
    }

    /// Execute one supervisor-owned deterministic reconciliation tick.
    ///
    /// Deployment wiring schedules this method with bounded backoff and
    /// shutdown handling. The method itself performs no sleeps.
    ///
    /// # Errors
    ///
    /// Propagates finalized query, projector, external delivery, Governance
    /// readback, or persistence failures.
    pub fn reconcile_once(&self) -> Result<ReputationRuntimeTickOutcomeV1, ReputationRuntimeError> {
        // Probe both independent halves before propagating either failure. This
        // keeps finalized ingest making progress during signer/DAG outages
        // while ensuring every tick still observes all external dependencies.
        let finalized = self.finalized.reconcile_once();
        let publication_ready = self.publication.check_readiness();
        let journal_delivery = self
            .journal_delivery
            .as_ref()
            .map(ReputationJournalDeliveryWorkerV1::reconcile_once)
            .transpose();
        let finalized = finalized?;
        publication_ready?;
        let journal_delivery = journal_delivery?;
        let publication = if projector_ready_at(&self.projector, self.target_height)? {
            self.projector.enqueue_unsigned_signing_material()?;
            Some(self.publication.reconcile_once()?)
        } else {
            None
        };
        let ready = self.status()?.ready;
        Ok(ReputationRuntimeTickOutcomeV1 {
            finalized,
            publication,
            journal_delivery,
            ready,
        })
    }

    /// Return payload-free runtime health and readiness without performing work.
    ///
    /// # Errors
    ///
    /// Returns a projector, durable-state, or runtime-lock error.
    pub fn status(&self) -> Result<ReputationRuntimeStatusV1, ReputationRuntimeError> {
        let finalized = self.finalized.status()?;
        let publication = self.publication.status()?;
        let projector = self.projector.status()?;
        let journal_delivery = self
            .journal_delivery
            .as_ref()
            .map(ReputationJournalDeliveryWorkerV1::status)
            .transpose()?;
        let material_acknowledged = projector.material_acknowledged;
        let ready = projector
            .latest_finalized
            .is_some_and(|identity| identity.height == self.target_height)
            && projector.missing_sources.is_empty()
            && material_acknowledged
            && finalized.ready
            && publication.complete
            && journal_delivery.is_some_and(|status| status.ready);
        Ok(ReputationRuntimeStatusV1 {
            finalized,
            publication,
            material_acknowledged,
            journal_delivery,
            ready,
        })
    }

    /// Return the payload-free committed projector status used by deployment
    /// readiness and metrics adapters.
    ///
    /// # Errors
    ///
    /// Returns a durable-state or runtime-lock error.
    pub fn ingest_status(&self) -> Result<super::ReputationIngestStatusV1, ReputationRuntimeError> {
        self.projector.status().map_err(Into::into)
    }

    /// Return the committed projector's payload-free counters.
    #[must_use]
    pub fn ingest_metrics(&self) -> super::ReputationIngestMetricsSnapshot {
        self.projector.metrics()
    }

    /// Return monotonic payload-free native journal-delivery counters.
    ///
    /// # Errors
    ///
    /// Returns a runtime-lock error. Absence means the required worker was not
    /// attached and therefore the supervisor cannot report ready.
    pub fn journal_delivery_metrics(
        &self,
    ) -> Result<Option<ReputationJournalDeliveryMetricsV1>, ReputationRuntimeError> {
        self.journal_delivery
            .as_ref()
            .map(ReputationJournalDeliveryWorkerV1::metrics)
            .transpose()
    }

    /// Return an exact clone of the durable authoritative read projection.
    ///
    /// # Errors
    ///
    /// Returns a durable-state or runtime-lock error.
    pub fn committed_read_projection(
        &self,
    ) -> Result<ReputationCommittedReadProjectionV1, ReputationRuntimeError> {
        self.publication.committed_read_projection()
    }

    /// Return one exact retained authoritative snapshot by its identifier.
    pub fn committed_snapshot_by_id(
        &self,
        snapshot_id: [u8; 16],
    ) -> Result<Option<ReputationSnapshotV1>, ReputationRuntimeError> {
        self.publication.committed_snapshot_by_id(snapshot_id)
    }

    /// Return only the retained committed-event suffix after `sequence`.
    pub fn committed_events_after(
        &self,
        sequence: u64,
    ) -> Result<Vec<ReputationSnapshotEventV1>, ReputationRuntimeError> {
        self.publication.committed_events_after(sequence)
    }
}

impl ReputationCommittedReadApiV1 for ReputationRuntimeSupervisorV1 {
    fn committed_read_projection(
        &self,
    ) -> Result<ReputationCommittedReadProjectionV1, ReputationRuntimeError> {
        self.publication.committed_read_projection()
    }

    fn committed_snapshot_by_id(
        &self,
        snapshot_id: [u8; 16],
    ) -> Result<Option<ReputationSnapshotV1>, ReputationRuntimeError> {
        self.publication.committed_snapshot_by_id(snapshot_id)
    }

    fn committed_events_after(
        &self,
        sequence: u64,
    ) -> Result<Vec<ReputationSnapshotEventV1>, ReputationRuntimeError> {
        self.publication.committed_events_after(sequence)
    }
}

/// Fail-closed runtime, producer, or reconciliation error.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum ReputationRuntimeError {
    /// The runtime policy or one of its hard resource bounds is invalid.
    #[error("reputation runtime policy is invalid")]
    InvalidRuntimePolicy,
    /// A constructed component does not match the pinned production contract.
    #[error("reputation runtime binding does not match policy")]
    RuntimeBindingMismatch,
    /// An injected dependency changed identity after construction.
    #[error("reputation runtime dependency identity changed")]
    RuntimeBindingChanged,
    /// A provider returned a zero or otherwise malformed public qualification.
    #[error("reputation runtime provider qualification is invalid")]
    InvalidProviderQualification,
    /// The external journal checkpoint record is malformed or substituted.
    #[error("reputation journal sealed checkpoint is invalid")]
    InvalidSealedCheckpoint,
    /// Local journal state is missing from or older than the admitted recovery suffix.
    #[error("reputation journal checkpoint rollback was detected")]
    JournalCheckpointRollback,
    /// Local and externally sealed journal checkpoint identities conflict.
    #[error("reputation journal checkpoint fork was detected")]
    JournalCheckpointFork,
    /// The externally sealed journal checkpoint authority is missing its head.
    #[error("reputation journal sealed checkpoint head is missing")]
    JournalCheckpointSealMissing,
    /// The externally sealed journal checkpoint provider is unavailable.
    #[error("reputation journal sealed checkpoint provider is unavailable")]
    JournalCheckpointSealUnavailable,
    /// The externally sealed journal checkpoint provider rejected the request.
    #[error("reputation journal sealed checkpoint provider rejected the request")]
    JournalCheckpointSealRejected,
    /// A sealed compare-and-swap may have committed and the runtime is poisoned.
    #[error("reputation journal sealed checkpoint outcome is ambiguous")]
    JournalCheckpointSealAmbiguous,
    /// Local cache persistence failed after the sealed head committed.
    #[error("reputation journal local checkpoint cache failed after external sealing")]
    JournalCheckpointLocalCacheFailed,
    /// A finalized anchor is inert or carries an invalid timestamp.
    #[error("reputation finalized anchor is invalid")]
    InvalidFinalizedAnchor,
    /// A query returned another chain.
    #[error("reputation finalized query returned another chain")]
    ChainIdMismatch,
    /// A query violated the at-or-before governed release target.
    #[error("reputation finalized query returned an anchor past the release target")]
    FinalizedAnchorPastTarget,
    /// Finalized height or timestamp moved backward.
    #[error("reputation finalized query rolled back")]
    FinalizedRollback,
    /// A finalized height was returned with a conflicting hash or timestamp.
    #[error("reputation finalized query forked")]
    FinalizedFork,
    /// A typed native query page is malformed or anchored incorrectly.
    #[error("reputation finalized query page is invalid")]
    InvalidQueryPage,
    /// A query continuation is empty, repeated, skipped, or inconsistent.
    #[error("reputation finalized query continuation is invalid")]
    InvalidQueryContinuation,
    /// The configured page budget was exhausted before every source completed.
    #[error("reputation finalized query resource bound was exhausted")]
    QueryResourceExhausted,
    /// The projector did not return one row for every physical feed.
    #[error("reputation committed cursor inventory is invalid")]
    InvalidCursorInventory,
    /// An external payload-free failure receipt is inert.
    #[error("reputation external failure receipt is invalid")]
    InvalidExternalReceipt,
    /// A journal producer scan bound is invalid.
    #[error("reputation journal scan limit is invalid")]
    InvalidScanLimit,
    /// A native PoR or stream-token journal entry is invalid.
    #[error("reputation journal producer entry is invalid")]
    InvalidJournalEntry,
    /// The exact finalized recorder-policy record is malformed or time-invalid.
    #[error("reputation journal authority policy is invalid")]
    InvalidAuthorityPolicy,
    /// Recorder-policy activation history skipped, rolled back, or equivocated.
    #[error("reputation journal authority policy lineage is invalid")]
    AuthorityPolicyLineage,
    /// One policy digest was returned with conflicting activation metadata.
    #[error("reputation journal authority policy record conflicts")]
    AuthorityPolicyRecordConflict,
    /// One native source id was presented with conflicting canonical material.
    #[error("reputation journal producer source conflicts with retained material")]
    JournalSourceConflict,
    /// Concurrent durable mutations exhausted the bounded source-replay retry.
    #[error("reputation journal source replay race retry budget is exhausted")]
    JournalReplayRaceExhausted,
    /// The in-memory durable-mutation generation cannot advance.
    #[error("reputation journal durable mutation generation is exhausted")]
    JournalMutationGenerationExhausted,
    /// A journal event is not retained in the producer outbox.
    #[error("reputation journal producer event is unknown")]
    UnknownJournalEvent,
    /// A source observation is newer than the exact finalized policy view.
    #[error("reputation journal source observation is not finalized")]
    JournalSourceNotFinalized,
    /// A journal delivery transition is unsafe from the current crash state.
    #[error("reputation journal producer transition is invalid")]
    InvalidJournalTransition,
    /// A later finalized absence was not proven.
    #[error("reputation journal finalized absence is not proven")]
    FinalizedAbsenceNotProven,
    /// A journal append exhausted its governed retry budget.
    #[error("reputation journal producer retry budget is exhausted")]
    JournalRetryExhausted,
    /// The local journal sequence cannot advance.
    #[error("reputation journal producer sequence is exhausted")]
    JournalSequenceExhausted,
    /// Pending, completed, dead-letter, or checkpoint capacity is exhausted.
    #[error("reputation journal producer resource bound is exhausted")]
    JournalResourceExhausted,
    /// A finalized journal acknowledgement conflicts with its tombstone.
    #[error("reputation journal committed acknowledgement conflicts")]
    JournalAcknowledgementConflict,
    /// The runtime submitter has no identity matching the governed recorder.
    #[error("reputation journal submitter authority does not match policy")]
    JournalSubmitterAuthorityMismatch,
    /// Threshold result differs from the exact projector material.
    #[error("reputation threshold result does not bind projector material")]
    PublicationMaterialMismatch,
    /// The external threshold result is structurally or cryptographically invalid.
    #[error("reputation threshold result is invalid")]
    InvalidThresholdResult,
    /// Governance readback is invalid, forged, or from the wrong publisher.
    #[error("reputation Governance DAG acknowledgement is invalid")]
    InvalidGovernanceAcknowledgement,
    /// A Governance DAG inclusion readback exceeds the hard V1 path bound.
    #[error("reputation Governance DAG inclusion path has {found} blocks; maximum is {maximum}")]
    GovernanceReadbackPathTooLong {
        /// Observed inclusion-path block count.
        found: usize,
        /// Hard maximum accepted by this runtime.
        maximum: usize,
    },
    /// Publication durable state conflicts with projector/external state.
    #[error("reputation publication checkpoint conflicts with reconciliation state")]
    PublicationCheckpointConflict,
    /// Canonical Norito encoding failed.
    #[error("reputation runtime canonical encoding failed")]
    CanonicalEncoding,
    /// A durable checkpoint is malformed, noncanonical, or inconsistent.
    #[error("reputation runtime checkpoint is invalid")]
    InvalidCheckpoint,
    /// Irreducible durable state exceeds its hard byte ceiling after replay compaction.
    #[error("reputation runtime checkpoint exceeds its byte ceiling")]
    CheckpointTooLarge,
    /// Durable state is unsafe or inaccessible.
    #[error("reputation runtime checkpoint I/O failed")]
    CheckpointIo,
    /// Another writer owns the durable checkpoint.
    #[error("reputation runtime checkpoint writer is busy")]
    CheckpointBusy,
    /// Durable state changed concurrently.
    #[error("reputation runtime checkpoint changed concurrently")]
    CheckpointStale,
    /// Rename may be visible while parent-directory durability is uncertain.
    #[error("reputation runtime checkpoint durability is uncertain")]
    CheckpointDurabilityUncertain,
    /// An in-process runtime mutex or writer registry was poisoned.
    #[error("reputation runtime is poisoned")]
    RuntimePoisoned,
    /// The deterministic projector rejected the operation.
    #[error(transparent)]
    Projector(#[from] ReputationIngestError),
    /// An injected dependency returned a payload-free failure.
    #[error(transparent)]
    External(#[from] ReputationExternalFailureV1),
}

impl ReputationRuntimeError {
    fn external_receipt(&self) -> Option<[u8; 32]> {
        match self {
            Self::External(failure) => Some(failure.receipt()),
            _ => None,
        }
    }
}

impl From<CheckpointStoreError> for ReputationRuntimeError {
    fn from(error: CheckpointStoreError) -> Self {
        match error {
            CheckpointStoreError::Io => Self::CheckpointIo,
            CheckpointStoreError::TooLarge => Self::CheckpointTooLarge,
            CheckpointStoreError::Busy => Self::CheckpointBusy,
            CheckpointStoreError::Stale => Self::CheckpointStale,
            CheckpointStoreError::DurabilityUncertain => Self::CheckpointDurabilityUncertain,
            CheckpointStoreError::RuntimePoisoned => Self::RuntimePoisoned,
        }
    }
}

fn validate_runtime_handle(handle: String) -> Result<String, ReputationRuntimeError> {
    validate_production_runtime_handle(&handle)
        .map_err(|_| ReputationRuntimeError::InvalidRuntimePolicy)?;
    Ok(handle)
}

fn qualify_runtime_provider<P: ReputationRuntimeProviderV1 + ?Sized>(
    expected_handle: &str,
    expected_qualification: ReputationRuntimeProviderQualificationV1,
    provider: &P,
) -> Result<(), ReputationRuntimeError> {
    validate_runtime_handle(expected_handle.to_owned())?;
    if !expected_qualification.is_valid()
        || expected_qualification.revision()
            != REPUTATION_RUNTIME_PROVIDER_QUALIFICATION_REVISION_V1
    {
        return Err(ReputationRuntimeError::InvalidRuntimePolicy);
    }
    if validate_runtime_handle(provider.handle().to_owned()).is_err()
        || provider.handle() != expected_handle
    {
        return Err(ReputationRuntimeError::RuntimeBindingMismatch);
    }
    let qualification = provider.qualification()?;
    if !qualification.is_valid() {
        return Err(ReputationRuntimeError::InvalidProviderQualification);
    }
    if qualification != expected_qualification || provider.handle() != expected_handle {
        return Err(ReputationRuntimeError::RuntimeBindingMismatch);
    }
    Ok(())
}

fn assert_runtime_provider_qualification<P: ReputationRuntimeProviderV1 + ?Sized>(
    expected_handle: &str,
    expected_qualification: ReputationRuntimeProviderQualificationV1,
    provider: &P,
) -> Result<(), ReputationRuntimeError> {
    if provider.handle() != expected_handle {
        return Err(ReputationRuntimeError::RuntimeBindingChanged);
    }
    let qualification = provider.qualification()?;
    if !qualification.is_valid()
        || qualification != expected_qualification
        || provider.handle() != expected_handle
    {
        return Err(ReputationRuntimeError::RuntimeBindingChanged);
    }
    Ok(())
}

fn decode_runtime_checkpoint<T>(bytes: &[u8], max_bytes: u64) -> Result<T, ReputationRuntimeError>
where
    T: for<'decode> norito::NoritoDeserialize<'decode> + norito::NoritoSerialize,
{
    if bytes.is_empty() || u64::try_from(bytes.len()).unwrap_or(u64::MAX) > max_bytes {
        return Err(ReputationRuntimeError::CheckpointTooLarge);
    }
    norito::core::from_bytes_view(bytes).map_err(|_| ReputationRuntimeError::InvalidCheckpoint)?;
    let limits = runtime_decode_limits(bytes.len())?;
    let value: T = decode_from_bytes_with_limits(bytes, limits)
        .map_err(|_| ReputationRuntimeError::InvalidCheckpoint)?;
    if norito::to_bytes(&value).map_err(|_| ReputationRuntimeError::CanonicalEncoding)? != bytes {
        return Err(ReputationRuntimeError::InvalidCheckpoint);
    }
    Ok(value)
}

fn runtime_decode_limits(encoded_bytes: usize) -> Result<DecodeLimits, ReputationRuntimeError> {
    if encoded_bytes == 0 {
        return Err(ReputationRuntimeError::InvalidCheckpoint);
    }
    let elements = encoded_bytes
        .checked_mul(RUNTIME_CHECKPOINT_ELEMENT_AMPLIFICATION_LIMIT)
        .ok_or(ReputationRuntimeError::CheckpointTooLarge)?;
    let allocations = encoded_bytes
        .checked_mul(RUNTIME_CHECKPOINT_ALLOCATION_AMPLIFICATION_LIMIT)
        .and_then(|value| value.checked_add(RUNTIME_CHECKPOINT_ALLOCATION_FIXED_OVERHEAD_BYTES))
        .ok_or(ReputationRuntimeError::CheckpointTooLarge)?;
    Ok(DecodeLimits::new(
        encoded_bytes,
        encoded_bytes,
        elements,
        allocations,
        RUNTIME_CHECKPOINT_MAX_NESTING_DEPTH,
    ))
}

fn journal_checkpoint_digest(bytes: &[u8]) -> Result<[u8; 32], ReputationRuntimeError> {
    if bytes.is_empty() {
        return Err(ReputationRuntimeError::InvalidSealedCheckpoint);
    }
    domain_digest(REPUTATION_JOURNAL_CHECKPOINT_DIGEST_DOMAIN_V1, bytes)
}

fn journal_sealed_checkpoint_revision(
    record: &ReputationJournalSealedCheckpointRecordV1,
) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(REPUTATION_JOURNAL_SEALED_CHECKPOINT_REVISION_DOMAIN_V1);
    hasher.update(&[record.version]);
    hasher.update(&record.checkpoint_sequence.to_le_bytes());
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

fn journal_sealed_checkpoint_max_bytes(
    checkpoint_max_bytes: u64,
) -> Result<u64, ReputationRuntimeError> {
    checkpoint_max_bytes
        .checked_add(REPUTATION_JOURNAL_SEALED_CHECKPOINT_MAX_OVERHEAD_BYTES_V1)
        .ok_or(ReputationRuntimeError::CheckpointTooLarge)
}

fn hash_canonical<T: norito::NoritoSerialize>(
    domain: &'static [u8],
    value: &T,
) -> Result<[u8; 32], ReputationRuntimeError> {
    let bytes = norito::to_bytes(value).map_err(|_| ReputationRuntimeError::CanonicalEncoding)?;
    domain_digest(domain, &bytes)
}

fn domain_digest(domain: &'static [u8], bytes: &[u8]) -> Result<[u8; 32], ReputationRuntimeError> {
    let len = u64::try_from(bytes.len()).map_err(|_| ReputationRuntimeError::CanonicalEncoding)?;
    let mut hasher = blake3::Hasher::new();
    hasher.update(domain);
    hasher.update(&len.to_le_bytes());
    hasher.update(bytes);
    Ok(*hasher.finalize().as_bytes())
}

fn exact_32(bytes: &[u8]) -> Option<[u8; 32]> {
    <[u8; 32]>::try_from(bytes).ok()
}

fn valid_ed25519_verifying_key(bytes: [u8; 32]) -> bool {
    iroha_crypto::ed25519_parse_public_key(&bytes).is_ok()
}

#[cfg(test)]
mod tests;
