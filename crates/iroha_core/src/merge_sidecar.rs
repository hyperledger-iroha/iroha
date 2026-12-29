//! Bounded, authenticated transfer of certified merge-ledger sidecars.
//!
//! Global blocks carry only a compact [`CertifiedMergeLedgerReference`].  A
//! validator that does not yet have the referenced full entry asks one of the
//! exact merge-QC signers for it.  Transfer sessions are deliberately
//! byte-ephemeral: semantic stream floors, cursors, and pending identities are
//! crash-safe, while incomplete payload bytes remain in memory. Only a
//! completely reassembled, canonical, reference-matching entry may be handed
//! to Kura's atomic pending-sidecar store.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    num::{NonZeroU64, NonZeroUsize},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    block::{BlockHeader, CertifiedMergeLedgerReference, consensus_v2::MAX_VALIDATORS_PER_HEIGHT},
    consensus::VALIDATOR_SET_HASH_VERSION_V1,
    merge::{MAX_MERGE_LEDGER_ENTRY_BYTES, MergeLedgerEntry},
    peer::PeerId,
};
#[cfg(test)]
use iroha_p2p::network::{NetworkReplyFlushAckTestFixture, NetworkReplyRouteTestFixture};
use iroha_p2p::{
    Post, Priority,
    network::{
        NetworkReplyFlushIdentity, NetworkReplyRoute, NetworkReplyRouteSourceUpdate,
        NetworkReplyRoutes, NetworkReplySourceKey,
        message::{ClassifyTopic as _, Topic},
    },
};
use norito::codec::{Decode, Encode};
use thiserror::Error;

#[cfg(test)]
use crate::sumeragi::v2_core::{
    production_reliable_flush_trace_refines_outbound_ownership_kernel,
    production_reliable_flush_two_phase_link_kernel,
};
use crate::{
    merge::MergeLedgerCandidate,
    sumeragi::{
        v2_core::{
            CanonicalIdentityProjection, IDENTITY_DOMAIN_PAYLOAD, IDENTITY_DOMAIN_PEER,
            IDENTITY_DOMAIN_PROCESS_LOCAL, IDENTITY_KIND_MERGE_ENTRY,
            IDENTITY_KIND_NETWORK_RESPONSE, IDENTITY_KIND_PEER, IDENTITY_KIND_REFERENCE_DIGEST,
            IDENTITY_KIND_REPLY_DELIVERY_ROUTE, IDENTITY_KIND_REPLY_PAYLOAD,
            IDENTITY_KIND_REPLY_SOURCE_KEY, IDENTITY_KIND_REPLY_WRITER_OCCURRENCE,
            IDENTITY_KIND_SIDECAR_CHUNK, IDENTITY_KIND_SIDECAR_PAYLOAD,
            IDENTITY_KIND_SIDECAR_REQUEST, IDENTITY_KIND_SIDECAR_RESPONSE,
            IDENTITY_KIND_SIDECAR_SHARED_TRANSFER_STATE, IDENTITY_KIND_SIDECAR_SIBLING_STATE,
            IDENTITY_KIND_SIDECAR_TARGET_GATE_STATE, IDENTITY_KIND_SIDECAR_TARGET_OUTBOUND_STATE,
            ProductionReliableFlushApplicationProjection, ProductionReliableFlushTraceProjection,
            check_production_reliable_flush_application_transition,
            check_production_reliable_flush_link_transition,
            check_production_reliable_flush_worker_transition,
        },
        v2_lane_work::DurableMergeSidecarRolloverAuthority,
    },
};

/// Current certified merge-sidecar transfer protocol version.
pub const CERTIFIED_MERGE_SIDECAR_VERSION_V1: u8 = 1;
/// Maximum payload carried by one sidecar chunk.
pub const MAX_CERTIFIED_MERGE_CHUNK_BYTES: usize = 64 * 1024;
/// Maximum chunks required by a protocol-sized full entry.
pub const MAX_CERTIFIED_MERGE_CHUNKS: usize =
    MAX_MERGE_LEDGER_ENTRY_BYTES.div_ceil(MAX_CERTIFIED_MERGE_CHUNK_BYTES);

/// Durable requester-issued incarnation of one semantic request stream.
///
/// Epochs are globally monotonic at one requester and are never reused, even
/// across crashes or height rollover. Sequence and cumulative-close values are
/// meaningful only inside the exact `(requester, responder, stream_epoch)`
/// tuple.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Encode, Decode)]
#[repr(transparent)]
pub struct CertifiedMergeSidecarStreamEpochV1(pub NonZeroU64);

impl CertifiedMergeSidecarStreamEpochV1 {
    /// Return the non-zero wire value.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0.get()
    }
}

/// Non-zero occurrence coordinate within one certified merge-sidecar stream.
///
/// Sequence values are meaningful only inside the exact `(requester,
/// responder, service_generation, stream_epoch)` tuple. Cumulative close
/// floors and stream high-water counters remain plain `u64` values because
/// zero represents an empty prefix.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Encode, Decode)]
#[repr(transparent)]
pub struct CertifiedMergeSidecarSemanticSequenceV1(pub NonZeroU64);

impl CertifiedMergeSidecarSemanticSequenceV1 {
    /// Return the non-zero wire value.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0.get()
    }
}

/// Durable responder-owned generation of the bounded sidecar service state.
///
/// A responder advances this global fence only while atomically installing a
/// certified changed roster. Ordinary rehydration requires terminal
/// per-requester state; a durable exact-output handoff or lifecycle restart may
/// instead supersede active responder state after predecessor writers become
/// unreachable. Delayed messages from the prior roster generation can
/// therefore be rejected without retaining an unbounded collection of peer
/// tombstones.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Encode, Decode)]
#[repr(transparent)]
pub struct CertifiedMergeSidecarServiceGenerationV1(pub NonZeroU64);

impl CertifiedMergeSidecarServiceGenerationV1 {
    /// Initial generation used by a fresh responder and an uninformed client.
    pub const INITIAL: Self = Self(NonZeroU64::MIN);

    /// Return the non-zero wire value.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0.get()
    }
}

/// Typed identity of one canonical responder roster.
pub(crate) type MergeSidecarRosterDigest = HashOf<Vec<PeerId>>;

/// Hash a roster after canonical peer ordering and duplicate removal.
///
/// Callers must derive the accompanying capacity from the same unique roster,
/// never from currently connected peers.
pub(crate) fn canonical_merge_sidecar_roster_digest(roster: &[PeerId]) -> MergeSidecarRosterDigest {
    let ordered = roster.iter().cloned().collect::<BTreeSet<_>>();
    HashOf::new(&ordered.into_iter().collect::<Vec<_>>())
}

#[cfg(test)]
fn unbound_test_merge_sidecar_roster_digest() -> MergeSidecarRosterDigest {
    HashOf::new(&Vec::<PeerId>::new())
}

const REFERENCE_DIGEST_DOMAIN: &[u8] = b"iroha:merge:sidecar-reference:v1\0";
const REQUEST_ID_DOMAIN: &[u8] = b"iroha:merge:sidecar-request:v1\0";
const CLOSE_ID_DOMAIN: &[u8] = b"iroha:merge:sidecar-close:v1\0";
const SERVICE_GENERATION_HINT_ID_DOMAIN: &[u8] =
    b"iroha:merge:sidecar-service-generation-hint:v1\0";
const SIGNING_CONTEXT_DOMAIN: &[u8] = b"iroha:merge:signing-context:v2\0";

const RESERVED_DECIDED_INBOUND_SESSIONS: usize = 1;
const RESERVED_DECIDED_INBOUND_BYTES: usize = MAX_MERGE_LEDGER_ENTRY_BYTES;
const RESERVED_DECIDED_DEFERRED_BLOCKS: usize = 1;
/// Maximum live semantic-stream working set in either requester direction.
///
/// The table is validator-scoped rather than connection-scoped. Requester
/// streams use globally monotonic local epochs; responder tables are compacted
/// only by advancing a durable global service generation for a certified
/// changed roster. Ordinary capacity pressure never advances that fence.
/// Delayed traffic from a prior roster generation is answered statelessly with
/// the current fence and can never recreate an evicted per-peer tombstone.
const MAX_CERTIFIED_MERGE_SEMANTIC_PEERS: usize = MAX_VALIDATORS_PER_HEIGHT;

#[cfg(test)]
const DEFAULT_REPLY_SOURCE_CAPACITY: usize = 8;
const CHUNK_PAYLOAD_DIGEST_DOMAIN: &[u8] = b"iroha:merge-sidecar:chunk-payload:v1";
const RELIABLE_FLUSH_SIBLING_STATE_DIGEST_DOMAIN: &[u8] =
    b"iroha:merge-sidecar:reliable-flush-sibling-state:v1\0";
const RELIABLE_FLUSH_SHARED_TRANSFER_DIGEST_DOMAIN: &[u8] =
    b"iroha:merge-sidecar:reliable-flush-shared-transfer:v1\0";
const RELIABLE_FLUSH_TARGET_GATE_DIGEST_DOMAIN: &[u8] =
    b"iroha:merge-sidecar:reliable-flush-target-gate:v1\0";
const RELIABLE_FLUSH_TARGET_OUTBOUND_DIGEST_DOMAIN: &[u8] =
    b"iroha:merge-sidecar:reliable-flush-target-outbound:v1\0";

const SIGNING_GUARD_VERSION: u8 = 2;
const SIGNING_GUARD_DIR: &str = "merge-signing-guard-v2";
const LEGACY_SIGNING_GUARD_DIRS: &[&str] = &["merge-signing-guard-v1"];
const SIGNING_GUARD_RECORD_EXT: &str = "norito";
const SIGNING_GUARD_TEMP_EXT: &str = "norito.tmp";
const SIGNING_GUARD_HIGH_WATER_FILE: &str = "committed-high-water.norito";
const SIGNING_GUARD_HIGH_WATER_TEMP: &str = "committed-high-water.norito.tmp";
const LIFECYCLE_JOURNAL_VERSION_V3: u8 = 3;
const LIFECYCLE_JOURNAL_DIR: &str = "sumeragi_v2_merge_sidecar_lifecycle_v3";
const LEGACY_LIFECYCLE_JOURNAL_DIRS: &[&str] = &[
    "sumeragi_v2_merge_sidecar_lifecycle_v1",
    "sumeragi_v2_merge_sidecar_lifecycle_v2",
];
const LIFECYCLE_JOURNAL_SLOT_FILES: [&str; 2] = ["state-0.norito", "state-1.norito"];
const LIFECYCLE_JOURNAL_TEMP: &str = "state.norito.tmp";
const LIFECYCLE_ROOT_HIGH_WATER_FILE: &str =
    "sumeragi_v2_merge_sidecar_lifecycle_v3_root_high_water.norito";
const LIFECYCLE_ROOT_HIGH_WATER_TEMP: &str =
    "sumeragi_v2_merge_sidecar_lifecycle_v3_root_high_water.norito.tmp";
const LIFECYCLE_ROOT_HIGH_WATER_MAX_BYTES: usize = 4 * 1024;
const LIFECYCLE_JOURNAL_BASE_BYTES: usize = 64 * 1024;
const LIFECYCLE_JOURNAL_GATE_BYTES: usize = 16 * 1024;
const LIFECYCLE_JOURNAL_STREAM_BYTES: usize = 2 * 1024;
#[cfg(test)]
const MAX_INBOUND_SESSIONS: usize =
    iroha_config::parameters::defaults::sumeragi::V2_MERGE_SIDECAR_INBOUND_SESSION_CAPACITY.get();
#[cfg(test)]
const MAX_INBOUND_SESSIONS_PER_PEER: usize =
    iroha_config::parameters::defaults::sumeragi::V2_MERGE_SIDECAR_INBOUND_SESSIONS_PER_PEER.get();
#[cfg(test)]
const MAX_OUTBOUND_SESSIONS_PER_SOURCE: usize =
    iroha_config::parameters::defaults::sumeragi::V2_MERGE_SIDECAR_OUTBOUND_SESSIONS_PER_SOURCE
        .get();
#[cfg(test)]
const MAX_OUTBOUND_BYTES_PER_SOURCE: usize =
    iroha_config::parameters::defaults::sumeragi::V2_MERGE_SIDECAR_OUTBOUND_BYTES_PER_SOURCE.get();
#[cfg(test)]
const MAX_SERVER_REQUEST_GATES_PER_SOURCE: usize =
    iroha_config::parameters::defaults::sumeragi::V2_MERGE_SIDECAR_SERVER_REQUEST_GATES_PER_SOURCE
        .get();
#[cfg(test)]
const REQUEST_TIMEOUT: Duration =
    iroha_config::parameters::defaults::sumeragi::V2_MERGE_SIDECAR_REQUEST_TIMEOUT;
#[cfg(test)]
const MAX_SIGNING_GUARD_RECORDS: usize =
    iroha_config::parameters::defaults::sumeragi::V2_MERGE_SIGNING_GUARD_RECORD_CAPACITY.get();
#[cfg(test)]
const MAX_SIGNING_GUARD_RECORD_BYTES: usize =
    iroha_config::parameters::defaults::sumeragi::V2_MERGE_SIGNING_GUARD_RECORD_BYTES.get();
#[cfg(test)]
const MAX_SIGNING_GUARD_TOTAL_BYTES: usize =
    iroha_config::parameters::defaults::sumeragi::V2_MERGE_SIGNING_GUARD_TOTAL_BYTES.get();

/// Fingerprinted runtime geometry for certified merge-sidecar transfer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MergeSidecarLimits {
    inbound_session_capacity: usize,
    inbound_sessions_per_peer: usize,
    inbound_assembly_bytes: usize,
    inbound_assembly_bytes_per_peer: usize,
    deferred_block_capacity: usize,
    future_block_distance: u64,
    request_timeout: Duration,
    outbound_sessions_per_source: usize,
    outbound_bytes_per_source: usize,
    server_request_gates_per_source: usize,
}

impl MergeSidecarLimits {
    /// Construct a geometry which retains disjoint decided and ordinary
    /// full-entry corridors and cannot weaken per-source ownership.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        inbound_session_capacity: NonZeroUsize,
        inbound_sessions_per_peer: NonZeroUsize,
        inbound_assembly_bytes: NonZeroUsize,
        inbound_assembly_bytes_per_peer: NonZeroUsize,
        deferred_block_capacity: NonZeroUsize,
        future_block_distance: NonZeroU64,
        request_timeout: Duration,
        outbound_sessions_per_source: NonZeroUsize,
        outbound_bytes_per_source: NonZeroUsize,
        server_request_gates_per_source: NonZeroUsize,
    ) -> Result<Self, MergeSidecarError> {
        let inbound_session_capacity = inbound_session_capacity.get();
        let inbound_sessions_per_peer = inbound_sessions_per_peer.get();
        let inbound_assembly_bytes = inbound_assembly_bytes.get();
        let inbound_assembly_bytes_per_peer = inbound_assembly_bytes_per_peer.get();
        let deferred_block_capacity = deferred_block_capacity.get();
        let outbound_sessions_per_source = outbound_sessions_per_source.get();
        let outbound_bytes_per_source = outbound_bytes_per_source.get();
        let server_request_gates_per_source = server_request_gates_per_source.get();
        let minimum_inbound_bytes =
            MAX_MERGE_LEDGER_ENTRY_BYTES
                .checked_mul(2)
                .ok_or(MergeSidecarError::Capacity(
                    "merge-sidecar inbound reserved-byte geometry",
                ))?;
        if inbound_session_capacity <= RESERVED_DECIDED_INBOUND_SESSIONS
            || inbound_sessions_per_peer <= RESERVED_DECIDED_INBOUND_SESSIONS
            || inbound_sessions_per_peer > inbound_session_capacity
            || deferred_block_capacity <= RESERVED_DECIDED_DEFERRED_BLOCKS
            || inbound_assembly_bytes < minimum_inbound_bytes
            || inbound_assembly_bytes_per_peer < minimum_inbound_bytes
            || inbound_assembly_bytes_per_peer > inbound_assembly_bytes
            || outbound_bytes_per_source < MAX_MERGE_LEDGER_ENTRY_BYTES
            || server_request_gates_per_source < outbound_sessions_per_source
            || request_timeout.is_zero()
        {
            return Err(MergeSidecarError::Capacity(
                "invalid merge-sidecar runtime geometry",
            ));
        }
        Ok(Self {
            inbound_session_capacity,
            inbound_sessions_per_peer,
            inbound_assembly_bytes,
            inbound_assembly_bytes_per_peer,
            deferred_block_capacity,
            future_block_distance: future_block_distance.get(),
            request_timeout,
            outbound_sessions_per_source,
            outbound_bytes_per_source,
            server_request_gates_per_source,
        })
    }

    #[cfg(test)]
    pub(crate) fn defaults() -> Self {
        use iroha_config::parameters::defaults::sumeragi as defaults;

        Self::new(
            defaults::V2_MERGE_SIDECAR_INBOUND_SESSION_CAPACITY,
            defaults::V2_MERGE_SIDECAR_INBOUND_SESSIONS_PER_PEER,
            defaults::V2_MERGE_SIDECAR_INBOUND_ASSEMBLY_BYTES,
            defaults::V2_MERGE_SIDECAR_INBOUND_ASSEMBLY_BYTES_PER_PEER,
            defaults::V2_MERGE_SIDECAR_DEFERRED_BLOCK_CAPACITY,
            defaults::V2_MERGE_SIDECAR_FUTURE_BLOCK_DISTANCE,
            defaults::V2_MERGE_SIDECAR_REQUEST_TIMEOUT,
            defaults::V2_MERGE_SIDECAR_OUTBOUND_SESSIONS_PER_SOURCE,
            defaults::V2_MERGE_SIDECAR_OUTBOUND_BYTES_PER_SOURCE,
            defaults::V2_MERGE_SIDECAR_SERVER_REQUEST_GATES_PER_SOURCE,
        )
        .expect("default merge-sidecar limits are valid")
    }
}

/// Fingerprinted disk geometry for the durable merge-signing guard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MergeSigningGuardLimits {
    max_records: usize,
    max_record_bytes: usize,
    max_total_bytes: usize,
}

impl MergeSigningGuardLimits {
    /// Construct a journal geometry capable of atomically retaining at least
    /// one protocol-sized candidate decision and its metadata.
    pub(crate) fn new(
        max_records: NonZeroUsize,
        max_record_bytes: NonZeroUsize,
        max_total_bytes: NonZeroUsize,
    ) -> Result<Self, MergeSidecarError> {
        let max_record_bytes = max_record_bytes.get();
        let max_total_bytes = max_total_bytes.get();
        let metadata_headroom =
            iroha_config::parameters::defaults::sumeragi::V2_MERGE_SIGNING_GUARD_METADATA_HEADROOM_BYTES;
        let minimum_record_bytes = MAX_MERGE_LEDGER_ENTRY_BYTES
            .checked_add(metadata_headroom)
            .ok_or(MergeSidecarError::Capacity(
                "merge-signing record byte geometry",
            ))?;
        let minimum_total_bytes =
            max_record_bytes
                .checked_add(metadata_headroom)
                .ok_or(MergeSidecarError::Capacity(
                    "merge-signing aggregate byte geometry",
                ))?;
        if max_record_bytes < minimum_record_bytes || max_total_bytes < minimum_total_bytes {
            return Err(MergeSidecarError::Capacity(
                "invalid merge-signing guard runtime geometry",
            ));
        }
        Ok(Self {
            max_records: max_records.get(),
            max_record_bytes,
            max_total_bytes,
        })
    }

    #[cfg(test)]
    pub(crate) fn defaults() -> Self {
        use iroha_config::parameters::defaults::sumeragi as defaults;

        Self::new(
            defaults::V2_MERGE_SIGNING_GUARD_RECORD_CAPACITY,
            defaults::V2_MERGE_SIGNING_GUARD_RECORD_BYTES,
            defaults::V2_MERGE_SIGNING_GUARD_TOTAL_BYTES,
        )
        .expect("default merge-signing limits are valid")
    }
}

fn retry_timeout(base: Duration, attempts: u32) -> Duration {
    let backoff_shift = attempts.saturating_sub(1).min(4);
    base.saturating_mul(1_u32 << backoff_shift)
}

/// Point-to-point request for one exact certified merge sidecar.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub struct CertifiedMergeSidecarRequestV1 {
    /// Protocol version; must equal [`CERTIFIED_MERGE_SIDECAR_VERSION_V1`].
    pub version: u8,
    /// Responder-owned lifecycle generation expected by the requester.
    pub service_generation: CertifiedMergeSidecarServiceGenerationV1,
    /// Durable incarnation of the requester-to-responder semantic stream.
    pub stream_epoch: CertifiedMergeSidecarStreamEpochV1,
    /// Monotonic semantic sequence in the requester-to-responder stream.
    pub semantic_sequence: CertifiedMergeSidecarSemanticSequenceV1,
    /// Cumulative authenticated close floor for the same semantic stream.
    pub closed_through: u64,
    /// Canonical identity of this exact immutable request occurrence.
    ///
    /// The cumulative `closed_through` floor is intentionally excluded so it
    /// may advance monotonically on the same occurrence without changing the
    /// request identity or rematerializing a response.
    pub request_id: Hash,
    /// Canonical hash of the requested full entry.
    pub entry_hash: HashOf<MergeLedgerEntry>,
    /// Exact canonical byte length committed by the compact reference.
    pub encoded_len: u64,
    /// Merge epoch committed by the compact reference.
    pub epoch_id: u64,
    /// Digest of the complete compact reference.
    pub reference_digest: Hash,
    /// Authenticated peer expected on the P2P envelope.
    pub requester: PeerId,
    /// Exact merge-QC signer selected to answer this request.
    pub responder: PeerId,
}

impl CertifiedMergeSidecarRequestV1 {
    /// Derive the canonical identity of this immutable semantic projection.
    #[must_use]
    pub fn canonical_request_id(&self) -> Hash {
        let version = [self.version];
        let service_generation = self.service_generation.get().to_le_bytes();
        let stream_epoch = self.stream_epoch.get().to_le_bytes();
        let semantic_sequence = self.semantic_sequence.get().to_le_bytes();
        let encoded_len = self.encoded_len.to_le_bytes();
        let epoch_id = self.epoch_id.to_le_bytes();
        let requester = self.requester.encode();
        let responder = self.responder.encode();
        Hash::new_from_chunks(&[
            REQUEST_ID_DOMAIN,
            &version,
            &service_generation,
            &stream_epoch,
            &semantic_sequence,
            self.entry_hash.as_ref().as_ref(),
            &encoded_len,
            &epoch_id,
            self.reference_digest.as_ref(),
            requester.as_slice(),
            responder.as_slice(),
        ])
    }

    fn bind_canonical_request_id(&mut self) {
        self.request_id = self.canonical_request_id();
    }

    fn same_occurrence_except_close_floor(&self, other: &Self) -> bool {
        self.version == other.version
            && self.service_generation == other.service_generation
            && self.stream_epoch == other.stream_epoch
            && self.semantic_sequence == other.semantic_sequence
            && self.request_id == other.request_id
            && self.entry_hash == other.entry_hash
            && self.encoded_len == other.encoded_len
            && self.epoch_id == other.epoch_id
            && self.reference_digest == other.reference_digest
            && self.requester == other.requester
            && self.responder == other.responder
    }
}

/// Cumulative authenticated release of completed semantic request occurrences.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub struct CertifiedMergeSidecarCloseV1 {
    /// Protocol version; must equal [`CERTIFIED_MERGE_SIDECAR_VERSION_V1`].
    pub version: u8,
    /// Responder-owned lifecycle generation expected by the requester.
    pub service_generation: CertifiedMergeSidecarServiceGenerationV1,
    /// Durable incarnation of the requester-to-responder semantic stream.
    pub stream_epoch: CertifiedMergeSidecarStreamEpochV1,
    /// Highest contiguous semantic sequence which the requester has terminated.
    pub closed_through: u64,
    /// Canonical identity of this cumulative close witness.
    pub close_id: Hash,
    /// Authenticated peer which issued the request stream.
    pub requester: PeerId,
    /// Exact responder whose retained occurrences may be released.
    pub responder: PeerId,
}

impl CertifiedMergeSidecarCloseV1 {
    /// Derive the canonical identity of this cumulative close witness.
    #[must_use]
    pub(crate) fn canonical_close_id(&self) -> Hash {
        let version = [self.version];
        let service_generation = self.service_generation.get().to_le_bytes();
        let stream_epoch = self.stream_epoch.get().to_le_bytes();
        let closed_through = self.closed_through.to_le_bytes();
        let requester = self.requester.encode();
        let responder = self.responder.encode();
        Hash::new_from_chunks(&[
            CLOSE_ID_DOMAIN,
            &version,
            &service_generation,
            &stream_epoch,
            &closed_through,
            requester.as_slice(),
            responder.as_slice(),
        ])
    }

    fn bind_canonical_close_id(&mut self) {
        self.close_id = self.canonical_close_id();
    }
}

/// Idempotent responder acknowledgement for one cumulative close witness.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub struct CertifiedMergeSidecarCloseAckV1 {
    /// Protocol version; must equal [`CERTIFIED_MERGE_SIDECAR_VERSION_V1`].
    pub version: u8,
    /// Responder-owned lifecycle generation in which the close was applied.
    pub service_generation: CertifiedMergeSidecarServiceGenerationV1,
    /// Durable incarnation of the acknowledged semantic stream.
    pub stream_epoch: CertifiedMergeSidecarStreamEpochV1,
    /// Cumulative close floor durably observed by the responder.
    pub closed_through: u64,
    /// Canonical identity copied from the acknowledged close witness.
    pub close_id: Hash,
    /// Authenticated peer which issued the request stream.
    pub requester: PeerId,
    /// Exact responder which applied the cumulative close floor.
    pub responder: PeerId,
}

impl CertifiedMergeSidecarCloseAckV1 {
    pub(crate) fn canonical_close_id(&self) -> Hash {
        CertifiedMergeSidecarCloseV1 {
            version: self.version,
            service_generation: self.service_generation,
            stream_epoch: self.stream_epoch,
            closed_through: self.closed_through,
            close_id: self.close_id,
            requester: self.requester.clone(),
            responder: self.responder.clone(),
        }
        .canonical_close_id()
    }
}

/// Authenticated responder fence returned for a stale service generation.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub struct CertifiedMergeSidecarGenerationHintV1 {
    /// Protocol version; must equal [`CERTIFIED_MERGE_SIDECAR_VERSION_V1`].
    pub version: u8,
    /// Generation carried by the request or close which triggered this hint.
    pub observed_generation: CertifiedMergeSidecarServiceGenerationV1,
    /// Responder's current durable service generation.
    pub current_generation: CertifiedMergeSidecarServiceGenerationV1,
    /// Canonical hash of the exact request or close observed by the responder.
    pub observed_message_hash: Hash,
    /// Canonical identity of this exact generation hint.
    pub hint_id: Hash,
    /// Authenticated peer which issued the stale control or request.
    pub requester: PeerId,
    /// Exact responder which owns `current_generation`.
    pub responder: PeerId,
}

impl CertifiedMergeSidecarGenerationHintV1 {
    /// Derive the canonical identity of this responder-generation witness.
    #[must_use]
    pub(crate) fn canonical_hint_id(&self) -> Hash {
        let version = [self.version];
        let observed_generation = self.observed_generation.get().to_le_bytes();
        let current_generation = self.current_generation.get().to_le_bytes();
        let requester = self.requester.encode();
        let responder = self.responder.encode();
        Hash::new_from_chunks(&[
            SERVICE_GENERATION_HINT_ID_DOMAIN,
            &version,
            &observed_generation,
            &current_generation,
            self.observed_message_hash.as_ref(),
            requester.as_slice(),
            responder.as_slice(),
        ])
    }

    fn bind_canonical_hint_id(&mut self) {
        self.hint_id = self.canonical_hint_id();
    }
}

/// One fixed-boundary chunk of a certified merge sidecar response.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub struct CertifiedMergeSidecarChunkV1 {
    /// Protocol version; must equal [`CERTIFIED_MERGE_SIDECAR_VERSION_V1`].
    pub version: u8,
    /// Responder-owned lifecycle generation copied from the request.
    pub service_generation: CertifiedMergeSidecarServiceGenerationV1,
    /// Durable incarnation copied verbatim from the request.
    pub stream_epoch: CertifiedMergeSidecarStreamEpochV1,
    /// Monotonic semantic sequence copied verbatim from the request.
    pub semantic_sequence: CertifiedMergeSidecarSemanticSequenceV1,
    /// Canonical request identity copied verbatim from the request.
    pub request_id: Hash,
    /// Canonical hash of the requested full entry.
    pub entry_hash: HashOf<MergeLedgerEntry>,
    /// Exact canonical byte length of the full entry.
    pub encoded_len: u64,
    /// Merge epoch committed by the compact reference.
    pub epoch_id: u64,
    /// Digest of the complete compact reference.
    pub reference_digest: Hash,
    /// Authenticated requester identity copied from the request.
    pub requester: PeerId,
    /// Authenticated responder identity; must match the P2P envelope sender.
    pub responder: PeerId,
    /// Zero-based fixed-boundary chunk index.
    pub chunk_index: u32,
    /// Exact number of chunks needed for `encoded_len`.
    pub chunk_count: u32,
    /// Chunk payload. Non-final chunks are exactly 64 KiB.
    pub bytes: Vec<u8>,
}

/// Wire messages used by the certified merge-sidecar protocol.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub enum CertifiedMergeSidecarMessage {
    /// Request an exact full entry from one merge-QC signer.
    Request(CertifiedMergeSidecarRequestV1),
    /// Release a contiguous prefix of terminated request occurrences.
    Close(CertifiedMergeSidecarCloseV1),
    /// Acknowledge durable application of a cumulative close floor.
    CloseAck(CertifiedMergeSidecarCloseAckV1),
    /// Advertise the responder's durable generation after a stale request.
    GenerationHint(CertifiedMergeSidecarGenerationHintV1),
    /// Return one bounded chunk of the requested entry.
    Chunk(CertifiedMergeSidecarChunkV1),
}

/// Lossless process-local projection of one admitted response-chunk flush.
///
/// This projection deliberately retains native peer, route-source, topic, and
/// canonical hash types. It contains no capability constructor and no wire
/// codec. The materialized response bytes remain shared by the transport;
/// only their canonical identities and the exact chunk payload digest are
/// repeated per authenticated source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CertifiedMergeSidecarChunkFlushProjection {
    /// Semantic target named by the response post and opaque reply route.
    pub(crate) semantic_target: PeerId,
    /// Authenticated transport source which owns this independent attempt.
    pub(crate) authenticated_source: PeerId,
    /// Opaque process-local identity of the authenticated source owner.
    pub(crate) source_key_identity: Hash,
    /// Opaque process-local identity of the exact admitted delivery route.
    pub(crate) delivery_route_identity: Hash,
    /// Opaque process-local identity of the actor-minted writer completion.
    pub(crate) writer_occurrence_identity: Hash,
    /// Actor-global ordinal of the exact authenticated connection tenure.
    pub(crate) connection_tenure_ordinal: u128,
    /// Actor-global ordinal of the exact local delivery occurrence.
    pub(crate) delivery_ordinal: u128,
    /// Actor-budget-local ticket identifier.
    pub(crate) ticket_id: u64,
    /// One-based actor service rank at admission.
    pub(crate) ticket_rank: usize,
    /// Canonical reliable-progress topic bound into the actor ticket.
    pub(crate) ticket_topic: Topic,
    /// Adaptive reply-writer timeout generation bound into the actor ticket.
    pub(crate) reply_writer_timeout_attempt: u8,
    /// Digest of the canonical priority, semantic target, and encoded response.
    pub(crate) canonical_request_digest: Hash,
    /// Exact encrypted-stream queue charge assigned by the network actor.
    pub(crate) stream_wire_bytes: usize,
    /// Semantic sidecar request nonce.
    pub(crate) request_id: Hash,
    /// Responder-owned durable service generation.
    pub(crate) service_generation: CertifiedMergeSidecarServiceGenerationV1,
    /// Durable incarnation of the semantic request stream.
    pub(crate) stream_epoch: CertifiedMergeSidecarStreamEpochV1,
    /// Monotonic requester-to-responder semantic request sequence.
    pub(crate) semantic_sequence: CertifiedMergeSidecarSemanticSequenceV1,
    /// Canonical hash of the requested full merge-ledger entry.
    pub(crate) entry_hash: HashOf<MergeLedgerEntry>,
    /// Exact canonical byte length of the full entry.
    pub(crate) encoded_len: u64,
    /// Merge epoch committed by the compact reference.
    pub(crate) epoch_id: u64,
    /// Digest of the complete compact reference.
    pub(crate) reference_digest: Hash,
    /// Semantic requester copied from the request.
    pub(crate) requester: PeerId,
    /// Exact response signer.
    pub(crate) responder: PeerId,
    /// Canonical identity of the complete network response envelope payload.
    pub(crate) canonical_response_hash: HashOf<crate::NetworkMessage>,
    /// Canonical identity of the sidecar response enum.
    pub(crate) sidecar_response_hash: HashOf<CertifiedMergeSidecarMessage>,
    /// Canonical identity of the exact fixed-boundary chunk.
    pub(crate) chunk_hash: HashOf<CertifiedMergeSidecarChunkV1>,
    /// Domain-separated digest of only the exact chunk payload bytes.
    pub(crate) payload_digest: Hash,
    /// Zero-based fixed-boundary chunk index.
    pub(crate) chunk_index: u32,
    /// Exact number of chunks in the materialized response.
    pub(crate) chunk_count: u32,
    /// Exact per-source output-message cursor before actor admission.
    pub(crate) message_cursor_before: usize,
    /// Exact per-source output-message cursor after actor admission.
    pub(crate) message_cursor_after: usize,
    /// Exact per-source sidecar chunk cursor before writer flush.
    pub(crate) chunk_cursor_before: usize,
    /// Exact per-source sidecar chunk cursor after writer flush.
    pub(crate) chunk_cursor_after: usize,
}

/// Process-local evidence for one response chunk awaiting its peer-writer flush.
///
/// The value is never serialized. It binds the immutable projection to the
/// opaque actor-owned ticket and route occurrence which admitted the exact
/// canonical post. Possessing this value is not evidence of delivery by
/// itself: exact worker output may pass it to
/// [`MergeSidecarTransport::acknowledge_outbound_chunk`] only after the same
/// acknowledgement reports a successful full write and flush.
#[derive(Clone, Debug)]
pub(crate) struct CertifiedMergeSidecarChunkAdmission {
    projection: CertifiedMergeSidecarChunkFlushProjection,
    source_key: NetworkReplySourceKey,
    flush_identity: NetworkReplyFlushIdentity,
    confirmed_worker_trace: Option<ProductionReliableFlushTraceProjection>,
}

impl CertifiedMergeSidecarChunkAdmission {
    /// Bind an exact sidecar output cursor to its actor-owned flush identity.
    pub(crate) fn from_admitted_reply(
        post: &Post<crate::NetworkMessage>,
        reply_route: &NetworkReplyRoute,
        message_cursor_before: usize,
        message_cursor_after: usize,
        flush_identity: &NetworkReplyFlushIdentity,
    ) -> Result<Self, MergeSidecarError> {
        let crate::NetworkMessage::CertifiedMergeSidecar(message) = &post.data else {
            return Err(MergeSidecarError::FlushIdentityMismatch(
                "canonical response is not a certified merge-sidecar message",
            ));
        };
        let CertifiedMergeSidecarMessage::Chunk(chunk) = message.as_ref() else {
            return Err(MergeSidecarError::FlushIdentityMismatch(
                "canonical response is not a certified merge-sidecar chunk",
            ));
        };
        let Some(expected_message_cursor_after) = message_cursor_before.checked_add(1) else {
            return Err(MergeSidecarError::FlushIdentityMismatch(
                "output message cursor overflowed",
            ));
        };
        if message_cursor_before != 0 || message_cursor_after != expected_message_cursor_after {
            return Err(MergeSidecarError::FlushIdentityMismatch(
                "single-response output message cursor did not advance exactly once",
            ));
        }
        let chunk_cursor_before = usize::try_from(chunk.chunk_index).map_err(|_| {
            MergeSidecarError::FlushIdentityMismatch("chunk index is not representable")
        })?;
        let chunk_cursor_after =
            chunk_cursor_before
                .checked_add(1)
                .ok_or(MergeSidecarError::FlushIdentityMismatch(
                    "chunk cursor overflowed",
                ))?;
        let chunk_count = usize::try_from(chunk.chunk_count).map_err(|_| {
            MergeSidecarError::FlushIdentityMismatch("chunk count is not representable")
        })?;
        if chunk_count == 0 || chunk_cursor_after > chunk_count {
            return Err(MergeSidecarError::FlushIdentityMismatch(
                "chunk cursor is outside the certified response",
            ));
        }
        if post.peer_id != chunk.requester
            || reply_route.semantic_target() != &chunk.requester
            || !flush_identity.is_bound_to_delivery(reply_route)
            || !flush_identity.is_bound_to_canonical_reply(post)
        {
            return Err(MergeSidecarError::FlushIdentityMismatch(
                "actor flush identity is not bound to the exact response occurrence",
            ));
        }

        let source_key = flush_identity.source_key();
        let projection = CertifiedMergeSidecarChunkFlushProjection {
            semantic_target: flush_identity.semantic_target().clone(),
            authenticated_source: flush_identity.authenticated_source_peer().clone(),
            source_key_identity: source_key.process_local_identity_hash(),
            delivery_route_identity: flush_identity.process_local_route_identity_hash(),
            writer_occurrence_identity: flush_identity
                .process_local_writer_occurrence_identity_hash(),
            connection_tenure_ordinal: flush_identity.connection_tenure_ordinal(),
            delivery_ordinal: flush_identity.delivery_ordinal(),
            ticket_id: flush_identity.ticket_id(),
            ticket_rank: flush_identity.ticket_rank(),
            ticket_topic: flush_identity.ticket_topic(),
            reply_writer_timeout_attempt: flush_identity.reply_writer_timeout_attempt(),
            canonical_request_digest: flush_identity.canonical_request_digest(),
            stream_wire_bytes: flush_identity.ticket_stream_wire_bytes(),
            request_id: chunk.request_id,
            service_generation: chunk.service_generation,
            stream_epoch: chunk.stream_epoch,
            semantic_sequence: chunk.semantic_sequence,
            entry_hash: chunk.entry_hash,
            encoded_len: chunk.encoded_len,
            epoch_id: chunk.epoch_id,
            reference_digest: chunk.reference_digest,
            requester: chunk.requester.clone(),
            responder: chunk.responder.clone(),
            canonical_response_hash: HashOf::new(&post.data),
            sidecar_response_hash: HashOf::new(message.as_ref()),
            chunk_hash: HashOf::new(chunk),
            payload_digest: Hash::new_from_chunks(&[
                CHUNK_PAYLOAD_DIGEST_DOMAIN,
                chunk.bytes.as_slice(),
            ]),
            chunk_index: chunk.chunk_index,
            chunk_count: chunk.chunk_count,
            message_cursor_before,
            message_cursor_after,
            chunk_cursor_before,
            chunk_cursor_after,
        };
        Ok(Self {
            projection,
            source_key,
            flush_identity: flush_identity.clone(),
            confirmed_worker_trace: None,
        })
    }

    /// Retain the exact successful worker transition for lane-side linkage.
    ///
    /// The worker may bind this process-local witness once, and only after the
    /// same pure kernel accepts a successful writer flush. Lane application
    /// subsequently checks the retained occurrence before claiming the writer
    /// completion and again against the fully observed post-state.
    pub(crate) fn bind_confirmed_worker_trace(
        &mut self,
        trace: ProductionReliableFlushTraceProjection,
    ) -> Result<(), MergeSidecarError> {
        if self.confirmed_worker_trace.is_some() {
            return Err(MergeSidecarError::FlushIdentityMismatch(
                "successful worker flush trace was already bound",
            ));
        }
        let occurrence = reliable_flush_application_occurrence_projection(self)?;
        if trace.status != 2 {
            return Err(MergeSidecarError::FlushIdentityMismatch(
                "worker flush trace is not the accepted transition for this occurrence",
            ));
        }
        let checked_worker = check_production_reliable_flush_worker_transition(trace).ok_or(
            MergeSidecarError::FlushIdentityMismatch(
                "worker flush trace is not the accepted transition for this occurrence",
            ),
        )?;
        let checked_link = check_production_reliable_flush_link_transition(trace, occurrence)
            .ok_or(MergeSidecarError::FlushIdentityMismatch(
                "worker flush trace is not the accepted transition for this occurrence",
            ))?;
        let trace = checked_worker.into_projection();
        let (linked_worker, linked_occurrence) = checked_link.into_projection();
        if linked_worker != trace || linked_occurrence != occurrence {
            return Err(MergeSidecarError::FlushIdentityMismatch(
                "checked worker flush token changed its exact occurrence",
            ));
        }
        self.confirmed_worker_trace = Some(trace);
        Ok(())
    }

    /// Immutable exact identity projection consumed by the shared pure kernel.
    #[must_use]
    pub(crate) fn projection(&self) -> &CertifiedMergeSidecarChunkFlushProjection {
        &self.projection
    }

    /// Whether `ack_identity` is the exact actor completion queued here.
    #[must_use]
    pub(crate) fn matches_ack_identity(&self, ack_identity: &NetworkReplyFlushIdentity) -> bool {
        self.flush_identity
            .same_writer_flush_occurrence(ack_identity)
            && self.projection_matches_identity(ack_identity)
    }

    fn projection_matches_identity(&self, identity: &NetworkReplyFlushIdentity) -> bool {
        let projection = &self.projection;
        projection.semantic_target == *identity.semantic_target()
            && projection.authenticated_source == *identity.authenticated_source_peer()
            && self.source_key == identity.source_key()
            && projection.source_key_identity == self.source_key.process_local_identity_hash()
            && projection.source_key_identity == identity.source_key().process_local_identity_hash()
            && projection.delivery_route_identity == identity.process_local_route_identity_hash()
            && projection.writer_occurrence_identity
                == identity.process_local_writer_occurrence_identity_hash()
            && projection.connection_tenure_ordinal == identity.connection_tenure_ordinal()
            && projection.delivery_ordinal == identity.delivery_ordinal()
            && projection.ticket_id == identity.ticket_id()
            && projection.ticket_rank == identity.ticket_rank()
            && projection.ticket_topic == identity.ticket_topic()
            && projection.reply_writer_timeout_attempt == identity.reply_writer_timeout_attempt()
            && projection.canonical_request_digest == identity.canonical_request_digest()
            && projection.stream_wire_bytes == identity.ticket_stream_wire_bytes()
    }

    /// Whether the retained actor identity is bound to this live attempt tenure.
    #[must_use]
    pub(crate) fn is_bound_to_attempt(&self, route: &NetworkReplyRoute) -> bool {
        self.flush_identity.is_bound_to_tenure(route)
            && self.projection.semantic_target == *route.semantic_target()
            && self.source_key == route.source_key()
    }

    /// Whether this terminal flush belongs to the same semantic source attempt.
    ///
    /// Unlike [`Self::is_bound_to_attempt`], this deliberately ignores the
    /// connection tenure. A reconnect can replace writer authority while the
    /// old writer's successful flush acknowledgement is still crossing the
    /// runner boundary; that terminal receipt must advance the shared source
    /// cursor exactly once.
    #[must_use]
    pub(crate) fn is_bound_to_source(&self, route: &NetworkReplyRoute) -> bool {
        self.is_bound_to_attempt(route)
            || (self.projection.semantic_target == *route.semantic_target()
                && self.source_key == route.source_key())
    }

    /// Whether one cached materialized carrier is the exact admitted response.
    pub(crate) fn matches_materialized_chunk(
        &self,
        message: &Arc<CertifiedMergeSidecarMessage>,
    ) -> bool {
        let CertifiedMergeSidecarMessage::Chunk(chunk) = message.as_ref() else {
            return false;
        };
        let Ok(chunk_cursor_before) = usize::try_from(chunk.chunk_index) else {
            return false;
        };
        let Some(chunk_cursor_after) = chunk_cursor_before.checked_add(1) else {
            return false;
        };
        let data = crate::NetworkMessage::CertifiedMergeSidecar(Arc::clone(message));
        let post = Post {
            data: data.clone(),
            peer_id: chunk.requester.clone(),
            priority: Priority::High,
        };
        let projection = &self.projection;
        projection.semantic_target == chunk.requester
            && projection.request_id == chunk.request_id
            && projection.service_generation == chunk.service_generation
            && projection.stream_epoch == chunk.stream_epoch
            && projection.semantic_sequence == chunk.semantic_sequence
            && projection.entry_hash == chunk.entry_hash
            && projection.encoded_len == chunk.encoded_len
            && projection.epoch_id == chunk.epoch_id
            && projection.reference_digest == chunk.reference_digest
            && projection.requester == chunk.requester
            && projection.responder == chunk.responder
            && projection.canonical_response_hash == HashOf::new(&data)
            && projection.sidecar_response_hash == HashOf::new(message.as_ref())
            && projection.chunk_hash == HashOf::new(chunk)
            && projection.payload_digest
                == Hash::new_from_chunks(&[CHUNK_PAYLOAD_DIGEST_DOMAIN, chunk.bytes.as_slice()])
            && projection.chunk_index == chunk.chunk_index
            && projection.chunk_count == chunk.chunk_count
            && projection.chunk_cursor_before == chunk_cursor_before
            && projection.chunk_cursor_after == chunk_cursor_after
            && projection.message_cursor_before.checked_add(1)
                == Some(projection.message_cursor_after)
            && projection.ticket_topic == post.data.topic()
            && self.flush_identity.is_bound_to_canonical_reply(&post)
    }
}

/// Digest the exact compact reference carried by a global block.
#[must_use]
pub fn certified_merge_reference_digest(reference: &CertifiedMergeLedgerReference) -> Hash {
    let bytes = norito::to_bytes(reference)
        .expect("certified merge reference must have a canonical Norito encoding");
    Hash::new_from_chunks(&[REFERENCE_DIGEST_DOMAIN, bytes.as_slice()])
}

/// Return the exact peers selected by a canonical merge-QC signer bitmap.
///
/// This helper validates bitmap length and padding independently of block
/// admission so transport authorization never relies on an unchecked sender
/// claim.
pub fn certified_merge_sidecar_holders(
    reference: &CertifiedMergeLedgerReference,
) -> Result<Vec<PeerId>, MergeSidecarError> {
    if reference.version != CERTIFIED_MERGE_SIDECAR_VERSION_V1 {
        return Err(MergeSidecarError::UnsupportedVersion(reference.version));
    }
    let roster = &reference.merge_qc.validator_set;
    if roster.is_empty() {
        return Err(MergeSidecarError::MalformedReference("empty validator set"));
    }
    if reference.merge_qc.validator_set_hash_version != VALIDATOR_SET_HASH_VERSION_V1 {
        return Err(MergeSidecarError::MalformedReference(
            "unsupported validator-set hash version",
        ));
    }
    if reference.merge_qc.validator_set_hash != HashOf::new(roster) {
        return Err(MergeSidecarError::MalformedReference(
            "validator-set hash does not match roster",
        ));
    }
    let mut roster_unique = BTreeSet::new();
    if roster.iter().any(|peer| !roster_unique.insert(peer)) {
        return Err(MergeSidecarError::MalformedReference(
            "validator set contains duplicate peers",
        ));
    }
    let expected_len = roster.len().div_ceil(8);
    if reference.merge_qc.signers_bitmap.len() != expected_len {
        return Err(MergeSidecarError::MalformedReference(
            "signer bitmap length does not match validator set",
        ));
    }
    if roster.len() % 8 != 0 {
        let used_bits = roster.len() % 8;
        let padding_mask = !((1_u8 << used_bits) - 1);
        if reference.merge_qc.signers_bitmap[expected_len - 1] & padding_mask != 0 {
            return Err(MergeSidecarError::MalformedReference(
                "signer bitmap has non-zero padding",
            ));
        }
    }
    let mut holders = Vec::new();
    for (byte_index, byte) in reference
        .merge_qc
        .signers_bitmap
        .iter()
        .copied()
        .enumerate()
    {
        for bit in 0_u8..8 {
            if byte & (1_u8 << bit) == 0 {
                continue;
            }
            let index = byte_index * 8 + usize::from(bit);
            let Some(peer) = roster.get(index) else {
                return Err(MergeSidecarError::MalformedReference(
                    "signer bitmap selects an out-of-bounds validator",
                ));
            };
            holders.push(peer.clone());
        }
    }
    if holders.is_empty() {
        return Err(MergeSidecarError::MalformedReference(
            "signer bitmap selects no holders",
        ));
    }
    Ok(holders)
}

/// Decode exact canonical bytes and prove that they match the block-carried reference.
pub fn decode_certified_merge_sidecar(
    reference: &CertifiedMergeLedgerReference,
    bytes: &[u8],
) -> Result<MergeLedgerEntry, MergeSidecarError> {
    let expected_len = usize::try_from(reference.encoded_len)
        .map_err(|_| MergeSidecarError::InvalidEncodedLength(reference.encoded_len))?;
    if expected_len == 0
        || expected_len > MAX_MERGE_LEDGER_ENTRY_BYTES
        || bytes.len() != expected_len
    {
        return Err(MergeSidecarError::LengthMismatch {
            expected: expected_len,
            actual: bytes.len(),
        });
    }
    let entry = norito::decode_from_bytes::<MergeLedgerEntry>(bytes)
        .map_err(|error| MergeSidecarError::Decode(error.to_string()))?;
    if !entry.has_current_version() {
        return Err(MergeSidecarError::Decode(format!(
            "unsupported merge ledger entry version {}",
            entry.version
        )));
    }
    if entry.canonical_bytes() != bytes {
        return Err(MergeSidecarError::NonCanonicalEncoding);
    }
    if !reference.matches_entry(&entry) {
        return Err(MergeSidecarError::ReferenceMismatch);
    }
    Ok(entry)
}

/// Certified merge-sidecar protocol rejection.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum MergeSidecarError {
    /// Unsupported wire version.
    #[error("unsupported certified merge-sidecar version {0}")]
    UnsupportedVersion(u8),
    /// A compact reference is structurally unsafe for holder selection.
    #[error("malformed certified merge reference: {0}")]
    MalformedReference(&'static str),
    /// The committed full-entry length is outside protocol bounds.
    #[error("invalid certified merge-sidecar encoded length {0}")]
    InvalidEncodedLength(u64),
    /// Message envelope identity differs from its declared identity.
    #[error("certified merge-sidecar peer identity mismatch")]
    PeerIdentityMismatch,
    /// Message was not solicited by an active exact request.
    #[error("unsolicited or stale certified merge-sidecar response")]
    UnsolicitedResponse,
    /// Process-local actor flush identity differs from the queued exact response.
    #[error("certified merge-sidecar reliable flush identity mismatch: {0}")]
    FlushIdentityMismatch(&'static str),
    /// Response did not come from the selected QC signer.
    #[error("certified merge-sidecar response sender is not the selected holder")]
    UnexpectedResponder,
    /// Request identifier differs from the active request.
    #[error("certified merge-sidecar request identifier mismatch")]
    RequestIdMismatch,
    /// A close or acknowledgement did not match its canonical stream witness.
    #[error("certified merge-sidecar close identifier mismatch")]
    CloseIdMismatch,
    /// Response metadata differs from the requested reference.
    #[error("certified merge-sidecar response metadata mismatch")]
    MetadataMismatch,
    /// Chunk count/index/length violates fixed-boundary framing.
    #[error("invalid certified merge-sidecar chunk framing: {0}")]
    InvalidChunk(&'static str),
    /// A chunk index was already received, including identical duplicates.
    #[error("duplicate certified merge-sidecar chunk {0}")]
    DuplicateChunk(u32),
    /// A configured in-memory session or byte cap was reached.
    #[error("certified merge-sidecar transport capacity reached: {0}")]
    Capacity(&'static str),
    /// Deferred block is stale or implausibly far ahead of local state.
    #[error("certified merge-sidecar deferred carrier height is stale or too far ahead")]
    InvalidCarrierHeight,
    /// Reassembled bytes have an unexpected exact length.
    #[error("certified merge-sidecar length mismatch: expected {expected}, got {actual}")]
    LengthMismatch {
        /// Committed exact byte length.
        expected: usize,
        /// Reassembled byte length.
        actual: usize,
    },
    /// Full entry could not be decoded as exact framed Norito.
    #[error("certified merge-sidecar decode failed: {0}")]
    Decode(String),
    /// Decoded bytes are not the unique canonical encoding.
    #[error("certified merge-sidecar bytes are not canonical")]
    NonCanonicalEncoding,
    /// Canonical entry does not match every compact-reference field.
    #[error("certified merge-sidecar does not match the compact reference")]
    ReferenceMismatch,
    /// Durable local signing guard detected an attempted equivocation.
    #[error("merge committee local signing equivocation detected")]
    LocalSigningEquivocation,
    /// Signing-guard persistence failed closed.
    #[error("merge committee signing guard persistence failed: {0}")]
    SigningGuard(String),
    /// Durable semantic request lifecycle persistence failed closed.
    #[error("certified merge-sidecar lifecycle journal failed: {0}")]
    LifecycleJournal(String),
}

#[derive(Clone, Debug)]
struct DeferredCarrier {
    hash: HashOf<BlockHeader>,
    height: u64,
    view: u64,
}

#[derive(Clone, Debug)]
struct RequestAttempt {
    id: Hash,
    message_hash: Hash,
    service_generation: CertifiedMergeSidecarServiceGenerationV1,
    stream_epoch: CertifiedMergeSidecarStreamEpochV1,
    semantic_sequence: CertifiedMergeSidecarSemanticSequenceV1,
    holder: PeerId,
    last_progress_at: Instant,
    previous_holder_cursor: usize,
    previous_attempts: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InboundPriority {
    Ordinary,
    Decided,
}

#[derive(Debug)]
struct InboundAssembly {
    reference: CertifiedMergeLedgerReference,
    requester: PeerId,
    priority: InboundPriority,
    holders: Vec<PeerId>,
    holder_cursor: usize,
    current: Option<RequestAttempt>,
    chunks: Vec<Option<Vec<u8>>>,
    received_bytes: usize,
    attempts: u32,
    deferred: BTreeMap<HashOf<BlockHeader>, DeferredCarrier>,
    complete_pending_validation: bool,
}

#[derive(Debug)]
struct RequestStreamState {
    service_generation: CertifiedMergeSidecarServiceGenerationV1,
    stream_epoch: CertifiedMergeSidecarStreamEpochV1,
    next_sequence: u64,
    closed_through: u64,
    acknowledged_through: u64,
    last_close_sent_at: Option<Instant>,
    last_close_message_hash: Option<Hash>,
    open_sequences: BTreeSet<CertifiedMergeSidecarSemanticSequenceV1>,
}

impl RequestStreamState {
    fn new(stream_epoch: CertifiedMergeSidecarStreamEpochV1) -> Self {
        Self {
            service_generation: CertifiedMergeSidecarServiceGenerationV1::INITIAL,
            stream_epoch,
            next_sequence: 0,
            closed_through: 0,
            acknowledged_through: 0,
            last_close_sent_at: None,
            last_close_message_hash: None,
            open_sequences: BTreeSet::new(),
        }
    }

    fn allocate(
        &mut self,
    ) -> Result<(CertifiedMergeSidecarSemanticSequenceV1, u64), MergeSidecarError> {
        let next_sequence =
            self.next_sequence
                .checked_add(1)
                .ok_or(MergeSidecarError::Capacity(
                    "semantic request sequence exhausted",
                ))?;
        let semantic_sequence = CertifiedMergeSidecarSemanticSequenceV1(
            NonZeroU64::new(next_sequence)
                .expect("a successfully incremented semantic sequence is non-zero"),
        );
        self.next_sequence = next_sequence;
        let inserted = self.open_sequences.insert(semantic_sequence);
        debug_assert!(inserted, "new semantic sequence must be unique");
        Ok((semantic_sequence, self.closed_through))
    }

    fn close(&mut self, semantic_sequence: CertifiedMergeSidecarSemanticSequenceV1) {
        if semantic_sequence.get() > self.next_sequence {
            return;
        }
        self.open_sequences.remove(&semantic_sequence);
        let prior = self.closed_through;
        self.closed_through = self
            .open_sequences
            .first()
            .map_or(self.next_sequence, |first_open| {
                first_open.get().saturating_sub(1)
            });
        if self.closed_through > prior {
            self.last_close_sent_at = None;
            self.last_close_message_hash = None;
        }
    }

    fn close_due(&self, now: Instant, retry_after: Duration) -> bool {
        self.closed_through > self.acknowledged_through
            && self
                .last_close_sent_at
                .is_none_or(|last_sent| now.saturating_duration_since(last_sent) >= retry_after)
    }

    fn emit_close(
        &mut self,
        requester: &PeerId,
        responder: &PeerId,
        now: Instant,
    ) -> CertifiedMergeSidecarCloseV1 {
        debug_assert!(self.closed_through > self.acknowledged_through);
        self.last_close_sent_at = Some(now);
        let mut close = CertifiedMergeSidecarCloseV1 {
            version: CERTIFIED_MERGE_SIDECAR_VERSION_V1,
            service_generation: self.service_generation,
            stream_epoch: self.stream_epoch,
            closed_through: self.closed_through,
            close_id: Hash::prehashed([0; Hash::LENGTH]),
            requester: requester.clone(),
            responder: responder.clone(),
        };
        close.bind_canonical_close_id();
        self.last_close_message_hash = Some(HashOf::new(&close).into());
        close
    }

    fn acknowledge_close(&mut self, closed_through: u64) -> bool {
        if closed_through <= self.acknowledged_through || closed_through > self.closed_through {
            return false;
        }
        self.acknowledged_through = closed_through;
        if self.acknowledged_through == self.closed_through {
            self.last_close_sent_at = None;
            self.last_close_message_hash = None;
        }
        true
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ServerStreamState {
    stream_epoch: CertifiedMergeSidecarStreamEpochV1,
    closed_through: u64,
    highest_sequence: u64,
}

type InboundSidecarKey = (HashOf<MergeLedgerEntry>, Hash);
type ServerRequestKey = (PeerId, Hash);
type OutboundAttemptKey = (ServerRequestKey, ServerRequestSource);

/// One authenticated server-stream prefix whose queued output is no longer owned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CertifiedMergeSidecarClosedPrefix {
    /// Requester whose semantic occurrences were closed.
    pub(crate) requester: PeerId,
    /// Responder service generation which owned the occurrences.
    pub(crate) service_generation: CertifiedMergeSidecarServiceGenerationV1,
    /// Durable stream incarnation whose occurrences were closed.
    pub(crate) stream_epoch: CertifiedMergeSidecarStreamEpochV1,
    /// Highest contiguous semantic sequence covered by the close.
    pub(crate) closed_through: u64,
}

impl CertifiedMergeSidecarClosedPrefix {
    pub(crate) fn covers(&self, other: &Self) -> bool {
        self.requester == other.requester
            && (other.service_generation < self.service_generation
                || (other.service_generation == self.service_generation
                    && (other.stream_epoch < self.stream_epoch
                        || (other.stream_epoch == self.stream_epoch
                            && other.closed_through <= self.closed_through))))
    }
}

#[derive(Debug)]
struct OutboundTransfer {
    request: CertifiedMergeSidecarRequestV1,
    response_len: usize,
    /// Fixed-boundary wire chunks materialized once and shared by every source.
    chunks: Vec<Arc<CertifiedMergeSidecarMessage>>,
    attempts: BTreeMap<ServerRequestSource, OutboundAttempt>,
}

#[derive(Debug)]
struct OutboundAttempt {
    reply_route: Option<NetworkReplyRoute>,
    /// First chunk without a successful exact peer-writer flush receipt.
    next_chunk: usize,
    /// Chunk handed downstream while its exact peer-writer flush is pending.
    in_flight_chunk: Option<usize>,
    queued: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum ServerRequestSource {
    Synthetic(PeerId),
    Authenticated(NetworkReplySourceKey),
    /// Stable authenticated hub restored without any process-local capability.
    RecoveredAuthenticated(PeerId),
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum ServerRequestBudgetSource {
    Synthetic(PeerId),
    Authenticated(PeerId),
}

impl ServerRequestSource {
    fn budget_source(&self) -> ServerRequestBudgetSource {
        match self {
            Self::Synthetic(peer) => ServerRequestBudgetSource::Synthetic(peer.clone()),
            Self::Authenticated(source) => {
                ServerRequestBudgetSource::Authenticated(source.authenticated_source_peer().clone())
            }
            Self::RecoveredAuthenticated(peer) => {
                ServerRequestBudgetSource::Authenticated(peer.clone())
            }
        }
    }

    fn shares_budget_with(&self, other: &Self) -> bool {
        self.budget_source() == other.budget_source()
    }
}

#[derive(Clone, Debug)]
struct ServerRequestGate {
    request: CertifiedMergeSidecarRequestV1,
    request_hash: HashOf<CertifiedMergeSidecarRequestV1>,
    service_generation: CertifiedMergeSidecarServiceGenerationV1,
    stream_epoch: CertifiedMergeSidecarStreamEpochV1,
    semantic_sequence: CertifiedMergeSidecarSemanticSequenceV1,
    source_capacity: Option<usize>,
    attempts: BTreeMap<ServerRequestSource, ServerRequestGateAttempt>,
}

#[derive(Clone, Debug)]
struct ServerRequestGateAttempt {
    reply_route: Option<NetworkReplyRoute>,
    materialization_authorized: bool,
    authorized_materialization_route: Option<NetworkReplyRoute>,
    /// This source failed to acquire immutable response output.
    ///
    /// Transient response-capacity pressure keeps the bounded route/cursor
    /// history while allowing the exact authenticated delivery to retry.
    /// Terminal pre-materialization failures retire the whole gate instead.
    materialization_retryable: bool,
    /// First chunk still lacking an exact writer-flush acknowledgement, or a
    /// terminal cursor after this authenticated source completed the transfer.
    ///
    /// Keeping completion distinct from chunk zero prevents any delivery from
    /// replaying a fully acknowledged response. Reconnect replaces only the
    /// tenure-bound writer authority; it retries a pending current chunk and
    /// leaves a completed source terminal.
    cursor: ServerResponseCursor,
    /// Hash-only identity of the current chunk handed to exact actor output.
    ///
    /// The gate retains this bounded witness after shared response bytes or a
    /// retired tenure are released. A successful actor-minted writer receipt
    /// can therefore advance the source exactly once even if it crosses a
    /// prune or reconnect boundary before lane work applies it.
    pending_flush_chunk: Option<ServerPendingChunkIdentity>,
    inserted: Instant,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ServerResponseCursor {
    Pending(usize),
    Complete,
}

/// Byte-free identity of one materialized sidecar chunk awaiting writer flush.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ServerPendingChunkIdentity {
    request_id: Hash,
    service_generation: CertifiedMergeSidecarServiceGenerationV1,
    stream_epoch: CertifiedMergeSidecarStreamEpochV1,
    semantic_sequence: CertifiedMergeSidecarSemanticSequenceV1,
    entry_hash: HashOf<MergeLedgerEntry>,
    encoded_len: u64,
    epoch_id: u64,
    reference_digest: Hash,
    requester: PeerId,
    responder: PeerId,
    canonical_response_hash: HashOf<crate::NetworkMessage>,
    sidecar_response_hash: HashOf<CertifiedMergeSidecarMessage>,
    chunk_hash: HashOf<CertifiedMergeSidecarChunkV1>,
    payload_digest: Hash,
    chunk_index: u32,
    chunk_count: u32,
    topic: Topic,
}

impl ServerPendingChunkIdentity {
    fn from_message(message: &Arc<CertifiedMergeSidecarMessage>) -> Option<Self> {
        let CertifiedMergeSidecarMessage::Chunk(chunk) = message.as_ref() else {
            return None;
        };
        let data = crate::NetworkMessage::CertifiedMergeSidecar(Arc::clone(message));
        Some(Self {
            request_id: chunk.request_id,
            service_generation: chunk.service_generation,
            stream_epoch: chunk.stream_epoch,
            semantic_sequence: chunk.semantic_sequence,
            entry_hash: chunk.entry_hash,
            encoded_len: chunk.encoded_len,
            epoch_id: chunk.epoch_id,
            reference_digest: chunk.reference_digest,
            requester: chunk.requester.clone(),
            responder: chunk.responder.clone(),
            canonical_response_hash: HashOf::new(&data),
            sidecar_response_hash: HashOf::new(message.as_ref()),
            chunk_hash: HashOf::new(chunk),
            payload_digest: Hash::new_from_chunks(&[
                CHUNK_PAYLOAD_DIGEST_DOMAIN,
                chunk.bytes.as_slice(),
            ]),
            chunk_index: chunk.chunk_index,
            chunk_count: chunk.chunk_count,
            topic: data.topic(),
        })
    }

    fn matches_admission(&self, admission: &CertifiedMergeSidecarChunkAdmission) -> bool {
        let projection = admission.projection();
        self.request_id == projection.request_id
            && self.service_generation == projection.service_generation
            && self.stream_epoch == projection.stream_epoch
            && self.semantic_sequence == projection.semantic_sequence
            && self.entry_hash == projection.entry_hash
            && self.encoded_len == projection.encoded_len
            && self.epoch_id == projection.epoch_id
            && self.reference_digest == projection.reference_digest
            && self.requester == projection.requester
            && self.responder == projection.responder
            && self.canonical_response_hash == projection.canonical_response_hash
            && self.sidecar_response_hash == projection.sidecar_response_hash
            && self.chunk_hash == projection.chunk_hash
            && self.payload_digest == projection.payload_digest
            && self.chunk_index == projection.chunk_index
            && self.chunk_count == projection.chunk_count
            && self.topic == projection.ticket_topic
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
#[norito(deny_unknown_fields)]
struct MergeSidecarRuntimeGeometryV3 {
    reply_source_capacity: u64,
    semantic_peer_capacity: u64,
    inbound_session_capacity: u64,
    inbound_sessions_per_peer: u64,
    inbound_assembly_bytes: u64,
    inbound_assembly_bytes_per_peer: u64,
    deferred_block_capacity: u64,
    future_block_distance: u64,
    request_timeout_secs: u64,
    request_timeout_nanos: u32,
    outbound_sessions_per_source: u64,
    outbound_bytes_per_source: u64,
    server_request_gates_per_source: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
#[norito(deny_unknown_fields)]
struct RequestStreamLifecycleV3 {
    responder: PeerId,
    service_generation: CertifiedMergeSidecarServiceGenerationV1,
    stream_epoch: CertifiedMergeSidecarStreamEpochV1,
    next_sequence: u64,
    closed_through: u64,
    acknowledged_through: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
enum DurableServerRequestSourceV3 {
    Synthetic(PeerId),
    Authenticated(PeerId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode)]
enum DurableServerResponseCursorV3 {
    Pending(u64),
    Complete,
}

#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
#[norito(deny_unknown_fields)]
struct ServerPendingChunkLifecycleV3 {
    request_id: Hash,
    service_generation: CertifiedMergeSidecarServiceGenerationV1,
    stream_epoch: CertifiedMergeSidecarStreamEpochV1,
    semantic_sequence: CertifiedMergeSidecarSemanticSequenceV1,
    entry_hash: HashOf<MergeLedgerEntry>,
    encoded_len: u64,
    epoch_id: u64,
    reference_digest: Hash,
    requester: PeerId,
    responder: PeerId,
    canonical_response_hash: HashOf<crate::NetworkMessage>,
    sidecar_response_hash: HashOf<CertifiedMergeSidecarMessage>,
    chunk_hash: HashOf<CertifiedMergeSidecarChunkV1>,
    payload_digest: Hash,
    chunk_index: u32,
    chunk_count: u32,
}

impl From<&ServerPendingChunkIdentity> for ServerPendingChunkLifecycleV3 {
    fn from(identity: &ServerPendingChunkIdentity) -> Self {
        Self {
            request_id: identity.request_id,
            service_generation: identity.service_generation,
            stream_epoch: identity.stream_epoch,
            semantic_sequence: identity.semantic_sequence,
            entry_hash: identity.entry_hash,
            encoded_len: identity.encoded_len,
            epoch_id: identity.epoch_id,
            reference_digest: identity.reference_digest,
            requester: identity.requester.clone(),
            responder: identity.responder.clone(),
            canonical_response_hash: identity.canonical_response_hash,
            sidecar_response_hash: identity.sidecar_response_hash,
            chunk_hash: identity.chunk_hash,
            payload_digest: identity.payload_digest,
            chunk_index: identity.chunk_index,
            chunk_count: identity.chunk_count,
        }
    }
}

impl From<ServerPendingChunkLifecycleV3> for ServerPendingChunkIdentity {
    fn from(identity: ServerPendingChunkLifecycleV3) -> Self {
        Self {
            request_id: identity.request_id,
            service_generation: identity.service_generation,
            stream_epoch: identity.stream_epoch,
            semantic_sequence: identity.semantic_sequence,
            entry_hash: identity.entry_hash,
            encoded_len: identity.encoded_len,
            epoch_id: identity.epoch_id,
            reference_digest: identity.reference_digest,
            requester: identity.requester,
            responder: identity.responder,
            canonical_response_hash: identity.canonical_response_hash,
            sidecar_response_hash: identity.sidecar_response_hash,
            chunk_hash: identity.chunk_hash,
            payload_digest: identity.payload_digest,
            chunk_index: identity.chunk_index,
            chunk_count: identity.chunk_count,
            topic: Topic::ConsensusChunk,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
#[norito(deny_unknown_fields)]
struct ServerRequestAttemptLifecycleV3 {
    source: DurableServerRequestSourceV3,
    cursor: DurableServerResponseCursorV3,
    pending_flush_chunk: Option<ServerPendingChunkLifecycleV3>,
}

#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
#[norito(deny_unknown_fields)]
struct ServerRequestGateLifecycleV3 {
    requester: PeerId,
    request_id: Hash,
    request: CertifiedMergeSidecarRequestV1,
    request_hash: HashOf<CertifiedMergeSidecarRequestV1>,
    service_generation: CertifiedMergeSidecarServiceGenerationV1,
    stream_epoch: CertifiedMergeSidecarStreamEpochV1,
    semantic_sequence: CertifiedMergeSidecarSemanticSequenceV1,
    source_capacity: Option<u64>,
    attempts: Vec<ServerRequestAttemptLifecycleV3>,
}

#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
#[norito(deny_unknown_fields)]
struct ServerStreamLifecycleV3 {
    requester: PeerId,
    service_generation: CertifiedMergeSidecarServiceGenerationV1,
    stream_epoch: CertifiedMergeSidecarStreamEpochV1,
    closed_through: u64,
    highest_sequence: u64,
}

#[cfg(test)]
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
#[norito(deny_unknown_fields)]
struct UnsupportedMergeSidecarLifecyclePayloadV1 {
    version: u8,
    geometry: MergeSidecarRuntimeGeometryV3,
    next_stream_epoch: u64,
    server_service_generation: CertifiedMergeSidecarServiceGenerationV1,
    request_streams: Vec<RequestStreamLifecycleV3>,
    server_streams: Vec<ServerStreamLifecycleV3>,
    server_request_gates: Vec<ServerRequestGateLifecycleV3>,
}

#[cfg(test)]
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
#[norito(deny_unknown_fields)]
struct UnsupportedMergeSidecarLifecycleSnapshotV1 {
    payload: UnsupportedMergeSidecarLifecyclePayloadV1,
    payload_hash: HashOf<UnsupportedMergeSidecarLifecyclePayloadV1>,
}

#[cfg(test)]
impl UnsupportedMergeSidecarLifecycleSnapshotV1 {
    fn new(payload: UnsupportedMergeSidecarLifecyclePayloadV1) -> Self {
        let payload_hash = HashOf::new(&payload);
        Self {
            payload,
            payload_hash,
        }
    }
}

#[cfg(test)]
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
#[norito(deny_unknown_fields)]
struct UnsupportedMergeSidecarLifecyclePayloadV2 {
    version: u8,
    geometry: MergeSidecarLifecycleGeometryV3,
    next_stream_epoch: u64,
    server_service_generation: CertifiedMergeSidecarServiceGenerationV1,
    materialization_requester_cursor: Option<PeerId>,
    request_streams: Vec<RequestStreamLifecycleV3>,
    server_streams: Vec<ServerStreamLifecycleV3>,
    server_request_gates: Vec<ServerRequestGateLifecycleV3>,
}

#[cfg(test)]
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
#[norito(deny_unknown_fields)]
struct UnsupportedMergeSidecarLifecycleSnapshotV2 {
    payload: UnsupportedMergeSidecarLifecyclePayloadV2,
    payload_hash: HashOf<UnsupportedMergeSidecarLifecyclePayloadV2>,
}

#[cfg(test)]
impl UnsupportedMergeSidecarLifecycleSnapshotV2 {
    fn new(payload: UnsupportedMergeSidecarLifecyclePayloadV2) -> Self {
        let payload_hash = HashOf::new(&payload);
        Self {
            payload,
            payload_hash,
        }
    }
}

/// The current format fingerprints the canonical responder roster and the independently
/// bounded stream, logical-gate, and authenticated-attempt tables.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
#[norito(deny_unknown_fields)]
struct MergeSidecarLifecycleGeometryV3 {
    runtime: MergeSidecarRuntimeGeometryV3,
    server_roster_digest: MergeSidecarRosterDigest,
    server_stream_capacity: u64,
    server_request_gate_capacity: u64,
    server_request_attempt_capacity: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
#[norito(deny_unknown_fields)]
struct MergeSidecarLifecyclePayloadV3 {
    version: u8,
    /// Monotonic root-level commit generation owned by the journal.
    root_generation: u64,
    geometry: MergeSidecarLifecycleGeometryV3,
    next_stream_epoch: u64,
    server_service_generation: CertifiedMergeSidecarServiceGenerationV1,
    /// Last requester selected by the durable two-level materialization
    /// scheduler. Selection resumes strictly after this requester and wraps.
    materialization_requester_cursor: Option<PeerId>,
    request_streams: Vec<RequestStreamLifecycleV3>,
    server_streams: Vec<ServerStreamLifecycleV3>,
    server_request_gates: Vec<ServerRequestGateLifecycleV3>,
}

#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
#[norito(deny_unknown_fields)]
struct MergeSidecarLifecycleSnapshotV3 {
    payload: MergeSidecarLifecyclePayloadV3,
    payload_hash: HashOf<MergeSidecarLifecyclePayloadV3>,
}

impl MergeSidecarLifecycleSnapshotV3 {
    fn new(payload: MergeSidecarLifecyclePayloadV3) -> Self {
        let payload_hash = HashOf::new(&payload);
        Self {
            payload,
            payload_hash,
        }
    }

    fn integrity_is_valid(&self) -> bool {
        self.payload_hash == HashOf::new(&self.payload)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
#[norito(deny_unknown_fields)]
struct MergeSidecarLifecycleRootHighWaterV3 {
    version: u8,
    root_generation: u64,
    /// `None` only for the durably published generation-zero bootstrap
    /// sentinel. Every committed state generation carries its exact snapshot
    /// hash.
    snapshot_hash: Option<HashOf<MergeSidecarLifecycleSnapshotV3>>,
}

impl MergeSidecarLifecycleRootHighWaterV3 {
    fn bootstrap() -> Self {
        Self {
            version: LIFECYCLE_JOURNAL_VERSION_V3,
            root_generation: 0,
            snapshot_hash: None,
        }
    }

    fn new(snapshot: &MergeSidecarLifecycleSnapshotV3) -> Self {
        debug_assert_ne!(
            snapshot.payload.root_generation, 0,
            "a committed lifecycle snapshot cannot use the bootstrap generation"
        );
        Self {
            version: LIFECYCLE_JOURNAL_VERSION_V3,
            root_generation: snapshot.payload.root_generation,
            snapshot_hash: Some(HashOf::new(snapshot)),
        }
    }

    fn is_bootstrap(&self) -> bool {
        self.version == LIFECYCLE_JOURNAL_VERSION_V3
            && self.root_generation == 0
            && self.snapshot_hash.is_none()
    }

    fn matches(&self, snapshot: &MergeSidecarLifecycleSnapshotV3) -> bool {
        self.version == LIFECYCLE_JOURNAL_VERSION_V3
            && self.root_generation != 0
            && self.root_generation == snapshot.payload.root_generation
            && self.snapshot_hash.as_ref() == Some(&HashOf::new(snapshot))
    }
}

#[cfg(unix)]
type LifecycleArtifactIdentity = (u64, u64);
#[cfg(windows)]
type LifecycleArtifactIdentity = (Option<u32>, Option<u64>);
#[cfg(not(any(unix, windows)))]
type LifecycleArtifactIdentity = ();

#[cfg(unix)]
type LifecycleArtifactRevision = (u64, i64, i64, i64, i64, u64, u32, u32, u32);
#[cfg(windows)]
type LifecycleArtifactRevision = (u64, u64, u64, u32, Option<u32>);
#[cfg(not(any(unix, windows)))]
type LifecycleArtifactRevision = ();

#[cfg(unix)]
fn lifecycle_artifact_identity(metadata: &fs::Metadata) -> LifecycleArtifactIdentity {
    use std::os::unix::fs::MetadataExt as _;

    (metadata.dev(), metadata.ino())
}

#[cfg(windows)]
fn lifecycle_artifact_identity(metadata: &fs::Metadata) -> LifecycleArtifactIdentity {
    use std::os::windows::fs::MetadataExt as _;

    (metadata.volume_serial_number(), metadata.file_index())
}

#[cfg(not(any(unix, windows)))]
fn lifecycle_artifact_identity(_metadata: &fs::Metadata) -> LifecycleArtifactIdentity {}

#[cfg(unix)]
fn lifecycle_artifact_revision(metadata: &fs::Metadata) -> LifecycleArtifactRevision {
    use std::os::unix::fs::MetadataExt as _;

    (
        metadata.len(),
        metadata.mtime(),
        metadata.mtime_nsec(),
        metadata.ctime(),
        metadata.ctime_nsec(),
        metadata.nlink(),
        metadata.mode(),
        metadata.uid(),
        metadata.gid(),
    )
}

#[cfg(windows)]
fn lifecycle_artifact_revision(metadata: &fs::Metadata) -> LifecycleArtifactRevision {
    use std::os::windows::fs::MetadataExt as _;

    (
        metadata.file_size(),
        metadata.creation_time(),
        metadata.last_write_time(),
        metadata.file_attributes(),
        metadata.number_of_links(),
    )
}

#[cfg(not(any(unix, windows)))]
fn lifecycle_artifact_revision(_metadata: &fs::Metadata) -> LifecycleArtifactRevision {}

#[cfg(unix)]
const fn lifecycle_artifact_identity_available(_identity: LifecycleArtifactIdentity) -> bool {
    true
}

#[cfg(windows)]
const fn lifecycle_artifact_identity_available(identity: LifecycleArtifactIdentity) -> bool {
    identity.0.is_some() && identity.1.is_some()
}

#[cfg(not(any(unix, windows)))]
const fn lifecycle_artifact_identity_available(_identity: LifecycleArtifactIdentity) -> bool {
    false
}

fn lifecycle_artifact_is_single_link(metadata: &fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;

        metadata.nlink() == 1
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;

        metadata.number_of_links() == Some(1)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = metadata;
        false
    }
}

#[cfg(windows)]
fn lifecycle_artifact_is_reparse_point(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt as _;

    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn lifecycle_artifact_is_reparse_point(_metadata: &fs::Metadata) -> bool {
    false
}

fn lifecycle_artifact_metadata_unchanged(left: &fs::Metadata, right: &fs::Metadata) -> bool {
    let identity = lifecycle_artifact_identity(left);
    lifecycle_artifact_identity_available(identity)
        && identity == lifecycle_artifact_identity(right)
        && lifecycle_artifact_revision(left) == lifecycle_artifact_revision(right)
}

fn verify_open_lifecycle_directory(
    path: &Path,
    directory: &File,
) -> Result<LifecycleArtifactIdentity, MergeSidecarError> {
    let path_metadata = fs::symlink_metadata(path)
        .map_err(|error| MergeSidecarError::LifecycleJournal(error.to_string()))?;
    let opened = directory
        .metadata()
        .map_err(|error| MergeSidecarError::LifecycleJournal(error.to_string()))?;
    let path_identity = lifecycle_artifact_identity(&path_metadata);
    let opened_identity = lifecycle_artifact_identity(&opened);
    if path_metadata.file_type().is_symlink()
        || opened.file_type().is_symlink()
        || lifecycle_artifact_is_reparse_point(&path_metadata)
        || lifecycle_artifact_is_reparse_point(&opened)
        || !path_metadata.is_dir()
        || !opened.is_dir()
        || !lifecycle_artifact_identity_available(path_identity)
        || !lifecycle_artifact_identity_available(opened_identity)
        || path_identity != opened_identity
    {
        return Err(MergeSidecarError::LifecycleJournal(format!(
            "lifecycle journal directory {} is indirect or changed identity",
            path.display()
        )));
    }
    Ok(opened_identity)
}

#[cfg(any(unix, windows))]
fn open_lifecycle_directory(path: &Path) -> Result<File, MergeSidecarError> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;

        options.custom_flags(
            (rustix::fs::OFlags::DIRECTORY | rustix::fs::OFlags::NOFOLLOW).bits() as i32,
        );
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;

        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        // `FlushFileBuffers`, which backs `File::sync_all`, requires a
        // write-capable directory handle on Windows.
        options.write(true);
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS);
    }
    let directory = options
        .open(path)
        .map_err(|error| MergeSidecarError::LifecycleJournal(error.to_string()))?;
    verify_open_lifecycle_directory(path, &directory)?;
    Ok(directory)
}

#[cfg(not(any(unix, windows)))]
fn open_lifecycle_directory(_path: &Path) -> Result<File, MergeSidecarError> {
    Err(MergeSidecarError::LifecycleJournal(
        "durable lifecycle directory synchronization is unsupported on this platform".to_owned(),
    ))
}

fn verify_open_lifecycle_regular(
    path: &Path,
    file: &File,
    artifact: &str,
) -> Result<(fs::Metadata, fs::Metadata), MergeSidecarError> {
    let path_metadata = fs::symlink_metadata(path)
        .map_err(|error| MergeSidecarError::LifecycleJournal(error.to_string()))?;
    let opened = file
        .metadata()
        .map_err(|error| MergeSidecarError::LifecycleJournal(error.to_string()))?;
    let path_identity = lifecycle_artifact_identity(&path_metadata);
    let opened_identity = lifecycle_artifact_identity(&opened);
    if path_metadata.file_type().is_symlink()
        || opened.file_type().is_symlink()
        || lifecycle_artifact_is_reparse_point(&path_metadata)
        || lifecycle_artifact_is_reparse_point(&opened)
        || !path_metadata.is_file()
        || !opened.is_file()
        || !lifecycle_artifact_identity_available(path_identity)
        || !lifecycle_artifact_identity_available(opened_identity)
    {
        return Err(MergeSidecarError::LifecycleJournal(format!(
            "unsafe lifecycle {artifact} artifact {}",
            path.display()
        )));
    }
    if path_identity != opened_identity {
        return Err(MergeSidecarError::LifecycleJournal(format!(
            "lifecycle {artifact} changed identity while its handle was open"
        )));
    }
    if !lifecycle_artifact_is_single_link(&path_metadata)
        || !lifecycle_artifact_is_single_link(&opened)
    {
        return Err(MergeSidecarError::LifecycleJournal(format!(
            "unsafe lifecycle {artifact} artifact {}",
            path.display()
        )));
    }
    Ok((path_metadata, opened))
}

#[cfg(any(unix, windows))]
fn open_lifecycle_regular(path: &Path, artifact: &str) -> Result<File, MergeSidecarError> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;

        options.custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;

        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options
        .open(path)
        .map_err(|error| MergeSidecarError::LifecycleJournal(error.to_string()))?;
    verify_open_lifecycle_regular(path, &file, artifact)?;
    Ok(file)
}

#[cfg(not(any(unix, windows)))]
fn open_lifecycle_regular(_path: &Path, _artifact: &str) -> Result<File, MergeSidecarError> {
    Err(MergeSidecarError::LifecycleJournal(
        "durable lifecycle regular-file identity is unsupported on this platform".to_owned(),
    ))
}

/// Integrity-bound lifecycle state committed by one root-level high-water.
///
/// Successive snapshots alternate between two state slots. A slot is fsynced
/// before the root marker selects it, so an interrupted update either reopens
/// the exact predecessor or the exact successor. Selected artifacts are read
/// through no-follow handles and must retain one direct filesystem identity,
/// revision, and link from open through the bounded read. Known regular temp
/// files are discarded only after one selected pair passes transport-level
/// validation; non-regular artifacts fail closed. One process must own this
/// journal exclusively.
///
/// The root marker is first published as a generation-zero bootstrap sentinel,
/// before the state directory exists. A missing root is therefore always
/// corruption; an interrupted first commit validates its complete state before
/// selecting it.
///
/// The root marker is the local trust anchor, not an external monotonic
/// counter. Rolling back or replacing that marker (including restoring the
/// bootstrap sentinel), or rolling back the entire store root, is outside the
/// rollback guarantee.
#[derive(Debug)]
struct MergeSidecarLifecycleJournal {
    store_root: PathBuf,
    directory: PathBuf,
    max_snapshot_bytes: usize,
    committed: Option<MergeSidecarLifecycleRootHighWaterV3>,
    poisoned: bool,
    #[cfg(test)]
    fail_after_state_replace_before_directory_sync: bool,
    #[cfg(test)]
    fail_after_state_publish: bool,
    #[cfg(test)]
    fail_after_root_replace_before_store_sync: bool,
    #[cfg(test)]
    fail_after_root_publish: bool,
}

impl MergeSidecarLifecycleJournal {
    fn open(
        store_root: &Path,
        max_snapshot_bytes: usize,
    ) -> Result<(Self, Option<MergeSidecarLifecycleSnapshotV3>), MergeSidecarError> {
        for legacy in LEGACY_LIFECYCLE_JOURNAL_DIRS {
            let legacy = store_root.join(legacy);
            match fs::symlink_metadata(&legacy) {
                Ok(_) => {
                    return Err(MergeSidecarError::LifecycleJournal(format!(
                        "unsupported legacy lifecycle journal {}",
                        legacy.display()
                    )));
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(MergeSidecarError::LifecycleJournal(error.to_string()));
                }
            }
        }

        let directory = store_root.join(LIFECYCLE_JOURNAL_DIR);
        let directory_exists = match fs::symlink_metadata(&directory) {
            Ok(metadata)
                if metadata.file_type().is_dir()
                    && !metadata.file_type().is_symlink()
                    && !lifecycle_artifact_is_reparse_point(&metadata) =>
            {
                // Validate the live directory handle even when a no-op reopen
                // would otherwise perform no directory fsync. In particular,
                // a Windows junction is a directory but not an admissible
                // lifecycle owner.
                drop(open_lifecycle_directory(&directory)?);
                true
            }
            Ok(_) => {
                return Err(MergeSidecarError::LifecycleJournal(format!(
                    "unsafe lifecycle journal directory {}",
                    directory.display()
                )));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Err(error) => {
                return Err(MergeSidecarError::LifecycleJournal(error.to_string()));
            }
        };

        let mut journal = Self {
            store_root: store_root.to_path_buf(),
            directory,
            max_snapshot_bytes,
            committed: None,
            poisoned: false,
            #[cfg(test)]
            fail_after_state_replace_before_directory_sync: false,
            #[cfg(test)]
            fail_after_state_publish: false,
            #[cfg(test)]
            fail_after_root_replace_before_store_sync: false,
            #[cfg(test)]
            fail_after_root_publish: false,
        };

        let marker_exists = Self::artifact_exists(&journal.root_high_water_path())?;
        match (directory_exists, marker_exists) {
            (false, false) => {
                journal.publish_bootstrap_marker()?;
                fs::create_dir(&journal.directory)
                    .map_err(|error| MergeSidecarError::LifecycleJournal(error.to_string()))?;
                Self::sync_directory(store_root)?;
                Ok((journal, None))
            }
            (false, true) => {
                let marker = journal.decode_root_high_water(&journal.root_high_water_path())?;
                if !marker.is_bootstrap() {
                    return Err(MergeSidecarError::LifecycleJournal(
                        "committed lifecycle root high-water survived without its V3 directory"
                            .to_owned(),
                    ));
                }
                fs::create_dir(&journal.directory)
                    .map_err(|error| MergeSidecarError::LifecycleJournal(error.to_string()))?;
                Self::sync_directory(store_root)?;
                journal.committed = Some(marker);
                Ok((journal, None))
            }
            (true, false) => Err(MergeSidecarError::LifecycleJournal(
                "V3 lifecycle directory survived without its root high-water".to_owned(),
            )),
            (true, true) => {
                let marker = journal.decode_root_high_water(&journal.root_high_water_path())?;
                if marker.is_bootstrap() {
                    journal.committed = Some(marker);
                    let candidate = journal.bootstrap_candidate()?;
                    return Ok((journal, candidate));
                }
                let (snapshot, marker) = journal.load_pair_strict()?;
                journal.committed = Some(marker);
                Ok((journal, Some(snapshot)))
            }
        }
    }

    #[cfg(test)]
    fn state_path(&self) -> PathBuf {
        let generation = self
            .committed
            .as_ref()
            .map_or(1, |marker| marker.root_generation.max(1));
        self.state_path_for_generation(generation)
    }

    fn state_path_for_generation(&self, generation: u64) -> PathBuf {
        let slot = usize::from((generation & 1) != 0);
        self.directory.join(LIFECYCLE_JOURNAL_SLOT_FILES[slot])
    }

    fn temp_path(&self) -> PathBuf {
        self.directory.join(LIFECYCLE_JOURNAL_TEMP)
    }

    fn root_high_water_path(&self) -> PathBuf {
        self.store_root.join(LIFECYCLE_ROOT_HIGH_WATER_FILE)
    }

    fn root_high_water_temp_path(&self) -> PathBuf {
        self.store_root.join(LIFECYCLE_ROOT_HIGH_WATER_TEMP)
    }

    fn publish_bootstrap_marker(&mut self) -> Result<(), MergeSidecarError> {
        Self::remove_regular_artifact(
            &self.root_high_water_temp_path(),
            &self.store_root,
            "root high-water temp",
        )?;
        let marker = MergeSidecarLifecycleRootHighWaterV3::bootstrap();
        let marker_bytes = norito::to_bytes(&marker)
            .map_err(|error| MergeSidecarError::LifecycleJournal(error.to_string()))?;
        if marker_bytes.is_empty() || marker_bytes.len() > LIFECYCLE_ROOT_HIGH_WATER_MAX_BYTES {
            return Err(MergeSidecarError::LifecycleJournal(
                "lifecycle bootstrap marker exceeds its geometry".to_owned(),
            ));
        }
        Self::write_new_synced(&self.root_high_water_temp_path(), &marker_bytes)?;
        Self::persist_atomic_replacement(
            &self.root_high_water_temp_path(),
            &self.root_high_water_path(),
        )?;
        Self::sync_directory(&self.store_root)?;
        self.committed = Some(marker);
        Ok(())
    }

    fn bootstrap_candidate(
        &self,
    ) -> Result<Option<MergeSidecarLifecycleSnapshotV3>, MergeSidecarError> {
        self.validate_directory_entries()?;
        let even_slot = self.state_path_for_generation(0);
        if Self::artifact_exists(&even_slot)? {
            return Err(MergeSidecarError::LifecycleJournal(
                "bootstrap lifecycle root retained a non-initial state slot".to_owned(),
            ));
        }
        let initial_path = self.state_path_for_generation(1);
        if !Self::artifact_exists(&initial_path)? {
            return Ok(None);
        }
        let snapshot = self.decode_snapshot(&initial_path)?;
        if snapshot.payload.root_generation != 1 {
            return Err(MergeSidecarError::LifecycleJournal(
                "bootstrap lifecycle candidate is not generation one".to_owned(),
            ));
        }
        Ok(Some(snapshot))
    }

    /// Publish or clean a selected snapshot only after it has passed all
    /// transport-level geometry and semantic validation.
    fn finalize_validated_open(
        &mut self,
        validated: Option<&MergeSidecarLifecycleSnapshotV3>,
    ) -> Result<(), MergeSidecarError> {
        let Some(committed) = self.committed.clone() else {
            return Err(MergeSidecarError::LifecycleJournal(
                "restored lifecycle journal has no committed root".to_owned(),
            ));
        };
        if committed.is_bootstrap() {
            let live = self.decode_root_high_water(&self.root_high_water_path())?;
            if live != committed {
                return Err(MergeSidecarError::LifecycleJournal(
                    "bootstrap lifecycle root changed during validation".to_owned(),
                ));
            }
            match validated {
                Some(snapshot) => {
                    let live_snapshot = self.decode_snapshot(&self.state_path_for_generation(1))?;
                    if snapshot.payload.root_generation != 1 || &live_snapshot != snapshot {
                        return Err(MergeSidecarError::LifecycleJournal(
                            "bootstrap lifecycle candidate changed during validation".to_owned(),
                        ));
                    }
                    self.validate_known_temps()?;
                    // The candidate may have survived a crash after its atomic
                    // slot replacement but before the state-directory fsync.
                    // Make that directory entry durable before the root adopts
                    // it.
                    Self::sync_directory(&self.directory)?;
                    Self::remove_regular_artifact(
                        &self.root_high_water_temp_path(),
                        &self.store_root,
                        "root high-water temp",
                    )?;
                    let marker = MergeSidecarLifecycleRootHighWaterV3::new(snapshot);
                    let marker_bytes = norito::to_bytes(&marker)
                        .map_err(|error| MergeSidecarError::LifecycleJournal(error.to_string()))?;
                    if marker_bytes.is_empty()
                        || marker_bytes.len() > LIFECYCLE_ROOT_HIGH_WATER_MAX_BYTES
                    {
                        return Err(MergeSidecarError::LifecycleJournal(
                            "lifecycle root high-water exceeds its geometry".to_owned(),
                        ));
                    }
                    Self::write_new_synced(&self.root_high_water_temp_path(), &marker_bytes)?;
                    Self::persist_atomic_replacement(
                        &self.root_high_water_temp_path(),
                        &self.root_high_water_path(),
                    )?;
                    Self::sync_directory(&self.store_root)?;
                    self.committed = Some(marker);
                    Self::remove_regular_artifact(
                        &self.temp_path(),
                        &self.directory,
                        "state temp",
                    )?;
                }
                None => {
                    if self.bootstrap_candidate()?.is_some() {
                        return Err(MergeSidecarError::LifecycleJournal(
                            "bootstrap lifecycle candidate appeared during validation".to_owned(),
                        ));
                    }
                    self.discard_uncommitted_temps()?;
                }
            }
            return Ok(());
        }
        let Some(validated) = validated else {
            return Err(MergeSidecarError::LifecycleJournal(
                "committed lifecycle root has no validated snapshot".to_owned(),
            ));
        };
        let (live_snapshot, live_marker) = self.load_pair_strict()?;
        if live_marker != committed || &live_snapshot != validated {
            return Err(MergeSidecarError::LifecycleJournal(
                "committed lifecycle pair changed during validation".to_owned(),
            ));
        }
        self.validate_known_temps()?;
        Self::validate_regular_artifact_if_present(
            &self.state_path_for_generation(committed.root_generation ^ 1),
            "uncommitted state slot",
        )?;
        // A prior process may have crashed after atomically replacing either
        // selected artifact but before syncing its parent. Cement the selected
        // state first and then its root before deleting the predecessor or any
        // publication debris. Otherwise a second crash could roll the root
        // directory entry back after startup has already removed the state it
        // names.
        Self::sync_directory(&self.directory)?;
        Self::sync_directory(&self.store_root)?;
        self.discard_uncommitted_temps()?;
        self.discard_inactive_slot()
    }

    fn sync_directory(path: &Path) -> Result<(), MergeSidecarError> {
        let directory = open_lifecycle_directory(path)?;
        let identity = verify_open_lifecycle_directory(path, &directory)?;
        directory
            .sync_all()
            .map_err(|error| MergeSidecarError::LifecycleJournal(error.to_string()))?;
        if verify_open_lifecycle_directory(path, &directory)? != identity {
            return Err(MergeSidecarError::LifecycleJournal(format!(
                "lifecycle journal directory {} changed while synchronizing",
                path.display()
            )));
        }
        Ok(())
    }

    fn artifact_exists(path: &Path) -> Result<bool, MergeSidecarError> {
        match fs::symlink_metadata(path) {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(MergeSidecarError::LifecycleJournal(error.to_string())),
        }
    }

    fn reject_artifact_if_present(path: &Path, artifact: &str) -> Result<(), MergeSidecarError> {
        if Self::artifact_exists(path)? {
            return Err(MergeSidecarError::LifecycleJournal(format!(
                "unsafe lifecycle journal temp artifact: incomplete {artifact} {} requires operator recovery",
                path.display()
            )));
        }
        Ok(())
    }

    fn reject_known_temps(&self) -> Result<(), MergeSidecarError> {
        Self::reject_artifact_if_present(&self.temp_path(), "state temp")?;
        Self::reject_artifact_if_present(&self.root_high_water_temp_path(), "root high-water temp")
    }

    fn remove_regular_artifact(
        path: &Path,
        parent: &Path,
        artifact: &str,
    ) -> Result<(), MergeSidecarError> {
        if !Self::validate_regular_artifact_if_present(path, artifact)? {
            return Ok(());
        }
        fs::remove_file(path)
            .map_err(|error| MergeSidecarError::LifecycleJournal(error.to_string()))?;
        Self::sync_directory(parent)
    }

    fn validate_regular_artifact_if_present(
        path: &Path,
        artifact: &str,
    ) -> Result<bool, MergeSidecarError> {
        let metadata = match fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => {
                return Err(MergeSidecarError::LifecycleJournal(error.to_string()));
            }
        };
        if metadata.file_type().is_symlink()
            || lifecycle_artifact_is_reparse_point(&metadata)
            || !metadata.file_type().is_file()
        {
            return Err(MergeSidecarError::LifecycleJournal(format!(
                "unsafe lifecycle {artifact} artifact {}",
                path.display()
            )));
        }
        Ok(true)
    }

    fn validate_known_temps(&self) -> Result<(), MergeSidecarError> {
        Self::validate_regular_artifact_if_present(&self.temp_path(), "state temp")?;
        Self::validate_regular_artifact_if_present(
            &self.root_high_water_temp_path(),
            "root high-water temp",
        )?;
        Ok(())
    }

    fn discard_uncommitted_temps(&self) -> Result<(), MergeSidecarError> {
        self.validate_known_temps()?;
        Self::remove_regular_artifact(&self.temp_path(), &self.directory, "state temp")?;
        Self::remove_regular_artifact(
            &self.root_high_water_temp_path(),
            &self.store_root,
            "root high-water temp",
        )
    }

    fn discard_inactive_slot(&self) -> Result<(), MergeSidecarError> {
        let Some(committed) = &self.committed else {
            return Ok(());
        };
        let inactive_generation = committed.root_generation ^ 1;
        Self::remove_regular_artifact(
            &self.state_path_for_generation(inactive_generation),
            &self.directory,
            "uncommitted state slot",
        )
    }

    fn validate_directory_entries(&self) -> Result<(), MergeSidecarError> {
        for entry in fs::read_dir(&self.directory)
            .map_err(|error| MergeSidecarError::LifecycleJournal(error.to_string()))?
        {
            let entry =
                entry.map_err(|error| MergeSidecarError::LifecycleJournal(error.to_string()))?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if !LIFECYCLE_JOURNAL_SLOT_FILES.contains(&name.as_ref())
                && name != LIFECYCLE_JOURNAL_TEMP
            {
                return Err(MergeSidecarError::LifecycleJournal(format!(
                    "unknown artifact in V3 lifecycle directory: {}",
                    entry.path().display()
                )));
            }
        }
        Ok(())
    }

    fn read_bounded_regular(
        path: &Path,
        max_bytes: usize,
        artifact: &str,
    ) -> Result<Vec<u8>, MergeSidecarError> {
        let path_before = fs::symlink_metadata(path)
            .map_err(|error| MergeSidecarError::LifecycleJournal(error.to_string()))?;
        if path_before.file_type().is_symlink()
            || lifecycle_artifact_is_reparse_point(&path_before)
            || !path_before.file_type().is_file()
            || !lifecycle_artifact_is_single_link(&path_before)
        {
            return Err(MergeSidecarError::LifecycleJournal(format!(
                "unsafe lifecycle {artifact} artifact {}",
                path.display()
            )));
        }
        let len = usize::try_from(path_before.len()).map_err(|_| {
            MergeSidecarError::LifecycleJournal(format!(
                "lifecycle {artifact} length is not representable"
            ))
        })?;
        if len == 0 || len > max_bytes {
            return Err(MergeSidecarError::LifecycleJournal(format!(
                "lifecycle {artifact} length exceeds its geometry"
            )));
        }
        let mut file = open_lifecycle_regular(path, artifact)?;
        let (path_opened, opened_before) = verify_open_lifecycle_regular(path, &file, artifact)?;
        if !lifecycle_artifact_metadata_unchanged(&path_before, &path_opened)
            || !lifecycle_artifact_metadata_unchanged(&path_before, &opened_before)
        {
            return Err(MergeSidecarError::LifecycleJournal(format!(
                "lifecycle {artifact} changed while opening"
            )));
        }

        let read_limit = u64::try_from(max_bytes)
            .unwrap_or(u64::MAX)
            .saturating_add(1);
        let mut bytes = Vec::with_capacity(len);
        Read::by_ref(&mut file)
            .take(read_limit)
            .read_to_end(&mut bytes)
            .map_err(|error| MergeSidecarError::LifecycleJournal(error.to_string()))?;
        let (path_after, opened_after) = verify_open_lifecycle_regular(path, &file, artifact)?;
        let bytes_len = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        if bytes.is_empty()
            || bytes.len() > max_bytes
            || opened_after.len() != bytes_len
            || !lifecycle_artifact_metadata_unchanged(&opened_before, &opened_after)
            || !lifecycle_artifact_metadata_unchanged(&opened_before, &path_after)
        {
            return Err(MergeSidecarError::LifecycleJournal(format!(
                "lifecycle {artifact} changed while reading"
            )));
        }
        Ok(bytes)
    }

    fn decode_snapshot(
        &self,
        path: &Path,
    ) -> Result<MergeSidecarLifecycleSnapshotV3, MergeSidecarError> {
        let bytes = Self::read_bounded_regular(path, self.max_snapshot_bytes, "journal state")?;
        let snapshot = norito::decode_from_bytes::<MergeSidecarLifecycleSnapshotV3>(&bytes)
            .map_err(|_| {
                MergeSidecarError::LifecycleJournal(
                    "unsupported or corrupt V3 lifecycle journal; migration is not supported"
                        .to_owned(),
                )
            })?;
        let canonical = norito::to_bytes(&snapshot)
            .map_err(|error| MergeSidecarError::LifecycleJournal(error.to_string()))?;
        if canonical != bytes {
            return Err(MergeSidecarError::LifecycleJournal(
                "V3 lifecycle journal is not canonical Norito".to_owned(),
            ));
        }
        if snapshot.payload.version != LIFECYCLE_JOURNAL_VERSION_V3
            || snapshot.payload.root_generation == 0
        {
            return Err(MergeSidecarError::LifecycleJournal(
                "unsupported lifecycle journal version or zero root generation; migration is not supported"
                    .to_owned(),
            ));
        }
        if !snapshot.integrity_is_valid() {
            return Err(MergeSidecarError::LifecycleJournal(
                "lifecycle journal payload digest mismatch".to_owned(),
            ));
        }
        Ok(snapshot)
    }

    fn decode_root_high_water(
        &self,
        path: &Path,
    ) -> Result<MergeSidecarLifecycleRootHighWaterV3, MergeSidecarError> {
        let bytes = Self::read_bounded_regular(
            path,
            LIFECYCLE_ROOT_HIGH_WATER_MAX_BYTES,
            "root high-water",
        )?;
        let marker = norito::decode_from_bytes::<MergeSidecarLifecycleRootHighWaterV3>(&bytes)
            .map_err(|_| {
                MergeSidecarError::LifecycleJournal(
                    "unsupported or corrupt lifecycle root high-water".to_owned(),
                )
            })?;
        let canonical = norito::to_bytes(&marker)
            .map_err(|error| MergeSidecarError::LifecycleJournal(error.to_string()))?;
        let bootstrap_shape = marker.root_generation == 0 && marker.snapshot_hash.is_none();
        let committed_shape = marker.root_generation != 0 && marker.snapshot_hash.is_some();
        if canonical != bytes
            || marker.version != LIFECYCLE_JOURNAL_VERSION_V3
            || !(bootstrap_shape || committed_shape)
        {
            return Err(MergeSidecarError::LifecycleJournal(
                "non-canonical, unsupported, or malformed lifecycle root high-water".to_owned(),
            ));
        }
        Ok(marker)
    }

    fn load_pair_strict(
        &self,
    ) -> Result<
        (
            MergeSidecarLifecycleSnapshotV3,
            MergeSidecarLifecycleRootHighWaterV3,
        ),
        MergeSidecarError,
    > {
        self.validate_directory_entries()?;
        if !Self::artifact_exists(&self.root_high_water_path())? {
            return Err(MergeSidecarError::LifecycleJournal(
                "lifecycle state and root high-water are not both present".to_owned(),
            ));
        }
        let marker = self.decode_root_high_water(&self.root_high_water_path())?;
        if marker.is_bootstrap() {
            return Err(MergeSidecarError::LifecycleJournal(
                "bootstrap lifecycle root does not select a committed state".to_owned(),
            ));
        }
        let state_path = self.state_path_for_generation(marker.root_generation);
        if !Self::artifact_exists(&state_path)? {
            return Err(MergeSidecarError::LifecycleJournal(
                "lifecycle state and root high-water are not both present".to_owned(),
            ));
        }
        let snapshot = self.decode_snapshot(&state_path)?;
        if !marker.matches(&snapshot) {
            return Err(MergeSidecarError::LifecycleJournal(
                "lifecycle state and root high-water generation/hash mismatch".to_owned(),
            ));
        }
        Ok((snapshot, marker))
    }

    fn load(&self) -> Result<Option<MergeSidecarLifecycleSnapshotV3>, MergeSidecarError> {
        self.reject_known_temps()?;
        if !Self::artifact_exists(&self.root_high_water_path())? {
            return Err(MergeSidecarError::LifecycleJournal(
                "lifecycle state and root high-water are not both present".to_owned(),
            ));
        }
        let marker = self.decode_root_high_water(&self.root_high_water_path())?;
        if self.committed.as_ref() != Some(&marker) {
            return Err(MergeSidecarError::LifecycleJournal(
                "lifecycle root high-water changed outside the live journal".to_owned(),
            ));
        }
        if marker.is_bootstrap() {
            self.validate_directory_entries()?;
            for name in LIFECYCLE_JOURNAL_SLOT_FILES {
                if Self::artifact_exists(&self.directory.join(name))? {
                    return Err(MergeSidecarError::LifecycleJournal(
                        "uncommitted lifecycle state appeared beside the live bootstrap root"
                            .to_owned(),
                    ));
                }
            }
            return Ok(None);
        }
        let (snapshot, marker) = self.load_pair_strict()?;
        if self.committed.as_ref() != Some(&marker) {
            return Err(MergeSidecarError::LifecycleJournal(
                "lifecycle root high-water changed outside the live journal".to_owned(),
            ));
        }
        Ok(Some(snapshot))
    }

    fn write_new_synced(path: &Path, bytes: &[u8]) -> Result<(), MergeSidecarError> {
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(path)
            .map_err(|error| MergeSidecarError::LifecycleJournal(error.to_string()))?;
        file.write_all(bytes)
            .map_err(|error| MergeSidecarError::LifecycleJournal(error.to_string()))?;
        file.sync_all()
            .map_err(|error| MergeSidecarError::LifecycleJournal(error.to_string()))
    }

    fn persist_atomic_replacement(
        temporary: &Path,
        destination: &Path,
    ) -> Result<(), MergeSidecarError> {
        // `std::fs::rename` replaces an existing destination on Unix but
        // rejects it on Windows. `TempPath::persist` uses the native atomic
        // replacement operation on both platforms. Preserve a failed temp so
        // startup reconciliation observes the incomplete publication.
        let mut temporary = tempfile::TempPath::try_from_path(temporary)
            .map_err(|error| MergeSidecarError::LifecycleJournal(error.to_string()))?;
        temporary.disable_cleanup(true);
        temporary
            .persist(destination)
            .map_err(|error| MergeSidecarError::LifecycleJournal(error.error.to_string()))
    }

    fn live_generation(&self) -> Result<u64, MergeSidecarError> {
        let on_disk = self.load()?;
        match (&self.committed, on_disk.as_ref()) {
            (Some(committed), None) if committed.is_bootstrap() => Ok(0),
            (Some(committed), Some(snapshot)) if committed.matches(snapshot) => {
                Ok(committed.root_generation)
            }
            (None, None) | (None, Some(_)) | (Some(_), None) | (Some(_), Some(_)) => {
                Err(MergeSidecarError::LifecycleJournal(
                    "live lifecycle journal differs from its committed root".to_owned(),
                ))
            }
        }
    }

    fn preflight_next_commit(&mut self) -> Result<(), MergeSidecarError> {
        if self.poisoned {
            return Err(MergeSidecarError::LifecycleJournal(
                "lifecycle journal requires process restart".to_owned(),
            ));
        }
        let result = (|| {
            self.live_generation()?
                .checked_add(1)
                .filter(|generation| *generation != 0)
                .ok_or_else(|| {
                    MergeSidecarError::LifecycleJournal(
                        "lifecycle root generation exhausted".to_owned(),
                    )
                })?;
            Ok(())
        })();
        if result.is_err() {
            self.poisoned = true;
        }
        result
    }

    fn persist_next(
        &mut self,
        mut snapshot: MergeSidecarLifecycleSnapshotV3,
    ) -> Result<MergeSidecarLifecycleSnapshotV3, MergeSidecarError> {
        if self.poisoned {
            return Err(MergeSidecarError::LifecycleJournal(
                "lifecycle journal requires process restart".to_owned(),
            ));
        }
        let result = (|| {
            let current_generation = self.live_generation()?;
            snapshot.payload.version = LIFECYCLE_JOURNAL_VERSION_V3;
            snapshot.payload.root_generation = current_generation;
            snapshot.payload_hash = HashOf::new(&snapshot.payload);
            if self
                .committed
                .as_ref()
                .is_some_and(|marker| marker.matches(&snapshot))
            {
                return Ok(snapshot);
            }

            let next_generation = current_generation
                .checked_add(1)
                .filter(|generation| *generation != 0)
                .ok_or_else(|| {
                    MergeSidecarError::LifecycleJournal(
                        "lifecycle root generation exhausted".to_owned(),
                    )
                })?;
            snapshot.payload.root_generation = next_generation;
            snapshot.payload_hash = HashOf::new(&snapshot.payload);
            let snapshot_bytes = norito::to_bytes(&snapshot)
                .map_err(|error| MergeSidecarError::LifecycleJournal(error.to_string()))?;
            if snapshot_bytes.is_empty() || snapshot_bytes.len() > self.max_snapshot_bytes {
                return Err(MergeSidecarError::LifecycleJournal(
                    "lifecycle journal snapshot exceeds its geometry".to_owned(),
                ));
            }
            let marker = MergeSidecarLifecycleRootHighWaterV3::new(&snapshot);
            let marker_bytes = norito::to_bytes(&marker)
                .map_err(|error| MergeSidecarError::LifecycleJournal(error.to_string()))?;
            if marker_bytes.is_empty() || marker_bytes.len() > LIFECYCLE_ROOT_HIGH_WATER_MAX_BYTES {
                return Err(MergeSidecarError::LifecycleJournal(
                    "lifecycle root high-water exceeds its geometry".to_owned(),
                ));
            }

            self.reject_known_temps()?;
            Self::write_new_synced(&self.temp_path(), &snapshot_bytes)?;
            let next_state_path = self.state_path_for_generation(next_generation);
            Self::persist_atomic_replacement(&self.temp_path(), &next_state_path)?;
            #[cfg(test)]
            if std::mem::take(&mut self.fail_after_state_replace_before_directory_sync) {
                return Err(MergeSidecarError::LifecycleJournal(
                    "injected failure after lifecycle state replacement but before directory synchronization"
                        .to_owned(),
                ));
            }
            Self::sync_directory(&self.directory)?;
            #[cfg(test)]
            if std::mem::take(&mut self.fail_after_state_publish) {
                return Err(MergeSidecarError::LifecycleJournal(
                    "injected failure after lifecycle state publication".to_owned(),
                ));
            }

            Self::write_new_synced(&self.root_high_water_temp_path(), &marker_bytes)?;
            Self::persist_atomic_replacement(
                &self.root_high_water_temp_path(),
                &self.root_high_water_path(),
            )?;
            #[cfg(test)]
            if std::mem::take(&mut self.fail_after_root_replace_before_store_sync) {
                return Err(MergeSidecarError::LifecycleJournal(
                    "injected failure after lifecycle root replacement but before store synchronization"
                        .to_owned(),
                ));
            }
            Self::sync_directory(&self.store_root)?;
            #[cfg(test)]
            if std::mem::take(&mut self.fail_after_root_publish) {
                return Err(MergeSidecarError::LifecycleJournal(
                    "injected failure after lifecycle root publication".to_owned(),
                ));
            }
            self.committed = Some(marker);
            // The root marker is the sole commit point. Once it is durable,
            // the predecessor slot is no longer needed for crash recovery.
            // Cleanup is best-effort because the successor is already
            // committed and returning an error would misreport its outcome.
            let predecessor_path = self.state_path_for_generation(current_generation);
            if Self::artifact_exists(&predecessor_path).unwrap_or(false)
                && fs::remove_file(&predecessor_path).is_ok()
            {
                let _ = Self::sync_directory(&self.directory);
            }
            Ok(snapshot)
        })();
        if result.is_err() {
            self.poisoned = true;
        }
        result
    }
}

/// Unambiguous process-local encoding used only by reliable-flush projections.
///
/// Every component, including fixed-width primitives, carries a u64 length
/// prefix. These bytes never enter Norito, the wire, persistence, or consensus.
#[derive(Default)]
struct ReliableFlushProjectionBytes {
    bytes: Vec<u8>,
}

impl ReliableFlushProjectionBytes {
    fn field(&mut self, bytes: &[u8]) {
        let len = u64::try_from(bytes.len())
            .expect("bounded reliable-flush projection field length fits u64");
        self.bytes.extend_from_slice(&len.to_le_bytes());
        self.bytes.extend_from_slice(bytes);
    }

    fn encoded<T: Encode>(&mut self, value: &T) {
        self.field(&value.encode());
    }

    fn bool(&mut self, value: bool) {
        self.field(&[u8::from(value)]);
    }

    fn u8(&mut self, value: u8) {
        self.field(&[value]);
    }

    fn u64(&mut self, value: u64) {
        self.field(&value.to_le_bytes());
    }

    fn usize(&mut self, value: usize) {
        self.u64(u64::try_from(value).expect("bounded reliable-flush usize fits u64"));
    }

    fn hash(&mut self, value: Hash) {
        self.field(value.as_ref());
    }

    fn typed_hash<T>(&mut self, value: HashOf<T>) {
        self.field(value.as_ref());
    }

    fn source(&mut self, source: &ServerRequestSource) {
        match source {
            ServerRequestSource::Synthetic(peer) => {
                self.u8(1);
                self.encoded(peer);
            }
            ServerRequestSource::Authenticated(key) => {
                self.u8(2);
                self.hash(key.process_local_identity_hash());
            }
            ServerRequestSource::RecoveredAuthenticated(peer) => {
                self.u8(3);
                self.encoded(peer);
            }
        }
    }

    fn cursor(&mut self, cursor: ServerResponseCursor) {
        match cursor {
            ServerResponseCursor::Pending(index) => {
                self.u8(1);
                self.usize(index);
            }
            ServerResponseCursor::Complete => self.u8(2),
        }
    }

    fn pending_chunk(&mut self, pending: Option<&ServerPendingChunkIdentity>) {
        let Some(pending) = pending else {
            self.bool(false);
            return;
        };
        self.bool(true);
        self.hash(pending.request_id);
        self.u64(pending.service_generation.get());
        self.u64(pending.stream_epoch.get());
        self.u64(pending.semantic_sequence.get());
        self.typed_hash(pending.entry_hash);
        self.u64(pending.encoded_len);
        self.u64(pending.epoch_id);
        self.hash(pending.reference_digest);
        self.encoded(&pending.requester);
        self.encoded(&pending.responder);
        self.typed_hash(pending.canonical_response_hash);
        self.typed_hash(pending.sidecar_response_hash);
        self.typed_hash(pending.chunk_hash);
        self.hash(pending.payload_digest);
        self.u64(u64::from(pending.chunk_index));
        self.u64(u64::from(pending.chunk_count));
        self.u8(reliable_flush_topic_tag(pending.topic));
    }

    fn key(&mut self, key: &ServerRequestKey) {
        self.encoded(&key.0);
        self.hash(key.1);
    }

    fn finish(self, domain: &[u8]) -> Hash {
        Hash::new_from_chunks(&[domain, self.bytes.as_slice()])
    }
}

#[derive(Clone, Debug)]
struct ReliableFlushRouteIdentity(NetworkReplyRoute);

impl ReliableFlushRouteIdentity {
    fn capture(route: &NetworkReplyRoute) -> Self {
        Self(route.clone())
    }

    fn digest(&self) -> Hash {
        self.0.process_local_identity_hash()
    }
}

impl PartialEq for ReliableFlushRouteIdentity {
    fn eq(&self, other: &Self) -> bool {
        self.0.same_delivery(&other.0)
    }
}

impl Eq for ReliableFlushRouteIdentity {}

#[derive(Clone, Debug)]
struct ReliableFlushTargetGateResidual {
    key: ServerRequestKey,
    source: ServerRequestSource,
    request_hash: HashOf<CertifiedMergeSidecarRequestV1>,
    service_generation: CertifiedMergeSidecarServiceGenerationV1,
    stream_epoch: CertifiedMergeSidecarStreamEpochV1,
    semantic_sequence: CertifiedMergeSidecarSemanticSequenceV1,
    source_capacity: Option<usize>,
    reply_route: Option<ReliableFlushRouteIdentity>,
    materialization_authorized: bool,
    authorized_materialization_route: Option<ReliableFlushRouteIdentity>,
    materialization_retryable: bool,
}

impl ReliableFlushTargetGateResidual {
    fn capture(
        key: &ServerRequestKey,
        source: &ServerRequestSource,
        gate: &ServerRequestGate,
        attempt: &ServerRequestGateAttempt,
    ) -> Self {
        Self {
            key: key.clone(),
            source: source.clone(),
            request_hash: gate.request_hash,
            service_generation: gate.service_generation,
            stream_epoch: gate.stream_epoch,
            semantic_sequence: gate.semantic_sequence,
            source_capacity: gate.source_capacity,
            reply_route: attempt
                .reply_route
                .as_ref()
                .map(ReliableFlushRouteIdentity::capture),
            materialization_authorized: attempt.materialization_authorized,
            authorized_materialization_route: attempt
                .authorized_materialization_route
                .as_ref()
                .map(ReliableFlushRouteIdentity::capture),
            materialization_retryable: attempt.materialization_retryable,
        }
    }

    fn digest(&self) -> Hash {
        let mut bytes = ReliableFlushProjectionBytes::default();
        bytes.key(&self.key);
        bytes.source(&self.source);
        bytes.typed_hash(self.request_hash);
        bytes.u64(self.service_generation.get());
        bytes.u64(self.stream_epoch.get());
        bytes.u64(self.semantic_sequence.get());
        if let Some(capacity) = self.source_capacity {
            bytes.bool(true);
            bytes.usize(capacity);
        } else {
            bytes.bool(false);
        }
        if let Some(route) = &self.reply_route {
            bytes.bool(true);
            bytes.hash(route.digest());
        } else {
            bytes.bool(false);
        }
        bytes.bool(self.materialization_authorized);
        if let Some(route) = &self.authorized_materialization_route {
            bytes.bool(true);
            bytes.hash(route.digest());
        } else {
            bytes.bool(false);
        }
        bytes.bool(self.materialization_retryable);
        bytes.finish(RELIABLE_FLUSH_TARGET_GATE_DIGEST_DOMAIN)
    }
}

impl PartialEq for ReliableFlushTargetGateResidual {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
            && self.source == other.source
            && self.request_hash == other.request_hash
            && self.service_generation == other.service_generation
            && self.stream_epoch == other.stream_epoch
            && self.semantic_sequence == other.semantic_sequence
            && self.source_capacity == other.source_capacity
            && self.reply_route == other.reply_route
            && self.materialization_authorized == other.materialization_authorized
            && self.authorized_materialization_route == other.authorized_materialization_route
            && self.materialization_retryable == other.materialization_retryable
    }
}

impl Eq for ReliableFlushTargetGateResidual {}

#[derive(Clone, Debug)]
struct ReliableFlushTargetOutboundResidual {
    key: ServerRequestKey,
    source: ServerRequestSource,
    reply_route: Option<ReliableFlushRouteIdentity>,
}

impl ReliableFlushTargetOutboundResidual {
    fn capture(
        key: &ServerRequestKey,
        source: &ServerRequestSource,
        attempt: &OutboundAttempt,
    ) -> Self {
        Self {
            key: key.clone(),
            source: source.clone(),
            reply_route: attempt
                .reply_route
                .as_ref()
                .map(ReliableFlushRouteIdentity::capture),
        }
    }

    fn digest(&self) -> Hash {
        let mut bytes = ReliableFlushProjectionBytes::default();
        bytes.key(&self.key);
        bytes.source(&self.source);
        if let Some(route) = &self.reply_route {
            bytes.bool(true);
            bytes.hash(route.digest());
        } else {
            bytes.bool(false);
        }
        bytes.finish(RELIABLE_FLUSH_TARGET_OUTBOUND_DIGEST_DOMAIN)
    }
}

impl PartialEq for ReliableFlushTargetOutboundResidual {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
            && self.source == other.source
            && self.reply_route == other.reply_route
    }
}

impl Eq for ReliableFlushTargetOutboundResidual {}

#[derive(Clone, Debug)]
struct ReliableFlushChunkArcIdentity {
    message: Arc<CertifiedMergeSidecarMessage>,
    payload_len: usize,
    request_id: Hash,
    service_generation: CertifiedMergeSidecarServiceGenerationV1,
    stream_epoch: CertifiedMergeSidecarStreamEpochV1,
    semantic_sequence: CertifiedMergeSidecarSemanticSequenceV1,
    entry_hash: HashOf<MergeLedgerEntry>,
    encoded_len: u64,
    epoch_id: u64,
    reference_digest: Hash,
    requester: PeerId,
    responder: PeerId,
    chunk_index: u32,
    chunk_count: u32,
}

impl ReliableFlushChunkArcIdentity {
    fn capture(message: &Arc<CertifiedMergeSidecarMessage>) -> Self {
        let CertifiedMergeSidecarMessage::Chunk(chunk) = message.as_ref() else {
            unreachable!("outbound shared transfer contains only certified chunks")
        };
        Self {
            message: Arc::clone(message),
            payload_len: chunk.bytes.len(),
            request_id: chunk.request_id,
            service_generation: chunk.service_generation,
            stream_epoch: chunk.stream_epoch,
            semantic_sequence: chunk.semantic_sequence,
            entry_hash: chunk.entry_hash,
            encoded_len: chunk.encoded_len,
            epoch_id: chunk.epoch_id,
            reference_digest: chunk.reference_digest,
            requester: chunk.requester.clone(),
            responder: chunk.responder.clone(),
            chunk_index: chunk.chunk_index,
            chunk_count: chunk.chunk_count,
        }
    }

    fn append_to(&self, bytes: &mut ReliableFlushProjectionBytes) {
        bytes.usize(Arc::as_ptr(&self.message) as usize);
        bytes.usize(self.payload_len);
        bytes.hash(self.request_id);
        bytes.u64(self.service_generation.get());
        bytes.u64(self.stream_epoch.get());
        bytes.u64(self.semantic_sequence.get());
        bytes.typed_hash(self.entry_hash);
        bytes.u64(self.encoded_len);
        bytes.u64(self.epoch_id);
        bytes.hash(self.reference_digest);
        bytes.encoded(&self.requester);
        bytes.encoded(&self.responder);
        bytes.u64(u64::from(self.chunk_index));
        bytes.u64(u64::from(self.chunk_count));
    }
}

impl PartialEq for ReliableFlushChunkArcIdentity {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.message, &other.message)
            && self.payload_len == other.payload_len
            && self.request_id == other.request_id
            && self.service_generation == other.service_generation
            && self.stream_epoch == other.stream_epoch
            && self.semantic_sequence == other.semantic_sequence
            && self.entry_hash == other.entry_hash
            && self.encoded_len == other.encoded_len
            && self.epoch_id == other.epoch_id
            && self.reference_digest == other.reference_digest
            && self.requester == other.requester
            && self.responder == other.responder
            && self.chunk_index == other.chunk_index
            && self.chunk_count == other.chunk_count
    }
}

impl Eq for ReliableFlushChunkArcIdentity {}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ReliableFlushSharedTransferSnapshot {
    request: CertifiedMergeSidecarRequestV1,
    response_len: usize,
    chunks: Vec<ReliableFlushChunkArcIdentity>,
}

impl ReliableFlushSharedTransferSnapshot {
    fn capture(transfer: &OutboundTransfer) -> Self {
        Self {
            request: transfer.request.clone(),
            response_len: transfer.response_len,
            chunks: transfer
                .chunks
                .iter()
                .map(ReliableFlushChunkArcIdentity::capture)
                .collect(),
        }
    }

    fn digest(&self) -> Hash {
        let mut bytes = ReliableFlushProjectionBytes::default();
        bytes.typed_hash(HashOf::new(&self.request));
        bytes.usize(self.response_len);
        bytes.usize(self.chunks.len());
        for chunk in &self.chunks {
            chunk.append_to(&mut bytes);
        }
        bytes.finish(RELIABLE_FLUSH_SHARED_TRANSFER_DIGEST_DOMAIN)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ReliableFlushSiblingGateSnapshot {
    key: ServerRequestKey,
    request_hash: HashOf<CertifiedMergeSidecarRequestV1>,
    service_generation: CertifiedMergeSidecarServiceGenerationV1,
    stream_epoch: CertifiedMergeSidecarStreamEpochV1,
    semantic_sequence: CertifiedMergeSidecarSemanticSequenceV1,
    source_capacity: Option<usize>,
    source: ServerRequestSource,
    reply_route: Option<ReliableFlushRouteIdentity>,
    materialization_authorized: bool,
    authorized_materialization_route: Option<ReliableFlushRouteIdentity>,
    materialization_retryable: bool,
    cursor: ServerResponseCursor,
    pending_flush_chunk: Option<ServerPendingChunkIdentity>,
    inserted: Instant,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ReliableFlushSiblingOutboundSnapshot {
    key: ServerRequestKey,
    source: ServerRequestSource,
    reply_route: Option<ReliableFlushRouteIdentity>,
    next_chunk: usize,
    in_flight_chunk: Option<usize>,
    queued: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ReliableFlushSiblingStateSnapshot {
    gates: Vec<ReliableFlushSiblingGateSnapshot>,
    transfers: Vec<(ServerRequestKey, ReliableFlushSharedTransferSnapshot)>,
    outbound: Vec<ReliableFlushSiblingOutboundSnapshot>,
    order: Vec<OutboundAttemptKey>,
}

impl ReliableFlushSiblingStateSnapshot {
    fn capture(
        transport: &MergeSidecarTransport,
        target_key: &ServerRequestKey,
        target_source: &ServerRequestSource,
    ) -> Self {
        let mut gates = Vec::new();
        for (key, gate) in &transport.server_request_gates {
            for (source, attempt) in &gate.attempts {
                if key == target_key && source == target_source {
                    continue;
                }
                gates.push(ReliableFlushSiblingGateSnapshot {
                    key: key.clone(),
                    request_hash: gate.request_hash,
                    service_generation: gate.service_generation,
                    stream_epoch: gate.stream_epoch,
                    semantic_sequence: gate.semantic_sequence,
                    source_capacity: gate.source_capacity,
                    source: source.clone(),
                    reply_route: attempt
                        .reply_route
                        .as_ref()
                        .map(ReliableFlushRouteIdentity::capture),
                    materialization_authorized: attempt.materialization_authorized,
                    authorized_materialization_route: attempt
                        .authorized_materialization_route
                        .as_ref()
                        .map(ReliableFlushRouteIdentity::capture),
                    materialization_retryable: attempt.materialization_retryable,
                    cursor: attempt.cursor,
                    pending_flush_chunk: attempt.pending_flush_chunk.clone(),
                    inserted: attempt.inserted,
                });
            }
        }

        let mut transfers = Vec::new();
        let mut outbound = Vec::new();
        for (key, transfer) in &transport.outbound {
            let has_sibling = transfer
                .attempts
                .keys()
                .any(|source| key != target_key || source != target_source);
            if has_sibling {
                transfers.push((
                    key.clone(),
                    ReliableFlushSharedTransferSnapshot::capture(transfer),
                ));
            }
            for (source, attempt) in &transfer.attempts {
                if key == target_key && source == target_source {
                    continue;
                }
                outbound.push(ReliableFlushSiblingOutboundSnapshot {
                    key: key.clone(),
                    source: source.clone(),
                    reply_route: attempt
                        .reply_route
                        .as_ref()
                        .map(ReliableFlushRouteIdentity::capture),
                    next_chunk: attempt.next_chunk,
                    in_flight_chunk: attempt.in_flight_chunk,
                    queued: attempt.queued,
                });
            }
        }

        let order = transport
            .outbound_order
            .iter()
            .filter(|(key, source)| key != target_key || source != target_source)
            .cloned()
            .collect();
        Self {
            gates,
            transfers,
            outbound,
            order,
        }
    }

    fn digest(&self) -> Hash {
        let mut bytes = ReliableFlushProjectionBytes::default();
        bytes.usize(self.gates.len());
        for gate in &self.gates {
            bytes.u8(1);
            bytes.key(&gate.key);
            bytes.typed_hash(gate.request_hash);
            bytes.u64(gate.service_generation.get());
            bytes.u64(gate.stream_epoch.get());
            bytes.u64(gate.semantic_sequence.get());
            if let Some(capacity) = gate.source_capacity {
                bytes.bool(true);
                bytes.usize(capacity);
            } else {
                bytes.bool(false);
            }
            bytes.source(&gate.source);
            if let Some(route) = &gate.reply_route {
                bytes.bool(true);
                bytes.hash(route.digest());
            } else {
                bytes.bool(false);
            }
            bytes.bool(gate.materialization_authorized);
            if let Some(route) = &gate.authorized_materialization_route {
                bytes.bool(true);
                bytes.hash(route.digest());
            } else {
                bytes.bool(false);
            }
            bytes.bool(gate.materialization_retryable);
            bytes.cursor(gate.cursor);
            bytes.pending_chunk(gate.pending_flush_chunk.as_ref());
            // `Instant` has no stable, exact byte representation. It remains
            // in the sibling record and is protected by `sibling_records_equal`;
            // it is intentionally absent from this fixed-width digest.
        }
        bytes.usize(self.transfers.len());
        for (key, transfer) in &self.transfers {
            bytes.u8(2);
            bytes.key(key);
            bytes.hash(transfer.digest());
        }
        bytes.usize(self.outbound.len());
        for outbound in &self.outbound {
            bytes.u8(3);
            bytes.key(&outbound.key);
            bytes.source(&outbound.source);
            if let Some(route) = &outbound.reply_route {
                bytes.bool(true);
                bytes.hash(route.digest());
            } else {
                bytes.bool(false);
            }
            bytes.usize(outbound.next_chunk);
            if let Some(in_flight) = outbound.in_flight_chunk {
                bytes.bool(true);
                bytes.usize(in_flight);
            } else {
                bytes.bool(false);
            }
            bytes.bool(outbound.queued);
        }
        bytes.usize(self.order.len());
        for (key, source) in &self.order {
            bytes.u8(4);
            bytes.key(key);
            bytes.source(source);
        }
        bytes.finish(RELIABLE_FLUSH_SIBLING_STATE_DIGEST_DOMAIN)
    }
}

fn reliable_flush_typed_identity<T>(
    domain: u8,
    kind: u8,
    hash: HashOf<T>,
) -> CanonicalIdentityProjection {
    CanonicalIdentityProjection::from_bytes(domain, kind, *hash.as_ref())
}

fn reliable_flush_hash_identity(domain: u8, kind: u8, hash: Hash) -> CanonicalIdentityProjection {
    CanonicalIdentityProjection::from_bytes(domain, kind, *hash.as_ref())
}

fn reliable_flush_peer_identity(peer: &PeerId) -> CanonicalIdentityProjection {
    reliable_flush_typed_identity(IDENTITY_DOMAIN_PEER, IDENTITY_KIND_PEER, HashOf::new(peer))
}

fn reliable_flush_ordinal_halves(ordinal: u128) -> (u64, u64) {
    ((ordinal >> 64) as u64, ordinal as u64)
}

fn reliable_flush_usize(value: usize) -> Result<u64, MergeSidecarError> {
    u64::try_from(value).map_err(|_| {
        MergeSidecarError::FlushIdentityMismatch(
            "sidecar flush application field is not representable as u64",
        )
    })
}

/// Map a network topic to the exact primitive tag consumed by the shared
/// production/Verus reliable-flush kernels.
pub(crate) const fn reliable_flush_topic_tag(topic: Topic) -> u8 {
    match topic {
        Topic::ConsensusSafety => 1,
        Topic::Consensus => 2,
        Topic::ConsensusChunk => 3,
        Topic::ConsensusPayload => 4,
        Topic::Control => 5,
        Topic::BlockSync => 6,
        Topic::TxGossip => 7,
        Topic::TxGossipRestricted => 8,
        Topic::PeerGossip => 9,
        Topic::TrustGossip => 10,
        Topic::Health => 11,
        Topic::Other => 12,
    }
}

#[derive(Debug)]
struct ReliableFlushGateApplicationPlan {
    key: ServerRequestKey,
    source: ServerRequestSource,
    cursor_before: usize,
    pending_marker: ServerPendingChunkIdentity,
    inserted_before: Instant,
    residual_before: ReliableFlushTargetGateResidual,
}

enum ReliableFlushGatePreflight {
    /// A missing, complete, or already-advanced gate is a harmless late receipt.
    ConsumeWithoutMutation,
    Ready(ReliableFlushGateApplicationPlan),
}

#[derive(Debug)]
struct ReliableFlushOutboundAttemptPlan {
    route_active: bool,
    cursor_before: usize,
    in_flight_before: Option<usize>,
    queued_before: bool,
    residual_before: ReliableFlushTargetOutboundResidual,
}

#[derive(Debug)]
struct ReliableFlushOutboundApplicationPlan {
    shared_transfer_before: Option<ReliableFlushSharedTransferSnapshot>,
    shared_transfer_other_attempts_before: bool,
    order_count_before: usize,
    order_rank_before: Option<usize>,
    sibling_order_len_before: usize,
    attempt: Option<ReliableFlushOutboundAttemptPlan>,
}

enum ReliableFlushOutboundPreflight {
    /// Retained outbound state did not belong to this exact source occurrence.
    RejectWithoutClaim,
    Ready(ReliableFlushOutboundApplicationPlan),
}

enum ReliableFlushOutboundAttemptPreflight {
    RejectWithoutClaim,
    Ready(Option<ReliableFlushOutboundAttemptPlan>),
}

#[derive(Debug)]
struct ReliableFlushApplicationPlan {
    gate: ReliableFlushGateApplicationPlan,
    outbound: ReliableFlushOutboundApplicationPlan,
    sibling_state_before: ReliableFlushSiblingStateSnapshot,
    occurrence: ProductionReliableFlushApplicationProjection,
    expected_cursor_after: usize,
    count: usize,
    gate_cursor_before: u64,
    outbound_cursor_before: u64,
    outbound_in_flight_before: u64,
    outbound_order_count_before: u64,
    outbound_order_rank_before: u64,
    sibling_order_len_before: u64,
}

fn reliable_flush_target_order_position(
    order: &VecDeque<OutboundAttemptKey>,
    target_key: &ServerRequestKey,
    target_source: &ServerRequestSource,
) -> (usize, Option<usize>, usize) {
    let mut target_count = 0usize;
    let mut target_rank = None;
    let mut sibling_len = 0usize;
    for (key, source) in order {
        if key == target_key && source == target_source {
            target_count = target_count
                .checked_add(1)
                .expect("bounded sidecar output order cannot overflow usize");
            target_rank.get_or_insert(sibling_len);
        } else {
            sibling_len = sibling_len
                .checked_add(1)
                .expect("bounded sidecar sibling order cannot overflow usize");
        }
    }
    (target_count, target_rank, sibling_len)
}

fn preflight_reliable_flush_gate(
    transport: &MergeSidecarTransport,
    admission: &CertifiedMergeSidecarChunkAdmission,
    chunk_index: usize,
) -> Result<ReliableFlushGatePreflight, MergeSidecarError> {
    let evidence = admission.projection();
    let key = (evidence.requester.clone(), evidence.request_id);
    let source = ServerRequestSource::Authenticated(admission.source_key.clone());
    let Some(gate) = transport.server_request_gates.get(&key) else {
        return Ok(ReliableFlushGatePreflight::ConsumeWithoutMutation);
    };
    if gate.service_generation != evidence.service_generation
        || gate.stream_epoch != evidence.stream_epoch
        || gate.semantic_sequence != evidence.semantic_sequence
    {
        return Ok(ReliableFlushGatePreflight::ConsumeWithoutMutation);
    }
    let Some(attempt) = gate.attempts.get(&source) else {
        return Ok(ReliableFlushGatePreflight::ConsumeWithoutMutation);
    };
    let ServerResponseCursor::Pending(cursor_before) = attempt.cursor else {
        return Ok(ReliableFlushGatePreflight::ConsumeWithoutMutation);
    };
    if cursor_before != chunk_index {
        if chunk_index < cursor_before {
            return Ok(ReliableFlushGatePreflight::ConsumeWithoutMutation);
        }
        return Err(MergeSidecarError::FlushIdentityMismatch(
            "acknowledgement skipped the retained source cursor",
        ));
    }
    let Some(pending_marker) = attempt.pending_flush_chunk.as_ref() else {
        return Err(MergeSidecarError::FlushIdentityMismatch(
            "retained source cursor has no byte-free chunk identity",
        ));
    };
    if !pending_marker.matches_admission(admission) {
        return Err(MergeSidecarError::FlushIdentityMismatch(
            "acknowledgement differs from the retained byte-free chunk identity",
        ));
    }
    Ok(ReliableFlushGatePreflight::Ready(
        ReliableFlushGateApplicationPlan {
            key: key.clone(),
            source: source.clone(),
            cursor_before,
            pending_marker: pending_marker.clone(),
            inserted_before: attempt.inserted,
            residual_before: ReliableFlushTargetGateResidual::capture(&key, &source, gate, attempt),
        },
    ))
}

fn preflight_reliable_flush_outbound(
    transport: &MergeSidecarTransport,
    admission: &CertifiedMergeSidecarChunkAdmission,
    gate: &ReliableFlushGateApplicationPlan,
    chunk_index: usize,
    count: usize,
) -> Result<ReliableFlushOutboundPreflight, MergeSidecarError> {
    let (order_count_before, order_rank_before, sibling_order_len_before) =
        reliable_flush_target_order_position(&transport.outbound_order, &gate.key, &gate.source);
    let Some(transfer) = transport.outbound.get(&gate.key) else {
        if order_count_before != 0 {
            return Err(MergeSidecarError::FlushIdentityMismatch(
                "missing outbound attempt retained a source-order reservation",
            ));
        }
        return Ok(ReliableFlushOutboundPreflight::Ready(
            ReliableFlushOutboundApplicationPlan {
                shared_transfer_before: None,
                shared_transfer_other_attempts_before: false,
                order_count_before,
                order_rank_before,
                sibling_order_len_before,
                attempt: None,
            },
        ));
    };
    let evidence = admission.projection();
    let request = &transfer.request;
    if request.request_id != evidence.request_id
        || request.service_generation != evidence.service_generation
        || request.stream_epoch != evidence.stream_epoch
        || request.semantic_sequence != evidence.semantic_sequence
        || request.entry_hash != evidence.entry_hash
        || request.encoded_len != evidence.encoded_len
        || request.epoch_id != evidence.epoch_id
        || request.reference_digest != evidence.reference_digest
        || request.requester != evidence.requester
        || request.responder != evidence.responder
        || usize::try_from(request.encoded_len).ok() != Some(transfer.response_len)
        || transfer.chunks.len() != count
    {
        return Err(MergeSidecarError::FlushIdentityMismatch(
            "cached response request changed before acknowledgement",
        ));
    }
    let expected_message =
        transfer
            .chunks
            .get(chunk_index)
            .ok_or(MergeSidecarError::FlushIdentityMismatch(
                "chunk cursor does not name a cached response chunk",
            ))?;
    if !admission.matches_materialized_chunk(expected_message) {
        return Err(MergeSidecarError::FlushIdentityMismatch(
            "materialized response differs from the actor-admitted chunk",
        ));
    }

    let shared_transfer_other_attempts_before = transfer
        .attempts
        .keys()
        .any(|candidate| candidate != &gate.source);
    let attempt = match preflight_reliable_flush_outbound_attempt(
        transfer,
        admission,
        gate,
        chunk_index,
        order_count_before,
    )? {
        ReliableFlushOutboundAttemptPreflight::RejectWithoutClaim => {
            return Ok(ReliableFlushOutboundPreflight::RejectWithoutClaim);
        }
        ReliableFlushOutboundAttemptPreflight::Ready(attempt) => attempt,
    };
    Ok(ReliableFlushOutboundPreflight::Ready(
        ReliableFlushOutboundApplicationPlan {
            shared_transfer_before: Some(ReliableFlushSharedTransferSnapshot::capture(transfer)),
            shared_transfer_other_attempts_before,
            order_count_before,
            order_rank_before,
            sibling_order_len_before,
            attempt,
        },
    ))
}

fn preflight_reliable_flush_outbound_attempt(
    transfer: &OutboundTransfer,
    admission: &CertifiedMergeSidecarChunkAdmission,
    gate: &ReliableFlushGateApplicationPlan,
    chunk_index: usize,
    order_count_before: usize,
) -> Result<ReliableFlushOutboundAttemptPreflight, MergeSidecarError> {
    let attempt = if let Some(attempt) = transfer.attempts.get(&gate.source) {
        let Some(route) = attempt.reply_route.as_ref() else {
            return Ok(ReliableFlushOutboundAttemptPreflight::RejectWithoutClaim);
        };
        if !admission.is_bound_to_source(route) {
            return Ok(ReliableFlushOutboundAttemptPreflight::RejectWithoutClaim);
        }
        if attempt.next_chunk != chunk_index {
            if chunk_index < attempt.next_chunk {
                return Ok(ReliableFlushOutboundAttemptPreflight::RejectWithoutClaim);
            }
            return Err(MergeSidecarError::FlushIdentityMismatch(
                "acknowledgement skipped the materialized source cursor",
            ));
        }
        if attempt
            .in_flight_chunk
            .is_some_and(|in_flight| in_flight != chunk_index)
        {
            return Err(MergeSidecarError::FlushIdentityMismatch(
                "acknowledgement does not name the in-flight source chunk",
            ));
        }
        if order_count_before > 1 || attempt.queued != (order_count_before == 1) {
            return Err(MergeSidecarError::FlushIdentityMismatch(
                "source queue marker differs from its exact output-order reservation",
            ));
        }
        Some(ReliableFlushOutboundAttemptPlan {
            route_active: route.is_active(),
            cursor_before: attempt.next_chunk,
            in_flight_before: attempt.in_flight_chunk,
            queued_before: attempt.queued,
            residual_before: ReliableFlushTargetOutboundResidual::capture(
                &gate.key,
                &gate.source,
                attempt,
            ),
        })
    } else {
        if order_count_before != 0 {
            return Err(MergeSidecarError::FlushIdentityMismatch(
                "missing source attempt retained an output-order reservation",
            ));
        }
        None
    };
    Ok(ReliableFlushOutboundAttemptPreflight::Ready(attempt))
}

fn finish_reliable_flush_application_plan(
    transport: &MergeSidecarTransport,
    gate: ReliableFlushGateApplicationPlan,
    outbound: ReliableFlushOutboundApplicationPlan,
    occurrence: ProductionReliableFlushApplicationProjection,
    expected_cursor_after: usize,
    count: usize,
) -> Result<ReliableFlushApplicationPlan, MergeSidecarError> {
    let outbound_cursor_before = outbound
        .attempt
        .as_ref()
        .map_or(0, |attempt| attempt.cursor_before);
    let outbound_in_flight_before = outbound
        .attempt
        .as_ref()
        .and_then(|attempt| attempt.in_flight_before)
        .unwrap_or_default();
    Ok(ReliableFlushApplicationPlan {
        sibling_state_before: ReliableFlushSiblingStateSnapshot::capture(
            transport,
            &gate.key,
            &gate.source,
        ),
        occurrence,
        gate_cursor_before: reliable_flush_usize(gate.cursor_before)?,
        outbound_cursor_before: reliable_flush_usize(outbound_cursor_before)?,
        outbound_in_flight_before: reliable_flush_usize(outbound_in_flight_before)?,
        outbound_order_count_before: reliable_flush_usize(outbound.order_count_before)?,
        outbound_order_rank_before: reliable_flush_usize(
            outbound.order_rank_before.unwrap_or_default(),
        )?,
        sibling_order_len_before: reliable_flush_usize(outbound.sibling_order_len_before)?,
        gate,
        outbound,
        expected_cursor_after,
        count,
    })
}

fn apply_reliable_flush_application(
    transport: &mut MergeSidecarTransport,
    plan: &ReliableFlushApplicationPlan,
    now: Instant,
) {
    if plan.outbound.attempt.is_some() {
        let attempt = transport
            .outbound
            .get_mut(&plan.gate.key)
            .and_then(|transfer| transfer.attempts.get_mut(&plan.gate.source))
            .expect("prevalidated outbound source attempt remains present");
        attempt.next_chunk = plan.expected_cursor_after;
        attempt.in_flight_chunk = None;
    }

    let completed = plan.expected_cursor_after == plan.count;
    let cursor = if completed {
        ServerResponseCursor::Complete
    } else {
        ServerResponseCursor::Pending(plan.expected_cursor_after)
    };
    let active_attempt = plan
        .outbound
        .attempt
        .as_ref()
        .map(|attempt| attempt.route_active);
    let gate_attempt = transport
        .server_request_gates
        .get_mut(&plan.gate.key)
        .and_then(|gate| gate.attempts.get_mut(&plan.gate.source))
        .expect("prevalidated pending server gate remains present");
    gate_attempt.cursor = cursor;
    gate_attempt.pending_flush_chunk = None;
    if completed || active_attempt.is_none_or(|active| !active) {
        gate_attempt.inserted = now;
    }

    if active_attempt.is_some_and(|active| completed || !active) {
        let transfer = transport
            .outbound
            .get_mut(&plan.gate.key)
            .expect("prevalidated outbound transfer remains present");
        transfer.attempts.remove(&plan.gate.source);
        if transfer.attempts.is_empty() {
            transport.outbound.remove(&plan.gate.key);
        }
        transport
            .outbound_order
            .retain(|(key, source)| key != &plan.gate.key || source != &plan.gate.source);
    } else if active_attempt == Some(true) {
        let attempt = transport
            .outbound
            .get_mut(&plan.gate.key)
            .expect("prevalidated outbound transfer remains present")
            .attempts
            .get_mut(&plan.gate.source)
            .expect("prevalidated outbound source attempt remains present");
        if !attempt.queued {
            attempt.queued = true;
            transport
                .outbound_order
                .push_back((plan.gate.key.clone(), plan.gate.source.clone()));
        }
    }
}

#[derive(Debug)]
struct ReliableFlushApplicationObservation {
    gate_marker_present_after: bool,
    gate_cursor_after: u64,
    gate_complete_after: bool,
    inserted_after: Instant,
    target_gate_residual_after: ReliableFlushTargetGateResidual,
    outbound_cursor_after: u64,
    outbound_attempt_after: Option<ReliableFlushTargetOutboundResidual>,
    outbound_in_flight_after_present: bool,
    outbound_queued_after: bool,
    outbound_order_count_after: u64,
    outbound_order_rank_after: u64,
    sibling_order_len_after: u64,
    shared_transfer_after: Option<ReliableFlushSharedTransferSnapshot>,
    sibling_state_after: ReliableFlushSiblingStateSnapshot,
}

fn predict_reliable_flush_application(
    plan: &ReliableFlushApplicationPlan,
    now: Instant,
) -> ReliableFlushApplicationObservation {
    let completed = plan.expected_cursor_after == plan.count;
    let active_attempt = plan
        .outbound
        .attempt
        .as_ref()
        .map(|attempt| attempt.route_active);
    let retains_target_attempt = active_attempt == Some(true) && !completed;
    let retains_shared_transfer =
        plan.outbound.shared_transfer_other_attempts_before || retains_target_attempt;
    ReliableFlushApplicationObservation {
        gate_marker_present_after: false,
        gate_cursor_after: u64::try_from(plan.expected_cursor_after)
            .expect("preflighted sidecar gate cursor remains representable"),
        gate_complete_after: completed,
        inserted_after: if retains_target_attempt {
            plan.gate.inserted_before
        } else {
            now
        },
        target_gate_residual_after: plan.gate.residual_before.clone(),
        outbound_cursor_after: u64::try_from(plan.expected_cursor_after)
            .expect("preflighted sidecar outbound cursor remains representable"),
        outbound_attempt_after: retains_target_attempt.then(|| {
            plan.outbound
                .attempt
                .as_ref()
                .expect("retained target attempt was preflighted present")
                .residual_before
                .clone()
        }),
        outbound_in_flight_after_present: false,
        outbound_queued_after: retains_target_attempt,
        outbound_order_count_after: u64::from(retains_target_attempt),
        outbound_order_rank_after: if retains_target_attempt {
            plan.sibling_order_len_before
        } else {
            0
        },
        sibling_order_len_after: plan.sibling_order_len_before,
        shared_transfer_after: retains_shared_transfer
            .then(|| plan.outbound.shared_transfer_before.clone())
            .flatten(),
        sibling_state_after: plan.sibling_state_before.clone(),
    }
}

fn observe_reliable_flush_application(
    transport: &MergeSidecarTransport,
    plan: &ReliableFlushApplicationPlan,
) -> ReliableFlushApplicationObservation {
    let gate = transport
        .server_request_gates
        .get(&plan.gate.key)
        .expect("acknowledged server gate remains present");
    let gate_attempt = gate
        .attempts
        .get(&plan.gate.source)
        .expect("acknowledged server gate source remains present");
    let (gate_complete_after, gate_cursor_after) = match gate_attempt.cursor {
        ServerResponseCursor::Pending(cursor) => (false, cursor),
        ServerResponseCursor::Complete => (true, plan.count),
    };
    let outbound_attempt = transport
        .outbound
        .get(&plan.gate.key)
        .and_then(|transfer| transfer.attempts.get(&plan.gate.source));
    let (order_count_after, order_rank_after, sibling_order_len_after) =
        reliable_flush_target_order_position(
            &transport.outbound_order,
            &plan.gate.key,
            &plan.gate.source,
        );
    ReliableFlushApplicationObservation {
        gate_marker_present_after: gate_attempt.pending_flush_chunk.is_some(),
        gate_cursor_after: u64::try_from(gate_cursor_after)
            .expect("prevalidated sidecar gate cursor remains representable"),
        gate_complete_after,
        inserted_after: gate_attempt.inserted,
        target_gate_residual_after: ReliableFlushTargetGateResidual::capture(
            &plan.gate.key,
            &plan.gate.source,
            gate,
            gate_attempt,
        ),
        outbound_cursor_after: u64::try_from(
            outbound_attempt.map_or(plan.expected_cursor_after, |attempt| attempt.next_chunk),
        )
        .expect("prevalidated sidecar outbound cursor remains representable"),
        outbound_attempt_after: outbound_attempt.map(|attempt| {
            ReliableFlushTargetOutboundResidual::capture(&plan.gate.key, &plan.gate.source, attempt)
        }),
        outbound_in_flight_after_present: outbound_attempt
            .is_some_and(|attempt| attempt.in_flight_chunk.is_some()),
        outbound_queued_after: outbound_attempt.is_some_and(|attempt| attempt.queued),
        outbound_order_count_after: u64::try_from(order_count_after)
            .expect("bounded sidecar output-order multiplicity fits u64"),
        outbound_order_rank_after: u64::try_from(order_rank_after.unwrap_or_default())
            .expect("bounded sidecar output-order rank fits u64"),
        sibling_order_len_after: u64::try_from(sibling_order_len_after)
            .expect("bounded sidecar sibling output order fits u64"),
        shared_transfer_after: transport
            .outbound
            .get(&plan.gate.key)
            .map(ReliableFlushSharedTransferSnapshot::capture),
        sibling_state_after: ReliableFlushSiblingStateSnapshot::capture(
            transport,
            &plan.gate.key,
            &plan.gate.source,
        ),
    }
}

fn reliable_flush_application_occurrence_projection(
    admission: &CertifiedMergeSidecarChunkAdmission,
) -> Result<ProductionReliableFlushApplicationProjection, MergeSidecarError> {
    let evidence = admission.projection();
    let (connection_high, connection_low) =
        reliable_flush_ordinal_halves(evidence.connection_tenure_ordinal);
    let (delivery_high, delivery_low) = reliable_flush_ordinal_halves(evidence.delivery_ordinal);
    let mut application = ProductionReliableFlushApplicationProjection::default();
    application.semantic_target = reliable_flush_peer_identity(&evidence.semantic_target);
    application.authenticated_source = reliable_flush_peer_identity(&evidence.authenticated_source);
    application.source_key_identity =
        process_local_projection(IDENTITY_KIND_REPLY_SOURCE_KEY, evidence.source_key_identity);
    application.delivery_route_identity = process_local_projection(
        IDENTITY_KIND_REPLY_DELIVERY_ROUTE,
        evidence.delivery_route_identity,
    );
    application.writer_occurrence_identity = process_local_projection(
        IDENTITY_KIND_REPLY_WRITER_OCCURRENCE,
        evidence.writer_occurrence_identity,
    );
    application.requester = reliable_flush_peer_identity(&evidence.requester);
    application.responder = reliable_flush_peer_identity(&evidence.responder);
    application.connection_tenure_ordinal_high = connection_high;
    application.connection_tenure_ordinal_low = connection_low;
    application.delivery_ordinal_high = delivery_high;
    application.delivery_ordinal_low = delivery_low;
    application.ticket_id = evidence.ticket_id;
    application.ticket_rank = reliable_flush_usize(evidence.ticket_rank)?;
    application.ticket_topic = reliable_flush_topic_tag(evidence.ticket_topic);
    application.reply_writer_timeout_attempt = evidence.reply_writer_timeout_attempt;
    application.canonical_request_digest = reliable_flush_hash_identity(
        IDENTITY_DOMAIN_PAYLOAD,
        IDENTITY_KIND_REPLY_PAYLOAD,
        evidence.canonical_request_digest,
    );
    application.stream_wire_bytes = reliable_flush_usize(evidence.stream_wire_bytes)?;
    application.request_id = reliable_flush_hash_identity(
        IDENTITY_DOMAIN_PAYLOAD,
        IDENTITY_KIND_SIDECAR_REQUEST,
        evidence.request_id,
    );
    application.service_generation = evidence.service_generation.get();
    application.stream_epoch = evidence.stream_epoch.get();
    application.semantic_sequence = evidence.semantic_sequence.get();
    application.entry_hash = reliable_flush_typed_identity(
        IDENTITY_DOMAIN_PAYLOAD,
        IDENTITY_KIND_MERGE_ENTRY,
        evidence.entry_hash,
    );
    application.encoded_len = evidence.encoded_len;
    application.epoch_id = evidence.epoch_id;
    application.reference_digest = reliable_flush_hash_identity(
        IDENTITY_DOMAIN_PAYLOAD,
        IDENTITY_KIND_REFERENCE_DIGEST,
        evidence.reference_digest,
    );
    application.canonical_response_hash = reliable_flush_typed_identity(
        IDENTITY_DOMAIN_PAYLOAD,
        IDENTITY_KIND_NETWORK_RESPONSE,
        evidence.canonical_response_hash,
    );
    application.sidecar_response_hash = reliable_flush_typed_identity(
        IDENTITY_DOMAIN_PAYLOAD,
        IDENTITY_KIND_SIDECAR_RESPONSE,
        evidence.sidecar_response_hash,
    );
    application.chunk_hash = reliable_flush_typed_identity(
        IDENTITY_DOMAIN_PAYLOAD,
        IDENTITY_KIND_SIDECAR_CHUNK,
        evidence.chunk_hash,
    );
    application.payload_digest = reliable_flush_hash_identity(
        IDENTITY_DOMAIN_PAYLOAD,
        IDENTITY_KIND_SIDECAR_PAYLOAD,
        evidence.payload_digest,
    );
    application.chunk_index = u64::from(evidence.chunk_index);
    application.chunk_count = u64::from(evidence.chunk_count);
    application.message_cursor_before = reliable_flush_usize(evidence.message_cursor_before)?;
    application.message_cursor_after = reliable_flush_usize(evidence.message_cursor_after)?;
    application.chunk_cursor_before = reliable_flush_usize(evidence.chunk_cursor_before)?;
    application.chunk_cursor_after = reliable_flush_usize(evidence.chunk_cursor_after)?;
    // The two-phase link checks the worker completion against the exact
    // byte-free marker expected for this admitted occurrence before lane
    // state is inspected. The application path independently overwrites
    // these fields from the retained gate marker after preflight, so this
    // expectation cannot substitute for the production marker observation.
    application.marker_request_id = application.request_id;
    application.marker_service_generation = application.service_generation;
    application.marker_stream_epoch = application.stream_epoch;
    application.marker_semantic_sequence = application.semantic_sequence;
    application.marker_entry_hash = application.entry_hash;
    application.marker_encoded_len = application.encoded_len;
    application.marker_epoch_id = application.epoch_id;
    application.marker_reference_digest = application.reference_digest;
    application.marker_requester = application.requester;
    application.marker_responder = application.responder;
    application.marker_canonical_response_hash = application.canonical_response_hash;
    application.marker_sidecar_response_hash = application.sidecar_response_hash;
    application.marker_chunk_hash = application.chunk_hash;
    application.marker_payload_digest = application.payload_digest;
    application.marker_chunk_index = application.chunk_index;
    application.marker_chunk_count = application.chunk_count;
    application.marker_topic = application.ticket_topic;
    Ok(application)
}

fn project_reliable_flush_marker(
    application: &mut ProductionReliableFlushApplicationProjection,
    marker: &ServerPendingChunkIdentity,
) {
    application.marker_request_id = reliable_flush_hash_identity(
        IDENTITY_DOMAIN_PAYLOAD,
        IDENTITY_KIND_SIDECAR_REQUEST,
        marker.request_id,
    );
    application.marker_service_generation = marker.service_generation.get();
    application.marker_stream_epoch = marker.stream_epoch.get();
    application.marker_semantic_sequence = marker.semantic_sequence.get();
    application.marker_entry_hash = reliable_flush_typed_identity(
        IDENTITY_DOMAIN_PAYLOAD,
        IDENTITY_KIND_MERGE_ENTRY,
        marker.entry_hash,
    );
    application.marker_encoded_len = marker.encoded_len;
    application.marker_epoch_id = marker.epoch_id;
    application.marker_reference_digest = reliable_flush_hash_identity(
        IDENTITY_DOMAIN_PAYLOAD,
        IDENTITY_KIND_REFERENCE_DIGEST,
        marker.reference_digest,
    );
    application.marker_requester = reliable_flush_peer_identity(&marker.requester);
    application.marker_responder = reliable_flush_peer_identity(&marker.responder);
    application.marker_canonical_response_hash = reliable_flush_typed_identity(
        IDENTITY_DOMAIN_PAYLOAD,
        IDENTITY_KIND_NETWORK_RESPONSE,
        marker.canonical_response_hash,
    );
    application.marker_sidecar_response_hash = reliable_flush_typed_identity(
        IDENTITY_DOMAIN_PAYLOAD,
        IDENTITY_KIND_SIDECAR_RESPONSE,
        marker.sidecar_response_hash,
    );
    application.marker_chunk_hash = reliable_flush_typed_identity(
        IDENTITY_DOMAIN_PAYLOAD,
        IDENTITY_KIND_SIDECAR_CHUNK,
        marker.chunk_hash,
    );
    application.marker_payload_digest = reliable_flush_hash_identity(
        IDENTITY_DOMAIN_PAYLOAD,
        IDENTITY_KIND_SIDECAR_PAYLOAD,
        marker.payload_digest,
    );
    application.marker_chunk_index = u64::from(marker.chunk_index);
    application.marker_chunk_count = u64::from(marker.chunk_count);
    application.marker_topic = reliable_flush_topic_tag(marker.topic);
}

fn project_reliable_flush_transition(
    application: &mut ProductionReliableFlushApplicationProjection,
    plan: &ReliableFlushApplicationPlan,
    observation: &ReliableFlushApplicationObservation,
    now: Instant,
) {
    let outbound_before = plan.outbound.attempt.as_ref();
    application.claim_acquired = true;
    application.gate_marker_present_before = true;
    application.gate_marker_present_after = observation.gate_marker_present_after;
    application.gate_cursor_before = plan.gate_cursor_before;
    application.gate_cursor_after = observation.gate_cursor_after;
    application.gate_complete_after = observation.gate_complete_after;
    application.gate_attempt_present_after = true;
    application.outbound_attempt_present_before = outbound_before.is_some();
    application.outbound_route_bound_before = outbound_before.is_some();
    application.outbound_route_active_before =
        outbound_before.is_some_and(|attempt| attempt.route_active);
    application.outbound_cursor_before = plan.outbound_cursor_before;
    application.outbound_cursor_after = observation.outbound_cursor_after;
    application.outbound_in_flight_before_present =
        outbound_before.is_some_and(|attempt| attempt.in_flight_before.is_some());
    application.outbound_in_flight_before = plan.outbound_in_flight_before;
    application.outbound_queued_before =
        outbound_before.is_some_and(|attempt| attempt.queued_before);
    application.outbound_order_count_before = plan.outbound_order_count_before;
    application.outbound_order_rank_before = plan.outbound_order_rank_before;
    application.sibling_order_len_before = plan.sibling_order_len_before;
    application.outbound_attempt_present_after = observation.outbound_attempt_after.is_some();
    application.outbound_in_flight_after_present = observation.outbound_in_flight_after_present;
    application.outbound_queued_after = observation.outbound_queued_after;
    application.outbound_order_count_after = observation.outbound_order_count_after;
    application.outbound_order_rank_after = observation.outbound_order_rank_after;
    application.sibling_order_len_after = observation.sibling_order_len_after;
    application.inserted_preserved = observation.inserted_after == plan.gate.inserted_before;
    application.inserted_equals_now = observation.inserted_after == now;
}

fn process_local_projection(kind: u8, digest: Hash) -> CanonicalIdentityProjection {
    reliable_flush_hash_identity(IDENTITY_DOMAIN_PROCESS_LOCAL, kind, digest)
}

fn project_reliable_flush_residuals(
    application: &mut ProductionReliableFlushApplicationProjection,
    plan: &ReliableFlushApplicationPlan,
    observation: &ReliableFlushApplicationObservation,
) {
    application.target_gate_residual_records_equal =
        plan.gate.residual_before == observation.target_gate_residual_after;
    application.target_gate_residual_before = process_local_projection(
        IDENTITY_KIND_SIDECAR_TARGET_GATE_STATE,
        plan.gate.residual_before.digest(),
    );
    application.target_gate_residual_after = process_local_projection(
        IDENTITY_KIND_SIDECAR_TARGET_GATE_STATE,
        observation.target_gate_residual_after.digest(),
    );

    let target_outbound_before = plan
        .outbound
        .attempt
        .as_ref()
        .map(|attempt| &attempt.residual_before);
    application.target_outbound_residual_records_equal = target_outbound_before
        .zip(observation.outbound_attempt_after.as_ref())
        .is_some_and(|(before, after)| before == after);
    application.target_outbound_residual_before =
        target_outbound_before.map_or_else(CanonicalIdentityProjection::zero, |before| {
            process_local_projection(IDENTITY_KIND_SIDECAR_TARGET_OUTBOUND_STATE, before.digest())
        });
    application.target_outbound_residual_after = observation
        .outbound_attempt_after
        .as_ref()
        .map_or_else(CanonicalIdentityProjection::zero, |after| {
            process_local_projection(IDENTITY_KIND_SIDECAR_TARGET_OUTBOUND_STATE, after.digest())
        });

    let shared_before = plan.outbound.shared_transfer_before.as_ref();
    let shared_after = observation.shared_transfer_after.as_ref();
    application.shared_transfer_present_before = shared_before.is_some();
    application.shared_transfer_present_after = shared_after.is_some();
    application.shared_transfer_other_attempts_before =
        plan.outbound.shared_transfer_other_attempts_before;
    application.shared_transfer_records_equal = shared_before
        .zip(shared_after)
        .is_some_and(|(before, after)| before == after);
    application.shared_transfer_state_before =
        shared_before.map_or_else(CanonicalIdentityProjection::zero, |before| {
            process_local_projection(IDENTITY_KIND_SIDECAR_SHARED_TRANSFER_STATE, before.digest())
        });
    application.shared_transfer_state_after =
        shared_after.map_or_else(CanonicalIdentityProjection::zero, |after| {
            process_local_projection(IDENTITY_KIND_SIDECAR_SHARED_TRANSFER_STATE, after.digest())
        });

    application.sibling_records_equal =
        plan.sibling_state_before == observation.sibling_state_after;
    application.sibling_state_before = process_local_projection(
        IDENTITY_KIND_SIDECAR_SIBLING_STATE,
        plan.sibling_state_before.digest(),
    );
    application.sibling_state_after = process_local_projection(
        IDENTITY_KIND_SIDECAR_SIBLING_STATE,
        observation.sibling_state_after.digest(),
    );
}

fn reliable_flush_application_projection(
    plan: &ReliableFlushApplicationPlan,
    observation: &ReliableFlushApplicationObservation,
    now: Instant,
) -> ProductionReliableFlushApplicationProjection {
    let mut application = plan.occurrence;
    project_reliable_flush_marker(&mut application, &plan.gate.pending_marker);
    project_reliable_flush_transition(&mut application, plan, observation, now);
    project_reliable_flush_residuals(&mut application, plan, observation);
    application
}

/// Network action emitted by the bounded transfer manager.
#[derive(Clone, Debug)]
pub(crate) struct MergeSidecarPost {
    /// Authenticated destination peer.
    pub(crate) peer: PeerId,
    /// Exact authenticated return route for request-induced responses.
    pub(crate) reply_route: Option<NetworkReplyRoute>,
    /// Request or chunk to send.
    pub(crate) message: Arc<CertifiedMergeSidecarMessage>,
}

impl PartialEq for MergeSidecarPost {
    fn eq(&self, other: &Self) -> bool {
        let same_reply_authority = match (&self.reply_route, &other.reply_route) {
            (None, None) => true,
            (Some(left), Some(right)) => {
                left.semantic_target() == right.semantic_target() && left.same_delivery(right)
            }
            (None, Some(_)) | (Some(_), None) => false,
        };
        self.peer == other.peer && same_reply_authority && self.message == other.message
    }
}

impl Eq for MergeSidecarPost {}

/// Result of authenticating one server-side request occurrence.
#[derive(Debug)]
pub(crate) enum ServerRequestAdmission {
    /// The caller owns the terminating Kura lookup for this occurrence.
    Materialize,
    /// Existing bounded work or output already owns this occurrence.
    Existing,
    /// The request named a compacted responder generation.
    GenerationHint(MergeSidecarPost),
}

/// One fair-scheduler-selected server lookup.
///
/// The transport has already durably advanced its requester round-robin cursor
/// and bound terminating materialization authority to `reply_route`. The
/// caller must either enqueue the exact response, release the authorization
/// after transient capacity pressure, or durably retire a terminal failure.
#[derive(Clone, Debug)]
pub(crate) struct ServerRequestMaterialization {
    /// Semantic requester which owns the logical occurrence.
    pub(crate) requester: PeerId,
    /// Exact canonical request selected within that requester's stream.
    pub(crate) request: CertifiedMergeSidecarRequestV1,
    /// Exact active route whose attempt authorizes the lookup.
    pub(crate) reply_route: Option<NetworkReplyRoute>,
}

/// Fully reassembled response awaiting canonical/QC validation and persistence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CompletedMergeSidecar {
    /// Exact compact reference from the deferred block.
    pub(crate) reference: CertifiedMergeLedgerReference,
    /// Reassembled canonical full-entry bytes.
    pub(crate) bytes: Vec<u8>,
}

/// Outcome of accepting one response chunk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ChunkIngestOutcome {
    /// Chunk was accepted but the entry is incomplete.
    Accepted,
    /// Every exact fixed-boundary chunk is present.
    Complete(CompletedMergeSidecar),
}

/// In-memory bounded transport state. Incomplete bytes are never durable.
#[derive(Debug)]
pub(crate) struct MergeSidecarTransport {
    limits: MergeSidecarLimits,
    reply_source_capacity: usize,
    /// Canonical identity of the admitted responder roster.
    server_roster_digest: MergeSidecarRosterDigest,
    /// Admitted semantic requesters in the current responder generation.
    server_stream_capacity: usize,
    outbound_session_capacity: usize,
    outbound_byte_capacity: usize,
    /// Unique logical request gates, independently of delivery attempts.
    server_request_gate_capacity: usize,
    /// Authenticated delivery attempts retained across all logical gates.
    server_request_attempt_capacity: usize,
    inbound: BTreeMap<InboundSidecarKey, InboundAssembly>,
    inbound_cursor: Option<InboundSidecarKey>,
    outbound: BTreeMap<ServerRequestKey, OutboundTransfer>,
    /// Exact source-attempt ownership order. Every serviced incomplete attempt
    /// moves to the tail and every new source starts behind all current owners.
    outbound_order: VecDeque<OutboundAttemptKey>,
    tick_response_next: bool,
    tick_close_next: bool,
    /// True after one timeout retry was allowed to run before a due Close.
    timeout_retry_close_deferred: bool,
    server_request_gates: BTreeMap<ServerRequestKey, ServerRequestGate>,
    /// Last requester-issued stream epoch. Zero means no epoch was issued yet.
    next_stream_epoch: u64,
    request_streams: BTreeMap<PeerId, RequestStreamState>,
    /// Durable responder-owned fence for every retained server stream.
    server_service_generation: CertifiedMergeSidecarServiceGenerationV1,
    server_streams: BTreeMap<PeerId, ServerStreamState>,
    /// Durable first-level round-robin cursor for response materialization.
    materialization_requester_cursor: Option<PeerId>,
    pending_server_closures: BTreeMap<PeerId, CertifiedMergeSidecarClosedPrefix>,
    /// A drained close prefix still awaiting application by the exact-output
    /// owner.
    ///
    /// Transport gates and bytes may already be gone, but a lane or worker can
    /// still retain the covered chunk or its writer-flush receipt. Responder
    /// generation rollover therefore remains blocked until the runner confirms
    /// that every drained prefix reached that downstream owner. This flag is
    /// deliberately process-local: after a crash none of those queues survives.
    server_closure_handoff_pending: bool,
    lifecycle_journal: Option<MergeSidecarLifecycleJournal>,
    #[cfg(test)]
    obstruct_next_terminal_retirement_persist: bool,
}

struct ServerServiceGenerationTransitionPlan {
    server_stream_capacity: usize,
    server_roster_digest: MergeSidecarRosterDigest,
    server_request_gate_capacity: usize,
    server_request_attempt_capacity: usize,
    next_geometry: MergeSidecarLifecycleGeometryV3,
    next_generation: CertifiedMergeSidecarServiceGenerationV1,
}

#[derive(Clone, Copy)]
enum ServerServiceGenerationRetirement {
    /// Every retained occurrence was cumulatively closed by its requester.
    AuthenticatedTerminal,
    /// A certified roster successor superseded the responder tables after all
    /// process-local exact-output ownership became unreachable.
    ExactOutputSuperseded,
}

/// Private evidence that durable lifecycle restoration invalidated every
/// predecessor process-local writer and output queue.
struct RestoredLifecycleResponderFence;

impl MergeSidecarTransport {
    /// Construct an empty transport with the dependent-test source geometry.
    #[cfg(test)]
    pub(crate) fn new() -> Self {
        Self::with_reply_source_capacity(DEFAULT_REPLY_SOURCE_CAPACITY)
            .expect("default sidecar reply-source geometry is representable")
    }

    /// Construct an empty transport whose global corridors reserve every
    /// configured authenticated source's independent per-source limits.
    #[cfg(test)]
    pub(crate) fn with_reply_source_capacity(
        reply_source_capacity: usize,
    ) -> Result<Self, MergeSidecarError> {
        Self::with_limits(reply_source_capacity, MergeSidecarLimits::defaults())
    }

    /// Construct an empty transport from the exact fingerprinted geometry.
    #[cfg(test)]
    pub(crate) fn with_limits(
        reply_source_capacity: usize,
        limits: MergeSidecarLimits,
    ) -> Result<Self, MergeSidecarError> {
        Self::with_limits_and_server_stream_capacity(
            reply_source_capacity,
            limits,
            MAX_CERTIFIED_MERGE_SEMANTIC_PEERS,
            unbound_test_merge_sidecar_roster_digest(),
        )
    }

    /// Construct an empty transport with an explicit immutable roster identity.
    ///
    /// The caller must supply the admitted height roster's unique size and the
    /// digest returned by [`canonical_merge_sidecar_roster_digest`], never the
    /// number or identity of currently connected peers.
    pub(crate) fn with_limits_and_server_stream_capacity(
        reply_source_capacity: usize,
        limits: MergeSidecarLimits,
        server_stream_capacity: usize,
        server_roster_digest: MergeSidecarRosterDigest,
    ) -> Result<Self, MergeSidecarError> {
        if reply_source_capacity == 0 {
            return Err(MergeSidecarError::Capacity(
                "reply-source geometry must be non-zero",
            ));
        }
        let outbound_session_capacity = reply_source_capacity
            .checked_mul(limits.outbound_sessions_per_source)
            .ok_or(MergeSidecarError::Capacity(
                "outbound response session geometry",
            ))?;
        let outbound_byte_capacity = reply_source_capacity
            .checked_mul(limits.outbound_bytes_per_source)
            .ok_or(MergeSidecarError::Capacity(
                "outbound response byte geometry",
            ))?;
        let (server_request_gate_capacity, server_request_attempt_capacity) =
            Self::derive_server_request_capacities(
                reply_source_capacity,
                limits,
                server_stream_capacity,
            )?;
        Ok(Self {
            limits,
            reply_source_capacity,
            server_roster_digest,
            server_stream_capacity,
            outbound_session_capacity,
            outbound_byte_capacity,
            server_request_gate_capacity,
            server_request_attempt_capacity,
            inbound: BTreeMap::new(),
            inbound_cursor: None,
            outbound: BTreeMap::new(),
            outbound_order: VecDeque::new(),
            tick_response_next: true,
            // When request and close work first become simultaneously ready,
            // service the progress-bearing request before alternating to the
            // close stream. A standalone close remains immediately eligible.
            tick_close_next: false,
            timeout_retry_close_deferred: false,
            server_request_gates: BTreeMap::new(),
            next_stream_epoch: 0,
            request_streams: BTreeMap::new(),
            server_service_generation: CertifiedMergeSidecarServiceGenerationV1::INITIAL,
            server_streams: BTreeMap::new(),
            materialization_requester_cursor: None,
            pending_server_closures: BTreeMap::new(),
            server_closure_handoff_pending: false,
            lifecycle_journal: None,
            #[cfg(test)]
            obstruct_next_terminal_retirement_persist: false,
        })
    }

    fn derive_server_request_capacities(
        reply_source_capacity: usize,
        limits: MergeSidecarLimits,
        server_stream_capacity: usize,
    ) -> Result<(usize, usize), MergeSidecarError> {
        if server_stream_capacity == 0
            || server_stream_capacity > MAX_CERTIFIED_MERGE_SEMANTIC_PEERS
        {
            return Err(MergeSidecarError::Capacity(
                "server semantic requester geometry",
            ));
        }
        let gates = server_stream_capacity
            .checked_mul(limits.inbound_sessions_per_peer)
            .ok_or(MergeSidecarError::Capacity("server request gate geometry"))?;
        let attempts =
            gates
                .checked_mul(reply_source_capacity)
                .ok_or(MergeSidecarError::Capacity(
                    "server request attempt geometry",
                ))?;
        Ok((gates, attempts))
    }

    fn configure_server_roster_geometry(
        &mut self,
        server_stream_capacity: usize,
        server_roster_digest: MergeSidecarRosterDigest,
    ) -> Result<(), MergeSidecarError> {
        let (server_request_gate_capacity, server_request_attempt_capacity) =
            Self::derive_server_request_capacities(
                self.reply_source_capacity,
                self.limits,
                server_stream_capacity,
            )?;
        self.server_roster_digest = server_roster_digest;
        self.server_stream_capacity = server_stream_capacity;
        self.server_request_gate_capacity = server_request_gate_capacity;
        self.server_request_attempt_capacity = server_request_attempt_capacity;
        Ok(())
    }

    fn lifecycle_runtime_geometry_v3(
        &self,
    ) -> Result<MergeSidecarRuntimeGeometryV3, MergeSidecarError> {
        let as_u64 = |value: usize| {
            u64::try_from(value)
                .map_err(|_| MergeSidecarError::Capacity("lifecycle journal geometry"))
        };
        Ok(MergeSidecarRuntimeGeometryV3 {
            reply_source_capacity: as_u64(self.reply_source_capacity)?,
            semantic_peer_capacity: as_u64(MAX_CERTIFIED_MERGE_SEMANTIC_PEERS)?,
            inbound_session_capacity: as_u64(self.limits.inbound_session_capacity)?,
            inbound_sessions_per_peer: as_u64(self.limits.inbound_sessions_per_peer)?,
            inbound_assembly_bytes: as_u64(self.limits.inbound_assembly_bytes)?,
            inbound_assembly_bytes_per_peer: as_u64(self.limits.inbound_assembly_bytes_per_peer)?,
            deferred_block_capacity: as_u64(self.limits.deferred_block_capacity)?,
            future_block_distance: self.limits.future_block_distance,
            request_timeout_secs: self.limits.request_timeout.as_secs(),
            request_timeout_nanos: self.limits.request_timeout.subsec_nanos(),
            outbound_sessions_per_source: as_u64(self.limits.outbound_sessions_per_source)?,
            outbound_bytes_per_source: as_u64(self.limits.outbound_bytes_per_source)?,
            server_request_gates_per_source: as_u64(self.limits.server_request_gates_per_source)?,
        })
    }

    fn lifecycle_geometry(&self) -> Result<MergeSidecarLifecycleGeometryV3, MergeSidecarError> {
        self.lifecycle_geometry_for_server_roster(
            self.server_stream_capacity,
            self.server_roster_digest.clone(),
        )
    }

    fn lifecycle_geometry_for_server_roster(
        &self,
        server_stream_capacity: usize,
        server_roster_digest: MergeSidecarRosterDigest,
    ) -> Result<MergeSidecarLifecycleGeometryV3, MergeSidecarError> {
        let as_u64 = |value: usize| {
            u64::try_from(value)
                .map_err(|_| MergeSidecarError::Capacity("lifecycle journal geometry"))
        };
        let (server_request_gate_capacity, server_request_attempt_capacity) =
            Self::derive_server_request_capacities(
                self.reply_source_capacity,
                self.limits,
                server_stream_capacity,
            )?;
        Ok(MergeSidecarLifecycleGeometryV3 {
            runtime: self.lifecycle_runtime_geometry_v3()?,
            server_roster_digest,
            server_stream_capacity: as_u64(server_stream_capacity)?,
            server_request_gate_capacity: as_u64(server_request_gate_capacity)?,
            server_request_attempt_capacity: as_u64(server_request_attempt_capacity)?,
        })
    }

    fn lifecycle_max_snapshot_bytes_for_attempt_capacity(
        server_request_attempt_capacity: usize,
    ) -> Result<usize, MergeSidecarError> {
        let gate_bytes = server_request_attempt_capacity
            .checked_mul(LIFECYCLE_JOURNAL_GATE_BYTES)
            .ok_or(MergeSidecarError::Capacity(
                "lifecycle journal gate byte geometry",
            ))?;
        // Requester and responder semantic-stream records are independently
        // bounded; each record includes its durable non-zero stream epoch.
        let stream_bytes = MAX_CERTIFIED_MERGE_SEMANTIC_PEERS
            .checked_mul(2)
            .and_then(|count| count.checked_mul(LIFECYCLE_JOURNAL_STREAM_BYTES))
            .ok_or(MergeSidecarError::Capacity(
                "lifecycle journal stream byte geometry",
            ))?;
        LIFECYCLE_JOURNAL_BASE_BYTES
            .checked_add(gate_bytes)
            .and_then(|bytes| bytes.checked_add(stream_bytes))
            .ok_or(MergeSidecarError::Capacity(
                "lifecycle journal total byte geometry",
            ))
    }

    fn lifecycle_protocol_max_snapshot_bytes(&self) -> Result<usize, MergeSidecarError> {
        let (_, attempts) = Self::derive_server_request_capacities(
            self.reply_source_capacity,
            self.limits,
            MAX_CERTIFIED_MERGE_SEMANTIC_PEERS,
        )?;
        Self::lifecycle_max_snapshot_bytes_for_attempt_capacity(attempts)
    }

    fn lifecycle_snapshot(&self) -> Result<MergeSidecarLifecycleSnapshotV3, MergeSidecarError> {
        let request_streams = self
            .request_streams
            .iter()
            .map(|(responder, stream)| RequestStreamLifecycleV3 {
                responder: responder.clone(),
                service_generation: stream.service_generation,
                stream_epoch: stream.stream_epoch,
                next_sequence: stream.next_sequence,
                closed_through: stream.closed_through,
                acknowledged_through: stream.acknowledged_through,
            })
            .collect();
        let server_streams = self
            .server_streams
            .iter()
            .map(|(requester, stream)| ServerStreamLifecycleV3 {
                requester: requester.clone(),
                service_generation: self.server_service_generation,
                stream_epoch: stream.stream_epoch,
                closed_through: stream.closed_through,
                highest_sequence: stream.highest_sequence,
            })
            .collect();
        let mut server_request_gates = Vec::with_capacity(self.server_request_gates.len());
        for ((requester, request_id), gate) in &self.server_request_gates {
            let mut attempts = Vec::with_capacity(gate.attempts.len());
            for (source, attempt) in &gate.attempts {
                let source = match source {
                    ServerRequestSource::Synthetic(peer) => {
                        DurableServerRequestSourceV3::Synthetic(peer.clone())
                    }
                    ServerRequestSource::Authenticated(_) => {
                        let route = attempt.reply_route.as_ref().ok_or_else(|| {
                            MergeSidecarError::LifecycleJournal(
                                "authenticated lifecycle attempt lost its route source".to_owned(),
                            )
                        })?;
                        DurableServerRequestSourceV3::Authenticated(
                            route.authenticated_source_peer().clone(),
                        )
                    }
                    ServerRequestSource::RecoveredAuthenticated(peer) => {
                        DurableServerRequestSourceV3::Authenticated(peer.clone())
                    }
                };
                let cursor = match attempt.cursor {
                    ServerResponseCursor::Pending(index) => DurableServerResponseCursorV3::Pending(
                        u64::try_from(index).map_err(|_| {
                            MergeSidecarError::LifecycleJournal(
                                "server response cursor is not representable".to_owned(),
                            )
                        })?,
                    ),
                    ServerResponseCursor::Complete => DurableServerResponseCursorV3::Complete,
                };
                attempts.push(ServerRequestAttemptLifecycleV3 {
                    source,
                    cursor,
                    pending_flush_chunk: attempt
                        .pending_flush_chunk
                        .as_ref()
                        .map(ServerPendingChunkLifecycleV3::from),
                });
            }
            server_request_gates.push(ServerRequestGateLifecycleV3 {
                requester: requester.clone(),
                request_id: *request_id,
                request: gate.request.clone(),
                request_hash: gate.request_hash,
                service_generation: gate.service_generation,
                stream_epoch: gate.stream_epoch,
                semantic_sequence: gate.semantic_sequence,
                source_capacity: gate.source_capacity.map(|capacity| {
                    u64::try_from(capacity)
                        .expect("validated reply-source capacity is representable as u64")
                }),
                attempts,
            });
        }
        Ok(MergeSidecarLifecycleSnapshotV3::new(
            MergeSidecarLifecyclePayloadV3 {
                version: LIFECYCLE_JOURNAL_VERSION_V3,
                root_generation: self
                    .lifecycle_journal
                    .as_ref()
                    .and_then(|journal| journal.committed.as_ref())
                    .map_or(0, |marker| marker.root_generation),
                geometry: self.lifecycle_geometry()?,
                next_stream_epoch: self.next_stream_epoch,
                server_service_generation: self.server_service_generation,
                materialization_requester_cursor: self.materialization_requester_cursor.clone(),
                request_streams,
                server_streams,
                server_request_gates,
            },
        ))
    }

    fn configure_prior_lifecycle_server_geometry(
        &mut self,
        geometry: &MergeSidecarLifecycleGeometryV3,
    ) -> Result<(), MergeSidecarError> {
        if geometry.runtime != self.lifecycle_runtime_geometry_v3()? {
            return Err(MergeSidecarError::LifecycleJournal(
                "lifecycle journal non-roster geometry drift".to_owned(),
            ));
        }
        let server_stream_capacity =
            usize::try_from(geometry.server_stream_capacity).map_err(|_| {
                MergeSidecarError::LifecycleJournal(
                    "durable server roster capacity is not representable".to_owned(),
                )
            })?;
        let (gates, attempts) = Self::derive_server_request_capacities(
            self.reply_source_capacity,
            self.limits,
            server_stream_capacity,
        )
        .map_err(|error| MergeSidecarError::LifecycleJournal(error.to_string()))?;
        if usize::try_from(geometry.server_request_gate_capacity).ok() != Some(gates)
            || usize::try_from(geometry.server_request_attempt_capacity).ok() != Some(attempts)
        {
            return Err(MergeSidecarError::LifecycleJournal(
                "durable server roster geometry is internally inconsistent".to_owned(),
            ));
        }
        self.configure_server_roster_geometry(
            server_stream_capacity,
            geometry.server_roster_digest.clone(),
        )
        .map_err(|error| MergeSidecarError::LifecycleJournal(error.to_string()))
    }

    fn restore_lifecycle_snapshot(
        &mut self,
        snapshot: MergeSidecarLifecycleSnapshotV3,
        now: Instant,
    ) -> Result<(), MergeSidecarError> {
        if !snapshot.integrity_is_valid() {
            return Err(MergeSidecarError::LifecycleJournal(
                "lifecycle journal payload digest mismatch".to_owned(),
            ));
        }
        let snapshot = snapshot.payload;
        if snapshot.version != LIFECYCLE_JOURNAL_VERSION_V3
            || snapshot.geometry != self.lifecycle_geometry()?
        {
            return Err(MergeSidecarError::LifecycleJournal(
                "unsupported lifecycle journal version or geometry drift".to_owned(),
            ));
        }
        if snapshot.request_streams.len() > MAX_CERTIFIED_MERGE_SEMANTIC_PEERS
            || snapshot.server_streams.len() > self.server_stream_capacity
            || snapshot.server_request_gates.len() > self.server_request_gate_capacity
        {
            return Err(MergeSidecarError::LifecycleJournal(
                "lifecycle journal exceeds configured source geometry".to_owned(),
            ));
        }
        let mut request_streams = BTreeMap::new();
        let mut requester_epochs = BTreeSet::new();
        for stream in snapshot.request_streams {
            if stream.acknowledged_through > stream.closed_through
                || stream.closed_through > stream.next_sequence
                || stream.stream_epoch.get() > snapshot.next_stream_epoch
                || !requester_epochs.insert(stream.stream_epoch)
            {
                return Err(MergeSidecarError::LifecycleJournal(
                    "request stream lifecycle regressed".to_owned(),
                ));
            }
            let recovered = RequestStreamState {
                service_generation: stream.service_generation,
                stream_epoch: stream.stream_epoch,
                next_sequence: stream.next_sequence,
                closed_through: stream.next_sequence,
                acknowledged_through: stream.acknowledged_through,
                last_close_sent_at: None,
                last_close_message_hash: None,
                open_sequences: BTreeSet::new(),
            };
            if request_streams
                .insert(stream.responder, recovered)
                .is_some()
            {
                return Err(MergeSidecarError::LifecycleJournal(
                    "duplicate request stream lifecycle".to_owned(),
                ));
            }
        }
        let mut server_streams = BTreeMap::new();
        for stream in snapshot.server_streams {
            if stream.closed_through > stream.highest_sequence
                || stream.service_generation != snapshot.server_service_generation
                || server_streams
                    .insert(
                        stream.requester,
                        ServerStreamState {
                            stream_epoch: stream.stream_epoch,
                            closed_through: stream.closed_through,
                            highest_sequence: stream.highest_sequence,
                        },
                    )
                    .is_some()
            {
                return Err(MergeSidecarError::LifecycleJournal(
                    "server stream floor/high-water lifecycle diverged".to_owned(),
                ));
            }
        }
        let max_chunk_count =
            MAX_MERGE_LEDGER_ENTRY_BYTES.div_ceil(MAX_CERTIFIED_MERGE_CHUNK_BYTES);
        let mut server_request_gates = BTreeMap::new();
        let mut server_occurrences = BTreeSet::new();
        let mut requester_gate_counts = BTreeMap::<PeerId, usize>::new();
        let mut source_gate_counts = BTreeMap::<ServerRequestBudgetSource, usize>::new();
        let mut total_attempts = 0usize;
        for gate in snapshot.server_request_gates {
            let gate_requester = gate.requester.clone();
            let stream = server_streams.get(&gate.requester).ok_or_else(|| {
                MergeSidecarError::LifecycleJournal(
                    "server request gate has no stream state".to_owned(),
                )
            })?;
            if gate.request.requester != gate.requester
                || gate.request_id != gate.request.request_id
                || gate.request_hash != HashOf::new(&gate.request)
                || gate.request.request_id != gate.request.canonical_request_id()
                || gate.request.service_generation != gate.service_generation
                || gate.request.stream_epoch != gate.stream_epoch
                || gate.request.semantic_sequence != gate.semantic_sequence
                || gate.request.closed_through >= gate.request.semantic_sequence.get()
                || gate.request.encoded_len == 0
                || gate.request.encoded_len
                    > u64::try_from(MAX_MERGE_LEDGER_ENTRY_BYTES)
                        .expect("maximum merge entry size fits u64")
                || gate.service_generation != snapshot.server_service_generation
                || gate.stream_epoch != stream.stream_epoch
                || gate.request.closed_through > stream.closed_through
                || gate.semantic_sequence.get() <= stream.closed_through
                || gate.semantic_sequence.get() > stream.highest_sequence
                || gate.attempts.is_empty()
                || gate.source_capacity.is_some_and(|capacity| {
                    usize::try_from(capacity).ok() != Some(self.reply_source_capacity)
                })
            {
                return Err(MergeSidecarError::LifecycleJournal(
                    "invalid durable server request gate".to_owned(),
                ));
            }
            if !server_occurrences.insert((
                gate.requester.clone(),
                gate.service_generation,
                gate.stream_epoch,
                gate.semantic_sequence,
            )) {
                return Err(MergeSidecarError::LifecycleJournal(
                    "duplicate durable server semantic occurrence".to_owned(),
                ));
            }
            let source_capacity = gate
                .source_capacity
                .map(|capacity| {
                    usize::try_from(capacity).map_err(|_| {
                        MergeSidecarError::LifecycleJournal(
                            "durable source capacity is not representable".to_owned(),
                        )
                    })
                })
                .transpose()?;
            let response_len = usize::try_from(gate.request.encoded_len).map_err(|_| {
                MergeSidecarError::LifecycleJournal(
                    "durable request length is not representable".to_owned(),
                )
            })?;
            let expected_chunk_count = response_len.div_ceil(MAX_CERTIFIED_MERGE_CHUNK_BYTES);
            if gate.attempts.len() > source_capacity.unwrap_or(1) {
                return Err(MergeSidecarError::LifecycleJournal(
                    "durable server attempts exceed their source capacity".to_owned(),
                ));
            }
            total_attempts = total_attempts
                .checked_add(gate.attempts.len())
                .ok_or_else(|| {
                    MergeSidecarError::LifecycleJournal(
                        "server request attempt count overflowed".to_owned(),
                    )
                })?;
            if total_attempts > self.server_request_attempt_capacity {
                return Err(MergeSidecarError::LifecycleJournal(
                    "durable server attempts exceed configured geometry".to_owned(),
                ));
            }
            let mut attempts = BTreeMap::new();
            for attempt in gate.attempts {
                let source = match attempt.source {
                    DurableServerRequestSourceV3::Synthetic(peer)
                        if source_capacity.is_none() && peer == gate.requester =>
                    {
                        ServerRequestSource::Synthetic(peer)
                    }
                    DurableServerRequestSourceV3::Authenticated(peer)
                        if source_capacity.is_some() =>
                    {
                        ServerRequestSource::RecoveredAuthenticated(peer)
                    }
                    DurableServerRequestSourceV3::Synthetic(_)
                    | DurableServerRequestSourceV3::Authenticated(_) => {
                        return Err(MergeSidecarError::LifecycleJournal(
                            "durable server source kind differs from its route geometry".to_owned(),
                        ));
                    }
                };
                let cursor = match attempt.cursor {
                    DurableServerResponseCursorV3::Pending(index) => {
                        let index = usize::try_from(index).map_err(|_| {
                            MergeSidecarError::LifecycleJournal(
                                "durable server cursor is not representable".to_owned(),
                            )
                        })?;
                        if index >= expected_chunk_count || index >= max_chunk_count {
                            return Err(MergeSidecarError::LifecycleJournal(
                                "durable server cursor exceeds the maximum response".to_owned(),
                            ));
                        }
                        ServerResponseCursor::Pending(index)
                    }
                    DurableServerResponseCursorV3::Complete => ServerResponseCursor::Complete,
                };
                let pending_flush_chunk = attempt
                    .pending_flush_chunk
                    .map(ServerPendingChunkIdentity::from);
                if matches!(cursor, ServerResponseCursor::Complete) && pending_flush_chunk.is_some()
                {
                    return Err(MergeSidecarError::LifecycleJournal(
                        "terminal durable cursor retained an in-flight chunk".to_owned(),
                    ));
                }
                if let Some(pending) = &pending_flush_chunk {
                    let ServerResponseCursor::Pending(index) = cursor else {
                        unreachable!("terminal pending identity rejected above")
                    };
                    if pending.request_id != gate.request_id
                        || pending.service_generation != gate.service_generation
                        || pending.stream_epoch != gate.stream_epoch
                        || pending.semantic_sequence != gate.semantic_sequence
                        || pending.entry_hash != gate.request.entry_hash
                        || pending.encoded_len != gate.request.encoded_len
                        || pending.epoch_id != gate.request.epoch_id
                        || pending.reference_digest != gate.request.reference_digest
                        || pending.requester != gate.requester
                        || pending.responder != gate.request.responder
                        || usize::try_from(pending.chunk_index).ok() != Some(index)
                        || usize::try_from(pending.chunk_count).ok() != Some(expected_chunk_count)
                        || pending.chunk_index >= pending.chunk_count
                    {
                        return Err(MergeSidecarError::LifecycleJournal(
                            "durable pending chunk differs from its request gate".to_owned(),
                        ));
                    }
                }
                let materialization_retryable = matches!(cursor, ServerResponseCursor::Pending(_));
                if attempts
                    .insert(
                        source.clone(),
                        ServerRequestGateAttempt {
                            reply_route: None,
                            materialization_authorized: false,
                            authorized_materialization_route: None,
                            materialization_retryable,
                            cursor,
                            pending_flush_chunk,
                            inserted: now,
                        },
                    )
                    .is_some()
                {
                    return Err(MergeSidecarError::LifecycleJournal(
                        "duplicate durable server source attempt".to_owned(),
                    ));
                }
                if attempts
                    .keys()
                    .filter(|retained| retained.shares_budget_with(&source))
                    .count()
                    != 1
                {
                    return Err(MergeSidecarError::LifecycleJournal(
                        "durable server gate duplicates an authenticated source budget".to_owned(),
                    ));
                }
            }
            for source in attempts
                .keys()
                .map(ServerRequestSource::budget_source)
                .collect::<BTreeSet<_>>()
            {
                let count = source_gate_counts.entry(source).or_default();
                *count = count.checked_add(1).ok_or_else(|| {
                    MergeSidecarError::LifecycleJournal(
                        "durable authenticated-source gate count overflowed".to_owned(),
                    )
                })?;
                if *count > self.limits.server_request_gates_per_source {
                    return Err(MergeSidecarError::LifecycleJournal(
                        "durable gates exceed configured authenticated-source geometry".to_owned(),
                    ));
                }
            }
            let requester_count = requester_gate_counts.entry(gate_requester).or_default();
            *requester_count = requester_count.checked_add(1).ok_or_else(|| {
                MergeSidecarError::LifecycleJournal(
                    "durable requester gate count overflowed".to_owned(),
                )
            })?;
            if *requester_count > self.limits.inbound_sessions_per_peer {
                return Err(MergeSidecarError::LifecycleJournal(
                    "durable requester gates exceed their forward window".to_owned(),
                ));
            }
            let key = (gate.requester, gate.request_id);
            if server_request_gates
                .insert(
                    key,
                    ServerRequestGate {
                        request: gate.request,
                        request_hash: gate.request_hash,
                        service_generation: gate.service_generation,
                        stream_epoch: gate.stream_epoch,
                        semantic_sequence: gate.semantic_sequence,
                        source_capacity,
                        attempts,
                    },
                )
                .is_some()
            {
                return Err(MergeSidecarError::LifecycleJournal(
                    "duplicate durable server request gate".to_owned(),
                ));
            }
        }
        if server_streams.iter().any(|(requester, stream)| {
            let retained_high_water = server_request_gates
                .iter()
                .filter(|(key, gate)| {
                    &key.0 == requester && gate.stream_epoch == stream.stream_epoch
                })
                .map(|(_, gate)| gate.semantic_sequence.get())
                .fold(stream.closed_through, u64::max);
            stream.highest_sequence != retained_high_water
        }) {
            return Err(MergeSidecarError::LifecycleJournal(
                "server stream high-water differs from durable request gates".to_owned(),
            ));
        }
        if snapshot
            .materialization_requester_cursor
            .as_ref()
            .is_some_and(|requester| !server_streams.contains_key(requester))
        {
            return Err(MergeSidecarError::LifecycleJournal(
                "materialization cursor names no retained server stream".to_owned(),
            ));
        }
        self.next_stream_epoch = snapshot.next_stream_epoch;
        self.request_streams = request_streams;
        self.server_service_generation = snapshot.server_service_generation;
        self.server_streams = server_streams;
        self.materialization_requester_cursor = snapshot.materialization_requester_cursor;
        self.server_request_gates = server_request_gates;
        self.outbound.clear();
        self.outbound_order.clear();
        self.pending_server_closures.clear();
        // Exact-output fanouts and writer-flush receipts are process-local and
        // cannot survive the restart which owns snapshot restoration.
        self.server_closure_handoff_pending = false;
        Ok(())
    }

    /// Open the crash-safe semantic lifecycle journal under the Kura root.
    #[cfg(test)]
    pub(crate) fn open_durable(
        store_root: &Path,
        reply_source_capacity: usize,
        limits: MergeSidecarLimits,
    ) -> Result<Self, MergeSidecarError> {
        Self::open_durable_with_server_stream_capacity(
            store_root,
            reply_source_capacity,
            limits,
            MAX_CERTIFIED_MERGE_SEMANTIC_PEERS,
            unbound_test_merge_sidecar_roster_digest(),
        )
    }

    /// Open the crash-safe lifecycle journal for one canonical roster.
    ///
    /// A valid prior snapshot with a different roster identity is restored
    /// under its own recorded geometry, then crash-consistently fenced into
    /// the supplied roster before this method returns.
    pub(crate) fn open_durable_with_server_stream_capacity(
        store_root: &Path,
        reply_source_capacity: usize,
        limits: MergeSidecarLimits,
        server_stream_capacity: usize,
        server_roster_digest: MergeSidecarRosterDigest,
    ) -> Result<Self, MergeSidecarError> {
        let target_roster_digest = server_roster_digest.clone();
        let mut transport = Self::with_limits_and_server_stream_capacity(
            reply_source_capacity,
            limits,
            server_stream_capacity,
            server_roster_digest,
        )?;
        let (mut journal, snapshot) = MergeSidecarLifecycleJournal::open(
            store_root,
            transport.lifecycle_protocol_max_snapshot_bytes()?,
        )?;
        let restored = snapshot.is_some();
        if let Some(snapshot) = snapshot.as_ref() {
            transport.configure_prior_lifecycle_server_geometry(&snapshot.payload.geometry)?;
            transport.restore_lifecycle_snapshot(snapshot.clone(), Instant::now())?;
        }
        journal.finalize_validated_open(snapshot.as_ref())?;
        transport.lifecycle_journal = Some(journal);
        transport = if restored {
            transport.rehydrate_after_lifecycle_restore(
                reply_source_capacity,
                limits,
                server_stream_capacity,
                target_roster_digest,
                RestoredLifecycleResponderFence,
            )?
        } else {
            transport.rehydrate_with_exact_geometry(
                reply_source_capacity,
                limits,
                server_stream_capacity,
                target_roster_digest,
                Instant::now(),
            )?
        };
        transport.persist_lifecycle_state()?;
        Ok(transport)
    }

    fn persist_lifecycle_projection(
        &mut self,
        snapshot: MergeSidecarLifecycleSnapshotV3,
    ) -> Result<(), MergeSidecarError> {
        let Some(journal) = self.lifecycle_journal.as_mut() else {
            return Ok(());
        };
        journal.persist_next(snapshot)?;
        Ok(())
    }

    fn preflight_lifecycle_mutation(&mut self) -> Result<(), MergeSidecarError> {
        let Some(journal) = self.lifecycle_journal.as_mut() else {
            return Ok(());
        };
        journal.preflight_next_commit()
    }

    /// Atomically persist all semantic request ownership and non-regressing cursors.
    pub(crate) fn persist_lifecycle_state(&mut self) -> Result<(), MergeSidecarError> {
        if self.lifecycle_journal.is_none() {
            return Ok(());
        }
        let snapshot = self.lifecycle_snapshot()?;
        self.persist_lifecycle_projection(snapshot)
    }

    /// Obstruct the next durable lifecycle write for lane fail-stop tests.
    #[cfg(test)]
    pub(crate) fn obstruct_lifecycle_journal_temp_for_test(&self) {
        let journal = self
            .lifecycle_journal
            .as_ref()
            .expect("durable merge-sidecar transport has a lifecycle journal");
        fs::create_dir(journal.temp_path())
            .expect("create an unsafe lifecycle journal temp artifact");
    }

    /// Return the lifecycle-state replacement path for crash-boundary tests.
    #[cfg(test)]
    pub(crate) fn lifecycle_journal_temp_path_for_test(&self) -> PathBuf {
        self.lifecycle_journal
            .as_ref()
            .expect("durable merge-sidecar transport has a lifecycle journal")
            .temp_path()
    }

    /// Return the lifecycle state path for exact crash-boundary assertions.
    #[cfg(test)]
    pub(crate) fn lifecycle_journal_state_path_for_test(&self) -> PathBuf {
        self.lifecycle_journal
            .as_ref()
            .expect("durable merge-sidecar transport has a lifecycle journal")
            .state_path()
    }

    /// Return the independent root high-water path for crash-boundary assertions.
    #[cfg(test)]
    pub(crate) fn lifecycle_root_high_water_path_for_test(&self) -> PathBuf {
        self.lifecycle_journal
            .as_ref()
            .expect("durable merge-sidecar transport has a lifecycle journal")
            .root_high_water_path()
    }

    /// Inject a one-shot failure after state replacement but before its parent fsync.
    #[cfg(test)]
    pub(crate) fn fail_after_lifecycle_state_replace_before_sync_for_test(&mut self) {
        self.lifecycle_journal
            .as_mut()
            .expect("durable merge-sidecar transport has a lifecycle journal")
            .fail_after_state_replace_before_directory_sync = true;
    }

    /// Inject a one-shot failure after state publication but before root publication.
    #[cfg(test)]
    pub(crate) fn fail_after_lifecycle_state_publish_for_test(&mut self) {
        self.lifecycle_journal
            .as_mut()
            .expect("durable merge-sidecar transport has a lifecycle journal")
            .fail_after_state_publish = true;
    }

    /// Inject a one-shot failure after root replacement but before its parent fsync.
    #[cfg(test)]
    pub(crate) fn fail_after_lifecycle_root_replace_before_sync_for_test(&mut self) {
        self.lifecycle_journal
            .as_mut()
            .expect("durable merge-sidecar transport has a lifecycle journal")
            .fail_after_root_replace_before_store_sync = true;
    }

    /// Inject a one-shot failure after the root commit is durable but before memory publication.
    #[cfg(test)]
    pub(crate) fn fail_after_lifecycle_root_publish_for_test(&mut self) {
        self.lifecycle_journal
            .as_mut()
            .expect("durable merge-sidecar transport has a lifecycle journal")
            .fail_after_root_publish = true;
    }

    /// Obstruct only the terminal-retirement write after admission is durable.
    #[cfg(test)]
    pub(crate) fn obstruct_next_terminal_retirement_persist_for_test(&mut self) {
        assert!(
            self.lifecycle_journal.is_some(),
            "terminal-retirement obstruction requires a durable transport"
        );
        self.obstruct_next_terminal_retirement_persist = true;
    }

    /// Return whether an exact server gate remains owned by the transport.
    #[cfg(test)]
    pub(crate) fn has_server_request_gate_for_test(
        &self,
        sender: &PeerId,
        request: &CertifiedMergeSidecarRequestV1,
    ) -> bool {
        self.server_request_gates
            .get(&(sender.clone(), request.request_id))
            .is_some_and(|gate| gate.request.same_occurrence_except_close_floor(request))
    }

    /// Advance an otherwise quiescent responder fence for a changed test roster.
    #[cfg(test)]
    pub(crate) fn transition_server_service_generation_for_test(
        &mut self,
        server_roster: &[PeerId],
    ) -> Result<(), MergeSidecarError> {
        self.transition_server_service_generation(
            server_roster.len(),
            canonical_merge_sidecar_roster_digest(server_roster),
        )
    }

    /// Reuse process-local ownership across an identity-checked height rollover.
    ///
    /// An identical canonical roster preserves responder state and requires
    /// identical capacity. A changed roster advances the durable service
    /// generation together with the new geometry only after every
    /// responder-owned stream and output occurrence is terminal. Requester-side
    /// streams and inbound assemblies survive either path.
    pub(crate) fn rehydrate_with_exact_geometry(
        mut self,
        reply_source_capacity: usize,
        limits: MergeSidecarLimits,
        server_stream_capacity: usize,
        server_roster_digest: MergeSidecarRosterDigest,
        _now: Instant,
    ) -> Result<Self, MergeSidecarError> {
        self.validate_retained_height_geometry(reply_source_capacity, limits)?;
        if self.server_roster_digest != server_roster_digest {
            self.transition_server_service_generation(
                server_stream_capacity,
                server_roster_digest,
            )?;
            return Ok(self);
        }
        if self.server_stream_capacity != server_stream_capacity {
            return Err(MergeSidecarError::Capacity(
                "merge-sidecar retained-height roster capacity drift",
            ));
        }
        self.requeue_retained_outbound_after_height_rollover();
        Ok(self)
    }

    /// Rehydrate after consuming the exact predecessor's durable output handoff.
    ///
    /// Equal roster identity preserves responder state and reproduces each
    /// current chunk for the successor's exact writer. A changed certified
    /// roster may supersede non-terminal responder tables because the move-only
    /// authority proves that every predecessor exact-output writer and queued
    /// occurrence has been durably sealed. The successor generation and empty
    /// responder projection are committed before memory changes; requester-side
    /// streams and inbound assemblies are preserved.
    pub(crate) fn rehydrate_with_exact_geometry_after_durable_handoff(
        mut self,
        reply_source_capacity: usize,
        limits: MergeSidecarLimits,
        server_stream_capacity: usize,
        server_roster_digest: MergeSidecarRosterDigest,
        _now: Instant,
        authority: DurableMergeSidecarRolloverAuthority,
    ) -> Result<Self, MergeSidecarError> {
        self.validate_retained_height_geometry(reply_source_capacity, limits)?;
        if self.server_roster_digest != server_roster_digest {
            self.transition_server_service_generation_after_durable_handoff(
                server_stream_capacity,
                server_roster_digest,
                authority,
            )?;
            return Ok(self);
        }
        drop(authority);
        if self.server_stream_capacity != server_stream_capacity {
            return Err(MergeSidecarError::Capacity(
                "merge-sidecar retained-height roster capacity drift",
            ));
        }
        // The exact-output handoff sealed any previously drained closure
        // occurrence. Undrained authenticated prefixes remain queued.
        self.server_closure_handoff_pending = false;
        self.requeue_retained_outbound_after_height_rollover();
        Ok(self)
    }

    fn rehydrate_after_lifecycle_restore(
        mut self,
        reply_source_capacity: usize,
        limits: MergeSidecarLimits,
        server_stream_capacity: usize,
        server_roster_digest: MergeSidecarRosterDigest,
        _authority: RestoredLifecycleResponderFence,
    ) -> Result<Self, MergeSidecarError> {
        self.validate_retained_height_geometry(reply_source_capacity, limits)?;
        if self.server_roster_digest != server_roster_digest {
            self.transition_server_service_generation_after_exact_output_fence(
                server_stream_capacity,
                server_roster_digest,
            )?;
            return Ok(self);
        }
        if self.server_stream_capacity != server_stream_capacity {
            return Err(MergeSidecarError::Capacity(
                "merge-sidecar retained-height roster capacity drift",
            ));
        }
        self.requeue_retained_outbound_after_height_rollover();
        Ok(self)
    }

    fn validate_retained_height_geometry(
        &self,
        reply_source_capacity: usize,
        limits: MergeSidecarLimits,
    ) -> Result<(), MergeSidecarError> {
        if self.reply_source_capacity != reply_source_capacity || self.limits != limits {
            return Err(MergeSidecarError::Capacity(
                "merge-sidecar retained-height geometry drift",
            ));
        }
        Ok(())
    }

    fn requeue_retained_outbound_after_height_rollover(&mut self) {
        // The height-local exact-output worker has already relinquished its
        // writer occurrences under the durable rollover authority. Preserve
        // each source's current chunk, but make every formerly in-flight item
        // eligible for an exact retry in this height. The receiver deduplicates
        // the immutable chunk identity if the prior writer flushed before its
        // acknowledgement was observed.
        let mut retained_order = BTreeSet::new();
        self.outbound_order.retain(|attempt_key| {
            let valid = self
                .outbound
                .get(&attempt_key.0)
                .is_some_and(|transfer| transfer.attempts.contains_key(&attempt_key.1));
            valid && retained_order.insert(attempt_key.clone())
        });
        for (key, transfer) in &mut self.outbound {
            for (source, attempt) in &mut transfer.attempts {
                attempt.in_flight_chunk = None;
                let attempt_key = (key.clone(), source.clone());
                if retained_order.insert(attempt_key.clone()) {
                    self.outbound_order.push_back(attempt_key);
                }
                attempt.queued = true;
            }
        }
    }

    fn validate_reference_len(
        reference: &CertifiedMergeLedgerReference,
    ) -> Result<usize, MergeSidecarError> {
        let len = usize::try_from(reference.encoded_len)
            .map_err(|_| MergeSidecarError::InvalidEncodedLength(reference.encoded_len))?;
        if len == 0 || len > MAX_MERGE_LEDGER_ENTRY_BYTES {
            return Err(MergeSidecarError::InvalidEncodedLength(
                reference.encoded_len,
            ));
        }
        Ok(len)
    }

    fn allocate_request_sequence(
        &mut self,
        responder: &PeerId,
    ) -> Result<
        (
            CertifiedMergeSidecarStreamEpochV1,
            CertifiedMergeSidecarSemanticSequenceV1,
            u64,
        ),
        MergeSidecarError,
    > {
        if !self.request_streams.contains_key(responder) {
            let reclaim = (self.request_streams.len() >= MAX_CERTIFIED_MERGE_SEMANTIC_PEERS)
                .then(|| {
                    self.request_streams
                        .iter()
                        // A sent Close remains durable retry ownership until
                        // its exact CloseAck advances the acknowledgement floor.
                        .find(|(_, stream)| {
                            stream.open_sequences.is_empty()
                                && stream.closed_through == stream.acknowledged_through
                        })
                        .map(|(peer, _)| peer.clone())
                })
                .flatten();
            if self.request_streams.len() >= MAX_CERTIFIED_MERGE_SEMANTIC_PEERS && reclaim.is_none()
            {
                return Err(MergeSidecarError::Capacity(
                    "requester semantic responder geometry",
                ));
            }
            // Stage every fallible operation before reclaiming durable state.
            // An exhausted epoch counter must leave both memory and journal
            // byte-for-byte unchanged.
            let next_stream_epoch =
                self.next_stream_epoch
                    .checked_add(1)
                    .ok_or(MergeSidecarError::Capacity(
                        "semantic stream epoch exhausted",
                    ))?;
            let stream_epoch = CertifiedMergeSidecarStreamEpochV1(
                NonZeroU64::new(next_stream_epoch)
                    .expect("a successfully incremented stream epoch is non-zero"),
            );
            if let Some(reclaim) = reclaim {
                self.request_streams.remove(&reclaim);
            }
            self.next_stream_epoch = next_stream_epoch;
            self.request_streams
                .insert(responder.clone(), RequestStreamState::new(stream_epoch));
        }
        let stream = self
            .request_streams
            .get_mut(responder)
            .expect("request stream was inserted above");
        let (semantic_sequence, closed_through) = stream.allocate()?;
        Ok((stream.stream_epoch, semantic_sequence, closed_through))
    }

    fn close_request_sequence(
        &mut self,
        responder: &PeerId,
        stream_epoch: CertifiedMergeSidecarStreamEpochV1,
        semantic_sequence: CertifiedMergeSidecarSemanticSequenceV1,
    ) {
        if let Some(stream) = self
            .request_streams
            .get_mut(responder)
            .filter(|stream| stream.stream_epoch == stream_epoch)
        {
            stream.close(semantic_sequence);
        }
    }

    fn due_close_responders(&self, now: Instant) -> VecDeque<PeerId> {
        self.request_streams
            .iter()
            .filter(|(_, stream)| stream.close_due(now, self.limits.request_timeout))
            .map(|(responder, _)| responder.clone())
            .collect()
    }

    fn begin_close(
        &mut self,
        requester: &PeerId,
        responder: &PeerId,
        now: Instant,
    ) -> Option<MergeSidecarPost> {
        let stream = self.request_streams.get_mut(responder)?;
        if !stream.close_due(now, self.limits.request_timeout) {
            return None;
        }
        let close = stream.emit_close(requester, responder, now);
        Some(MergeSidecarPost {
            peer: responder.clone(),
            reply_route: None,
            message: Arc::new(CertifiedMergeSidecarMessage::Close(close)),
        })
    }

    fn begin_request_or_close(
        &mut self,
        requester: &PeerId,
        idle: &mut VecDeque<InboundSidecarKey>,
        close_responders: &mut VecDeque<PeerId>,
        now: Instant,
    ) -> Result<Option<MergeSidecarPost>, MergeSidecarError> {
        let contended = !idle.is_empty() && !close_responders.is_empty();
        let close_first = !close_responders.is_empty() && (idle.is_empty() || self.tick_close_next);
        if close_first {
            while let Some(responder) = close_responders.pop_front() {
                if let Some(post) = self.begin_close(requester, &responder, now) {
                    self.timeout_retry_close_deferred = false;
                    if contended {
                        self.tick_close_next = false;
                    }
                    return Ok(Some(post));
                }
            }
        }
        while let Some(key) = idle.pop_front() {
            if let Some(post) = self.begin_request(key, requester, now)? {
                if contended {
                    self.tick_close_next = true;
                }
                return Ok(Some(post));
            }
        }
        if !close_first {
            while let Some(responder) = close_responders.pop_front() {
                if let Some(post) = self.begin_close(requester, &responder, now) {
                    self.timeout_retry_close_deferred = false;
                    return Ok(Some(post));
                }
            }
        }
        Ok(None)
    }

    pub(crate) fn acknowledge_close(
        &mut self,
        sender: &PeerId,
        ack: &CertifiedMergeSidecarCloseAckV1,
        local_peer: &PeerId,
    ) -> Result<bool, MergeSidecarError> {
        if ack.version != CERTIFIED_MERGE_SIDECAR_VERSION_V1 {
            return Err(MergeSidecarError::UnsupportedVersion(ack.version));
        }
        if &ack.requester != local_peer || &ack.responder != sender {
            return Err(MergeSidecarError::PeerIdentityMismatch);
        }
        if ack.closed_through == 0 || ack.close_id != ack.canonical_close_id() {
            return Err(MergeSidecarError::CloseIdMismatch);
        }
        let Some(stream) = self.request_streams.get(sender) else {
            // The exact ACK may be duplicated after its first application
            // reclaimed the terminal stream. Its canonical identity and
            // authenticated endpoints were checked above, so retaining no
            // tombstone and treating the duplicate as a no-op is both bounded
            // and idempotent. A reallocated stream is still protected by the
            // generation/epoch check below.
            return Ok(false);
        };
        if stream.service_generation != ack.service_generation
            || stream.stream_epoch != ack.stream_epoch
        {
            return Err(MergeSidecarError::UnsolicitedResponse);
        }
        if ack.closed_through <= stream.acknowledged_through
            || ack.closed_through > stream.closed_through
        {
            return Ok(false);
        }
        self.preflight_lifecycle_mutation()?;
        let stream = self
            .request_streams
            .get_mut(sender)
            .expect("preflight cannot remove the checked request stream");
        let advanced = stream.acknowledge_close(ack.closed_through);
        debug_assert!(advanced, "the immutable preflight established ACK progress");
        let retire =
            stream.open_sequences.is_empty() && stream.acknowledged_through == stream.next_sequence;
        if retire {
            self.request_streams.remove(sender);
        }
        self.persist_lifecycle_state()?;
        Ok(advanced)
    }

    /// Apply an authenticated responder-generation fence.
    ///
    /// A strictly newer Hint retires every old-generation attempt to that
    /// responder, starts a fresh requester stream epoch, and persists the new
    /// fence before any retry can be emitted. Stale or unaffiliated Hints are
    /// harmless no-ops.
    pub(crate) fn acknowledge_generation_hint(
        &mut self,
        sender: &PeerId,
        hint: &CertifiedMergeSidecarGenerationHintV1,
        local_peer: &PeerId,
    ) -> Result<bool, MergeSidecarError> {
        if hint.version != CERTIFIED_MERGE_SIDECAR_VERSION_V1 {
            return Err(MergeSidecarError::UnsupportedVersion(hint.version));
        }
        if &hint.requester != local_peer || &hint.responder != sender {
            return Err(MergeSidecarError::PeerIdentityMismatch);
        }
        if hint.hint_id != hint.canonical_hint_id() {
            return Err(MergeSidecarError::RequestIdMismatch);
        }
        let Some(stream) = self.request_streams.get(sender) else {
            return Ok(false);
        };
        if hint.current_generation <= stream.service_generation
            || hint.observed_generation > stream.service_generation
        {
            return Ok(false);
        }
        let observed_active_request = self.inbound.values().any(|assembly| {
            assembly.current.as_ref().is_some_and(|attempt| {
                &attempt.holder == sender
                    && attempt.service_generation == hint.observed_generation
                    && attempt.message_hash == hint.observed_message_hash
            })
        });
        let observed_close = stream.last_close_message_hash == Some(hint.observed_message_hash)
            && stream.service_generation == hint.observed_generation;
        if !observed_active_request && !observed_close {
            return Ok(false);
        }

        let next_stream_epoch =
            self.next_stream_epoch
                .checked_add(1)
                .ok_or(MergeSidecarError::Capacity(
                    "semantic stream epoch exhausted",
                ))?;
        let stream_epoch = CertifiedMergeSidecarStreamEpochV1(
            NonZeroU64::new(next_stream_epoch)
                .expect("a successfully incremented stream epoch is non-zero"),
        );
        let mut replacement = RequestStreamState::new(stream_epoch);
        replacement.service_generation = hint.current_generation;

        // Stage and persist the exact durable replacement before resetting any
        // process-local assembly or allowing a new request to be scheduled.
        if self.lifecycle_journal.is_some() {
            let mut snapshot = self.lifecycle_snapshot()?;
            snapshot.payload.next_stream_epoch = next_stream_epoch;
            let durable = snapshot
                .payload
                .request_streams
                .iter_mut()
                .find(|candidate| &candidate.responder == sender)
                .expect("live request stream is represented in its lifecycle snapshot");
            durable.service_generation = hint.current_generation;
            durable.stream_epoch = stream_epoch;
            durable.next_sequence = 0;
            durable.closed_through = 0;
            durable.acknowledged_through = 0;
            snapshot.payload_hash = HashOf::new(&snapshot.payload);
            self.persist_lifecycle_projection(snapshot)?;
        }

        for assembly in self.inbound.values_mut() {
            if assembly.current.as_ref().is_some_and(|attempt| {
                &attempt.holder == sender && attempt.service_generation < hint.current_generation
            }) {
                assembly.current = None;
                assembly.chunks.clear();
                assembly.received_bytes = 0;
                assembly.complete_pending_validation = false;
            }
        }
        self.next_stream_epoch = next_stream_epoch;
        self.request_streams.insert(sender.clone(), replacement);
        Ok(true)
    }

    fn inbound_peer_session_count(&self, peer: &PeerId) -> usize {
        self.inbound
            .values()
            .filter(|assembly| {
                assembly
                    .current
                    .as_ref()
                    .is_some_and(|attempt| &attempt.holder == peer)
            })
            .count()
    }

    fn ordinary_inbound_session_count(&self) -> usize {
        self.inbound
            .values()
            .filter(|assembly| assembly.priority == InboundPriority::Ordinary)
            .count()
    }

    fn ordinary_inbound_peer_session_count(&self, peer: &PeerId) -> usize {
        self.inbound
            .values()
            .filter(|assembly| {
                assembly.priority == InboundPriority::Ordinary
                    && assembly
                        .current
                        .as_ref()
                        .is_some_and(|attempt| &attempt.holder == peer)
            })
            .count()
    }

    fn inbound_received_bytes(&self) -> usize {
        self.inbound
            .values()
            .map(|assembly| assembly.received_bytes)
            .sum()
    }

    fn inbound_reserved_bytes(&self) -> usize {
        self.inbound
            .values()
            .map(|assembly| usize::try_from(assembly.reference.encoded_len).unwrap_or(usize::MAX))
            .sum()
    }

    fn ordinary_inbound_reserved_bytes(&self) -> usize {
        self.inbound
            .values()
            .filter(|assembly| assembly.priority == InboundPriority::Ordinary)
            .map(|assembly| usize::try_from(assembly.reference.encoded_len).unwrap_or(usize::MAX))
            .sum()
    }

    fn inbound_peer_reserved_bytes(&self, peer: &PeerId) -> usize {
        self.inbound
            .values()
            .filter(|assembly| {
                assembly
                    .current
                    .as_ref()
                    .is_some_and(|attempt| &attempt.holder == peer)
            })
            .map(|assembly| usize::try_from(assembly.reference.encoded_len).unwrap_or(usize::MAX))
            .sum()
    }

    fn ordinary_inbound_peer_reserved_bytes(&self, peer: &PeerId) -> usize {
        self.inbound
            .values()
            .filter(|assembly| {
                assembly.priority == InboundPriority::Ordinary
                    && assembly
                        .current
                        .as_ref()
                        .is_some_and(|attempt| &attempt.holder == peer)
            })
            .map(|assembly| usize::try_from(assembly.reference.encoded_len).unwrap_or(usize::MAX))
            .sum()
    }

    fn inbound_peer_received_bytes(&self, peer: &PeerId) -> usize {
        self.inbound
            .values()
            .filter(|assembly| {
                assembly
                    .current
                    .as_ref()
                    .is_some_and(|attempt| &attempt.holder == peer)
            })
            .map(|assembly| assembly.received_bytes)
            .sum()
    }

    fn deferred_count(&self) -> usize {
        self.inbound
            .values()
            .map(|assembly| assembly.deferred.len())
            .sum()
    }

    fn ordinary_deferred_count(&self) -> usize {
        self.inbound
            .values()
            .filter(|assembly| assembly.priority == InboundPriority::Ordinary)
            .map(|assembly| assembly.deferred.len())
            .sum()
    }

    fn begin_request(
        &mut self,
        key: InboundSidecarKey,
        requester: &PeerId,
        now: Instant,
    ) -> Result<Option<MergeSidecarPost>, MergeSidecarError> {
        let (holders, start_cursor, priority) = {
            let Some(assembly) = self.inbound.get(&key) else {
                return Ok(None);
            };
            if assembly.current.is_some() || assembly.complete_pending_validation {
                return Ok(None);
            }
            (
                assembly.holders.clone(),
                assembly.holder_cursor,
                assembly.priority,
            )
        };
        let selected = (0..holders.len()).find_map(|offset| {
            let index = (start_cursor + offset) % holders.len();
            let holder = &holders[index];
            let requested_len = self
                .inbound
                .get(&key)
                .and_then(|assembly| usize::try_from(assembly.reference.encoded_len).ok())
                .unwrap_or(usize::MAX);
            let full_peer_capacity = self.inbound_peer_session_count(holder)
                < self.limits.inbound_sessions_per_peer
                && self
                    .inbound_peer_reserved_bytes(holder)
                    .saturating_add(requested_len)
                    <= self.limits.inbound_assembly_bytes_per_peer;
            let priority_capacity = priority == InboundPriority::Decided
                || (self.ordinary_inbound_peer_session_count(holder)
                    < self.limits.inbound_sessions_per_peer - RESERVED_DECIDED_INBOUND_SESSIONS
                    && self
                        .ordinary_inbound_peer_reserved_bytes(holder)
                        .saturating_add(requested_len)
                        <= self.limits.inbound_assembly_bytes_per_peer
                            - RESERVED_DECIDED_INBOUND_BYTES);
            if holder == requester || !full_peer_capacity || !priority_capacity {
                None
            } else {
                Some((index, holder.clone()))
            }
        });
        let Some((holder_index, holder)) = selected else {
            return Ok(None);
        };
        self.preflight_lifecycle_mutation()?;
        let (stream_epoch, semantic_sequence, closed_through) =
            self.allocate_request_sequence(&holder)?;
        let service_generation = self
            .request_streams
            .get(&holder)
            .expect("request stream was allocated for the selected holder")
            .service_generation;
        let assembly = self
            .inbound
            .get_mut(&key)
            .expect("assembly exists while beginning request");
        let previous_attempts = assembly.attempts;
        assembly.attempts = assembly.attempts.saturating_add(1);
        assembly.holder_cursor = (holder_index + 1) % holders.len();
        assembly.chunks.clear();
        assembly.received_bytes = 0;
        let reference = &assembly.reference;
        let mut request = CertifiedMergeSidecarRequestV1 {
            version: CERTIFIED_MERGE_SIDECAR_VERSION_V1,
            service_generation,
            stream_epoch,
            semantic_sequence,
            closed_through,
            request_id: Hash::prehashed([0; Hash::LENGTH]),
            entry_hash: key.0,
            encoded_len: reference.encoded_len,
            epoch_id: reference.epoch_id,
            reference_digest: key.1,
            requester: requester.clone(),
            responder: holder.clone(),
        };
        request.bind_canonical_request_id();
        let message_hash = HashOf::new(&request).into();
        assembly.current = Some(RequestAttempt {
            id: request.request_id,
            message_hash,
            service_generation,
            stream_epoch,
            semantic_sequence,
            holder: holder.clone(),
            last_progress_at: now,
            previous_holder_cursor: start_cursor,
            previous_attempts,
        });
        self.inbound_cursor = Some(key);
        self.persist_lifecycle_state()?;
        Ok(Some(MergeSidecarPost {
            peer: holder,
            reply_route: None,
            message: Arc::new(CertifiedMergeSidecarMessage::Request(request)),
        }))
    }

    /// Return a request to the idle state when the caller's bounded outbound
    /// queue could not retain the post. No network attempt occurred, so a
    /// later bounded tick may select a holder immediately without waiting for
    /// the ordinary response timeout.
    pub(crate) fn release_unsent_request(
        &mut self,
        request: &CertifiedMergeSidecarRequestV1,
    ) -> Result<(), MergeSidecarError> {
        let key = (request.entry_hash, request.reference_digest);
        let Some(assembly) = self.inbound.get(&key) else {
            return Ok(());
        };
        if !assembly.current.as_ref().is_some_and(|attempt| {
            attempt.id == request.request_id
                && attempt.service_generation == request.service_generation
                && attempt.stream_epoch == request.stream_epoch
                && attempt.semantic_sequence == request.semantic_sequence
                && attempt.holder == request.responder
        }) {
            return Ok(());
        }
        self.preflight_lifecycle_mutation()?;
        let assembly = self
            .inbound
            .get_mut(&key)
            .expect("preflight cannot remove the checked inbound assembly");
        let attempt = assembly
            .current
            .take()
            .expect("matching request attempt was checked above");
        assembly.holder_cursor = attempt.previous_holder_cursor;
        assembly.attempts = attempt.previous_attempts;
        assembly.chunks.clear();
        assembly.received_bytes = 0;
        assembly.complete_pending_validation = false;
        self.close_request_sequence(
            &attempt.holder,
            attempt.stream_epoch,
            attempt.semantic_sequence,
        );
        self.persist_lifecycle_state()
    }

    /// Register a block whose exact sidecar is missing and begin a bounded
    /// request to one holder selected by its QC bitmap.
    pub(crate) fn defer_block(
        &mut self,
        block_hash: HashOf<BlockHeader>,
        height: u64,
        view: u64,
        reference: CertifiedMergeLedgerReference,
        requester: &PeerId,
        committed_height: u64,
        now: Instant,
    ) -> Result<Option<MergeSidecarPost>, MergeSidecarError> {
        self.defer_block_with_priority(
            block_hash,
            height,
            view,
            reference,
            requester,
            committed_height,
            now,
            InboundPriority::Ordinary,
        )
    }

    /// Register a decided carrier using capacity reserved from ordinary
    /// validation work, so unsigned same-hash reference variants cannot crowd
    /// the exact finality dependency out of global or per-holder limits.
    pub(crate) fn defer_decided_block(
        &mut self,
        block_hash: HashOf<BlockHeader>,
        height: u64,
        view: u64,
        reference: CertifiedMergeLedgerReference,
        requester: &PeerId,
        committed_height: u64,
        now: Instant,
    ) -> Result<Option<MergeSidecarPost>, MergeSidecarError> {
        self.defer_block_with_priority(
            block_hash,
            height,
            view,
            reference,
            requester,
            committed_height,
            now,
            InboundPriority::Decided,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn defer_block_with_priority(
        &mut self,
        block_hash: HashOf<BlockHeader>,
        height: u64,
        view: u64,
        reference: CertifiedMergeLedgerReference,
        requester: &PeerId,
        committed_height: u64,
        now: Instant,
        priority: InboundPriority,
    ) -> Result<Option<MergeSidecarPost>, MergeSidecarError> {
        Self::validate_reference_len(&reference)?;
        if height <= committed_height
            || height > committed_height.saturating_add(self.limits.future_block_distance)
        {
            return Err(MergeSidecarError::InvalidCarrierHeight);
        }
        let holders = certified_merge_sidecar_holders(&reference)?;
        let entry_hash = reference.entry_hash;
        let key = (entry_hash, certified_merge_reference_digest(&reference));
        let already_deferred = self
            .inbound
            .get(&key)
            .is_some_and(|assembly| assembly.deferred.contains_key(&block_hash));
        if !already_deferred
            && (self.deferred_count() >= self.limits.deferred_block_capacity
                || (priority == InboundPriority::Ordinary
                    && self.ordinary_deferred_count()
                        >= self.limits.deferred_block_capacity - RESERVED_DECIDED_DEFERRED_BLOCKS))
        {
            return Err(MergeSidecarError::Capacity("deferred block count"));
        }
        if !self.inbound.contains_key(&key) {
            if self.inbound.len() >= self.limits.inbound_session_capacity
                || (priority == InboundPriority::Ordinary
                    && self.ordinary_inbound_session_count()
                        >= self.limits.inbound_session_capacity - RESERVED_DECIDED_INBOUND_SESSIONS)
            {
                return Err(MergeSidecarError::Capacity("inbound session count"));
            }
            let requested_len = usize::try_from(reference.encoded_len).unwrap_or(usize::MAX);
            if self.inbound_reserved_bytes().saturating_add(requested_len)
                > self.limits.inbound_assembly_bytes
                || (priority == InboundPriority::Ordinary
                    && self
                        .ordinary_inbound_reserved_bytes()
                        .saturating_add(requested_len)
                        > self.limits.inbound_assembly_bytes - RESERVED_DECIDED_INBOUND_BYTES)
            {
                return Err(MergeSidecarError::Capacity("global inbound reservation"));
            }
            self.inbound.insert(
                key,
                InboundAssembly {
                    reference,
                    requester: requester.clone(),
                    priority,
                    holders,
                    holder_cursor: 0,
                    current: None,
                    chunks: Vec::new(),
                    received_bytes: 0,
                    attempts: 0,
                    deferred: BTreeMap::new(),
                    complete_pending_validation: false,
                },
            );
        } else if priority == InboundPriority::Decided {
            self.inbound
                .get_mut(&key)
                .expect("existing exact inbound assembly")
                .priority = InboundPriority::Decided;
        }
        self.inbound
            .get_mut(&key)
            .expect("inserted inbound assembly")
            .deferred
            .entry(block_hash)
            .or_insert(DeferredCarrier {
                hash: block_hash,
                height,
                view,
            });
        self.begin_request(key, requester, now)
    }

    fn validate_chunk_shape(
        chunk: &CertifiedMergeSidecarChunkV1,
    ) -> Result<(usize, usize), MergeSidecarError> {
        if chunk.version != CERTIFIED_MERGE_SIDECAR_VERSION_V1 {
            return Err(MergeSidecarError::UnsupportedVersion(chunk.version));
        }
        let total_len = usize::try_from(chunk.encoded_len)
            .map_err(|_| MergeSidecarError::InvalidEncodedLength(chunk.encoded_len))?;
        if total_len == 0 || total_len > MAX_MERGE_LEDGER_ENTRY_BYTES {
            return Err(MergeSidecarError::InvalidEncodedLength(chunk.encoded_len));
        }
        let expected_count = total_len.div_ceil(MAX_CERTIFIED_MERGE_CHUNK_BYTES);
        let chunk_count = usize::try_from(chunk.chunk_count)
            .map_err(|_| MergeSidecarError::InvalidChunk("chunk count exceeds usize"))?;
        if chunk_count == 0
            || chunk_count > MAX_CERTIFIED_MERGE_CHUNKS
            || chunk_count != expected_count
        {
            return Err(MergeSidecarError::InvalidChunk(
                "chunk count does not match exact encoded length",
            ));
        }
        let chunk_index = usize::try_from(chunk.chunk_index)
            .map_err(|_| MergeSidecarError::InvalidChunk("chunk index exceeds usize"))?;
        if chunk_index >= chunk_count {
            return Err(MergeSidecarError::InvalidChunk("chunk index out of bounds"));
        }
        let expected_chunk_len = if chunk_index + 1 == chunk_count {
            total_len - MAX_CERTIFIED_MERGE_CHUNK_BYTES * (chunk_count - 1)
        } else {
            MAX_CERTIFIED_MERGE_CHUNK_BYTES
        };
        if chunk.bytes.len() != expected_chunk_len {
            return Err(MergeSidecarError::InvalidChunk(
                "chunk payload does not match its fixed boundary",
            ));
        }
        Ok((chunk_count, chunk_index))
    }

    /// Accept a response only from the exact currently selected QC signer.
    pub(crate) fn ingest_chunk(
        &mut self,
        sender: &PeerId,
        chunk: CertifiedMergeSidecarChunkV1,
        now: Instant,
    ) -> Result<ChunkIngestOutcome, MergeSidecarError> {
        let (chunk_count, chunk_index) = Self::validate_chunk_shape(&chunk)?;
        if &chunk.responder != sender {
            return Err(MergeSidecarError::PeerIdentityMismatch);
        }
        let key = (chunk.entry_hash, chunk.reference_digest);
        let Some(snapshot) = self.inbound.get(&key) else {
            return Err(MergeSidecarError::UnsolicitedResponse);
        };
        let Some(attempt) = snapshot.current.as_ref() else {
            return Err(MergeSidecarError::UnsolicitedResponse);
        };
        if &attempt.holder != sender {
            return Err(MergeSidecarError::UnexpectedResponder);
        }
        if attempt.id != chunk.request_id {
            return Err(MergeSidecarError::RequestIdMismatch);
        }
        if attempt.service_generation != chunk.service_generation
            || attempt.stream_epoch != chunk.stream_epoch
            || attempt.semantic_sequence != chunk.semantic_sequence
        {
            return Err(MergeSidecarError::MetadataMismatch);
        }
        let reference = &snapshot.reference;
        if chunk.encoded_len != reference.encoded_len
            || chunk.epoch_id != reference.epoch_id
            || chunk.requester != snapshot.requester
        {
            return Err(MergeSidecarError::MetadataMismatch);
        }
        if snapshot.complete_pending_validation {
            return Err(MergeSidecarError::UnsolicitedResponse);
        }
        if !snapshot.chunks.is_empty() && snapshot.chunks.len() != chunk_count {
            return Err(MergeSidecarError::MetadataMismatch);
        }
        let new_global_bytes = self
            .inbound_received_bytes()
            .checked_add(chunk.bytes.len())
            .ok_or(MergeSidecarError::Capacity("inbound byte counter overflow"))?;
        if new_global_bytes > self.limits.inbound_assembly_bytes {
            return Err(MergeSidecarError::Capacity("global inbound bytes"));
        }
        let new_peer_bytes = self
            .inbound_peer_received_bytes(sender)
            .checked_add(chunk.bytes.len())
            .ok_or(MergeSidecarError::Capacity(
                "per-peer byte counter overflow",
            ))?;
        if new_peer_bytes > self.limits.inbound_assembly_bytes_per_peer {
            return Err(MergeSidecarError::Capacity("per-peer inbound bytes"));
        }
        let assembly = self
            .inbound
            .get_mut(&key)
            .expect("assembly was checked above");
        if assembly.chunks.is_empty() {
            assembly.chunks.resize_with(chunk_count, || None);
        }
        if assembly.chunks[chunk_index].is_some() {
            return Err(MergeSidecarError::DuplicateChunk(chunk.chunk_index));
        }
        assembly.received_bytes = assembly
            .received_bytes
            .checked_add(chunk.bytes.len())
            .ok_or(MergeSidecarError::Capacity("session byte counter overflow"))?;
        if assembly.received_bytes
            > usize::try_from(assembly.reference.encoded_len).unwrap_or(usize::MAX)
        {
            return Err(MergeSidecarError::Capacity("session inbound bytes"));
        }
        assembly.chunks[chunk_index] = Some(chunk.bytes);
        if let Some(attempt) = &mut assembly.current {
            attempt.last_progress_at = now;
        }
        if assembly.chunks.iter().any(Option::is_none) {
            return Ok(ChunkIngestOutcome::Accepted);
        }
        let expected_len = usize::try_from(assembly.reference.encoded_len)
            .map_err(|_| MergeSidecarError::InvalidEncodedLength(assembly.reference.encoded_len))?;
        let mut bytes = Vec::with_capacity(expected_len);
        for part in &assembly.chunks {
            bytes.extend_from_slice(part.as_deref().expect("all chunks checked present"));
        }
        if bytes.len() != expected_len {
            return Err(MergeSidecarError::LengthMismatch {
                expected: expected_len,
                actual: bytes.len(),
            });
        }
        assembly.complete_pending_validation = true;
        Ok(ChunkIngestOutcome::Complete(CompletedMergeSidecar {
            reference: assembly.reference.clone(),
            bytes,
        }))
    }

    /// Finish validation of a completed response. Success releases the exact
    /// deferred blocks; failure discards all partial bytes and rotates holders.
    pub(crate) fn finish_completed(
        &mut self,
        entry_hash: HashOf<MergeLedgerEntry>,
        reference_digest: Hash,
        success: bool,
        requester: &PeerId,
        now: Instant,
    ) -> Result<
        (
            Vec<(HashOf<BlockHeader>, u64, u64)>,
            Option<MergeSidecarPost>,
        ),
        MergeSidecarError,
    > {
        let key = (entry_hash, reference_digest);
        if success {
            if self
                .inbound
                .get(&key)
                .is_some_and(|assembly| assembly.current.is_some())
            {
                self.preflight_lifecycle_mutation()?;
            }
            let deferred = self.inbound.remove(&key).map_or_else(Vec::new, |assembly| {
                if let Some(attempt) = &assembly.current {
                    self.close_request_sequence(
                        &attempt.holder,
                        attempt.stream_epoch,
                        attempt.semantic_sequence,
                    );
                }
                assembly
                    .deferred
                    .into_values()
                    .map(|carrier| (carrier.hash, carrier.height, carrier.view))
                    .collect()
            });
            self.persist_lifecycle_state()?;
            return Ok((deferred, None));
        }
        if self
            .inbound
            .get(&key)
            .is_some_and(|assembly| assembly.current.is_some())
        {
            self.preflight_lifecycle_mutation()?;
        }
        let closed = self.inbound.get_mut(&key).and_then(|assembly| {
            let closed = assembly.current.take().map(|attempt| {
                (
                    attempt.holder,
                    attempt.stream_epoch,
                    attempt.semantic_sequence,
                )
            });
            assembly.chunks.clear();
            assembly.received_bytes = 0;
            assembly.complete_pending_validation = false;
            closed
        });
        let closed_any = closed.is_some();
        if let Some((holder, stream_epoch, semantic_sequence)) = closed {
            self.close_request_sequence(&holder, stream_epoch, semantic_sequence);
            // Publish release of the failed occurrence before allocating a
            // replacement. Sequence/epoch exhaustion or holder-capacity
            // rejection must leave a restartable idle assembly, not an
            // unjournaled in-memory close.
            self.persist_lifecycle_state()?;
        }
        let request = self.begin_request(key, requester, now)?;
        if request.is_none() && !closed_any {
            self.persist_lifecycle_state()?;
        }
        Ok((Vec::new(), request))
    }

    /// Drop an invalid exact reference and return all affected carrier blocks.
    pub(crate) fn discard_invalid(
        &mut self,
        entry_hash: HashOf<MergeLedgerEntry>,
    ) -> Result<Vec<(HashOf<BlockHeader>, u64, u64)>, MergeSidecarError> {
        let keys = self
            .inbound
            .keys()
            .filter(|key| key.0 == entry_hash)
            .copied()
            .collect::<Vec<_>>();
        if keys.iter().any(|key| {
            self.inbound
                .get(key)
                .is_some_and(|assembly| assembly.current.is_some())
        }) {
            self.preflight_lifecycle_mutation()?;
        }
        let mut affected = Vec::new();
        for key in keys {
            let Some(assembly) = self.inbound.remove(&key) else {
                continue;
            };
            if let Some(attempt) = &assembly.current {
                self.close_request_sequence(
                    &attempt.holder,
                    attempt.stream_epoch,
                    attempt.semantic_sequence,
                );
            }
            affected.extend(
                assembly
                    .deferred
                    .into_values()
                    .map(|carrier| (carrier.hash, carrier.height, carrier.view)),
            );
        }
        self.persist_lifecycle_state()?;
        Ok(affected)
    }

    fn outbound_attempt_has_writable_route(
        source: &ServerRequestSource,
        attempt: &OutboundAttempt,
    ) -> bool {
        match (source, attempt.reply_route.as_ref()) {
            (ServerRequestSource::Synthetic(_), None) => true,
            (ServerRequestSource::Authenticated(_), Some(route)) => route.is_reply_writable(),
            (
                ServerRequestSource::Synthetic(_) | ServerRequestSource::RecoveredAuthenticated(_),
                Some(_),
            )
            | (
                ServerRequestSource::Authenticated(_)
                | ServerRequestSource::RecoveredAuthenticated(_),
                None,
            ) => false,
        }
    }

    /// Release every inactive or reply-unwritable writer reservation without
    /// discarding its durable source cursor or current-chunk identity.
    ///
    /// The projected cursor state is persisted before ephemeral attempts and
    /// shared bytes are removed. A genuine late flush receipt may therefore
    /// still advance exactly once, while a later writable route can
    /// rematerialize the same pending chunk without regressing the cursor.
    ///
    /// `NetworkReplyRoute::is_active` deliberately remains true while inbound
    /// delivery guards drain after a writer timeout. Outbound ownership follows
    /// `is_reply_writable` instead, so unrelated inbound receivers cannot pin
    /// response bytes or a responder-generation transition.
    pub(crate) fn reclaim_inactive_outbound_attempts(
        &mut self,
        now: Instant,
    ) -> Result<usize, MergeSidecarError> {
        let unwritable = self
            .outbound
            .iter()
            .flat_map(|(key, transfer)| {
                transfer.attempts.iter().filter_map(|(source, attempt)| {
                    (!Self::outbound_attempt_has_writable_route(source, attempt)).then(|| {
                        (
                            key.clone(),
                            source.clone(),
                            attempt.in_flight_chunk.unwrap_or(attempt.next_chunk),
                        )
                    })
                })
            })
            .collect::<Vec<_>>();
        if unwritable.is_empty() {
            return Ok(0);
        }

        let mut projected = self.lifecycle_snapshot()?;
        for (key, source, resume_chunk) in &unwritable {
            let durable_gate = projected
                .payload
                .server_request_gates
                .iter_mut()
                .find(|gate| gate.requester == key.0 && gate.request_id == key.1)
                .ok_or_else(|| {
                    MergeSidecarError::LifecycleJournal(
                        "unwritable outbound attempt lost its durable gate".to_owned(),
                    )
                })?;
            let durable_attempt = durable_gate
                .attempts
                .iter_mut()
                .find(|attempt| match (&attempt.source, source) {
                    (
                        DurableServerRequestSourceV3::Synthetic(durable),
                        ServerRequestSource::Synthetic(live),
                    ) => durable == live,
                    (
                        DurableServerRequestSourceV3::Authenticated(durable),
                        ServerRequestSource::Authenticated(live),
                    ) => durable == live.authenticated_source_peer(),
                    (
                        DurableServerRequestSourceV3::Authenticated(durable),
                        ServerRequestSource::RecoveredAuthenticated(live),
                    ) => durable == live,
                    (
                        DurableServerRequestSourceV3::Synthetic(_),
                        ServerRequestSource::Authenticated(_)
                        | ServerRequestSource::RecoveredAuthenticated(_),
                    )
                    | (
                        DurableServerRequestSourceV3::Authenticated(_),
                        ServerRequestSource::Synthetic(_),
                    ) => false,
                })
                .ok_or_else(|| {
                    MergeSidecarError::LifecycleJournal(
                        "unwritable outbound attempt lost its durable source".to_owned(),
                    )
                })?;
            durable_attempt.cursor = DurableServerResponseCursorV3::Pending(
                u64::try_from(*resume_chunk).map_err(|_| {
                    MergeSidecarError::LifecycleJournal(
                        "unwritable outbound cursor is not representable".to_owned(),
                    )
                })?,
            );
        }
        projected.payload_hash = HashOf::new(&projected.payload);
        self.persist_lifecycle_projection(projected)?;

        let reclaimed = unwritable.len();
        let unwritable_keys = unwritable
            .iter()
            .map(|(key, source, _)| (key.clone(), source.clone()))
            .collect::<BTreeSet<_>>();
        for (key, source, resume_chunk) in unwritable {
            if let Some(gate_attempt) = self
                .server_request_gates
                .get_mut(&key)
                .and_then(|gate| gate.attempts.get_mut(&source))
            {
                gate_attempt.cursor = ServerResponseCursor::Pending(resume_chunk);
                gate_attempt.materialization_authorized = false;
                gate_attempt.authorized_materialization_route = None;
                gate_attempt.materialization_retryable = true;
                gate_attempt.inserted = now;
            }
            if let Some(transfer) = self.outbound.get_mut(&key) {
                transfer.attempts.remove(&source);
            }
        }
        self.outbound
            .retain(|_, transfer| !transfer.attempts.is_empty());
        self.outbound_order
            .retain(|attempt| !unwritable_keys.contains(attempt));
        Ok(reclaimed)
    }

    fn prune_server_gates(&mut self, now: Instant) -> Result<usize, MergeSidecarError> {
        let reclaimed = self.reclaim_inactive_outbound_attempts(now)?;
        for gate in self.server_request_gates.values_mut() {
            for attempt in gate.attempts.values_mut().filter(|attempt| {
                attempt.materialization_authorized
                    && attempt
                        .authorized_materialization_route
                        .as_ref()
                        .is_some_and(|route| !route.is_reply_writable())
            }) {
                attempt.materialization_authorized = false;
                attempt.authorized_materialization_route = None;
                attempt.materialization_retryable =
                    matches!(attempt.cursor, ServerResponseCursor::Pending(_));
                attempt.inserted = now;
            }
        }
        // Semantic ownership has no wall-clock expiry. A completed source
        // remains terminal until the authenticated requester advances its
        // cumulative close floor; elapsed time must never reset its cursor.
        Ok(reclaimed)
    }

    fn generation_hint_post(
        &self,
        requester: &PeerId,
        responder: &PeerId,
        reply_route: &NetworkReplyRoute,
        observed_generation: CertifiedMergeSidecarServiceGenerationV1,
        observed_message_hash: Hash,
    ) -> MergeSidecarPost {
        let mut hint = CertifiedMergeSidecarGenerationHintV1 {
            version: CERTIFIED_MERGE_SIDECAR_VERSION_V1,
            observed_generation,
            current_generation: self.server_service_generation,
            observed_message_hash,
            hint_id: Hash::prehashed([0; Hash::LENGTH]),
            requester: requester.clone(),
            responder: responder.clone(),
        };
        hint.bind_canonical_hint_id();
        MergeSidecarPost {
            peer: requester.clone(),
            reply_route: Some(reply_route.clone()),
            message: Arc::new(CertifiedMergeSidecarMessage::GenerationHint(hint)),
        }
    }

    fn preflight_server_request_stream(
        &self,
        sender: &PeerId,
        request: &CertifiedMergeSidecarRequestV1,
    ) -> Result<(), MergeSidecarError> {
        if request.closed_through >= request.semantic_sequence.get()
            || request.request_id != request.canonical_request_id()
        {
            return Err(MergeSidecarError::RequestIdMismatch);
        }
        if let Some(stream) = self.server_streams.get(sender) {
            if request.stream_epoch < stream.stream_epoch
                || (request.stream_epoch == stream.stream_epoch
                    && request.closed_through < stream.closed_through)
            {
                return Err(MergeSidecarError::UnsolicitedResponse);
            }
        }
        let forward_window = u64::try_from(self.limits.inbound_sessions_per_peer)
            .map_err(|_| MergeSidecarError::Capacity("semantic request forward window"))?;
        let window_end = request.closed_through.checked_add(forward_window).ok_or(
            MergeSidecarError::Capacity("semantic request forward window"),
        )?;
        if request.semantic_sequence.get() > window_end {
            return Err(MergeSidecarError::Capacity(
                "semantic request forward window",
            ));
        }
        if self.server_request_gates.iter().any(|(key, gate)| {
            &key.0 == sender
                && gate.service_generation == request.service_generation
                && gate.stream_epoch == request.stream_epoch
                && gate.semantic_sequence == request.semantic_sequence
                && (key.1 != request.request_id
                    || !gate.request.same_occurrence_except_close_floor(request)
                    || request.closed_through < gate.request.closed_through)
        }) {
            return Err(MergeSidecarError::UnsolicitedResponse);
        }
        Ok(())
    }

    fn record_server_closure(
        &mut self,
        requester: &PeerId,
        service_generation: CertifiedMergeSidecarServiceGenerationV1,
        stream_epoch: CertifiedMergeSidecarStreamEpochV1,
        closed_through: u64,
    ) {
        if closed_through == 0 {
            return;
        }
        let candidate = CertifiedMergeSidecarClosedPrefix {
            requester: requester.clone(),
            service_generation,
            stream_epoch,
            closed_through,
        };
        match self.pending_server_closures.get_mut(requester) {
            Some(retained) if candidate.covers(retained) => *retained = candidate,
            Some(retained) if retained.covers(&candidate) => {}
            Some(retained) => {
                debug_assert_eq!(
                    retained.service_generation, candidate.service_generation,
                    "service generations are totally ordered"
                );
                debug_assert_eq!(
                    retained.stream_epoch, candidate.stream_epoch,
                    "stream epochs are totally ordered"
                );
                retained.closed_through = retained.closed_through.max(candidate.closed_through);
            }
            None => {
                self.pending_server_closures
                    .insert(requester.clone(), candidate);
            }
        }
    }

    fn server_generation_is_terminal(&self) -> bool {
        self.server_streams
            .values()
            .all(|stream| stream.closed_through == stream.highest_sequence)
            && self.server_request_gates.is_empty()
            && self.outbound.is_empty()
            && self.outbound_order.is_empty()
            && self.pending_server_closures.is_empty()
            && !self.server_closure_handoff_pending
    }

    fn transition_server_service_generation(
        &mut self,
        server_stream_capacity: usize,
        server_roster_digest: MergeSidecarRosterDigest,
    ) -> Result<(), MergeSidecarError> {
        let plan = self.prepare_server_service_generation_transition(
            server_stream_capacity,
            server_roster_digest,
        )?;
        if !self.server_generation_is_terminal() {
            return Err(MergeSidecarError::Capacity(
                "server semantic requester geometry",
            ));
        }
        self.commit_server_service_generation_transition(
            plan,
            ServerServiceGenerationRetirement::AuthenticatedTerminal,
        )
    }

    fn transition_server_service_generation_after_durable_handoff(
        &mut self,
        server_stream_capacity: usize,
        server_roster_digest: MergeSidecarRosterDigest,
        authority: DurableMergeSidecarRolloverAuthority,
    ) -> Result<(), MergeSidecarError> {
        drop(authority);
        self.transition_server_service_generation_after_exact_output_fence(
            server_stream_capacity,
            server_roster_digest,
        )
    }

    fn transition_server_service_generation_after_exact_output_fence(
        &mut self,
        server_stream_capacity: usize,
        server_roster_digest: MergeSidecarRosterDigest,
    ) -> Result<(), MergeSidecarError> {
        if self.lifecycle_journal.is_none() {
            return Err(MergeSidecarError::LifecycleJournal(
                "authority-gated responder rollover requires a durable lifecycle journal"
                    .to_owned(),
            ));
        }
        let plan = self.prepare_server_service_generation_transition(
            server_stream_capacity,
            server_roster_digest,
        )?;
        self.commit_server_service_generation_transition(
            plan,
            ServerServiceGenerationRetirement::ExactOutputSuperseded,
        )
    }

    fn prepare_server_service_generation_transition(
        &self,
        server_stream_capacity: usize,
        server_roster_digest: MergeSidecarRosterDigest,
    ) -> Result<ServerServiceGenerationTransitionPlan, MergeSidecarError> {
        if server_roster_digest == self.server_roster_digest {
            return Err(MergeSidecarError::Capacity(
                "server service generation requires a changed roster identity",
            ));
        }
        let (server_request_gate_capacity, server_request_attempt_capacity) =
            Self::derive_server_request_capacities(
                self.reply_source_capacity,
                self.limits,
                server_stream_capacity,
            )?;
        let next_geometry = self.lifecycle_geometry_for_server_roster(
            server_stream_capacity,
            server_roster_digest.clone(),
        )?;
        let next = self
            .server_service_generation
            .get()
            .checked_add(1)
            .and_then(NonZeroU64::new)
            .map(CertifiedMergeSidecarServiceGenerationV1)
            .ok_or(MergeSidecarError::Capacity(
                "server service generation exhausted",
            ))?;
        Ok(ServerServiceGenerationTransitionPlan {
            server_stream_capacity,
            server_roster_digest,
            server_request_gate_capacity,
            server_request_attempt_capacity,
            next_geometry,
            next_generation: next,
        })
    }

    fn commit_server_service_generation_transition(
        &mut self,
        plan: ServerServiceGenerationTransitionPlan,
        retirement: ServerServiceGenerationRetirement,
    ) -> Result<(), MergeSidecarError> {
        // Publish the successor generation, geometry, and empty responder
        // tables in the root-anchored V3 snapshot before changing memory or emitting a
        // generation hint. A crash observes either the complete predecessor or
        // the complete successor state.
        if self.lifecycle_journal.is_some() {
            let mut snapshot = self.lifecycle_snapshot()?;
            snapshot.payload.geometry = plan.next_geometry.clone();
            snapshot.payload.server_service_generation = plan.next_generation;
            snapshot.payload.materialization_requester_cursor = None;
            snapshot.payload.server_streams.clear();
            snapshot.payload.server_request_gates.clear();
            snapshot.payload_hash = HashOf::new(&snapshot.payload);
            self.persist_lifecycle_projection(snapshot)?;
        }

        match retirement {
            ServerServiceGenerationRetirement::AuthenticatedTerminal => {
                let retired = self
                    .server_streams
                    .iter()
                    .map(|(requester, stream)| (requester.clone(), *stream))
                    .collect::<Vec<_>>();
                for (requester, stream) in retired {
                    debug_assert_eq!(
                        stream.closed_through, stream.highest_sequence,
                        "ordinary responder rollover requires authenticated terminality"
                    );
                    self.record_server_closure(
                        &requester,
                        self.server_service_generation,
                        stream.stream_epoch,
                        stream.closed_through,
                    );
                }
            }
            ServerServiceGenerationRetirement::ExactOutputSuperseded => {
                // The generation fence invalidates active predecessor requests;
                // it must not manufacture requester-authenticated close
                // prefixes for semantic sequences that were never closed.
                self.pending_server_closures.clear();
                self.server_closure_handoff_pending = false;
            }
        }
        self.server_service_generation = plan.next_generation;
        self.server_roster_digest = plan.server_roster_digest;
        self.server_stream_capacity = plan.server_stream_capacity;
        self.server_request_gate_capacity = plan.server_request_gate_capacity;
        self.server_request_attempt_capacity = plan.server_request_attempt_capacity;
        self.server_streams.clear();
        self.materialization_requester_cursor = None;
        self.server_request_gates.clear();
        self.outbound.clear();
        self.outbound_order.clear();
        Ok(())
    }

    /// Ensure that requester admission stays inside the immutable roster bound.
    ///
    /// Exhaustion rejects locally even when every retained stream is terminal.
    /// Only a certified changed-roster geometry replacement may advance the
    /// responder generation and clear the prior table.
    fn ensure_server_stream_slot(&self, sender: &PeerId) -> Result<(), MergeSidecarError> {
        if self.server_streams.contains_key(sender) {
            return Ok(());
        }
        if self.server_streams.len() < self.server_stream_capacity {
            return Ok(());
        }
        Err(MergeSidecarError::Capacity(
            "server semantic requester geometry",
        ))
    }

    fn supersede_server_stream(
        &mut self,
        sender: &PeerId,
        stream_epoch: CertifiedMergeSidecarStreamEpochV1,
    ) {
        let Some(prior) = self.server_streams.get(sender).copied() else {
            self.server_streams.insert(
                sender.clone(),
                ServerStreamState {
                    stream_epoch,
                    closed_through: 0,
                    highest_sequence: 0,
                },
            );
            return;
        };
        debug_assert!(stream_epoch > prior.stream_epoch);
        let retired = self
            .server_request_gates
            .iter()
            .filter(|(key, gate)| &key.0 == sender && gate.stream_epoch == prior.stream_epoch)
            .map(|(key, _)| key.clone())
            .collect::<BTreeSet<_>>();
        for key in &retired {
            self.server_request_gates.remove(key);
            self.outbound.remove(key);
        }
        if !retired.is_empty() {
            self.outbound_order
                .retain(|(key, _)| !retired.contains(key));
        }
        if prior.highest_sequence > 0 {
            self.record_server_closure(
                sender,
                self.server_service_generation,
                prior.stream_epoch,
                prior.highest_sequence,
            );
        }
        self.server_streams.insert(
            sender.clone(),
            ServerStreamState {
                stream_epoch,
                closed_through: 0,
                highest_sequence: 0,
            },
        );
    }

    fn advance_server_close_floor(
        &mut self,
        sender: &PeerId,
        stream_epoch: CertifiedMergeSidecarStreamEpochV1,
        closed_through: u64,
    ) {
        let prior = self
            .server_streams
            .get(sender)
            .filter(|stream| stream.stream_epoch == stream_epoch)
            .map_or(0, |stream| stream.closed_through);
        if closed_through == prior {
            return;
        }
        debug_assert!(closed_through > prior);
        let retired = self
            .server_request_gates
            .iter()
            .filter(|(key, gate)| {
                &key.0 == sender
                    && gate.stream_epoch == stream_epoch
                    && gate.semantic_sequence.get() <= closed_through
            })
            .map(|(key, _)| key.clone())
            .collect::<BTreeSet<_>>();
        for key in &retired {
            self.server_request_gates.remove(key);
            self.outbound.remove(key);
        }
        if !retired.is_empty() {
            self.outbound_order
                .retain(|(key, _)| !retired.contains(key));
        }
        self.server_streams
            .get_mut(sender)
            .expect("server stream exists while advancing its close floor")
            .closed_through = closed_through;
        self.record_server_closure(
            sender,
            self.server_service_generation,
            stream_epoch,
            closed_through,
        );
    }

    fn advance_piggybacked_close_floor(
        &mut self,
        sender: &PeerId,
        request: &CertifiedMergeSidecarRequestV1,
    ) -> Result<bool, MergeSidecarError> {
        let key = (sender.clone(), request.request_id);
        let Some(retained_request) = self
            .server_request_gates
            .get(&key)
            .map(|gate| gate.request.clone())
        else {
            return Ok(false);
        };
        if !retained_request.same_occurrence_except_close_floor(request)
            || request.closed_through < retained_request.closed_through
        {
            return Err(MergeSidecarError::UnsolicitedResponse);
        }
        if request.closed_through == retained_request.closed_through {
            return Ok(false);
        }

        // Publish the advanced floor and latest whole-message hash before
        // mutating live gates, transfers, or cancellation output. Pending
        // chunk identities remain valid because the cumulative floor is the
        // sole request field deliberately excluded from occurrence identity.
        if self.lifecycle_journal.is_some() {
            let mut projected = self.lifecycle_snapshot()?;
            let stream = projected
                .payload
                .server_streams
                .iter_mut()
                .find(|stream| {
                    stream.requester == *sender
                        && stream.service_generation == request.service_generation
                        && stream.stream_epoch == request.stream_epoch
                })
                .ok_or_else(|| {
                    MergeSidecarError::LifecycleJournal(
                        "piggybacked close floor lost its durable server stream".to_owned(),
                    )
                })?;
            if request.closed_through < stream.closed_through
                || request.closed_through >= request.semantic_sequence.get()
            {
                return Err(MergeSidecarError::UnsolicitedResponse);
            }
            stream.closed_through = request.closed_through;
            projected.payload.server_request_gates.retain(|gate| {
                gate.requester != *sender
                    || gate.service_generation != request.service_generation
                    || gate.stream_epoch != request.stream_epoch
                    || gate.semantic_sequence.get() > request.closed_through
            });
            let retained = projected
                .payload
                .server_request_gates
                .iter_mut()
                .find(|gate| gate.requester == *sender && gate.request_id == request.request_id)
                .ok_or_else(|| {
                    MergeSidecarError::LifecycleJournal(
                        "piggybacked close floor lost its durable request gate".to_owned(),
                    )
                })?;
            if !retained.request.same_occurrence_except_close_floor(request) {
                return Err(MergeSidecarError::LifecycleJournal(
                    "piggybacked close floor changed its durable occurrence".to_owned(),
                ));
            }
            retained.request = request.clone();
            retained.request_hash = HashOf::new(request);
            projected.payload_hash = HashOf::new(&projected.payload);
            self.persist_lifecycle_projection(projected)?;
        }

        self.advance_server_close_floor(sender, request.stream_epoch, request.closed_through);
        let gate = self
            .server_request_gates
            .get_mut(&key)
            .expect("the current occurrence lies above its piggybacked close floor");
        gate.request = request.clone();
        gate.request_hash = HashOf::new(request);
        if let Some(transfer) = self.outbound.get_mut(&key) {
            transfer.request = request.clone();
        }
        Ok(true)
    }

    /// Apply an authenticated standalone close and return its exact-route ACK.
    ///
    /// A close for an unknown requester is acknowledged statelessly. It cannot
    /// consume a roster-bounded stream slot merely to retain a tombstone for
    /// traffic the responder never admitted.
    pub(crate) fn admit_server_close(
        &mut self,
        sender: &PeerId,
        close: &CertifiedMergeSidecarCloseV1,
        reply_route: Option<&NetworkReplyRoute>,
        local_peer: &PeerId,
    ) -> Result<MergeSidecarPost, MergeSidecarError> {
        if close.version != CERTIFIED_MERGE_SIDECAR_VERSION_V1 {
            return Err(MergeSidecarError::UnsupportedVersion(close.version));
        }
        if &close.requester != sender || &close.responder != local_peer {
            return Err(MergeSidecarError::PeerIdentityMismatch);
        }
        if reply_route.is_some_and(|route| route.semantic_target() != sender) {
            return Err(MergeSidecarError::PeerIdentityMismatch);
        }
        if reply_route.is_some_and(|route| !route.is_active()) {
            return Err(MergeSidecarError::UnsolicitedResponse);
        }
        if close.closed_through == 0 || close.close_id != close.canonical_close_id() {
            return Err(MergeSidecarError::CloseIdMismatch);
        }
        let observed_message_hash = HashOf::new(close).into();
        if close.service_generation > self.server_service_generation {
            return Err(MergeSidecarError::UnsolicitedResponse);
        }
        if close.service_generation < self.server_service_generation {
            let reply_route = reply_route.ok_or(MergeSidecarError::UnsolicitedResponse)?;
            return Ok(self.generation_hint_post(
                sender,
                local_peer,
                reply_route,
                close.service_generation,
                observed_message_hash,
            ));
        }
        let close_ack = || MergeSidecarPost {
            peer: sender.clone(),
            reply_route: reply_route.cloned(),
            message: Arc::new(CertifiedMergeSidecarMessage::CloseAck(
                CertifiedMergeSidecarCloseAckV1 {
                    version: close.version,
                    service_generation: close.service_generation,
                    stream_epoch: close.stream_epoch,
                    closed_through: close.closed_through,
                    close_id: close.close_id,
                    requester: close.requester.clone(),
                    responder: close.responder.clone(),
                },
            )),
        };
        if !self.server_streams.contains_key(sender) {
            return Ok(close_ack());
        }
        let stream = self
            .server_streams
            .get(sender)
            .copied()
            .expect("the checked server stream remains present");
        let will_change = if close.stream_epoch < stream.stream_epoch {
            return Err(MergeSidecarError::UnsolicitedResponse);
        } else if close.stream_epoch == stream.stream_epoch {
            if close.closed_through < stream.closed_through {
                return Err(MergeSidecarError::UnsolicitedResponse);
            }
            close.closed_through > stream.highest_sequence
                || close.closed_through > stream.closed_through
        } else {
            true
        };
        if !will_change {
            return Ok(close_ack());
        }
        self.preflight_lifecycle_mutation()?;
        let mut changed = false;
        match self.server_streams.get(sender).copied() {
            Some(stream) if close.stream_epoch == stream.stream_epoch => {
                if close.closed_through > stream.highest_sequence {
                    self.server_streams
                        .get_mut(sender)
                        .expect("equal-epoch server stream remains installed")
                        .highest_sequence = close.closed_through;
                    changed = true;
                }
            }
            Some(_) => {
                self.supersede_server_stream(sender, close.stream_epoch);
                self.server_streams
                    .get_mut(sender)
                    .expect("new server stream was installed")
                    .highest_sequence = close.closed_through;
                changed = true;
            }
            None => unreachable!("unknown server close returned without allocating state"),
        }
        let prior = self
            .server_streams
            .get(sender)
            .expect("validated server stream exists")
            .closed_through;
        if close.closed_through > prior {
            self.advance_server_close_floor(sender, close.stream_epoch, close.closed_through);
            changed = true;
        }
        if changed {
            self.persist_lifecycle_state()?;
        }
        debug_assert!(
            changed,
            "the immutable preflight established close progress"
        );
        Ok(close_ack())
    }

    /// Drain coalesced server prefixes so every downstream queue can cancel
    /// covered response chunks before dispatching newer work.
    ///
    /// Responder-generation rollover stays blocked until the downstream owner
    /// applies the entire drained batch and calls
    /// [`Self::confirm_closed_server_prefix_handoff`].
    pub(crate) fn drain_closed_server_prefixes(
        &mut self,
    ) -> Vec<CertifiedMergeSidecarClosedPrefix> {
        let prefixes = std::mem::take(&mut self.pending_server_closures)
            .into_iter()
            .map(|(_, prefix)| prefix)
            .collect::<Vec<_>>();
        self.server_closure_handoff_pending |= !prefixes.is_empty();
        prefixes
    }

    /// Confirm that every previously drained close prefix reached the
    /// process-local exact-output owner.
    ///
    /// A new closure recorded after the drain keeps rollover blocked until it
    /// is drained and confirmed by a later call.
    pub(crate) fn confirm_closed_server_prefix_handoff(&mut self) {
        if self.pending_server_closures.is_empty() {
            self.server_closure_handoff_pending = false;
        }
    }

    fn server_request_source(
        sender: &PeerId,
        reply_route: Option<&NetworkReplyRoute>,
    ) -> ServerRequestSource {
        reply_route.map_or_else(
            || ServerRequestSource::Synthetic(sender.clone()),
            |route| ServerRequestSource::Authenticated(route.source_key()),
        )
    }

    fn source_gate_count(&self, source: &ServerRequestSource) -> usize {
        self.server_request_gates
            .values()
            .filter(|gate| {
                gate.attempts
                    .keys()
                    .any(|retained| retained.shares_budget_with(source))
            })
            .count()
    }

    fn server_gate_attempt_count(&self) -> usize {
        self.server_request_gates
            .values()
            .map(|gate| gate.attempts.len())
            .sum()
    }

    #[cfg(test)]
    /// Return the retained responder-stream count for cross-layer tests.
    pub(crate) fn server_stream_count_for_test(&self) -> usize {
        self.server_streams.len()
    }

    #[cfg(test)]
    /// Return the retained unique logical request-gate count.
    pub(crate) fn server_request_gate_count_for_test(&self) -> usize {
        self.server_request_gates.len()
    }

    #[cfg(test)]
    /// Return the exact responder generation for cross-layer rollover tests.
    pub(crate) const fn server_service_generation_for_test(
        &self,
    ) -> CertifiedMergeSidecarServiceGenerationV1 {
        self.server_service_generation
    }

    #[cfg(test)]
    /// Borrow the exact responder-roster identity for cross-layer rollover tests.
    pub(crate) fn server_roster_digest_for_test(&self) -> &MergeSidecarRosterDigest {
        &self.server_roster_digest
    }

    #[cfg(test)]
    /// Return the retained authenticated/synthetic attempt count.
    pub(crate) fn server_request_attempt_count_for_test(&self) -> usize {
        self.server_gate_attempt_count()
    }

    #[cfg(test)]
    /// Return the retained ephemeral outbound-attempt count.
    pub(crate) fn retained_outbound_attempt_count_for_test(&self) -> usize {
        self.outbound_attempt_count()
    }

    #[cfg(test)]
    /// Return the shared immutable outbound payload bytes currently retained.
    pub(crate) fn retained_outbound_bytes_for_test(&self) -> usize {
        self.global_outbound_bytes()
    }

    fn server_gate_attempt_count_after_close(
        &self,
        sender: &PeerId,
        stream_epoch: CertifiedMergeSidecarStreamEpochV1,
        closed_through: u64,
    ) -> usize {
        self.server_request_gates
            .iter()
            .filter(|(key, gate)| {
                &key.0 != sender
                    || gate.stream_epoch > stream_epoch
                    || (gate.stream_epoch == stream_epoch
                        && gate.semantic_sequence.get() > closed_through)
            })
            .map(|(_, gate)| gate.attempts.len())
            .sum()
    }

    fn server_gate_count_after_close(
        &self,
        sender: &PeerId,
        stream_epoch: CertifiedMergeSidecarStreamEpochV1,
        closed_through: u64,
    ) -> usize {
        self.server_request_gates
            .iter()
            .filter(|(key, gate)| {
                &key.0 != sender
                    || gate.stream_epoch > stream_epoch
                    || (gate.stream_epoch == stream_epoch
                        && gate.semantic_sequence.get() > closed_through)
            })
            .count()
    }

    fn source_gate_count_after_close(
        &self,
        source: &ServerRequestSource,
        sender: &PeerId,
        stream_epoch: CertifiedMergeSidecarStreamEpochV1,
        closed_through: u64,
    ) -> usize {
        self.server_request_gates
            .iter()
            .filter(|(key, gate)| {
                (&key.0 != sender
                    || gate.stream_epoch > stream_epoch
                    || (gate.stream_epoch == stream_epoch
                        && gate.semantic_sequence.get() > closed_through))
                    && gate
                        .attempts
                        .keys()
                        .any(|retained| retained.shares_budget_with(source))
            })
            .count()
    }

    fn outbound_attempt_count(&self) -> usize {
        self.outbound
            .values()
            .map(|transfer| transfer.attempts.len())
            .sum()
    }

    fn source_outbound_count(&self, source: &ServerRequestSource) -> usize {
        self.outbound
            .values()
            .filter(|transfer| {
                transfer
                    .attempts
                    .keys()
                    .any(|retained| retained.shares_budget_with(source))
            })
            .count()
    }

    fn global_outbound_bytes(&self) -> usize {
        self.outbound
            .values()
            .map(|transfer| transfer.response_len)
            .sum()
    }

    fn source_outbound_bytes(&self, source: &ServerRequestSource) -> usize {
        self.outbound
            .values()
            .filter(|transfer| {
                transfer
                    .attempts
                    .keys()
                    .any(|retained| retained.shares_budget_with(source))
            })
            .map(|transfer| transfer.response_len)
            .sum()
    }

    fn route_update(
        candidate: Option<&NetworkReplyRoute>,
        prior: Option<&NetworkReplyRoute>,
    ) -> Result<NetworkReplyRouteSourceUpdate, MergeSidecarError> {
        match (candidate, prior) {
            (None, None) => Ok(NetworkReplyRouteSourceUpdate::Exact),
            (Some(candidate), Some(prior)) => candidate
                .source_update_from(prior)
                .map_err(|_| MergeSidecarError::UnsolicitedResponse),
            (None, Some(_)) | (Some(_), None) => Err(MergeSidecarError::UnsolicitedResponse),
        }
    }

    fn alternate_source_is_authorized(
        gate: &ServerRequestGate,
        candidate: Option<&NetworkReplyRoute>,
    ) -> bool {
        match candidate {
            Some(candidate) => gate.attempts.iter().all(|(source, attempt)| {
                attempt.reply_route.as_ref().map_or_else(
                    || matches!(source, ServerRequestSource::RecoveredAuthenticated(_)),
                    |prior| {
                        candidate.same_request_authority(prior)
                            && !candidate.equal_ordinal_different_tenure(prior)
                            && !candidate.equal_connection_ordinal_different_tenure(prior)
                    },
                )
            }),
            None => gate.attempts.iter().all(|(source, attempt)| {
                matches!(source, ServerRequestSource::Synthetic(_)) && attempt.reply_route.is_none()
            }),
        }
    }

    fn route_source_capacity(
        reply_route: Option<&NetworkReplyRoute>,
    ) -> Result<Option<usize>, MergeSidecarError> {
        reply_route
            .map(|route| {
                NetworkReplyRoutes::try_from_route(route.clone())
                    .map(|routes| routes.source_capacity())
                    .map_err(|_| MergeSidecarError::UnsolicitedResponse)
            })
            .transpose()
    }

    fn can_add_outbound_attempt(&self, source: &ServerRequestSource, bytes: usize) -> bool {
        self.outbound_attempt_count() < self.outbound_session_capacity
            && self.source_outbound_count(source) < self.limits.outbound_sessions_per_source
            && self.source_outbound_bytes(source).saturating_add(bytes)
                <= self.limits.outbound_bytes_per_source
    }

    fn attempt_has_writable_materialization_route(
        source: &ServerRequestSource,
        attempt: &ServerRequestGateAttempt,
    ) -> bool {
        match (source, attempt.reply_route.as_ref()) {
            (ServerRequestSource::Synthetic(_), None) => true,
            (ServerRequestSource::Authenticated(_), Some(route)) => route.is_reply_writable(),
            (
                ServerRequestSource::Synthetic(_) | ServerRequestSource::RecoveredAuthenticated(_),
                Some(_),
            )
            | (
                ServerRequestSource::Authenticated(_)
                | ServerRequestSource::RecoveredAuthenticated(_),
                None,
            ) => false,
        }
    }

    fn attempt_has_writable_authorized_materialization_route(
        source: &ServerRequestSource,
        attempt: &ServerRequestGateAttempt,
    ) -> bool {
        match (
            source,
            attempt.reply_route.as_ref(),
            attempt.authorized_materialization_route.as_ref(),
        ) {
            (ServerRequestSource::Synthetic(_), None, None) => true,
            (ServerRequestSource::Authenticated(_), Some(current), Some(authorized)) => {
                current.same_delivery(authorized) && authorized.is_reply_writable()
            }
            (
                ServerRequestSource::Synthetic(_) | ServerRequestSource::RecoveredAuthenticated(_),
                _,
                _,
            )
            | (ServerRequestSource::Authenticated(_), None, _)
            | (ServerRequestSource::Authenticated(_), Some(_), None) => false,
        }
    }

    fn gate_has_materialization_capacity(&self, gate: &ServerRequestGate) -> bool {
        let Ok(response_len) = usize::try_from(gate.request.encoded_len) else {
            return false;
        };
        response_len > 0
            && response_len <= MAX_MERGE_LEDGER_ENTRY_BYTES
            && self.global_outbound_bytes().saturating_add(response_len)
                <= self.outbound_byte_capacity
            && gate.attempts.iter().any(|(source, attempt)| {
                matches!(attempt.cursor, ServerResponseCursor::Pending(_))
                    && attempt.materialization_retryable
                    && Self::attempt_has_writable_materialization_route(source, attempt)
                    && self.can_add_outbound_attempt(source, response_len)
            })
    }

    fn authorized_server_request_materialization(&self) -> Option<ServerRequestMaterialization> {
        self.server_request_gates
            .iter()
            .filter_map(|((requester, _), gate)| {
                gate.attempts
                    .iter()
                    .find(|(source, attempt)| {
                        attempt.materialization_authorized
                            && Self::attempt_has_writable_authorized_materialization_route(
                                source, attempt,
                            )
                    })
                    .map(|(_, attempt)| ServerRequestMaterialization {
                        requester: requester.clone(),
                        request: gate.request.clone(),
                        reply_route: attempt.authorized_materialization_route.clone(),
                    })
            })
            .min_by(|left, right| {
                (
                    &left.requester,
                    left.request.stream_epoch,
                    left.request.semantic_sequence,
                    left.request.request_id,
                )
                    .cmp(&(
                        &right.requester,
                        right.request.stream_epoch,
                        right.request.semantic_sequence,
                        right.request.request_id,
                    ))
            })
    }

    /// Select one retryable response lookup with bounded two-level fairness.
    ///
    /// An already-authorized lookup is returned idempotently. Otherwise the
    /// first level advances strictly after the durable requester cursor and
    /// wraps; the second chooses that requester's lowest
    /// `(stream_epoch, semantic_sequence, request_id)` gate. The cursor is
    /// persisted before any attempt receives terminating lookup authority.
    pub(crate) fn next_server_request_materialization(
        &mut self,
        now: Instant,
    ) -> Result<Option<ServerRequestMaterialization>, MergeSidecarError> {
        self.prune_server_gates(now)?;
        if let Some(materialization) = self.authorized_server_request_materialization() {
            return Ok(Some(materialization));
        }

        let eligible_requesters = self
            .server_request_gates
            .iter()
            .filter(|(key, gate)| {
                !self.outbound.contains_key(*key)
                    && self.gate_has_materialization_capacity(gate)
                    && gate.attempts.iter().any(|(source, attempt)| {
                        matches!(attempt.cursor, ServerResponseCursor::Pending(_))
                            && attempt.materialization_retryable
                            && Self::attempt_has_writable_materialization_route(source, attempt)
                    })
            })
            .map(|(key, _)| key.0.clone())
            .collect::<BTreeSet<_>>();
        let Some(requester) = self
            .materialization_requester_cursor
            .as_ref()
            .and_then(|cursor| {
                eligible_requesters
                    .iter()
                    .find(|candidate| *candidate > cursor)
                    .cloned()
            })
            .or_else(|| eligible_requesters.first().cloned())
        else {
            return Ok(None);
        };

        let (key, selected_source, selected_route, request) = self
            .server_request_gates
            .iter()
            .filter(|(key, gate)| {
                key.0 == requester
                    && !self.outbound.contains_key(*key)
                    && self.gate_has_materialization_capacity(gate)
                    && gate.attempts.iter().any(|(source, attempt)| {
                        matches!(attempt.cursor, ServerResponseCursor::Pending(_))
                            && attempt.materialization_retryable
                            && Self::attempt_has_writable_materialization_route(source, attempt)
                    })
            })
            .min_by_key(|(key, gate)| (gate.stream_epoch, gate.semantic_sequence, key.1))
            .and_then(|(key, gate)| {
                gate.attempts
                    .iter()
                    .find(|(source, attempt)| {
                        matches!(attempt.cursor, ServerResponseCursor::Pending(_))
                            && attempt.materialization_retryable
                            && Self::attempt_has_writable_materialization_route(source, attempt)
                    })
                    .map(|(source, attempt)| {
                        (
                            key.clone(),
                            source.clone(),
                            attempt.reply_route.clone(),
                            gate.request.clone(),
                        )
                    })
            })
            .expect("eligible requester has a lowest eligible request attempt");

        let mut projected = self.lifecycle_snapshot()?;
        projected.payload.materialization_requester_cursor = Some(requester.clone());
        projected.payload_hash = HashOf::new(&projected.payload);
        self.persist_lifecycle_projection(projected)?;

        self.materialization_requester_cursor = Some(requester.clone());
        let gate = self
            .server_request_gates
            .get_mut(&key)
            .expect("selected materialization gate remains present");
        for (source, attempt) in &mut gate.attempts {
            if matches!(attempt.cursor, ServerResponseCursor::Pending(_))
                && attempt.materialization_retryable
                && Self::attempt_has_writable_materialization_route(source, attempt)
            {
                attempt.materialization_authorized = true;
                attempt.authorized_materialization_route = attempt.reply_route.clone();
                attempt.materialization_retryable = false;
                attempt.inserted = now;
            }
        }
        debug_assert!(
            gate.attempts
                .get(&selected_source)
                .is_some_and(|attempt| attempt.materialization_authorized)
        );
        Ok(Some(ServerRequestMaterialization {
            requester,
            request,
            reply_route: selected_route,
        }))
    }

    fn admission_after_fair_materialization_selection(
        &mut self,
        request: &CertifiedMergeSidecarRequestV1,
        reply_route: Option<&NetworkReplyRoute>,
        now: Instant,
    ) -> Result<ServerRequestAdmission, MergeSidecarError> {
        Ok(
            if self
                .next_server_request_materialization(now)?
                .is_some_and(|selected| {
                    let same_route = match (selected.reply_route.as_ref(), reply_route) {
                        (None, None) => true,
                        (Some(selected), Some(candidate)) => selected.same_delivery(candidate),
                        (None, Some(_)) | (Some(_), None) => false,
                    };
                    selected.request == *request && same_route
                })
            {
                ServerRequestAdmission::Materialize
            } else {
                ServerRequestAdmission::Existing
            },
        )
    }

    /// Rate-limit authenticated requests before any potentially expensive Kura lookup.
    ///
    /// The outcome explicitly distinguishes terminating materialization,
    /// already-owned work, and a stateless responder-generation hint.
    /// Every delivery update retains the authenticated source cursor. A
    /// reconnect has no writer-flush continuity, so it retries that source's
    /// current chunk. A newly observed alternate source starts at chunk zero.
    pub(crate) fn admit_server_request(
        &mut self,
        sender: &PeerId,
        request: &CertifiedMergeSidecarRequestV1,
        reply_route: Option<&NetworkReplyRoute>,
        local_peer: &PeerId,
        now: Instant,
    ) -> Result<ServerRequestAdmission, MergeSidecarError> {
        if request.version != CERTIFIED_MERGE_SIDECAR_VERSION_V1 {
            return Err(MergeSidecarError::UnsupportedVersion(request.version));
        }
        if &request.requester != sender || &request.responder != local_peer {
            return Err(MergeSidecarError::PeerIdentityMismatch);
        }
        if reply_route.is_some_and(|route| route.semantic_target() != sender) {
            return Err(MergeSidecarError::PeerIdentityMismatch);
        }
        if reply_route.is_some_and(|route| !route.is_active()) {
            return Err(MergeSidecarError::UnsolicitedResponse);
        }
        let len = usize::try_from(request.encoded_len)
            .map_err(|_| MergeSidecarError::InvalidEncodedLength(request.encoded_len))?;
        if len == 0 || len > MAX_MERGE_LEDGER_ENTRY_BYTES {
            return Err(MergeSidecarError::InvalidEncodedLength(request.encoded_len));
        }
        if request.closed_through >= request.semantic_sequence.get()
            || request.request_id != request.canonical_request_id()
        {
            return Err(MergeSidecarError::RequestIdMismatch);
        }
        let observed_message_hash = HashOf::new(request).into();
        if request.service_generation > self.server_service_generation {
            return Err(MergeSidecarError::UnsolicitedResponse);
        }
        if request.service_generation < self.server_service_generation {
            let reply_route = reply_route.ok_or(MergeSidecarError::UnsolicitedResponse)?;
            return Ok(ServerRequestAdmission::GenerationHint(
                self.generation_hint_post(
                    sender,
                    local_peer,
                    reply_route,
                    request.service_generation,
                    observed_message_hash,
                ),
            ));
        }
        // A full semantic table is a roster-bound capacity condition, not
        // evidence for a new service generation. Return before pruning or
        // touching any durable ownership so an unrecognised requester cannot
        // trigger same-roster state loss.
        self.ensure_server_stream_slot(sender)?;
        // Lower-generation probes returned above without touching lifecycle
        // state. Only current-generation admission may prune obsolete local
        // writer ownership or mutate a semantic gate.
        self.prune_server_gates(now)?;
        let key = (sender.clone(), request.request_id);
        let request_hash = HashOf::new(request);
        let source = Self::server_request_source(sender, reply_route);
        let source_capacity = Self::route_source_capacity(reply_route)?;
        if source_capacity.is_some_and(|capacity| capacity != self.reply_source_capacity) {
            return Err(MergeSidecarError::UnsolicitedResponse);
        }
        self.preflight_server_request_stream(sender, request)?;
        self.advance_piggybacked_close_floor(sender, request)?;
        if self.server_request_gates.get(&key).is_some_and(|existing| {
            existing.service_generation != request.service_generation
                || existing.stream_epoch != request.stream_epoch
                || existing.semantic_sequence != request.semantic_sequence
                || !existing.request.same_occurrence_except_close_floor(request)
        }) {
            return Err(MergeSidecarError::UnsolicitedResponse);
        }
        if reply_route.is_some_and(|route| !route.is_reply_writable()) {
            // The delivery remains authenticated while its inbound receiver
            // drains, but no exact reply writer can own a Kura lookup or
            // response bytes. A later writable tenure will replay and bind the
            // validated bounded semantic occurrence.
            return Ok(ServerRequestAdmission::Existing);
        }
        if let Some(route) = reply_route
            && let Some(gate) = self.server_request_gates.get_mut(&key).filter(|gate| {
                gate.service_generation == request.service_generation
                    && gate.stream_epoch == request.stream_epoch
                    && gate.semantic_sequence == request.semantic_sequence
                    && gate.request.same_occurrence_except_close_floor(request)
                    && gate.source_capacity == source_capacity
            })
        {
            let recovered_source = ServerRequestSource::RecoveredAuthenticated(
                route.authenticated_source_peer().clone(),
            );
            if !gate.attempts.contains_key(&source)
                && let Some(mut recovered) = gate.attempts.remove(&recovered_source)
            {
                recovered.reply_route = Some(route.clone());
                recovered.materialization_authorized = false;
                recovered.authorized_materialization_route = None;
                recovered.materialization_retryable =
                    matches!(recovered.cursor, ServerResponseCursor::Pending(_));
                recovered.inserted = now;
                gate.attempts.insert(source.clone(), recovered);
            }
        }
        if let Some(existing) = self
            .server_request_gates
            .get(&key)
            .filter(|existing| {
                existing.service_generation == request.service_generation
                    && existing.stream_epoch == request.stream_epoch
                    && existing.semantic_sequence == request.semantic_sequence
            })
            .cloned()
        {
            if !existing.request.same_occurrence_except_close_floor(request) {
                return Err(MergeSidecarError::UnsolicitedResponse);
            }
            if existing.semantic_sequence != request.semantic_sequence {
                return Err(MergeSidecarError::UnsolicitedResponse);
            }
            if existing.source_capacity != source_capacity {
                return Err(MergeSidecarError::UnsolicitedResponse);
            }
            if self.outbound.get(&key).is_some_and(|transfer| {
                !transfer.request.same_occurrence_except_close_floor(request)
            }) {
                return Err(MergeSidecarError::UnsolicitedResponse);
            }

            if let Some(prior) = existing.attempts.get(&source) {
                let update = Self::route_update(reply_route, prior.reply_route.as_ref())?;
                if prior.cursor == ServerResponseCursor::Complete {
                    let gate = self
                        .server_request_gates
                        .get_mut(&key)
                        .expect("existing server gate remains present");
                    let attempt = gate
                        .attempts
                        .get_mut(&source)
                        .expect("completed source gate remains present");
                    if update != NetworkReplyRouteSourceUpdate::Exact {
                        attempt.reply_route = reply_route.cloned();
                        attempt.inserted = now;
                    }
                    attempt.materialization_authorized = false;
                    attempt.authorized_materialization_route = None;
                    attempt.materialization_retryable = false;
                    return Ok(ServerRequestAdmission::Existing);
                }
                if self
                    .outbound
                    .get(&key)
                    .is_some_and(|transfer| transfer.attempts.contains_key(&source))
                {
                    let mut enqueue_attempt = false;
                    let mut reconnect_retry_chunk = None;
                    if update != NetworkReplyRouteSourceUpdate::Exact {
                        let transfer = self
                            .outbound
                            .get_mut(&key)
                            .expect("observed outbound transfer remains present");
                        let attempt = transfer
                            .attempts
                            .get_mut(&source)
                            .expect("observed source attempt remains present");
                        attempt.reply_route = reply_route.cloned();
                        if update == NetworkReplyRouteSourceUpdate::Reconnected {
                            let retry_chunk = attempt.in_flight_chunk.unwrap_or(attempt.next_chunk);
                            attempt.next_chunk = retry_chunk;
                            attempt.in_flight_chunk = None;
                            reconnect_retry_chunk = Some(retry_chunk);
                        }
                        // A later delivery on the same tenure updates only
                        // the route for this source. If its current chunk is
                        // already awaiting the exact writer-flush witness,
                        // queueing here would let the caller drain a second
                        // concurrent copy of that same chunk. The eventual
                        // acknowledgement schedules the next chunk through
                        // the current route. A reconnect has no writer-flush
                        // continuity, so it cleared `in_flight_chunk` above
                        // and must queue the retained current chunk again.
                        if attempt.in_flight_chunk.is_none() && !attempt.queued {
                            attempt.queued = true;
                            enqueue_attempt = true;
                        }
                    }
                    let gate = self
                        .server_request_gates
                        .get_mut(&key)
                        .expect("existing server gate remains present");
                    let attempt = gate
                        .attempts
                        .get_mut(&source)
                        .expect("existing source gate remains present");
                    if update != NetworkReplyRouteSourceUpdate::Exact {
                        attempt.reply_route = reply_route.cloned();
                        if let Some(retry_chunk) = reconnect_retry_chunk {
                            attempt.cursor = ServerResponseCursor::Pending(retry_chunk);
                        }
                        attempt.inserted = now;
                    }
                    attempt.materialization_authorized = false;
                    attempt.authorized_materialization_route = None;
                    attempt.materialization_retryable = false;
                    if enqueue_attempt {
                        self.outbound_order.push_back((key, source));
                    }
                    return Ok(ServerRequestAdmission::Existing);
                }

                if self.outbound.contains_key(&key) {
                    let bytes = self
                        .outbound
                        .get(&key)
                        .expect("observed outbound transfer remains present")
                        .response_len;
                    if !self.can_add_outbound_attempt(&source, bytes) {
                        return Err(MergeSidecarError::Capacity("outbound response budget"));
                    }
                    let ServerResponseCursor::Pending(resume_chunk) = prior.cursor else {
                        unreachable!("completed source returned before outbound reattachment")
                    };
                    let gate = self
                        .server_request_gates
                        .get_mut(&key)
                        .expect("existing server gate remains present");
                    let attempt = gate
                        .attempts
                        .get_mut(&source)
                        .expect("existing source gate remains present");
                    attempt.reply_route = reply_route.cloned();
                    attempt.cursor = ServerResponseCursor::Pending(resume_chunk);
                    attempt.materialization_authorized = false;
                    attempt.authorized_materialization_route = None;
                    attempt.materialization_retryable = false;
                    attempt.inserted = now;
                    self.outbound
                        .get_mut(&key)
                        .expect("observed outbound transfer remains present")
                        .attempts
                        .insert(
                            source.clone(),
                            OutboundAttempt {
                                reply_route: reply_route.cloned(),
                                next_chunk: resume_chunk,
                                in_flight_chunk: None,
                                queued: true,
                            },
                        );
                    self.outbound_order.push_back((key, source));
                    return Ok(ServerRequestAdmission::Existing);
                }

                if prior.materialization_authorized {
                    // Terminating Kura work is owned by the exact delivery
                    // retained in `authorized_materialization_route`. Keep
                    // `reply_route` pinned to that delivery until completion;
                    // rebinding only the current route would leave the gate
                    // authorized for one writer while scheduling output on
                    // another. `prune_server_gates` releases this authority
                    // first when the exact writer is no longer writable, so a
                    // replacement tenure can then acquire fresh authority.
                    debug_assert!(
                        Self::attempt_has_writable_authorized_materialization_route(
                            &source, &prior,
                        ),
                        "terminating materialization must retain its exact writable reply route"
                    );
                    return Ok(ServerRequestAdmission::Existing);
                }
                if update == NetworkReplyRouteSourceUpdate::Exact {
                    if !prior.materialization_retryable {
                        return Err(MergeSidecarError::UnsolicitedResponse);
                    }
                    let gate = self
                        .server_request_gates
                        .get_mut(&key)
                        .expect("existing server gate remains present");
                    let attempt = gate
                        .attempts
                        .get_mut(&source)
                        .expect("existing source gate remains present");
                    attempt.materialization_authorized = false;
                    attempt.authorized_materialization_route = None;
                    attempt.materialization_retryable = true;
                    attempt.inserted = now;
                    return self.admission_after_fair_materialization_selection(
                        request,
                        reply_route,
                        now,
                    );
                }
                let gate = self
                    .server_request_gates
                    .get_mut(&key)
                    .expect("existing server gate remains present");
                let attempt = gate
                    .attempts
                    .get_mut(&source)
                    .expect("existing source gate remains present");
                attempt.reply_route = reply_route.cloned();
                attempt.materialization_authorized = false;
                attempt.authorized_materialization_route = None;
                attempt.materialization_retryable = true;
                attempt.inserted = now;
                return self.admission_after_fair_materialization_selection(
                    request,
                    reply_route,
                    now,
                );
            }

            if !Self::alternate_source_is_authorized(&existing, reply_route) {
                return Err(MergeSidecarError::UnsolicitedResponse);
            }
            if source_capacity.is_some_and(|capacity| existing.attempts.len() >= capacity)
                || self.server_gate_attempt_count() >= self.server_request_attempt_capacity
                || self.source_gate_count(&source) >= self.limits.server_request_gates_per_source
            {
                return Err(MergeSidecarError::Capacity("server request rate gate"));
            }
            if let Some(bytes) = self
                .outbound
                .get(&key)
                .map(|transfer| transfer.response_len)
            {
                if !self.can_add_outbound_attempt(&source, bytes) {
                    return Err(MergeSidecarError::Capacity("outbound response budget"));
                }
                self.preflight_lifecycle_mutation()?;
                self.server_request_gates
                    .get_mut(&key)
                    .expect("existing server gate remains present")
                    .attempts
                    .insert(
                        source.clone(),
                        ServerRequestGateAttempt {
                            reply_route: reply_route.cloned(),
                            materialization_authorized: false,
                            authorized_materialization_route: None,
                            materialization_retryable: false,
                            cursor: ServerResponseCursor::Pending(0),
                            pending_flush_chunk: None,
                            inserted: now,
                        },
                    );
                self.outbound
                    .get_mut(&key)
                    .expect("observed outbound transfer remains present")
                    .attempts
                    .insert(
                        source.clone(),
                        OutboundAttempt {
                            reply_route: reply_route.cloned(),
                            next_chunk: 0,
                            in_flight_chunk: None,
                            queued: true,
                        },
                    );
                self.outbound_order.push_back((key, source));
                return Ok(ServerRequestAdmission::Existing);
            }

            let materialization_in_progress = existing
                .attempts
                .values()
                .any(|attempt| attempt.materialization_authorized);
            self.preflight_lifecycle_mutation()?;
            self.server_request_gates
                .get_mut(&key)
                .expect("existing server gate remains present")
                .attempts
                .insert(
                    source,
                    ServerRequestGateAttempt {
                        reply_route: reply_route.cloned(),
                        materialization_authorized: false,
                        authorized_materialization_route: None,
                        materialization_retryable: true,
                        cursor: ServerResponseCursor::Pending(0),
                        pending_flush_chunk: None,
                        inserted: now,
                    },
                );
            return if materialization_in_progress {
                Ok(ServerRequestAdmission::Existing)
            } else {
                self.admission_after_fair_materialization_selection(request, reply_route, now)
            };
        }
        if self.server_gate_count_after_close(sender, request.stream_epoch, request.closed_through)
            >= self.server_request_gate_capacity
        {
            return Err(MergeSidecarError::Capacity("server request gate geometry"));
        }
        if self.server_gate_attempt_count_after_close(
            sender,
            request.stream_epoch,
            request.closed_through,
        ) >= self.server_request_attempt_capacity
        {
            return Err(MergeSidecarError::Capacity(
                "server request attempt geometry",
            ));
        }
        let source_count = self.source_gate_count_after_close(
            &source,
            sender,
            request.stream_epoch,
            request.closed_through,
        );
        if source_count >= self.limits.server_request_gates_per_source {
            return Err(MergeSidecarError::Capacity("server request rate gate"));
        }
        self.ensure_server_stream_slot(sender)?;
        self.preflight_lifecycle_mutation()?;
        match self.server_streams.get(sender).copied() {
            Some(stream) if request.stream_epoch > stream.stream_epoch => {
                self.supersede_server_stream(sender, request.stream_epoch);
            }
            Some(stream) if request.stream_epoch == stream.stream_epoch => {}
            Some(_) => {
                return Err(MergeSidecarError::UnsolicitedResponse);
            }
            None => {
                self.server_streams.insert(
                    sender.clone(),
                    ServerStreamState {
                        stream_epoch: request.stream_epoch,
                        closed_through: 0,
                        highest_sequence: 0,
                    },
                );
            }
        }
        let stream = self
            .server_streams
            .get_mut(sender)
            .expect("validated server stream is installed before gate admission");
        stream.highest_sequence = stream.highest_sequence.max(request.semantic_sequence.get());
        if request.closed_through > stream.closed_through {
            self.advance_server_close_floor(sender, request.stream_epoch, request.closed_through);
        }
        debug_assert!(!self.server_request_gates.contains_key(&key));
        self.server_request_gates.insert(
            key,
            ServerRequestGate {
                request: request.clone(),
                request_hash,
                service_generation: request.service_generation,
                stream_epoch: request.stream_epoch,
                semantic_sequence: request.semantic_sequence,
                source_capacity,
                attempts: BTreeMap::from([(
                    source,
                    ServerRequestGateAttempt {
                        reply_route: reply_route.cloned(),
                        materialization_authorized: false,
                        authorized_materialization_route: None,
                        materialization_retryable: true,
                        cursor: ServerResponseCursor::Pending(0),
                        pending_flush_chunk: None,
                        inserted: now,
                    },
                )]),
            },
        );
        self.admission_after_fair_materialization_selection(request, reply_route, now)
    }

    /// Release terminating lookup authority after transient response pressure.
    ///
    /// This path is reserved for outbound-capacity rejection after Kura and
    /// metadata validation succeeded. The semantic gate remains bounded and
    /// retryable so the exact authenticated delivery can try again once an
    /// older response releases capacity.
    pub(crate) fn cancel_unmaterialized_server_request(
        &mut self,
        sender: &PeerId,
        request: &CertifiedMergeSidecarRequestV1,
    ) {
        let key = (sender.clone(), request.request_id);
        if self.outbound.contains_key(&key) {
            return;
        }
        if let Some(gate) = self.server_request_gates.get_mut(&key).filter(|gate| {
            gate.service_generation == request.service_generation
                && gate.stream_epoch == request.stream_epoch
                && gate.semantic_sequence == request.semantic_sequence
                && gate.request.same_occurrence_except_close_floor(request)
        }) {
            Self::release_authorized_server_request_attempts(gate);
        }
    }

    /// Durably retire an exact request which cannot materialize a response.
    ///
    /// Kura absence, read failure, metadata mismatch, and non-holder service
    /// decisions are terminal for this admitted occurrence. Persist the
    /// projected gate-free lifecycle before changing memory so a crash cannot
    /// resurrect the source reservations, while an exact later replay may
    /// acquire a fresh gate if the entry becomes serviceable.
    pub(crate) fn retire_unmaterialized_server_request(
        &mut self,
        sender: &PeerId,
        request: &CertifiedMergeSidecarRequestV1,
    ) -> Result<(), MergeSidecarError> {
        let key = (sender.clone(), request.request_id);
        if self.outbound.contains_key(&key)
            || self
                .outbound_order
                .iter()
                .any(|(queued_key, _)| queued_key == &key)
        {
            return Err(MergeSidecarError::LifecycleJournal(
                "terminal server request retirement observed materialized output".to_owned(),
            ));
        }
        let gate = self.server_request_gates.get(&key).ok_or_else(|| {
            MergeSidecarError::LifecycleJournal(
                "terminal server request retirement lost its exact gate".to_owned(),
            )
        })?;
        if !gate.request.same_occurrence_except_close_floor(request)
            || gate.service_generation != request.service_generation
            || gate.service_generation != self.server_service_generation
            || gate.stream_epoch != request.stream_epoch
            || gate.semantic_sequence != request.semantic_sequence
            || &request.requester != sender
        {
            return Err(MergeSidecarError::LifecycleJournal(
                "terminal server request retirement differs from its exact gate".to_owned(),
            ));
        }
        let stream = self
            .server_streams
            .get(sender)
            .filter(|stream| stream.stream_epoch == request.stream_epoch)
            .ok_or_else(|| {
                MergeSidecarError::LifecycleJournal(
                    "terminal server request retirement lost its exact stream".to_owned(),
                )
            })?;
        let retained_highest_sequence = self
            .server_request_gates
            .iter()
            .filter(|(candidate_key, candidate)| {
                &candidate_key.0 == sender
                    && candidate_key.1 != request.request_id
                    && candidate.service_generation == request.service_generation
                    && candidate.stream_epoch == request.stream_epoch
            })
            .map(|(_, candidate)| candidate.semantic_sequence.get())
            .fold(stream.closed_through, u64::max);
        if stream.highest_sequence != retained_highest_sequence.max(request.semantic_sequence.get())
        {
            return Err(MergeSidecarError::LifecycleJournal(
                "terminal server request retirement observed a divergent stream high-water"
                    .to_owned(),
            ));
        }

        let mut projected = self.lifecycle_snapshot()?;
        let gate_index = projected
            .payload
            .server_request_gates
            .iter()
            .position(|durable| {
                durable.requester == *sender && durable.request_id == request.request_id
            })
            .ok_or_else(|| {
                MergeSidecarError::LifecycleJournal(
                    "projected terminal server request retirement lost its exact gate".to_owned(),
                )
            })?;
        let durable_gate = &projected.payload.server_request_gates[gate_index];
        if !durable_gate
            .request
            .same_occurrence_except_close_floor(request)
            || durable_gate.service_generation != request.service_generation
            || durable_gate.stream_epoch != request.stream_epoch
            || durable_gate.semantic_sequence != request.semantic_sequence
        {
            return Err(MergeSidecarError::LifecycleJournal(
                "projected terminal server request retirement differs from its exact gate"
                    .to_owned(),
            ));
        }
        projected.payload.server_request_gates.remove(gate_index);
        let mut durable_streams = projected
            .payload
            .server_streams
            .iter_mut()
            .filter(|durable| {
                durable.requester == *sender
                    && durable.service_generation == request.service_generation
                    && durable.stream_epoch == request.stream_epoch
            });
        let durable_stream = durable_streams.next().ok_or_else(|| {
            MergeSidecarError::LifecycleJournal(
                "projected terminal server request retirement lost its exact stream".to_owned(),
            )
        })?;
        durable_stream.highest_sequence = retained_highest_sequence;
        if durable_streams.next().is_some() {
            return Err(MergeSidecarError::LifecycleJournal(
                "projected terminal server request retirement found duplicate streams".to_owned(),
            ));
        }
        projected.payload_hash = HashOf::new(&projected.payload);
        #[cfg(test)]
        if std::mem::take(&mut self.obstruct_next_terminal_retirement_persist) {
            self.obstruct_lifecycle_journal_temp_for_test();
        }
        self.persist_lifecycle_projection(projected)?;

        self.server_request_gates
            .remove(&key)
            .expect("preflighted terminal server request gate remains present");
        self.server_streams
            .get_mut(sender)
            .expect("preflighted terminal server request stream remains present")
            .highest_sequence = retained_highest_sequence;
        Ok(())
    }

    fn release_authorized_server_request_attempts(gate: &mut ServerRequestGate) {
        for attempt in gate
            .attempts
            .values_mut()
            .filter(|attempt| attempt.materialization_authorized)
        {
            attempt.materialization_authorized = false;
            attempt.authorized_materialization_route = None;
            attempt.materialization_retryable =
                matches!(attempt.cursor, ServerResponseCursor::Pending(_));
        }
    }

    fn park_authorized_server_request_attempts(gate: &mut ServerRequestGate, now: Instant) {
        for attempt in gate
            .attempts
            .values_mut()
            .filter(|attempt| attempt.materialization_authorized)
        {
            attempt.materialization_authorized = false;
            attempt.authorized_materialization_route = None;
            attempt.materialization_retryable = false;
            attempt.inserted = now;
        }
    }

    /// Consume one exact admitted request and queue its validated local entry.
    ///
    /// The admission gate binds the canonical request and exact authenticated
    /// delivery. Materialized bytes are shared by every admitted source, while
    /// each source receives its own source-local non-regressing chunk cursor.
    /// Completed attempts remain terminal until the authenticated requester's
    /// cumulative close floor covers their semantic sequence. No timer,
    /// reconnect, or height reconstruction may reset a source cursor.
    pub(crate) fn enqueue_response(
        &mut self,
        request: CertifiedMergeSidecarRequestV1,
        reply_route: Option<NetworkReplyRoute>,
        bytes: Vec<u8>,
        now: Instant,
    ) -> Result<(), MergeSidecarError> {
        let len = usize::try_from(request.encoded_len)
            .map_err(|_| MergeSidecarError::InvalidEncodedLength(request.encoded_len))?;
        if bytes.len() != len || len == 0 || len > MAX_MERGE_LEDGER_ENTRY_BYTES {
            return Err(MergeSidecarError::LengthMismatch {
                expected: len,
                actual: bytes.len(),
            });
        }
        let key = (request.requester.clone(), request.request_id);
        if self.outbound.contains_key(&key) {
            return Err(MergeSidecarError::Capacity("duplicate outbound session"));
        }
        let source = Self::server_request_source(&request.requester, reply_route.as_ref());
        let gate = self
            .server_request_gates
            .get(&key)
            .ok_or(MergeSidecarError::UnsolicitedResponse)?;
        let gate_attempt = gate
            .attempts
            .get(&source)
            .ok_or(MergeSidecarError::UnsolicitedResponse)?;
        let exact_attempt_completed = matches!(gate_attempt.cursor, ServerResponseCursor::Complete);
        let same_route = match (
            reply_route.as_ref(),
            gate_attempt.authorized_materialization_route.as_ref(),
        ) {
            (None, None) => true,
            (Some(candidate), Some(admitted)) => candidate.same_delivery(admitted),
            (None, Some(_)) | (Some(_), None) => false,
        };
        if gate.service_generation != request.service_generation
            || gate.stream_epoch != request.stream_epoch
            || gate.semantic_sequence != request.semantic_sequence
            || !gate.request.same_occurrence_except_close_floor(&request)
            || !gate_attempt.materialization_authorized
            || !same_route
        {
            return Err(MergeSidecarError::UnsolicitedResponse);
        }
        let request = gate.request.clone();
        let selected_route_is_draining = reply_route
            .as_ref()
            .is_some_and(|route| route.is_active() && !route.is_reply_writable());
        let response_len = bytes.len();
        let chunk_count = response_len.div_ceil(MAX_CERTIFIED_MERGE_CHUNK_BYTES);
        let chunk_count_wire = u32::try_from(chunk_count)
            .expect("bounded certified merge response chunk count fits u32");
        let chunks = bytes
            .chunks(MAX_CERTIFIED_MERGE_CHUNK_BYTES)
            .enumerate()
            .map(|(index, chunk_bytes)| {
                Arc::new(CertifiedMergeSidecarMessage::Chunk(
                    CertifiedMergeSidecarChunkV1 {
                        version: CERTIFIED_MERGE_SIDECAR_VERSION_V1,
                        service_generation: request.service_generation,
                        stream_epoch: request.stream_epoch,
                        semantic_sequence: request.semantic_sequence,
                        request_id: request.request_id,
                        entry_hash: request.entry_hash,
                        encoded_len: request.encoded_len,
                        epoch_id: request.epoch_id,
                        reference_digest: request.reference_digest,
                        requester: request.requester.clone(),
                        responder: request.responder.clone(),
                        chunk_index: u32::try_from(index)
                            .expect("bounded certified merge chunk index fits u32"),
                        chunk_count: chunk_count_wire,
                        bytes: chunk_bytes.to_vec(),
                    },
                ))
            })
            .collect::<Vec<_>>();
        debug_assert_eq!(chunks.len(), chunk_count);
        let mut capacity_rejected_attempts = Vec::new();
        let mut writer_unavailable_attempts = Vec::new();
        let mut admitted_attempts = Vec::new();
        let mut remaining_global_sessions = self
            .outbound_session_capacity
            .saturating_sub(self.outbound_attempt_count());
        for (source, attempt) in &gate.attempts {
            if let (ServerResponseCursor::Pending(resume_chunk), Some(pending)) =
                (attempt.cursor, &attempt.pending_flush_chunk)
            {
                let reproduced = chunks
                    .get(resume_chunk)
                    .and_then(ServerPendingChunkIdentity::from_message);
                if reproduced.as_ref() != Some(pending) {
                    return Err(MergeSidecarError::FlushIdentityMismatch(
                        "rematerialization changed a retained source's current chunk identity",
                    ));
                }
            }
            let ServerResponseCursor::Pending(resume_chunk) = attempt.cursor else {
                continue;
            };
            if !Self::attempt_has_writable_materialization_route(source, attempt) {
                writer_unavailable_attempts.push(source.clone());
                continue;
            }
            if remaining_global_sessions == 0
                || self.source_outbound_count(source) >= self.limits.outbound_sessions_per_source
                || self
                    .source_outbound_bytes(source)
                    .saturating_add(response_len)
                    > self.limits.outbound_bytes_per_source
            {
                capacity_rejected_attempts.push(source.clone());
                continue;
            }
            remaining_global_sessions -= 1;
            admitted_attempts.push((source.clone(), attempt.reply_route.clone(), resume_chunk));
        }
        if admitted_attempts.is_empty() && capacity_rejected_attempts.is_empty() {
            let gate = self
                .server_request_gates
                .get_mut(&key)
                .expect("validated server request gate remains present");
            // A successful old-writer receipt may have completed the source
            // represented by this exact authorization while terminating local
            // materialization was in flight. That callback is a consumed
            // no-op. A still-pending authorization with no writable route
            // releases every response reservation; an authenticated draining
            // route is retryable, while a fully inactive route fails closed.
            if exact_attempt_completed {
                Self::park_authorized_server_request_attempts(gate, now);
                return Ok(());
            }
            Self::release_authorized_server_request_attempts(gate);
            return Err(if selected_route_is_draining {
                // The exact authenticated delivery still exists, but its
                // writer timed out while Kura materialization was in flight.
                // Classify this like transient output pressure so the lane
                // parks the durable cursor instead of fail-stopping.
                MergeSidecarError::Capacity("outbound response budget")
            } else {
                MergeSidecarError::UnsolicitedResponse
            });
        }
        if admitted_attempts.is_empty()
            || self.global_outbound_bytes().saturating_add(response_len)
                > self.outbound_byte_capacity
        {
            let gate = self
                .server_request_gates
                .get_mut(&key)
                .expect("validated server request gate remains present");
            // Capacity pressure is transient. Release terminating lookup
            // authority, but retain a retryable semantic gate so the exact
            // authenticated delivery can make progress once an older response
            // relinquishes its source reservation.
            Self::release_authorized_server_request_attempts(gate);
            return Err(MergeSidecarError::Capacity("outbound response budget"));
        }
        let gate = self
            .server_request_gates
            .get_mut(&key)
            .expect("validated server request gate remains present");
        // One authorized lookup satisfies every pending, writable source already
        // admitted to this semantic gate. A partitioned source may still fail
        // to acquire an outbound session; retain its bounded route history and
        // source-local cursor so it can retry after capacity returns. A
        // completed source remains terminal across connection tenures while
        // this semantic gate exists.
        Self::park_authorized_server_request_attempts(gate, now);
        for (source, _, _) in &admitted_attempts {
            let attempt = gate
                .attempts
                .get_mut(source)
                .expect("admitted output source remains in its semantic gate");
            attempt.materialization_retryable = false;
            attempt.inserted = now;
        }
        for source in capacity_rejected_attempts {
            let attempt = gate
                .attempts
                .get_mut(&source)
                .expect("capacity-rejected source remains in its semantic gate");
            attempt.materialization_retryable =
                matches!(attempt.cursor, ServerResponseCursor::Pending(_));
        }
        for source in writer_unavailable_attempts {
            let attempt = gate
                .attempts
                .get_mut(&source)
                .expect("writer-unavailable source remains in its semantic gate");
            attempt.materialization_retryable =
                matches!(attempt.cursor, ServerResponseCursor::Pending(_));
        }
        let mut attempts = BTreeMap::new();
        for (source, reply_route, resume_chunk) in admitted_attempts {
            self.outbound_order.push_back((key.clone(), source.clone()));
            attempts.insert(
                source,
                OutboundAttempt {
                    reply_route,
                    next_chunk: resume_chunk,
                    in_flight_chunk: None,
                    queued: true,
                },
            );
        }
        let replaced = self.outbound.insert(
            key,
            OutboundTransfer {
                request,
                response_len,
                chunks,
                attempts,
            },
        );
        debug_assert!(replaced.is_none());
        Ok(())
    }

    /// Select at most `limit` response chunks in deterministic session order.
    ///
    /// The returned boolean reports whether the durable gate cursor or pending
    /// writer identity changed. Production callers must persist such a change
    /// before handing any returned post to exact output.
    fn drain_outbound_chunks_inner(
        &mut self,
        limit: usize,
        now: Instant,
    ) -> (Vec<MergeSidecarPost>, bool) {
        let mut posts = Vec::new();
        let mut lifecycle_changed = false;
        while posts.len() < limit {
            let Some((key, source)) = self.outbound_order.pop_front() else {
                break;
            };
            let mut completed = false;
            let mut unwritable = false;
            let mut identity_mismatch = false;
            let cursor;
            let mut emitted_chunk_identity = None;
            let retained_chunk_identity = self
                .server_request_gates
                .get(&key)
                .and_then(|gate| gate.attempts.get(&source))
                .and_then(|attempt| attempt.pending_flush_chunk.clone());
            if let Some(transfer) = self.outbound.get_mut(&key) {
                let request = &transfer.request;
                let Some(attempt) = transfer.attempts.get_mut(&source) else {
                    debug_assert!(false, "outbound response order lost its source attempt");
                    continue;
                };
                attempt.queued = false;
                if !Self::outbound_attempt_has_writable_route(&source, attempt) {
                    unwritable = true;
                    cursor = ServerResponseCursor::Pending(
                        attempt.in_flight_chunk.unwrap_or(attempt.next_chunk),
                    );
                } else {
                    let count = transfer.chunks.len();
                    let index = attempt.in_flight_chunk.unwrap_or(attempt.next_chunk);
                    if index >= count {
                        completed = true;
                        cursor = ServerResponseCursor::Complete;
                    } else {
                        let message = Arc::clone(
                            transfer
                                .chunks
                                .get(index)
                                .expect("bounded sidecar cursor names a cached chunk"),
                        );
                        let identity = ServerPendingChunkIdentity::from_message(&message)
                            .expect("outbound response contains only certified chunks");
                        if retained_chunk_identity
                            .as_ref()
                            .is_some_and(|pending| pending != &identity)
                        {
                            // Never replace an older writer-flush witness with
                            // divergent rematerialized bytes. Park this source
                            // and preserve the exact marker so its genuine late
                            // receipt can still advance; subsequent lookup also
                            // fails closed on the same mismatch.
                            identity_mismatch = true;
                        } else {
                            emitted_chunk_identity = Some(identity);
                            posts.push(MergeSidecarPost {
                                peer: request.requester.clone(),
                                reply_route: attempt.reply_route.clone(),
                                message,
                            });
                            attempt.in_flight_chunk = Some(index);
                        }
                        cursor = ServerResponseCursor::Pending(index);
                    }
                }
            } else {
                debug_assert!(false, "outbound response order lost its transfer");
                continue;
            }

            if let Some(gate_attempt) = self
                .server_request_gates
                .get_mut(&key)
                .and_then(|gate| gate.attempts.get_mut(&source))
            {
                let cursor_before = gate_attempt.cursor;
                let pending_flush_before = gate_attempt.pending_flush_chunk.clone();
                gate_attempt.cursor = cursor;
                if completed {
                    gate_attempt.pending_flush_chunk = None;
                } else if let Some(identity) = emitted_chunk_identity {
                    gate_attempt.pending_flush_chunk = Some(identity);
                }
                lifecycle_changed |= gate_attempt.cursor != cursor_before
                    || gate_attempt.pending_flush_chunk != pending_flush_before;
                if unwritable || identity_mismatch || completed {
                    gate_attempt.materialization_authorized = false;
                    gate_attempt.authorized_materialization_route = None;
                    gate_attempt.materialization_retryable =
                        unwritable && matches!(cursor, ServerResponseCursor::Pending(_));
                    gate_attempt.inserted = now;
                }
            }
            if unwritable || identity_mismatch || completed {
                let transfer = self
                    .outbound
                    .get_mut(&key)
                    .expect("serviced outbound transfer remains present");
                transfer.attempts.remove(&source);
                if transfer.attempts.is_empty() {
                    self.outbound.remove(&key);
                }
            }
        }
        (posts, lifecycle_changed)
    }

    fn outbound_drain_requires_lifecycle_commit(&self, limit: usize) -> bool {
        let mut emitted = 0;
        for (key, source) in &self.outbound_order {
            if emitted >= limit {
                break;
            }
            let Some(transfer) = self.outbound.get(key) else {
                continue;
            };
            let Some(outbound_attempt) = transfer.attempts.get(source) else {
                continue;
            };
            let Some(gate_attempt) = self
                .server_request_gates
                .get(key)
                .and_then(|gate| gate.attempts.get(source))
            else {
                continue;
            };
            let retained = gate_attempt.pending_flush_chunk.clone();
            let index = outbound_attempt
                .in_flight_chunk
                .unwrap_or(outbound_attempt.next_chunk);
            let (cursor, pending, emitted_post) =
                if !Self::outbound_attempt_has_writable_route(source, outbound_attempt) {
                    (ServerResponseCursor::Pending(index), retained, false)
                } else if index >= transfer.chunks.len() {
                    (ServerResponseCursor::Complete, None, false)
                } else {
                    let identity = ServerPendingChunkIdentity::from_message(
                        transfer
                            .chunks
                            .get(index)
                            .expect("bounded sidecar cursor names a cached chunk"),
                    )
                    .expect("outbound response contains only certified chunks");
                    if retained
                        .as_ref()
                        .is_some_and(|pending| pending != &identity)
                    {
                        (ServerResponseCursor::Pending(index), retained, false)
                    } else {
                        (ServerResponseCursor::Pending(index), Some(identity), true)
                    }
                };
            if gate_attempt.cursor != cursor || gate_attempt.pending_flush_chunk != pending {
                return true;
            }
            if emitted_post {
                emitted += 1;
            }
        }
        false
    }

    /// Emit at most `limit` response chunks after durably publishing their
    /// pending writer identities and non-regressing source cursors.
    pub(crate) fn drain_outbound_chunks_durable(
        &mut self,
        limit: usize,
        now: Instant,
    ) -> Result<Vec<MergeSidecarPost>, MergeSidecarError> {
        self.reclaim_inactive_outbound_attempts(now)?;
        if self.outbound_drain_requires_lifecycle_commit(limit) {
            self.preflight_lifecycle_mutation()?;
        }
        let (posts, lifecycle_changed) = self.drain_outbound_chunks_inner(limit, now);
        if lifecycle_changed {
            self.persist_lifecycle_state()?;
        }
        Ok(posts)
    }

    #[cfg(test)]
    fn drain_outbound_chunks(&mut self, limit: usize, now: Instant) -> Vec<MergeSidecarPost> {
        self.drain_outbound_chunks_inner(limit, now).0
    }

    /// Advance one source cursor after its exact peer writer flushes the current chunk.
    ///
    /// Actor admission alone is insufficient. Duplicate or late flush receipts
    /// after conservative teardown are harmless. A receipt which still names
    /// retained state must match the immutable transfer, source, chunk index,
    /// and fixed chunk count exactly.
    pub(crate) fn acknowledge_outbound_chunk(
        &mut self,
        admission: &CertifiedMergeSidecarChunkAdmission,
        now: Instant,
    ) -> Result<bool, MergeSidecarError> {
        if !admission.projection_matches_identity(&admission.flush_identity) {
            return Err(MergeSidecarError::FlushIdentityMismatch(
                "retained actor identity differs from its immutable projection",
            ));
        }
        let occurrence = reliable_flush_application_occurrence_projection(admission)?;
        let worker_trace =
            admission
                .confirmed_worker_trace
                .ok_or(MergeSidecarError::FlushIdentityMismatch(
                    "writer flush admission has no accepted worker transition",
                ))?;
        let checked_worker = check_production_reliable_flush_worker_transition(worker_trace)
            .ok_or(MergeSidecarError::FlushIdentityMismatch(
                "accepted worker transition differs from the lane occurrence",
            ))?;
        let checked_link =
            check_production_reliable_flush_link_transition(worker_trace, occurrence).ok_or(
                MergeSidecarError::FlushIdentityMismatch(
                    "accepted worker transition differs from the lane occurrence",
                ),
            )?;
        let worker_trace = checked_worker.into_projection();
        let (linked_worker, linked_occurrence) = checked_link.into_projection();
        if linked_worker != worker_trace || linked_occurrence != occurrence {
            return Err(MergeSidecarError::FlushIdentityMismatch(
                "checked worker flush token changed its exact occurrence",
            ));
        }
        let projection = admission.projection();
        let chunk_index = usize::try_from(projection.chunk_index).map_err(|_| {
            MergeSidecarError::FlushIdentityMismatch("chunk index is not representable")
        })?;
        let expected_chunk_cursor_after =
            chunk_index
                .checked_add(1)
                .ok_or(MergeSidecarError::FlushIdentityMismatch(
                    "chunk cursor overflowed",
                ))?;
        let count = usize::try_from(projection.chunk_count).map_err(|_| {
            MergeSidecarError::FlushIdentityMismatch("chunk count is not representable")
        })?;
        if count == 0
            || projection.message_cursor_before != 0
            || projection.message_cursor_after != 1
            || projection.chunk_cursor_before != chunk_index
            || projection.chunk_cursor_after != expected_chunk_cursor_after
            || expected_chunk_cursor_after > count
        {
            return Err(MergeSidecarError::FlushIdentityMismatch(
                "response or per-source cursor changed before acknowledgement",
            ));
        }

        let gate = match preflight_reliable_flush_gate(self, admission, chunk_index)? {
            ReliableFlushGatePreflight::ConsumeWithoutMutation => {
                let _ = admission.flush_identity.claim_writer_flush_once();
                return Ok(false);
            }
            ReliableFlushGatePreflight::Ready(gate) => gate,
        };
        let outbound =
            match preflight_reliable_flush_outbound(self, admission, &gate, chunk_index, count)? {
                ReliableFlushOutboundPreflight::RejectWithoutClaim => return Ok(false),
                ReliableFlushOutboundPreflight::Ready(outbound) => outbound,
            };
        let plan = finish_reliable_flush_application_plan(
            self,
            gate,
            outbound,
            occurrence,
            expected_chunk_cursor_after,
            count,
        )?;
        let prospective_observation = predict_reliable_flush_application(&plan, now);
        let prospective_application =
            reliable_flush_application_projection(&plan, &prospective_observation, now);
        let Some(checked_application) =
            check_production_reliable_flush_application_transition(prospective_application)
        else {
            return Err(MergeSidecarError::FlushIdentityMismatch(
                "prospective writer flush application failed its source-lane gate",
            ));
        };
        let Some(checked_link) =
            check_production_reliable_flush_link_transition(worker_trace, prospective_application)
        else {
            return Err(MergeSidecarError::FlushIdentityMismatch(
                "prospective writer flush application disconnected from its worker transition",
            ));
        };
        let prospective_application = checked_application.into_projection();
        let (linked_worker, linked_application) = checked_link.into_projection();
        if linked_worker != worker_trace || linked_application != prospective_application {
            return Err(MergeSidecarError::FlushIdentityMismatch(
                "checked writer flush token changed its exact occurrence",
            ));
        }
        self.preflight_lifecycle_mutation()?;

        // This is the only linearization point. Every fallible identity,
        // cursor, route, shared-state, scalar, and durable-generation check
        // completed above.
        if !admission.flush_identity.claim_writer_flush_once() {
            return Ok(false);
        }
        apply_reliable_flush_application(self, &plan, now);
        let observation = observe_reliable_flush_application(self, &plan);
        let application = reliable_flush_application_projection(&plan, &observation, now);
        if application != prospective_application {
            // The production caller holds `ConsensusFailStopOperation`; this
            // internal post-CAS invariant error drops that incomplete guard,
            // permanently closes exact output, and requires process restart.
            return Err(MergeSidecarError::FlushIdentityMismatch(
                "writer flush application diverged from its checked prospective transition",
            ));
        }
        self.persist_lifecycle_state()?;
        Ok(true)
    }

    /// Remove deferred carriers that the actor no longer retains as pending.
    ///
    /// Active fetch state has no wall-clock lifetime: a valid pending carrier
    /// must remain recoverable across an arbitrarily long holder outage.  The
    /// actor supplies the authoritative pending set so superseded and committed
    /// carriers still release their bounded reservations deterministically.
    pub(crate) fn retain_pending_blocks(
        &mut self,
        pending_blocks: &BTreeSet<HashOf<BlockHeader>>,
        committed_height: u64,
    ) -> Result<(), MergeSidecarError> {
        let closes_request_stream = self.inbound.values().any(|assembly| {
            assembly.current.is_some()
                && assembly.deferred.values().all(|carrier| {
                    carrier.height <= committed_height || !pending_blocks.contains(&carrier.hash)
                })
        });
        if closes_request_stream {
            self.preflight_lifecycle_mutation()?;
        }
        for assembly in self.inbound.values_mut() {
            assembly.deferred.retain(|hash, carrier| {
                carrier.height > committed_height && pending_blocks.contains(hash)
            });
        }
        let retired = self
            .inbound
            .iter()
            .filter(|(_, assembly)| assembly.deferred.is_empty())
            .filter_map(|(_, assembly)| {
                assembly.current.as_ref().map(|attempt| {
                    (
                        attempt.holder.clone(),
                        attempt.stream_epoch,
                        attempt.semantic_sequence,
                    )
                })
            })
            .collect::<Vec<_>>();
        self.inbound
            .retain(|_, assembly| !assembly.deferred.is_empty());
        for (holder, stream_epoch, semantic_sequence) in retired {
            self.close_request_sequence(&holder, stream_epoch, semantic_sequence);
        }
        self.persist_lifecycle_state()
    }

    /// Rotate stalled holders and emit bounded, indefinitely retried requests.
    pub(crate) fn tick_bounded(
        &mut self,
        requester: &PeerId,
        now: Instant,
        limit: usize,
    ) -> Result<Vec<MergeSidecarPost>, MergeSidecarError> {
        self.prune_server_gates(now)?;
        let timed_out: Vec<_> = self
            .inbound
            .iter()
            .filter(|(_, assembly)| {
                assembly.current.as_ref().is_some_and(|attempt| {
                    now.saturating_duration_since(attempt.last_progress_at)
                        >= retry_timeout(self.limits.request_timeout, assembly.attempts)
                })
            })
            .map(|(hash, _)| *hash)
            .collect();
        if !timed_out.is_empty() {
            self.preflight_lifecycle_mutation()?;
        }
        let mut closed = Vec::new();
        for hash in &timed_out {
            if let Some(assembly) = self.inbound.get_mut(hash) {
                if let Some(attempt) = assembly.current.take() {
                    closed.push((
                        attempt.holder,
                        attempt.stream_epoch,
                        attempt.semantic_sequence,
                    ));
                }
                assembly.chunks.clear();
                assembly.received_bytes = 0;
                assembly.complete_pending_validation = false;
            }
        }
        let closed_any = !closed.is_empty();
        for (holder, stream_epoch, semantic_sequence) in closed {
            self.close_request_sequence(&holder, stream_epoch, semantic_sequence);
        }
        if closed_any {
            // A newly timed-out fetch has exhausted its current holder and
            // must rotate without spending the caller's sole bounded slot on
            // administrative stream closure. At most one such retry may
            // preempt a due Close: if another retry times out before the Close
            // runs, the retained debt forces Close service first.
            if self.timeout_retry_close_deferred {
                self.tick_close_next = true;
            } else {
                self.tick_close_next = false;
                self.timeout_retry_close_deferred = true;
            }
            self.persist_lifecycle_state()?;
        }
        let idle_keys = self
            .inbound
            .iter()
            .filter(|(_, assembly)| {
                assembly.current.is_none() && !assembly.complete_pending_validation
            })
            .map(|(hash, _)| *hash)
            .collect::<Vec<_>>();
        let start = self.inbound_cursor.map_or(0, |cursor| {
            idle_keys.partition_point(|candidate| *candidate <= cursor)
        });
        let mut idle = idle_keys[start..]
            .iter()
            .chain(&idle_keys[..start])
            .copied()
            .collect::<VecDeque<_>>();
        let mut close_responders = self.due_close_responders(now);
        let mut posts = Vec::new();
        let mut lifecycle_changed = false;
        while posts.len() < limit {
            let request_ready = !idle.is_empty() || !close_responders.is_empty();
            let response_ready = !self.outbound_order.is_empty();
            if !request_ready && !response_ready {
                break;
            }
            let contended = request_ready && response_ready;
            let response_first = response_ready && (!request_ready || self.tick_response_next);
            let mut emitted = false;

            if response_first {
                if self.outbound_drain_requires_lifecycle_commit(1) {
                    self.preflight_lifecycle_mutation()?;
                }
                let (mut drained, changed) = self.drain_outbound_chunks_inner(1, now);
                lifecycle_changed |= changed;
                if let Some(post) = drained.pop() {
                    posts.push(post);
                    emitted = true;
                    if contended {
                        self.tick_response_next = false;
                    }
                }
            } else if let Some(post) =
                self.begin_request_or_close(requester, &mut idle, &mut close_responders, now)?
            {
                posts.push(post);
                emitted = true;
                if contended {
                    self.tick_response_next = true;
                }
            }

            // A nominally ready class can become ineligible while bounded
            // per-peer reservations are inspected. Preserve useful capacity
            // by trying the other class without advancing its fairness turn.
            if !emitted && response_first {
                if let Some(post) =
                    self.begin_request_or_close(requester, &mut idle, &mut close_responders, now)?
                {
                    posts.push(post);
                    emitted = true;
                }
            } else if !emitted {
                if response_ready && self.outbound_drain_requires_lifecycle_commit(1) {
                    self.preflight_lifecycle_mutation()?;
                }
                let (mut drained, changed) = self.drain_outbound_chunks_inner(1, now);
                lifecycle_changed |= changed;
                if let Some(post) = drained.pop() {
                    posts.push(post);
                    emitted = true;
                }
            }

            if !emitted {
                break;
            }
        }
        if lifecycle_changed {
            self.persist_lifecycle_state()?;
        }
        Ok(posts)
    }

    #[cfg(test)]
    fn inbound_len(&self) -> usize {
        self.inbound.len()
    }
}

/// Exact context in which a local merge signature is permitted.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Encode, Decode)]
pub(crate) struct MergeSigningContextV1 {
    /// Merge epoch being signed.
    pub(crate) epoch_id: u64,
    /// Merge view being signed.
    pub(crate) view: u64,
    /// Exact global carrier height for this signing decision.
    pub(crate) carrier_height: u64,
    /// Exact canonical parent of the intended global carrier.
    pub(crate) parent_hash: HashOf<BlockHeader>,
    /// Exact ordered merge-committee roster hash.
    pub(crate) validator_set_hash: HashOf<Vec<PeerId>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
#[norito(deny_unknown_fields)]
struct MergeSigningGuardRecordV2 {
    version: u8,
    context: MergeSigningContextV1,
    message_digest: Hash,
    candidate_hash: Hash,
    candidate_encoded_len: u64,
    candidate_bytes: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
#[norito(deny_unknown_fields)]
struct MergeSigningHighWaterV2 {
    version: u8,
    committed_epoch: u64,
    committed_carrier_height: u64,
}

/// Crash-safe local merge-signature anti-equivocation journal.
///
/// The record is atomically published and fsynced before signature generation.
/// A crash can therefore leave a harmless recorded-but-not-emitted decision,
/// never an emitted signature without its durable guard.
#[derive(Debug)]
pub(crate) struct MergeSigningGuard {
    directory: PathBuf,
    committed_epoch: u64,
    committed_carrier_height: u64,
    limits: MergeSigningGuardLimits,
}

impl MergeSigningGuard {
    /// Open the guard under the Kura root and fail closed on malformed records.
    #[cfg(test)]
    pub(crate) fn open(store_root: &Path) -> Result<Self, MergeSidecarError> {
        Self::open_with_committed_frontier(store_root, 0, 0, MergeSigningGuardLimits::defaults())
    }

    /// Open and reconcile the guard against the exact latest globally ordered
    /// merge epoch recovered from canonical Kura/state.
    #[cfg(test)]
    pub(crate) fn open_with_committed_epoch(
        store_root: &Path,
        committed_epoch: u64,
    ) -> Result<Self, MergeSidecarError> {
        Self::open_with_committed_frontier(
            store_root,
            committed_epoch,
            0,
            MergeSigningGuardLimits::defaults(),
        )
    }

    /// Open against the exact globally finalized merge epoch and carrier height.
    pub(crate) fn open_with_committed_frontier(
        store_root: &Path,
        committed_epoch: u64,
        committed_carrier_height: u64,
        limits: MergeSigningGuardLimits,
    ) -> Result<Self, MergeSidecarError> {
        Self::reject_legacy_journals(store_root)?;
        let directory = store_root.join(SIGNING_GUARD_DIR);
        ensure_regular_directory(&directory)?;
        // The first record is not crash-safe unless the directory entry itself
        // is durable in the Kura root before any signature can be emitted.
        sync_directory(store_root)?;
        Self::guard_directory_bytes(&directory, limits.max_total_bytes)?;
        Self::reconcile_temps(&directory, limits)?;
        let durable_high_water = Self::read_high_water(&directory, limits.max_record_bytes)?
            .unwrap_or(MergeSigningHighWaterV2 {
                version: SIGNING_GUARD_VERSION,
                committed_epoch: 0,
                committed_carrier_height: 0,
            });
        if committed_epoch < durable_high_water.committed_epoch
            || committed_carrier_height < durable_high_water.committed_carrier_height
        {
            return Err(MergeSidecarError::SigningGuard(format!(
                "canonical committed frontier epoch={committed_epoch} height={committed_carrier_height} regressed below durable signing high-water epoch={} height={}",
                durable_high_water.committed_epoch, durable_high_water.committed_carrier_height,
            )));
        }
        let mut guard = Self {
            directory,
            committed_epoch: durable_high_water.committed_epoch,
            committed_carrier_height: durable_high_water.committed_carrier_height,
            limits,
        };
        guard.validate_all()?;
        guard.advance_committed_frontier(committed_epoch, committed_carrier_height)?;
        Ok(guard)
    }

    fn reject_legacy_journals(store_root: &Path) -> Result<(), MergeSidecarError> {
        for legacy in LEGACY_SIGNING_GUARD_DIRS {
            let path = store_root.join(legacy);
            match fs::symlink_metadata(&path) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(MergeSidecarError::SigningGuard(error.to_string()));
                }
                Ok(metadata) if metadata.file_type().is_symlink() => {
                    return Err(MergeSidecarError::SigningGuard(format!(
                        "unsafe legacy merge-signing journal {}",
                        path.display()
                    )));
                }
                Ok(_) => {
                    return Err(MergeSidecarError::SigningGuard(format!(
                        "legacy merge-signing journal {} requires authenticated candidate-body recovery",
                        path.display()
                    )));
                }
            }
        }
        Ok(())
    }

    fn high_water_path(directory: &Path) -> PathBuf {
        directory.join(SIGNING_GUARD_HIGH_WATER_FILE)
    }

    fn high_water_temp_path(directory: &Path) -> PathBuf {
        directory.join(SIGNING_GUARD_HIGH_WATER_TEMP)
    }

    fn remove_regular_temp_if_present(
        path: &Path,
        artifact: &str,
        max_record_bytes: usize,
    ) -> Result<(), MergeSidecarError> {
        let metadata = match fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(MergeSidecarError::SigningGuard(error.to_string())),
        };
        if metadata.file_type().is_symlink()
            || !metadata.file_type().is_file()
            || metadata.len() > max_record_bytes as u64
        {
            return Err(MergeSidecarError::SigningGuard(format!(
                "unsafe {artifact} signing-guard temp {}",
                path.display()
            )));
        }
        fs::remove_file(path).map_err(|error| MergeSidecarError::SigningGuard(error.to_string()))
    }

    fn guard_directory_bytes(
        directory: &Path,
        max_total_bytes: usize,
    ) -> Result<usize, MergeSidecarError> {
        let mut total = 0_usize;
        for item in fs::read_dir(directory)
            .map_err(|error| MergeSidecarError::SigningGuard(error.to_string()))?
        {
            let item = item.map_err(|error| MergeSidecarError::SigningGuard(error.to_string()))?;
            let metadata = fs::symlink_metadata(item.path())
                .map_err(|error| MergeSidecarError::SigningGuard(error.to_string()))?;
            let bytes = usize::try_from(metadata.len()).map_err(|_| {
                MergeSidecarError::SigningGuard(
                    "signing-guard artifact length is not representable".to_owned(),
                )
            })?;
            total = total.checked_add(bytes).ok_or_else(|| {
                MergeSidecarError::SigningGuard(
                    "signing-guard aggregate byte count overflowed".to_owned(),
                )
            })?;
            if total > max_total_bytes {
                return Err(MergeSidecarError::SigningGuard(
                    "signing-guard aggregate bytes exceed hard limit".to_owned(),
                ));
            }
        }
        Ok(total)
    }

    fn decode_high_water(
        path: &Path,
        max_record_bytes: usize,
    ) -> Result<MergeSigningHighWaterV2, MergeSidecarError> {
        let metadata = fs::symlink_metadata(path)
            .map_err(|error| MergeSidecarError::SigningGuard(error.to_string()))?;
        if metadata.file_type().is_symlink()
            || !metadata.file_type().is_file()
            || metadata.len() > max_record_bytes as u64
        {
            return Err(MergeSidecarError::SigningGuard(format!(
                "unsafe signing-guard high-water file {}",
                path.display()
            )));
        }
        let bytes =
            fs::read(path).map_err(|error| MergeSidecarError::SigningGuard(error.to_string()))?;
        let high_water = norito::decode_from_bytes::<MergeSigningHighWaterV2>(&bytes)
            .map_err(|error| MergeSidecarError::SigningGuard(error.to_string()))?;
        let canonical = norito::to_bytes(&high_water)
            .map_err(|error| MergeSidecarError::SigningGuard(error.to_string()))?;
        if canonical != bytes || high_water.version != SIGNING_GUARD_VERSION {
            return Err(MergeSidecarError::SigningGuard(
                "non-canonical or unsupported signing-guard high-water".to_owned(),
            ));
        }
        Ok(high_water)
    }

    fn read_high_water(
        directory: &Path,
        max_record_bytes: usize,
    ) -> Result<Option<MergeSigningHighWaterV2>, MergeSidecarError> {
        let path = Self::high_water_path(directory);
        if !path.exists() {
            return Ok(None);
        }
        Self::decode_high_water(&path, max_record_bytes).map(Some)
    }

    fn reconcile_temps(
        directory: &Path,
        limits: MergeSigningGuardLimits,
    ) -> Result<(), MergeSidecarError> {
        Self::guard_directory_bytes(directory, limits.max_total_bytes)?;
        let high_water_temp = Self::high_water_temp_path(directory);
        // The canonical committed epoch supplied by Kura/state is the
        // authority on restart. A bounded regular temp may be partial at any
        // pre-rename crash boundary, so it is safe to discard before
        // re-publishing the canonical high-water. Symlinks and other artifact
        // types remain fail-closed.
        Self::remove_regular_temp_if_present(
            &high_water_temp,
            "high-water",
            limits.max_record_bytes,
        )?;

        for item in fs::read_dir(directory)
            .map_err(|error| MergeSidecarError::SigningGuard(error.to_string()))?
        {
            let item = item.map_err(|error| MergeSidecarError::SigningGuard(error.to_string()))?;
            let path = item.path();
            let name = item.file_name();
            let name = name.to_string_lossy();
            if name == SIGNING_GUARD_HIGH_WATER_FILE
                || name == SIGNING_GUARD_HIGH_WATER_TEMP
                || name.ends_with(&format!(".{SIGNING_GUARD_RECORD_EXT}"))
            {
                continue;
            }
            if !name.ends_with(&format!(".{SIGNING_GUARD_TEMP_EXT}")) {
                return Err(MergeSidecarError::SigningGuard(format!(
                    "unknown file in signing-guard directory: {}",
                    path.display()
                )));
            }
            let metadata = fs::symlink_metadata(&path)
                .map_err(|error| MergeSidecarError::SigningGuard(error.to_string()))?;
            if metadata.file_type().is_symlink()
                || !metadata.file_type().is_file()
                || metadata.len() > limits.max_record_bytes as u64
            {
                return Err(MergeSidecarError::SigningGuard(
                    "unsafe signing-guard record temp".to_owned(),
                ));
            }
            let suffix = format!(".{SIGNING_GUARD_TEMP_EXT}");
            let stem = name.strip_suffix(&suffix).unwrap_or_default();
            if stem.len() != Hash::LENGTH * 2 || !stem.bytes().all(|byte| byte.is_ascii_hexdigit())
            {
                return Err(MergeSidecarError::SigningGuard(
                    "unknown signing-guard temp filename".to_owned(),
                ));
            }
            // A record temp is written before publication and signature
            // generation. It is therefore safe to remove whether or not the
            // identical final file exists.
            fs::remove_file(&path)
                .map_err(|error| MergeSidecarError::SigningGuard(error.to_string()))?;
        }
        sync_directory(directory)?;
        Ok(())
    }

    fn context_hash(context: &MergeSigningContextV1) -> Hash {
        let bytes = norito::to_bytes(context)
            .expect("merge signing context must have a canonical Norito encoding");
        Hash::new_from_chunks(&[SIGNING_CONTEXT_DOMAIN, bytes.as_slice()])
    }

    fn record_path(&self, context: &MergeSigningContextV1) -> PathBuf {
        self.directory.join(format!(
            "{}.{}",
            Self::context_hash(context),
            SIGNING_GUARD_RECORD_EXT
        ))
    }

    fn decode_record_candidate(
        record: &MergeSigningGuardRecordV2,
    ) -> Result<MergeLedgerCandidate, MergeSidecarError> {
        let encoded_len = usize::try_from(record.candidate_encoded_len).map_err(|_| {
            MergeSidecarError::SigningGuard(
                "merge-signing candidate length is not representable".to_owned(),
            )
        })?;
        if encoded_len == 0
            || encoded_len > MAX_MERGE_LEDGER_ENTRY_BYTES
            || record.candidate_bytes.len() != encoded_len
        {
            return Err(MergeSidecarError::SigningGuard(
                "merge-signing candidate exceeds or differs from its exact byte bound".to_owned(),
            ));
        }
        let candidate = norito::decode_from_bytes::<MergeLedgerCandidate>(&record.candidate_bytes)
            .map_err(|error| MergeSidecarError::SigningGuard(error.to_string()))?;
        let canonical = candidate.canonical_bytes();
        if !candidate.has_current_version()
            || canonical != record.candidate_bytes
            || candidate.canonical_hash() != record.candidate_hash
            || candidate.epoch_id != record.context.epoch_id
            || candidate.view != record.context.view
            || candidate.carrier_height != record.context.carrier_height
            || candidate.carrier_parent_hash != record.context.parent_hash
        {
            return Err(MergeSidecarError::SigningGuard(
                "merge-signing candidate is non-canonical or differs from its durable context"
                    .to_owned(),
            ));
        }
        Ok(candidate)
    }

    fn read_record(
        path: &Path,
        max_record_bytes: usize,
    ) -> Result<MergeSigningGuardRecordV2, MergeSidecarError> {
        let metadata = fs::symlink_metadata(path)
            .map_err(|error| MergeSidecarError::SigningGuard(error.to_string()))?;
        if metadata.file_type().is_symlink()
            || !metadata.file_type().is_file()
            || metadata.len() > max_record_bytes as u64
        {
            return Err(MergeSidecarError::SigningGuard(format!(
                "unsafe signing-guard record {}",
                path.display()
            )));
        }
        let mut file = OpenOptions::new()
            .read(true)
            .open(path)
            .map_err(|error| MergeSidecarError::SigningGuard(error.to_string()))?;
        let mut bytes = Vec::with_capacity(metadata.len() as usize);
        file.read_to_end(&mut bytes)
            .map_err(|error| MergeSidecarError::SigningGuard(error.to_string()))?;
        let record = norito::decode_from_bytes::<MergeSigningGuardRecordV2>(&bytes)
            .map_err(|error| MergeSidecarError::SigningGuard(error.to_string()))?;
        let canonical = norito::to_bytes(&record)
            .map_err(|error| MergeSidecarError::SigningGuard(error.to_string()))?;
        if canonical != bytes || record.version != SIGNING_GUARD_VERSION {
            return Err(MergeSidecarError::SigningGuard(
                "non-canonical or unsupported signing-guard record".to_owned(),
            ));
        }
        Self::decode_record_candidate(&record)?;
        Ok(record)
    }

    fn validate_all(&self) -> Result<(), MergeSidecarError> {
        let mut count = 0_usize;
        let mut total_bytes = 0_usize;
        for item in fs::read_dir(&self.directory)
            .map_err(|error| MergeSidecarError::SigningGuard(error.to_string()))?
        {
            let item = item.map_err(|error| MergeSidecarError::SigningGuard(error.to_string()))?;
            let path = item.path();
            let name = item.file_name();
            let name = name.to_string_lossy();
            if name == SIGNING_GUARD_HIGH_WATER_FILE {
                let high_water = Self::decode_high_water(&path, self.limits.max_record_bytes)?;
                if high_water.committed_epoch != self.committed_epoch {
                    return Err(MergeSidecarError::SigningGuard(
                        "signing-guard high-water changed during validation".to_owned(),
                    ));
                }
                if high_water.committed_carrier_height != self.committed_carrier_height {
                    return Err(MergeSidecarError::SigningGuard(
                        "signing-guard carrier high-water changed during validation".to_owned(),
                    ));
                }
                continue;
            }
            if !name.ends_with(&format!(".{SIGNING_GUARD_RECORD_EXT}")) {
                return Err(MergeSidecarError::SigningGuard(format!(
                    "unknown file in signing-guard directory: {}",
                    path.display()
                )));
            }
            let metadata = fs::symlink_metadata(&path)
                .map_err(|error| MergeSidecarError::SigningGuard(error.to_string()))?;
            let record_bytes = usize::try_from(metadata.len()).map_err(|_| {
                MergeSidecarError::SigningGuard(
                    "signing-guard record length is not representable".to_owned(),
                )
            })?;
            total_bytes = total_bytes.checked_add(record_bytes).ok_or_else(|| {
                MergeSidecarError::SigningGuard(
                    "signing-guard aggregate byte count overflowed".to_owned(),
                )
            })?;
            if total_bytes > self.limits.max_total_bytes {
                return Err(MergeSidecarError::SigningGuard(
                    "signing-guard aggregate bytes exceed hard limit".to_owned(),
                ));
            }
            count = count.saturating_add(1);
            if count > self.limits.max_records {
                return Err(MergeSidecarError::SigningGuard(
                    "signing-guard record count exceeds hard limit".to_owned(),
                ));
            }
            let record = Self::read_record(&path, self.limits.max_record_bytes)?;
            if self.record_path(&record.context) != path {
                return Err(MergeSidecarError::SigningGuard(
                    "signing-guard record path/context mismatch".to_owned(),
                ));
            }
            // A crash after the high-water rename/fsync but before record GC
            // can leave an otherwise valid stale decision. Startup completes
            // that monotonic GC in `advance_committed_frontier`; the durable
            // high-water already makes the context permanently unsignable.
        }
        Ok(())
    }

    /// Advance the durable globally committed merge-epoch high-water and only
    /// then garbage-collect signing decisions that can no longer be requested.
    #[cfg(test)]
    pub(crate) fn advance_committed_epoch(
        &mut self,
        committed_epoch: u64,
    ) -> Result<(), MergeSidecarError> {
        self.advance_committed_frontier(committed_epoch, self.committed_carrier_height)
    }

    /// Advance both irrevocable merge epoch and global carrier-height frontiers.
    pub(crate) fn advance_committed_frontier(
        &mut self,
        committed_epoch: u64,
        committed_carrier_height: u64,
    ) -> Result<(), MergeSidecarError> {
        if committed_epoch < self.committed_epoch
            || committed_carrier_height < self.committed_carrier_height
        {
            return Err(MergeSidecarError::SigningGuard(
                "attempted to regress merge signing high-water".to_owned(),
            ));
        }
        if committed_epoch > self.committed_epoch
            || committed_carrier_height > self.committed_carrier_height
        {
            let record = MergeSigningHighWaterV2 {
                version: SIGNING_GUARD_VERSION,
                committed_epoch,
                committed_carrier_height,
            };
            let bytes = norito::to_bytes(&record)
                .map_err(|error| MergeSidecarError::SigningGuard(error.to_string()))?;
            let temp = Self::high_water_temp_path(&self.directory);
            Self::remove_regular_temp_if_present(
                &temp,
                "high-water",
                self.limits.max_record_bytes,
            )?;
            {
                let total_bytes =
                    Self::guard_directory_bytes(&self.directory, self.limits.max_total_bytes)?;
                if total_bytes
                    .checked_add(bytes.len())
                    .is_none_or(|total| total > self.limits.max_total_bytes)
                {
                    return Err(MergeSidecarError::SigningGuard(
                        "signing-guard aggregate bytes reached hard limit".to_owned(),
                    ));
                }
                let mut file = OpenOptions::new()
                    .create_new(true)
                    .write(true)
                    .open(&temp)
                    .map_err(|error| MergeSidecarError::SigningGuard(error.to_string()))?;
                file.write_all(&bytes)
                    .map_err(|error| MergeSidecarError::SigningGuard(error.to_string()))?;
                file.sync_all()
                    .map_err(|error| MergeSidecarError::SigningGuard(error.to_string()))?;
            }
            fs::rename(&temp, Self::high_water_path(&self.directory))
                .map_err(|error| MergeSidecarError::SigningGuard(error.to_string()))?;
            sync_directory(&self.directory)?;
            self.committed_epoch = committed_epoch;
            self.committed_carrier_height = committed_carrier_height;
        }

        let mut removed = false;
        for item in fs::read_dir(&self.directory)
            .map_err(|error| MergeSidecarError::SigningGuard(error.to_string()))?
        {
            let item = item.map_err(|error| MergeSidecarError::SigningGuard(error.to_string()))?;
            let path = item.path();
            let name = item.file_name();
            let name = name.to_string_lossy();
            if name == SIGNING_GUARD_HIGH_WATER_FILE {
                continue;
            }
            if !name.ends_with(&format!(".{SIGNING_GUARD_RECORD_EXT}")) {
                return Err(MergeSidecarError::SigningGuard(format!(
                    "unexpected file during signing-guard GC: {}",
                    path.display()
                )));
            }
            let record = Self::read_record(&path, self.limits.max_record_bytes)?;
            if record.context.epoch_id <= self.committed_epoch
                || record.context.carrier_height <= self.committed_carrier_height
            {
                fs::remove_file(&path)
                    .map_err(|error| MergeSidecarError::SigningGuard(error.to_string()))?;
                removed = true;
            }
        }
        if removed {
            sync_directory(&self.directory)?;
        }
        Ok(())
    }

    /// Durably authorize one digest, returning an error for a conflicting digest.
    pub(crate) fn authorized_digest(
        &self,
        context: &MergeSigningContextV1,
    ) -> Result<Option<Hash>, MergeSidecarError> {
        if context.epoch_id <= self.committed_epoch
            || context.carrier_height <= self.committed_carrier_height
        {
            return Ok(None);
        }
        let path = self.record_path(context);
        if !path.exists() {
            return Ok(None);
        }
        let record = Self::read_record(&path, self.limits.max_record_bytes)?;
        if &record.context != context {
            return Err(MergeSidecarError::SigningGuard(
                "signing-guard record context/path mismatch".to_owned(),
            ));
        }
        Ok(Some(record.message_digest))
    }

    /// Recover the exact candidate bytes and decoded body durably paired with a digest.
    pub(crate) fn authorized_candidate(
        &self,
        context: &MergeSigningContextV1,
    ) -> Result<Option<(Hash, MergeLedgerCandidate, Vec<u8>)>, MergeSidecarError> {
        if context.epoch_id <= self.committed_epoch
            || context.carrier_height <= self.committed_carrier_height
        {
            return Ok(None);
        }
        let path = self.record_path(context);
        if !path.exists() {
            return Ok(None);
        }
        let record = Self::read_record(&path, self.limits.max_record_bytes)?;
        if &record.context != context {
            return Err(MergeSidecarError::SigningGuard(
                "signing-guard record context/path mismatch".to_owned(),
            ));
        }
        let candidate = Self::decode_record_candidate(&record)?;
        Ok(Some((
            record.message_digest,
            candidate,
            record.candidate_bytes,
        )))
    }

    /// Durably authorize one exact candidate and digest, returning an error for
    /// any conflicting body, digest, or context.
    pub(crate) fn authorize(
        &self,
        context: MergeSigningContextV1,
        message_digest: Hash,
        candidate: &MergeLedgerCandidate,
    ) -> Result<(), MergeSidecarError> {
        if context.epoch_id <= self.committed_epoch
            || context.carrier_height <= self.committed_carrier_height
        {
            return Err(MergeSidecarError::LocalSigningEquivocation);
        }
        if !candidate.has_current_version()
            || candidate.epoch_id != context.epoch_id
            || candidate.view != context.view
            || candidate.carrier_height != context.carrier_height
            || candidate.carrier_parent_hash != context.parent_hash
        {
            return Err(MergeSidecarError::LocalSigningEquivocation);
        }
        let candidate_bytes = candidate.canonical_bytes();
        if candidate_bytes.is_empty() || candidate_bytes.len() > MAX_MERGE_LEDGER_ENTRY_BYTES {
            return Err(MergeSidecarError::SigningGuard(
                "merge-signing candidate exceeds the shared full-entry byte limit".to_owned(),
            ));
        }
        let candidate_encoded_len = u64::try_from(candidate_bytes.len()).map_err(|_| {
            MergeSidecarError::SigningGuard(
                "merge-signing candidate length is not representable".to_owned(),
            )
        })?;
        let candidate_hash = candidate.canonical_hash();
        let record = MergeSigningGuardRecordV2 {
            version: SIGNING_GUARD_VERSION,
            context,
            message_digest,
            candidate_hash,
            candidate_encoded_len,
            candidate_bytes,
        };
        // Re-run the same canonical decoder used during startup before any
        // bytes become eligible for publication.
        Self::decode_record_candidate(&record)?;
        let bytes = norito::to_bytes(&record)
            .map_err(|error| MergeSidecarError::SigningGuard(error.to_string()))?;
        if bytes.len() > self.limits.max_record_bytes {
            return Err(MergeSidecarError::SigningGuard(
                "signing-guard record exceeds hard byte limit".to_owned(),
            ));
        }
        let path = self.record_path(&record.context);
        if path.exists() {
            let existing = Self::read_record(&path, self.limits.max_record_bytes)?;
            return if existing == record {
                Ok(())
            } else {
                Err(MergeSidecarError::LocalSigningEquivocation)
            };
        }
        let mut count = 0_usize;
        let total_bytes =
            Self::guard_directory_bytes(&self.directory, self.limits.max_total_bytes)?;
        for item in fs::read_dir(&self.directory)
            .map_err(|error| MergeSidecarError::SigningGuard(error.to_string()))?
        {
            let item = item.map_err(|error| MergeSidecarError::SigningGuard(error.to_string()))?;
            let name = item.file_name();
            let name = name.to_string_lossy();
            if name == SIGNING_GUARD_HIGH_WATER_FILE {
                continue;
            }
            if name.ends_with(&format!(".{SIGNING_GUARD_RECORD_EXT}")) {
                let metadata = fs::symlink_metadata(item.path())
                    .map_err(|error| MergeSidecarError::SigningGuard(error.to_string()))?;
                if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
                    return Err(MergeSidecarError::SigningGuard(
                        "unsafe signing-guard record during authorization".to_owned(),
                    ));
                }
                count = count.saturating_add(1);
                if count >= self.limits.max_records {
                    break;
                }
            } else {
                return Err(MergeSidecarError::SigningGuard(format!(
                    "unknown file in signing-guard directory: {}",
                    item.path().display()
                )));
            }
        }
        if count >= self.limits.max_records {
            return Err(MergeSidecarError::SigningGuard(
                "signing-guard record count reached hard limit".to_owned(),
            ));
        }
        if total_bytes
            .checked_add(bytes.len())
            .is_none_or(|total| total > self.limits.max_total_bytes)
        {
            return Err(MergeSidecarError::SigningGuard(
                "signing-guard aggregate bytes reached hard limit".to_owned(),
            ));
        }
        let temp = path.with_extension("norito.tmp");
        Self::remove_regular_temp_if_present(
            &temp,
            "candidate-record",
            self.limits.max_record_bytes,
        )?;
        {
            let mut file = OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&temp)
                .map_err(|error| MergeSidecarError::SigningGuard(error.to_string()))?;
            file.write_all(&bytes)
                .map_err(|error| MergeSidecarError::SigningGuard(error.to_string()))?;
            file.sync_all()
                .map_err(|error| MergeSidecarError::SigningGuard(error.to_string()))?;
        }
        if path.exists() {
            let _ = fs::remove_file(&temp);
            let existing = Self::read_record(&path, self.limits.max_record_bytes)?;
            return if existing == record {
                Ok(())
            } else {
                Err(MergeSidecarError::LocalSigningEquivocation)
            };
        }
        fs::rename(&temp, &path)
            .map_err(|error| MergeSidecarError::SigningGuard(error.to_string()))?;
        sync_directory(&self.directory)?;
        Ok(())
    }
}

fn ensure_regular_directory(path: &Path) -> Result<(), MergeSidecarError> {
    if path.exists() {
        let metadata = fs::symlink_metadata(path)
            .map_err(|error| MergeSidecarError::SigningGuard(error.to_string()))?;
        if metadata.file_type().is_symlink() || !metadata.file_type().is_dir() {
            return Err(MergeSidecarError::SigningGuard(format!(
                "unsafe signing-guard directory {}",
                path.display()
            )));
        }
    } else {
        fs::create_dir_all(path)
            .map_err(|error| MergeSidecarError::SigningGuard(error.to_string()))?;
    }
    Ok(())
}

fn sync_directory(path: &Path) -> Result<(), MergeSidecarError> {
    let directory = OpenOptions::new()
        .read(true)
        .open(path)
        .map_err(|error| MergeSidecarError::SigningGuard(error.to_string()))?;
    directory
        .sync_all()
        .map_err(|error| MergeSidecarError::SigningGuard(error.to_string()))
}

#[cfg(test)]
mod tests;
