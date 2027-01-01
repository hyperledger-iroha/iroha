//! Persistent storage backend for the embedded SoraFS node.
//!
//! This module wraps `sorafs_car::ChunkStore` with an on-disk manifest index, deterministic chunk
//! layout, verified Proof-of-Retrievability (PoR) recovery, canonical Proof-of-Data-Possession
//! (PDP) commitments, and quota enforcement derived from Torii storage configuration.
#![allow(unexpected_cfgs)]
use crate::{config::StorageConfig, scheduler::StorageSchedulersRuntime};
use blake3::Hash;
use hex::ToHex;
use iroha_data_model::da::{ingest::DaStripeLayout, manifest::ChunkRole};
use iroha_fs::{AtomicWriteStep, FileMetadata, OwnerDirectory, PublishMode, RetainedFile};
use norito::{
    core::Error as NoritoError,
    derive::{NoritoDeserialize, NoritoSerialize},
};
use sorafs_car::{
    self, CarBuildPlan, CarChunk, CarStreamingWriter, ChunkStore, ChunkStoreError,
    DirectoryPublicationStatus, FilePlan, PayloadSource, PorMerkleTree, PorProof, PorSampleIndices,
    compute_chunk_plan_digest_sha3,
};
use sorafs_chunker::ChunkProfile;
#[cfg(test)]
use sorafs_manifest::pdp::{PdpMerkleReadError, PdpProofLeafV1, PdpSampleV1};
use sorafs_manifest::{
    MANIFEST_VERSION_V1, MAX_PROOF_STREAM_SAMPLE_COUNT, ManifestV1,
    pdp::{
        PDP_MAX_SEGMENT_SAMPLES_V1, PdpCommitmentV1, PdpCommitmentValidationError,
        PdpMerkleTreeError, PdpMerkleTreeV1, estimated_heap_bytes as estimated_pdp_heap_bytes,
    },
    retention::{RetentionMetadataError, RetentionSourceV1},
};
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    hash::{DefaultHasher, Hash as StdHash, Hasher},
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{
        Arc, LazyLock, Mutex, MutexGuard, RwLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};
use thiserror::Error;

mod inventory;
use inventory::{INDEX_DIR_NAME, Inventory, ManifestIndexEntry};
#[cfg(test)]
use inventory::{INDEX_VERSION_V1, ManifestIndex};

/// Free bytes that an ingest leaves on the filesystem. An eviction must write an index file
/// and a complete node checkpoint before it frees anything, so a full disk could never recover.
const CONTROL_WRITE_HEADROOM_BYTES: u64 = 256 * 1024 * 1024;
const MANIFEST_DIR_NAME: &str = "manifests";
const MANIFEST_FILE_NAME: &str = "manifest.to";
const METADATA_FILE_NAME: &str = "metadata.to";
const CHUNKS_DIR_NAME: &str = "chunks";
const GC_TRASH_DIR_NAME: &str = "gc_trash";
const INGEST_STAGING_DIR_NAME: &str = ".ingest-staging";
const STORAGE_LOCK_FILE_NAME: &str = ".storage.lock";
const MAX_MANIFEST_METADATA_BYTES: u64 = 64 * 1024 * 1024;
const MAX_MANIFEST_BYTES: u64 = 16 * 1024 * 1024;
const ATOMIC_PUBLICATION_LOCK_SHARDS: usize = 64;
static ATOMIC_PUBLICATION_LOCKS: LazyLock<[Mutex<()>; ATOMIC_PUBLICATION_LOCK_SHARDS]> =
    LazyLock::new(|| std::array::from_fn(|_| Mutex::new(())));
static GC_TRASH_COUNTER: AtomicU64 = AtomicU64::new(0);
static INGEST_STAGING_COUNTER: AtomicU64 = AtomicU64::new(0);
/// Maximum number of independent byte-zero readers opened from one admitted-payload lease.
///
/// Musubi V1 provider verification uses exactly three passes: canonical CAR reconstruction,
/// chunk/PoR validation, and semantic bundle validation.
pub const ADMITTED_PAYLOAD_MAX_FRESH_READERS_V1: u8 = 3;
#[cfg(test)]
struct ChunkReadTestHook {
    path: PathBuf,
    entered: std::sync::mpsc::Sender<()>,
    release: std::sync::mpsc::Receiver<()>,
}
#[cfg(test)]
static CHUNK_READ_TEST_HOOK: Mutex<Option<ChunkReadTestHook>> = Mutex::new(None);
#[cfg(test)]
static CHUNK_READ_TEST_SERIAL: Mutex<()> = Mutex::new(());
#[cfg(test)]
thread_local! {
    /// Chunk files opened by this test thread.
    static CHUNK_FILE_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
#[cfg(test)]
struct ManifestIoWriteWaitTestHook {
    manifest_id: String,
    waiting: std::sync::mpsc::Sender<()>,
}
#[cfg(test)]
static MANIFEST_IO_WRITE_WAIT_TEST_HOOK: Mutex<Option<ManifestIoWriteWaitTestHook>> =
    Mutex::new(None);
#[cfg(test)]
static MANIFEST_IO_WRITE_WAIT_TEST_SERIAL: Mutex<()> = Mutex::new(());
fn storage_decode_limits(max_bytes: u64) -> norito::DecodeLimits {
    let byte_limit = usize::try_from(max_bytes).unwrap_or(usize::MAX);
    norito::DecodeLimits::new(
        byte_limit,
        byte_limit,
        byte_limit,
        byte_limit.saturating_mul(4),
        64,
    )
}
fn ensure_persistent_artifact_size(
    artifact: &'static str,
    bytes: &[u8],
    maximum: u64,
) -> Result<(), StorageError> {
    let actual =
        u64::try_from(bytes.len()).map_err(|_| StorageError::PersistentArtifactTooLarge {
            artifact,
            actual: bytes.len(),
            maximum,
        })?;
    if actual > maximum {
        return Err(StorageError::PersistentArtifactTooLarge {
            artifact,
            actual: bytes.len(),
            maximum,
        });
    }
    Ok(())
}
/// Errors raised by the SoraFS storage backend.
#[derive(Debug, Error)]
pub enum StorageError {
    /// Encountered an unexpected I/O failure.
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
    /// Failed to encode or decode a Norito payload while persisting metadata.
    #[error("Norito codec error: {0}")]
    Norito(#[from] NoritoError),
    /// Persisted storage index uses an unsupported schema version.
    #[error("unsupported storage index version {version}")]
    UnsupportedIndexVersion {
        /// Version found in the persisted index.
        version: u8,
    },
    /// Persisted index, manifest, metadata, or chunk state is inconsistent.
    #[error("corrupt SoraFS storage state at {path}: {reason}")]
    CorruptStorageState {
        /// Path of the persisted artifact that failed validation.
        path: String,
        /// Stable diagnostic explaining the rejected invariant.
        reason: String,
    },
    /// A canonical artifact exceeded the maximum size accepted during restart.
    #[error("{artifact} is {actual} bytes; maximum is {maximum}")]
    PersistentArtifactTooLarge {
        /// Stable artifact label.
        artifact: &'static str,
        /// Encoded byte length.
        actual: usize,
        /// Restart decode ceiling.
        maximum: u64,
    },
    /// Another process already owns the configured storage directory.
    #[error("SoraFS storage directory is already in use: {path}")]
    StorageDirectoryInUse {
        /// Lock file protecting the storage directory.
        path: String,
    },
    /// An in-memory layout value cannot be represented by the persistent schema.
    #[error("storage layout field {field} value {value} exceeds persistent limit {max}")]
    LayoutValueTooLarge {
        /// Name of the field that exceeded the persistent representation.
        field: &'static str,
        /// Value supplied by the in-memory build plan.
        value: usize,
        /// Largest value accepted by the persistent representation.
        max: u64,
    },
    /// A caller supplied a file layout that cannot describe the stored chunk plan.
    #[error("invalid storage file layout: {reason}")]
    InvalidFileLayout {
        /// Stable invariant rejected before persistence.
        reason: String,
    },
    /// An atomic replacement reached rename but post-commit verification or sync failed.
    #[error("storage durability is uncertain for {path}: {reason}")]
    DurabilityUncertain {
        /// Replaced artifact whose directory entry could not be confirmed durable.
        path: String,
        /// Underlying synchronization failure.
        reason: String,
    },
    /// A previous uncertain commit requires a process restart and recovery pass.
    #[error("SoraFS storage is fail-stopped after an uncertain commit: {reason}")]
    DurabilityPoisoned {
        /// First durability failure recorded by the backend.
        reason: String,
    },
    /// The provided manifest is already present in the index.
    #[error("manifest {manifest_id} already stored")]
    ManifestExists {
        /// Canonical manifest identifier (hex-encoded digest).
        manifest_id: String,
    },
    /// The filesystem cannot take the payload and still leave room for control writes.
    #[error("storage filesystem is full: required {required} bytes free, available {available}")]
    DiskSpaceExhausted {
        /// Free bytes required by running ingests and the control-write headroom.
        required: u64,
        /// Free bytes that the filesystem reports.
        available: u64,
    },
    /// Capacity limit reached while attempting to store a manifest.
    #[error("storage capacity exceeded: required {required} bytes, available {available}")]
    CapacityExceeded {
        /// Bytes required by the manifest payload.
        required: u64,
        /// Bytes still available under the configured quota.
        available: u64,
    },
    /// Pin limit reached while attempting to accept another manifest.
    #[error("storage pin limit of {limit} manifests reached")]
    PinLimitReached {
        /// Maximum number of manifests permitted by configuration.
        limit: usize,
    },
    /// Chunk digests supplied by the plan did not match the payload.
    #[error("chunk {chunk_index} digest does not match payload bytes")]
    ChunkDigestMismatch {
        /// Index of the chunk that failed verification.
        chunk_index: usize,
    },
    /// Payload ended before all chunk data could be read.
    #[error("payload ended prematurely: expected {expected} bytes, read {actual}")]
    PayloadLengthMismatch {
        /// Expected payload size from the plan.
        expected: u64,
        /// Bytes actually read from the payload stream.
        actual: u64,
    },
    /// Ingested manifest was encoded with an unexpected version.
    #[error("unsupported manifest version {version}")]
    UnsupportedManifestVersion {
        /// Version discovered while ingesting the manifest.
        version: u8,
    },
    /// Chunk profile present in the manifest does not match the ingestion plan.
    #[error("chunk profile mismatch between manifest and plan")]
    ChunkProfileMismatch,
    /// Rebuilt provider PoR root does not match the canonical manifest commitment.
    #[error("provider PoR root does not match the manifest commitment")]
    PorRootMismatch,
    /// Manifest chunk-plan commitment does not match the exact validated ingestion plan.
    #[error("manifest chunk-plan digest does not match the ingestion plan")]
    ManifestChunkPlanDigestMismatch,
    /// The staged payload could not reconstruct the manifest-pinned canonical CARv2 archive.
    #[error("failed to reconstruct canonical CARv2 archive from staged payload: {reason}")]
    CarArchiveReconstruction {
        /// Stable diagnostic from bounded staged-file validation or CAR emission.
        reason: String,
    },
    /// Reconstructed full CARv2 archive digest does not match the manifest commitment.
    #[error("manifest CARv2 archive digest does not match the reconstructed archive")]
    ManifestCarArchiveDigestMismatch,
    /// Reconstructed full CARv2 archive size does not match the manifest commitment.
    #[error("manifest CARv2 archive size {expected} does not match reconstructed size {actual}")]
    ManifestCarSizeMismatch {
        /// Full archive size committed by the manifest.
        expected: u64,
        /// Full archive size reconstructed from the staged payload.
        actual: u64,
    },
    /// Reconstructed CAR DAG codec does not match the manifest commitment.
    #[error("manifest DAG codec {expected} does not match reconstructed codec {actual}")]
    ManifestDagCodecMismatch {
        /// DAG codec committed by the manifest.
        expected: u64,
        /// DAG codec reconstructed from the exact CAR plan.
        actual: u64,
    },
    /// Requested PoR sample count exceeds the proof-stream protocol ceiling.
    #[error("PoR sample count {requested} exceeds the v1 maximum {maximum}")]
    PorSampleCountTooLarge {
        /// Number of samples requested by the caller.
        requested: usize,
        /// Maximum sample count accepted by the v1 protocol.
        maximum: u32,
    },
    /// Chunk ingestion, integrity checking, or persistence failed.
    #[error("chunk storage operation failed: {0}")]
    ChunkStore(#[from] ChunkStoreError),
    /// Bounded PoR commitment geometry overflowed its persistent representation.
    #[error("PoR commitment geometry overflow while accounting for {context}")]
    PorCommitmentGeometryOverflow {
        /// Counter or range whose checked conversion failed.
        context: &'static str,
    },
    /// Checked allocation geometry overflowed before any allocation was attempted.
    #[error("storage allocation geometry overflow while accounting for {context}")]
    AllocationGeometryOverflow {
        /// Collection or byte buffer whose length calculation overflowed.
        context: &'static str,
    },
    /// Failed to construct or validate a canonical PDP tree.
    #[error("failed to build PDP tree: {0}")]
    PdpTree(#[from] PdpMerkleTreeError),
    /// Persisted or newly constructed PDP commitment metadata is invalid.
    #[error("invalid PDP commitment: {0}")]
    PdpCommitment(#[from] PdpCommitmentValidationError),
    /// Retaining another canonical PDP tree would exceed the configured aggregate budget.
    #[error("PDP tree memory budget exceeded: required {required} bytes, available {available}")]
    PdpTreeMemoryExceeded {
        /// Retained bytes required by the candidate tree.
        required: u64,
        /// Bytes remaining under the aggregate retained-tree budget.
        available: u64,
    },
    /// Configured PDP sample window is outside the v1 protocol range.
    #[error("PDP sample window {found} is outside 1..={maximum}")]
    InvalidPdpSampleWindow {
        /// Configured value.
        found: u16,
        /// V1 protocol ceiling.
        maximum: usize,
    },
    /// The requested manifest has no PDP commitment (valid only for an empty payload).
    #[error("manifest {manifest_id} has no PDP commitment")]
    PdpUnavailable {
        /// Canonical manifest identifier.
        manifest_id: String,
    },
    /// A canonical PDP witness could not be produced from the stored payload.
    #[error("PDP witness construction failed: {reason}")]
    PdpWitness {
        /// Stable diagnostic from bounded sample validation or verified payload I/O.
        reason: String,
    },
    /// Manifest content length does not match the payload described by the ingestion plan.
    #[error("manifest content length does not match the ingestion plan")]
    ManifestContentLengthMismatch,
    /// The system clock cannot produce a non-zero Unix timestamp for commitment sealing.
    #[error("system clock cannot produce a valid PDP commitment timestamp")]
    InvalidSystemTime,
    /// Manifest with the requested identifier does not exist.
    #[error("manifest {manifest_id} not found")]
    ManifestNotFound {
        /// Canonical manifest identifier (hex-encoded digest).
        manifest_id: String,
    },
    /// Authenticated metadata is retained, but payload integrity has not been restored.
    #[error("manifest {manifest_id} payload is unavailable pending verified repair")]
    PayloadUnavailable {
        /// Canonical manifest identifier (hex-encoded digest).
        manifest_id: String,
    },
    /// Another caller is already retiring the requested manifest.
    #[error("manifest {manifest_id} retirement is already in progress")]
    ManifestRetirementInProgress {
        /// Canonical manifest identifier (hex-encoded digest).
        manifest_id: String,
    },
    /// Requested byte range exceeds the payload bounds.
    #[error("requested range offset {offset} length {len} exceeds payload length {content_length}")]
    RangeOutOfBounds {
        /// Starting offset of the request.
        offset: u64,
        /// Number of bytes requested.
        len: usize,
        /// Total payload length available.
        content_length: u64,
    },
    /// Manifest does not contain a chunk with the requested digest.
    #[error("chunk {digest_hex} not found in manifest {manifest_id}")]
    ChunkNotFound {
        /// Canonical manifest identifier (hex-encoded digest).
        manifest_id: String,
        /// Hex-encoded chunk digest.
        digest_hex: String,
    },
    /// Chunk-role annotations length mismatched the stored chunk count.
    #[error("chunk role vector length {actual} does not match expected {expected}")]
    ChunkRoleLengthMismatch {
        /// Expected number of chunk role entries.
        expected: usize,
        /// Actual number of entries provided.
        actual: usize,
    },
    /// Retention metadata payload failed validation.
    #[error("retention metadata invalid: {0}")]
    RetentionMetadata(#[from] RetentionMetadataError),
}
/// Runtime facade over the deterministic, persistent chunk store.
#[derive(Debug)]
pub struct StorageBackend {
    config: StorageConfig,
    root_dir: PathBuf,
    manifests_dir: PathBuf,
    index_dir: PathBuf,
    _lock_file: StorageLock,
    access_counter: AtomicU64,
    durability_healthy: AtomicBool,
    durability_failure: Mutex<Option<String>>,
    retiring_manifests: Mutex<BTreeSet<String>>,
    /// Evicted payloads that could not be deleted yet, by manifest. Each stays here until a
    /// later attempt deletes it, and its manifest is not stored again before that.
    unpurged: Mutex<BTreeMap<String, PathBuf>>,
    publisher_sources: Mutex<PublisherSourceCacheV1>,
    /// Free space that the host reports in a test.
    #[cfg(test)]
    free_space: Mutex<Option<u64>>,
    /// Serializes durable inventory changes. A commit takes this before `state`, writes
    /// and syncs without holding `state`, and holds `state` only to install its result.
    commits: Mutex<()>,
    state: RwLock<StorageState>,
}
struct ManifestRetirementIntent<'backend> {
    backend: &'backend StorageBackend,
    manifest_id: String,
    retirement_pending: Arc<AtomicBool>,
}
impl Drop for ManifestRetirementIntent<'_> {
    fn drop(&mut self) {
        self.retirement_pending.store(false, Ordering::Release);
        self.backend
            .retiring_manifests
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.manifest_id);
    }
}
#[derive(Debug)]
struct StorageState {
    inventory: Inventory,
    manifests: BTreeMap<String, Arc<StoredManifest>>,
    manifest_cids: ManifestCidIndex,
    total_bytes: u64,
    reserved_bytes: u64,
    pdp_tree_bytes: u64,
    reserved_pdp_tree_bytes: u64,
    inflight_manifests: BTreeSet<String>,
}
struct IngestReservation<'a> {
    backend: &'a StorageBackend,
    manifest_id: String,
    reserved_bytes: u64,
    reserved_pdp_tree_bytes: u64,
    active: bool,
}
impl IngestReservation<'_> {
    fn release(&mut self, state: &mut StorageState) {
        if !self.active {
            return;
        }
        match state.reserved_bytes.checked_sub(self.reserved_bytes) {
            Some(remaining) => state.reserved_bytes = remaining,
            None => {
                let reserved = state.reserved_bytes;
                state.reserved_bytes = 0;
                iroha_logger::error!(
                    reserved,
                    release = self.reserved_bytes,
                    "storage byte reservation accounting underflow"
                );
            }
        }
        match state
            .reserved_pdp_tree_bytes
            .checked_sub(self.reserved_pdp_tree_bytes)
        {
            Some(remaining) => state.reserved_pdp_tree_bytes = remaining,
            None => {
                let reserved = state.reserved_pdp_tree_bytes;
                state.reserved_pdp_tree_bytes = 0;
                iroha_logger::error!(
                    reserved,
                    release = self.reserved_pdp_tree_bytes,
                    "PDP tree reservation accounting underflow"
                );
            }
        }
        state.inflight_manifests.remove(&self.manifest_id);
        self.active = false;
    }
}
impl Drop for IngestReservation<'_> {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        let mut state = self
            .backend
            .state
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.release(&mut state);
    }
}
struct StagingDirectory {
    original: Option<OwnerDirectory>,
}
impl StagingDirectory {
    fn create(path: &Path) -> io::Result<Self> {
        prepare_ingest_staging_directory(path).map(Self::new)
    }
    fn new(original: OwnerDirectory) -> Self {
        Self {
            original: Some(original),
        }
    }
    fn take_original(&mut self) -> io::Result<OwnerDirectory> {
        self.original
            .take()
            .ok_or_else(|| io::Error::other("staging original was already transferred"))
    }
    /// Move the finished transaction to its final name.
    ///
    /// When the move published nothing, the original is still in staging. The guard then takes
    /// that exact directory back and removes it: a retry stages a new copy, and no quota counts
    /// this one. A directory that something else put in its place is never adopted.
    fn publish(&mut self, to: &Path) -> Result<MovedStorageDirectory, AtomicWriteError> {
        self.publish_observed(to, |_| Ok(()))
    }
    fn publish_observed(
        &mut self,
        to: &Path,
        observe: impl FnMut(iroha_fs::DirectoryMoveStep) -> io::Result<()>,
    ) -> Result<MovedStorageDirectory, AtomicWriteError> {
        let original = self
            .take_original()
            .map_err(AtomicWriteError::BeforeCommit)?;
        let path = original.path().to_path_buf();
        let identity = original.identity();
        let result = move_original_directory_observed(original, to, observe);
        if let (Err(AtomicWriteError::BeforeCommit(_)), Ok(staged)) = (&result, identity) {
            self.original = OwnerDirectory::open(path)
                .ok()
                .filter(|found| found.identity().is_ok_and(|now| now == staged));
        }
        result
    }
}
impl Drop for StagingDirectory {
    fn drop(&mut self) {
        if let Some(original) = self.original.take() {
            // Only the exclusively created original grants cleanup authority. A changed
            // namespace or partially failed cleanup preserves every remaining object.
            if original
                .revalidate()
                .and_then(|()| remove_transaction_contents(&original))
                .is_ok()
            {
                let _ = original.remove_empty();
            }
        }
    }
}
impl StorageState {
    fn available_capacity(&self, max_capacity: u64) -> u64 {
        max_capacity
            .saturating_sub(self.total_bytes)
            .saturating_sub(self.reserved_bytes)
    }
    fn available_pdp_tree_memory(&self, max_bytes: u64) -> u64 {
        max_bytes
            .saturating_sub(self.pdp_tree_bytes)
            .saturating_sub(self.reserved_pdp_tree_bytes)
    }
}
/// Summary of a manifest stored on disk.
#[derive(Debug, Clone)]
pub struct StoredManifest {
    manifest_id: String,
    manifest_cid: Vec<u8>,
    manifest_digest: [u8; 32],
    payload_digest: [u8; 32],
    content_length: u64,
    chunk_profile_handle: String,
    stripe_layout: Option<DaStripeLayout>,
    stored_at_unix_secs: u64,
    retention_epoch: u64,
    retention_source: Option<RetentionSourceV1>,
    last_access: Arc<AtomicU64>,
    files: Vec<StoredFileRecord>,
    chunk_files: Vec<ChunkFileRecord>,
    por_tree: Arc<PorMerkleTree>,
    por_commitment: Option<StoredPorCommitmentV1>,
    por_commitment_digest: Option<[u8; 32]>,
    pdp_commitment: Option<PdpCommitmentV1>,
    pdp_commitment_digest: Option<[u8; 32]>,
    pdp_tree: Option<Arc<PdpMerkleTreeV1>>,
    pdp_tree_memory_bytes: u64,
    manifest_path: PathBuf,
    io_lock: Arc<RwLock<()>>,
    retirement_pending: Arc<AtomicBool>,
    payload_available: Arc<AtomicBool>,
}
/// Callback-scoped lifecycle lease for one storage-admitted payload.
///
/// The lease is created only after selecting a manifest from the authoritative in-memory storage
/// index by its canonical digest. It deliberately exposes neither the manifest identifier nor any
/// filesystem path. The storage backend retains the manifest lifecycle read lock for the complete
/// callback that receives this value, preventing eviction until the callback returns. Completed
/// Musubi attestations must enter through
/// `NodeHandle::verify_provider_ingest_completed_musubi_capture_bundle`, which checks the
/// process-local store-instance authority before this lease owns all three fresh-reader passes and
/// never accepts verifier evidence retained outside the lease.
pub struct AdmittedPayloadReadLeaseV1<'manifest> {
    manifest: &'manifest StoredManifest,
    schedulers: StorageSchedulersRuntime,
    opened_readers: Cell<u8>,
}
impl AdmittedPayloadReadLeaseV1<'_> {
    /// Return the canonical digest that selected this admitted manifest.
    #[must_use]
    pub const fn manifest_digest(&self) -> &[u8; 32] {
        &self.manifest.manifest_digest
    }
    /// Return the exact admitted payload length.
    #[must_use]
    pub const fn content_length(&self) -> u64 {
        self.manifest.content_length
    }
    /// Return the digest of the exact admitted payload bytes.
    #[must_use]
    pub const fn payload_digest(&self) -> &[u8; 32] {
        &self.manifest.payload_digest
    }
    /// Open a new forward-only reader positioned at payload byte zero.
    ///
    /// Every read uses the storage backend's no-follow, stable-identity, exact-length, and chunk
    /// digest checks under the configured local fetch scheduler. Calling this method again creates
    /// an independent reader at byte zero, up to
    /// [`ADMITTED_PAYLOAD_MAX_FRESH_READERS_V1`] readers per lease.
    ///
    /// # Errors
    ///
    /// Returns a payload-free permission error after the bounded reader-pass allowance is spent.
    pub fn open_reader(&self) -> io::Result<AdmittedPayloadReaderV1<'_>> {
        self.manifest
            .ensure_payload_available()
            .map_err(|_| admitted_payload_read_error())?;
        let opened = self.opened_readers.get();
        if opened >= ADMITTED_PAYLOAD_MAX_FRESH_READERS_V1 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "storage-admitted SoraFS payload reader-pass limit exceeded",
            ));
        }
        self.opened_readers.set(opened.saturating_add(1));
        Ok(AdmittedPayloadReaderV1 {
            manifest: self.manifest,
            schedulers: self.schedulers.clone(),
            offset: 0,
            chunk_index: 0,
            cached_chunk: Vec::new(),
        })
    }
}
/// Forward-only verified reader for one lifecycle-leased admitted payload.
///
/// Instances can only be constructed from [`AdmittedPayloadReadLeaseV1`] and cannot outlive the
/// callback that holds the manifest lifecycle lease. Filesystem paths and chunk records remain
/// private to the storage backend.
pub struct AdmittedPayloadReaderV1<'manifest> {
    manifest: &'manifest StoredManifest,
    schedulers: StorageSchedulersRuntime,
    offset: u64,
    chunk_index: usize,
    cached_chunk: Vec<u8>,
}
impl Read for AdmittedPayloadReaderV1<'_> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        self.manifest
            .ensure_payload_available()
            .map_err(|_| admitted_payload_read_error())?;
        if output.is_empty() || self.offset >= self.manifest.content_length() {
            return Ok(0);
        }
        let mut written = 0_usize;
        while written < output.len() && self.offset < self.manifest.content_length() {
            let record = self
                .manifest
                .chunk_files
                .get(self.chunk_index)
                .ok_or_else(admitted_payload_read_error)?;
            let chunk_end = record
                .offset
                .checked_add(u64::from(record.length))
                .ok_or_else(admitted_payload_read_error)?;
            if self.offset < record.offset || self.offset >= chunk_end {
                return Err(admitted_payload_read_error());
            }
            if self.cached_chunk.is_empty() {
                self.cached_chunk = self
                    .schedulers
                    .try_run_fetch_charging_failures(u64::from(record.length), None, || {
                        read_verified_chunk(record, self.chunk_index)
                    })
                    .map_err(|_| admitted_payload_scheduler_error())?
                    .map_err(|error| {
                        self.manifest.quarantine_damaged(&error);
                        admitted_payload_chunk_error(error)
                    })?;
            }
            let chunk_offset = usize::try_from(self.offset - record.offset)
                .map_err(|_| admitted_payload_read_error())?;
            let chunk_available = self
                .cached_chunk
                .len()
                .checked_sub(chunk_offset)
                .ok_or_else(admitted_payload_read_error)?;
            let payload_available =
                usize::try_from(self.manifest.content_length().saturating_sub(self.offset))
                    .unwrap_or(usize::MAX);
            let copy_len = (output.len() - written)
                .min(chunk_available)
                .min(payload_available);
            if copy_len == 0 {
                return Err(admitted_payload_read_error());
            }
            let output_end = written
                .checked_add(copy_len)
                .ok_or_else(admitted_payload_read_error)?;
            let chunk_output_end = chunk_offset
                .checked_add(copy_len)
                .ok_or_else(admitted_payload_read_error)?;
            let next_offset = self
                .offset
                .checked_add(u64::try_from(copy_len).map_err(|_| admitted_payload_read_error())?)
                .ok_or_else(admitted_payload_read_error)?;
            let completed_chunk = next_offset == chunk_end;
            let next_chunk_index = if completed_chunk {
                self.chunk_index
                    .checked_add(1)
                    .ok_or_else(admitted_payload_read_error)?
            } else {
                self.chunk_index
            };
            output[written..output_end]
                .copy_from_slice(&self.cached_chunk[chunk_offset..chunk_output_end]);
            written = output_end;
            self.offset = next_offset;
            if completed_chunk {
                self.cached_chunk.clear();
                self.chunk_index = next_chunk_index;
                // A later chunk may fail scheduler admission or verified loading. Returning at
                // every chunk boundary ensures `Err` is never reported after this call already
                // copied and committed bytes, as required by `std::io::Read`.
                return Ok(written);
            }
        }
        Ok(written)
    }
}
fn admitted_payload_read_error() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "storage-admitted SoraFS payload failed verified readback",
    )
}
fn admitted_payload_chunk_error(error: ChunkStoreError) -> io::Error {
    let kind = match error {
        ChunkStoreError::Io(error) => match error.kind() {
            io::ErrorKind::UnexpectedEof => io::ErrorKind::InvalidData,
            kind => kind,
        },
        _ => io::ErrorKind::InvalidData,
    };
    io::Error::new(
        kind,
        "storage-admitted SoraFS payload failed verified readback",
    )
}
fn admitted_payload_scheduler_error() -> io::Error {
    io::Error::new(
        io::ErrorKind::WouldBlock,
        "storage-admitted SoraFS payload readback was not admitted by the local fetch scheduler",
    )
}
struct IngestedPayload {
    chunk_records: Vec<StoredChunkRecord>,
    por_tree: Arc<PorMerkleTree>,
    pdp_tree: Option<Arc<PdpMerkleTreeV1>>,
}
struct ManifestRuntimeProofs {
    payload_available: bool,
    por_commitment_digest: Option<[u8; 32]>,
    por_tree: Arc<PorMerkleTree>,
    pdp_commitment_digest: Option<[u8; 32]>,
    pdp_tree: Option<Arc<PdpMerkleTreeV1>>,
    pdp_tree_memory_bytes: u64,
}
impl StoredManifest {
    fn try_clone_runtime(&self) -> Result<Self, StorageError> {
        let mut files = Vec::new();
        files.try_reserve_exact(self.files.len()).map_err(|_| {
            StorageError::ChunkStore(ChunkStoreError::AllocationFailed {
                context: "runtime manifest file records",
                requested: self.files.len(),
            })
        })?;
        for file in &self.files {
            files.push(StoredFileRecord {
                path: try_clone_logical_path(&file.path, "runtime manifest logical path")?,
                offset: file.offset,
                size: file.size,
                first_chunk: file.first_chunk,
                chunk_count: file.chunk_count,
            });
        }
        let mut chunk_files = Vec::new();
        chunk_files
            .try_reserve_exact(self.chunk_files.len())
            .map_err(|_| {
                StorageError::ChunkStore(ChunkStoreError::AllocationFailed {
                    context: "runtime manifest chunk records",
                    requested: self.chunk_files.len(),
                })
            })?;
        for chunk in &self.chunk_files {
            chunk_files.push(try_clone_chunk_file_record(chunk)?);
        }
        Ok(Self {
            manifest_id: try_clone_text(&self.manifest_id, "runtime manifest id")?,
            manifest_cid: try_clone_bytes(&self.manifest_cid, "runtime manifest CID")?,
            manifest_digest: self.manifest_digest,
            payload_digest: self.payload_digest,
            content_length: self.content_length,
            chunk_profile_handle: try_clone_text(
                &self.chunk_profile_handle,
                "runtime chunk profile handle",
            )?,
            stripe_layout: self.stripe_layout,
            stored_at_unix_secs: self.stored_at_unix_secs,
            retention_epoch: self.retention_epoch,
            retention_source: try_clone_retention_source(self.retention_source.as_ref())?,
            last_access: Arc::clone(&self.last_access),
            files,
            chunk_files,
            por_tree: Arc::clone(&self.por_tree),
            por_commitment: self
                .por_commitment
                .as_ref()
                .map(try_clone_por_commitment)
                .transpose()?,
            por_commitment_digest: self.por_commitment_digest,
            pdp_commitment: try_clone_pdp_commitment(self.pdp_commitment.as_ref())?,
            pdp_commitment_digest: self.pdp_commitment_digest,
            pdp_tree: self.pdp_tree.as_ref().map(Arc::clone),
            pdp_tree_memory_bytes: self.pdp_tree_memory_bytes,
            manifest_path: try_clone_path_buf(&self.manifest_path, "runtime manifest path")?,
            io_lock: Arc::clone(&self.io_lock),
            retirement_pending: Arc::clone(&self.retirement_pending),
            payload_available: Arc::clone(&self.payload_available),
        })
    }
    /// Canonical identifier derived from the manifest digest (hex string).
    #[must_use]
    pub fn manifest_id(&self) -> &str {
        &self.manifest_id
    }
    /// Returns the raw manifest CID bytes.
    #[must_use]
    pub fn manifest_cid(&self) -> &[u8] {
        &self.manifest_cid
    }
    /// Returns the manifest digest (BLAKE3-256 over canonical Norito encoding).
    #[must_use]
    pub fn manifest_digest(&self) -> &[u8; 32] {
        &self.manifest_digest
    }
    /// Returns the payload digest (BLAKE3-256 over raw payload bytes).
    #[must_use]
    pub fn payload_digest(&self) -> &[u8; 32] {
        &self.payload_digest
    }
    /// Total number of bytes stored for this manifest.
    #[must_use]
    pub fn content_length(&self) -> u64 {
        self.content_length
    }
    /// Returns the negotiated chunk profile handle (namespace.name@semver).
    #[must_use]
    pub fn chunk_profile_handle(&self) -> &str {
        &self.chunk_profile_handle
    }
    /// Optional stripe layout (row/column parity summary) recorded for the manifest.
    #[must_use]
    pub fn stripe_layout(&self) -> Option<&DaStripeLayout> {
        self.stripe_layout.as_ref()
    }
    /// Timestamp (seconds since UNIX epoch) when the manifest was persisted.
    #[must_use]
    pub fn stored_at_unix_secs(&self) -> u64 {
        self.stored_at_unix_secs
    }
    /// Retention epoch applied to the manifest (0 when unbounded).
    #[must_use]
    pub fn retention_epoch(&self) -> u64 {
        self.retention_epoch
    }
    /// Retention source metadata when available.
    #[must_use]
    pub fn retention_source(&self) -> Option<&RetentionSourceV1> {
        self.retention_source.as_ref()
    }
    /// Process-local access sequence. Reads never persist recency or authorize eviction.
    #[must_use]
    pub fn last_access(&self) -> u64 {
        self.last_access.load(Ordering::Relaxed)
    }
    /// Number of chunks stored for the manifest.
    #[must_use]
    pub fn chunk_count(&self) -> usize {
        self.chunk_files.len()
    }
    /// Returns the stored file descriptors in deterministic payload order.
    #[must_use]
    pub fn files(&self) -> &[StoredFileRecord] {
        &self.files
    }
    /// Returns metadata for the file identified by the supplied relative path.
    ///
    /// Admission and restart recovery both refuse an inventory whose paths are not strictly
    /// ordered, so the lookup is a binary search.
    #[must_use]
    pub fn file_by_path(&self, path: &[String]) -> Option<&StoredFileRecord> {
        self.files
            .binary_search_by(|file| file.path.as_slice().cmp(path))
            .ok()
            .and_then(|index| self.files.get(index))
    }
    /// Returns metadata for the requested chunk.
    #[must_use]
    pub fn chunk(&self, index: usize) -> Option<&ChunkFileRecord> {
        self.chunk_files.get(index)
    }
    /// Returns a contiguous slice of chunks covering the payload range starting at `offset`.
    pub fn chunk_slice(&self, offset: u64, len: usize) -> Result<ChunkSlice, StorageError> {
        if len == 0 {
            return Err(StorageError::RangeOutOfBounds {
                offset,
                len,
                content_length: self.content_length,
            });
        }
        if offset >= self.content_length {
            return Err(StorageError::RangeOutOfBounds {
                offset,
                len,
                content_length: self.content_length,
            });
        }
        let len_u64 = u64::try_from(len).map_err(|_| StorageError::RangeOutOfBounds {
            offset,
            len,
            content_length: self.content_length,
        })?;
        let end = offset
            .checked_add(len_u64)
            .ok_or(StorageError::RangeOutOfBounds {
                offset,
                len,
                content_length: self.content_length,
            })?;
        if end > self.content_length {
            return Err(StorageError::RangeOutOfBounds {
                offset,
                len,
                content_length: self.content_length,
            });
        }
        let mut chunks = Vec::new();
        let mut cursor = offset;
        let mut start_index = None;
        for (idx, chunk) in self.chunk_files.iter().enumerate() {
            let chunk_start = chunk.offset;
            let chunk_end = chunk_start.checked_add(u64::from(chunk.length)).ok_or(
                StorageError::RangeOutOfBounds {
                    offset,
                    len,
                    content_length: self.content_length,
                },
            )?;
            if chunk_end <= offset {
                continue;
            }
            if let Some(start) = start_index {
                if chunk_start != cursor {
                    return Err(StorageError::RangeOutOfBounds {
                        offset,
                        len,
                        content_length: self.content_length,
                    });
                }
                chunks.try_reserve(1).map_err(|_| {
                    StorageError::ChunkStore(ChunkStoreError::AllocationFailed {
                        context: "chunk range response",
                        requested: 1,
                    })
                })?;
                chunks.push(try_clone_chunk_file_record(chunk)?);
                cursor = chunk_end;
                if cursor == end {
                    return Ok(ChunkSlice {
                        start_index: start,
                        end_index: idx,
                        chunks,
                    });
                }
                if cursor > end {
                    break;
                }
            } else {
                if chunk_start != offset {
                    return Err(StorageError::RangeOutOfBounds {
                        offset,
                        len,
                        content_length: self.content_length,
                    });
                }
                start_index = Some(idx);
                chunks.try_reserve(1).map_err(|_| {
                    StorageError::ChunkStore(ChunkStoreError::AllocationFailed {
                        context: "chunk range response",
                        requested: 1,
                    })
                })?;
                chunks.push(try_clone_chunk_file_record(chunk)?);
                cursor = chunk_end;
                if cursor == end {
                    return Ok(ChunkSlice {
                        start_index: idx,
                        end_index: idx,
                        chunks,
                    });
                }
            }
        }
        Err(StorageError::RangeOutOfBounds {
            offset,
            len,
            content_length: self.content_length,
        })
    }
    /// Load and decode the persisted manifest payload from disk.
    pub fn load_manifest(&self) -> Result<ManifestV1, StorageError> {
        self.load_manifest_with_bytes()
            .map(|(manifest, _)| manifest)
    }
    /// Load the exact canonical manifest bytes after revalidating their retained identity.
    ///
    /// The read is byte-bounded, refuses links, verifies that the opened file did not change,
    /// and binds the decoded manifest back to this immutable storage record before returning the
    /// bytes. Callers that need to relay the original payload should use this method instead of
    /// reopening [`Self::manifest_path`] by pathname.
    pub fn load_manifest_bytes(&self) -> Result<Vec<u8>, StorageError> {
        self.load_manifest_with_bytes().map(|(_, bytes)| bytes)
    }
    fn load_manifest_with_bytes(&self) -> Result<(ManifestV1, Vec<u8>), StorageError> {
        if self.retirement_pending.load(Ordering::Acquire) {
            return Err(StorageError::ManifestRetirementInProgress {
                manifest_id: self.manifest_id.clone(),
            });
        }
        let _io_guard = match self.io_lock.try_read() {
            Ok(guard) => guard,
            Err(std::sync::TryLockError::Poisoned(error)) => error.into_inner(),
            Err(std::sync::TryLockError::WouldBlock)
                if self.retirement_pending.load(Ordering::Acquire) =>
            {
                return Err(StorageError::ManifestRetirementInProgress {
                    manifest_id: self.manifest_id.clone(),
                });
            }
            Err(std::sync::TryLockError::WouldBlock) => self
                .io_lock
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        };
        if self.retirement_pending.load(Ordering::Acquire) {
            return Err(StorageError::ManifestRetirementInProgress {
                manifest_id: self.manifest_id.clone(),
            });
        }
        self.read_manifest_with_bytes()
    }
    fn read_manifest_with_bytes(&self) -> Result<(ManifestV1, Vec<u8>), StorageError> {
        let path = self.manifest_path();
        let bytes = read_bounded_regular_file(path, MAX_MANIFEST_BYTES)?;
        let manifest: ManifestV1 = norito::decode_from_bytes_with_limits(
            &bytes,
            storage_decode_limits(MAX_MANIFEST_BYTES),
        )?;
        let canonical = manifest.encode()?;
        if canonical != bytes
            || blake3::hash(&bytes).as_bytes() != &self.manifest_digest
            || manifest.root_cid != self.manifest_cid
            || manifest.content_length != self.content_length
            || canonical_profile_handle(&manifest) != self.chunk_profile_handle
            || self
                .por_commitment
                .as_ref()
                .map(|commitment| commitment.root)
                != Some(manifest.por_root)
        {
            return Err(corrupt_storage_state(
                path,
                "manifest no longer matches its immutable stored identity",
            ));
        }
        Ok((manifest, bytes))
    }
    /// Reconstruct a [`CarBuildPlan`] matching the stored manifest chunk metadata.
    #[must_use]
    pub fn to_car_plan(&self, profile: ChunkProfile) -> CarBuildPlan {
        let chunks = self
            .chunk_files
            .iter()
            .map(|chunk| CarChunk {
                offset: chunk.offset,
                length: chunk.length,
                digest: chunk.digest,
            })
            .collect::<Vec<_>>();
        let files = self
            .files
            .iter()
            .map(|file| FilePlan {
                path: file.path.clone(),
                first_chunk: file.first_chunk,
                chunk_count: file.chunk_count,
                size: file.size,
            })
            .collect::<Vec<_>>();
        CarBuildPlan {
            chunk_profile: profile,
            payload_digest: Hash::from_bytes(*self.payload_digest()),
            content_length: self.content_length,
            chunks,
            files,
        }
    }
    /// Fallibly reconstruct a [`CarBuildPlan`] matching the stored manifest chunk metadata.
    ///
    /// # Errors
    ///
    /// Returns an allocation error when chunk, file, or path metadata cannot be cloned.
    pub fn try_to_car_plan(&self, profile: ChunkProfile) -> Result<CarBuildPlan, StorageError> {
        let mut chunks = Vec::new();
        chunks
            .try_reserve_exact(self.chunk_files.len())
            .map_err(|_| {
                StorageError::ChunkStore(ChunkStoreError::AllocationFailed {
                    context: "rebuild CAR chunk plan",
                    requested: self.chunk_files.len(),
                })
            })?;
        for chunk in &self.chunk_files {
            chunks.push(CarChunk {
                offset: chunk.offset,
                length: chunk.length,
                digest: chunk.digest,
            });
        }
        let mut files = Vec::new();
        files.try_reserve_exact(self.files.len()).map_err(|_| {
            StorageError::ChunkStore(ChunkStoreError::AllocationFailed {
                context: "rebuild CAR file plan",
                requested: self.files.len(),
            })
        })?;
        for file in &self.files {
            files.push(FilePlan {
                path: try_clone_logical_path(&file.path, "rebuild CAR logical path")?,
                first_chunk: file.first_chunk,
                chunk_count: file.chunk_count,
                size: file.size,
            });
        }
        Ok(CarBuildPlan {
            chunk_profile: profile,
            payload_digest: Hash::from_bytes(*self.payload_digest()),
            content_length: self.content_length,
            chunks,
            files,
        })
    }
    /// Clone the verified PoR tree, refusing quarantined payloads.
    pub fn por_tree(&self) -> Result<PorMerkleTree, StorageError> {
        self.por_tree_ref().cloned()
    }
    /// Borrow the runtime PoR tree rebuilt from verified payload bytes.
    pub fn por_tree_ref(&self) -> Result<&PorMerkleTree, StorageError> {
        self.ensure_payload_available()?;
        Ok(self.por_tree.as_ref())
    }
    /// Whether this runtime snapshot has verified payload and proof indexes.
    #[must_use]
    pub fn payload_available(&self) -> bool {
        self.payload_available.load(Ordering::Acquire)
    }
    fn ensure_payload_available(&self) -> Result<(), StorageError> {
        if self.payload_available() {
            Ok(())
        } else {
            Err(StorageError::PayloadUnavailable {
                manifest_id: self.manifest_id.clone(),
            })
        }
    }
    /// Domain-separated digest binding the bounded PoR commitment into the index.
    #[must_use]
    pub fn por_commitment_digest(&self) -> Option<&[u8; 32]> {
        self.por_commitment_digest.as_ref()
    }
    /// Canonical PDP commitment persisted for this non-empty payload.
    #[must_use]
    pub fn pdp_commitment(&self) -> Option<&PdpCommitmentV1> {
        self.pdp_commitment.as_ref()
    }
    /// Domain-separated digest binding the PDP commitment into the storage index.
    #[must_use]
    pub fn pdp_commitment_digest(&self) -> Option<&[u8; 32]> {
        self.pdp_commitment_digest.as_ref()
    }
    /// Canonical runtime PDP tree rebuilt or constructed from verified payload bytes.
    #[must_use]
    pub fn pdp_tree(&self) -> Option<&PdpMerkleTreeV1> {
        self.payload_available()
            .then_some(self.pdp_tree.as_deref())
            .flatten()
    }
    /// Exact retained-node-slab bytes charged to the aggregate PDP tree budget.
    #[must_use]
    pub fn pdp_tree_memory_bytes(&self) -> u64 {
        self.pdp_tree_memory_bytes
    }
    /// Path to the Norito-encoded manifest bytes stored on disk.
    #[must_use]
    pub fn manifest_path(&self) -> &Path {
        self.manifest_path.as_path()
    }
}
/// Metadata describing an individual stored chunk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChunkFileRecord {
    /// Path to the stored chunk file.
    pub path: PathBuf,
    /// Byte offset within the original payload.
    pub offset: u64,
    /// Chunk length in bytes.
    pub length: u32,
    /// Expected BLAKE3-256 digest of the chunk.
    pub digest: [u8; 32],
    /// Optional role metadata for repair/placement planning.
    pub role: Option<ChunkRole>,
    /// Optional stripe/group identifier for the chunk.
    pub group_id: Option<u32>,
}
/// Metadata describing how a logical file maps into the stored payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredFileRecord {
    /// Relative path components within the dataset root.
    pub path: Vec<String>,
    /// Byte offset where the file begins within the concatenated payload.
    pub offset: u64,
    /// File length in bytes.
    pub size: u64,
    /// Index of the first chunk covering the file.
    pub first_chunk: usize,
    /// Number of chunks covering the file.
    pub chunk_count: usize,
}
/// Role metadata attached to a stored chunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkRoleMetadata {
    /// Role of the chunk within the erasure layout.
    pub role: ChunkRole,
    /// Stripe/group identifier associated with the chunk.
    pub group_id: u32,
}
/// Describes the subset of chunks that cover a contiguous payload range.
#[derive(Debug, Clone)]
pub struct ChunkSlice {
    /// Index of the first chunk in the manifest plan.
    pub start_index: usize,
    /// Index of the last chunk in the manifest plan.
    pub end_index: usize,
    /// Cloned chunk metadata entries covering the requested range.
    pub chunks: Vec<ChunkFileRecord>,
}
impl ChunkSlice {
    /// Number of chunks included in the slice.
    #[must_use]
    pub fn chunk_count(&self) -> usize {
        self.chunks.len()
    }
}
const POR_COMMITMENT_VERSION_V1: u8 = 1;
const POR_COMMITMENT_DIGEST_DOMAIN_V1: &[u8] = b"sorafs.node.por.commitment.digest.v1\0";
#[derive(Debug, Clone, NoritoSerialize, NoritoDeserialize, PartialEq, Eq, norito::NoritoSchema)]
#[norito_schema(name = "sorafs_node::store::StoredPorCommitmentV1")]
struct StoredPorCommitmentV1 {
    version: u8,
    root: [u8; 32],
    payload_len: u64,
    chunk_count: u32,
    segment_count: u64,
    leaf_count: u64,
    chunks: Vec<StoredPorChunkCommitmentV1>,
}
#[derive(Debug, Clone, Copy, NoritoSerialize, NoritoDeserialize, PartialEq, Eq)]
struct StoredPorChunkCommitmentV1 {
    chunk_index: u32,
    offset: u64,
    length: u32,
    chunk_digest: [u8; 32],
    root: [u8; 32],
    segment_count: u32,
    leaf_count: u32,
}
impl StoredPorCommitmentV1 {
    fn from_tree(tree: &PorMerkleTree) -> Result<Self, StorageError> {
        let mut chunks = Vec::new();
        chunks.try_reserve_exact(tree.chunks().len()).map_err(|_| {
            StorageError::ChunkStore(ChunkStoreError::AllocationFailed {
                context: "bounded PoR commitment chunks",
                requested: tree.chunks().len(),
            })
        })?;
        let mut segment_count = 0_u64;
        let mut leaf_count = 0_u64;
        for chunk in tree.chunks() {
            let chunk_segments = persistent_u32("por.chunk.segment_count", chunk.segments.len())?;
            let chunk_leaves = chunk.segments.iter().try_fold(0_usize, |total, segment| {
                total.checked_add(segment.leaves.len()).ok_or(
                    StorageError::PorCommitmentGeometryOverflow {
                        context: "chunk leaf count",
                    },
                )
            })?;
            let chunk_leaves = persistent_u32("por.chunk.leaf_count", chunk_leaves)?;
            segment_count = segment_count.checked_add(u64::from(chunk_segments)).ok_or(
                StorageError::PorCommitmentGeometryOverflow {
                    context: "segment count",
                },
            )?;
            leaf_count = leaf_count.checked_add(u64::from(chunk_leaves)).ok_or(
                StorageError::PorCommitmentGeometryOverflow {
                    context: "leaf count",
                },
            )?;
            chunks.push(StoredPorChunkCommitmentV1 {
                chunk_index: persistent_u32("por.chunk_index", chunk.chunk_index)?,
                offset: chunk.offset,
                length: chunk.length,
                chunk_digest: chunk.chunk_digest,
                root: chunk.root,
                segment_count: chunk_segments,
                leaf_count: chunk_leaves,
            });
        }
        Ok(Self {
            version: POR_COMMITMENT_VERSION_V1,
            root: *tree.root(),
            payload_len: tree.payload_len(),
            chunk_count: persistent_u32("por.chunk_count", chunks.len())?,
            segment_count,
            leaf_count,
            chunks,
        })
    }
    fn digest(&self) -> Result<[u8; 32], StorageError> {
        let bytes = norito::encode_canonical(self)?;
        let mut hasher = blake3::Hasher::new();
        hasher.update(POR_COMMITMENT_DIGEST_DOMAIN_V1);
        hasher.update(
            &u64::try_from(bytes.len())
                .map_err(|_| StorageError::LayoutValueTooLarge {
                    field: "por.commitment_bytes",
                    value: bytes.len(),
                    max: u64::MAX,
                })?
                .to_le_bytes(),
        );
        hasher.update(&bytes);
        Ok(hasher.finalize().into())
    }
}
#[derive(Debug, Clone, NoritoSerialize, NoritoDeserialize, PartialEq, Eq)]
pub(crate) struct ChunkRefcountEntry {
    pub(crate) digest: [u8; 32],
    pub(crate) count: u32,
}
#[derive(Debug, Clone, NoritoSerialize, NoritoDeserialize, norito::NoritoSchema)]
#[norito_schema(name = "sorafs_node::store::StoredManifestRecord")]
struct StoredManifestRecord {
    manifest_id: String,
    manifest_cid: Vec<u8>,
    manifest_digest: [u8; 32],
    payload_digest: [u8; 32],
    content_length: u64,
    chunk_profile_handle: String,
    #[norito(default)]
    stripe_layout: Option<DaStripeLayout>,
    stored_at_unix_secs: u64,
    #[norito(default)]
    retention_epoch: u64,
    #[norito(default)]
    retention_source: Option<RetentionSourceV1>,
    #[norito(default)]
    last_access: u64,
    #[norito(default)]
    files: Vec<StoredFileRecordNorito>,
    chunk_files: Vec<StoredChunkRecord>,
    por_commitment: StoredPorCommitmentV1,
    pdp_commitment: Option<PdpCommitmentV1>,
}
#[derive(Debug, Clone, NoritoSerialize, NoritoDeserialize)]
struct StoredChunkRecord {
    file_name: String,
    offset: u64,
    length: u32,
    digest: [u8; 32],
    #[norito(default)]
    role: Option<StoredChunkRole>,
}
#[derive(Debug, Clone, NoritoSerialize, NoritoDeserialize)]
struct StoredFileRecordNorito {
    path: Vec<String>,
    offset: u64,
    size: u64,
    first_chunk: u32,
    chunk_count: u32,
}
#[derive(Debug, Clone, NoritoSerialize, NoritoDeserialize)]
struct StoredChunkRole {
    role: ChunkRole,
    #[norito(default)]
    group_id: u32,
}
fn try_clone_bytes(value: &[u8], context: &'static str) -> Result<Vec<u8>, StorageError> {
    let mut cloned = Vec::new();
    cloned.try_reserve_exact(value.len()).map_err(|_| {
        StorageError::ChunkStore(ChunkStoreError::AllocationFailed {
            context,
            requested: value.len(),
        })
    })?;
    cloned.extend_from_slice(value);
    Ok(cloned)
}
fn try_clone_path_buf(path: &Path, context: &'static str) -> Result<PathBuf, StorageError> {
    let mut cloned = PathBuf::new();
    cloned
        .try_reserve_exact(path.as_os_str().len())
        .map_err(|_| {
            StorageError::ChunkStore(ChunkStoreError::AllocationFailed {
                context,
                requested: path.as_os_str().len(),
            })
        })?;
    cloned.push(path);
    Ok(cloned)
}
fn try_clone_chunk_file_record(chunk: &ChunkFileRecord) -> Result<ChunkFileRecord, StorageError> {
    Ok(ChunkFileRecord {
        path: try_clone_path_buf(&chunk.path, "runtime chunk path")?,
        offset: chunk.offset,
        length: chunk.length,
        digest: chunk.digest,
        role: chunk.role,
        group_id: chunk.group_id,
    })
}
fn try_clone_retention_source(
    source: Option<&RetentionSourceV1>,
) -> Result<Option<RetentionSourceV1>, StorageError> {
    let Some(source) = source else {
        return Ok(None);
    };
    let mut sources = Vec::new();
    sources
        .try_reserve_exact(source.sources.len())
        .map_err(|_| {
            StorageError::ChunkStore(ChunkStoreError::AllocationFailed {
                context: "retention source kinds",
                requested: source.sources.len(),
            })
        })?;
    sources.extend_from_slice(&source.sources);
    Ok(Some(RetentionSourceV1 {
        version: source.version,
        pin_policy_epoch: source.pin_policy_epoch,
        deal_end_epoch: source.deal_end_epoch,
        governance_cap_epoch: source.governance_cap_epoch,
        effective_epoch: source.effective_epoch,
        sources,
    }))
}
fn ensure_free_space(available: u64, reserved: u64) -> Result<(), StorageError> {
    let required = reserved.saturating_add(CONTROL_WRITE_HEADROOM_BYTES);
    if available < required {
        return Err(StorageError::DiskSpaceExhausted {
            required,
            available,
        });
    }
    Ok(())
}
/// The artifact moved or changed under this read. Its stored bytes are not known to be bad,
/// so the caller can read it again.
fn unstable_artifact(path: &Path) -> StorageError {
    StorageError::Io(io::Error::new(
        io::ErrorKind::ResourceBusy,
        format!("artifact `{}` changed while being read", path.display()),
    ))
}
fn refcount_allocation_failed(context: &'static str, requested: usize) -> StorageError {
    StorageError::ChunkStore(ChunkStoreError::AllocationFailed { context, requested })
}
/// Count each distinct chunk digest, ordered by digest.
///
/// One sort replaces a sorted-vector insertion per chunk, so building counts for `n` chunks is
/// `O(n log n)` instead of `O(n * distinct)` element moves.
fn counted_refcounts(
    mut digests: Vec<[u8; 32]>,
    path: &Path,
) -> Result<Vec<ChunkRefcountEntry>, StorageError> {
    digests.sort_unstable();
    let mut counts: Vec<ChunkRefcountEntry> = Vec::new();
    counts
        .try_reserve_exact(digests.len())
        .map_err(|_| refcount_allocation_failed("chunk reference counts", digests.len()))?;
    for digest in digests {
        match counts.last_mut() {
            Some(last) if last.digest == digest => {
                last.count = last
                    .count
                    .checked_add(1)
                    .ok_or_else(|| corrupt_storage_state(path, "chunk reference count overflow"))?;
            }
            _ => counts.push(ChunkRefcountEntry { digest, count: 1 }),
        }
    }
    Ok(counts)
}
fn corrupt_storage_state(path: &Path, reason: impl Into<String>) -> StorageError {
    StorageError::CorruptStorageState {
        path: path.display().to_string(),
        reason: reason.into(),
    }
}
#[derive(Debug)]
struct StorageLock {
    directory: OwnerDirectory,
    original: File,
}
impl StorageLock {
    fn revalidate(&self) -> io::Result<()> {
        self.directory
            .require_same_lock(STORAGE_LOCK_FILE_NAME, &self.original)
    }
}
fn acquire_storage_lock(root_dir: &Path) -> Result<StorageLock, StorageError> {
    let directory = OwnerDirectory::open(root_dir)?;
    let original = directory.open_lock(STORAGE_LOCK_FILE_NAME)?;
    match original.try_lock() {
        Ok(()) => {
            let lock = StorageLock {
                directory,
                original,
            };
            lock.revalidate()?;
            Ok(lock)
        }
        Err(fs::TryLockError::WouldBlock) => Err(StorageError::StorageDirectoryInUse {
            path: root_dir.join(STORAGE_LOCK_FILE_NAME).display().to_string(),
        }),
        Err(fs::TryLockError::Error(error)) => Err(StorageError::Io(error)),
    }
}
fn metadata_identifies_same_file(left: &FileMetadata, right: &FileMetadata) -> bool {
    left.identity() == right.identity()
}
#[cfg(unix)]
fn metadata_stable_during_read(left: &FileMetadata, right: &FileMetadata) -> bool {
    metadata_identifies_same_file(left, right)
        && left.len() == right.len()
        && left.links() == right.links()
        && left.mtime() == right.mtime()
        && left.mtime_nsec() == right.mtime_nsec()
        && left.ctime() == right.ctime()
        && left.ctime_nsec() == right.ctime_nsec()
}
#[cfg(not(unix))]
fn metadata_stable_during_read(left: &FileMetadata, right: &FileMetadata) -> bool {
    metadata_identifies_same_file(left, right)
        && left.links() == right.links()
        && left.len() == right.len()
        && left.modified().ok() == right.modified().ok()
}
fn persistent_u32(field: &'static str, value: usize) -> Result<u32, StorageError> {
    u32::try_from(value).map_err(|_| StorageError::LayoutValueTooLarge {
        field,
        value,
        max: u64::from(u32::MAX),
    })
}
fn is_canonical_manifest_id(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}
fn transaction_manifest_id(name: &str) -> Option<&str> {
    let manifest_id = name.get(..64)?;
    if !is_canonical_manifest_id(manifest_id) || name.as_bytes().get(64).copied() != Some(b'-') {
        return None;
    }
    let (pid, counter) = name.get(65..)?.split_once('-')?;
    if pid.is_empty()
        || counter.is_empty()
        || !pid.bytes().all(|byte| byte.is_ascii_digit())
        || !counter.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    Some(manifest_id)
}
fn validate_real_directory(path: &Path) -> Result<(), StorageError> {
    let metadata = FileMetadata::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(corrupt_storage_state(
            path,
            "storage transaction entry must be a real directory",
        ));
    }
    OwnerDirectory::open(path)?.revalidate()?;
    Ok(())
}
fn sync_directory(path: &Path) -> io::Result<()> {
    OwnerDirectory::open(path)?.sync()
}
#[derive(Debug)]
struct MovedStorageDirectory {
    moved: iroha_fs::MovedDirectory,
    source_parent: OwnerDirectory,
    source_name: std::ffi::OsString,
}
impl MovedStorageDirectory {
    fn rollback(self) -> Result<OwnerDirectory, AtomicWriteError> {
        let path = self.source_parent.path().join(&self.source_name);
        let original = self.moved.into_directory().map_err(|source| {
            AtomicWriteError::DurabilityUncertain {
                path: path.clone(),
                source,
            }
        })?;
        // Use the original retained source parent, never a fresh admission of its pathname.
        let restored = original
            .move_no_replace(&self.source_parent, &self.source_name)
            .map_err(|error| classify_directory_move_error(&path, error))?;
        restored
            .into_directory()
            .map_err(|source| AtomicWriteError::DurabilityUncertain { path, source })
    }
    fn remove(self) -> io::Result<()> {
        let original = self.moved.into_directory()?;
        remove_owned_transaction_directory(original)?;
        self.source_parent.revalidate()
    }
}
fn rename_and_sync_directories(
    from: &Path,
    to: &Path,
) -> Result<MovedStorageDirectory, AtomicWriteError> {
    let original = OwnerDirectory::open(from).map_err(AtomicWriteError::BeforeCommit)?;
    move_original_directory(original, to)
}
fn move_original_directory(
    original: OwnerDirectory,
    to: &Path,
) -> Result<MovedStorageDirectory, AtomicWriteError> {
    move_original_directory_observed(original, to, |_| Ok(()))
}
fn move_original_directory_observed(
    original: OwnerDirectory,
    to: &Path,
    observe: impl FnMut(iroha_fs::DirectoryMoveStep) -> io::Result<()>,
) -> Result<MovedStorageDirectory, AtomicWriteError> {
    let source_path = original.path();
    let source_name = source_path
        .file_name()
        .ok_or_else(|| {
            AtomicWriteError::BeforeCommit(io::Error::other("directory move source has no name"))
        })?
        .to_owned();
    let source_parent = OwnerDirectory::open(source_path.parent().ok_or_else(|| {
        AtomicWriteError::BeforeCommit(io::Error::other("directory move source has no parent"))
    })?)
    .map_err(AtomicWriteError::BeforeCommit)?;
    let parent = to.parent().ok_or_else(|| {
        AtomicWriteError::BeforeCommit(io::Error::other("directory move destination has no parent"))
    })?;
    let name = to.file_name().ok_or_else(|| {
        AtomicWriteError::BeforeCommit(io::Error::other("directory move destination has no name"))
    })?;
    let destination = OwnerDirectory::open(parent).map_err(AtomicWriteError::BeforeCommit)?;
    let moved = original
        .move_no_replace_observed(&destination, name, observe)
        .map_err(|error| classify_directory_move_error(to, error))?;
    Ok(MovedStorageDirectory {
        moved,
        source_parent,
        source_name,
    })
}
fn classify_directory_move_error(
    path: &Path,
    error: iroha_fs::DirectoryMoveError,
) -> AtomicWriteError {
    let published = error.publication_may_be_visible();
    let source = io::Error::new(error.io_error().kind(), error);
    if published {
        AtomicWriteError::DurabilityUncertain {
            path: path.to_path_buf(),
            source,
        }
    } else {
        AtomicWriteError::BeforeCommit(source)
    }
}
/// Delete an evicted payload whose first deletion failed. An operator may have removed it.
fn purge_evicted_payload(path: &Path) -> Result<(), StorageError> {
    match FileMetadata::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(StorageError::Io(error)),
        Ok(_) => remove_transaction_directory(path),
    }
}
fn remove_transaction_directory(path: &Path) -> Result<(), StorageError> {
    validate_real_directory(path)?;
    let directory = OwnerDirectory::open(path)?;
    remove_owned_transaction_directory(directory)?;
    Ok(())
}
fn remove_owned_transaction_directory(directory: OwnerDirectory) -> io::Result<()> {
    directory.revalidate()?;
    remove_transaction_contents(&directory)?;
    directory.remove_empty()
}
fn remove_transaction_contents(directory: &OwnerDirectory) -> io::Result<()> {
    directory.visit_entries(|name| {
        let metadata = FileMetadata::symlink_metadata(directory.path().join(name))?;
        if metadata.file_type().is_symlink() {
            return Err(io::Error::other(
                "transaction cleanup refuses symbolic links",
            ));
        }
        if metadata.is_dir() {
            let child = directory.open_child(name)?;
            if child.identity()? != metadata.identity() {
                return Err(io::Error::other("transaction child changed before cleanup"));
            }
            remove_transaction_contents(&child)?;
            child.remove_empty()
        } else if metadata.is_file() {
            directory.remove_regular(name).map(drop)
        } else {
            Err(io::Error::other(
                "transaction cleanup refuses nonregular entries",
            ))
        }
    })
}
/// Remove temporaries of atomic writes that a crash interrupted. The storage lock
/// excludes every other writer of these directories.
fn reclaim_staging(directory: &OwnerDirectory) -> Result<(), StorageError> {
    let removed = directory.reclaim_atomic_staging()?;
    if removed != 0 {
        iroha_logger::warn!(
            removed,
            directory = %directory.path().display(),
            "removed SoraFS files left by interrupted atomic writes"
        );
    }
    Ok(())
}
fn clean_stale_ingest_transactions(root_dir: &Path) -> Result<(), StorageError> {
    let staging_root = root_dir.join(INGEST_STAGING_DIR_NAME);
    match FileMetadata::symlink_metadata(&staging_root) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(StorageError::Io(err)),
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
            return Err(corrupt_storage_state(
                &staging_root,
                "ingest transaction root must be a real directory",
            ));
        }
        Ok(_) => {}
    }
    for entry in fs::read_dir(&staging_root)? {
        let entry = entry?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| corrupt_storage_state(&entry.path(), "non-UTF-8 staging entry"))?;
        if transaction_manifest_id(&name).is_none() {
            return Err(corrupt_storage_state(
                &entry.path(),
                "invalid ingest transaction directory name",
            ));
        }
        remove_transaction_directory(&entry.path())?;
    }
    Ok(())
}
fn recover_gc_transactions(
    root_dir: &Path,
    manifests_dir: &Path,
    live_manifest_ids: &BTreeSet<String>,
) -> Result<(), StorageError> {
    let trash_root = root_dir.join(GC_TRASH_DIR_NAME);
    match FileMetadata::symlink_metadata(&trash_root) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(StorageError::Io(err)),
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
            return Err(corrupt_storage_state(
                &trash_root,
                "GC transaction root must be a real directory",
            ));
        }
        Ok(_) => {}
    }
    for entry in fs::read_dir(&trash_root)? {
        let entry = entry?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| corrupt_storage_state(&entry.path(), "non-UTF-8 GC entry"))?;
        let Some(manifest_id) = transaction_manifest_id(&name) else {
            return Err(corrupt_storage_state(
                &entry.path(),
                "invalid GC transaction directory name",
            ));
        };
        validate_real_directory(&entry.path())?;
        let live_path = manifests_dir.join(manifest_id);
        if live_manifest_ids.contains(manifest_id) {
            match FileMetadata::symlink_metadata(&live_path) {
                Err(err) if err.kind() == io::ErrorKind::NotFound => {
                    rename_and_sync_directories(&entry.path(), &live_path)
                        .map_err(AtomicWriteError::into_storage_error)?;
                }
                Err(err) => return Err(StorageError::Io(err)),
                Ok(_) => {
                    return Err(corrupt_storage_state(
                        &entry.path(),
                        "indexed manifest exists both live and in a GC transaction",
                    ));
                }
            }
        } else {
            remove_transaction_directory(&entry.path())?;
        }
    }
    Ok(())
}
/// Remove what an interrupted repair or publication left beside one manifest's files.
///
/// A leftover beside the chunks would make the exact inventory check of every later repair
/// refuse the manifest. A directory that cannot be used affects only this manifest. The
/// metadata and payload checks that follow decide whether it is refused or quarantined.
fn reclaim_manifest_staging(manifest_dir: &Path) -> Result<(), StorageError> {
    for path in [manifest_dir.to_owned(), manifest_dir.join(CHUNKS_DIR_NAME)] {
        let reclaimed = OwnerDirectory::open(&path)
            .map_err(StorageError::Io)
            .and_then(|directory| reclaim_staging(&directory));
        match reclaimed {
            Ok(()) => {}
            Err(StorageError::Io(error)) if transient_read_error(&error) => {
                return Err(StorageError::Io(error));
            }
            Err(error) => iroha_logger::warn!(
                %error,
                path = %path.display(),
                "cannot reclaim interrupted SoraFS writes of one manifest"
            ),
        }
    }
    Ok(())
}
fn clean_unindexed_manifests(
    manifests_dir: &Path,
    live_manifest_ids: &BTreeSet<String>,
) -> Result<(), StorageError> {
    for entry in fs::read_dir(manifests_dir)? {
        let entry = entry?;
        let manifest_id = entry
            .file_name()
            .into_string()
            .map_err(|_| corrupt_storage_state(&entry.path(), "non-UTF-8 manifest directory"))?;
        if !is_canonical_manifest_id(&manifest_id) {
            return Err(corrupt_storage_state(
                &entry.path(),
                "invalid manifest directory name",
            ));
        }
        validate_real_directory(&entry.path())?;
        if !live_manifest_ids.contains(&manifest_id) {
            remove_transaction_directory(&entry.path())?;
        }
    }
    Ok(())
}
fn read_bounded_regular_file(path: &Path, max_len: u64) -> Result<Vec<u8>, StorageError> {
    let before_open = FileMetadata::symlink_metadata(path)?;
    validate_bounded_file_metadata(path, &before_open, max_len)?;
    let mut file = RetainedFile::open_regular(path)?;
    let opened_metadata = FileMetadata::of(file.file())?;
    validate_bounded_file_metadata(path, &opened_metadata, max_len)?;
    if !metadata_identifies_same_file(&before_open, &opened_metadata) {
        return Err(unstable_artifact(path));
    }
    let length = usize::try_from(opened_metadata.len()).map_err(|_| {
        corrupt_storage_state(path, "artifact length is not representable on this host")
    })?;
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(length)
        .map_err(|_| StorageError::Io(io::ErrorKind::OutOfMemory.into()))?;
    bytes.resize(length, 0);
    file.file_mut().read_exact(&mut bytes)?;
    let mut trailing = [0_u8; 1];
    if file.file_mut().read(&mut trailing)? != 0 {
        return Err(unstable_artifact(path));
    }
    let after_read_file = FileMetadata::of(file.file())?;
    let after_read_path = FileMetadata::symlink_metadata(path)?;
    file.revalidate()?;
    validate_bounded_file_metadata(path, &after_read_path, max_len)?;
    if !metadata_stable_during_read(&opened_metadata, &after_read_file)
        || !metadata_identifies_same_file(&opened_metadata, &after_read_path)
    {
        return Err(unstable_artifact(path));
    }
    Ok(bytes)
}
fn validate_bounded_file_metadata(
    path: &Path,
    metadata: &FileMetadata,
    max_len: u64,
) -> Result<(), StorageError> {
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(corrupt_storage_state(
            path,
            "artifact is not a regular non-symlink file",
        ));
    }
    if metadata.len() > max_len {
        return Err(corrupt_storage_state(
            path,
            format!(
                "artifact length {} exceeds the {} byte safety limit",
                metadata.len(),
                max_len
            ),
        ));
    }
    if metadata.links() != 1 {
        return Err(corrupt_storage_state(
            path,
            format!(
                "artifact must have exactly one hard link, found {}",
                metadata.links()
            ),
        ));
    }
    Ok(())
}
fn validate_manifest_id(
    manifest_id: &str,
    manifest_digest: &[u8; 32],
    path: &Path,
) -> Result<(), StorageError> {
    if manifest_id != hex::encode(manifest_digest) {
        return Err(corrupt_storage_state(
            path,
            "manifest_id must be the lowercase hex encoding of manifest_digest",
        ));
    }
    Ok(())
}
fn validate_logical_file_path(path: &[String], metadata_path: &Path) -> Result<(), StorageError> {
    for component in path {
        if component.is_empty()
            || component == "."
            || component == ".."
            || component.contains('/')
            || component.contains('\\')
            || component.chars().any(char::is_control)
        {
            return Err(corrupt_storage_state(
                metadata_path,
                "logical file path contains a non-portable component",
            ));
        }
    }
    Ok(())
}
fn validate_persisted_manifest(
    entry: &ManifestIndexEntry,
    record: &StoredManifestRecord,
    manifest: &ManifestV1,
    manifest_bytes: &[u8],
    metadata_path: &Path,
    manifest_path: &Path,
    expected_pdp_sample_window: u16,
) -> Result<(), StorageError> {
    validate_manifest_id(&entry.manifest_id, &entry.manifest_digest, metadata_path)?;
    validate_manifest_id(&record.manifest_id, &record.manifest_digest, metadata_path)?;
    if record.manifest_id != entry.manifest_id
        || record.manifest_digest != entry.manifest_digest
        || record.manifest_cid != entry.manifest_cid
        || record.payload_digest != entry.payload_digest
        || record.content_length != entry.content_length
        || record.chunk_profile_handle != entry.chunk_profile_handle
        || record.stored_at_unix_secs != entry.stored_at_unix_secs
        || record.retention_epoch != entry.retention_epoch
        || record.chunk_files.len() != entry.chunk_count as usize
    {
        return Err(corrupt_storage_state(
            metadata_path,
            "manifest metadata does not match its index entry",
        ));
    }
    if manifest.version != MANIFEST_VERSION_V1 {
        return Err(corrupt_storage_state(
            manifest_path,
            format!("unsupported manifest version {}", manifest.version),
        ));
    }
    let canonical_manifest = manifest.encode().map_err(StorageError::Norito)?;
    if canonical_manifest != manifest_bytes {
        return Err(corrupt_storage_state(
            manifest_path,
            "manifest bytes are not the canonical Norito encoding",
        ));
    }
    let digest: [u8; 32] = blake3::hash(manifest_bytes).into();
    if digest != record.manifest_digest
        || manifest.root_cid != record.manifest_cid
        || manifest.content_length != record.content_length
        || canonical_profile_handle(manifest) != record.chunk_profile_handle
    {
        return Err(corrupt_storage_state(
            manifest_path,
            "manifest payload does not match persisted metadata",
        ));
    }
    validate_persisted_retention(entry, record, manifest, metadata_path)?;
    if record.files.is_empty() {
        return Err(corrupt_storage_state(
            metadata_path,
            "manifest file layout must not be empty",
        ));
    }
    let mut file_offset = 0_u64;
    let mut previous_path: Option<&[String]> = None;
    for file in &record.files {
        validate_logical_file_path(&file.path, metadata_path)?;
        if let Some(previous) = previous_path {
            if previous >= file.path.as_slice() {
                return Err(corrupt_storage_state(
                    metadata_path,
                    "manifest file paths are duplicated or not strictly ordered",
                ));
            }
            if file.path.starts_with(previous) {
                return Err(corrupt_storage_state(
                    metadata_path,
                    "manifest file path descends from another logical file",
                ));
            }
        }
        previous_path = Some(&file.path);
        if record.files.len() > 1 && file.path.is_empty() {
            return Err(corrupt_storage_state(
                metadata_path,
                "only a single-file manifest may use an empty logical path",
            ));
        }
        if file.offset != file_offset {
            return Err(corrupt_storage_state(
                metadata_path,
                "manifest file layout offsets are not contiguous",
            ));
        }
        file_offset = file_offset.checked_add(file.size).ok_or_else(|| {
            corrupt_storage_state(metadata_path, "manifest file layout length overflow")
        })?;
        let chunk_end = u64::from(file.first_chunk) + u64::from(file.chunk_count);
        if chunk_end > record.chunk_files.len() as u64 {
            return Err(corrupt_storage_state(
                metadata_path,
                "manifest file layout references chunks outside the manifest",
            ));
        }
        let first_chunk = usize::try_from(file.first_chunk).map_err(|_| {
            corrupt_storage_state(metadata_path, "file first_chunk is not representable")
        })?;
        let chunk_count = usize::try_from(file.chunk_count).map_err(|_| {
            corrupt_storage_state(metadata_path, "file chunk_count is not representable")
        })?;
        if file.size == 0 {
            if chunk_count != 0 {
                return Err(corrupt_storage_state(
                    metadata_path,
                    "empty logical files must not reference chunks",
                ));
            }
        } else {
            if chunk_count == 0 {
                return Err(corrupt_storage_state(
                    metadata_path,
                    "non-empty logical files must reference chunks",
                ));
            }
            let first = &record.chunk_files[first_chunk];
            let last = &record.chunk_files[first_chunk + chunk_count - 1];
            let file_end = file.offset.checked_add(file.size).ok_or_else(|| {
                corrupt_storage_state(metadata_path, "logical file range overflow")
            })?;
            let chunk_end = last
                .offset
                .checked_add(u64::from(last.length))
                .ok_or_else(|| {
                    corrupt_storage_state(metadata_path, "logical file chunk range overflow")
                })?;
            if first.offset != file.offset || chunk_end != file_end {
                return Err(corrupt_storage_state(
                    metadata_path,
                    "logical file range does not align with its chunk range",
                ));
            }
        }
    }
    if file_offset != record.content_length {
        return Err(corrupt_storage_state(
            metadata_path,
            "manifest file layout length does not match content_length",
        ));
    }
    let mut chunk_offset = 0_u64;
    for (index, chunk) in record.chunk_files.iter().enumerate() {
        let expected_name = format!("chunk_{index:05}.bin");
        if chunk.file_name != expected_name {
            return Err(corrupt_storage_state(
                metadata_path,
                format!("chunk #{index} has noncanonical file name"),
            ));
        }
        if chunk.offset != chunk_offset {
            return Err(corrupt_storage_state(
                metadata_path,
                format!("chunk #{index} has a noncontiguous offset"),
            ));
        }
        chunk_offset = chunk_offset
            .checked_add(u64::from(chunk.length))
            .ok_or_else(|| corrupt_storage_state(metadata_path, "chunk length overflow"))?;
    }
    if chunk_offset != record.content_length {
        return Err(corrupt_storage_state(
            metadata_path,
            "chunk lengths do not match content_length",
        ));
    }
    validate_persisted_por(entry, record, manifest, metadata_path)?;
    validate_persisted_pdp(
        entry,
        record,
        manifest,
        metadata_path,
        expected_pdp_sample_window,
    )?;
    Ok(())
}
fn validate_persisted_retention(
    entry: &ManifestIndexEntry,
    record: &StoredManifestRecord,
    manifest: &ManifestV1,
    metadata_path: &Path,
) -> Result<(), StorageError> {
    let entry_source = entry.retention_source.as_ref().ok_or_else(|| {
        corrupt_storage_state(
            metadata_path,
            "storage index is missing canonical retention source metadata",
        )
    })?;
    let record_source = record.retention_source.as_ref().ok_or_else(|| {
        corrupt_storage_state(
            metadata_path,
            "manifest record is missing canonical retention source metadata",
        )
    })?;
    entry_source.validate().map_err(|error| {
        corrupt_storage_state(
            metadata_path,
            format!("storage index retention source is invalid: {error}"),
        )
    })?;
    record_source.validate().map_err(|error| {
        corrupt_storage_state(
            metadata_path,
            format!("manifest record retention source is invalid: {error}"),
        )
    })?;
    if entry_source != record_source {
        return Err(corrupt_storage_state(
            metadata_path,
            "manifest retention source does not match its storage index entry",
        ));
    }
    if record.retention_epoch != record_source.effective_epoch() {
        return Err(corrupt_storage_state(
            metadata_path,
            "retention epoch does not match the canonical retention source",
        ));
    }
    let expected = RetentionSourceV1::from_manifest(manifest).map_err(|error| {
        corrupt_storage_state(
            metadata_path,
            format!("manifest retention metadata is invalid: {error}"),
        )
    })?;
    if record_source != &expected {
        return Err(corrupt_storage_state(
            metadata_path,
            "persisted retention source does not match the canonical manifest policy",
        ));
    }
    Ok(())
}
fn validate_persisted_por(
    entry: &ManifestIndexEntry,
    record: &StoredManifestRecord,
    manifest: &ManifestV1,
    metadata_path: &Path,
) -> Result<(), StorageError> {
    let commitment = &record.por_commitment;
    if commitment.version != POR_COMMITMENT_VERSION_V1 {
        return Err(corrupt_storage_state(
            metadata_path,
            format!("unsupported PoR commitment version {}", commitment.version),
        ));
    }
    let digest = commitment.digest().map_err(|error| {
        corrupt_storage_state(
            metadata_path,
            format!("failed to digest PoR commitment: {error}"),
        )
    })?;
    if digest != entry.por_commitment_digest {
        return Err(corrupt_storage_state(
            metadata_path,
            "PoR commitment digest does not match the storage index",
        ));
    }
    if commitment.root != manifest.por_root {
        return Err(corrupt_storage_state(
            metadata_path,
            "persisted PoR root does not match the canonical manifest commitment",
        ));
    }
    if commitment.payload_len != record.content_length
        || usize::try_from(commitment.chunk_count).ok() != Some(record.chunk_files.len())
        || commitment.chunks.len() != record.chunk_files.len()
    {
        return Err(corrupt_storage_state(
            metadata_path,
            "PoR commitment geometry does not match manifest chunks",
        ));
    }
    if record.content_length == 0
        && (commitment.chunk_count != 0
            || commitment.segment_count != 0
            || commitment.leaf_count != 0)
    {
        return Err(corrupt_storage_state(
            metadata_path,
            "empty payload has non-empty PoR commitment geometry",
        ));
    }
    let mut segment_count = 0_u64;
    let mut leaf_count = 0_u64;
    for (index, (por_chunk, chunk)) in commitment
        .chunks
        .iter()
        .zip(&record.chunk_files)
        .enumerate()
    {
        if usize::try_from(por_chunk.chunk_index).ok() != Some(index)
            || por_chunk.offset != chunk.offset
            || por_chunk.length != chunk.length
            || por_chunk.chunk_digest != chunk.digest
            || (chunk.length != 0 && (por_chunk.segment_count == 0 || por_chunk.leaf_count == 0))
        {
            return Err(corrupt_storage_state(
                metadata_path,
                format!("PoR chunk commitment #{index} does not match chunk metadata"),
            ));
        }
        segment_count = segment_count
            .checked_add(u64::from(por_chunk.segment_count))
            .ok_or_else(|| corrupt_storage_state(metadata_path, "PoR segment count overflow"))?;
        leaf_count = leaf_count
            .checked_add(u64::from(por_chunk.leaf_count))
            .ok_or_else(|| corrupt_storage_state(metadata_path, "PoR leaf count overflow"))?;
    }
    if segment_count != commitment.segment_count || leaf_count != commitment.leaf_count {
        return Err(corrupt_storage_state(
            metadata_path,
            "PoR commitment aggregate geometry does not match its chunks",
        ));
    }
    Ok(())
}
fn validate_persisted_pdp(
    entry: &ManifestIndexEntry,
    record: &StoredManifestRecord,
    manifest: &ManifestV1,
    metadata_path: &Path,
    expected_sample_window: u16,
) -> Result<(), StorageError> {
    match (&record.pdp_commitment, entry.pdp_commitment_digest) {
        (None, None) => {
            if record.content_length == 0 {
                Ok(())
            } else {
                Err(corrupt_storage_state(
                    metadata_path,
                    "non-empty payload is missing its PDP commitment",
                ))
            }
        }
        (Some(_), _) if record.content_length == 0 => Err(corrupt_storage_state(
            metadata_path,
            "empty payload must not contain a PDP commitment",
        )),
        (None, Some(_)) => {
            let message = if record.content_length == 0 {
                "empty payload index contains an orphan PDP commitment digest"
            } else {
                "non-empty payload is missing its PDP commitment"
            };
            Err(corrupt_storage_state(metadata_path, message))
        }
        (Some(commitment), expected_digest) => {
            commitment.validate().map_err(|error| {
                corrupt_storage_state(metadata_path, format!("invalid PDP commitment: {error}"))
            })?;
            let actual_digest = commitment.commitment_digest().map_err(|error| {
                corrupt_storage_state(
                    metadata_path,
                    format!("failed to digest PDP commitment: {error}"),
                )
            })?;
            if expected_digest != Some(actual_digest) {
                return Err(corrupt_storage_state(
                    metadata_path,
                    "PDP commitment digest does not match the storage index",
                ));
            }
            if commitment.manifest_digest != record.manifest_digest
                || commitment.payload_len != record.content_length
                || commitment.chunk_profile != manifest.chunking
                || commitment.sample_window != expected_sample_window
                || commitment.sealed_at != record.stored_at_unix_secs
            {
                return Err(corrupt_storage_state(
                    metadata_path,
                    "PDP commitment binding, geometry, profile, sample window, or seal time mismatched",
                ));
            }
            Ok(())
        }
    }
}
fn pdp_tree_memory_for_payload(payload_len: u64) -> Result<u64, StorageError> {
    if payload_len == 0 {
        return Ok(0);
    }
    let bytes = estimated_pdp_heap_bytes(payload_len)?;
    u64::try_from(bytes).map_err(|_| StorageError::PdpTree(PdpMerkleTreeError::GeometryOverflow))
}
fn chunk_profile_from_manifest(manifest: &ManifestV1) -> Result<ChunkProfile, StorageError> {
    let profile = &manifest.chunking;
    Ok(ChunkProfile {
        min_size: usize::try_from(profile.min_size)
            .map_err(|_| StorageError::ChunkProfileMismatch)?,
        target_size: usize::try_from(profile.target_size)
            .map_err(|_| StorageError::ChunkProfileMismatch)?,
        max_size: usize::try_from(profile.max_size)
            .map_err(|_| StorageError::ChunkProfileMismatch)?,
        break_mask: u64::from(profile.break_mask),
    })
}
fn rebuild_runtime_trees(
    manifest: &StoredManifest,
    profile: ChunkProfile,
) -> Result<(Arc<PorMerkleTree>, Option<Arc<PdpMerkleTreeV1>>), StorageError> {
    let plan = manifest.try_to_car_plan(profile)?;
    let heap_limit = plan
        .validate()
        .map_err(ChunkStoreError::from)?
        .estimated_ingest_heap_bytes()
        .max(1);
    let mut chunk_store = ChunkStore::with_profile_and_heap_limit(profile, heap_limit)?;
    let mut source = ManifestPayload::new(manifest);
    chunk_store
        .ingest_plan_source(&plan, &mut source)
        .map_err(|error| {
            if matches!(error, ChunkStoreError::PayloadDigestMismatch) {
                // Each chunk already matched the authenticated plan. A different full-payload
                // digest therefore corrupts the persisted metadata, not the repairable bytes.
                corrupt_storage_state(
                    manifest.manifest_path(),
                    "persisted payload digest mismatch",
                )
            } else {
                StorageError::from(error)
            }
        })?;
    let por_tree = Arc::new(chunk_store.take_por_tree());
    let pdp_tree = chunk_store.take_pdp_tree().map(Arc::new);
    Ok((por_tree, pdp_tree))
}
include!("store_payload_recovery.rs");
include!("store_publisher_source.rs");
fn validate_rebuilt_por(
    commitment: &StoredPorCommitmentV1,
    tree: &PorMerkleTree,
    metadata_path: &Path,
) -> Result<(), StorageError> {
    let rebuilt = StoredPorCommitmentV1::from_tree(tree).map_err(|error| {
        corrupt_storage_state(
            metadata_path,
            format!("rebuilt PoR commitment is invalid: {error}"),
        )
    })?;
    if rebuilt != *commitment {
        return Err(corrupt_storage_state(
            metadata_path,
            "PoR root or geometry differs from the tree rebuilt from chunk bytes",
        ));
    }
    Ok(())
}
fn validate_rebuilt_pdp(
    commitment: Option<&PdpCommitmentV1>,
    tree: Option<&PdpMerkleTreeV1>,
    metadata_path: &Path,
) -> Result<(), StorageError> {
    match (commitment, tree) {
        (None, None) => Ok(()),
        (None, Some(_)) => Err(corrupt_storage_state(
            metadata_path,
            "rebuilt a PDP tree for metadata without a commitment",
        )),
        (Some(_), None) => Err(corrupt_storage_state(
            metadata_path,
            "failed to rebuild the persisted PDP commitment tree",
        )),
        (Some(commitment), Some(tree)) => {
            let rebuilt = PdpCommitmentV1::from_tree(
                tree,
                commitment.manifest_digest,
                try_clone_chunking_profile(&commitment.chunk_profile)?,
                commitment.sample_window,
                commitment.sealed_at,
            )
            .map_err(|error| {
                corrupt_storage_state(
                    metadata_path,
                    format!("rebuilt PDP commitment is invalid: {error}"),
                )
            })?;
            if rebuilt != *commitment {
                return Err(corrupt_storage_state(
                    metadata_path,
                    "PDP roots or geometry differ from the tree rebuilt from chunk bytes",
                ));
            }
            Ok(())
        }
    }
}
impl StorageBackend {
    /// Create a new storage backend rooted at the directory described by `config`.
    pub fn new(config: StorageConfig) -> Result<Self, StorageError> {
        if config.pdp_sample_window() == 0
            || usize::from(config.pdp_sample_window()) > PDP_MAX_SEGMENT_SAMPLES_V1
        {
            return Err(StorageError::InvalidPdpSampleWindow {
                found: config.pdp_sample_window(),
                maximum: PDP_MAX_SEGMENT_SAMPLES_V1,
            });
        }
        if config.pdp_tree_memory_limit_bytes().0 == 0 {
            return Err(StorageError::PdpTreeMemoryExceeded {
                required: 1,
                available: 0,
            });
        }
        let root_dir = try_clone_path_buf(config.data_dir(), "storage root directory")?;
        let manifests_dir = root_dir.join(MANIFEST_DIR_NAME);
        let index_dir = root_dir.join(INDEX_DIR_NAME);
        validate_atomic_output_path(&root_dir.join(".sorafs-root-probe"))?;
        let root_owner = OwnerDirectory::open_or_create(&root_dir)?;
        validate_atomic_output_path(&root_dir.join(".sorafs-root-probe"))?;
        let lock_file = acquire_storage_lock(&root_dir)?;
        root_owner.ensure_child(MANIFEST_DIR_NAME)?;
        validate_real_directory(&manifests_dir)?;
        let index_owner = root_owner.ensure_child(INDEX_DIR_NAME)?;
        validate_real_directory(&index_dir)?;
        reclaim_staging(&root_owner)?;
        reclaim_staging(&index_owner)?;
        // One object of that size may be impossible while the capacity is still valid, so an
        // estimate that does not fit only counts as too much memory.
        let full_pdp_tree_bytes =
            pdp_tree_memory_for_payload(config.max_capacity_bytes().0).unwrap_or(u64::MAX);
        if full_pdp_tree_bytes > config.pdp_tree_memory_limit_bytes().0 {
            iroha_logger::warn!(
                required = full_pdp_tree_bytes,
                configured = config.pdp_tree_memory_limit_bytes().0,
                "sorafs.storage.pdp_tree_memory_limit_bytes fills before max_capacity_bytes"
            );
        }
        let mut inventory = Inventory::open(index_dir.clone(), config.max_pins())?;
        inventory.require_files_of_payloads(&[
            manifests_dir.clone(),
            root_dir.join(GC_TRASH_DIR_NAME),
        ])?;
        let mut indexed_manifest_ids = BTreeSet::new();
        for entry in inventory.entries() {
            indexed_manifest_ids.insert(try_clone_text(&entry.manifest_id, "indexed manifest id")?);
        }
        recover_gc_transactions(&root_dir, &manifests_dir, &indexed_manifest_ids)?;
        clean_unindexed_manifests(&manifests_dir, &indexed_manifest_ids)?;
        clean_stale_ingest_transactions(&root_dir)?;
        let mut total_bytes = 0_u64;
        let mut pdp_tree_bytes = 0_u64;
        let mut manifests = BTreeMap::new();
        let mut access_counter = 0u64;
        for entry in inventory.entries_mut() {
            let manifest_dir = manifests_dir.join(&entry.manifest_id);
            reclaim_manifest_staging(&manifest_dir)?;
            let metadata_path = manifest_dir.join(METADATA_FILE_NAME);
            let manifest_path = manifest_dir.join(MANIFEST_FILE_NAME);
            let metadata_bytes =
                read_bounded_regular_file(&metadata_path, MAX_MANIFEST_METADATA_BYTES)?;
            let mut record: StoredManifestRecord = norito::decode_canonical_with_limits(
                &metadata_bytes,
                storage_decode_limits(MAX_MANIFEST_METADATA_BYTES),
            )
            .map_err(|error| {
                corrupt_storage_state(&metadata_path, format!("invalid canonical frame: {error}"))
            })?;
            let manifest_bytes = read_bounded_regular_file(&manifest_path, MAX_MANIFEST_BYTES)?;
            let manifest: ManifestV1 = norito::decode_from_bytes_with_limits(
                &manifest_bytes,
                storage_decode_limits(MAX_MANIFEST_BYTES),
            )?;
            validate_persisted_manifest(
                entry,
                &record,
                &manifest,
                &manifest_bytes,
                &metadata_path,
                &manifest_path,
                config.pdp_sample_window(),
            )?;
            let last_access = record.last_access.max(entry.last_access);
            record.last_access = last_access;
            entry.last_access = last_access;
            access_counter = access_counter.max(last_access);
            let candidate_pdp_bytes = pdp_tree_memory_for_payload(record.content_length)?;
            let available_pdp_bytes = config
                .pdp_tree_memory_limit_bytes()
                .0
                .saturating_sub(pdp_tree_bytes);
            if candidate_pdp_bytes > available_pdp_bytes {
                return Err(StorageError::PdpTreeMemoryExceeded {
                    required: candidate_pdp_bytes,
                    available: available_pdp_bytes,
                });
            }
            let io_lock = Arc::new(RwLock::new(()));
            let mut stored_manifest = StoredManifest::from_record(
                record,
                manifest_path,
                io_lock,
                ManifestRuntimeProofs {
                    payload_available: false,
                    por_commitment_digest: Some(entry.por_commitment_digest),
                    por_tree: Arc::new(PorMerkleTree::empty()),
                    pdp_commitment_digest: entry.pdp_commitment_digest,
                    pdp_tree: None,
                    pdp_tree_memory_bytes: 0,
                },
            )?;
            let profile = chunk_profile_from_manifest(&manifest)?;
            let plan = stored_manifest.try_to_car_plan(profile)?;
            plan.verify_manifest_metadata(&manifest).map_err(|error| {
                corrupt_storage_state(
                    &metadata_path,
                    format!("manifest plan identity mismatch: {error}"),
                )
            })?;
            match rebuild_verified_runtime_trees(&stored_manifest, profile) {
                Ok((rebuilt_por, rebuilt_pdp)) => {
                    stored_manifest.por_tree = rebuilt_por;
                    stored_manifest.pdp_tree = rebuilt_pdp;
                    stored_manifest
                        .payload_available
                        .store(true, Ordering::Release);
                }
                // Startup refuses a transient host failure instead of withdrawing a
                // payload that may be intact.
                Err(StorageError::ChunkStore(error)) if chunk_damaged(&error) => {
                    iroha_logger::warn!(
                        manifest_id = %stored_manifest.manifest_id(),
                        %error,
                        "retaining unavailable SoraFS payload for finalized native repair"
                    );
                }
                Err(error) => return Err(error),
            }
            stored_manifest.pdp_tree_memory_bytes = candidate_pdp_bytes;
            total_bytes = total_bytes
                .checked_add(stored_manifest.content_length)
                .ok_or_else(|| corrupt_storage_state(&index_dir, "total byte count overflow"))?;
            pdp_tree_bytes = pdp_tree_bytes
                .checked_add(candidate_pdp_bytes)
                .ok_or_else(|| {
                    corrupt_storage_state(&index_dir, "PDP tree byte accounting overflow")
                })?;
            manifests.insert(
                try_clone_text(&entry.manifest_id, "runtime manifest map key")?,
                Arc::new(stored_manifest),
            );
        }
        let manifest_cids = ManifestCidIndex::rebuild(&manifests)?;
        let max_capacity = config.max_capacity_bytes().0;
        if total_bytes > max_capacity {
            return Err(StorageError::CapacityExceeded {
                required: total_bytes,
                available: max_capacity,
            });
        }
        let state = StorageState {
            inventory,
            manifests,
            manifest_cids,
            total_bytes,
            reserved_bytes: 0,
            pdp_tree_bytes,
            reserved_pdp_tree_bytes: 0,
            inflight_manifests: BTreeSet::new(),
        };
        let backend = Self {
            config,
            root_dir,
            manifests_dir,
            index_dir,
            _lock_file: lock_file,
            access_counter: AtomicU64::new(access_counter),
            durability_healthy: AtomicBool::new(true),
            durability_failure: Mutex::new(None),
            retiring_manifests: Mutex::new(BTreeSet::new()),
            unpurged: Mutex::new(BTreeMap::new()),
            publisher_sources: Mutex::new(PublisherSourceCacheV1::default()),
            #[cfg(test)]
            free_space: Mutex::new(None),
            commits: Mutex::new(()),
            state: RwLock::new(state),
        };
        // Garbage collection is optional and an idle provider admits no new publisher, so a
        // restart also frees the staging of assignments that ended meanwhile.
        if let Err(error) = backend.reclaim_expired_publisher_sources(crate::unix_now_secs()) {
            iroha_logger::warn!(%error, "cannot reclaim expired publisher staging at startup");
        }
        Ok(backend)
    }
    /// Free space on the storage volume that this process may use.
    fn free_disk_bytes(&self) -> Result<u64, StorageError> {
        #[cfg(test)]
        if let Some(bytes) = *self.free_space.lock().expect("test free space") {
            return Ok(bytes);
        }
        Ok(self._lock_file.directory.available_bytes()?)
    }
    /// Returns the number of stored manifests.
    #[must_use]
    pub fn manifest_count(&self) -> usize {
        self.state
            .read()
            .expect("storage state poisoned")
            .manifests
            .len()
    }
    /// Returns the total number of bytes currently stored.
    #[must_use]
    pub fn total_bytes(&self) -> u64 {
        self.state
            .read()
            .expect("storage state poisoned")
            .total_bytes
    }
    /// Aggregate bytes retained by canonical runtime PDP node slabs.
    #[must_use]
    pub fn pdp_tree_memory_bytes(&self) -> u64 {
        self.state
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .pdp_tree_bytes
    }
    /// Bytes currently reserved by in-flight PDP tree builds.
    #[must_use]
    pub fn reserved_pdp_tree_memory_bytes(&self) -> u64 {
        self.state
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .reserved_pdp_tree_bytes
    }
    /// Returns the remaining capacity (in bytes) under the configured quota.
    #[must_use]
    pub fn available_capacity(&self) -> u64 {
        let max_capacity = self.config.max_capacity_bytes().0;
        self.state
            .read()
            .expect("storage state poisoned")
            .available_capacity(max_capacity)
    }
    pub(crate) fn ensure_durability_healthy(&self) -> Result<(), StorageError> {
        if self.durability_healthy.load(Ordering::Acquire) {
            self._lock_file.revalidate()?;
            return Ok(());
        }
        let reason = self
            .durability_failure
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
            .unwrap_or_else(|| "unknown durability failure".to_owned());
        Err(StorageError::DurabilityPoisoned { reason })
    }
    fn fail_stop_durability(&self, error: &AtomicWriteError) {
        let reason = error.to_string();
        let mut failure = self
            .durability_failure
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if failure.is_none() {
            *failure = Some(reason);
        }
        self.durability_healthy.store(false, Ordering::Release);
    }
    /// Exclude every other inventory change until the guard drops.
    fn begin_commit(&self) -> Result<MutexGuard<'_, ()>, StorageError> {
        let guard = self
            .commits
            .lock()
            .map_err(|_| StorageError::DurabilityPoisoned {
                reason: "an earlier storage commit panicked".to_owned(),
            })?;
        self.ensure_durability_healthy()?;
        Ok(guard)
    }
    fn begin_manifest_retirement(
        &self,
        manifest_id: &str,
    ) -> Result<ManifestRetirementIntent<'_>, StorageError> {
        let state = self.state.read().expect("storage state poisoned");
        let retirement_pending = state
            .manifests
            .get(manifest_id)
            .map(|manifest| Arc::clone(&manifest.retirement_pending))
            .ok_or_else(|| StorageError::ManifestNotFound {
                manifest_id: manifest_id.to_owned(),
            })?;
        let mut retiring = self
            .retiring_manifests
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !retiring.insert(manifest_id.to_owned()) {
            return Err(StorageError::ManifestRetirementInProgress {
                manifest_id: manifest_id.to_owned(),
            });
        }
        retirement_pending.store(true, Ordering::Release);
        drop(retiring);
        drop(state);
        Ok(ManifestRetirementIntent {
            backend: self,
            manifest_id: manifest_id.to_owned(),
            retirement_pending,
        })
    }
    fn manifest_retirement_pending(&self, manifest_id: &str) -> bool {
        self.retiring_manifests
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(manifest_id)
    }
    /// Returns the root directory where manifests are stored.
    #[must_use]
    pub fn root_dir(&self) -> &Path {
        self.root_dir.as_path()
    }
    /// Limits and provider posture of this open store, including its live ingest budget.
    pub(crate) fn storage_config(&self) -> &StorageConfig {
        &self.config
    }
    /// Returns shared handles to all stored manifest descriptors, ordered by manifest identifier.
    ///
    /// Stored descriptors are immutable: every metadata update installs a new descriptor. A
    /// handle is therefore the same snapshot a deep copy would give, at the cost of one pointer
    /// per manifest instead of copying every file and chunk record in the store.
    #[must_use]
    pub fn manifests(&self) -> Vec<Arc<StoredManifest>> {
        self.state
            .read()
            .expect("storage state poisoned")
            .manifests
            .values()
            .cloned()
            .collect()
    }
    /// Returns how many manifests are stored and how many the on-disk index names, at one time.
    #[must_use]
    pub(crate) fn manifest_and_index_counts(&self) -> (usize, usize) {
        let state = self.state.read().expect("storage state poisoned");
        (state.manifests.len(), state.inventory.entries().count())
    }
    /// Count the stored references to each distinct chunk digest, ordered by digest.
    ///
    /// Every manifest keeps its own chunk files, so no deletion depends on these counts.
    /// Reconciliation derives them from the manifests instead of having every commit
    /// maintain them.
    pub(crate) fn chunk_refcount_snapshot(&self) -> Result<Vec<ChunkRefcountEntry>, StorageError> {
        let manifests = self.manifests();
        let total = manifests
            .iter()
            .map(|manifest| manifest.chunk_files.len())
            .sum();
        let mut digests = Vec::new();
        digests
            .try_reserve_exact(total)
            .map_err(|_| refcount_allocation_failed("chunk reference count batch", total))?;
        for manifest in &manifests {
            digests.extend(manifest.chunk_files.iter().map(|chunk| chunk.digest));
        }
        counted_refcounts(digests, &self.index_dir)
    }
    /// Returns the total GC counters tracked in the index.
    #[must_use]
    pub(crate) fn gc_counters(&self) -> (u64, u64) {
        let state = self.state.read().expect("storage state poisoned");
        state.inventory.gc_totals()
    }
    /// Evict a stored manifest and reclaim its payload bytes.
    pub fn evict_manifest(&self, manifest_id: &str) -> Result<u64, StorageError> {
        self.ensure_durability_healthy()?;
        let _retirement_intent = self.begin_manifest_retirement(manifest_id)?;
        loop {
            let commit = self.begin_commit()?;
            let state = self.state.read().expect("storage state poisoned");
            let stored = state
                .manifests
                .get(manifest_id)
                .map(Arc::clone)
                .ok_or_else(|| StorageError::ManifestNotFound {
                    manifest_id: manifest_id.to_owned(),
                })?;
            let io_lock = Arc::clone(&stored.io_lock);
            let _io_guard = match io_lock.try_write() {
                Ok(guard) => guard,
                Err(std::sync::TryLockError::Poisoned(error)) => error.into_inner(),
                Err(std::sync::TryLockError::WouldBlock) => {
                    // Never wait for a callback-scoped payload reader while holding a lock it
                    // may need: the callback can inspect storage or publish a repair.
                    drop(state);
                    drop(commit);
                    #[cfg(test)]
                    notify_manifest_io_write_wait_for_test(manifest_id);
                    drop(
                        io_lock
                            .write()
                            .unwrap_or_else(std::sync::PoisonError::into_inner),
                    );
                    continue;
                }
            };
            let manifest_dir = stored
                .manifest_path()
                .parent()
                .ok_or_else(|| {
                    corrupt_storage_state(stored.manifest_path(), "manifest path has no parent")
                })?
                .to_path_buf();
            let cid_removal = state.manifest_cids.removal_position(&stored)?;
            let mut change = state.inventory.change(manifest_id)?;
            change.remove(manifest_id, stored.content_length())?;
            let new_total_bytes = state
                .total_bytes
                .checked_sub(stored.content_length())
                .ok_or_else(|| {
                    corrupt_storage_state(
                        change.path(),
                        "manifest content length exceeds accounted storage bytes",
                    )
                })?;
            let new_pdp_tree_bytes = state
                .pdp_tree_bytes
                .checked_sub(stored.pdp_tree_memory_bytes)
                .ok_or_else(|| {
                    corrupt_storage_state(
                        change.path(),
                        "evicted manifest exceeds accounted PDP tree bytes",
                    )
                })?;
            drop(state);
            let index_bytes = change.encode()?;
            let trash_path = self.gc_trash_path(manifest_id);
            let trash_root = trash_path.parent().ok_or_else(|| {
                corrupt_storage_state(&trash_path, "GC transaction path has no parent")
            })?;
            validate_atomic_output_path(&trash_root.join(".sorafs-gc-root-probe"))?;
            let _trash_owner = OwnerDirectory::open_or_create(trash_root)?;
            match FileMetadata::symlink_metadata(&trash_path) {
                Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                Err(err) => return Err(StorageError::Io(err)),
                Ok(_) => {
                    return Err(corrupt_storage_state(
                        &trash_path,
                        "GC transaction path already exists",
                    ));
                }
            }
            let moved_original = match rename_and_sync_directories(&manifest_dir, &trash_path) {
                Ok(original) => original,
                Err(error @ AtomicWriteError::DurabilityUncertain { .. }) => {
                    self.fail_stop_durability(&error);
                    return Err(error.into_storage_error());
                }
                Err(error) => return Err(error.into_storage_error()),
            };
            let durability_error = match write_atomic_classified(change.path(), &index_bytes) {
                Ok(()) => None,
                Err(error @ AtomicWriteError::DurabilityUncertain { .. }) => Some(error),
                Err(AtomicWriteError::BeforeCommit(primary)) => {
                    let rollback = moved_original.rollback();
                    return match rollback {
                        Ok(_) => Err(StorageError::Io(primary)),
                        Err(rollback) => {
                            let error = AtomicWriteError::DurabilityUncertain {
                                path: manifest_dir,
                                source: io::Error::other(format!(
                                    "failed to persist GC index ({primary}); rollback also failed: {rollback}"
                                )),
                            };
                            self.fail_stop_durability(&error);
                            Err(error.into_storage_error())
                        }
                    };
                }
            };
            let mut state = self.state.write().expect("storage state poisoned");
            state.total_bytes = new_total_bytes;
            state.inventory.install(change);
            state.pdp_tree_bytes = new_pdp_tree_bytes;
            state.manifests.remove(manifest_id);
            state.manifest_cids.remove(cid_removal);
            drop(state);
            if let Some(error) = durability_error {
                self.fail_stop_durability(&error);
                return Err(error.into_storage_error());
            }
            drop(commit);
            let purged = moved_original.remove();
            let mut unpurged = self
                .unpurged
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            // Whatever made an earlier deletion fail may be over by now.
            unpurged.retain(|_, path| purge_evicted_payload(path).is_err());
            if let Err(err) = purged {
                iroha_logger::warn!(
                    %err,
                    manifest_id = %manifest_id,
                    path = %trash_path.display(),
                    "failed to purge GC trash directory; the next eviction tries again"
                );
                unpurged.insert(manifest_id.to_owned(), trash_path);
            }
            return Ok(stored.content_length());
        }
    }
    /// Delete what an earlier eviction of `manifest_id` could not delete.
    ///
    /// Startup cannot tell which copy of a manifest is the good one if it is stored and in the
    /// trash at once, so the old copy must be gone before the manifest is stored again.
    fn purge_evicted_copy(&self, manifest_id: &str) -> Result<(), StorageError> {
        let mut unpurged = self
            .unpurged
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(path) = unpurged.get(manifest_id) {
            purge_evicted_payload(path)?;
            unpurged.remove(manifest_id);
        }
        Ok(())
    }
    /// Persist stripe layout and chunk roles for an existing manifest.
    #[cfg(test)]
    pub fn attach_stripe_layout(
        &self,
        manifest_id: &str,
        stripe_layout: DaStripeLayout,
        chunk_roles: Vec<ChunkRoleMetadata>,
    ) -> Result<(), StorageError> {
        self.ensure_durability_healthy()?;
        if self.manifest_retirement_pending(manifest_id) {
            return Err(StorageError::ManifestRetirementInProgress {
                manifest_id: manifest_id.to_owned(),
            });
        }
        loop {
            let mut state = self.state.write().expect("storage state poisoned");
            if self.manifest_retirement_pending(manifest_id) {
                return Err(StorageError::ManifestRetirementInProgress {
                    manifest_id: manifest_id.to_owned(),
                });
            }
            self.ensure_durability_healthy()?;
            let manifest = state.manifests.get_mut(manifest_id).ok_or_else(|| {
                StorageError::ManifestNotFound {
                    manifest_id: manifest_id.to_owned(),
                }
            })?;
            let io_lock = Arc::clone(&manifest.io_lock);
            let _io_guard = match io_lock.try_write() {
                Ok(guard) => guard,
                Err(std::sync::TryLockError::Poisoned(error)) => error.into_inner(),
                Err(std::sync::TryLockError::WouldBlock) => {
                    drop(state);
                    drop(
                        io_lock
                            .write()
                            .unwrap_or_else(std::sync::PoisonError::into_inner),
                    );
                    continue;
                }
            };
            self.ensure_durability_healthy()?;
            let expected = manifest.chunk_files.len();
            if chunk_roles.len() != expected {
                return Err(StorageError::ChunkRoleLengthMismatch {
                    expected,
                    actual: chunk_roles.len(),
                });
            }
            let mut updated = manifest.try_clone_runtime()?;
            updated.stripe_layout = Some(stripe_layout);
            for (chunk, role) in updated.chunk_files.iter_mut().zip(chunk_roles.iter()) {
                chunk.role = Some(role.role);
                chunk.group_id = Some(role.group_id);
            }
            let record = updated.to_record()?;
            let metadata_path = updated
                .manifest_path
                .parent()
                .ok_or_else(|| {
                    corrupt_storage_state(&updated.manifest_path, "manifest path has no parent")
                })?
                .join(METADATA_FILE_NAME);
            let metadata_bytes = norito::encode_canonical(&record)?;
            ensure_persistent_artifact_size(
                "manifest metadata",
                &metadata_bytes,
                MAX_MANIFEST_METADATA_BYTES,
            )?;
            let durability_error = match write_atomic_classified(&metadata_path, &metadata_bytes) {
                Ok(()) => None,
                Err(error @ AtomicWriteError::DurabilityUncertain { .. }) => Some(error),
                Err(AtomicWriteError::BeforeCommit(source)) => {
                    return Err(StorageError::Io(source));
                }
            };
            *manifest = Arc::new(updated);
            if let Some(error) = durability_error {
                self.fail_stop_durability(&error);
                return Err(error.into_storage_error());
            }
            return Ok(());
        }
    }
    /// Persist updated file-layout and optional stripe metadata for an existing manifest.
    ///
    /// The complete file layout must reproduce the existing manifest's root CID. Changing paths
    /// or converting a raw blob into a site requires a new canonical manifest identity.
    pub fn attach_plan_metadata(
        &self,
        manifest_id: &str,
        plan: &CarBuildPlan,
        stripe_layout: Option<DaStripeLayout>,
        chunk_roles: Option<Vec<ChunkRoleMetadata>>,
    ) -> Result<(), StorageError> {
        self.ensure_durability_healthy()?;
        if self.manifest_retirement_pending(manifest_id) {
            return Err(StorageError::ManifestRetirementInProgress {
                manifest_id: manifest_id.to_owned(),
            });
        }
        let files = stored_files_from_plan(plan)?;
        validate_persistent_file_layout(&files)?;
        loop {
            let mut state = self.state.write().expect("storage state poisoned");
            if self.manifest_retirement_pending(manifest_id) {
                return Err(StorageError::ManifestRetirementInProgress {
                    manifest_id: manifest_id.to_owned(),
                });
            }
            self.ensure_durability_healthy()?;
            let manifest = state.manifests.get_mut(manifest_id).ok_or_else(|| {
                StorageError::ManifestNotFound {
                    manifest_id: manifest_id.to_owned(),
                }
            })?;
            let io_lock = Arc::clone(&manifest.io_lock);
            let _io_guard = match io_lock.try_write() {
                Ok(guard) => guard,
                Err(std::sync::TryLockError::Poisoned(error)) => error.into_inner(),
                Err(std::sync::TryLockError::WouldBlock) => {
                    drop(state);
                    drop(
                        io_lock
                            .write()
                            .unwrap_or_else(std::sync::PoisonError::into_inner),
                    );
                    continue;
                }
            };
            self.ensure_durability_healthy()?;
            if manifest.content_length != plan.content_length
                || manifest.payload_digest != *plan.payload_digest.as_bytes()
            {
                return Err(StorageError::ManifestExists {
                    manifest_id: manifest_id.to_owned(),
                });
            }
            let chunks_match = manifest.chunk_files.len() == plan.chunks.len()
                && manifest
                    .chunk_files
                    .iter()
                    .zip(&plan.chunks)
                    .all(|(stored, planned)| {
                        stored.offset == planned.offset
                            && stored.length == planned.length
                            && stored.digest == planned.digest
                    });
            if !chunks_match {
                return Err(StorageError::ManifestExists {
                    manifest_id: manifest_id.to_owned(),
                });
            }
            let (canonical_manifest, _) = manifest.read_manifest_with_bytes()?;
            plan.verify_manifest_metadata(&canonical_manifest)
                .map_err(|error| StorageError::InvalidFileLayout {
                    reason: format!("layout changes the admitted manifest identity: {error}"),
                })?;
            let mut updated = manifest.try_clone_runtime()?;
            if let Some(roles) = chunk_roles {
                let expected = manifest.chunk_files.len();
                if roles.len() != expected {
                    return Err(StorageError::ChunkRoleLengthMismatch {
                        expected,
                        actual: roles.len(),
                    });
                }
                for (chunk, role) in updated.chunk_files.iter_mut().zip(roles.iter()) {
                    chunk.role = Some(role.role);
                    chunk.group_id = Some(role.group_id);
                }
            }
            if let Some(layout) = stripe_layout {
                updated.stripe_layout = Some(layout);
            }
            updated.files = files;
            let record = updated.to_record()?;
            let metadata_path = updated
                .manifest_path
                .parent()
                .ok_or_else(|| {
                    corrupt_storage_state(&updated.manifest_path, "manifest path has no parent")
                })?
                .join(METADATA_FILE_NAME);
            let metadata_bytes = norito::encode_canonical(&record)?;
            ensure_persistent_artifact_size(
                "manifest metadata",
                &metadata_bytes,
                MAX_MANIFEST_METADATA_BYTES,
            )?;
            let durability_error = match write_atomic_classified(&metadata_path, &metadata_bytes) {
                Ok(()) => None,
                Err(error @ AtomicWriteError::DurabilityUncertain { .. }) => Some(error),
                Err(AtomicWriteError::BeforeCommit(source)) => {
                    return Err(StorageError::Io(source));
                }
            };
            *manifest = Arc::new(updated);
            if let Some(error) = durability_error {
                self.fail_stop_durability(&error);
                return Err(error.into_storage_error());
            }
            return Ok(());
        }
    }
    /// Ingest a manifest payload using the provided build plan and payload stream.
    ///
    /// The manifest bytes are encoded using Norito to ensure canonical hashing.
    /// Chunk data is written to `<data_dir>/manifests/<manifest_id>/chunks/chunk_{idx}.bin`.
    ///
    /// # Errors
    ///
    /// Returns an error if quota limits are exceeded, chunk digests do not match, manifest metadata
    /// is inconsistent with the provided plan, or persistence fails.
    pub fn ingest_manifest<R: Read>(
        &self,
        manifest: &ManifestV1,
        plan: &CarBuildPlan,
        reader: &mut R,
    ) -> Result<String, StorageError> {
        self.ingest_manifest_with_layout(manifest, plan, reader, None, None)
    }
    /// Ingest a manifest while persisting optional stripe layout and chunk-role annotations.
    ///
    /// The `chunk_roles` vector, when provided, must align with `plan.chunks` in length so each
    /// chunk can be annotated deterministically.
    pub fn ingest_manifest_with_layout<R: Read>(
        &self,
        manifest: &ManifestV1,
        plan: &CarBuildPlan,
        reader: &mut R,
        stripe_layout: Option<DaStripeLayout>,
        chunk_roles: Option<Vec<ChunkRoleMetadata>>,
    ) -> Result<String, StorageError> {
        self.ingest_manifest_guarded(
            manifest,
            plan,
            reader,
            (stripe_layout, chunk_roles),
            &mut |_| Ok(()),
        )
    }

    /// Perform the normal verified ingest, checking live authority just before serialized publication.
    /// The callback must release any external state view before returning; storage never retains it.
    pub(crate) fn ingest_manifest_guarded<R: Read>(
        &self,
        manifest: &ManifestV1,
        plan: &CarBuildPlan,
        reader: &mut R,
        layout: (Option<DaStripeLayout>, Option<Vec<ChunkRoleMetadata>>),
        before_publish: &mut impl FnMut(&mut R) -> Result<(), StorageError>,
    ) -> Result<String, StorageError> {
        let (stripe_layout, chunk_roles) = layout;
        self.ensure_durability_healthy()?;
        if manifest.version != MANIFEST_VERSION_V1 {
            return Err(StorageError::UnsupportedManifestVersion {
                version: manifest.version,
            });
        }
        plan.validate().map_err(ChunkStoreError::from)?;
        let manifest_bytes = manifest.encode()?;
        ensure_persistent_artifact_size("manifest", &manifest_bytes, MAX_MANIFEST_BYTES)?;
        let manifest_digest: [u8; 32] = blake3::hash(&manifest_bytes).into();
        let manifest_id = hex::encode(manifest_digest);
        let inflight_manifest_id = try_clone_text(&manifest_id, "in-flight manifest id")?;
        let reservation_manifest_id =
            try_clone_text(&manifest_id, "ingest reservation manifest id")?;
        let runtime_manifest_id = try_clone_text(&manifest_id, "runtime manifest map key")?;
        let payload_digest = *plan.payload_digest.as_bytes();
        let required_bytes = plan.content_length;
        ensure_chunk_profile_match(manifest, plan)?;
        if manifest.content_length != plan.content_length {
            return Err(StorageError::ManifestContentLengthMismatch);
        }
        let required_pdp_tree_bytes = pdp_tree_memory_for_payload(plan.content_length)?;
        let mut state = self
            .state
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.ensure_durability_healthy()?;
        if state.manifests.contains_key(&manifest_id)
            || state.inflight_manifests.contains(&manifest_id)
        {
            return Err(StorageError::ManifestExists {
                manifest_id: manifest_id.clone(),
            });
        }
        // Its eviction is committed, and the old payload is being deleted.
        if self.manifest_retirement_pending(&manifest_id) {
            return Err(StorageError::ManifestRetirementInProgress { manifest_id });
        }
        let reserved_manifest_count = state
            .manifests
            .len()
            .checked_add(state.inflight_manifests.len())
            .ok_or(StorageError::PinLimitReached {
                limit: self.config.max_pins(),
            })?;
        if reserved_manifest_count >= self.config.max_pins() {
            return Err(StorageError::PinLimitReached {
                limit: self.config.max_pins(),
            });
        }
        let max_capacity = self.config.max_capacity_bytes().0;
        if required_bytes > state.available_capacity(max_capacity) {
            return Err(StorageError::CapacityExceeded {
                required: required_bytes,
                available: state.available_capacity(max_capacity),
            });
        }
        let new_reserved_bytes = state.reserved_bytes.checked_add(required_bytes).ok_or(
            StorageError::CapacityExceeded {
                required: required_bytes,
                available: state.available_capacity(max_capacity),
            },
        )?;
        let pdp_tree_memory_limit = self.config.pdp_tree_memory_limit_bytes().0;
        let available_pdp_tree_memory = state.available_pdp_tree_memory(pdp_tree_memory_limit);
        if required_pdp_tree_bytes > available_pdp_tree_memory {
            return Err(StorageError::PdpTreeMemoryExceeded {
                required: required_pdp_tree_bytes,
                available: available_pdp_tree_memory,
            });
        }
        let new_reserved_pdp_tree_bytes = state
            .reserved_pdp_tree_bytes
            .checked_add(required_pdp_tree_bytes)
            .ok_or(StorageError::PdpTreeMemoryExceeded {
                required: required_pdp_tree_bytes,
                available: available_pdp_tree_memory,
            })?;
        // Bytes that running ingests already wrote are counted twice, which only defers this one.
        ensure_free_space(self.free_disk_bytes()?, new_reserved_bytes)?;
        state.reserved_bytes = new_reserved_bytes;
        state.reserved_pdp_tree_bytes = new_reserved_pdp_tree_bytes;
        state.inflight_manifests.insert(inflight_manifest_id);
        drop(state);
        let mut reservation = IngestReservation {
            backend: self,
            manifest_id: reservation_manifest_id,
            reserved_bytes: required_bytes,
            reserved_pdp_tree_bytes: required_pdp_tree_bytes,
            active: true,
        };
        self.purge_evicted_copy(&manifest_id)?;
        let manifest_dir = self.manifests_dir.join(&manifest_id);
        let staging_dir = self.ingest_staging_path(&manifest_id);
        let mut staging_guard = StagingDirectory::create(&staging_dir)?;
        let chunks_dir = staging_dir.join(CHUNKS_DIR_NAME);
        let staged_manifest_path = staging_dir.join(MANIFEST_FILE_NAME);
        let metadata_path = staging_dir.join(METADATA_FILE_NAME);
        let IngestedPayload {
            mut chunk_records,
            por_tree,
            pdp_tree,
        } = self.ingest_payload(plan, reader, &chunks_dir)?;
        ensure_manifest_por_root(manifest, &por_tree)?;
        ensure_manifest_chunk_plan_digest(manifest, plan)?;
        verify_staged_manifest_car_archive(manifest, plan, &chunk_records, &chunks_dir)?;
        if let Some(roles) = chunk_roles {
            let expected = chunk_records.len();
            if roles.len() != expected {
                return Err(StorageError::ChunkRoleLengthMismatch {
                    expected,
                    actual: roles.len(),
                });
            }
            for (record, role) in chunk_records.iter_mut().zip(roles) {
                record.role = Some(StoredChunkRole {
                    role: role.role,
                    group_id: role.group_id,
                });
            }
        }
        write_atomic(&staged_manifest_path, &manifest_bytes)?;
        let stored_at_unix_secs = unix_timestamp()?;
        let pdp_commitment = match pdp_tree.as_deref() {
            Some(tree) => Some(PdpCommitmentV1::from_tree(
                tree,
                manifest_digest,
                try_clone_chunking_profile(&manifest.chunking)?,
                self.config.pdp_sample_window(),
                stored_at_unix_secs,
            )?),
            None if plan.content_length == 0 => None,
            None => {
                return Err(StorageError::PdpTree(PdpMerkleTreeError::CorruptTree));
            }
        };
        let pdp_commitment_digest = pdp_commitment
            .as_ref()
            .map(PdpCommitmentV1::commitment_digest)
            .transpose()?;
        let por_commitment = StoredPorCommitmentV1::from_tree(&por_tree)?;
        let por_commitment_digest = por_commitment.digest()?;
        let retention_source = RetentionSourceV1::from_manifest(manifest)?;
        let retention_epoch = retention_source.effective_epoch();
        let files = stored_files_from_plan(plan)?;
        let persisted_files = persistent_file_records(&files)?;
        let chunk_profile_handle = try_canonical_profile_handle(manifest)?;
        let last_access = self.next_access_sequence()?;
        let chunk_count = persistent_u32("chunk_count", plan.chunks.len())?;
        let metadata_record = StoredManifestRecord {
            manifest_id: try_clone_text(&manifest_id, "stored manifest id")?,
            manifest_cid: try_clone_bytes(&manifest.root_cid, "stored manifest CID")?,
            manifest_digest,
            payload_digest,
            content_length: plan.content_length,
            chunk_profile_handle,
            stripe_layout,
            stored_at_unix_secs,
            retention_epoch,
            retention_source: Some(retention_source),
            last_access,
            files: persisted_files,
            chunk_files: chunk_records,
            por_commitment,
            pdp_commitment,
        };
        write_manifest_metadata(&metadata_record, &metadata_path)?;
        let stored_manifest = StoredManifest::from_record(
            metadata_record,
            manifest_dir.join(MANIFEST_FILE_NAME),
            Arc::new(RwLock::new(())),
            ManifestRuntimeProofs {
                payload_available: true,
                por_commitment_digest: Some(por_commitment_digest),
                por_tree,
                pdp_commitment_digest,
                pdp_tree,
                pdp_tree_memory_bytes: required_pdp_tree_bytes,
            },
        )?;
        // This manifest stays in flight and its bytes stay reserved, so no other ingest can
        // claim either while the commit writes without holding the state lock.
        let _commit = self.begin_commit()?;
        let mut state = self
            .state
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.manifests.contains_key(&manifest_id) {
            return Err(StorageError::ManifestExists {
                manifest_id: manifest_id.clone(),
            });
        }
        let cid_insertion = state.manifest_cids.prepare_insert(&stored_manifest)?;
        let mut change = state.inventory.change(&manifest_id)?;
        let new_total_bytes = state.total_bytes.checked_add(required_bytes).ok_or(
            StorageError::CapacityExceeded {
                required: required_bytes,
                available: state.available_capacity(self.config.max_capacity_bytes().0),
            },
        )?;
        let new_pdp_tree_bytes = state
            .pdp_tree_bytes
            .checked_add(required_pdp_tree_bytes)
            .ok_or_else(|| {
                corrupt_storage_state(change.path(), "PDP tree byte accounting overflow")
            })?;
        if new_pdp_tree_bytes > self.config.pdp_tree_memory_limit_bytes().0 {
            return Err(StorageError::PdpTreeMemoryExceeded {
                required: required_pdp_tree_bytes,
                available: state
                    .available_pdp_tree_memory(self.config.pdp_tree_memory_limit_bytes().0),
            });
        }
        drop(state);
        change.add(ManifestIndexEntry {
            manifest_id: try_clone_text(&manifest_id, "storage index manifest id")?,
            manifest_cid: try_clone_bytes(
                &stored_manifest.manifest_cid,
                "storage index manifest CID",
            )?,
            manifest_digest,
            payload_digest,
            content_length: plan.content_length,
            chunk_profile_handle: try_clone_text(
                &stored_manifest.chunk_profile_handle,
                "storage index chunk profile",
            )?,
            chunk_count,
            por_commitment_digest,
            pdp_commitment_digest,
            stored_at_unix_secs,
            retention_epoch,
            retention_source: try_clone_retention_source(
                stored_manifest.retention_source.as_ref(),
            )?,
            last_access,
        })?;
        let index_bytes = change.encode()?;
        match FileMetadata::symlink_metadata(&manifest_dir) {
            Ok(_) => {
                return Err(StorageError::ManifestExists {
                    manifest_id: manifest_id.clone(),
                });
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(StorageError::from(err)),
        }
        // All payload and metadata checks are finished. Refusal here leaves the transaction
        // in staging, so the existing guards remove it and release every reservation.
        before_publish(reader)?;
        // From here on a payload without its index file means that the file was lost.
        if let Err(error) = change.ensure_file() {
            if matches!(error, AtomicWriteError::DurabilityUncertain { .. }) {
                self.fail_stop_durability(&error);
            }
            return Err(error.into_storage_error());
        }
        // A move that published nothing leaves the payload to the staging guard, which removes
        // it. After an uncertain move neither name is cleaned.
        let published_original = match staging_guard.publish(&manifest_dir) {
            Ok(original) => original,
            Err(error @ AtomicWriteError::DurabilityUncertain { .. }) => {
                self.fail_stop_durability(&error);
                return Err(error.into_storage_error());
            }
            Err(error) => return Err(error.into_storage_error()),
        };
        let durability_error = match write_atomic_classified(change.path(), &index_bytes) {
            Ok(()) => None,
            Err(error @ AtomicWriteError::DurabilityUncertain { .. }) => Some(error),
            Err(AtomicWriteError::BeforeCommit(primary)) => {
                if let Err(cleanup) = published_original.remove() {
                    let error = AtomicWriteError::DurabilityUncertain {
                        path: manifest_dir,
                        source: io::Error::other(format!(
                            "index write failed before commit ({primary}); ingest rollback failed: {cleanup}"
                        )),
                    };
                    self.fail_stop_durability(&error);
                    return Err(error.into_storage_error());
                }
                return Err(StorageError::Io(primary));
            }
        };
        let mut state = self
            .state
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.total_bytes = new_total_bytes;
        state.inventory.install(change);
        state.pdp_tree_bytes = new_pdp_tree_bytes;
        state
            .manifests
            .insert(runtime_manifest_id, Arc::new(stored_manifest));
        state.manifest_cids.insert_prepared(cid_insertion);
        reservation.release(&mut state);
        drop(state);
        if let Some(error) = durability_error {
            self.fail_stop_durability(&error);
            return Err(error.into_storage_error());
        }
        Ok(manifest_id)
    }
}
include!("store_cid_index.rs");
include!("store_manifest_lookup.rs");
impl StorageBackend {
    /// Run work while holding the manifest lifecycle read lease.
    ///
    /// The state read lock is retained until the lifecycle lease has been acquired, so eviction
    /// cannot remove the manifest between lookup and lease acquisition. The lifecycle lease remains
    /// held for the complete callback and blocks eviction while repair validates or reads chunk
    /// paths.
    pub(crate) fn with_manifest_io<T>(
        &self,
        manifest_id: &str,
        work: impl FnOnce(&StoredManifest) -> T,
    ) -> Result<T, StorageError> {
        loop {
            self.ensure_durability_healthy()?;
            if self.manifest_retirement_pending(manifest_id) {
                return Err(StorageError::ManifestRetirementInProgress {
                    manifest_id: manifest_id.to_owned(),
                });
            }
            let state = self.state.read().expect("storage state poisoned");
            if self.manifest_retirement_pending(manifest_id) {
                return Err(StorageError::ManifestRetirementInProgress {
                    manifest_id: manifest_id.to_owned(),
                });
            }
            let manifest =
                state
                    .manifests
                    .get(manifest_id)
                    .ok_or_else(|| StorageError::ManifestNotFound {
                        manifest_id: manifest_id.to_owned(),
                    })?;
            let io_lock = Arc::clone(&manifest.io_lock);
            let io_guard = match io_lock.try_read() {
                Ok(guard) => guard,
                Err(std::sync::TryLockError::Poisoned(error)) => error.into_inner(),
                Err(std::sync::TryLockError::WouldBlock) => {
                    // A queued exclusive metadata writer may block another shared lease. Never
                    // wait while retaining state: an existing repair lease must publish its roots.
                    drop(state);
                    drop(
                        io_lock
                            .read()
                            .unwrap_or_else(std::sync::PoisonError::into_inner),
                    );
                    continue;
                }
            };
            self.ensure_durability_healthy()?;
            let manifest = Arc::clone(manifest);
            drop(state);
            let result = work(&manifest);
            drop(io_guard);
            return Ok(result);
        }
    }
    /// Run work for the digest-selected manifest under its lifecycle read lease.
    ///
    /// `Ok(None)` means that the digest was absent or had already entered the fail-closed
    /// retirement window. Once leased, the manifest cannot be evicted until the callback returns.
    pub(crate) fn with_manifest_io_by_digest<T>(
        &self,
        digest: &[u8; 32],
        work: impl FnOnce(&StoredManifest) -> T,
    ) -> Result<Option<T>, StorageError> {
        loop {
            self.ensure_durability_healthy()?;
            let manifest_id = hex::encode(digest);
            if self.manifest_retirement_pending(&manifest_id) {
                return Ok(None);
            }
            let state = self.state.read().expect("storage state poisoned");
            if self.manifest_retirement_pending(&manifest_id) {
                return Ok(None);
            }
            let Some(manifest) = state.manifests.get(&manifest_id) else {
                return Ok(None);
            };
            if manifest.manifest_digest != *digest {
                return Err(corrupt_storage_state(
                    &self.index_dir,
                    "manifest map key disagrees with its canonical digest",
                ));
            }
            let io_lock = Arc::clone(&manifest.io_lock);
            let io_guard = match io_lock.try_read() {
                Ok(guard) => guard,
                Err(std::sync::TryLockError::Poisoned(error)) => error.into_inner(),
                Err(std::sync::TryLockError::WouldBlock) => {
                    // A queued exclusive metadata writer may block another shared lease. Never
                    // wait while retaining state: an existing repair lease must publish its roots.
                    drop(state);
                    drop(
                        io_lock
                            .read()
                            .unwrap_or_else(std::sync::PoisonError::into_inner),
                    );
                    continue;
                }
            };
            self.ensure_durability_healthy()?;
            let manifest = Arc::clone(manifest);
            drop(state);
            let result = work(&manifest);
            drop(io_guard);
            return Ok(Some(result));
        }
    }
    /// Run trusted local readback work with opaque fresh readers while retaining the manifest
    /// lifecycle lease.
    ///
    /// The digest is resolved only against the authoritative admitted-manifest map. The callback
    /// cannot obtain a filesystem path, and its lease-bound readers cannot escape the callback.
    /// Eviction remains blocked until `work` returns. The callback must remain read-only and must
    /// not synchronously request retirement of the same manifest.
    pub(crate) fn with_admitted_payload_read_lease_by_digest<T>(
        &self,
        digest: &[u8; 32],
        schedulers: &StorageSchedulersRuntime,
        work: impl for<'lease> FnOnce(&AdmittedPayloadReadLeaseV1<'lease>) -> T,
    ) -> Result<Option<T>, StorageError> {
        self.with_manifest_io_by_digest(digest, |manifest| {
            work(&AdmittedPayloadReadLeaseV1 {
                manifest,
                schedulers: schedulers.clone(),
                opened_readers: Cell::new(0),
            })
        })
    }
    /// Atomically replace one chunk during lifecycle-leased repair.
    ///
    /// Callers must hold the owning manifest's lifecycle lease for the complete repair operation. A
    /// failure after rename poisons storage durability and is returned instead of being converted
    /// into a successful terminal repair outcome.
    pub(crate) fn replace_chunk_for_repair(
        &self,
        manifest: &StoredManifest,
        chunk: &ChunkFileRecord,
        bytes: &[u8],
    ) -> Result<(), StorageError> {
        self.replace_chunk_for_repair_with_directory_sync(
            manifest,
            chunk,
            bytes,
            AtomicParentDirectory::sync,
        )
    }
    fn replace_chunk_for_repair_with_directory_sync<F>(
        &self,
        manifest: &StoredManifest,
        chunk: &ChunkFileRecord,
        bytes: &[u8],
        sync_parent: F,
    ) -> Result<(), StorageError>
    where
        F: FnOnce(&AtomicParentDirectory) -> io::Result<()>,
    {
        self.ensure_durability_healthy()?;
        let chunk_index = manifest
            .chunk_files
            .iter()
            .position(|candidate| candidate == chunk)
            .ok_or_else(|| {
                corrupt_storage_state(
                    manifest.manifest_path(),
                    "repair chunk is not bound to the lifecycle-leased manifest",
                )
            })?;
        if bytes.len() != chunk.length as usize || blake3::hash(bytes).as_bytes() != &chunk.digest {
            return Err(StorageError::ChunkDigestMismatch { chunk_index });
        }
        match write_atomic_with_directory_sync(&chunk.path, bytes, sync_parent) {
            Ok(()) => {}
            Err(error @ AtomicWriteError::DurabilityUncertain { .. }) => {
                self.fail_stop_durability(&error);
                return Err(error.into_storage_error());
            }
            Err(AtomicWriteError::BeforeCommit(error)) => return Err(StorageError::Io(error)),
        }
        self.ensure_durability_healthy()
    }
    fn next_access_sequence(&self) -> Result<u64, StorageError> {
        self.access_counter
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |previous| {
                previous.checked_add(1)
            })
            .map(|previous| previous + 1)
            .map_err(|_| corrupt_storage_state(&self.index_dir, "manifest access counter overflow"))
    }
    fn with_manifest_for_access<T, F>(&self, manifest_id: &str, work: F) -> Result<T, StorageError>
    where
        F: FnOnce(&StoredManifest) -> Result<T, StorageError>,
    {
        self.with_manifest_io(manifest_id, |manifest| {
            manifest.ensure_payload_available()?;
            // Recency is advisory process-local state. In particular, no reader may publish
            // an index snapshot after a concurrent admission or retirement has committed.
            let next_access = self.next_access_sequence()?;
            manifest
                .last_access
                .fetch_max(next_access, Ordering::Relaxed);
            let result = work(manifest);
            if let Err(StorageError::ChunkStore(error)) = &result {
                manifest.quarantine_damaged(error);
            }
            result
        })?
    }
    /// Verify an entire offline payload under one manifest lifecycle read lease.
    ///
    /// Each stored chunk receives the normal no-follow, exact-length, stable-identity, and
    /// digest checks. The expected stream must match every byte and end at the admitted length.
    /// This maintenance read does not update access metadata or issue provider attestations.
    /// Retirement cannot remove the manifest until verification returns.
    ///
    /// # Errors
    ///
    /// Returns an error for unavailable or retiring manifests, damaged chunks, source I/O errors,
    /// or differing, truncated, or trailing expected bytes.
    pub fn verify_offline_payload<R: Read>(
        &self,
        manifest_id: &str,
        expected: &mut R,
    ) -> Result<(), StorageError> {
        self.with_manifest_io(manifest_id, |manifest| {
            let mut expected_chunk = Vec::new();
            for (chunk_index, record) in manifest.chunk_files.iter().enumerate() {
                self.ensure_durability_healthy()?;
                let actual = read_verified_chunk(record, chunk_index)
                    .inspect_err(|error| manifest.quarantine_damaged(error))?;
                expected_chunk.try_reserve(actual.len()).map_err(|_| {
                    StorageError::ChunkStore(ChunkStoreError::AllocationFailed {
                        context: "offline payload verification buffer",
                        requested: actual.len(),
                    })
                })?;
                expected_chunk.resize(actual.len(), 0);
                expected.read_exact(&mut expected_chunk)?;
                if actual != expected_chunk {
                    return Err(StorageError::ChunkDigestMismatch { chunk_index });
                }
                expected_chunk.clear();
            }
            let mut trailing = [0_u8; 1];
            if expected.read(&mut trailing)? != 0 {
                return Err(StorageError::Io(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "offline payload contains trailing bytes",
                )));
            }
            self.ensure_durability_healthy()
        })?
    }
    /// Read an exact range from the stored payload.
    pub fn read_payload_range(
        &self,
        manifest_id: &str,
        offset: u64,
        len: usize,
    ) -> Result<Vec<u8>, StorageError> {
        self.ensure_durability_healthy()?;
        if len == 0 {
            let manifest =
                self.manifest(manifest_id)
                    .ok_or_else(|| StorageError::ManifestNotFound {
                        manifest_id: manifest_id.to_owned(),
                    })?;
            manifest.ensure_payload_available()?;
            if offset > manifest.content_length {
                return Err(StorageError::RangeOutOfBounds {
                    offset,
                    len,
                    content_length: manifest.content_length,
                });
            }
            return Ok(Vec::new());
        }
        self.with_manifest_for_access(manifest_id, |manifest| {
            let len_u64 = u64::try_from(len).map_err(|_| StorageError::RangeOutOfBounds {
                offset,
                len,
                content_length: manifest.content_length,
            })?;
            if offset
                .checked_add(len_u64)
                .map(|end| end > manifest.content_length)
                .unwrap_or(true)
            {
                return Err(StorageError::RangeOutOfBounds {
                    offset,
                    len,
                    content_length: manifest.content_length,
                });
            }
            let mut buffer = Vec::new();
            buffer.try_reserve_exact(len).map_err(|_| {
                StorageError::ChunkStore(ChunkStoreError::AllocationFailed {
                    context: "payload range response",
                    requested: len,
                })
            })?;
            buffer.resize(len, 0);
            read_into_manifest(manifest, offset, &mut buffer)?;
            Ok(buffer)
        })
    }
    /// Locate chunk metadata by digest for the provided manifest.
    pub fn chunk_by_digest(
        &self,
        manifest_id: &str,
        digest: &[u8; 32],
    ) -> Result<ChunkFileRecord, StorageError> {
        self.ensure_durability_healthy()?;
        let manifest =
            self.manifest(manifest_id)
                .ok_or_else(|| StorageError::ManifestNotFound {
                    manifest_id: manifest_id.to_owned(),
                })?;
        manifest
            .chunk_files
            .iter()
            .find(|record| record.digest == *digest)
            .cloned()
            .ok_or_else(|| StorageError::ChunkNotFound {
                manifest_id: manifest_id.to_owned(),
                digest_hex: digest.encode_hex::<String>(),
            })
    }
    /// Read the full chunk payload identified by `digest`.
    pub fn read_chunk(
        &self,
        manifest_id: &str,
        digest: &[u8; 32],
    ) -> Result<Vec<u8>, StorageError> {
        self.with_manifest_for_access(manifest_id, |manifest| {
            let (chunk_index, record) = manifest
                .chunk_files
                .iter()
                .enumerate()
                .find(|(_, record)| record.digest == *digest)
                .ok_or_else(|| StorageError::ChunkNotFound {
                    manifest_id: manifest_id.to_owned(),
                    digest_hex: digest.encode_hex::<String>(),
                })?;
            read_verified_chunk(record, chunk_index).map_err(StorageError::ChunkStore)
        })
    }
    /// Read consecutive verified chunks by ordinal without cloning or scanning the plan.
    ///
    /// Starts at `first` and stops at the end of the payload, after `max_chunks`, or before
    /// the chunk that would take the run past `max_bytes`; the first chunk is returned
    /// whatever its length. Returns `None` when `first` is absent. One lifecycle lease covers
    /// the run. The integrity checks, unavailable-payload guard and volatile access accounting
    /// match other payload reads.
    ///
    /// # Errors
    ///
    /// Returns an error for an absent, retiring or unavailable manifest or a damaged chunk.
    pub fn read_chunk_run(
        &self,
        manifest_id: &str,
        first: usize,
        max_chunks: usize,
        max_bytes: usize,
    ) -> Result<Option<Vec<Vec<u8>>>, StorageError> {
        self.with_manifest_for_access(manifest_id, |manifest| {
            let mut run = Vec::new();
            let mut bytes = 0_usize;
            for (index, record) in manifest
                .chunk_files
                .iter()
                .enumerate()
                .skip(first)
                .take(max_chunks)
            {
                bytes = bytes.saturating_add(record.length as usize);
                if !run.is_empty() && bytes > max_bytes {
                    break;
                }
                run.push(read_verified_chunk(record, index).map_err(StorageError::ChunkStore)?);
            }
            Ok((!run.is_empty()).then_some(run))
        })
    }
    /// Sample PoR leaves for the specified manifest.
    pub fn sample_por(
        &self,
        manifest_id: &str,
        count: usize,
        seed: u64,
    ) -> Result<Vec<(usize, PorProof)>, StorageError> {
        self.ensure_durability_healthy()?;
        if count
            > usize::try_from(MAX_PROOF_STREAM_SAMPLE_COUNT)
                .expect("u32 PoR sample ceiling must fit usize")
        {
            return Err(StorageError::PorSampleCountTooLarge {
                requested: count,
                maximum: MAX_PROOF_STREAM_SAMPLE_COUNT,
            });
        }
        if count == 0 {
            let manifest =
                self.manifest(manifest_id)
                    .ok_or_else(|| StorageError::ManifestNotFound {
                        manifest_id: manifest_id.to_owned(),
                    })?;
            manifest.ensure_payload_available()?;
            return Ok(Vec::new());
        }
        self.with_manifest_for_access(manifest_id, |manifest| {
            let por_tree = manifest.por_tree_ref()?;
            let total = por_tree.leaf_count();
            if total == 0 {
                return Ok(Vec::new());
            }
            let target = count.min(total);
            let allocation_failed = |_| {
                StorageError::ChunkStore(ChunkStoreError::AllocationFailed {
                    context: "PoR proof samples",
                    requested: target,
                })
            };
            let mut schedule = Vec::new();
            schedule
                .try_reserve_exact(target)
                .map_err(allocation_failed)?;
            for flat_index in PorSampleIndices::new(por_tree.leaf_count_u64(), target, seed)
                .map_err(StorageError::ChunkStore)?
            {
                let leaf_index = usize::try_from(flat_index).map_err(|_| {
                    StorageError::ChunkStore(ChunkStoreError::PorCountOverflow {
                        context: "PoR sampled leaf index host width",
                    })
                })?;
                schedule.push((schedule.len(), leaf_index));
            }
            // A proof needs its whole chunk read and verified. Prove in payload order, so that
            // samples of one chunk share that read, then return to the order of the schedule.
            schedule.sort_unstable_by_key(|&(_, leaf_index)| leaf_index);
            let mut payload = ManifestPayload::new(manifest);
            let mut samples = Vec::new();
            samples
                .try_reserve_exact(target)
                .map_err(allocation_failed)?;
            for (position, leaf_index) in schedule {
                let (chunk_idx, segment_idx, leaf_idx) = por_tree.leaf_path(leaf_index).ok_or({
                    StorageError::ChunkStore(ChunkStoreError::PorInvariant {
                        context: "canonical PoR sample leaf path",
                    })
                })?;
                let proof = por_tree
                    .prove_leaf_with(chunk_idx, segment_idx, leaf_idx, &mut payload)
                    .map_err(StorageError::ChunkStore)?;
                let proof = proof.ok_or({
                    StorageError::ChunkStore(ChunkStoreError::PorInvariant {
                        context: "canonical PoR sample proof path",
                    })
                })?;
                samples.push((position, (leaf_index, proof)));
            }
            samples.sort_unstable_by_key(|&(position, _)| position);
            Ok(samples.into_iter().map(|(_, sample)| sample).collect())
        })
    }
    /// Build canonical PDP witnesses from verified random-access chunk reads.
    ///
    /// The manifest lifecycle read lease remains held for sample validation, every exact
    /// no-follow chunk read, digest verification, and proof construction. Consequently an
    /// eviction cannot remove or replace the payload while witnesses are being assembled.
    #[cfg(test)]
    pub fn prove_pdp_samples(
        &self,
        manifest_id: &str,
        samples: &[PdpSampleV1],
    ) -> Result<Vec<PdpProofLeafV1>, StorageError> {
        self.with_manifest_for_access(manifest_id, |manifest| {
            let tree =
                manifest
                    .pdp_tree
                    .as_deref()
                    .ok_or_else(|| StorageError::PdpUnavailable {
                        manifest_id: manifest_id.to_owned(),
                    })?;
            if manifest.pdp_commitment.is_none() || manifest.pdp_commitment_digest.is_none() {
                return Err(corrupt_storage_state(
                    manifest.manifest_path(),
                    "runtime PDP tree is missing its commitment binding",
                ));
            }
            tree.prove_samples_with(samples, |offset, buffer| {
                read_into_manifest(manifest, offset, buffer)?;
                Ok(buffer.len())
            })
            .map_err(pdp_witness_error)
        })
    }
    fn ingest_payload<R: Read>(
        &self,
        plan: &CarBuildPlan,
        reader: &mut R,
        chunks_dir: &Path,
    ) -> Result<IngestedPayload, StorageError> {
        let heap_limit = plan
            .validate()
            .map_err(ChunkStoreError::from)?
            .estimated_ingest_heap_bytes()
            .max(1);
        let mut chunk_store =
            ChunkStore::with_profile_and_heap_limit(plan.chunk_profile, heap_limit)?;
        let output = chunk_store
            .ingest_plan_stream_to_directory(plan, reader, chunks_dir)
            .map_err(StorageError::ChunkStore)?;
        self.ensure_chunk_publication_durable(output.publication, chunks_dir)?;
        if output.total_bytes != plan.content_length {
            return Err(StorageError::PayloadLengthMismatch {
                expected: plan.content_length,
                actual: output.total_bytes,
            });
        }
        let mut records = Vec::new();
        records
            .try_reserve_exact(output.records.len())
            .map_err(|_| {
                StorageError::ChunkStore(ChunkStoreError::AllocationFailed {
                    context: "node stored chunk records",
                    requested: output.records.len(),
                })
            })?;
        for record in output.records {
            records.push(StoredChunkRecord {
                file_name: record.file_name,
                offset: record.offset,
                length: record.length,
                digest: record.digest,
                role: None,
            });
        }
        let por_tree = Arc::new(chunk_store.take_por_tree());
        let pdp_tree = chunk_store.take_pdp_tree().map(Arc::new);
        Ok(IngestedPayload {
            chunk_records: records,
            por_tree,
            pdp_tree,
        })
    }
    fn ensure_chunk_publication_durable(
        &self,
        publication: DirectoryPublicationStatus,
        chunks_dir: &Path,
    ) -> Result<(), StorageError> {
        if publication == DirectoryPublicationStatus::PublishedButDurabilityUncertain {
            let error = AtomicWriteError::DurabilityUncertain {
                path: chunks_dir.to_path_buf(),
                source: io::Error::other(
                    "chunk directory was published but its identity or parent durability could not be confirmed",
                ),
            };
            self.fail_stop_durability(&error);
            return Err(error.into_storage_error());
        }
        Ok(())
    }
}
#[cfg(test)]
fn pdp_witness_error(error: PdpMerkleReadError<ChunkStoreError>) -> StorageError {
    StorageError::PdpWitness {
        reason: error.to_string(),
    }
}
impl StoredManifest {
    fn from_record(
        record: StoredManifestRecord,
        manifest_path: PathBuf,
        io_lock: Arc<RwLock<()>>,
        runtime_proofs: ManifestRuntimeProofs,
    ) -> Result<Self, StorageError> {
        let manifest_dir = manifest_path.parent().ok_or_else(|| {
            corrupt_storage_state(&manifest_path, "manifest path has no parent directory")
        })?;
        let StoredManifestRecord {
            manifest_id,
            manifest_cid,
            manifest_digest,
            payload_digest,
            content_length,
            chunk_profile_handle,
            stripe_layout,
            stored_at_unix_secs,
            retention_epoch,
            retention_source,
            last_access,
            files: persistent_files,
            chunk_files: persistent_chunks,
            por_commitment,
            pdp_commitment,
        } = record;
        let mut files = Vec::new();
        files
            .try_reserve_exact(persistent_files.len())
            .map_err(|_| {
                StorageError::ChunkStore(ChunkStoreError::AllocationFailed {
                    context: "stored manifest file records",
                    requested: persistent_files.len(),
                })
            })?;
        for file in persistent_files {
            files.push(StoredFileRecord {
                path: file.path,
                offset: file.offset,
                size: file.size,
                first_chunk: usize::try_from(file.first_chunk).map_err(|_| {
                    corrupt_storage_state(
                        &manifest_path,
                        "file first_chunk is not representable on this host",
                    )
                })?,
                chunk_count: usize::try_from(file.chunk_count).map_err(|_| {
                    corrupt_storage_state(
                        &manifest_path,
                        "file chunk_count is not representable on this host",
                    )
                })?,
            });
        }
        let mut chunk_files = Vec::new();
        chunk_files
            .try_reserve_exact(persistent_chunks.len())
            .map_err(|_| {
                StorageError::ChunkStore(ChunkStoreError::AllocationFailed {
                    context: "stored manifest chunk records",
                    requested: persistent_chunks.len(),
                })
            })?;
        for chunk in persistent_chunks {
            chunk_files.push(ChunkFileRecord {
                path: manifest_dir.join(CHUNKS_DIR_NAME).join(&chunk.file_name),
                offset: chunk.offset,
                length: chunk.length,
                digest: chunk.digest,
                role: chunk.role.as_ref().map(|role| role.role),
                group_id: chunk.role.as_ref().map(|role| role.group_id),
            });
        }
        Ok(Self {
            manifest_id,
            manifest_cid,
            manifest_digest,
            payload_digest,
            content_length,
            chunk_profile_handle,
            stripe_layout,
            stored_at_unix_secs,
            retention_epoch,
            retention_source,
            last_access: Arc::new(AtomicU64::new(last_access)),
            files,
            chunk_files,
            por_tree: runtime_proofs.por_tree,
            por_commitment: Some(por_commitment),
            por_commitment_digest: runtime_proofs.por_commitment_digest,
            pdp_commitment,
            pdp_commitment_digest: runtime_proofs.pdp_commitment_digest,
            pdp_tree: runtime_proofs.pdp_tree,
            pdp_tree_memory_bytes: runtime_proofs.pdp_tree_memory_bytes,
            manifest_path,
            io_lock,
            retirement_pending: Arc::new(AtomicBool::new(false)),
            payload_available: Arc::new(AtomicBool::new(runtime_proofs.payload_available)),
        })
    }
    fn to_record(&self) -> Result<StoredManifestRecord, StorageError> {
        let files = persistent_file_records(&self.files)?;
        let mut chunk_files = Vec::new();
        chunk_files
            .try_reserve_exact(self.chunk_files.len())
            .map_err(|_| {
                StorageError::ChunkStore(ChunkStoreError::AllocationFailed {
                    context: "persistent chunk records",
                    requested: self.chunk_files.len(),
                })
            })?;
        for chunk in &self.chunk_files {
            let file_name = chunk
                .path
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or_else(|| {
                    corrupt_storage_state(
                        &chunk.path,
                        "stored chunk path has no canonical UTF-8 file name",
                    )
                })?;
            let file_name = try_clone_text(file_name, "persistent chunk file name")?;
            chunk_files.push(StoredChunkRecord {
                file_name,
                offset: chunk.offset,
                length: chunk.length,
                digest: chunk.digest,
                role: chunk.role.map(|role| StoredChunkRole {
                    role,
                    group_id: chunk.group_id.unwrap_or(0),
                }),
            });
        }
        Ok(StoredManifestRecord {
            manifest_id: try_clone_text(&self.manifest_id, "manifest id")?,
            manifest_cid: try_clone_bytes(&self.manifest_cid, "manifest CID")?,
            manifest_digest: self.manifest_digest,
            payload_digest: self.payload_digest,
            content_length: self.content_length,
            chunk_profile_handle: try_clone_text(
                &self.chunk_profile_handle,
                "chunk profile handle",
            )?,
            stripe_layout: self.stripe_layout,
            stored_at_unix_secs: self.stored_at_unix_secs,
            retention_epoch: self.retention_epoch,
            retention_source: try_clone_retention_source(self.retention_source.as_ref())?,
            last_access: self.last_access(),
            files,
            chunk_files,
            por_commitment: match &self.por_commitment {
                Some(commitment) => try_clone_por_commitment(commitment)?,
                None => StoredPorCommitmentV1::from_tree(self.por_tree.as_ref())?,
            },
            pdp_commitment: try_clone_pdp_commitment(self.pdp_commitment.as_ref())?,
        })
    }
}
fn persistent_file_records(
    files: &[StoredFileRecord],
) -> Result<Vec<StoredFileRecordNorito>, StorageError> {
    let mut records = Vec::new();
    records.try_reserve_exact(files.len()).map_err(|_| {
        StorageError::ChunkStore(ChunkStoreError::AllocationFailed {
            context: "persistent file records",
            requested: files.len(),
        })
    })?;
    for file in files {
        records.push(StoredFileRecordNorito {
            path: try_clone_logical_path(&file.path, "persistent logical file path")?,
            offset: file.offset,
            size: file.size,
            first_chunk: persistent_u32("file.first_chunk", file.first_chunk)?,
            chunk_count: persistent_u32("file.chunk_count", file.chunk_count)?,
        });
    }
    Ok(records)
}
fn try_clone_text(value: &str, context: &'static str) -> Result<String, StorageError> {
    let mut cloned = String::new();
    cloned.try_reserve_exact(value.len()).map_err(|_| {
        StorageError::ChunkStore(ChunkStoreError::AllocationFailed {
            context,
            requested: value.len(),
        })
    })?;
    cloned.push_str(value);
    Ok(cloned)
}
fn try_clone_logical_path(
    path: &[String],
    context: &'static str,
) -> Result<Vec<String>, StorageError> {
    let mut cloned = Vec::new();
    cloned.try_reserve_exact(path.len()).map_err(|_| {
        StorageError::ChunkStore(ChunkStoreError::AllocationFailed {
            context,
            requested: path.len(),
        })
    })?;
    for component in path {
        cloned.push(try_clone_text(component, context)?);
    }
    Ok(cloned)
}
fn try_clone_chunking_profile(
    profile: &sorafs_manifest::ChunkingProfileV1,
) -> Result<sorafs_manifest::ChunkingProfileV1, StorageError> {
    let mut aliases = Vec::new();
    aliases
        .try_reserve_exact(profile.aliases.len())
        .map_err(|_| {
            StorageError::ChunkStore(ChunkStoreError::AllocationFailed {
                context: "PDP chunk profile aliases",
                requested: profile.aliases.len(),
            })
        })?;
    for alias in &profile.aliases {
        aliases.push(try_clone_text(alias, "PDP chunk profile alias")?);
    }
    Ok(sorafs_manifest::ChunkingProfileV1 {
        profile_id: profile.profile_id,
        namespace: try_clone_text(&profile.namespace, "PDP chunk profile namespace")?,
        name: try_clone_text(&profile.name, "PDP chunk profile name")?,
        semver: try_clone_text(&profile.semver, "PDP chunk profile semver")?,
        min_size: profile.min_size,
        target_size: profile.target_size,
        max_size: profile.max_size,
        break_mask: profile.break_mask,
        multihash_code: profile.multihash_code,
        aliases,
    })
}
fn try_clone_pdp_commitment(
    commitment: Option<&PdpCommitmentV1>,
) -> Result<Option<PdpCommitmentV1>, StorageError> {
    let Some(commitment) = commitment else {
        return Ok(None);
    };
    Ok(Some(PdpCommitmentV1 {
        version: commitment.version,
        manifest_digest: commitment.manifest_digest,
        chunk_profile: try_clone_chunking_profile(&commitment.chunk_profile)?,
        payload_len: commitment.payload_len,
        hot_leaf_size: commitment.hot_leaf_size,
        segment_size: commitment.segment_size,
        hot_leaf_count: commitment.hot_leaf_count,
        segment_count: commitment.segment_count,
        commitment_root_hot: commitment.commitment_root_hot,
        commitment_root_segment: commitment.commitment_root_segment,
        hash_algorithm: commitment.hash_algorithm,
        hot_tree_height: commitment.hot_tree_height,
        segment_tree_height: commitment.segment_tree_height,
        sample_window: commitment.sample_window,
        sealed_at: commitment.sealed_at,
    }))
}
fn try_clone_por_commitment(
    commitment: &StoredPorCommitmentV1,
) -> Result<StoredPorCommitmentV1, StorageError> {
    let mut chunks = Vec::new();
    chunks
        .try_reserve_exact(commitment.chunks.len())
        .map_err(|_| {
            StorageError::ChunkStore(ChunkStoreError::AllocationFailed {
                context: "PoR commitment chunks",
                requested: commitment.chunks.len(),
            })
        })?;
    chunks.extend_from_slice(&commitment.chunks);
    Ok(StoredPorCommitmentV1 {
        version: commitment.version,
        root: commitment.root,
        payload_len: commitment.payload_len,
        chunk_count: commitment.chunk_count,
        segment_count: commitment.segment_count,
        leaf_count: commitment.leaf_count,
        chunks,
    })
}
fn validate_persistent_file_layout(files: &[StoredFileRecord]) -> Result<(), StorageError> {
    for file in files {
        persistent_u32("file.first_chunk", file.first_chunk)?;
        persistent_u32("file.chunk_count", file.chunk_count)?;
    }
    Ok(())
}
fn stored_files_from_plan(plan: &CarBuildPlan) -> Result<Vec<StoredFileRecord>, StorageError> {
    if plan.files.is_empty() {
        return Err(StorageError::InvalidFileLayout {
            reason: "file inventory must not be empty".to_owned(),
        });
    }
    let mut offset = 0u64;
    let mut previous_path: Option<&[String]> = None;
    let mut records = Vec::new();
    records.try_reserve_exact(plan.files.len()).map_err(|_| {
        StorageError::ChunkStore(ChunkStoreError::AllocationFailed {
            context: "stored file records",
            requested: plan.files.len(),
        })
    })?;
    for file in &plan.files {
        if file.path.iter().any(|component| {
            component.is_empty()
                || component == "."
                || component == ".."
                || component.contains('/')
                || component.contains('\\')
                || component.chars().any(char::is_control)
        }) {
            return Err(StorageError::InvalidFileLayout {
                reason: "logical file path contains a non-portable component".to_owned(),
            });
        }
        if plan.files.len() > 1 && file.path.is_empty() {
            return Err(StorageError::InvalidFileLayout {
                reason: "only a single-file plan may use an empty logical path".to_owned(),
            });
        }
        if let Some(previous) = previous_path {
            if previous >= file.path.as_slice() {
                return Err(StorageError::InvalidFileLayout {
                    reason: "logical file paths must be strictly ordered and unique".to_owned(),
                });
            }
            if file.path.starts_with(previous) {
                return Err(StorageError::InvalidFileLayout {
                    reason: "logical file path descends from another file".to_owned(),
                });
            }
        }
        previous_path = Some(&file.path);
        let file_end =
            offset
                .checked_add(file.size)
                .ok_or_else(|| StorageError::InvalidFileLayout {
                    reason: "logical file byte range overflowed u64".to_owned(),
                })?;
        let chunk_end = file
            .first_chunk
            .checked_add(file.chunk_count)
            .ok_or_else(|| StorageError::InvalidFileLayout {
                reason: "logical file chunk range overflowed usize".to_owned(),
            })?;
        if chunk_end > plan.chunks.len() {
            return Err(StorageError::InvalidFileLayout {
                reason: "logical file references chunks outside the plan".to_owned(),
            });
        }
        if file.size == 0 {
            if file.chunk_count != 0 {
                return Err(StorageError::InvalidFileLayout {
                    reason: "empty logical files must not reference chunks".to_owned(),
                });
            }
        } else {
            if file.chunk_count == 0 {
                return Err(StorageError::InvalidFileLayout {
                    reason: "non-empty logical files must reference chunks".to_owned(),
                });
            }
            let first = &plan.chunks[file.first_chunk];
            let last = &plan.chunks[chunk_end - 1];
            let planned_end = last
                .offset
                .checked_add(u64::from(last.length))
                .ok_or_else(|| StorageError::InvalidFileLayout {
                    reason: "logical file chunk byte range overflowed u64".to_owned(),
                })?;
            if first.offset != offset || planned_end != file_end {
                return Err(StorageError::InvalidFileLayout {
                    reason: "logical file range must align exactly with its chunk range".to_owned(),
                });
            }
        }
        records.push(StoredFileRecord {
            path: try_clone_logical_path(&file.path, "stored logical file path")?,
            offset,
            size: file.size,
            first_chunk: file.first_chunk,
            chunk_count: file.chunk_count,
        });
        offset = file_end;
    }
    if offset != plan.content_length {
        return Err(StorageError::InvalidFileLayout {
            reason: "logical file sizes must equal plan content length".to_owned(),
        });
    }
    Ok(records)
}
fn canonical_profile_handle(manifest: &ManifestV1) -> String {
    format!(
        "{}.{}@{}",
        manifest.chunking.namespace, manifest.chunking.name, manifest.chunking.semver
    )
}
fn try_canonical_profile_handle(manifest: &ManifestV1) -> Result<String, StorageError> {
    let required = manifest
        .chunking
        .namespace
        .len()
        .checked_add(manifest.chunking.name.len())
        .and_then(|length| length.checked_add(manifest.chunking.semver.len()))
        .and_then(|length| length.checked_add(2))
        .ok_or(StorageError::AllocationGeometryOverflow {
            context: "chunk profile handle length",
        })?;
    let mut handle = String::new();
    handle.try_reserve_exact(required).map_err(|_| {
        StorageError::ChunkStore(ChunkStoreError::AllocationFailed {
            context: "chunk profile handle",
            requested: required,
        })
    })?;
    handle.push_str(&manifest.chunking.namespace);
    handle.push('.');
    handle.push_str(&manifest.chunking.name);
    handle.push('@');
    handle.push_str(&manifest.chunking.semver);
    Ok(handle)
}
fn ensure_chunk_profile_match(
    manifest: &ManifestV1,
    plan: &CarBuildPlan,
) -> Result<(), StorageError> {
    let profile = plan.chunk_profile;
    if u32::try_from(profile.min_size).ok() != Some(manifest.chunking.min_size)
        || u32::try_from(profile.target_size).ok() != Some(manifest.chunking.target_size)
        || u32::try_from(profile.max_size).ok() != Some(manifest.chunking.max_size)
        || u32::try_from(profile.break_mask).ok() != Some(manifest.chunking.break_mask)
    {
        return Err(StorageError::ChunkProfileMismatch);
    }
    Ok(())
}
fn ensure_manifest_por_root(
    manifest: &ManifestV1,
    por_tree: &PorMerkleTree,
) -> Result<(), StorageError> {
    if manifest.por_root != *por_tree.root() {
        return Err(StorageError::PorRootMismatch);
    }
    Ok(())
}
fn ensure_manifest_chunk_plan_digest(
    manifest: &ManifestV1,
    plan: &CarBuildPlan,
) -> Result<(), StorageError> {
    if manifest.chunk_digest_sha3_256 != compute_chunk_plan_digest_sha3(&plan.chunks) {
        return Err(StorageError::ManifestChunkPlanDigestMismatch);
    }
    Ok(())
}
fn verify_staged_manifest_car_archive(
    manifest: &ManifestV1,
    plan: &CarBuildPlan,
    chunk_records: &[StoredChunkRecord],
    chunks_dir: &Path,
) -> Result<(), StorageError> {
    if chunk_records.len() != plan.chunks.len()
        || chunk_records
            .iter()
            .zip(&plan.chunks)
            .enumerate()
            .any(|(index, (stored, planned))| {
                stored.file_name != format!("chunk_{index:05}.bin")
                    || stored.offset != planned.offset
                    || stored.length != planned.length
                    || stored.digest != planned.digest
            })
    {
        return Err(StorageError::CarArchiveReconstruction {
            reason: "staged chunk inventory does not match the exact CAR build plan".to_owned(),
        });
    }
    let retained_directory = OwnerDirectory::open(chunks_dir)?;
    let directory_before = FileMetadata::symlink_metadata(chunks_dir)?;
    let entries_before = staged_directory_entry_count(chunks_dir)?;
    if entries_before != chunk_records.len() {
        return Err(StorageError::CarArchiveReconstruction {
            reason: format!(
                "staged chunk directory contains {entries_before} entries; expected {}",
                chunk_records.len()
            ),
        });
    }
    let expected_root = try_clone_bytes(&manifest.root_cid, "manifest CAR expected root")?;
    let mut reader = StagedChunkPayloadReader::new(chunks_dir, chunk_records);
    let stats = CarStreamingWriter::with_expected_roots(plan, vec![expected_root])
        .write_from_reader(&mut reader, io::sink())
        .map_err(|error| StorageError::CarArchiveReconstruction {
            reason: error.to_string(),
        })?;
    reader.ensure_exhausted()?;
    validate_real_directory(chunks_dir)?;
    let directory_after = FileMetadata::symlink_metadata(chunks_dir)?;
    retained_directory.revalidate()?;
    if !metadata_stable_during_read(&directory_before, &directory_after) {
        return Err(StorageError::CarArchiveReconstruction {
            reason: "staged chunk directory changed during CAR reconstruction".to_owned(),
        });
    }
    let entries_after = staged_directory_entry_count(chunks_dir)?;
    if entries_after != chunk_records.len() {
        return Err(StorageError::CarArchiveReconstruction {
            reason: format!(
                "staged chunk directory changed to {entries_after} entries during CAR reconstruction"
            ),
        });
    }
    if stats.payload_bytes != manifest.content_length
        || stats.payload_bytes != plan.content_length
        || stats.chunk_count != plan.chunks.len()
        || stats.chunk_profile != plan.chunk_profile
    {
        return Err(StorageError::CarArchiveReconstruction {
            reason: "reconstructed CAR payload geometry does not match the manifest and plan"
                .to_owned(),
        });
    }
    if stats.dag_codec != manifest.dag_codec.0 {
        return Err(StorageError::ManifestDagCodecMismatch {
            expected: manifest.dag_codec.0,
            actual: stats.dag_codec,
        });
    }
    if stats.car_size != manifest.car_size {
        return Err(StorageError::ManifestCarSizeMismatch {
            expected: manifest.car_size,
            actual: stats.car_size,
        });
    }
    if stats.car_archive_digest.as_bytes() != &manifest.car_digest {
        return Err(StorageError::ManifestCarArchiveDigestMismatch);
    }
    Ok(())
}
fn staged_directory_entry_count(path: &Path) -> Result<usize, StorageError> {
    let mut count = 0usize;
    for entry in fs::read_dir(path)? {
        entry?;
        count = count
            .checked_add(1)
            .ok_or(StorageError::AllocationGeometryOverflow {
                context: "staged chunk directory entry count",
            })?;
    }
    Ok(count)
}
struct StagedChunkPayloadReader<'a> {
    chunks_dir: &'a Path,
    chunk_records: &'a [StoredChunkRecord],
    next_chunk_index: usize,
    current_chunk: Option<OpenedStagedChunk>,
}
struct OpenedStagedChunk {
    record: ChunkFileRecord,
    file: RetainedFile,
    opened_metadata: FileMetadata,
    remaining: u64,
}
impl<'a> StagedChunkPayloadReader<'a> {
    fn new(chunks_dir: &'a Path, chunk_records: &'a [StoredChunkRecord]) -> Self {
        Self {
            chunks_dir,
            chunk_records,
            next_chunk_index: 0,
            current_chunk: None,
        }
    }
    fn open_next_chunk(&mut self) -> io::Result<bool> {
        let Some(record) = self.chunk_records.get(self.next_chunk_index) else {
            return Ok(false);
        };
        let runtime_record = ChunkFileRecord {
            path: self.chunks_dir.join(&record.file_name),
            offset: record.offset,
            length: record.length,
            digest: record.digest,
            role: record.role.as_ref().map(|role| role.role),
            group_id: record.role.as_ref().map(|role| role.group_id),
        };
        let before_open = FileMetadata::symlink_metadata(&runtime_record.path)?;
        validate_chunk_file_metadata(&runtime_record, &before_open)
            .map_err(staged_chunk_io_error)?;
        let file = RetainedFile::open_regular(&runtime_record.path)?;
        let opened_metadata = FileMetadata::of(file.file())?;
        validate_chunk_file_metadata(&runtime_record, &opened_metadata)
            .map_err(staged_chunk_io_error)?;
        if !metadata_identifies_same_file(&before_open, &opened_metadata) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "staged chunk `{}` changed between inspection and no-follow open",
                    runtime_record.path.display()
                ),
            ));
        }
        self.next_chunk_index += 1;
        self.current_chunk = Some(OpenedStagedChunk {
            remaining: u64::from(runtime_record.length),
            record: runtime_record,
            file,
            opened_metadata,
        });
        Ok(true)
    }
    fn finish_current_chunk(&mut self) -> io::Result<()> {
        let Some(mut current) = self.current_chunk.take() else {
            return Ok(());
        };
        if current.remaining != 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                format!(
                    "staged chunk `{}` ended with {} unread bytes",
                    current.record.path.display(),
                    current.remaining
                ),
            ));
        }
        let mut trailing = [0u8; 1];
        if current.file.file_mut().read(&mut trailing)? != 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "staged chunk `{}` contains trailing bytes",
                    current.record.path.display()
                ),
            ));
        }
        let after_read_file = FileMetadata::of(current.file.file())?;
        let after_read_path = FileMetadata::symlink_metadata(&current.record.path)?;
        current.file.revalidate()?;
        validate_chunk_file_metadata(&current.record, &after_read_file)
            .map_err(staged_chunk_io_error)?;
        validate_chunk_file_metadata(&current.record, &after_read_path)
            .map_err(staged_chunk_io_error)?;
        if !metadata_stable_during_read(&current.opened_metadata, &after_read_file)
            || !metadata_identifies_same_file(&current.opened_metadata, &after_read_path)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "staged chunk `{}` changed while reconstructing the CAR archive",
                    current.record.path.display()
                ),
            ));
        }
        Ok(())
    }
    fn ensure_exhausted(&mut self) -> Result<(), StorageError> {
        let mut trailing = [0u8; 1];
        if self
            .read(&mut trailing)
            .map_err(|error| StorageError::CarArchiveReconstruction {
                reason: error.to_string(),
            })?
            != 0
        {
            return Err(StorageError::CarArchiveReconstruction {
                reason: "staged payload contains trailing bytes after the exact CAR plan"
                    .to_owned(),
            });
        }
        Ok(())
    }
}
impl Read for StagedChunkPayloadReader<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        if self
            .current_chunk
            .as_ref()
            .is_some_and(|chunk| chunk.remaining == 0)
        {
            self.finish_current_chunk()?;
        }
        if self.current_chunk.is_none() && !self.open_next_chunk()? {
            return Ok(0);
        }
        let current = self.current_chunk.as_mut().ok_or_else(|| {
            io::Error::other("staged chunk reader failed to retain the opened chunk")
        })?;
        let maximum = usize::try_from(current.remaining).unwrap_or(usize::MAX);
        let read_limit = buffer.len().min(maximum);
        let read = current.file.file_mut().read(&mut buffer[..read_limit])?;
        if read == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                format!(
                    "staged chunk `{}` ended before its declared length",
                    current.record.path.display()
                ),
            ));
        }
        let read_u64 = u64::try_from(read).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "staged chunk read length exceeds u64",
            )
        })?;
        current.remaining = current.remaining.checked_sub(read_u64).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "staged chunk read exceeded its declared length",
            )
        })?;
        Ok(read)
    }
}
fn staged_chunk_io_error(error: ChunkStoreError) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error.to_string())
}
fn unix_timestamp() -> Result<u64, StorageError> {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .map_err(|_| StorageError::InvalidSystemTime)?;
    if timestamp == 0 {
        return Err(StorageError::InvalidSystemTime);
    }
    Ok(timestamp)
}
fn prepare_ingest_staging_directory(path: &Path) -> io::Result<OwnerDirectory> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("ingest staging path has no parent"))?;
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::other("ingest staging path has no name"))?;
    OwnerDirectory::open_or_create(parent)?.create_child(name)
}
#[derive(Debug, Error)]
enum AtomicWriteError {
    #[error("atomic replacement failed before commit: {0}")]
    BeforeCommit(#[source] io::Error),
    #[error(
        "atomic replacement of {path} was renamed but post-commit verification or directory sync failed: {source}"
    )]
    DurabilityUncertain {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}
impl AtomicWriteError {
    fn into_io_error(self) -> io::Error {
        match self {
            Self::BeforeCommit(source) => source,
            Self::DurabilityUncertain { path, source } => io::Error::new(
                source.kind(),
                format!(
                    "atomic replacement of {} was renamed but post-commit verification or directory sync failed: {source}",
                    path.display()
                ),
            ),
        }
    }
    fn into_storage_error(self) -> StorageError {
        match self {
            Self::BeforeCommit(source) => StorageError::Io(source),
            Self::DurabilityUncertain { path, source } => StorageError::DurabilityUncertain {
                path: path.display().to_string(),
                reason: source.to_string(),
            },
        }
    }
}
pub(crate) fn write_atomic(path: &Path, data: &[u8]) -> io::Result<()> {
    write_atomic_classified(path, data).map_err(AtomicWriteError::into_io_error)
}
fn write_atomic_classified(path: &Path, data: &[u8]) -> Result<(), AtomicWriteError> {
    write_atomic_with_directory_sync(path, data, AtomicParentDirectory::sync)
}
fn write_atomic_with_directory_sync<F>(
    path: &Path,
    data: &[u8],
    sync_parent: F,
) -> Result<(), AtomicWriteError>
where
    F: FnOnce(&AtomicParentDirectory) -> io::Result<()>,
{
    let path =
        crate::absolute_local_checkpoint_path(path).map_err(AtomicWriteError::BeforeCommit)?;
    let path = path.as_path();
    let parent = path.parent().ok_or_else(|| {
        AtomicWriteError::BeforeCommit(io::Error::other("missing parent directory"))
    })?;
    let name = path
        .file_name()
        .ok_or_else(|| AtomicWriteError::BeforeCommit(io::Error::other("missing output name")))?;
    validate_atomic_output_path(path).map_err(AtomicWriteError::BeforeCommit)?;
    let parent_directory = AtomicParentDirectory {
        owner: OwnerDirectory::open_or_create(parent).map_err(AtomicWriteError::BeforeCommit)?,
    };
    let _publication_guard = parent_directory
        .lock_publication(path)
        .map_err(AtomicWriteError::BeforeCommit)?;
    let mut committed = false;
    let mut sync_parent = Some(sync_parent);
    parent_directory
        .owner
        .write_atomic_observed(name, data, PublishMode::Replace, 128, |step, _| {
            if step == AtomicWriteStep::Published {
                committed = true;
            } else if step == AtomicWriteStep::SyncDirectory {
                let sync = sync_parent
                    .take()
                    .ok_or_else(|| io::Error::other("duplicate publication sync"))?;
                sync(&parent_directory)?;
            }
            Ok(())
        })
        .map_err(|source| {
            if committed {
                AtomicWriteError::DurabilityUncertain {
                    path: path.to_path_buf(),
                    source,
                }
            } else {
                AtomicWriteError::BeforeCommit(source)
            }
        })
}
struct AtomicParentDirectory {
    owner: OwnerDirectory,
}
impl AtomicParentDirectory {
    fn sync(&self) -> io::Result<()> {
        self.owner.sync()
    }
    fn lock_publication(&self, output: &Path) -> io::Result<MutexGuard<'static, ()>> {
        if output.parent() != Some(self.owner.path()) {
            return Err(io::Error::other(
                "atomic publication target must belong to the retained output parent",
            ));
        }
        let mut hasher = DefaultHasher::new();
        let identity = self.owner.identity()?;
        identity.local_parts().hash(&mut hasher);
        output
            .file_name()
            .ok_or_else(|| io::Error::other("atomic publication target has no file name"))?
            .hash(&mut hasher);
        let shard = usize::try_from(hasher.finish())
            .unwrap_or(usize::MAX)
            .wrapping_rem(ATOMIC_PUBLICATION_LOCK_SHARDS);
        ATOMIC_PUBLICATION_LOCKS[shard]
            .lock()
            .map_err(|_| io::Error::other("atomic publication lock is poisoned"))
    }
}
fn validate_atomic_output_path(path: &Path) -> io::Result<()> {
    match FileMetadata::symlink_metadata(path) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() {
                return Err(io::Error::other(format!(
                    "output `{}` must not be a symlink",
                    path.display()
                )));
            }
            if metadata.is_dir() {
                return Err(io::Error::other(format!(
                    "output `{}` must not be a directory",
                    path.display()
                )));
            }
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => {
            return Err(io::Error::new(
                err.kind(),
                format!("failed to inspect output `{}`: {err}", path.display()),
            ));
        }
    }
    if let Some(parent) = path.parent() {
        validate_atomic_parent_ancestry(parent)?;
    }
    Ok(())
}
fn validate_atomic_parent_ancestry(parent: &Path) -> io::Result<()> {
    for ancestor in std::iter::once(parent).chain(parent.ancestors().skip(1)) {
        if ancestor.as_os_str().is_empty() {
            continue;
        }
        match FileMetadata::symlink_metadata(ancestor) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() {
                    return Err(io::Error::other(format!(
                        "output parent `{}` must not be a symlink",
                        ancestor.display()
                    )));
                }
                if !metadata.is_dir() {
                    return Err(io::Error::other(format!(
                        "output parent `{}` must be a directory",
                        ancestor.display()
                    )));
                }
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => {
                return Err(io::Error::new(
                    err.kind(),
                    format!(
                        "failed to inspect output parent `{}`: {err}",
                        ancestor.display()
                    ),
                ));
            }
        }
    }
    Ok(())
}

fn write_manifest_metadata(
    record: &StoredManifestRecord,
    metadata_path: &Path,
) -> Result<(), StorageError> {
    let metadata_bytes = norito::encode_canonical(record)?;
    ensure_persistent_artifact_size(
        "manifest metadata",
        &metadata_bytes,
        MAX_MANIFEST_METADATA_BYTES,
    )?;
    write_atomic(metadata_path, &metadata_bytes)?;
    Ok(())
}
impl StorageBackend {
    fn ingest_staging_path(&self, manifest_id: &str) -> PathBuf {
        let counter = INGEST_STAGING_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let name = format!("{manifest_id}-{pid}-{counter}");
        self.root_dir.join(INGEST_STAGING_DIR_NAME).join(name)
    }
    fn gc_trash_path(&self, manifest_id: &str) -> PathBuf {
        let counter = GC_TRASH_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let name = format!("{manifest_id}-{pid}-{counter}");
        self.root_dir.join(GC_TRASH_DIR_NAME).join(name)
    }
}
/// The last chunk a sequence of reads verified, with its ordinal.
type HeldChunk = Option<(usize, Vec<u8>)>;
/// Random-access payload reads which verify a chunk once while consecutive reads stay in it.
struct ManifestPayload<'a> {
    manifest: &'a StoredManifest,
    held: HeldChunk,
}
impl<'a> ManifestPayload<'a> {
    fn new(manifest: &'a StoredManifest) -> Self {
        Self {
            manifest,
            held: None,
        }
    }
}
impl PayloadSource for ManifestPayload<'_> {
    fn read_exact(&mut self, offset: u64, buf: &mut [u8]) -> Result<(), ChunkStoreError> {
        read_into_manifest_holding(self.manifest, offset, buf, &mut self.held)
    }
    fn ensure_exhausted(&mut self, expected_len: u64) -> Result<(), ChunkStoreError> {
        let actual = self.manifest.content_length;
        if actual != expected_len {
            return Err(ChunkStoreError::LengthMismatch {
                expected: expected_len,
                actual,
            });
        }
        Ok(())
    }
}
fn read_into_manifest(
    manifest: &StoredManifest,
    offset: u64,
    buf: &mut [u8],
) -> Result<(), ChunkStoreError> {
    read_into_manifest_holding(manifest, offset, buf, &mut None)
}
/// Fill `buf` from verified chunks. The chunk in `held` was already read and verified by an
/// earlier call for the same manifest; the last chunk used replaces it.
fn read_into_manifest_holding(
    manifest: &StoredManifest,
    offset: u64,
    buf: &mut [u8],
    held: &mut HeldChunk,
) -> Result<(), ChunkStoreError> {
    if buf.is_empty() {
        return Ok(());
    }
    let mut remaining = buf.len();
    let mut cursor = 0usize;
    let requested_len =
        u64::try_from(remaining).map_err(|_| ChunkStoreError::OffsetOutOfRange {
            offset,
            len: u64::MAX,
        })?;
    let end = offset
        .checked_add(requested_len)
        .ok_or(ChunkStoreError::OffsetOutOfRange {
            offset,
            len: requested_len,
        })?;
    let first_chunk = manifest
        .chunk_files
        .partition_point(|chunk| chunk.offset.saturating_add(u64::from(chunk.length)) <= offset);
    for (relative_index, chunk) in manifest.chunk_files[first_chunk..].iter().enumerate() {
        let chunk_index = first_chunk + relative_index;
        let chunk_start = chunk.offset;
        let chunk_end = chunk_start.checked_add(u64::from(chunk.length)).ok_or(
            ChunkStoreError::OffsetOutOfRange {
                offset: chunk_start,
                len: u64::from(chunk.length),
            },
        )?;
        if end <= chunk_start {
            break;
        }
        if offset >= chunk_end {
            continue;
        }
        let read_start = offset.max(chunk_start);
        let read_end = chunk_end.min(end);
        let bytes_to_read = (read_end - read_start) as usize;
        if bytes_to_read == 0 {
            continue;
        }
        let verified = match held.take().filter(|(index, _)| *index == chunk_index) {
            Some((_, bytes)) => bytes,
            None => read_verified_chunk(chunk, chunk_index)?,
        };
        let rel_offset = usize::try_from(read_start - chunk_start).map_err(|_| {
            ChunkStoreError::OffsetOutOfRange {
                offset: read_start,
                len: u64::from(chunk.length),
            }
        })?;
        let rel_end =
            rel_offset
                .checked_add(bytes_to_read)
                .ok_or(ChunkStoreError::OffsetOutOfRange {
                    offset: read_start,
                    len: u64::try_from(bytes_to_read).unwrap_or(u64::MAX),
                })?;
        let output_end =
            cursor
                .checked_add(bytes_to_read)
                .ok_or(ChunkStoreError::OffsetOutOfRange {
                    offset: u64::try_from(cursor).unwrap_or(u64::MAX),
                    len: u64::try_from(bytes_to_read).unwrap_or(u64::MAX),
                })?;
        buf[cursor..output_end].copy_from_slice(&verified[rel_offset..rel_end]);
        *held = Some((chunk_index, verified));
        cursor += bytes_to_read;
        remaining = remaining.saturating_sub(bytes_to_read);
        if remaining == 0 {
            break;
        }
    }
    if remaining != 0 {
        return Err(ChunkStoreError::UnexpectedEof {
            chunk_index: manifest.chunk_files.len().saturating_sub(1),
            expected: buf.len() as u32,
        });
    }
    Ok(())
}
/// Reads of one chunk whose file identity or metadata keeps moving underneath them.
/// A backup or permission tool can touch a healthy file during a read. The next
/// complete read decides whether its bytes still match.
const MAX_UNSTABLE_CHUNK_READS: usize = 3;

fn read_verified_chunk(
    record: &ChunkFileRecord,
    chunk_index: usize,
) -> Result<Vec<u8>, ChunkStoreError> {
    for _ in 0..MAX_UNSTABLE_CHUNK_READS {
        if let Some(bytes) = read_stable_chunk(record, chunk_index)? {
            return Ok(bytes);
        }
    }
    Err(ChunkStoreError::Io(io::Error::new(
        io::ErrorKind::ResourceBusy,
        format!(
            "chunk path `{}` kept changing while being read",
            record.path.display()
        ),
    )))
}
/// Read and verify one chunk once. Return `None`, without its bytes, when the file
/// changed during the read.
fn read_stable_chunk(
    record: &ChunkFileRecord,
    chunk_index: usize,
) -> Result<Option<Vec<u8>>, ChunkStoreError> {
    let expected_len =
        usize::try_from(record.length).map_err(|_| ChunkStoreError::ChunkLengthTooLarge {
            length: usize::MAX,
            limit: u32::MAX,
        })?;
    let before_open = FileMetadata::symlink_metadata(&record.path).map_err(ChunkStoreError::Io)?;
    validate_chunk_file_metadata(record, &before_open)?;
    let mut file = RetainedFile::open_regular(&record.path).map_err(ChunkStoreError::Io)?;
    let opened_metadata = FileMetadata::of(file.file()).map_err(ChunkStoreError::Io)?;
    validate_chunk_file_metadata(record, &opened_metadata)?;
    if !metadata_identifies_same_file(&before_open, &opened_metadata) {
        return Ok(None);
    }
    #[cfg(test)]
    CHUNK_FILE_READS.with(|reads| reads.set(reads.get() + 1));
    #[cfg(test)]
    pause_chunk_read_for_test(&record.path)?;
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(expected_len)
        .map_err(|_| ChunkStoreError::AllocationFailed {
            context: "verified chunk bytes",
            requested: expected_len,
        })?;
    bytes.resize(expected_len, 0);
    file.file_mut()
        .read_exact(&mut bytes)
        .map_err(ChunkStoreError::Io)?;
    let mut trailing = [0_u8; 1];
    if file
        .file_mut()
        .read(&mut trailing)
        .map_err(ChunkStoreError::Io)?
        != 0
    {
        return Err(ChunkStoreError::LengthMismatch {
            expected: u64::from(record.length),
            actual: u64::from(record.length).saturating_add(1),
        });
    }
    let after_read_file = FileMetadata::of(file.file()).map_err(ChunkStoreError::Io)?;
    let after_read_path =
        FileMetadata::symlink_metadata(&record.path).map_err(ChunkStoreError::Io)?;
    if !metadata_stable_during_read(&opened_metadata, &after_read_file)
        || !metadata_identifies_same_file(&opened_metadata, &after_read_path)
    {
        return Ok(None);
    }
    file.revalidate().map_err(ChunkStoreError::Io)?;
    validate_chunk_file_metadata(record, &after_read_path)?;
    if blake3::hash(&bytes).as_bytes() != &record.digest {
        return Err(ChunkStoreError::DigestMismatch { chunk_index });
    }
    Ok(Some(bytes))
}
/// Read one complete chunk through the same no-follow, single-link, stable inode/metadata,
/// exact-length, and digest checks used by normal payload and PDP witness reads.
pub(crate) fn read_verified_chunk_file(
    record: &ChunkFileRecord,
) -> Result<Vec<u8>, ChunkStoreError> {
    read_verified_chunk(record, 0)
}
#[cfg(test)]
fn pause_chunk_read_for_test(path: &Path) -> Result<(), ChunkStoreError> {
    let hook = {
        let mut guard = CHUNK_READ_TEST_HOOK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.as_ref().is_some_and(|hook| hook.path == path) {
            guard.take()
        } else {
            None
        }
    };
    if let Some(hook) = hook {
        hook.entered.send(()).map_err(|_| {
            ChunkStoreError::Io(io::Error::other("chunk-read test observer dropped"))
        })?;
        hook.release
            .recv_timeout(std::time::Duration::from_secs(60))
            .map_err(|_| {
                ChunkStoreError::Io(io::Error::other("chunk-read test was not released"))
            })?;
    }
    Ok(())
}
#[cfg(test)]
fn notify_manifest_io_write_wait_for_test(manifest_id: &str) {
    let hook = {
        let mut guard = MANIFEST_IO_WRITE_WAIT_TEST_HOOK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard
            .as_ref()
            .is_some_and(|hook| hook.manifest_id == manifest_id)
        {
            guard.take()
        } else {
            None
        }
    };
    if let Some(hook) = hook {
        let _ = hook.waiting.send(());
    }
}
fn validate_chunk_file_metadata(
    record: &ChunkFileRecord,
    metadata: &FileMetadata,
) -> Result<(), ChunkStoreError> {
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(invalid_chunk_file(
            record,
            "is not a regular non-symlink file",
        ));
    }
    if metadata.len() != u64::from(record.length) {
        return Err(ChunkStoreError::LengthMismatch {
            expected: u64::from(record.length),
            actual: metadata.len(),
        });
    }
    if metadata.links() != 1 {
        return Err(invalid_chunk_file(
            record,
            &format!(
                "must have exactly one hard link, found {}",
                metadata.links()
            ),
        ));
    }
    Ok(())
}
fn invalid_chunk_file(record: &ChunkFileRecord, reason: &str) -> ChunkStoreError {
    ChunkStoreError::Io(io::Error::new(
        io::ErrorKind::InvalidData,
        format!("chunk path `{}` {reason}", record.path.display()),
    ))
}
#[cfg(test)]
mod tests {
    include!("store_cid_index_tests.rs");
    include!("store_repair_cursor_tests.rs");
    include!("store_fixture_and_ownership_tests.rs");
    include!("store_manifest_payload_integrity_tests.rs");
    include!("store_manifest_lookup_tests.rs");
    include!("store_refcount_tests.rs");
    include!("store_lifecycle_recovery_tests.rs");
    include!("store_publisher_source_tests.rs");
    #[test]
    fn startup_rolls_back_uncommitted_gc_move() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let payload = b"GC transaction rollback payload";
        let (config, backend, manifest_id) = ingest_test_payload(&temp_dir, payload, 0xA3);
        let cid = backend
            .manifest(&manifest_id)
            .unwrap()
            .manifest_cid()
            .to_vec();
        let manifest_dir = backend.manifests_dir.join(&manifest_id);
        let trash_root = backend.root_dir.join(GC_TRASH_DIR_NAME);
        let trash_path = trash_root.join(format!("{manifest_id}-999-1"));
        drop(backend);
        fs::create_dir_all(&trash_root).expect("create GC transaction root");
        fs::rename(&manifest_dir, &trash_path).expect("simulate pre-index GC move");
        let recovered = StorageBackend::new(config).expect("recover pre-index GC transaction");
        assert!(recovered.manifest(&manifest_id).is_some());
        assert_eq!(
            recovered
                .manifest_by_cid_prefer_site(&cid)
                .unwrap()
                .manifest_id(),
            manifest_id
        );
        assert!(manifest_dir.is_dir());
        assert!(!trash_path.exists());
    }
    #[test]
    fn startup_finishes_committed_gc_move() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let payload = b"GC transaction completion payload";
        let (config, backend, manifest_id) = ingest_test_payload(&temp_dir, payload, 0xA4);
        let cid = backend
            .manifest(&manifest_id)
            .unwrap()
            .manifest_cid()
            .to_vec();
        let manifest_dir = backend.manifests_dir.join(&manifest_id);
        let trash_root = backend.root_dir.join(GC_TRASH_DIR_NAME);
        let trash_path = trash_root.join(format!("{manifest_id}-999-2"));
        drop(backend);
        fs::create_dir_all(&trash_root).expect("create GC transaction root");
        fs::rename(&manifest_dir, &trash_path).expect("simulate committed GC move");
        replace_with_empty_index(&config);
        let recovered = StorageBackend::new(config).expect("finish committed GC transaction");
        assert!(recovered.manifest_by_cid_prefer_site(&cid).is_none());
        assert_eq!(recovered.manifest_count(), 0);
        assert!(!manifest_dir.exists());
        assert!(!trash_path.exists());
    }
    #[test]
    fn startup_rejects_duplicate_live_and_gc_transaction_data() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let payload = b"ambiguous duplicate GC transaction payload";
        let (config, backend, manifest_id) = ingest_test_payload(&temp_dir, payload, 0xA6);
        let manifest_dir = backend.manifests_dir.join(&manifest_id);
        let trash_path = backend
            .root_dir
            .join(GC_TRASH_DIR_NAME)
            .join(format!("{manifest_id}-999-4"));
        drop(backend);
        fs::create_dir_all(&trash_path).expect("create duplicate GC transaction directory");
        assert!(matches!(
            StorageBackend::new(config),
            Err(StorageError::CorruptStorageState { .. })
        ));
        assert!(manifest_dir.is_dir());
        assert!(trash_path.is_dir());
    }
    #[cfg(unix)]
    #[test]
    fn an_evicted_manifest_returns_only_after_its_old_copy_is_deleted() {
        use std::os::unix::fs::PermissionsExt as _;
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let payload = b"an old copy must not stop a later start";
        let (config, backend, manifest_id) = ingest_test_payload(&temp_dir, payload, 0xB1);
        let plan = single_file_plan(payload).expect("plan");
        let manifest = test_manifest(payload, &plan, 0xB1);
        let store = || backend.ingest_manifest(&manifest, &plan, &mut payload.as_slice());
        let trash = || -> Vec<PathBuf> {
            fs::read_dir(backend.root_dir.join(GC_TRASH_DIR_NAME))
                .expect("trash directory")
                .map(|entry| entry.expect("trash entry").path())
                .collect()
        };
        // Files in a read-only directory cannot be deleted.
        let evict_without_deleting = || {
            let chunks = backend
                .manifests_dir
                .join(&manifest_id)
                .join(CHUNKS_DIR_NAME);
            let writable = fs::metadata(&chunks).expect("chunks").permissions();
            fs::set_permissions(&chunks, fs::Permissions::from_mode(0o500)).expect("lock");
            backend.evict_manifest(&manifest_id).expect("evict");
            let left = trash();
            assert_eq!(left.len(), 1);
            (left[0].join(CHUNKS_DIR_NAME), writable)
        };

        let (chunks, writable) = evict_without_deleting();
        assert!(matches!(store(), Err(StorageError::Io(_))));
        assert_eq!(backend.manifest_and_index_counts(), (0, 0));
        assert_eq!(trash().len(), 1);
        fs::set_permissions(&chunks, writable).expect("unlock");
        store().expect("the refused ingest left no reservation behind");
        assert!(trash().is_empty());

        // The next eviction also deletes what an earlier one left behind.
        let (chunks, writable) = evict_without_deleting();
        fs::set_permissions(&chunks, writable).expect("unlock");
        let other = b"another payload";
        let other_plan = single_file_plan(other).expect("plan");
        let other_id = backend
            .ingest_manifest(
                &test_manifest(other, &other_plan, 0xB2),
                &other_plan,
                &mut other.as_slice(),
            )
            .expect("ingest");
        assert_eq!(trash().len(), 1);
        backend.evict_manifest(&other_id).expect("evict");
        assert!(trash().is_empty());

        // A committed eviction still deletes the old payload.
        let retiring = || {
            backend
                .retiring_manifests
                .lock()
                .expect("retiring manifests")
        };
        retiring().insert(manifest_id.clone());
        assert!(matches!(
            store(),
            Err(StorageError::ManifestRetirementInProgress { .. })
        ));
        retiring().remove(&manifest_id);
        store().expect("ingest");
        drop(backend);
        let reopened = StorageBackend::new(config).expect("reopen");
        assert_eq!(reopened.manifest_and_index_counts(), (1, 1));
    }
    #[test]
    fn startup_refuses_stored_manifests_without_their_index() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let payload = b"a lost inventory must not delete its payloads";
        let (config, backend, manifest_id) = ingest_test_payload(&temp_dir, payload, 0xA7);
        let manifest_dir = backend.manifests_dir.join(&manifest_id);
        let trash_root = backend.root_dir.join(GC_TRASH_DIR_NAME);
        let index_path = only_index_file(&backend);
        drop(backend);
        let saved = index_path.with_file_name("saved-index");
        let refused = |config: &StorageConfig| {
            assert!(matches!(
                StorageBackend::new(config.clone()),
                Err(StorageError::CorruptStorageState { .. })
            ));
        };
        fs::rename(&index_path, &saved).expect("lose the index");
        refused(&config);
        #[cfg(unix)]
        {
            // `Path::exists` reports a dangling link as absent.
            std::os::unix::fs::symlink("absent-target", &index_path).expect("dangling index");
            assert!(StorageBackend::new(config.clone()).is_err());
            fs::remove_file(&index_path).expect("remove dangling index");
        }
        // Another index file says nothing about this payload.
        let number = u8::from_str_radix(&manifest_id[..2], 16).expect("canonical manifest id");
        let other = index_path.with_file_name(format!("{:02x}.norito", number ^ 1));
        write_empty_index(&other);
        refused(&config);
        assert!(manifest_dir.is_dir());
        // A payload that only a GC transaction still holds is evidence as well.
        fs::create_dir_all(&trash_root).expect("create GC transaction root");
        let trash_path = trash_root.join(format!("{manifest_id}-999-5"));
        fs::rename(&manifest_dir, &trash_path).expect("simulate pre-index GC move");
        refused(&config);
        fs::rename(&trash_path, &manifest_dir).expect("restore manifest");
        assert!(!index_path.exists());

        fs::rename(&saved, &index_path).expect("restore the index");
        let restored = StorageBackend::new(config).expect("start from the restored index");
        assert_eq!(
            restored
                .read_payload_range(&manifest_id, 0, payload.len())
                .expect("retained payload"),
            payload
        );
    }
    #[test]
    fn an_index_file_exists_before_its_first_payload_moves_into_place() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let config = temp_config(&temp_dir);
        let backend = StorageBackend::new(config.clone()).expect("backend init");
        assert!(index_snapshot(&backend).is_empty());
        let payload = b"the first payload of its index file";
        let plan = single_file_plan(payload).expect("plan");
        let manifest = test_manifest(payload, &plan, 0xA9);
        let id = hex::encode(manifest.digest().expect("digest").as_bytes());
        let destination = backend.manifests_dir.join(&id);
        // Something takes the destination at the last moment, so the move fails.
        let result = backend.ingest_manifest_guarded(
            &manifest,
            &plan,
            &mut payload.as_slice(),
            (None, None),
            &mut |_| {
                fs::create_dir(&destination)?;
                fs::write(destination.join("stray"), b"not a payload")?;
                Ok(())
            },
        );
        assert!(result.is_err());
        assert_eq!(backend.manifest_count(), 0);
        let index: ManifestIndex =
            norito::decode_canonical(&fs::read(only_index_file(&backend)).expect("index file"))
                .expect("decode index");
        assert!(index.entries.is_empty());
        // The same state remains after a crash between the move and its commit.
        drop(backend);
        let recovered = StorageBackend::new(config).expect("discard the uncommitted ingest");
        assert_eq!(recovered.manifest_count(), 0);
        assert!(!destination.exists());
        recovered
            .ingest_manifest(&manifest, &plan, &mut payload.as_slice())
            .expect("the index file accepts its first manifest");
    }
    #[test]
    fn a_change_rewrites_only_the_index_file_of_its_manifest() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let config = temp_config(&temp_dir);
        let backend = StorageBackend::new(config.clone()).expect("backend init");
        let payload = b"each manifest belongs to one index file";
        let plan = single_file_plan(payload).expect("plan");
        let store = |marker| {
            backend
                .ingest_manifest(
                    &test_manifest(payload, &plan, marker),
                    &plan,
                    &mut payload.as_slice(),
                )
                .expect("ingest")
        };
        let first = store(1);
        let file = only_index_file(&backend);
        // Digests are fixed by the content, so this always finds another first byte.
        let second = (2..=u8::MAX)
            .map(store)
            .find(|id| id[..2] != first[..2])
            .expect("a manifest of another file");
        assert_eq!(index_snapshot(&backend).len(), 2);
        let count = backend.manifest_count();
        let before = fs::read(&file).expect("first index file");
        backend.evict_manifest(&second).expect("evict");
        assert_eq!(fs::read(&file).expect("first index file"), before);
        assert_eq!(backend.gc_counters(), (payload.len() as u64, 1));
        drop(backend);

        // The totals and every other manifest survive a restart.
        let reopened = StorageBackend::new(config.clone()).expect("reopen");
        assert_eq!(reopened.manifest_count(), count - 1);
        assert_eq!(reopened.gc_counters(), (payload.len() as u64, 1));
        assert!(reopened.manifest(&second).is_none());
        reopened.evict_manifest(&first).expect("evict");
        assert_eq!(reopened.gc_counters(), (2 * payload.len() as u64, 2));
        drop(reopened);

        // An entry in the file of another first byte is damage.
        let number = u8::from_str_radix(&second[..2], 16).expect("canonical manifest id");
        let digest = [number ^ 1; 32];
        let second_file = file.with_file_name(format!("{number:02x}.norito"));
        rewrite_index_file(&second_file, |index| {
            assert!(index.entries.is_empty());
            index.entries.push(ManifestIndexEntry {
                manifest_id: hex::encode(digest),
                manifest_cid: Vec::new(),
                manifest_digest: digest,
                payload_digest: [0; 32],
                content_length: 0,
                chunk_profile_handle: String::new(),
                chunk_count: 0,
                por_commitment_digest: [0; 32],
                pdp_commitment_digest: None,
                stored_at_unix_secs: 0,
                retention_epoch: 0,
                retention_source: None,
                last_access: 0,
            });
        });
        assert!(matches!(
            StorageBackend::new(config),
            Err(StorageError::CorruptStorageState { .. })
        ));
    }
    #[test]
    fn startup_reclaims_interrupted_atomic_writes_only() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let payload = b"an interrupted repair must not block the next one";
        let (config, backend, manifest_id) = ingest_test_payload(&temp_dir, payload, 0xA8);
        let stored = backend.manifest(&manifest_id).expect("stored manifest");
        let chunks_dir = stored.chunk_files[0]
            .path
            .parent()
            .expect("chunk directory")
            .to_path_buf();
        let staged = [
            backend.root_dir.join(".iroha-fs-1-0.tmp"),
            backend.index_dir.join(".iroha-fs-2-5.tmp"),
            chunks_dir
                .parent()
                .expect("manifest directory")
                .join(".iroha-fs-7-3.tmp"),
            chunks_dir.join(".iroha-fs-4242-18.tmp"),
        ];
        let unknown = chunks_dir.join("operator-note");
        drop(stored);
        drop(backend);
        for path in staged.iter().chain([&unknown]) {
            fs::write(path, b"partial").expect("leave a file behind");
        }
        let recovered = StorageBackend::new(config).expect("restart");
        for path in &staged {
            assert!(!path.exists(), "{}", path.display());
        }
        assert!(unknown.is_file());
        assert_eq!(
            staged_directory_entry_count(&chunks_dir).expect("chunk inventory"),
            recovered
                .manifest(&manifest_id)
                .expect("retained manifest")
                .chunk_files
                .len()
                + 1
        );
    }
    #[test]
    fn startup_removes_unindexed_ingest_commit() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let payload = b"unindexed ingest transaction payload";
        let (config, backend, manifest_id) = ingest_test_payload(&temp_dir, payload, 0xA5);
        let manifest_dir = backend.manifests_dir.join(&manifest_id);
        drop(backend);
        replace_with_empty_index(&config);
        let recovered = StorageBackend::new(config).expect("remove unindexed manifest");
        assert_eq!(recovered.manifest_count(), 0);
        assert!(!manifest_dir.exists());
    }
    #[test]
    fn startup_cleans_stale_ingest_staging_directory() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let config = temp_config(&temp_dir);
        let backend = StorageBackend::new(config.clone()).expect("backend init");
        let staging_path = backend
            .root_dir
            .join(INGEST_STAGING_DIR_NAME)
            .join(format!("{}-999-3", "a".repeat(64)));
        drop(backend);
        fs::create_dir_all(&staging_path).expect("create stale staging directory");
        fs::write(staging_path.join("partial"), b"partial").expect("write staged fragment");
        StorageBackend::new(config).expect("clean stale staging transaction");
        assert!(!staging_path.exists());
    }
    #[test]
    fn startup_rejects_unknown_transaction_entries() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let config = temp_config(&temp_dir);
        let backend = StorageBackend::new(config.clone()).expect("backend init");
        let invalid_path = backend
            .root_dir
            .join(INGEST_STAGING_DIR_NAME)
            .join("unknown");
        drop(backend);
        fs::create_dir_all(&invalid_path).expect("create invalid transaction entry");
        assert!(matches!(
            StorageBackend::new(config),
            Err(StorageError::CorruptStorageState { .. })
        ));
    }
    #[cfg(target_pointer_width = "64")]
    #[test]
    fn persistent_layout_conversion_rejects_truncation() {
        let oversized = usize::try_from(u64::from(u32::MAX) + 1).expect("64-bit usize");
        assert!(matches!(
            persistent_u32("test", oversized),
            Err(StorageError::LayoutValueTooLarge {
                field: "test",
                value,
                max
            }) if value == oversized && max == u64::from(u32::MAX)
        ));
    }
    #[test]
    fn concurrent_same_manifest_ingest_has_single_owner() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let config = temp_config(&temp_dir);
        let backend = Arc::new(StorageBackend::new(config.clone()).expect("backend init"));
        let payload = vec![0xA5; 32 * 1024];
        let plan = single_file_plan(&payload).expect("plan");
        let manifest = test_manifest(&payload, &plan, 0xA1);
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let worker_backend = Arc::clone(&backend);
        let worker_manifest = manifest.clone();
        let worker_plan = plan.clone();
        let worker_payload = payload.clone();
        let worker = thread::spawn(move || {
            let mut reader = GatedReader {
                bytes: Cursor::new(worker_payload),
                entered: Some(entered_tx),
                release: release_rx,
                fail_after_release: false,
            };
            worker_backend.ingest_manifest(&worker_manifest, &worker_plan, &mut reader)
        });
        entered_rx.recv().expect("worker reached read gate");
        let mut competing_reader = payload.as_slice();
        assert!(matches!(
            backend.ingest_manifest(&manifest, &plan, &mut competing_reader),
            Err(StorageError::ManifestExists { .. })
        ));
        release_tx.send(()).expect("release worker");
        let manifest_id = worker.join().expect("worker join").expect("worker ingest");
        assert_eq!(backend.manifest_count(), 1);
        assert_eq!(backend.total_bytes(), plan.content_length);
        assert!(backend.manifest(&manifest_id).is_some());
        assert_staging_empty(&backend);
        drop(backend);
        let reloaded = StorageBackend::new(config).expect("reload backend");
        assert_eq!(reloaded.manifest_count(), 1);
        assert_eq!(reloaded.total_bytes(), plan.content_length);
    }
    #[test]
    fn failed_ingest_releases_reservation_without_deleting_retry() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let backend = Arc::new(StorageBackend::new(temp_config(&temp_dir)).expect("backend init"));
        let payload = vec![0x5A; 32 * 1024];
        let plan = single_file_plan(&payload).expect("plan");
        let manifest = test_manifest(&payload, &plan, 0xA2);
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let worker_backend = Arc::clone(&backend);
        let worker_manifest = manifest.clone();
        let worker_plan = plan.clone();
        let worker_payload = payload.clone();
        let worker = thread::spawn(move || {
            let mut reader = GatedReader {
                bytes: Cursor::new(worker_payload),
                entered: Some(entered_tx),
                release: release_rx,
                fail_after_release: true,
            };
            worker_backend.ingest_manifest(&worker_manifest, &worker_plan, &mut reader)
        });
        entered_rx.recv().expect("worker reached read gate");
        let mut competing_reader = payload.as_slice();
        assert!(matches!(
            backend.ingest_manifest(&manifest, &plan, &mut competing_reader),
            Err(StorageError::ManifestExists { .. })
        ));
        release_tx.send(()).expect("release worker");
        assert!(worker.join().expect("worker join").is_err());
        assert_eq!(backend.manifest_count(), 0);
        assert_eq!(backend.total_bytes(), 0);
        assert_staging_empty(&backend);
        let mut retry_reader = payload.as_slice();
        let manifest_id = backend
            .ingest_manifest(&manifest, &plan, &mut retry_reader)
            .expect("retry succeeds after failed owner");
        assert!(backend.manifest(&manifest_id).is_some());
        assert_eq!(backend.total_bytes(), plan.content_length);
        assert_staging_empty(&backend);
    }
    #[test]
    fn the_default_proof_memory_covers_the_default_capacity() {
        let defaults = StorageConfig::default();
        assert!(
            pdp_tree_memory_for_payload(defaults.max_capacity_bytes().0).expect("PDP estimate")
                <= defaults.pdp_tree_memory_limit_bytes().0
        );
    }
    #[test]
    fn ingest_leaves_room_for_the_writes_that_reclaim_space() {
        let required = CONTROL_WRITE_HEADROOM_BYTES + 10;
        assert!(ensure_free_space(required, 10).is_ok());
        for (available, reserved) in [(required - 1, 10), (0, 0), (u64::MAX - 1, u64::MAX)] {
            assert!(matches!(
                ensure_free_space(available, reserved),
                Err(StorageError::DiskSpaceExhausted { .. })
            ));
        }
    }
    #[test]
    fn reads_and_reservations_continue_while_a_commit_waits() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let stored = b"already admitted content";
        let (_config, backend, stored_id) = ingest_test_payload(&temp_dir, stored, 0xD8);
        let slow = b"content whose publication waits for its authority";
        let slow_plan = single_file_plan(slow).expect("plan");
        let slow_manifest = test_manifest(slow, &slow_plan, 0xD9);
        let next = b"content admitted after the slow commit";
        let next_plan = single_file_plan(next).expect("plan");
        let next_manifest = test_manifest(next, &next_plan, 0xDA);
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let (writer, slow_manifest, slow_plan) = (&backend, &slow_manifest, &slow_plan);
        thread::scope(|scope| {
            let commit = scope.spawn(move || {
                writer.ingest_manifest_guarded(
                    slow_manifest,
                    slow_plan,
                    &mut slow.as_slice(),
                    (None, None),
                    &mut |_| {
                        entered_tx.send(()).expect("report the open commit");
                        // Longer than the read may take, so a blocked read fails the test
                        // instead of leaving both threads to wait for each other.
                        release_rx
                            .recv_timeout(Duration::from_secs(60))
                            .expect("release the commit");
                        Ok(())
                    },
                )
            });
            entered_rx
                .recv_timeout(Duration::from_secs(30))
                .expect("the commit reached its authority check");
            let (read_tx, read_rx) = mpsc::channel();
            let reader = &backend;
            let read_id = stored_id.clone();
            scope.spawn(move || {
                read_tx
                    .send((
                        reader.read_payload_range(&read_id, 0, stored.len()),
                        reader.manifest_count(),
                    ))
                    .expect("report the read");
            });
            let (bytes, count) = read_rx
                .recv_timeout(Duration::from_secs(30))
                .expect("a waiting commit must not block reads");
            assert_eq!(bytes.expect("read admitted content"), stored);
            assert_eq!(count, 1, "an open commit is not visible");
            let second = scope.spawn(|| {
                backend.ingest_manifest(&next_manifest, &next_plan, &mut next.as_slice())
            });
            release_tx.send(()).expect("release the commit");
            commit
                .join()
                .expect("commit joins")
                .expect("commit succeeds");
            second
                .join()
                .expect("second commit joins")
                .expect("second commit succeeds");
        });
        assert_eq!(backend.manifest_and_index_counts(), (3, 3));
        assert_eq!(
            backend.total_bytes(),
            (stored.len() + slow.len() + next.len()) as u64
        );
    }
    #[test]
    fn ingest_final_authority_refusal_never_publishes_or_leaks_reservations() {
        let temporary = tempfile::tempdir().unwrap();
        let config = temp_config(&temporary);
        let backend = StorageBackend::new(config.clone()).unwrap();
        let payload = b"all content verified before live authority is revoked";
        let plan = single_file_plan(payload).unwrap();
        let manifest = manifest_builder_for_plan(payload, &plan)
            .pin_policy(PinPolicy::default())
            .build()
            .unwrap();
        let before = index_snapshot(&backend);
        let mut reader = payload.as_slice();
        let mut checked = false;
        let result = backend.ingest_manifest_guarded(
            &manifest,
            &plan,
            &mut reader,
            (None, None),
            &mut |reader| {
                assert!(reader.is_empty(), "all payload must have been consumed");
                checked = true;
                Err(StorageError::Io(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "authority revoked before publication",
                )))
            },
        );
        assert!(checked);
        assert!(matches!(result, Err(StorageError::Io(error))
            if error.kind() == io::ErrorKind::PermissionDenied));
        assert_eq!(backend.manifest_count(), 0);
        assert_eq!(backend.total_bytes(), 0);
        assert_eq!(index_snapshot(&backend), before);
        assert_staging_empty(&backend);
        let state = backend.state.read().unwrap();
        assert_eq!(state.reserved_bytes, 0);
        assert_eq!(state.reserved_pdp_tree_bytes, 0);
        assert!(state.inflight_manifests.is_empty());
        drop(state);
        drop(backend);
        let restarted = StorageBackend::new(config).unwrap();
        assert_eq!(restarted.manifest_count(), 0);
        assert_eq!(restarted.total_bytes(), 0);
        restarted
            .ingest_manifest(&manifest, &plan, &mut payload.as_slice())
            .unwrap();
        assert_eq!(
            restarted.manifest_count(),
            1,
            "refusal released the original reservation"
        );
    }

    #[test]
    fn ingest_manifest_persists_metadata_and_chunks() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let backend = StorageBackend::new(temp_config(&temp_dir)).expect("backend init");
        let payload = b"Hello deterministic SoraFS!";
        let plan = single_file_plan(payload).expect("plan");
        let manifest = manifest_builder_for_plan(payload, &plan)
            .pin_policy(PinPolicy::default())
            .build()
            .expect("manifest");
        let mut reader = &payload[..];
        let manifest_id = backend
            .ingest_manifest(&manifest, &plan, &mut reader)
            .expect("ingest");
        assert_eq!(backend.manifest_count(), 1);
        assert_eq!(backend.total_bytes(), plan.content_length);
        let manifest_digest = manifest.digest().expect("manifest digest");
        let manifest_digest_hex = hex::encode(manifest_digest.as_bytes());
        assert_eq!(manifest_id, manifest_digest_hex);
        assert_eq!(manifest_id.len(), 64, "manifest id must be 64 hex chars");
        let stored = backend.manifest(&manifest_id).expect("manifest stored");
        assert_eq!(stored.chunk_count(), plan.chunks.len());
        assert_eq!(stored.content_length(), plan.content_length);
        let expected_digest: [u8; 32] = *manifest_digest.as_bytes();
        assert_eq!(stored.manifest_digest(), &expected_digest);
        assert_eq!(stored.manifest_id(), manifest_digest_hex);
        for (index, chunk) in plan.chunks.iter().enumerate() {
            let record = stored.chunk(index).expect("chunk metadata");
            assert_eq!(record.offset, chunk.offset);
            assert_eq!(record.length, chunk.length);
            assert_eq!(record.digest, chunk.digest);
            assert!(record.path.exists(), "chunk file must exist on disk");
        }
        let por_tree = stored.por_tree().expect("available payload tree");
        assert_eq!(por_tree.payload_len(), plan.content_length);
        assert_eq!(por_tree.chunks().len(), plan.chunks.len());
        fn assert_frame<T>(bytes: &[u8], name: &str) -> T
        where
            T: norito::NoritoSerialize + for<'de> norito::NoritoDeserialize<'de>,
        {
            assert_eq!(T::nominal_name(), name);
            assert_eq!(T::frame_name(), name);
            assert_eq!(bytes[6..22], norito::schema::identity::frame_hash::<T>());
            let decoded: T = norito::decode_canonical(bytes).expect("actual durable storage frame");
            assert_eq!(norito::encode_canonical(&decoded).unwrap(), bytes);
            let mut wrong_owner = bytes.to_vec();
            wrong_owner[6] ^= 1;
            assert!(matches!(
                norito::decode_canonical::<T>(&wrong_owner),
                Err(norito::Error::SchemaMismatch)
            ));
            assert!(norito::decode_canonical::<T>(&bytes[..bytes.len() - 1]).is_err());
            let mut trailing = bytes.to_vec();
            trailing.push(0);
            assert!(norito::decode_canonical::<T>(&trailing).is_err());
            decoded
        }
        let metadata = fs::read(
            backend
                .manifests_dir
                .join(&manifest_id)
                .join(METADATA_FILE_NAME),
        )
        .unwrap();
        let record = assert_frame::<StoredManifestRecord>(
            &metadata,
            "sorafs_node::store::StoredManifestRecord",
        );
        assert_eq!(record.manifest_id, manifest_id);
        let index = assert_frame::<ManifestIndex>(
            &fs::read(only_index_file(&backend)).unwrap(),
            "sorafs_node::store::ManifestIndex",
        );
        assert_eq!(index.entries.len(), 1);
        assert_eq!(index.entries[0].manifest_id, manifest_id);
        let commitment_bytes = norito::to_bytes(&record.por_commitment).unwrap();
        let commitment = assert_frame::<StoredPorCommitmentV1>(
            &commitment_bytes,
            "sorafs_node::store::StoredPorCommitmentV1",
        );
        assert_eq!(commitment, record.por_commitment);
        let mut expected = blake3::Hasher::new();
        expected.update(POR_COMMITMENT_DIGEST_DOMAIN_V1);
        expected.update(&u64::try_from(commitment_bytes.len()).unwrap().to_le_bytes());
        expected.update(&commitment_bytes);
        assert_eq!(
            commitment.digest().unwrap(),
            *expected.finalize().as_bytes()
        );
    }
    #[test]
    fn ingest_rejects_manifest_por_root_mismatch_without_publication() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let backend = StorageBackend::new(temp_config(&temp_dir)).expect("backend init");
        let payload = b"manifest PoR commitments must bind the provider payload";
        let plan = single_file_plan(payload).expect("plan");
        let mut manifest = test_manifest(payload, &plan, 0x91);
        manifest.por_root[0] ^= 0x80;
        let manifest_id = hex::encode(
            manifest
                .digest()
                .expect("mismatched manifest digest")
                .as_bytes(),
        );
        let mut reader = payload.as_slice();
        let error = backend
            .ingest_manifest(&manifest, &plan, &mut reader)
            .expect_err("mismatched PoR commitment must fail closed");
        assert!(matches!(&error, StorageError::PorRootMismatch));
        assert_eq!(
            error.to_string(),
            "provider PoR root does not match the manifest commitment"
        );
        assert_eq!(backend.manifest_count(), 0);
        assert_eq!(backend.total_bytes(), 0);
        assert_eq!(backend.pdp_tree_memory_bytes(), 0);
        assert_eq!(backend.reserved_pdp_tree_memory_bytes(), 0);
        assert!(backend.manifest(&manifest_id).is_none());
        assert!(!backend.manifests_dir.join(manifest_id).exists());
        assert!(
            fs::read_dir(&backend.manifests_dir)
                .expect("read manifests directory")
                .next()
                .is_none(),
            "a rejected manifest must not publish a manifest directory"
        );
        let state = backend.state.read().expect("storage state");
        assert!(state.inventory.entries().next().is_none());
        assert!(state.inflight_manifests.is_empty());
        assert_eq!(state.reserved_bytes, 0);
        drop(state);
        assert_staging_empty(&backend);
    }
    #[test]
    fn ingest_rejects_raw_and_carv1_payload_digests_without_publication() {
        let payload = b"manifest archive digest domains must remain nontrivially distinct";
        let plan = single_file_plan(payload).expect("plan");
        let canonical_manifest = test_manifest(payload, &plan, 0x92);
        let car_stats = CarWriter::new(&plan, payload)
            .expect("prepare canonical CAR")
            .write_to(io::sink())
            .expect("compute canonical CAR");
        let raw_payload_digest = *plan.payload_digest.as_bytes();
        let car_payload_digest = *car_stats.car_payload_digest.as_bytes();
        assert_eq!(
            canonical_manifest.car_digest,
            *car_stats.car_archive_digest.as_bytes()
        );
        assert_ne!(raw_payload_digest, car_payload_digest);
        assert_ne!(raw_payload_digest, canonical_manifest.car_digest);
        assert_ne!(car_payload_digest, canonical_manifest.car_digest);
        for (label, rejected_digest) in [
            ("raw-payload", raw_payload_digest),
            ("carv1-payload-section", car_payload_digest),
        ] {
            let temp_dir = tempfile::tempdir().expect("create temp dir");
            let backend = StorageBackend::new(temp_config(&temp_dir)).expect("backend init");
            let mut manifest = canonical_manifest.clone();
            manifest.car_digest = rejected_digest;
            let manifest_id = hex::encode(
                manifest
                    .digest()
                    .expect("rejected manifest digest")
                    .as_bytes(),
            );
            let mut reader = payload.as_slice();
            let error = backend
                .ingest_manifest(&manifest, &plan, &mut reader)
                .expect_err("non-archive manifest digest must fail closed");
            assert!(
                matches!(&error, StorageError::ManifestCarArchiveDigestMismatch),
                "{label} digest produced unexpected error: {error}"
            );
            assert_eq!(backend.manifest_count(), 0);
            assert_eq!(backend.total_bytes(), 0);
            assert!(backend.manifest(&manifest_id).is_none());
            assert!(!backend.manifests_dir.join(manifest_id).exists());
            assert_staging_empty(&backend);
        }
    }
    #[test]
    fn ingest_rejects_every_archive_binding_mismatch_without_publication() {
        #[derive(Clone, Copy, Debug)]
        enum BindingMutation {
            ChunkPlan,
            Root,
            DagCodec,
            ArchiveSize,
        }
        let payload = b"every manifest archive binding is independently authoritative";
        let plan = single_file_plan(payload).expect("plan");
        let canonical_manifest = test_manifest(payload, &plan, 0x94);
        for mutation in [
            BindingMutation::ChunkPlan,
            BindingMutation::Root,
            BindingMutation::DagCodec,
            BindingMutation::ArchiveSize,
        ] {
            let temp_dir = tempfile::tempdir().expect("create temp dir");
            let backend = StorageBackend::new(temp_config(&temp_dir)).expect("backend init");
            let mut manifest = canonical_manifest.clone();
            match mutation {
                BindingMutation::ChunkPlan => manifest.chunk_digest_sha3_256[0] ^= 0x80,
                BindingMutation::Root => {
                    *manifest.root_cid.last_mut().expect("non-empty CAR root") ^= 0x80;
                }
                BindingMutation::DagCodec => manifest.dag_codec.0 ^= 0x01,
                BindingMutation::ArchiveSize => manifest.car_size += 1,
            }
            let manifest_id = hex::encode(
                manifest
                    .digest()
                    .expect("mismatched manifest digest")
                    .as_bytes(),
            );
            let mut reader = payload.as_slice();
            let error = backend
                .ingest_manifest(&manifest, &plan, &mut reader)
                .expect_err("archive binding mismatch must fail closed");
            let expected_error = match mutation {
                BindingMutation::ChunkPlan => {
                    matches!(&error, StorageError::ManifestChunkPlanDigestMismatch)
                }
                BindingMutation::Root => {
                    matches!(&error, StorageError::CarArchiveReconstruction { .. })
                }
                BindingMutation::DagCodec => {
                    matches!(&error, StorageError::ManifestDagCodecMismatch { .. })
                }
                BindingMutation::ArchiveSize => {
                    matches!(&error, StorageError::ManifestCarSizeMismatch { .. })
                }
            };
            assert!(
                expected_error,
                "{mutation:?} produced unexpected error: {error}"
            );
            assert_eq!(backend.manifest_count(), 0);
            assert_eq!(backend.total_bytes(), 0);
            assert!(backend.manifest(&manifest_id).is_none());
            assert!(!backend.manifests_dir.join(manifest_id).exists());
            assert_staging_empty(&backend);
        }
    }
    #[cfg(unix)]
    #[test]
    fn staged_car_reconstruction_rejects_symlink_chunks() {
        use std::os::unix::fs::symlink;
        let payload = b"staged CAR reconstruction never follows chunk symlinks";
        let plan = single_file_plan(payload).expect("plan");
        assert_eq!(plan.chunks.len(), 1, "fixture must use one chunk");
        let manifest = test_manifest(payload, &plan, 0x95);
        let planned = &plan.chunks[0];
        let records = vec![StoredChunkRecord {
            file_name: "chunk_00000.bin".to_owned(),
            offset: planned.offset,
            length: planned.length,
            digest: planned.digest,
            role: None,
        }];
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let chunks_dir = temp_dir.path().join("chunks");
        fs::create_dir(&chunks_dir).expect("create staged chunk directory");
        let target = temp_dir.path().join("symlink-target.bin");
        fs::write(&target, payload).expect("write symlink target");
        symlink(&target, chunks_dir.join("chunk_00000.bin")).expect("install staged symlink");
        let error = verify_staged_manifest_car_archive(&manifest, &plan, &records, &chunks_dir)
            .expect_err("staged symlink must fail closed");
        assert!(matches!(
            &error,
            StorageError::CarArchiveReconstruction { .. }
        ));
    }
    #[test]
    fn ingest_manifest_preserves_directory_file_layout() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let backend = StorageBackend::new(temp_config(&temp_dir)).expect("backend init");
        let files = vec![
            FileEntry {
                path: vec!["assets".to_owned(), "app.js".to_owned()],
                data: b"console.log('sorafs');".to_vec(),
            },
            FileEntry {
                path: vec!["index.html".to_owned()],
                data: b"<!doctype html><title>SoraFS</title>".to_vec(),
            },
        ];
        let (plan, payload) =
            CarBuildPlan::from_files_with_profile(files, sorafs_chunker::ChunkProfile::DEFAULT)
                .expect("directory plan");
        let manifest = manifest_builder_for_plan(&payload, &plan)
            .pin_policy(PinPolicy::default())
            .build()
            .expect("manifest");
        let mut reader = payload.as_slice();
        let manifest_id = backend
            .ingest_manifest(&manifest, &plan, &mut reader)
            .expect("ingest directory payload");
        let stored = backend.manifest(&manifest_id).expect("stored manifest");
        assert_eq!(stored.files().len(), plan.files.len());
        for (stored_file, planned_file) in stored.files().iter().zip(&plan.files) {
            assert_eq!(stored_file.path, planned_file.path);
            assert_eq!(stored_file.size, planned_file.size);
            assert_eq!(stored_file.first_chunk, planned_file.first_chunk);
            assert_eq!(stored_file.chunk_count, planned_file.chunk_count);
        }
        let rebuilt_plan = stored.to_car_plan(sorafs_chunker::ChunkProfile::DEFAULT);
        assert_eq!(rebuilt_plan.files, plan.files);
        drop(backend);
        let reloaded = StorageBackend::new(temp_config(&temp_dir)).expect("reload backend");
        let stored_reloaded = reloaded.manifest(&manifest_id).expect("reloaded manifest");
        assert_eq!(stored_reloaded.files(), stored.files());
        assert_eq!(
            stored_reloaded.file_by_path(&["assets".to_owned(), "app.js".to_owned()]),
            stored.file_by_path(&["assets".to_owned(), "app.js".to_owned()])
        );
    }
    #[test]
    fn capacity_enforced() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let mut config = temp_config(&temp_dir);
        config = StorageConfig::builder()
            .enabled(true)
            .data_dir(config.data_dir().clone())
            .max_capacity_bytes(iroha_config::base::util::Bytes(16))
            .build();
        let backend = StorageBackend::new(config).expect("backend init");
        let payload = b"this payload is definitely longer than sixteen bytes";
        let plan = single_file_plan(payload).expect("plan");
        let manifest = manifest_builder_for_plan(payload, &plan)
            .pin_policy(PinPolicy::default())
            .build()
            .expect("manifest");
        let mut reader = &payload[..];
        let err = backend
            .ingest_manifest(&manifest, &plan, &mut reader)
            .expect_err("should exceed capacity");
        match err {
            StorageError::CapacityExceeded { .. } => {}
            other => panic!("unexpected error: {other:?}"),
        }
    }
    #[test]
    fn read_payload_range_returns_expected_bytes() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let backend = StorageBackend::new(temp_config(&temp_dir)).expect("backend init");
        let payload = b"The five boxing wizards jump quickly";
        let plan = single_file_plan(payload).expect("plan");
        let manifest = manifest_builder_for_plan(payload, &plan)
            .pin_policy(PinPolicy::default())
            .build()
            .expect("manifest");
        let mut reader = &payload[..];
        let manifest_id = backend
            .ingest_manifest(&manifest, &plan, &mut reader)
            .expect("ingest");
        let slice = backend
            .read_payload_range(&manifest_id, 4, 5)
            .expect("read range");
        assert_eq!(slice, b"five "[..]);
    }
    #[test]
    fn read_payload_range_uses_global_indices_beyond_the_first_chunk() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let backend = StorageBackend::new(temp_config(&temp_dir)).expect("backend init");
        let payload: Vec<u8> = (0..(ChunkProfile::DEFAULT.max_size + 4_096))
            .map(|index| (index % 251) as u8)
            .collect();
        let plan = single_file_plan(&payload).expect("plan");
        assert!(plan.chunks.len() >= 2, "fixture must span chunks");
        let manifest = manifest_builder_for_plan(&payload, &plan)
            .pin_policy(PinPolicy::default())
            .build()
            .expect("manifest");
        let mut reader = payload.as_slice();
        let manifest_id = backend
            .ingest_manifest(&manifest, &plan, &mut reader)
            .expect("ingest");
        let second_offset = plan.chunks[1].offset;
        let later_offset = second_offset + 7;
        let later = backend
            .read_payload_range(&manifest_id, later_offset, 32)
            .expect("read inside a later chunk");
        assert_eq!(
            later,
            payload[later_offset as usize..later_offset as usize + 32]
        );
        let cross_offset = second_offset - 16;
        let cross = backend
            .read_payload_range(&manifest_id, cross_offset, 32)
            .expect("read across a chunk boundary");
        assert_eq!(
            cross,
            payload[cross_offset as usize..cross_offset as usize + 32]
        );
    }
    #[test]
    fn chunk_slice_returns_expected_metadata() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let backend = StorageBackend::new(temp_config(&temp_dir)).expect("backend init");
        let payload = vec![0xAA; 64 * 3];
        let plan = single_file_plan(&payload).expect("plan");
        let manifest = manifest_builder_for_plan(&payload, &plan)
            .pin_policy(PinPolicy::default())
            .build()
            .expect("manifest");
        let mut reader = &payload[..];
        let manifest_id = backend
            .ingest_manifest(&manifest, &plan, &mut reader)
            .expect("ingest");
        let stored = backend.manifest(&manifest_id).expect("stored manifest");
        let slice = stored.chunk_slice(0, payload.len()).expect("chunk slice");
        assert_eq!(slice.chunk_count(), plan.chunks.len());
        assert_eq!(slice.start_index, 0);
        assert_eq!(slice.end_index, plan.chunks.len().saturating_sub(1));
        for (record, expected) in slice.chunks.iter().zip(&plan.chunks) {
            assert_eq!(record.offset, expected.offset);
            assert_eq!(record.length, expected.length);
            assert_eq!(record.digest, expected.digest);
        }
    }
    #[test]
    fn attach_stripe_layout_persists_roles() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let backend = StorageBackend::new(temp_config(&temp_dir)).expect("backend init");
        let payload = b"stripe layout payload";
        let plan = single_file_plan(payload).expect("plan");
        let manifest = manifest_builder_for_plan(payload, &plan)
            .pin_policy(PinPolicy::default())
            .build()
            .expect("manifest");
        let mut reader = &payload[..];
        let manifest_id = backend
            .ingest_manifest(&manifest, &plan, &mut reader)
            .expect("ingest");
        let layout = DaStripeLayout {
            total_stripes: 1,
            shards_per_stripe: plan.chunks.len() as u32,
            row_parity_stripes: 0,
        };
        let chunk_roles: Vec<ChunkRoleMetadata> = plan
            .chunks
            .iter()
            .enumerate()
            .map(|(idx, _)| ChunkRoleMetadata {
                role: ChunkRole::Data,
                group_id: idx as u32,
            })
            .collect();
        backend
            .attach_stripe_layout(&manifest_id, layout, chunk_roles.clone())
            .expect("attach layout");
        let stored = backend.manifest(&manifest_id).expect("stored manifest");
        assert_eq!(stored.stripe_layout(), Some(&layout));
        for (chunk, role) in stored.chunk_files.iter().zip(&chunk_roles) {
            assert_eq!(chunk.role, Some(role.role));
            assert_eq!(chunk.group_id, Some(role.group_id));
        }
        // Reload to ensure metadata persisted on disk.
        drop(backend);
        let reloaded = StorageBackend::new(temp_config(&temp_dir)).expect("reload");
        let stored_reloaded = reloaded.manifest(&manifest_id).expect("stored manifest");
        assert_eq!(stored_reloaded.stripe_layout(), Some(&layout));
        for (chunk, role) in stored_reloaded.chunk_files.iter().zip(chunk_roles) {
            assert_eq!(chunk.role, Some(role.role));
            assert_eq!(chunk.group_id, Some(role.group_id));
        }
    }
    #[test]
    fn attach_stripe_layout_rejects_mismatched_lengths() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let backend = StorageBackend::new(temp_config(&temp_dir)).expect("backend init");
        let payload = b"role length check";
        let plan = single_file_plan(payload).expect("plan");
        let manifest = manifest_builder_for_plan(payload, &plan)
            .pin_policy(PinPolicy::default())
            .build()
            .expect("manifest");
        let mut reader = &payload[..];
        let manifest_id = backend
            .ingest_manifest(&manifest, &plan, &mut reader)
            .expect("ingest");
        let layout = DaStripeLayout {
            total_stripes: 1,
            shards_per_stripe: plan.chunks.len() as u32,
            row_parity_stripes: 0,
        };
        let err = backend
            .attach_stripe_layout(&manifest_id, layout, Vec::new())
            .expect_err("mismatched roles should error");
        matches!(
            err,
            StorageError::ChunkRoleLengthMismatch {
                expected: _,
                actual: _
            }
        );
    }
    #[test]
    fn attach_stripe_layout_does_not_mutate_memory_when_persistence_fails() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let payload = b"stripe metadata failure payload";
        let (_config, backend, manifest_id) = ingest_test_payload(&temp_dir, payload, 0xD1);
        let before = backend.manifest(&manifest_id).expect("stored manifest");
        let metadata_path = backend
            .manifests_dir
            .join(&manifest_id)
            .join(METADATA_FILE_NAME);
        fs::remove_file(&metadata_path).expect("remove metadata file");
        fs::create_dir(&metadata_path).expect("block metadata replacement");
        let layout = DaStripeLayout {
            total_stripes: 1,
            shards_per_stripe: before.chunk_count() as u32,
            row_parity_stripes: 0,
        };
        let roles = (0..before.chunk_count())
            .map(|index| ChunkRoleMetadata {
                role: ChunkRole::Data,
                group_id: index as u32,
            })
            .collect();
        assert!(matches!(
            backend.attach_stripe_layout(&manifest_id, layout, roles),
            Err(StorageError::Io(_))
        ));
        let after = backend.manifest(&manifest_id).expect("stored manifest");
        assert_eq!(after.stripe_layout(), before.stripe_layout());
        assert_eq!(after.chunk_files, before.chunk_files);
    }
    #[test]
    fn attach_plan_metadata_validates_plan_and_commits_only_after_persistence() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let payload = b"logical file metadata payload";
        let (_config, backend, manifest_id) = ingest_test_payload(&temp_dir, payload, 0xD2);
        let before = backend.manifest(&manifest_id).expect("stored manifest");
        let mut mismatched_chunks = single_file_plan(payload).expect("plan");
        mismatched_chunks.chunks[0].digest[0] ^= 1;
        assert!(matches!(
            backend.attach_plan_metadata(&manifest_id, &mismatched_chunks, None, None),
            Err(StorageError::ManifestExists { .. })
        ));
        let mut invalid_path = single_file_plan(payload).expect("plan");
        invalid_path.files[0].path = vec!["..".to_owned()];
        assert!(matches!(
            backend.attach_plan_metadata(&manifest_id, &invalid_path, None, None),
            Err(StorageError::InvalidFileLayout { .. })
        ));
        let mut updated_plan = single_file_plan(payload).expect("plan");
        updated_plan.files[0].path = vec!["index.html".to_owned()];
        assert!(matches!(
            backend.attach_plan_metadata(&manifest_id, &updated_plan, None, None),
            Err(StorageError::InvalidFileLayout { .. })
        ));
        let original_plan = single_file_plan(payload).expect("plan");
        let metadata_path = backend
            .manifests_dir
            .join(&manifest_id)
            .join(METADATA_FILE_NAME);
        fs::remove_file(&metadata_path).expect("remove metadata file");
        fs::create_dir(&metadata_path).expect("block metadata replacement");
        assert!(matches!(
            backend.attach_plan_metadata(&manifest_id, &original_plan, None, None),
            Err(StorageError::Io(_))
        ));
        let after = backend.manifest(&manifest_id).expect("stored manifest");
        assert_eq!(after.files(), before.files());
        assert_eq!(after.chunk_files, before.chunk_files);
    }
    #[test]
    fn chunk_slice_rejects_misaligned_range() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let backend = StorageBackend::new(temp_config(&temp_dir)).expect("backend init");
        let payload = vec![0xBB; 128];
        let plan = single_file_plan(&payload).expect("plan");
        let manifest = manifest_builder_for_plan(&payload, &plan)
            .pin_policy(PinPolicy::default())
            .build()
            .expect("manifest");
        let mut reader = &payload[..];
        let manifest_id = backend
            .ingest_manifest(&manifest, &plan, &mut reader)
            .expect("ingest");
        let stored = backend.manifest(&manifest_id).expect("stored manifest");
        let err = stored
            .chunk_slice(1, 4)
            .expect_err("misaligned slice must fail");
        assert!(matches!(err, StorageError::RangeOutOfBounds { .. }));
    }
    #[test]
    fn load_manifest_round_trips_original_manifest() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let backend = StorageBackend::new(temp_config(&temp_dir)).expect("backend init");
        let payload = b"manifest payload round trip bytes";
        let plan = single_file_plan(payload).expect("plan");
        let manifest = manifest_builder_for_plan(payload, &plan)
            .pin_policy(PinPolicy::default())
            .build()
            .expect("manifest");
        let mut reader = &payload[..];
        let manifest_id = backend
            .ingest_manifest(&manifest, &plan, &mut reader)
            .expect("ingest");
        let stored = backend.manifest(&manifest_id).expect("stored manifest");
        let decoded = stored.load_manifest().expect("load manifest");
        assert_eq!(decoded, manifest);
        assert_eq!(
            stored
                .load_manifest_bytes()
                .expect("load canonical manifest bytes"),
            norito::to_bytes(&manifest).expect("encode canonical manifest")
        );
    }
    #[test]
    fn retention_epoch_persists_in_metadata() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let backend = StorageBackend::new(temp_config(&temp_dir)).expect("backend init");
        let payload = b"retention epoch persistence";
        let plan = single_file_plan(payload).expect("plan");
        let mut policy = PinPolicy::default();
        policy.retention_epoch = 200;
        let manifest = manifest_builder_for_plan(payload, &plan)
            .pin_policy(policy)
            .add_metadata(
                sorafs_manifest::retention::RETENTION_DEAL_END_EPOCH_KEY,
                "150",
            )
            .add_metadata(
                sorafs_manifest::retention::RETENTION_GOVERNANCE_CAP_EPOCH_KEY,
                "180",
            )
            .build()
            .expect("manifest");
        let mut reader = &payload[..];
        let manifest_id = backend
            .ingest_manifest(&manifest, &plan, &mut reader)
            .expect("ingest");
        let stored = backend.manifest(&manifest_id).expect("stored");
        assert_eq!(stored.retention_epoch(), 150);
        let source = stored.retention_source().expect("retention source");
        assert_eq!(
            source.sources,
            vec![sorafs_manifest::retention::RetentionSourceKindV1::DealEnd]
        );
        drop(backend);
        let reloaded = StorageBackend::new(temp_config(&temp_dir)).expect("reload");
        let stored_reloaded = reloaded.manifest(&manifest_id).expect("stored manifest");
        assert_eq!(stored_reloaded.retention_epoch(), 150);
        let source_reloaded = stored_reloaded
            .retention_source()
            .expect("retention source");
        assert_eq!(
            source_reloaded.sources,
            vec![sorafs_manifest::retention::RetentionSourceKindV1::DealEnd]
        );
    }
    #[test]
    fn restart_rejects_noncanonical_or_unbound_retention_sources() {
        for case in 0..4_u8 {
            let temp_dir = tempfile::tempdir().expect("create temp dir");
            let (config, backend, manifest_id) =
                ingest_test_payload(&temp_dir, b"retention source tamper", 0xB0 + case);
            match case {
                0 => {
                    rewrite_manifest_record(&backend, &manifest_id, |record| {
                        record
                            .retention_source
                            .as_mut()
                            .expect("retention source")
                            .effective_epoch = 1;
                    });
                }
                1 => {
                    rewrite_manifest_record(&backend, &manifest_id, |record| {
                        record.retention_source = None;
                    });
                }
                2 => {
                    rewrite_manifest_index(&backend, |index| {
                        index.entries[0]
                            .retention_source
                            .as_mut()
                            .expect("retention source")
                            .version ^= 1;
                    });
                }
                3 => {
                    let rewrite_source = |source: &mut RetentionSourceV1| {
                        source.pin_policy_epoch = 7;
                        source.effective_epoch = 7;
                        source.sources =
                            vec![sorafs_manifest::retention::RetentionSourceKindV1::PinPolicy];
                    };
                    rewrite_manifest_record(&backend, &manifest_id, |record| {
                        record.retention_epoch = 7;
                        rewrite_source(record.retention_source.as_mut().expect("retention source"));
                    });
                    rewrite_manifest_index(&backend, |index| {
                        index.entries[0].retention_epoch = 7;
                        rewrite_source(
                            index.entries[0]
                                .retention_source
                                .as_mut()
                                .expect("retention source"),
                        );
                    });
                }
                _ => unreachable!("bounded test case"),
            }
            drop(backend);
            assert!(matches!(
                StorageBackend::new(config),
                Err(StorageError::CorruptStorageState { .. })
            ));
        }
    }
    #[test]
    fn offline_payload_verification_preserves_access_metadata_across_chunks() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let payload: Vec<u8> = (0..ChunkProfile::DEFAULT.max_size + 4096)
            .map(|index| (index % 251) as u8)
            .collect();
        let (_config, backend, manifest_id) = ingest_test_payload(&temp_dir, &payload, 0xC1);
        let stored = backend.manifest(&manifest_id).expect("stored manifest");
        assert!(stored.chunk_count() >= 2);
        let metadata_path = stored
            .manifest_path()
            .parent()
            .expect("manifest dir")
            .join(METADATA_FILE_NAME);
        let before_metadata = fs::read(&metadata_path).expect("metadata before");
        let before_index = index_snapshot(&backend);
        let before_modified = fs::metadata(&metadata_path)
            .expect("metadata stat")
            .modified()
            .expect("modified");
        for _ in 0..2 {
            backend
                .verify_offline_payload(&manifest_id, &mut payload.as_slice())
                .expect("verify full offline payload");
        }
        assert_eq!(
            fs::read(&metadata_path).expect("metadata after"),
            before_metadata
        );
        assert_eq!(index_snapshot(&backend), before_index);
        assert_eq!(
            fs::metadata(&metadata_path)
                .expect("metadata stat")
                .modified()
                .expect("modified"),
            before_modified
        );
        assert_eq!(
            backend
                .manifest(&manifest_id)
                .expect("manifest")
                .last_access(),
            stored.last_access()
        );
    }
    #[test]
    fn offline_payload_verification_rejects_source_and_stored_integrity_failures() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let payload: Vec<u8> = (0..ChunkProfile::DEFAULT.max_size + 4096)
            .map(|index| (index % 251) as u8)
            .collect();
        let (_config, backend, manifest_id) = ingest_test_payload(&temp_dir, &payload, 0xC2);
        let mut wrong = payload.clone();
        *wrong.last_mut().expect("payload") ^= 1;
        assert!(matches!(
            backend.verify_offline_payload(&manifest_id, &mut wrong.as_slice()),
            Err(StorageError::ChunkDigestMismatch { .. })
        ));
        assert!(
            matches!(backend.verify_offline_payload(&manifest_id, &mut &payload[..payload.len() - 1]),
            Err(StorageError::Io(error)) if error.kind() == io::ErrorKind::UnexpectedEof)
        );
        let mut trailing = payload.clone();
        trailing.push(0);
        assert!(
            matches!(backend.verify_offline_payload(&manifest_id, &mut trailing.as_slice()),
            Err(StorageError::Io(error)) if error.kind() == io::ErrorKind::InvalidData)
        );
        let stored = backend.manifest(&manifest_id).expect("stored manifest");
        let chunk = stored.chunk_files.last().expect("last chunk");
        let original = fs::read(&chunk.path).expect("chunk bytes");
        let mut corrupt = original.clone();
        corrupt[0] ^= 1;
        fs::write(&chunk.path, &corrupt).expect("corrupt stored chunk");
        assert!(matches!(
            backend.verify_offline_payload(&manifest_id, &mut payload.as_slice()),
            Err(StorageError::ChunkStore(
                ChunkStoreError::DigestMismatch { .. }
            ))
        ));
        fs::write(&chunk.path, &original[..original.len() - 1]).expect("truncate chunk");
        assert!(matches!(
            backend.verify_offline_payload(&manifest_id, &mut payload.as_slice()),
            Err(StorageError::ChunkStore(
                ChunkStoreError::LengthMismatch { .. }
            ))
        ));
        #[cfg(unix)]
        {
            let other = temp_dir.path().join("other-chunk");
            fs::write(&other, &original).expect("other chunk");
            fs::remove_file(&chunk.path).expect("remove chunk");
            std::os::unix::fs::symlink(&other, &chunk.path).expect("substitute symlink");
            assert!(
                backend
                    .verify_offline_payload(&manifest_id, &mut payload.as_slice())
                    .is_err()
            );
        }
    }
    #[test]
    fn offline_payload_verification_holds_retirement_lease_until_stream_finishes() {
        let _serial = MANIFEST_IO_WRITE_WAIT_TEST_SERIAL
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let payload = b"offline verification holds one lifecycle lease";
        let (_config, backend, manifest_id) = ingest_test_payload(&temp_dir, payload, 0xC3);
        let backend = Arc::new(backend);
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let verifier_backend = Arc::clone(&backend);
        let verifier_id = manifest_id.clone();
        let verifier = thread::spawn(move || {
            let mut expected = GatedReader {
                bytes: Cursor::new(payload.to_vec()),
                entered: Some(entered_tx),
                release: release_rx,
                fail_after_release: false,
            };
            verifier_backend.verify_offline_payload(&verifier_id, &mut expected)
        });
        entered_rx
            .recv_timeout(Duration::from_secs(30))
            .expect("verification entered lease");
        let (waiting_tx, waiting_rx) = mpsc::channel();
        *MANIFEST_IO_WRITE_WAIT_TEST_HOOK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            Some(ManifestIoWriteWaitTestHook {
                manifest_id: manifest_id.clone(),
                waiting: waiting_tx,
            });
        let (done_tx, done_rx) = mpsc::channel();
        let eviction_backend = Arc::clone(&backend);
        let eviction_id = manifest_id.clone();
        let eviction = thread::spawn(move || {
            done_tx
                .send(eviction_backend.evict_manifest(&eviction_id))
                .expect("eviction result");
        });
        waiting_rx
            .recv_timeout(Duration::from_secs(30))
            .expect("eviction waits for lease");
        assert!(matches!(done_rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
        assert!(matches!(
            backend.verify_offline_payload(&manifest_id, &mut payload.as_slice()),
            Err(StorageError::ManifestRetirementInProgress { .. })
        ));
        release_tx.send(()).expect("release expected stream");
        verifier
            .join()
            .expect("verification joins")
            .expect("verification succeeds");
        assert_eq!(
            done_rx
                .recv_timeout(Duration::from_secs(30))
                .expect("eviction completes")
                .expect("eviction succeeds"),
            payload.len() as u64
        );
        eviction.join().expect("eviction joins");
    }
    #[test]
    fn last_access_is_volatile_and_reads_do_not_write_metadata() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let backend = StorageBackend::new(temp_config(&temp_dir)).expect("backend init");
        let payload = b"last access persistence";
        let plan = single_file_plan(payload).expect("plan");
        let manifest = manifest_builder_for_plan(payload, &plan)
            .pin_policy(PinPolicy::default())
            .build()
            .expect("manifest");
        let mut reader = &payload[..];
        let manifest_id = backend
            .ingest_manifest(&manifest, &plan, &mut reader)
            .expect("ingest");
        let stored = backend.manifest(&manifest_id).expect("stored");
        let initial_access = stored.last_access();
        assert!(initial_access > 0);
        let index_before = index_snapshot(&backend);
        let metadata_path = stored.manifest_path().with_file_name(METADATA_FILE_NAME);
        let metadata_before = fs::read(&metadata_path).expect("durable manifest before read");
        let _slice = backend
            .read_payload_range(&manifest_id, 0, 4)
            .expect("read");
        let updated = backend.manifest(&manifest_id).expect("stored");
        assert!(updated.last_access() > initial_access);
        assert_eq!(index_snapshot(&backend), index_before);
        assert_eq!(fs::read(&metadata_path).unwrap(), metadata_before);
        drop(backend);
        let reloaded = StorageBackend::new(temp_config(&temp_dir)).expect("reload");
        let stored_reloaded = reloaded.manifest(&manifest_id).expect("stored");
        assert_eq!(stored_reloaded.last_access(), initial_access);
    }
    #[test]
    fn evict_manifest_removes_files_and_updates_index() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let backend = StorageBackend::new(temp_config(&temp_dir)).expect("backend init");
        let payload = b"payload for eviction";
        let plan = single_file_plan(payload).expect("plan");
        let manifest = manifest_builder_for_plan(payload, &plan)
            .pin_policy(PinPolicy::default())
            .build()
            .expect("manifest");
        let mut reader = &payload[..];
        let manifest_id = backend
            .ingest_manifest(&manifest, &plan, &mut reader)
            .expect("ingest");
        let stored = backend.manifest(&manifest_id).expect("stored");
        let manifest_dir = stored.manifest_path().parent().expect("manifest dir");
        assert!(manifest_dir.exists());
        let freed = backend
            .evict_manifest(&manifest_id)
            .expect("evict manifest");
        assert_eq!(freed, plan.content_length);
        assert!(backend.manifest(&manifest_id).is_none());
        assert_eq!(backend.manifest_count(), 0);
        assert_eq!(backend.total_bytes(), 0);
        assert!(!manifest_dir.exists());
        drop(backend);
        let reloaded = StorageBackend::new(temp_config(&temp_dir)).expect("reload");
        assert_eq!(reloaded.manifest_count(), 0);
    }
    #[test]
    fn admitted_payload_lease_defers_and_redacts_later_chunk_io_failure_after_progress() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let payload: Vec<u8> = (0..(ChunkProfile::DEFAULT.max_size + 4_096))
            .map(|index| (index % 251) as u8)
            .collect();
        let (_config, backend, manifest_id) = ingest_test_payload(&temp_dir, &payload, 0xD0);
        let stored = backend.manifest(&manifest_id).expect("stored manifest");
        assert!(stored.chunk_files.len() >= 2, "fixture must span chunks");
        let first_chunk_len = stored.chunk_files[0].length as usize;
        let second_chunk_path = stored.chunk_files[1].path.clone();
        fs::remove_file(&second_chunk_path).expect("remove later chunk fixture");
        let manifest_digest = *stored.manifest_digest();
        let schedulers =
            StorageSchedulersRuntime::new(crate::scheduler::StorageSchedulerConfig::default());
        backend
            .with_admitted_payload_read_lease_by_digest(&manifest_digest, &schedulers, |lease| {
                let mut reader = lease.open_reader().expect("open admitted payload reader");
                let mut output = vec![0_u8; first_chunk_len + 1];
                let read = reader
                    .read(&mut output)
                    .expect("first chunk is returned as a successful short read");
                assert_eq!(read, first_chunk_len);
                assert_eq!(&output[..read], &payload[..read]);
                assert_eq!(reader.offset, first_chunk_len as u64);
                let error = reader
                    .read(&mut output[first_chunk_len..])
                    .expect_err("later unavailable chunk fails before making progress");
                assert_eq!(error.kind(), io::ErrorKind::NotFound);
                assert_eq!(reader.offset, first_chunk_len as u64);
                assert!(
                    !error
                        .to_string()
                        .contains(&second_chunk_path.display().to_string())
                );
            })
            .expect("acquire admitted payload lease")
            .expect("admitted manifest remains present");
    }
    #[test]
    fn admitted_payload_read_errors_preserve_transient_class_without_details() {
        let transient = admitted_payload_chunk_error(ChunkStoreError::Io(io::Error::new(
            io::ErrorKind::TimedOut,
            "secret storage path and backend detail",
        )));
        assert_eq!(transient.kind(), io::ErrorKind::TimedOut);
        assert!(!transient.to_string().contains("secret storage path"));
        let truncated = admitted_payload_chunk_error(ChunkStoreError::Io(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "secret truncated-file detail",
        )));
        assert_eq!(truncated.kind(), io::ErrorKind::InvalidData);
        assert!(!truncated.to_string().contains("secret truncated-file"));
        let integrity =
            admitted_payload_chunk_error(ChunkStoreError::DigestMismatch { chunk_index: 7 });
        assert_eq!(integrity.kind(), io::ErrorKind::InvalidData);
        assert_eq!(
            admitted_payload_scheduler_error().kind(),
            io::ErrorKind::WouldBlock
        );
    }
    #[test]
    fn file_by_path_finds_every_stored_file_and_nothing_else() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let backend = StorageBackend::new(temp_config(&temp_dir)).expect("backend init");
        let names = [
            vec!["a"],
            vec!["assets", "app.js"],
            vec!["assets", "z", "deep.css"],
            vec!["index.html"],
        ];
        let entries = names
            .iter()
            .map(|path| sorafs_car::FileEntry {
                path: path.iter().map(|part| (*part).to_owned()).collect(),
                data: path.concat().into_bytes(),
            })
            .collect();
        let (plan, payload) = CarBuildPlan::from_files(entries).expect("plan");
        let manifest = test_manifest(&payload, &plan, 0xD8);
        let manifest_id = backend
            .ingest_manifest(&manifest, &plan, &mut payload.as_slice())
            .expect("ingest");
        let stored = backend.manifest(&manifest_id).expect("stored manifest");
        assert_eq!(stored.files().len(), names.len());
        for file in stored.files() {
            assert_eq!(stored.file_by_path(&file.path), Some(file));
        }
        for absent in [vec![], vec!["assets"], vec!["assets", "b"], vec!["zz"]] {
            let absent = absent.into_iter().map(str::to_owned).collect::<Vec<_>>();
            assert_eq!(stored.file_by_path(&absent), None);
        }
    }
    #[test]
    fn manifest_retirement_intent_is_exclusive_and_released() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let payload = b"retirement intent excludes concurrent eviction";
        let (_config, backend, manifest_id) = ingest_test_payload(&temp_dir, payload, 0xCF);
        let intent = backend
            .begin_manifest_retirement(&manifest_id)
            .expect("install retirement intent");
        assert!(matches!(
            backend.evict_manifest(&manifest_id),
            Err(StorageError::ManifestRetirementInProgress { manifest_id: rejected })
                if rejected == manifest_id
        ));
        drop(intent);
        assert_eq!(
            backend
                .evict_manifest(&manifest_id)
                .expect("retirement can resume after intent release"),
            payload.len() as u64
        );
    }
    #[test]
    fn eviction_waits_for_active_manifest_io_lease() {
        let _serial = MANIFEST_IO_WRITE_WAIT_TEST_SERIAL
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let payload = b"active readers must not race eviction";
        let (_config, backend, manifest_id) = ingest_test_payload(&temp_dir, payload, 0xD1);
        let backend = Arc::new(backend);
        let stored = backend.manifest(&manifest_id).expect("stored manifest");
        let manifest_digest = *stored.manifest_digest();
        let (lease_entered_tx, lease_entered_rx) = mpsc::channel();
        let (lease_release_tx, lease_release_rx) = mpsc::channel();
        let lease_backend = Arc::clone(&backend);
        let lease_worker = thread::spawn(move || {
            let schedulers =
                StorageSchedulersRuntime::new(crate::scheduler::StorageSchedulerConfig::default());
            lease_backend
                .with_admitted_payload_read_lease_by_digest(
                    &manifest_digest,
                    &schedulers,
                    |lease| {
                        let mut reader = lease.open_reader().expect("open leased payload reader");
                        lease_entered_tx
                            .send(())
                            .expect("announce admitted payload lease");
                        lease_release_rx
                            .recv()
                            .expect("release admitted payload lease");
                        let mut bytes = Vec::new();
                        reader
                            .read_to_end(&mut bytes)
                            .expect("read lifecycle-leased payload");
                        bytes
                    },
                )
                .expect("acquire admitted payload lease")
                .expect("admitted manifest remains present")
        });
        lease_entered_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("admitted payload lease becomes active");
        let (done_tx, done_rx) = mpsc::channel();
        let (write_waiting_tx, write_waiting_rx) = mpsc::channel();
        *MANIFEST_IO_WRITE_WAIT_TEST_HOOK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            Some(ManifestIoWriteWaitTestHook {
                manifest_id: manifest_id.clone(),
                waiting: write_waiting_tx,
            });
        let worker_backend = Arc::clone(&backend);
        let worker_manifest_id = manifest_id.clone();
        let worker = thread::spawn(move || {
            let result = worker_backend.evict_manifest(&worker_manifest_id);
            done_tx.send(result).expect("send eviction result");
        });
        write_waiting_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("eviction worker waits for the manifest I/O lease");
        assert!(
            backend.state.try_read().is_ok(),
            "eviction must release global state before waiting for manifest I/O"
        );
        assert!(
            backend.manifest(&manifest_id).is_some(),
            "eviction waiting on manifest I/O must not monopolize global storage state"
        );
        assert!(matches!(
            stored.load_manifest_bytes(),
            Err(StorageError::ManifestRetirementInProgress { manifest_id: rejected })
                if rejected == manifest_id
        ));
        let schedulers =
            StorageSchedulersRuntime::new(crate::scheduler::StorageSchedulerConfig::default());
        assert!(
            backend
                .with_admitted_payload_read_lease_by_digest(&manifest_digest, &schedulers, |_| (),)
                .expect("retirement-window lookup is fail closed")
                .is_none(),
            "retirement intent must reject new leases while existing readers drain"
        );
        assert!(
            matches!(done_rx.try_recv(), Err(mpsc::TryRecvError::Empty)),
            "eviction must remain blocked while a reader holds the manifest lease"
        );
        lease_release_tx
            .send(())
            .expect("release admitted payload lease");
        assert_eq!(
            lease_worker.join().expect("lease worker joins"),
            payload,
            "the reader remains usable until its callback-scoped lease returns"
        );
        assert_eq!(
            done_rx
                .recv_timeout(Duration::from_secs(2))
                .expect("eviction must finish after releasing the reader")
                .expect("eviction succeeds"),
            payload.len() as u64
        );
        worker.join().expect("eviction worker joins");
        assert!(backend.manifest(&manifest_id).is_none());
    }
    #[test]
    fn access_metadata_update_cannot_resurrect_evicted_manifest() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let payload = b"access metadata must share the manifest lifecycle lease";
        let (_config, backend, manifest_id) = ingest_test_payload(&temp_dir, payload, 0xD2);
        let manifest_dir = backend.manifests_dir.join(&manifest_id);
        let backend = Arc::new(backend);
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let access_backend = Arc::clone(&backend);
        let access_manifest_id = manifest_id.clone();
        let access = thread::spawn(move || {
            access_backend.with_manifest_for_access(&access_manifest_id, |_| {
                entered_tx.send(()).expect("announce active access");
                release_rx.recv().expect("release active access");
                Ok(())
            })
        });
        entered_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("access operation enters protected section");
        let (evicted_tx, evicted_rx) = mpsc::channel();
        let evict_backend = Arc::clone(&backend);
        let evict_manifest_id = manifest_id.clone();
        let eviction = thread::spawn(move || {
            evicted_tx
                .send(evict_backend.evict_manifest(&evict_manifest_id))
                .expect("send eviction result");
        });
        assert!(
            matches!(
                evicted_rx.recv_timeout(Duration::from_millis(50)),
                Err(mpsc::RecvTimeoutError::Timeout)
            ),
            "eviction must wait for access metadata and payload work"
        );
        release_tx.send(()).expect("release access operation");
        access
            .join()
            .expect("access worker joins")
            .expect("access succeeds");
        evicted_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("eviction completes")
            .expect("eviction succeeds");
        eviction.join().expect("eviction worker joins");
        assert!(!manifest_dir.exists());
        assert!(backend.manifest(&manifest_id).is_none());
    }
    #[test]
    fn to_car_plan_matches_stored_chunks() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let backend = StorageBackend::new(temp_config(&temp_dir)).expect("backend init");
        let payload = vec![0xCC; 96];
        let plan = single_file_plan(&payload).expect("plan");
        let manifest = manifest_builder_for_plan(&payload, &plan)
            .pin_policy(PinPolicy::default())
            .build()
            .expect("manifest");
        let mut reader = &payload[..];
        let manifest_id = backend
            .ingest_manifest(&manifest, &plan, &mut reader)
            .expect("ingest");
        let stored = backend.manifest(&manifest_id).expect("stored manifest");
        let rebuilt = stored.to_car_plan(sorafs_chunker::ChunkProfile::DEFAULT);
        assert_eq!(rebuilt.chunk_profile, plan.chunk_profile);
        assert_eq!(rebuilt.content_length, plan.content_length);
        assert_eq!(rebuilt.chunks, plan.chunks);
        assert_eq!(rebuilt.payload_digest, plan.payload_digest);
        assert_eq!(rebuilt.files, plan.files);
    }
    #[test]
    fn sample_por_returns_proofs() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let backend = StorageBackend::new(temp_config(&temp_dir)).expect("backend init");
        let payload = (0..(sorafs_car::POR_LEAF_SIZE * 4 + 17))
            .map(|index| u8::try_from(index % 251).expect("fixture byte"))
            .collect::<Vec<_>>();
        let plan = single_file_plan(&payload).expect("plan");
        let manifest = manifest_builder_for_plan(&payload, &plan)
            .pin_policy(PinPolicy::default())
            .build()
            .expect("manifest");
        let mut reader = payload.as_slice();
        let manifest_id = backend
            .ingest_manifest(&manifest, &plan, &mut reader)
            .expect("ingest");
        let stored = backend.manifest(&manifest_id).expect("stored manifest");
        let leaf_count = stored
            .por_tree()
            .expect("available payload tree")
            .leaf_count_u64();
        let collision_seed = (0u64..)
            .find(|seed| {
                let first = sorafs_car::splitmix64(*seed);
                let second = sorafs_car::splitmix64(first);
                first % leaf_count == second % leaf_count
            })
            .expect("bounded fixture has a SplitMix reduction collision");
        let expected_indices = PorSampleIndices::new(leaf_count, 4, collision_seed)
            .expect("build shared canonical sample schedule")
            .map(|index| usize::try_from(index).expect("fixture index fits usize"))
            .collect::<Vec<_>>();
        let samples = backend
            .sample_por(&manifest_id, 4, collision_seed)
            .expect("PoR samples");
        let expected = stored
            .por_tree()
            .expect("available payload tree")
            .leaf_count()
            .min(4);
        assert_eq!(samples.len(), expected);
        assert_eq!(
            samples.iter().map(|(index, _)| *index).collect::<Vec<_>>(),
            expected_indices,
            "provider storage sampling must use the shared collision schedule"
        );
        let root = *stored.por_tree().expect("available payload tree").root();
        for (_idx, proof) in samples {
            assert!(proof.verify(&root));
        }
    }
    #[test]
    fn sample_por_reads_each_sampled_chunk_once() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let mut state = 0x5eed_u64;
        let payload = (0..(3 << 20) / 8)
            .flat_map(|_| {
                state = sorafs_car::splitmix64(state);
                state.to_le_bytes()
            })
            .collect::<Vec<_>>();
        let (_config, backend, manifest_id) = ingest_test_payload(&temp_dir, &payload, 0xD7);
        let stored = backend.manifest(&manifest_id).expect("stored manifest");
        let tree = stored.por_tree_ref().expect("available payload tree");
        let schedule = PorSampleIndices::new(tree.leaf_count_u64(), 200, 99)
            .expect("sample schedule")
            .map(|index| usize::try_from(index).expect("fixture index fits usize"))
            .collect::<Vec<_>>();
        let sampled_chunks = schedule
            .iter()
            .map(|&index| tree.leaf_path(index).expect("sampled leaf").0)
            .collect::<BTreeSet<_>>();
        assert!(
            sampled_chunks.len() > 1 && sampled_chunks.len() < schedule.len(),
            "the fixture samples several chunks, some of them repeatedly"
        );
        let before = CHUNK_FILE_READS.with(std::cell::Cell::get);
        let samples = backend
            .sample_por(&manifest_id, schedule.len(), 99)
            .expect("PoR samples");
        assert_eq!(
            CHUNK_FILE_READS.with(std::cell::Cell::get) - before,
            sampled_chunks.len()
        );
        assert_eq!(
            samples.iter().map(|(index, _)| *index).collect::<Vec<_>>(),
            schedule
        );
        for (index, proof) in &samples {
            assert_eq!(proof.leaf_index_flat, *index as u64);
            assert!(proof.verify(tree.root()));
        }
    }
    #[test]
    fn sample_por_rejects_unbounded_sample_count() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let backend = StorageBackend::new(temp_config(&temp_dir)).expect("backend init");
        let requested = usize::try_from(MAX_PROOF_STREAM_SAMPLE_COUNT)
            .expect("u32 PoR sample ceiling must fit usize")
            + 1;
        assert!(matches!(
            backend.sample_por("missing-manifest", requested, 7),
            Err(StorageError::PorSampleCountTooLarge {
                requested: found,
                maximum: MAX_PROOF_STREAM_SAMPLE_COUNT,
            }) if found == requested
        ));
    }
    #[test]
    fn chunk_by_digest_returns_record() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let backend = StorageBackend::new(temp_config(&temp_dir)).expect("backend init");
        let payload = b"deterministic chunk access";
        let plan = single_file_plan(payload).expect("plan");
        let manifest = manifest_builder_for_plan(payload, &plan)
            .pin_policy(PinPolicy::default())
            .build()
            .expect("manifest");
        let mut reader = &payload[..];
        let manifest_id = backend
            .ingest_manifest(&manifest, &plan, &mut reader)
            .expect("ingest");
        let first_chunk = plan.chunks.first().expect("at least one chunk");
        let record = backend
            .chunk_by_digest(&manifest_id, &first_chunk.digest)
            .expect("chunk metadata");
        assert_eq!(record.offset, first_chunk.offset);
        assert_eq!(record.length, first_chunk.length);
        assert_eq!(record.digest, first_chunk.digest);
        assert!(record.path.exists(), "chunk file must exist on disk");
    }
    #[test]
    fn chunk_by_digest_missing_returns_error() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let backend = StorageBackend::new(temp_config(&temp_dir)).expect("backend init");
        let payload = b"missing chunk digests";
        let plan = single_file_plan(payload).expect("plan");
        let manifest = manifest_builder_for_plan(payload, &plan)
            .pin_policy(PinPolicy::default())
            .build()
            .expect("manifest");
        let mut reader = &payload[..];
        let manifest_id = backend
            .ingest_manifest(&manifest, &plan, &mut reader)
            .expect("ingest");
        let missing = [0xFFu8; 32];
        let err = backend
            .chunk_by_digest(&manifest_id, &missing)
            .expect_err("chunk should be missing");
        match err {
            StorageError::ChunkNotFound {
                manifest_id: mid, ..
            } => {
                assert_eq!(mid, manifest_id);
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }
    #[test]
    fn read_chunk_returns_bytes() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let backend = StorageBackend::new(temp_config(&temp_dir)).expect("backend init");
        let payload = b"stream chunk payload";
        let plan = single_file_plan(payload).expect("plan");
        let manifest = manifest_builder_for_plan(payload, &plan)
            .pin_policy(PinPolicy::default())
            .build()
            .expect("manifest");
        let mut reader = &payload[..];
        let manifest_id = backend
            .ingest_manifest(&manifest, &plan, &mut reader)
            .expect("ingest");
        let chunk = plan.chunks.first().expect("chunk");
        let bytes = backend
            .read_chunk(&manifest_id, &chunk.digest)
            .expect("chunk bytes");
        assert_eq!(bytes, payload);
    }
    #[test]
    fn a_chunk_run_is_consecutive_bounded_and_ends_with_the_payload() {
        let temp_dir = tempfile::tempdir().unwrap();
        let backend = StorageBackend::new(temp_config(&temp_dir)).unwrap();
        let payload = (0..1_500_000_u32)
            .map(|value| (value.wrapping_mul(2_654_435_761) >> 24) as u8)
            .collect::<Vec<_>>();
        let plan = single_file_plan(&payload).unwrap();
        assert!(plan.chunks.len() >= 3, "the fixture needs several chunks");
        let manifest = test_manifest(&payload, &plan, 0xB3);
        let id = backend
            .ingest_manifest(&manifest, &plan, &mut payload.as_slice())
            .unwrap();
        let count = plan.chunks.len();
        let lengths = plan
            .chunks
            .iter()
            .map(|chunk| chunk.length as usize)
            .collect::<Vec<_>>();
        let run = |first, chunks, bytes| backend.read_chunk_run(&id, first, chunks, bytes).unwrap();

        let all = run(0, count + 5, usize::MAX).unwrap();
        assert_eq!(all.len(), count);
        assert_eq!(all.concat(), payload);
        assert_eq!(run(1, 1, usize::MAX).unwrap(), all[1..2]);
        assert_eq!(run(0, count, lengths[0] + lengths[1]).unwrap(), all[..2]);
        assert_eq!(
            run(0, count, lengths[0] + lengths[1] - 1).unwrap(),
            all[..1]
        );
        // One chunk is always served, so a small bound cannot stop a transfer.
        assert_eq!(run(1, count, 1).unwrap(), all[1..2]);
        assert_eq!(run(count - 1, count, usize::MAX).unwrap(), all[count - 1..]);
        assert_eq!(run(count, 1, usize::MAX), None);
    }
    #[test]
    fn a_chunk_run_verifies_its_ordinal_and_quarantines_tampering() {
        let temp_dir = tempfile::tempdir().unwrap();
        let backend = StorageBackend::new(temp_config(&temp_dir)).unwrap();
        let payload = b"indexed reads retain integrity and lifecycle checks";
        let plan = single_file_plan(payload).unwrap();
        let manifest = test_manifest(payload, &plan, 0xB2);
        let id = backend
            .ingest_manifest(&manifest, &plan, &mut payload.as_slice())
            .unwrap();
        assert_eq!(
            backend.read_chunk_run(&id, 0, 1, usize::MAX).unwrap(),
            Some(vec![payload.to_vec()])
        );
        assert_eq!(backend.read_chunk_run(&id, 1, 1, usize::MAX).unwrap(), None);
        let stored = backend.manifest(&id).unwrap();
        let mut corrupted = payload.to_vec();
        corrupted[0] ^= 0x80;
        fs::write(&stored.chunk(0).unwrap().path, corrupted).unwrap();
        assert!(matches!(
            backend.read_chunk_run(&id, 0, 1, usize::MAX),
            Err(StorageError::ChunkStore(ChunkStoreError::DigestMismatch {
                chunk_index: 0
            }))
        ));
        assert!(matches!(
            backend.read_chunk_run(&id, 0, 1, usize::MAX),
            Err(StorageError::PayloadUnavailable { .. })
        ));
    }
    #[test]
    fn only_evidence_about_the_stored_bytes_quarantines_a_payload() {
        for kind in [
            io::ErrorKind::Interrupted,
            io::ErrorKind::TimedOut,
            io::ErrorKind::OutOfMemory,
            io::ErrorKind::ResourceBusy,
        ] {
            assert!(!chunk_damaged(&ChunkStoreError::Io(kind.into())), "{kind}");
        }
        #[cfg(unix)]
        for (code, damaged) in [(23, false), (24, false), (5, true), (2, true), (13, true)] {
            let error = ChunkStoreError::Io(io::Error::from_raw_os_error(code));
            assert_eq!(chunk_damaged(&error), damaged, "os error {code}");
        }
        for kind in [io::ErrorKind::InvalidData, io::ErrorKind::UnexpectedEof] {
            assert!(chunk_damaged(&ChunkStoreError::Io(kind.into())), "{kind}");
        }
        assert!(chunk_damaged(&ChunkStoreError::DigestMismatch {
            chunk_index: 0
        }));
        assert!(!chunk_damaged(&ChunkStoreError::AllocationFailed {
            context: "test",
            requested: 1,
        }));
    }
    #[cfg(unix)]
    #[test]
    fn touching_a_healthy_chunk_during_a_read_does_not_withdraw_it() {
        let _serial = CHUNK_READ_TEST_SERIAL
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let payload = b"a backup agent may touch this file while it is read";
        let (_config, backend, manifest_id) = ingest_test_payload(&temp_dir, payload, 0xB3);
        let chunk = backend
            .manifest(&manifest_id)
            .and_then(|stored| stored.chunk(0).cloned())
            .expect("stored chunk");
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        *CHUNK_READ_TEST_HOOK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(ChunkReadTestHook {
            path: chunk.path.clone(),
            entered: entered_tx,
            release: release_rx,
        });
        thread::scope(|scope| {
            let read = scope.spawn(|| backend.read_chunk_run(&manifest_id, 0, 1, usize::MAX));
            entered_rx
                .recv_timeout(Duration::from_secs(30))
                .expect("the read opened the chunk");
            fs::File::options()
                .write(true)
                .open(&chunk.path)
                .and_then(|file| file.set_modified(std::time::SystemTime::UNIX_EPOCH))
                .expect("touch the chunk");
            release_tx.send(()).expect("release the read");
            assert_eq!(
                read.join().expect("reader joins").expect("reread"),
                Some(vec![payload.to_vec()])
            );
        });
        assert!(
            backend
                .manifest(&manifest_id)
                .expect("stored manifest")
                .payload_available()
        );
    }
    #[test]
    fn same_length_chunk_corruption_fails_all_read_paths() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let backend = StorageBackend::new(temp_config(&temp_dir)).expect("backend init");
        let payload = b"immutable chunks must be verified before every read";
        let plan = single_file_plan(payload).expect("plan");
        let manifest = test_manifest(payload, &plan, 0xB1);
        let mut reader = payload.as_slice();
        let manifest_id = backend
            .ingest_manifest(&manifest, &plan, &mut reader)
            .expect("ingest");
        let stored = backend.manifest(&manifest_id).expect("stored manifest");
        let manifest_digest = *stored.manifest_digest();
        let chunk = stored.chunk(0).cloned().expect("stored chunk");
        let mut corrupted = payload.to_vec();
        corrupted[0] ^= 0x80;
        fs::write(&chunk.path, &corrupted).expect("replace chunk with same-length corruption");
        assert!(matches!(
            backend.read_chunk(&manifest_id, &chunk.digest),
            Err(StorageError::ChunkStore(ChunkStoreError::DigestMismatch {
                chunk_index: 0
            }))
        ));
        assert!(matches!(
            backend.read_payload_range(&manifest_id, 0, payload.len()),
            Err(StorageError::PayloadUnavailable { .. })
        ));
        assert!(matches!(
            backend.sample_por(&manifest_id, 1, 42),
            Err(StorageError::PayloadUnavailable { .. })
        ));
        let schedulers =
            StorageSchedulersRuntime::new(crate::scheduler::StorageSchedulerConfig::default());
        backend
            .with_admitted_payload_read_lease_by_digest(&manifest_digest, &schedulers, |lease| {
                let error = lease
                    .open_reader()
                    .err()
                    .expect("quarantined lease refuses a reader");
                assert_eq!(error.kind(), io::ErrorKind::InvalidData);
            })
            .expect("acquire admitted payload lease")
            .expect("admitted manifest remains present");
    }
    #[cfg(unix)]
    #[test]
    fn chunk_reads_reject_symlink_replacement() {
        use std::os::unix::fs::symlink;
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let backend = StorageBackend::new(temp_config(&temp_dir)).expect("backend init");
        let payload = b"symlink replacement must fail closed";
        let plan = single_file_plan(payload).expect("plan");
        let manifest = test_manifest(payload, &plan, 0xB2);
        let mut reader = payload.as_slice();
        let manifest_id = backend
            .ingest_manifest(&manifest, &plan, &mut reader)
            .expect("ingest");
        let chunk = backend
            .manifest(&manifest_id)
            .and_then(|stored| stored.chunk(0).cloned())
            .expect("stored chunk");
        let replacement = canonical_temp_path(&temp_dir).join("replacement.bin");
        fs::write(&replacement, payload).expect("write replacement");
        fs::remove_file(&chunk.path).expect("remove stored chunk");
        symlink(&replacement, &chunk.path).expect("install symlink");
        assert!(matches!(
            backend.read_chunk(&manifest_id, &chunk.digest),
            Err(StorageError::ChunkStore(ChunkStoreError::Io(_)))
        ));
        assert!(matches!(
            backend.read_payload_range(&manifest_id, 0, payload.len()),
            Err(StorageError::PayloadUnavailable { .. })
        ));
    }
    #[cfg(unix)]
    #[test]
    fn chunk_reads_reject_hard_link_aliases() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let backend = StorageBackend::new(temp_config(&temp_dir)).expect("backend init");
        let payload = b"hard-linked chunks must fail closed";
        let plan = single_file_plan(payload).expect("plan");
        let manifest = test_manifest(payload, &plan, 0xB3);
        let mut reader = payload.as_slice();
        let manifest_id = backend
            .ingest_manifest(&manifest, &plan, &mut reader)
            .expect("ingest");
        let chunk = backend
            .manifest(&manifest_id)
            .and_then(|stored| stored.chunk(0).cloned())
            .expect("stored chunk");
        let alias = canonical_temp_path(&temp_dir).join("chunk-alias.bin");
        fs::hard_link(&chunk.path, &alias).expect("create chunk hard link");
        assert!(matches!(
            backend.read_chunk(&manifest_id, &chunk.digest),
            Err(StorageError::ChunkStore(ChunkStoreError::Io(_)))
        ));
        assert!(matches!(
            backend.read_payload_range(&manifest_id, 0, payload.len()),
            Err(StorageError::PayloadUnavailable { .. })
        ));
    }
    #[test]
    fn pdp_commitment_tree_and_witnesses_survive_restart() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let payload = (0..300_000_u32)
            .map(|index| (index.wrapping_mul(31) & 0xff) as u8)
            .collect::<Vec<_>>();
        let (config, backend, manifest_id) = ingest_test_payload(&temp_dir, &payload, 0xE1);
        let stored = backend.manifest(&manifest_id).expect("stored manifest");
        let commitment = stored
            .pdp_commitment()
            .cloned()
            .expect("non-empty payload commitment");
        let commitment_digest = commitment.commitment_digest().expect("commitment digest");
        assert_eq!(stored.pdp_commitment_digest(), Some(&commitment_digest));
        let tree = stored.pdp_tree().expect("runtime PDP tree");
        assert_eq!(tree.hot_root(), commitment.commitment_root_hot);
        assert_eq!(tree.segment_root(), commitment.commitment_root_segment);
        assert_eq!(tree.payload_len(), payload.len() as u64);
        assert_eq!(
            stored.pdp_tree_memory_bytes(),
            pdp_tree_memory_for_payload(payload.len() as u64).expect("tree memory")
        );
        let samples = vec![
            PdpSampleV1 {
                segment_index: 0,
                hot_leaf_indices: vec![0, 7, 63],
            },
            PdpSampleV1 {
                segment_index: 1,
                hot_leaf_indices: vec![0, 9],
            },
        ];
        let before = backend
            .prove_pdp_samples(&manifest_id, &samples)
            .expect("PDP witnesses before restart");
        assert_eq!(before.len(), 2);
        assert_eq!(before[0].hot_leaves[0].leaf_bytes, payload[..4_096]);
        let retained = backend.pdp_tree_memory_bytes();
        drop(stored);
        drop(backend);
        let reloaded = StorageBackend::new(config).expect("restart backend");
        assert_eq!(reloaded.pdp_tree_memory_bytes(), retained);
        let restored = reloaded.manifest(&manifest_id).expect("restored manifest");
        assert_eq!(restored.pdp_commitment(), Some(&commitment));
        assert_eq!(restored.pdp_commitment_digest(), Some(&commitment_digest));
        assert_eq!(
            reloaded
                .prove_pdp_samples(&manifest_id, &samples)
                .expect("PDP witnesses after restart"),
            before
        );
    }
    #[test]
    fn persisted_por_commitment_is_bounded_by_chunk_count_not_leaf_count() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let payload = (0..2_097_152_u32)
            .map(|index| (index.wrapping_mul(17) & 0xff) as u8)
            .collect::<Vec<_>>();
        let (_config, backend, manifest_id) = ingest_test_payload(&temp_dir, &payload, 0xE0);
        let stored = backend.manifest(&manifest_id).expect("stored manifest");
        let metadata_path = stored
            .manifest_path()
            .parent()
            .expect("manifest directory")
            .join(METADATA_FILE_NAME);
        let metadata_bytes = fs::read(&metadata_path).expect("read bounded metadata");
        let record: StoredManifestRecord =
            norito::decode_from_bytes(&metadata_bytes).expect("decode metadata");
        let tree = stored.por_tree_ref().expect("available payload tree");
        assert!(tree.segment_count() > tree.chunks().len());
        assert!(tree.leaf_count() > tree.segment_count());
        assert_eq!(
            record.por_commitment.chunks.len(),
            stored.chunk_count(),
            "persistent PoR summary has exactly one bounded entry per content chunk"
        );
        assert_eq!(record.por_commitment.leaf_count, tree.leaf_count() as u64);
        let linear_chunk_bound = 16_384_usize
            .checked_add(stored.chunk_count().saturating_mul(512))
            .expect("metadata size bound");
        assert!(
            metadata_bytes.len() <= linear_chunk_bound,
            "{} bytes of metadata exceeded O(chunk count) bound {linear_chunk_bound} for {} PoR leaves",
            metadata_bytes.len(),
            tree.leaf_count()
        );
    }
    #[test]
    fn restart_rejects_tampered_pdp_por_and_payload_bindings() {
        for case in 0_u8..10 {
            let temp_dir = tempfile::tempdir().expect("create temp dir");
            let payload = vec![case.wrapping_add(1); 300_000];
            let (config, backend, manifest_id) =
                ingest_test_payload(&temp_dir, &payload, 0xE2_u8.wrapping_add(case));
            match case {
                0 => rewrite_manifest_record(&backend, &manifest_id, |record| {
                    record
                        .pdp_commitment
                        .as_mut()
                        .expect("commitment")
                        .commitment_root_hot[0] ^= 0x80;
                }),
                1 => rewrite_manifest_index(&backend, |index| {
                    index.entries[0]
                        .pdp_commitment_digest
                        .as_mut()
                        .expect("commitment digest")[0] ^= 0x40;
                }),
                2 => rewrite_manifest_record(&backend, &manifest_id, |record| {
                    record
                        .pdp_commitment
                        .as_mut()
                        .expect("commitment")
                        .manifest_digest[0] ^= 0x20;
                }),
                3 => rewrite_manifest_record(&backend, &manifest_id, |record| {
                    record
                        .pdp_commitment
                        .as_mut()
                        .expect("commitment")
                        .sealed_at += 1;
                }),
                4 => rewrite_manifest_record(&backend, &manifest_id, |record| {
                    record
                        .pdp_commitment
                        .as_mut()
                        .expect("commitment")
                        .sample_window += 1;
                }),
                5 => rewrite_manifest_record(&backend, &manifest_id, |record| {
                    record
                        .pdp_commitment
                        .as_mut()
                        .expect("commitment")
                        .hot_leaf_count += 1;
                }),
                6 => rewrite_manifest_record(&backend, &manifest_id, |record| {
                    record.por_commitment.root[0] ^= 0x10;
                }),
                7 => {
                    rewrite_manifest_record(&backend, &manifest_id, |record| {
                        record.payload_digest[0] ^= 0x08;
                    });
                    rewrite_manifest_index(&backend, |index| {
                        index.entries[0].payload_digest[0] ^= 0x08;
                    });
                }
                8 => {
                    let metadata_path = backend
                        .manifests_dir
                        .join(&manifest_id)
                        .join(METADATA_FILE_NAME);
                    let bytes = fs::read(&metadata_path).expect("read manifest metadata");
                    let mut record: StoredManifestRecord =
                        norito::decode_from_bytes(&bytes).expect("decode manifest metadata");
                    let commitment = record.pdp_commitment.as_mut().expect("commitment");
                    commitment.commitment_root_segment[0] ^= 0x04;
                    let digest = commitment.commitment_digest().expect("commitment digest");
                    fs::write(
                        &metadata_path,
                        norito::to_bytes(&record).expect("encode manifest metadata"),
                    )
                    .expect("rewrite manifest metadata");
                    rewrite_manifest_index(&backend, |index| {
                        index.entries[0].pdp_commitment_digest = Some(digest);
                    });
                }
                9 => {
                    let metadata_path = backend
                        .manifests_dir
                        .join(&manifest_id)
                        .join(METADATA_FILE_NAME);
                    let bytes = fs::read(&metadata_path).expect("read manifest metadata");
                    let mut record: StoredManifestRecord =
                        norito::decode_from_bytes(&bytes).expect("decode manifest metadata");
                    record.por_commitment.root[0] ^= 0x02;
                    let digest = record
                        .por_commitment
                        .digest()
                        .expect("PoR commitment digest");
                    fs::write(
                        &metadata_path,
                        norito::to_bytes(&record).expect("encode manifest metadata"),
                    )
                    .expect("rewrite manifest metadata");
                    rewrite_manifest_index(&backend, |index| {
                        index.entries[0].por_commitment_digest = digest;
                    });
                }
                _ => unreachable!(),
            }
            drop(backend);
            assert!(
                matches!(
                    StorageBackend::new(config),
                    Err(StorageError::CorruptStorageState { .. })
                ),
                "tampering case {case} must fail closed"
            );
        }
    }
    #[test]
    fn restart_rejects_persisted_por_root_not_bound_to_manifest() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let payload = b"persisted PoR roots remain bound across provider restart";
        let (config, backend, manifest_id) = ingest_test_payload(&temp_dir, payload, 0xE9);
        let mut tampered_commitment_digest = None;
        rewrite_manifest_record(&backend, &manifest_id, |record| {
            record.por_commitment.root[0] ^= 0x40;
            tampered_commitment_digest = Some(
                record
                    .por_commitment
                    .digest()
                    .expect("tampered PoR commitment digest"),
            );
        });
        rewrite_manifest_index(&backend, |index| {
            index.entries[0].por_commitment_digest =
                tampered_commitment_digest.expect("tampered commitment digest recorded");
        });
        drop(backend);
        let error = StorageBackend::new(config)
            .expect_err("restart must reject a persisted PoR root detached from its manifest");
        match error {
            StorageError::CorruptStorageState { reason, .. } => assert_eq!(
                reason,
                "persisted PoR root does not match the canonical manifest commitment"
            ),
            other => panic!("unexpected restart error: {other:?}"),
        }
    }
    #[test]
    fn empty_payload_has_no_pdp_commitment_or_tree() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let config = temp_config(&temp_dir);
        let backend = StorageBackend::new(config.clone()).expect("backend init");
        let payload = [];
        let plan = empty_file_plan();
        let manifest = test_manifest(&payload, &plan, 0xEA);
        let mut reader = payload.as_slice();
        let manifest_id = backend
            .ingest_manifest(&manifest, &plan, &mut reader)
            .expect("ingest empty payload");
        let stored = backend
            .manifest(&manifest_id)
            .expect("stored empty manifest");
        assert_eq!(stored.content_length(), 0);
        assert_eq!(stored.chunk_count(), 0);
        assert!(stored.pdp_commitment().is_none());
        assert!(stored.pdp_commitment_digest().is_none());
        assert!(stored.pdp_tree().is_none());
        assert_eq!(stored.pdp_tree_memory_bytes(), 0);
        assert!(stored.por_commitment_digest().is_some());
        assert!(
            stored
                .por_tree_ref()
                .expect("available payload tree")
                .is_empty()
        );
        assert_eq!(backend.pdp_tree_memory_bytes(), 0);
        assert!(matches!(
            backend.prove_pdp_samples(&manifest_id, &first_pdp_sample()),
            Err(StorageError::PdpUnavailable { .. })
        ));
        drop(stored);
        drop(backend);
        let restarted = StorageBackend::new(config).expect("restart empty payload");
        let restored = restarted
            .manifest(&manifest_id)
            .expect("restored empty payload");
        assert!(restored.pdp_commitment().is_none());
        assert!(restored.pdp_tree().is_none());
        assert!(
            restored
                .por_tree_ref()
                .expect("available payload tree")
                .is_empty()
        );
        assert_eq!(restarted.pdp_tree_memory_bytes(), 0);
    }
    #[test]
    fn empty_payload_rejects_noncanonical_por_summary_geometry_and_root() {
        for case in 0_u8..4 {
            let temp_dir = tempfile::tempdir().expect("create temp dir");
            let config = temp_config(&temp_dir);
            let backend = StorageBackend::new(config.clone()).expect("backend init");
            let payload = [];
            let plan = empty_file_plan();
            let manifest = test_manifest(&payload, &plan, 0xD0_u8.wrapping_add(case));
            let mut reader = payload.as_slice();
            let manifest_id = backend
                .ingest_manifest(&manifest, &plan, &mut reader)
                .expect("ingest empty payload");
            let metadata_path = backend
                .manifests_dir
                .join(&manifest_id)
                .join(METADATA_FILE_NAME);
            let bytes = fs::read(&metadata_path).expect("read manifest metadata");
            let mut record: StoredManifestRecord =
                norito::decode_from_bytes(&bytes).expect("decode manifest metadata");
            match case {
                0 => record.por_commitment.chunk_count = 1,
                1 => record.por_commitment.segment_count = 1,
                2 => record.por_commitment.leaf_count = 1,
                3 => record.por_commitment.root[0] ^= 0x01,
                _ => unreachable!(),
            }
            let digest = record
                .por_commitment
                .digest()
                .expect("PoR commitment digest");
            fs::write(
                &metadata_path,
                norito::to_bytes(&record).expect("encode manifest metadata"),
            )
            .expect("rewrite manifest metadata");
            rewrite_manifest_index(&backend, |index| {
                index.entries[0].por_commitment_digest = digest;
            });
            drop(backend);
            assert!(
                matches!(
                    StorageBackend::new(config),
                    Err(StorageError::CorruptStorageState { .. })
                ),
                "empty PoR tampering case {case} must fail closed"
            );
        }
    }
    #[test]
    fn pdp_tree_budget_rejects_ingest_and_restart_overcommit() {
        let payload = vec![0xA5; 300_000];
        let required =
            pdp_tree_memory_for_payload(payload.len() as u64).expect("PDP tree estimate");
        assert!(required > 0);
        let ingest_dir = tempfile::tempdir().expect("create ingest temp dir");
        let ingest_config = temp_config_with_pdp_limit(&ingest_dir, required - 1);
        let ingest_backend = StorageBackend::new(ingest_config).expect("backend init");
        let plan = single_file_plan(&payload).expect("plan");
        let manifest = test_manifest(&payload, &plan, 0xEB);
        let mut reader = payload.as_slice();
        assert!(matches!(
            ingest_backend.ingest_manifest(&manifest, &plan, &mut reader),
            Err(StorageError::PdpTreeMemoryExceeded {
                required: found,
                available
            }) if found == required && available == required - 1
        ));
        assert_eq!(ingest_backend.manifest_count(), 0);
        assert_eq!(ingest_backend.pdp_tree_memory_bytes(), 0);
        assert_eq!(ingest_backend.reserved_pdp_tree_memory_bytes(), 0);
        let restart_dir = tempfile::tempdir().expect("create restart temp dir");
        let generous = temp_config_with_pdp_limit(&restart_dir, required);
        let backend = StorageBackend::new(generous).expect("backend init");
        let manifest = test_manifest(&payload, &plan, 0xEC);
        let mut reader = payload.as_slice();
        backend
            .ingest_manifest(&manifest, &plan, &mut reader)
            .expect("ingest within tree budget");
        drop(backend);
        let constrained = temp_config_with_pdp_limit(&restart_dir, required - 1);
        assert!(matches!(
            StorageBackend::new(constrained),
            Err(StorageError::PdpTreeMemoryExceeded {
                required: found,
                available
            }) if found == required && available == required - 1
        ));
    }
    #[test]
    fn backend_rejects_invalid_direct_pdp_configuration_before_filesystem_mutation() {
        for (sample_window, memory_limit) in [(0, 1), (501, 1), (1, 0)] {
            let temp_dir = tempfile::tempdir().expect("create temp dir");
            let data_dir = canonical_temp_path(&temp_dir).join("storage");
            let config = StorageConfig::builder()
                .enabled(true)
                .data_dir(data_dir.clone())
                .pdp_sample_window(sample_window)
                .pdp_tree_memory_limit_bytes(iroha_config::base::util::Bytes(memory_limit))
                .build();
            assert!(StorageBackend::new(config).is_err());
            assert!(
                !data_dir.exists(),
                "invalid PDP config must fail before creating storage"
            );
        }
    }
    #[test]
    fn uncertain_chunk_directory_publication_fail_stops_backend() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let backend = StorageBackend::new(temp_config(&temp_dir)).expect("backend init");
        let chunks_dir = backend.root_dir().join("uncertain-chunks");
        assert!(matches!(
            backend.ensure_chunk_publication_durable(
                DirectoryPublicationStatus::PublishedButDurabilityUncertain,
                &chunks_dir,
            ),
            Err(StorageError::DurabilityUncertain { .. })
        ));
        assert!(matches!(
            backend.ensure_durability_healthy(),
            Err(StorageError::DurabilityPoisoned { .. })
        ));
        assert!(matches!(
            backend.read_payload_range("missing", 0, 1),
            Err(StorageError::DurabilityPoisoned { .. })
        ));
    }
    #[test]
    fn restart_sums_all_retained_pdp_trees_against_budget() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let first_payload = vec![0x91; 300_000];
        let second_payload = vec![0x92; 300_000];
        let per_tree =
            pdp_tree_memory_for_payload(first_payload.len() as u64).expect("PDP tree estimate");
        let total_limit = per_tree.checked_mul(2).expect("two-tree budget");
        let generous = temp_config_with_pdp_limit(&temp_dir, total_limit);
        let backend = StorageBackend::new(generous).expect("backend init");
        for (payload, root) in [(&first_payload, 0xE7), (&second_payload, 0xE8)] {
            let plan = single_file_plan(payload).expect("plan");
            let manifest = test_manifest(payload, &plan, root);
            let mut reader = payload.as_slice();
            backend
                .ingest_manifest(&manifest, &plan, &mut reader)
                .expect("ingest within summed budget");
        }
        assert_eq!(backend.pdp_tree_memory_bytes(), total_limit);
        drop(backend);
        let constrained = temp_config_with_pdp_limit(&temp_dir, total_limit - 1);
        assert!(matches!(
            StorageBackend::new(constrained),
            Err(StorageError::PdpTreeMemoryExceeded {
                required,
                available
            }) if required == per_tree && available == per_tree - 1
        ));
    }
    #[test]
    fn pdp_tree_reservation_blocks_concurrent_ingest_and_releases_on_failure() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let payload = vec![0xB6; 300_000];
        let required =
            pdp_tree_memory_for_payload(payload.len() as u64).expect("PDP tree estimate");
        let config = temp_config_with_pdp_limit(&temp_dir, required);
        let backend = Arc::new(StorageBackend::new(config).expect("backend init"));
        let plan = single_file_plan(&payload).expect("plan");
        let first_manifest = test_manifest(&payload, &plan, 0xED);
        let second_manifest = test_manifest(&payload, &plan, 0xEE);
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let mut gated = GatedReader {
            bytes: Cursor::new(payload.clone()),
            entered: Some(entered_tx),
            release: release_rx,
            fail_after_release: true,
        };
        let worker_backend = Arc::clone(&backend);
        let worker_plan = plan.clone();
        let worker = thread::spawn(move || {
            worker_backend.ingest_manifest(&first_manifest, &worker_plan, &mut gated)
        });
        entered_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("first ingest reaches payload read");
        assert_eq!(backend.reserved_pdp_tree_memory_bytes(), required);
        let mut competing_reader = payload.as_slice();
        assert!(matches!(
            backend.ingest_manifest(&second_manifest, &plan, &mut competing_reader),
            Err(StorageError::PdpTreeMemoryExceeded {
                required: found,
                available: 0
            }) if found == required
        ));
        release_tx.send(()).expect("release failed ingest");
        assert!(worker.join().expect("worker joins").is_err());
        assert_eq!(backend.reserved_pdp_tree_memory_bytes(), 0);
        assert_eq!(backend.pdp_tree_memory_bytes(), 0);
        let mut retry_reader = payload.as_slice();
        backend
            .ingest_manifest(&second_manifest, &plan, &mut retry_reader)
            .expect("reservation released for retry");
        assert_eq!(backend.pdp_tree_memory_bytes(), required);
        assert_eq!(backend.reserved_pdp_tree_memory_bytes(), 0);
    }
    #[test]
    fn pdp_tree_budget_is_released_after_eviction() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let first_payload = vec![0xC7; 300_000];
        let second_payload = vec![0xD8; 300_000];
        let required =
            pdp_tree_memory_for_payload(first_payload.len() as u64).expect("PDP tree estimate");
        let config = temp_config_with_pdp_limit(&temp_dir, required);
        let backend = StorageBackend::new(config).expect("backend init");
        let first_plan = single_file_plan(&first_payload).expect("first plan");
        let first_manifest = test_manifest(&first_payload, &first_plan, 0xEF);
        let mut first_reader = first_payload.as_slice();
        let first_id = backend
            .ingest_manifest(&first_manifest, &first_plan, &mut first_reader)
            .expect("first ingest");
        assert_eq!(backend.pdp_tree_memory_bytes(), required);
        let second_plan = single_file_plan(&second_payload).expect("second plan");
        let second_manifest = test_manifest(&second_payload, &second_plan, 0xF0);
        let mut blocked_reader = second_payload.as_slice();
        assert!(matches!(
            backend.ingest_manifest(&second_manifest, &second_plan, &mut blocked_reader),
            Err(StorageError::PdpTreeMemoryExceeded { available: 0, .. })
        ));
        backend
            .evict_manifest(&first_id)
            .expect("evict first manifest");
        assert_eq!(backend.pdp_tree_memory_bytes(), 0);
        let mut admitted_reader = second_payload.as_slice();
        backend
            .ingest_manifest(&second_manifest, &second_plan, &mut admitted_reader)
            .expect("second ingest after eviction");
        assert_eq!(backend.pdp_tree_memory_bytes(), required);
    }
    #[test]
    fn pdp_witnesses_reject_noncanonical_duplicate_and_out_of_range_samples() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let payload = vec![0x19; 300_000];
        let (_config, backend, manifest_id) = ingest_test_payload(&temp_dir, &payload, 0xF1);
        let invalid_samples = vec![
            Vec::new(),
            vec![PdpSampleV1 {
                segment_index: 0,
                hot_leaf_indices: Vec::new(),
            }],
            vec![
                PdpSampleV1 {
                    segment_index: 0,
                    hot_leaf_indices: vec![0],
                },
                PdpSampleV1 {
                    segment_index: 0,
                    hot_leaf_indices: vec![1],
                },
            ],
            vec![
                PdpSampleV1 {
                    segment_index: 1,
                    hot_leaf_indices: vec![0],
                },
                PdpSampleV1 {
                    segment_index: 0,
                    hot_leaf_indices: vec![0],
                },
            ],
            vec![PdpSampleV1 {
                segment_index: 2,
                hot_leaf_indices: vec![0],
            }],
            vec![PdpSampleV1 {
                segment_index: 0,
                hot_leaf_indices: vec![0, 0],
            }],
            vec![PdpSampleV1 {
                segment_index: 0,
                hot_leaf_indices: vec![2, 1],
            }],
            vec![PdpSampleV1 {
                segment_index: 0,
                hot_leaf_indices: vec![64],
            }],
            vec![PdpSampleV1 {
                segment_index: 1,
                hot_leaf_indices: vec![10],
            }],
        ];
        for (case, samples) in invalid_samples.iter().enumerate() {
            assert!(
                matches!(
                    backend.prove_pdp_samples(&manifest_id, samples),
                    Err(StorageError::PdpWitness { .. })
                ),
                "invalid sample case {case} must fail before returning a witness"
            );
        }
    }
    #[cfg(unix)]
    #[test]
    fn pdp_witness_reads_reject_symlink_and_hardlink_chunks() {
        use std::os::unix::fs::symlink;
        for hardlink in [false, true] {
            let temp_dir = tempfile::tempdir().expect("create temp dir");
            let payload = vec![0x2A; 32_768];
            let (_config, backend, manifest_id) =
                ingest_test_payload(&temp_dir, &payload, if hardlink { 0xF2 } else { 0xF3 });
            let chunk = backend
                .manifest(&manifest_id)
                .and_then(|stored| stored.chunk(0).cloned())
                .expect("stored chunk");
            let alias = canonical_temp_path(&temp_dir).join("pdp-chunk-alias.bin");
            if hardlink {
                fs::hard_link(&chunk.path, &alias).expect("create hard link");
            } else {
                fs::write(&alias, &payload).expect("write symlink target");
                fs::remove_file(&chunk.path).expect("remove stored chunk");
                symlink(&alias, &chunk.path).expect("install symlink");
            }
            assert!(matches!(
                backend.prove_pdp_samples(&manifest_id, &first_pdp_sample()),
                Err(StorageError::PdpWitness { .. })
            ));
        }
    }
    #[test]
    fn pdp_witness_rejects_chunk_mutation_during_exact_read() {
        let _serial = CHUNK_READ_TEST_SERIAL
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let payload = vec![0x3B; 32_768];
        let (_config, backend, manifest_id) = ingest_test_payload(&temp_dir, &payload, 0xF4);
        let backend = Arc::new(backend);
        let chunk = backend
            .manifest(&manifest_id)
            .and_then(|stored| stored.chunk(0).cloned())
            .expect("stored chunk");
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        *CHUNK_READ_TEST_HOOK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(ChunkReadTestHook {
            path: chunk.path.clone(),
            entered: entered_tx,
            release: release_rx,
        });
        let proof_backend = Arc::clone(&backend);
        let proof_manifest_id = manifest_id.clone();
        let proof = thread::spawn(move || {
            proof_backend.prove_pdp_samples(&proof_manifest_id, &first_pdp_sample())
        });
        entered_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("proof read opened the chunk");
        let mut mutated = fs::read(&chunk.path).expect("read chunk for mutation");
        mutated[0] ^= 0x80;
        let mutation = fs::write(&chunk.path, mutated);
        #[cfg(unix)]
        mutation.expect("mutate opened chunk");
        #[cfg(windows)]
        assert!(
            mutation.is_err(),
            "native retained reader must deny concurrent writes"
        );
        release_tx.send(()).expect("release proof read");
        #[cfg(unix)]
        assert!(matches!(
            proof.join().expect("proof worker joins"),
            Err(StorageError::PdpWitness { .. })
        ));
        #[cfg(windows)]
        {
            assert_eq!(
                proof
                    .join()
                    .expect("proof worker joins")
                    .expect("original bytes remain valid")
                    .len(),
                1
            );
            assert_eq!(fs::read(&chunk.path).unwrap(), payload);
        }
    }
    #[test]
    fn pdp_proof_io_lease_blocks_concurrent_eviction() {
        let _serial = CHUNK_READ_TEST_SERIAL
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let payload = vec![0x4C; 32_768];
        let (_config, backend, manifest_id) = ingest_test_payload(&temp_dir, &payload, 0xF5);
        let backend = Arc::new(backend);
        let chunk = backend
            .manifest(&manifest_id)
            .and_then(|stored| stored.chunk(0).cloned())
            .expect("stored chunk");
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        *CHUNK_READ_TEST_HOOK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(ChunkReadTestHook {
            path: chunk.path,
            entered: entered_tx,
            release: release_rx,
        });
        let proof_backend = Arc::clone(&backend);
        let proof_manifest_id = manifest_id.clone();
        let proof = thread::spawn(move || {
            proof_backend.prove_pdp_samples(&proof_manifest_id, &first_pdp_sample())
        });
        entered_rx
            .recv_timeout(Duration::from_secs(30))
            .expect("proof holds manifest I/O lease");
        let (evicted_tx, evicted_rx) = mpsc::channel();
        let evict_backend = Arc::clone(&backend);
        let evict_manifest_id = manifest_id.clone();
        let eviction = thread::spawn(move || {
            evicted_tx
                .send(evict_backend.evict_manifest(&evict_manifest_id))
                .expect("send eviction result");
        });
        assert!(matches!(
            evicted_rx.recv_timeout(Duration::from_millis(50)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ));
        release_tx.send(()).expect("release proof read");
        assert_eq!(
            proof
                .join()
                .expect("proof worker joins")
                .expect("proof completes")
                .len(),
            1
        );
        assert_eq!(
            evicted_rx
                .recv_timeout(Duration::from_secs(30))
                .expect("eviction completes")
                .expect("eviction succeeds"),
            payload.len() as u64
        );
        eviction.join().expect("eviction worker joins");
        assert!(backend.manifest(&manifest_id).is_none());
        assert_eq!(backend.pdp_tree_memory_bytes(), 0);
    }
    #[test]
    fn restart_rehydrates_manifest_index() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let cfg = temp_config(&temp_dir);
        let backend = StorageBackend::new(cfg.clone()).expect("backend init");
        let payload = b"Persistent storage test payload";
        let plan = single_file_plan(payload).expect("plan");
        let manifest = manifest_builder_for_plan(payload, &plan)
            .pin_policy(PinPolicy::default())
            .build()
            .expect("manifest");
        let mut reader = &payload[..];
        let manifest_id = backend
            .ingest_manifest(&manifest, &plan, &mut reader)
            .expect("ingest");
        drop(backend);
        let backend_reloaded = StorageBackend::new(cfg).expect("reloaded backend");
        let stored = backend_reloaded
            .manifest(&manifest_id)
            .expect("manifest restored");
        assert_eq!(stored.content_length(), plan.content_length);
        let bytes = backend_reloaded
            .read_payload_range(&manifest_id, 0, payload.len())
            .expect("read after restart");
        assert_eq!(bytes, payload);
    }
    #[test]
    fn restart_quarantines_same_length_chunk_corruption() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let payload = b"restart integrity verification";
        let (config, backend, manifest_id) = ingest_test_payload(&temp_dir, payload, 0xC1);
        let chunk_path = backend
            .manifest(&manifest_id)
            .and_then(|stored| stored.chunk(0).map(|chunk| chunk.path.clone()))
            .expect("chunk path");
        drop(backend);
        let mut corrupted = payload.to_vec();
        corrupted[0] ^= 0x01;
        fs::write(&chunk_path, &corrupted).expect("corrupt chunk");
        let recovered = StorageBackend::new(config).expect("retain authenticated damaged manifest");
        let damaged = recovered
            .manifest(&manifest_id)
            .expect("repair metadata retained");
        assert!(!damaged.payload_available());
        assert!(matches!(
            damaged.por_tree_ref(),
            Err(StorageError::PayloadUnavailable { .. })
        ));
        assert!(damaged.pdp_tree().is_none());
        assert!(damaged.load_manifest().is_ok());
        assert!(matches!(
            recovered.read_payload_range(&manifest_id, 0, payload.len()),
            Err(StorageError::PayloadUnavailable { .. })
        ));
        assert!(matches!(
            recovered.sample_por(&manifest_id, 1, 7),
            Err(StorageError::PayloadUnavailable { .. })
        ));
        assert!(matches!(
            recovered.prove_pdp_samples(&manifest_id, &[]),
            Err(StorageError::PayloadUnavailable { .. })
        ));
        assert_eq!(
            fs::read(&chunk_path).expect("damaged bytes retained for repair"),
            corrupted
        );
    }
    #[test]
    fn restart_rejects_unsupported_index_version_and_duplicate_ids() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let payload = b"index validation payload";
        let (config, backend, _) = ingest_test_payload(&temp_dir, payload, 0xC2);
        let index_path = only_index_file(&backend);
        drop(backend);
        let bytes = fs::read(&index_path).expect("read index");
        let mut index: ManifestIndex = norito::decode_from_bytes(&bytes).expect("decode index");
        index.version = INDEX_VERSION_V1 + 1;
        fs::write(&index_path, norito::to_bytes(&index).expect("encode index"))
            .expect("write unsupported index");
        assert!(matches!(
            StorageBackend::new(config.clone()),
            Err(StorageError::UnsupportedIndexVersion { .. })
        ));
        index.version = INDEX_VERSION_V1;
        index.entries.push(index.entries[0].clone());
        fs::write(
            &index_path,
            norito::to_bytes(&index).expect("encode duplicate index"),
        )
        .expect("write duplicate index");
        assert!(matches!(
            StorageBackend::new(config),
            Err(StorageError::CorruptStorageState { .. })
        ));
    }
    #[test]
    fn restart_rejects_noncanonical_compressed_index() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let payload = b"canonical index encoding";
        let (config, backend, _) = ingest_test_payload(&temp_dir, payload, 0xC9);
        let index_path = only_index_file(&backend);
        let bytes = fs::read(&index_path).expect("read index");
        let index: ManifestIndex = norito::decode_from_bytes(&bytes).expect("decode index");
        let compressed =
            norito::to_compressed_bytes(&index, Some(norito::CompressionConfig::default()))
                .expect("encode compressed index");
        assert_ne!(compressed, bytes, "compressed form must be noncanonical");
        drop(backend);
        fs::write(&index_path, compressed).expect("write compressed index");
        assert!(matches!(
            StorageBackend::new(config),
            Err(StorageError::CorruptStorageState { .. })
        ));
    }
    #[test]
    fn storage_decode_limits_bound_all_resource_dimensions() {
        let limits = storage_decode_limits(1_024);
        assert_eq!(limits.max_sequence_elements(), 1_024);
        assert_eq!(limits.max_field_bytes(), 1_024);
        assert_eq!(limits.max_total_elements(), 1_024);
        assert_eq!(limits.max_total_allocated_bytes(), 4_096);
        assert_eq!(limits.max_nesting_depth(), 64);
    }
    #[test]
    fn restart_rejects_manifest_id_path_traversal() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let payload = b"manifest id containment";
        let (config, backend, _) = ingest_test_payload(&temp_dir, payload, 0xC3);
        let index_path = only_index_file(&backend);
        drop(backend);
        let bytes = fs::read(&index_path).expect("read index");
        let mut index: ManifestIndex = norito::decode_from_bytes(&bytes).expect("decode index");
        index.entries[0].manifest_id = "../outside".to_string();
        fs::write(&index_path, norito::to_bytes(&index).expect("encode index"))
            .expect("write traversing index");
        assert!(matches!(
            StorageBackend::new(config),
            Err(StorageError::CorruptStorageState { .. })
        ));
    }
    #[test]
    fn restart_rejects_chunk_filename_traversal() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let payload = b"chunk metadata containment";
        let (config, backend, manifest_id) = ingest_test_payload(&temp_dir, payload, 0xC4);
        let metadata_path = backend
            .manifests_dir
            .join(manifest_id)
            .join(METADATA_FILE_NAME);
        drop(backend);
        let bytes = fs::read(&metadata_path).expect("read metadata");
        let mut record: StoredManifestRecord =
            norito::decode_from_bytes(&bytes).expect("decode metadata");
        record.chunk_files[0].file_name = "../../outside.bin".to_string();
        fs::write(
            &metadata_path,
            norito::to_bytes(&record).expect("encode metadata"),
        )
        .expect("write traversing metadata");
        assert!(matches!(
            StorageBackend::new(config),
            Err(StorageError::CorruptStorageState { .. })
        ));
    }
    #[test]
    fn restart_rejects_nonportable_logical_file_paths() {
        for component in [".", "..", "nested/name", "windows\\name", "line\nbreak"] {
            let temp_dir = tempfile::tempdir().expect("create temp dir");
            let payload = b"logical path containment";
            let (config, backend, manifest_id) = ingest_test_payload(&temp_dir, payload, 0xC6);
            let metadata_path = backend
                .manifests_dir
                .join(manifest_id)
                .join(METADATA_FILE_NAME);
            drop(backend);
            let bytes = fs::read(&metadata_path).expect("read metadata");
            let mut record: StoredManifestRecord =
                norito::decode_from_bytes(&bytes).expect("decode metadata");
            record.files[0].path = vec![component.to_string()];
            fs::write(
                &metadata_path,
                norito::to_bytes(&record).expect("encode metadata"),
            )
            .expect("write invalid metadata");
            assert!(
                matches!(
                    StorageBackend::new(config),
                    Err(StorageError::CorruptStorageState { .. })
                ),
                "component {component:?} must be rejected"
            );
        }
    }
    #[cfg(unix)]
    #[test]
    fn restart_rejects_symlinked_manifest_artifacts() {
        use std::os::unix::fs::symlink;
        for artifact_name in [MANIFEST_FILE_NAME, METADATA_FILE_NAME] {
            let temp_dir = tempfile::tempdir().expect("create temp dir");
            let payload = b"symlinked storage metadata";
            let (config, backend, manifest_id) = ingest_test_payload(&temp_dir, payload, 0xC7);
            let artifact_path = backend.manifests_dir.join(manifest_id).join(artifact_name);
            let replacement_path = canonical_temp_path(&temp_dir).join(artifact_name);
            fs::copy(&artifact_path, &replacement_path).expect("copy artifact");
            drop(backend);
            fs::remove_file(&artifact_path).expect("remove artifact");
            symlink(&replacement_path, &artifact_path).expect("install symlink");
            assert!(
                StorageBackend::new(config).is_err(),
                "symlinked {artifact_name} must be rejected"
            );
        }
    }
    #[cfg(unix)]
    #[test]
    fn restart_rejects_hardlinked_persistent_artifacts() {
        for artifact_name in ["index", MANIFEST_FILE_NAME, METADATA_FILE_NAME] {
            let temp_dir = tempfile::tempdir().expect("create temp dir");
            let payload = b"hard-linked storage metadata";
            let (config, backend, manifest_id) = ingest_test_payload(&temp_dir, payload, 0xC8);
            let artifact_path = if artifact_name == "index" {
                only_index_file(&backend)
            } else {
                backend.manifests_dir.join(manifest_id).join(artifact_name)
            };
            let alias_path = canonical_temp_path(&temp_dir).join(format!("{artifact_name}.alias"));
            fs::hard_link(&artifact_path, &alias_path).expect("create artifact hard link");
            drop(backend);
            assert!(
                matches!(
                    StorageBackend::new(config),
                    Err(StorageError::CorruptStorageState { .. })
                ),
                "hard-linked {artifact_name} must be rejected"
            );
        }
    }
    #[test]
    fn restart_rejects_oversized_metadata_before_allocation() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let payload = b"bounded metadata loading";
        let (config, backend, manifest_id) = ingest_test_payload(&temp_dir, payload, 0xC5);
        let metadata_path = backend
            .manifests_dir
            .join(manifest_id)
            .join(METADATA_FILE_NAME);
        drop(backend);
        fs::OpenOptions::new()
            .write(true)
            .open(&metadata_path)
            .expect("open metadata")
            .set_len(MAX_MANIFEST_METADATA_BYTES + 1)
            .expect("extend metadata sparsely");
        assert!(matches!(
            StorageBackend::new(config),
            Err(StorageError::CorruptStorageState { .. })
        ));
    }
    #[test]
    fn write_atomic_uses_added_extension_and_cleans_up_temp_file() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let temp_path = canonical_temp_path(&temp_dir);
        let target_with_ext = temp_path.join("bundle.car");
        write_atomic(&target_with_ext, b"hello").expect("write with extension");
        assert_eq!(fs::read(&target_with_ext).expect("read bundle"), b"hello");
        assert!(
            !target_with_ext.with_added_extension("tmp").exists(),
            "temporary file should not remain on disk"
        );
        let target_no_ext = temp_path.join("manifest");
        write_atomic(&target_no_ext, b"x").expect("write without extension");
        assert_eq!(fs::read(&target_no_ext).expect("read manifest"), b"x");
        assert!(
            !target_no_ext.with_added_extension("tmp").exists(),
            "temporary file should be removed even when original path has no extension"
        );
    }
    #[test]
    fn write_atomic_reports_post_rename_directory_sync_failure() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let target = canonical_temp_path(&temp_dir).join("index.norito");
        fs::write(&target, b"old").expect("seed target");
        let error = write_atomic_with_directory_sync(&target, b"new", |_| {
            Err(io::Error::other("injected directory sync failure"))
        })
        .expect_err("post-rename sync failure must be classified");
        assert!(matches!(
            error,
            AtomicWriteError::DurabilityUncertain { .. }
        ));
        assert_eq!(
            fs::read(&target).expect("read committed replacement"),
            b"new",
            "rename committed even though directory durability is uncertain"
        );
        let leftovers = fs::read_dir(target.parent().expect("target parent"))
            .expect("read target parent")
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().starts_with(".iroha-"))
            .collect::<Vec<_>>();
        assert!(leftovers.is_empty(), "temporary file must not remain");
    }
    #[cfg(any(target_os = "linux", target_os = "android", target_os = "macos"))]
    #[test]
    fn pinned_atomic_parent_rename_cannot_be_redirected_by_path_swap() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let root = canonical_temp_path(&temp_dir);
        let parent = root.join("live");
        let moved_parent = root.join("moved");
        let redirect = root.join("redirect");
        fs::create_dir(&parent).expect("create live parent");
        fs::create_dir(&redirect).expect("create redirect parent");
        let directory = OwnerDirectory::open(&parent).expect("pin live parent");
        directory
            .write_atomic_observed(
                "index",
                b"pinned",
                PublishMode::CreateNew,
                128,
                |step, _| {
                    if step == AtomicWriteStep::Publish {
                        fs::rename(&parent, &moved_parent)?;
                        std::os::unix::fs::symlink(&redirect, &parent)?;
                    }
                    Ok(())
                },
            )
            .expect_err("refuse publication after original parent loses its path");
        assert!(
            directory.revalidate().is_err(),
            "path identity change must be detected"
        );
        assert!(
            !moved_parent.join("index").exists(),
            "refusal must leave the destination absent"
        );
        assert!(
            !redirect.join("index").exists(),
            "swapped path must not receive the committed entry"
        );
        assert_eq!(
            fs::read_dir(&moved_parent).unwrap().count(),
            0,
            "only the original staging file is cleaned"
        );
    }
    #[cfg(any(target_os = "linux", target_os = "android", target_os = "macos"))]
    #[test]
    fn post_rename_parent_path_swap_is_durability_uncertain_not_precommit() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let root = canonical_temp_path(&temp_dir);
        let parent = root.join("live");
        let moved_parent = root.join("moved");
        let redirect = root.join("redirect");
        fs::create_dir(&parent).expect("create live parent");
        fs::create_dir(&redirect).expect("create redirect parent");
        let target = parent.join("index");
        fs::write(&target, b"old").expect("seed target");
        let error = write_atomic_with_directory_sync(&target, b"new", |pinned| {
            fs::rename(&parent, &moved_parent)?;
            std::os::unix::fs::symlink(&redirect, &parent)?;
            pinned.sync()
        })
        .expect_err("post-rename parent identity loss must be uncertain");
        assert!(matches!(
            error,
            AtomicWriteError::DurabilityUncertain { .. }
        ));
        assert_eq!(
            fs::read(moved_parent.join("index")).expect("read committed replacement"),
            b"new"
        );
        assert!(
            !redirect.join("index").exists(),
            "swapped parent must not receive the replacement"
        );
    }
    #[cfg(unix)]
    #[test]
    fn atomic_temp_commit_validation_rejects_path_replacement_and_hardlinks() {
        use std::io::Write as _;
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let root = canonical_temp_path(&temp_dir);
        let temporary = root.join("index.tmp");
        let displaced = root.join("index.displaced");
        let mut file = RetainedFile::create_new_private(&temporary).expect("open atomic temporary");
        file.file_mut()
            .write_all(b"stable")
            .expect("write temporary");
        file.file().sync_all().expect("sync temporary");
        let stable = file.snapshot().expect("capture stable temporary identity");
        assert_eq!(
            file.snapshot().unwrap(),
            stable,
            "stable temporary is accepted"
        );
        fs::hard_link(&temporary, root.join("index.alias")).expect("hard-link temporary");
        assert!(
            file.revalidate().is_err(),
            "a second hard link must invalidate the temporary"
        );
        fs::remove_file(root.join("index.alias")).expect("remove hard-link alias");
        fs::rename(&temporary, &displaced).expect("displace opened temporary");
        fs::write(&temporary, b"stable").expect("replace temporary path with same-size inode");
        assert!(
            file.revalidate().is_err(),
            "same-size path replacement must not retain trusted identity"
        );
        assert_eq!(
            fs::read(&temporary).unwrap(),
            b"stable",
            "refusal leaves replacement untouched"
        );
    }
    #[test]
    fn native_storage_identity_bounded_reads_and_hardlink_rejection() {
        let temporary = tempfile::tempdir().expect("storage root");
        let root = canonical_temp_path(&temporary);
        let path = root.join("artifact");
        let alias = root.join("alias");
        write_atomic(&path, b"native").expect("atomic native publication");
        assert_eq!(read_bounded_regular_file(&path, 6).unwrap(), b"native");
        assert!(read_bounded_regular_file(&path, 5).is_err());
        let original = FileMetadata::symlink_metadata(&path).unwrap();
        let replacement = root.join("replacement");
        write_atomic(&replacement, b"native").unwrap();
        assert!(!metadata_identifies_same_file(
            &original,
            &FileMetadata::symlink_metadata(&replacement).unwrap()
        ));
        fs::hard_link(&path, &alias).expect("introduce hardlink");
        assert!(read_bounded_regular_file(&path, 6).is_err());
        assert!(write_atomic(&path, b"update").is_err());
        assert_eq!(fs::read(&alias).unwrap(), b"native");
        fs::remove_file(&alias).unwrap();
        let lock = acquire_storage_lock(&root).expect("retain native storage lock");
        assert!(matches!(
            acquire_storage_lock(&root),
            Err(StorageError::StorageDirectoryInUse { .. })
        ));
        lock.revalidate().unwrap();
        drop(lock);
        acquire_storage_lock(&root).expect("release original storage lock");
    }
    #[test]
    fn native_transaction_cleanup_retains_original_tree_and_refuses_hardlinks() {
        let temporary = tempfile::tempdir().expect("storage root");
        let root = canonical_temp_path(&temporary);
        let transaction = root.join("transaction");
        let nested = transaction.join("chunks");
        write_atomic(&nested.join("chunk"), b"chunk-bytes").unwrap();
        let alias = root.join("alias");
        fs::hard_link(nested.join("chunk"), &alias).unwrap();
        assert!(remove_transaction_directory(&transaction).is_err());
        assert_eq!(fs::read(&alias).unwrap(), b"chunk-bytes");
        assert_eq!(fs::read(nested.join("chunk")).unwrap(), b"chunk-bytes");
        fs::remove_file(&alias).unwrap();
        remove_transaction_directory(&transaction).expect("retire original regular tree");
        assert!(!transaction.exists());
    }
    #[test]
    fn native_staging_guard_never_adopts_or_removes_a_preexisting_directory() {
        let temporary = tempfile::tempdir().unwrap();
        let root = canonical_temp_path(&temporary);
        let staging = root.join("staging/original");
        write_atomic(&staging.join("competitor"), b"untouched").unwrap();
        let identity = OwnerDirectory::open(&staging).unwrap().identity().unwrap();
        assert!(StagingDirectory::create(&staging).is_err());
        assert_eq!(
            OwnerDirectory::open(&staging).unwrap().identity().unwrap(),
            identity
        );
        assert_eq!(fs::read(staging.join("competitor")).unwrap(), b"untouched");

        let fresh = root.join("staging/fresh");
        let guard = StagingDirectory::create(&fresh).unwrap();
        write_atomic(&fresh.join("nested/payload"), b"owned tree").unwrap();
        drop(guard);
        assert!(!fresh.exists());
        assert_eq!(fs::read(staging.join("competitor")).unwrap(), b"untouched");
    }
    #[test]
    fn native_staging_guard_refuses_substituted_original_namespace() {
        let temporary = tempfile::tempdir().unwrap();
        let root = canonical_temp_path(&temporary);
        let staging = root.join("staging/original");
        let guard = StagingDirectory::create(&staging).unwrap();
        write_atomic(&staging.join("payload"), b"original").unwrap();
        let displaced = root.join("displaced");
        let renamed = fs::rename(&staging, &displaced);
        #[cfg(unix)]
        {
            renamed.unwrap();
            write_atomic(&staging.join("payload"), b"competitor").unwrap();
            drop(guard);
            assert_eq!(fs::read(displaced.join("payload")).unwrap(), b"original");
            assert_eq!(fs::read(staging.join("payload")).unwrap(), b"competitor");
        }
        #[cfg(windows)]
        {
            assert!(
                renamed.is_err(),
                "retained native original must deny namespace replacement"
            );
            drop(guard);
            assert!(!staging.exists());
            assert!(!displaced.exists());
        }
    }
    #[test]
    fn native_directory_move_preserves_error_boundary_and_never_cleans_after_transfer() {
        for interrupted in [
            iroha_fs::DirectoryMoveStep::Rename,
            iroha_fs::DirectoryMoveStep::Published,
            iroha_fs::DirectoryMoveStep::SyncDestination,
            iroha_fs::DirectoryMoveStep::SyncSource,
            iroha_fs::DirectoryMoveStep::Validate,
        ] {
            let temporary = tempfile::tempdir().unwrap();
            let root = canonical_temp_path(&temporary);
            let staging = root.join("staging/original");
            let mut guard = StagingDirectory::create(&staging).unwrap();
            write_atomic(&staging.join("payload"), b"original").unwrap();
            let original = guard.take_original().unwrap();
            assert!(guard.take_original().is_err());
            let identity = original.identity().unwrap();
            let live = OwnerDirectory::open_or_create(root.join("live")).unwrap();
            let destination = live.path().join("manifest");
            let error = move_original_directory_observed(original, &destination, |step| {
                if step == interrupted {
                    Err(io::Error::other("move interruption"))
                } else {
                    Ok(())
                }
            })
            .unwrap_err();
            drop(guard);
            let published = interrupted != iroha_fs::DirectoryMoveStep::Rename;
            assert_eq!(
                matches!(error, AtomicWriteError::DurabilityUncertain { .. }),
                published
            );
            let (present, absent) = if published {
                (&destination, &staging)
            } else {
                (&staging, &destination)
            };
            assert_eq!(
                OwnerDirectory::open(present).unwrap().identity().unwrap(),
                identity
            );
            assert_eq!(fs::read(present.join("payload")).unwrap(), b"original");
            assert!(!absent.exists());
            assert_eq!(
                matches!(
                    error.into_storage_error(),
                    StorageError::DurabilityUncertain { .. }
                ),
                published
            );
        }
    }
    #[test]
    fn a_staged_directory_is_removed_only_when_its_move_published_nothing() {
        for interrupted in [
            iroha_fs::DirectoryMoveStep::Rename,
            iroha_fs::DirectoryMoveStep::Published,
            iroha_fs::DirectoryMoveStep::Validate,
        ] {
            let temporary = tempfile::tempdir().unwrap();
            let root = canonical_temp_path(&temporary);
            let staging = root.join("staging/original");
            let mut guard = StagingDirectory::create(&staging).unwrap();
            write_atomic(&staging.join("chunks/payload"), b"original").unwrap();
            let live = OwnerDirectory::open_or_create(root.join("live")).unwrap();
            let destination = live.path().join("manifest");
            let result = guard.publish_observed(&destination, |step| {
                if step == interrupted {
                    Err(io::Error::other("move interruption"))
                } else {
                    Ok(())
                }
            });
            assert!(result.is_err());
            drop(guard);
            assert!(!staging.exists());
            assert_eq!(
                destination.join("chunks/payload").exists(),
                interrupted != iroha_fs::DirectoryMoveStep::Rename
            );
        }
    }
    #[cfg(unix)]
    #[test]
    fn a_failed_move_never_removes_what_replaced_the_staged_directory() {
        let temporary = tempfile::tempdir().unwrap();
        let root = canonical_temp_path(&temporary);
        let staging = root.join("staging/original");
        let mut guard = StagingDirectory::create(&staging).unwrap();
        write_atomic(&staging.join("payload"), b"original").unwrap();
        let live = OwnerDirectory::open_or_create(root.join("live")).unwrap();
        let displaced = root.join("displaced");
        let result = guard.publish_observed(&live.path().join("manifest"), |_| {
            fs::rename(&staging, &displaced)?;
            write_atomic(&staging.join("payload"), b"competitor").unwrap();
            Err(io::Error::other("move interruption"))
        });
        assert!(matches!(result, Err(AtomicWriteError::BeforeCommit(_))));
        drop(guard);
        assert_eq!(fs::read(displaced.join("payload")).unwrap(), b"original");
        assert_eq!(fs::read(staging.join("payload")).unwrap(), b"competitor");
    }
    #[test]
    fn an_ingest_that_cannot_publish_leaves_no_copy_behind() {
        let temporary = tempfile::tempdir().unwrap();
        let (_, backend, _) = ingest_test_payload(&temporary, b"already stored", 0xC1);
        let payload = b"a payload whose final name is taken";
        let plan = single_file_plan(payload).unwrap();
        let manifest = test_manifest(payload, &plan, 0xC2);
        let manifest_id = hex::encode(blake3::hash(&manifest.encode().unwrap()).as_bytes());
        let taken = backend.manifests_dir.join(&manifest_id);
        let refused = backend.ingest_manifest_guarded(
            &manifest,
            &plan,
            &mut payload.as_slice(),
            (None, None),
            &mut |_| {
                fs::create_dir(&taken)?;
                Ok(())
            },
        );
        assert!(matches!(refused, Err(StorageError::Io(_))), "{refused:?}");
        let staging = backend.root_dir.join(INGEST_STAGING_DIR_NAME);
        assert_eq!(fs::read_dir(&staging).unwrap().count(), 0);

        fs::remove_dir(&taken).unwrap();
        let stored = backend
            .ingest_manifest(&manifest, &plan, &mut payload.as_slice())
            .expect("the refused ingest left no reservation behind");
        assert_eq!(stored, manifest_id);
        assert_eq!(backend.manifest_and_index_counts(), (2, 2));
    }
    #[test]
    fn native_directory_move_retains_original_for_rollback_and_refuses_existing_target() {
        let temporary = tempfile::tempdir().unwrap();
        let root = canonical_temp_path(&temporary);
        let staging = root.join("staging/original");
        let mut guard = StagingDirectory::create(&staging).unwrap();
        write_atomic(&staging.join("payload"), b"original").unwrap();
        let live = OwnerDirectory::open_or_create(root.join("live")).unwrap();
        let destination = live.path().join("manifest");
        let original = guard.take_original().unwrap();
        let identity = original.identity().unwrap();
        let published = move_original_directory(original, &destination).unwrap();
        assert_eq!(published.moved.identity().unwrap(), identity);
        let rolled_back = published.rollback().unwrap();
        assert_eq!(rolled_back.identity().unwrap(), identity);
        assert!(!destination.exists());
        write_atomic(&destination.join("payload"), b"competitor").unwrap();
        let error = move_original_directory(rolled_back, &destination).unwrap_err();
        assert!(matches!(error, AtomicWriteError::BeforeCommit(_)));
        drop(guard);
        assert_eq!(fs::read(staging.join("payload")).unwrap(), b"original");
        assert_eq!(
            fs::read(destination.join("payload")).unwrap(),
            b"competitor"
        );
    }
    #[test]
    fn native_directory_rollback_keeps_original_source_parent_custody() {
        let temporary = tempfile::tempdir().unwrap();
        let root = canonical_temp_path(&temporary);
        let source_parent = root.join("staging");
        let staging = source_parent.join("original");
        let mut guard = StagingDirectory::create(&staging).unwrap();
        write_atomic(&staging.join("payload"), b"original").unwrap();
        let live = OwnerDirectory::open_or_create(root.join("live")).unwrap();
        let destination = live.path().join("manifest");
        let published =
            move_original_directory(guard.take_original().unwrap(), &destination).unwrap();
        let displaced = root.join("displaced-source-parent");
        let renamed = fs::rename(&source_parent, &displaced);
        #[cfg(unix)]
        {
            renamed.unwrap();
            write_atomic(&source_parent.join("competitor"), b"untouched").unwrap();
            assert!(matches!(
                published.rollback(),
                Err(AtomicWriteError::DurabilityUncertain { .. })
            ));
            assert_eq!(fs::read(destination.join("payload")).unwrap(), b"original");
            assert_eq!(
                fs::read(source_parent.join("competitor")).unwrap(),
                b"untouched"
            );
            assert!(!staging.exists());
            assert!(!displaced.join("original").exists());
        }
        #[cfg(windows)]
        {
            assert!(
                renamed.is_err(),
                "original source parent must stay pinned through the index decision"
            );
            published.rollback().unwrap();
            assert_eq!(fs::read(staging.join("payload")).unwrap(), b"original");
            assert!(!destination.exists());
        }
        drop(guard);
    }
    #[cfg(windows)]
    #[test]
    fn native_storage_parent_handle_prevents_publication_redirection() {
        let temporary = tempfile::tempdir().expect("storage root");
        let root = canonical_temp_path(&temporary);
        let parent = root.join("live");
        let destination = parent.join("artifact");
        write_atomic(&destination, b"previous").unwrap();
        write_atomic_with_directory_sync(&destination, b"complete", |retained| {
            assert!(fs::rename(&parent, root.join("moved")).is_err());
            retained.owner.revalidate()?;
            retained.sync()
        })
        .expect("native parent remains pinned through final sync");
        assert_eq!(fs::read(destination).unwrap(), b"complete");
        assert!(!root.join("moved").exists());
    }
    #[test]
    fn uncertain_commit_fail_stops_subsequent_storage_operations() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let payload = b"fail-stop durability payload";
        let (_config, backend, manifest_id) = ingest_test_payload(&temp_dir, payload, 0xD3);
        let uncertainty = AtomicWriteError::DurabilityUncertain {
            path: only_index_file(&backend),
            source: io::Error::other("injected directory sync failure"),
        };
        backend.fail_stop_durability(&uncertainty);
        assert!(matches!(
            backend.read_payload_range(&manifest_id, 0, 1),
            Err(StorageError::DurabilityPoisoned { .. })
        ));
        let plan = single_file_plan(payload).expect("plan");
        let manifest = test_manifest(payload, &plan, 0xD4);
        let mut reader = &payload[..];
        assert!(matches!(
            backend.ingest_manifest(&manifest, &plan, &mut reader),
            Err(StorageError::DurabilityPoisoned { .. })
        ));
    }
    #[test]
    fn repair_replacement_fail_stops_after_post_rename_sync_failure() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let payload = b"repair replacement durability payload";
        let (_config, backend, manifest_id) = ingest_test_payload(&temp_dir, payload, 0xD5);
        let replacement = backend
            .with_manifest_io(&manifest_id, |manifest| {
                let chunk = manifest.chunk(0).expect("repair chunk").clone();
                backend.replace_chunk_for_repair_with_directory_sync(
                    manifest,
                    &chunk,
                    payload,
                    |_| Err(io::Error::other("injected repair directory sync failure")),
                )
            })
            .expect("acquire repair lifecycle lease");
        assert!(matches!(
            replacement,
            Err(StorageError::DurabilityUncertain { .. })
        ));
        assert!(matches!(
            backend.ensure_durability_healthy(),
            Err(StorageError::DurabilityPoisoned { .. })
        ));
    }
    #[test]
    fn write_atomic_allows_concurrent_writes_to_same_target() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let temp_path = canonical_temp_path(&temp_dir);
        let target = temp_path.join("index.norito");
        let payloads = (0..16)
            .map(|idx| format!("payload-{idx}").into_bytes())
            .collect::<Vec<_>>();
        std::thread::scope(|scope| {
            for payload in &payloads {
                let target = &target;
                scope.spawn(move || write_atomic(target, payload).expect("concurrent write"));
            }
        });
        let final_payload = fs::read(&target).expect("read final payload");
        assert!(payloads.iter().any(|payload| payload == &final_payload));
        let leftovers = fs::read_dir(temp_path)
            .expect("read temp dir")
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().starts_with(".iroha-"))
            .collect::<Vec<_>>();
        assert!(
            leftovers.is_empty(),
            "temporary files should not remain after concurrent writes"
        );
    }
    #[cfg(unix)]
    #[test]
    fn write_atomic_rejects_symlink_output() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let temp_path = canonical_temp_path(&temp_dir);
        let target_path = temp_path.join("target.norito");
        fs::write(&target_path, b"unchanged\n").expect("write target");
        let output_path = temp_path.join("index.norito");
        std::os::unix::fs::symlink(&target_path, &output_path).expect("create symlink");
        let err = write_atomic(&output_path, b"replace").expect_err("reject symlink output");
        let message = err.to_string();
        assert!(
            message.contains("must not be a symlink"),
            "unexpected error: {message}"
        );
        assert_eq!(fs::read(&target_path).expect("read target"), b"unchanged\n");
    }
    #[cfg(unix)]
    include!("store_atomic_path_tests.rs");
    include!("store_schema_identity_tests.rs");
}
