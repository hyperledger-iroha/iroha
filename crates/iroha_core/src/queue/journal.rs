//! Crash-safe local Norito journal for pending queue routing plans.

#[cfg(test)]
use std::{
    collections::VecDeque,
    sync::{
        Arc, Barrier, Mutex as StdMutex,
        atomic::{AtomicUsize, Ordering as AtomicOrdering},
    },
};
use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error as StdError,
    fmt,
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

use iroha_crypto::{Hash, HashOf};
use iroha_data_model::transaction::{SignedTransaction, TransactionEntrypoint};
use norito::codec::{Decode, Encode};

use crate::torii_proxy::QueuePlanAdmissionBindingV2;

use super::{
    LaneQueueReservationKeyV2, QueuePlanAdmissionContextV2, QueuePlanGlobalAdmissionIdentityV2,
    RoutingPlan,
};

const QUEUE_PLAN_JOURNAL_FRAME_DOMAIN: &[u8] = b"iroha:queue-plan-journal-frame:v4";
const QUEUE_PLAN_JOURNAL_RECORD_CLAIM_DOMAIN: &[u8] = b"iroha:queue-plan-journal-record-claim:v4";
const QUEUE_PLAN_JOURNAL_BOOTSTRAP_DOMAIN: &[u8] = b"iroha:queue-plan-journal-bootstrap:v4";
const QUEUE_PLAN_JOURNAL_SNAPSHOT_DOMAIN: &[u8] = b"iroha:queue-plan-journal-snapshot:v4";
const QUEUE_PLAN_JOURNAL_FRAME_MAGIC: [u8; 8] = *b"IRQPJNL4";
const QUEUE_PLAN_JOURNAL_FRAME_COMMIT: [u8; 8] = *b"IRQPEND4";
const QUEUE_PLAN_JOURNAL_FRAME_FORMAT_VERSION: u16 = 4;
const FRAME_HEADER_BYTES: u64 = 8 + 2 + 4 + 4;
const FRAME_TRAILER_BYTES: u64 = Hash::LENGTH as u64 + 8;
// Norito's cumulative element counter for canonical V4 frames stays below the
// wire length. Keep the production allowance at that exact linear bound; the
// calibration tests below independently measure payload-heavy and
// allocation-dense frames.
const FRAME_DECODE_ELEMENT_AMPLIFICATION_LIMIT: usize = 1;
// Owned decoding retains the canonical archive while materializing nested
// transaction and routing values. Calibrate both a payload-heavy frame and an
// allocation-dense frame, then exercise the latter at the maximum admitted
// instruction count, so this multiplier is not based on one object-graph
// shape.
const FRAME_DECODE_ALLOCATION_AMPLIFICATION_LIMIT: usize = 26;
const FRAME_DECODE_ALLOCATION_FIXED_OVERHEAD_BYTES: usize = 64 * 1024;

/// Version of durable queue plan journal records.
pub const QUEUE_PLAN_JOURNAL_VERSION: u16 = 4;

type SignedTxHash = HashOf<SignedTransaction>;
type QueuePlanJournalKey = HashOf<TransactionEntrypoint>;

#[derive(Clone, Debug, PartialEq, Eq)]
struct QueuePlanJournalLivePosition {
    plan_digest: Hash,
    claim_digest: Hash,
    ownership_position: u64,
    record: QueuePlanJournalRecordV4,
}

impl QueuePlanJournalLivePosition {
    fn global_admission_binding(&self) -> io::Result<QueuePlanAdmissionBindingV2> {
        let durable_admission = super::QueuePlanDurableAdmissionV2 {
            version: super::QUEUE_PLAN_DURABLE_ADMISSION_VERSION_V2,
            context: self.record.admission_context.clone(),
            global_admission_identity: self.record.global_admission_identity.clone(),
            routing_plan: self.record.routing_plan.clone(),
            entrypoint_hash: self.record.entrypoint_hash.clone(),
            signed_transaction_hash: self.record.signed_transaction_hash.clone(),
            enqueue_timestamp_ms: self.record.enqueue_timestamp_ms,
            journal_record_digest: self.claim_digest,
        };
        let binding = QueuePlanAdmissionBindingV2::try_from_durable_admission(&durable_admission)
            .map_err(invalid_data)?;
        binding
            .validate_for_transaction_and_plan(&self.record.entrypoint, &self.record.routing_plan)
            .map_err(invalid_data)?;
        Ok(binding)
    }

    fn validate_global_admission_for_reservation_commit(
        &self,
        key: &LaneQueueReservationKeyV2,
    ) -> io::Result<()> {
        if self.record.entrypoint_hash != key.entrypoint_hash
            || self.plan_digest != key.routing_plan_digest
            || self.record.admission_context.proposal_height != key.proposal_height
        {
            return Err(invalid_data(
                "queue plan journal global-admission tombstone does not match the live entrypoint, routing plan, or admitting height",
            ));
        }
        self.global_admission_binding()?
            .validate_for_lane_reservation_commit(key)
            .map_err(invalid_data)
    }
}

/// One exact removal carried by an atomic queue-plan journal batch tombstone.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
#[norito(deny_unknown_fields)]
struct QueuePlanJournalRemovalV4 {
    /// Typed canonical queue identity.
    entrypoint_hash: HashOf<TransactionEntrypoint>,
    /// Full routing-plan digest that was removed.
    plan_digest: Hash,
    /// Digest of the exact live Put claim being tombstoned.
    claim_digest: Hash,
}

/// Explicit resource limits for queue plan journal append and replay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QueuePlanJournalLimits {
    /// File size at which compaction should be considered.
    pub max_bytes_before_compact: u64,
    /// Maximum Norito payload bytes in any one frame.
    pub max_frame_payload_bytes: u64,
    /// Maximum total journal file bytes accepted or appended.
    pub max_file_bytes: u64,
    /// Maximum distinct live entrypoint identities at every replay prefix.
    ///
    /// Repeated Put frames for one entrypoint replace its latest plan without consuming another
    /// slot. A matching Remove releases the slot. Enforcing this while scanning prevents a
    /// final-small journal from amplifying the reconstruction map with an unbounded Put prefix.
    pub max_live_records: usize,
}

impl QueuePlanJournalLimits {
    /// Construct explicit queue plan journal limits.
    #[must_use]
    pub const fn new(
        max_bytes_before_compact: u64,
        max_frame_payload_bytes: u64,
        max_file_bytes: u64,
        max_live_records: usize,
    ) -> Self {
        Self {
            max_bytes_before_compact,
            max_frame_payload_bytes,
            max_file_bytes,
            max_live_records,
        }
    }

    fn validate(self) -> io::Result<Self> {
        if self.max_bytes_before_compact == 0 {
            return Err(invalid_input(
                "queue plan journal compaction threshold must be nonzero",
            ));
        }
        if self.max_frame_payload_bytes == 0 || self.max_frame_payload_bytes > u64::from(u32::MAX) {
            return Err(invalid_input(
                "queue plan journal frame payload limit must be in 1..=u32::MAX",
            ));
        }
        if self.max_live_records == 0 {
            return Err(invalid_input(
                "queue plan journal live-record limit must be nonzero",
            ));
        }
        let minimum_file_bytes = FRAME_HEADER_BYTES
            .checked_add(FRAME_TRAILER_BYTES)
            .and_then(|bytes| bytes.checked_add(1))
            .expect("constant frame size must fit u64");
        if self.max_file_bytes < minimum_file_bytes {
            return Err(invalid_input(
                "queue plan journal file limit cannot hold one framed payload byte",
            ));
        }
        if self.max_bytes_before_compact > self.max_file_bytes {
            return Err(invalid_input(
                "queue plan journal compaction threshold exceeds the file limit",
            ));
        }
        let bootstrap_payload = norito::encode_canonical(&bootstrap_frame()).map_err(|error| {
            invalid_input(format!(
                "queue plan journal bootstrap cannot be encoded: {error}"
            ))
        })?;
        let bootstrap_payload_bytes = u64::try_from(bootstrap_payload.len())
            .map_err(|_| invalid_input("queue plan journal bootstrap exceeds u64"))?;
        if bootstrap_payload_bytes == 0 || bootstrap_payload_bytes > self.max_frame_payload_bytes {
            return Err(invalid_input(
                "queue plan journal frame limit cannot hold the V4 bootstrap payload",
            ));
        }
        let bootstrap_frame_bytes = FRAME_HEADER_BYTES
            .checked_add(bootstrap_payload_bytes)
            .and_then(|bytes| bytes.checked_add(FRAME_TRAILER_BYTES))
            .ok_or_else(|| invalid_input("queue plan journal bootstrap frame size overflow"))?;
        if bootstrap_frame_bytes > self.max_file_bytes {
            return Err(invalid_input(
                "queue plan journal file limit cannot hold the V4 bootstrap frame",
            ));
        }
        if bootstrap_frame_bytes > self.max_bytes_before_compact {
            return Err(invalid_input(
                "queue plan journal compaction threshold cannot be smaller than its V4 bootstrap frame",
            ));
        }
        Ok(self)
    }
}

/// Pending transaction routing-plan journal record.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub struct QueuePlanJournalRecordV4 {
    /// Record format version.
    pub version: u16,
    /// Canonical transaction entrypoint.
    pub entrypoint: TransactionEntrypoint,
    /// Canonical queue identity: the typed hash of `entrypoint`.
    pub entrypoint_hash: HashOf<TransactionEntrypoint>,
    /// Real signed-transaction hash when this entrypoint contains one.
    pub signed_transaction_hash: Option<SignedTxHash>,
    /// Full routing plan admitted for this transaction.
    pub routing_plan: RoutingPlan,
    /// Exact coherent committed generation that admitted `routing_plan`.
    pub admission_context: QueuePlanAdmissionContextV2,
    /// Canonical ingress enqueue timestamp in milliseconds.
    pub enqueue_timestamp_ms: u64,
    /// Global chain/request identity for a globally certified admission.
    ///
    /// Ordinary internal queue ownership has no global identity. QueuePlanSynced ownership must
    /// carry this field and reproduce it exactly after restart.
    pub global_admission_identity: Option<QueuePlanGlobalAdmissionIdentityV2>,
}

impl QueuePlanJournalRecordV4 {
    /// Construct a version-4 journal record.
    #[must_use]
    pub fn new(
        entrypoint: TransactionEntrypoint,
        routing_plan: RoutingPlan,
        admission_context: QueuePlanAdmissionContextV2,
        enqueue_timestamp_ms: u64,
        global_admission_identity: Option<QueuePlanGlobalAdmissionIdentityV2>,
    ) -> Self {
        let entrypoint_hash = entrypoint.hash();
        let signed_transaction_hash = match &entrypoint {
            TransactionEntrypoint::External(signed) => Some(signed.hash()),
            TransactionEntrypoint::SealedReveal(reveal) => Some(reveal.signed_transaction().hash()),
            TransactionEntrypoint::SealedCommitment(_)
            | TransactionEntrypoint::PrivateKaigi(_)
            | TransactionEntrypoint::Time(_) => None,
        };
        Self {
            version: QUEUE_PLAN_JOURNAL_VERSION,
            entrypoint,
            entrypoint_hash,
            signed_transaction_hash,
            routing_plan,
            admission_context,
            enqueue_timestamp_ms,
            global_admission_identity,
        }
    }

    /// Digest paired with removals to avoid deleting a re-admitted hash with a new plan.
    #[must_use]
    pub fn plan_digest(&self) -> Hash {
        self.routing_plan.digest()
    }

    /// Digest of the exact canonical record persisted by a strict durable Put.
    ///
    /// This excludes the append-only frame envelope so admission certificates can
    /// rederive the claim from the submitted entrypoint, routing plan, and enqueue
    /// timestamp without depending on a journal file offset.
    ///
    /// # Errors
    /// Returns a Norito encoding error if the canonical record cannot be encoded.
    pub fn claim_digest(&self) -> Result<Hash, norito::Error> {
        norito::encode_canonical(self).map(|bytes| {
            Hash::new_from_chunks(&[QUEUE_PLAN_JOURNAL_RECORD_CLAIM_DOMAIN, bytes.as_slice()])
        })
    }
}

/// One append-only queue plan journal operation.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
enum QueuePlanJournalFrameV4 {
    /// Typed file-format marker atomically installed before any ownership operation.
    Bootstrap {
        /// Bootstrap format version.
        version: u16,
        /// Domain-separated identity of this exact first-release journal layout.
        format_digest: Hash,
    },
    /// Add or replace a pending queue record.
    Put(QueuePlanJournalRecordV4),
    /// Tombstone a pending queue record.
    Remove {
        /// Typed canonical queue identity.
        entrypoint_hash: HashOf<TransactionEntrypoint>,
        /// Full routing-plan digest that was removed.
        plan_digest: Hash,
        /// Digest of the exact live Put claim being tombstoned.
        claim_digest: Hash,
    },
    /// Atomically tombstone a validated set of pending queue records.
    ///
    /// Replay applies this frame only when every removal matches the live state at the same
    /// prefix. One absent, duplicate, or mismatched removal invalidates the complete frame.
    RemoveBatch(Vec<QueuePlanJournalRemovalV4>),
}

/// Typed failure from a strict, synchronously durable journal replacement.
#[derive(Debug)]
pub enum QueuePlanJournalStrictPutError {
    /// The replacement is known not to be live after the method returns.
    DefinitelyNotLive {
        /// Underlying validation, capacity, write, or synchronization error.
        source: io::Error,
        /// Whether the journal must remain fail-closed until restart repair.
        journal_faulted: bool,
    },
    /// The replacement may or may not be live and requires restart reconciliation.
    OutcomeIndeterminate {
        /// Underlying append or synchronization error.
        source: io::Error,
    },
}

impl QueuePlanJournalStrictPutError {
    /// Return whether the replacement outcome requires reconciliation.
    #[must_use]
    pub const fn is_indeterminate(&self) -> bool {
        matches!(self, Self::OutcomeIndeterminate { .. })
    }

    /// Return whether the journal must be faulted after this error.
    #[must_use]
    pub const fn journal_faulted(&self) -> bool {
        match self {
            Self::DefinitelyNotLive {
                journal_faulted, ..
            } => *journal_faulted,
            Self::OutcomeIndeterminate { .. } => true,
        }
    }

    /// Borrow the underlying I/O error.
    #[must_use]
    pub const fn source(&self) -> &io::Error {
        match self {
            Self::DefinitelyNotLive { source, .. } | Self::OutcomeIndeterminate { source } => {
                source
            }
        }
    }

    /// Consume this error and return its underlying I/O error.
    #[must_use]
    pub fn into_source(self) -> io::Error {
        match self {
            Self::DefinitelyNotLive { source, .. } | Self::OutcomeIndeterminate { source } => {
                source
            }
        }
    }

    fn definitely_not_live(source: io::Error, journal_faulted: bool) -> Self {
        Self::DefinitelyNotLive {
            source,
            journal_faulted,
        }
    }

    fn indeterminate(source: io::Error) -> Self {
        Self::OutcomeIndeterminate { source }
    }
}

impl fmt::Display for QueuePlanJournalStrictPutError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DefinitelyNotLive {
                source,
                journal_faulted,
            } => write!(
                formatter,
                "queue plan journal replacement is definitely not live (journal_faulted={journal_faulted}): {source}"
            ),
            Self::OutcomeIndeterminate { source } => write!(
                formatter,
                "queue plan journal replacement outcome is indeterminate: {source}"
            ),
        }
    }
}

impl StdError for QueuePlanJournalStrictPutError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        Some(QueuePlanJournalStrictPutError::source(self))
    }
}

/// Result of an exact, synchronously durable queue-plan tombstone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueuePlanJournalExactRemoveResult {
    /// The exact currently live routing plan was durably tombstoned.
    Removed,
    /// No live record exists for this entrypoint; a prior identical removal is already complete.
    AlreadyAbsent,
}

/// Append-only queue plan journal with bounded repair and atomic compaction.
pub struct QueuePlanJournal {
    path: PathBuf,
    limits: QueuePlanJournalLimits,
    durable_writes: bool,
    file: File,
    file_identity: JournalFileIdentity,
    known_len: u64,
    parent: File,
    parent_identity: JournalFileIdentity,
    tombstones: u64,
    poisoned: bool,
    #[cfg(test)]
    replay_scans: AtomicUsize,
    #[cfg(test)]
    injected_faults: StdMutex<VecDeque<QueuePlanJournalTestFault>>,
    #[cfg(test)]
    exact_remove_failure_after: Option<usize>,
    #[cfg(test)]
    append_handoff: StdMutex<Option<(Arc<Barrier>, Arc<Barrier>)>>,
}

/// Test-only journal phase fault.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum QueuePlanJournalTestFault {
    /// Fail before writing any bytes of a strict replacement Put frame.
    ReplaceBeforeAppend,
    /// Write only a strict replacement Put frame prefix and report ambiguity.
    ReplacePartialWrite,
    /// Leave one full-length garbage header as a simulated phase-one torn write.
    ReplaceHeaderFullTear,
    /// Stop after durably publishing the frame header and body/checksum, before its commit marker.
    ReplaceAfterBodySync,
    /// Write only a commit-marker prefix after the durable frame body.
    ReplaceCommitPartialWrite,
    /// Write the complete replacement Put, then report ambiguity before commit-marker sync.
    ReplaceAfterFullWrite,
    /// Report failure before strict replacement file synchronization.
    ReplaceSync,
    /// Report failure after replacement file sync but before parent-directory sync.
    ReplaceParentSync,
    /// Report failure after general file sync but before parent-directory sync.
    GeneralParentSync,
    /// Fail after creating the compaction replacement but before writing it.
    CompactionAfterTempCreate,
    /// Fail after replacing the journal path but before syncing its parent.
    CompactionAfterRename,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AppendPhase {
    Replace,
    #[cfg(test)]
    OrdinaryPut,
    OrdinaryRemove,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SyncPhase {
    Replace,
    General,
}

struct AppendFailure {
    source: io::Error,
    definitely_incomplete: bool,
    journal_faulted: bool,
}

/// Deferred durability work requested by a journal append.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct QueuePlanJournalFlush {
    sync_data: bool,
    compact: bool,
}

/// Prepared live-record replay bound to one inode and file-length snapshot.
pub struct QueuePlanJournalReplay {
    path: PathBuf,
    file: File,
    file_identity: JournalFileIdentity,
    parent: File,
    parent_identity: JournalFileIdentity,
    snapshot_len: u64,
    snapshot_digest: Hash,
    live_positions: BTreeMap<QueuePlanJournalKey, QueuePlanJournalLivePosition>,
    removed_positions: BTreeMap<QueuePlanJournalKey, QueuePlanJournalLivePosition>,
}

struct PendingCompactionTemp {
    path: PathBuf,
    file: File,
    file_identity: JournalFileIdentity,
    snapshot_len: u64,
    parent: File,
    parent_identity: JournalFileIdentity,
}

impl PendingCompactionTemp {
    fn verify(&self) -> io::Result<()> {
        if verify_open_regular_parent(&self.path, &self.parent)? != self.parent_identity {
            return Err(invalid_data(
                "queue plan journal compaction temp parent identity changed during recovery",
            ));
        }
        if verify_open_regular_path(&self.path, &self.file)? != self.file_identity {
            return Err(invalid_data(
                "queue plan journal compaction temp path no longer identifies its recovery snapshot",
            ));
        }
        let metadata = self.file.metadata()?;
        if journal_file_identity(&metadata) != self.file_identity
            || !journal_file_is_single_link(&metadata)
            || metadata.len() != self.snapshot_len
        {
            return Err(invalid_data(
                "queue plan journal compaction temp identity, link count, or length changed during recovery",
            ));
        }
        if verify_open_regular_parent(&self.path, &self.parent)? != self.parent_identity {
            return Err(invalid_data(
                "queue plan journal compaction temp parent changed while validating recovery",
            ));
        }
        Ok(())
    }
}

impl QueuePlanJournalReplay {
    fn verify_snapshot_storage(&self) -> io::Result<()> {
        if verify_open_regular_parent(&self.path, &self.parent)? != self.parent_identity {
            return Err(invalid_data(
                "queue plan journal replay parent identity changed after snapshot",
            ));
        }
        if verify_open_regular_path(&self.path, &self.file)? != self.file_identity {
            return Err(invalid_data(
                "queue plan journal replay path no longer identifies its snapshot file",
            ));
        }
        let metadata = self.file.metadata()?;
        if journal_file_identity(&metadata) != self.file_identity
            || !journal_file_is_single_link(&metadata)
            || metadata.len() != self.snapshot_len
        {
            return Err(invalid_data(
                "queue plan journal replay snapshot identity, link count, or length changed",
            ));
        }
        if verify_open_regular_parent(&self.path, &self.parent)? != self.parent_identity {
            return Err(invalid_data(
                "queue plan journal replay parent identity changed while validating snapshot",
            ));
        }
        Ok(())
    }

    fn verify_snapshot_content(&mut self) -> io::Result<()> {
        self.verify_snapshot_storage()?;
        let observed = journal_snapshot_digest(&mut self.file, self.snapshot_len)?;
        self.verify_snapshot_storage()?;
        if observed != self.snapshot_digest {
            return Err(invalid_data(
                "queue plan journal replay snapshot content changed after preparation",
            ));
        }
        Ok(())
    }

    /// Return the number of live records captured by this replay snapshot.
    #[must_use]
    pub fn len(&self) -> usize {
        self.live_positions.len()
    }

    /// Authenticate and materialize every live record in original append order.
    ///
    /// The complete prepared snapshot, every materialized record, and the complete snapshot
    /// again are verified before any record leaves this method. This makes the returned vector
    /// the only externally visible result of replay verification: a malformed later record or
    /// same-length snapshot drift cannot expose an authenticated-looking prefix.
    ///
    /// # Errors
    /// Returns I/O, malformed-frame, materialized-record, or snapshot consistency errors.
    pub fn into_verified_records(mut self) -> io::Result<Vec<QueuePlanJournalRecordV4>> {
        let records = self.live_positions.len();
        self.verify_snapshot_content()?;

        let mut ordered = std::mem::take(&mut self.live_positions)
            .into_iter()
            .collect::<Vec<_>>();
        ordered.sort_unstable_by_key(|(_key, live)| live.ownership_position);
        let mut verified = Vec::with_capacity(records);
        for (entrypoint_hash, live) in ordered {
            self.verify_snapshot_storage()?;
            let record = live.record;
            let claim_digest = record.claim_digest().map_err(|error| {
                invalid_data(format!(
                    "queue plan journal materialized live frame claim cannot be encoded: {error}"
                ))
            })?;
            if record.entrypoint_hash != entrypoint_hash
                || record.plan_digest() != live.plan_digest
                || claim_digest != live.claim_digest
            {
                return Err(invalid_data(
                    "queue plan journal materialized live frame identity, plan digest, or claim changed",
                ));
            }
            verified.push(record);
        }
        self.verify_snapshot_content()?;
        Ok(verified)
    }

    /// Visit verified live records in original append order with `handle_record`.
    ///
    /// Replay authenticates and materializes the complete bounded snapshot before the first
    /// callback. Errors returned by the callback can still occur after an earlier callback has
    /// completed.
    ///
    /// # Errors
    /// Returns I/O errors, malformed-frame errors, snapshot consistency errors, or errors
    /// returned by `handle_record`.
    pub fn for_each_record<F>(self, mut handle_record: F) -> io::Result<usize>
    where
        F: FnMut(QueuePlanJournalRecordV4) -> io::Result<()>,
    {
        let records = self.into_verified_records()?;
        let record_count = records.len();
        for record in records {
            handle_record(record)?;
        }
        Ok(record_count)
    }
}

impl QueuePlanJournalFlush {
    /// Merge two deferred flush requests.
    #[must_use]
    #[cfg(test)]
    pub fn combine(self, other: Self) -> Self {
        Self {
            sync_data: self.sync_data || other.sync_data,
            compact: self.compact || other.compact,
        }
    }

    /// Return whether there is any deferred work.
    #[must_use]
    pub fn is_needed(self) -> bool {
        self.sync_data || self.compact
    }

    /// Return whether the journal data file should be synced.
    #[must_use]
    pub fn sync_data(self) -> bool {
        self.sync_data
    }

    /// Return whether journal compaction should be considered.
    #[must_use]
    pub fn compact(self) -> bool {
        self.compact
    }
}

impl QueuePlanJournal {
    /// Open or create a bounded V4 queue plan journal.
    ///
    /// An empty canonical file is only an initialization state: before this method returns it is
    /// atomically replaced by a durable typed V4 bootstrap frame. Every initialized journal must
    /// begin with exactly that marker, and every nonempty legacy, headerless, or unknown layout
    /// fails closed. Startup repairs only a bounded terminal tear admitted by the staged V4 write
    /// protocol after the bootstrap and durably synchronizes both the repaired file and its parent
    /// directory.
    ///
    /// # Errors
    /// Returns path validation, repair, limit, corruption, or file-opening errors.
    pub fn open_with_limits(
        path: impl AsRef<Path>,
        limits: QueuePlanJournalLimits,
        durable_writes: bool,
    ) -> io::Result<Self> {
        let limits = limits.validate()?;
        let requested_path = normalize_platform_managed_alias(path.as_ref())?;
        prepare_regular_journal_parent(&requested_path)?;
        let path = canonical_journal_path(&requested_path)?;
        prepare_regular_journal_parent(&path)?;
        let pending_compaction = open_pending_compaction_temp(&path.with_extension("tmp"), limits)?;
        if pending_compaction.is_some() {
            match fs::symlink_metadata(&path) {
                Ok(canonical)
                    if !journal_file_is_indirect(&canonical)
                        && canonical.is_file()
                        && journal_file_is_single_link(&canonical)
                        && canonical.len() != 0 => {}
                Ok(_) => {
                    return Err(invalid_data(
                        "queue plan journal compaction temp requires an initialized single-link canonical journal",
                    ));
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    return Err(invalid_data(
                        "queue plan journal compaction temp cannot recreate a missing canonical journal without a source-bound completion marker",
                    ));
                }
                Err(error) => return Err(error),
            }
        }
        prepare_regular_journal_path(&path)?;
        ensure_durable_v4_bootstrap(&path, limits)?;
        repair_incomplete_tail(&path, limits)?;
        if let Some(pending_compaction) = pending_compaction {
            reconcile_pending_compaction_temp(&path, limits, pending_compaction)?;
        }
        let mut file = open_regular_append(&path)?;
        let file_identity = verify_open_regular_path(&path, &file)?;
        let known_len = file.metadata()?.len();
        let parent = open_regular_parent(&path)?;
        let parent_identity = verify_open_regular_parent(&path, &parent)?;
        // Bind `known_len` only after validating the exact bytes seen through the cached append
        // handle. This closes the interval between startup repair and handle binding in which a
        // second writer could otherwise extend the inode and have unvalidated bytes adopted as the
        // journal's trusted length.
        scan_file(
            &mut file,
            known_len,
            limits,
            ScanMode::Strict,
            None,
            |_position, _frame| Ok(()),
        )?;
        if verify_open_regular_path(&path, &file)? != file_identity
            || file.metadata()?.len() != known_len
            || verify_open_regular_parent(&path, &parent)? != parent_identity
        {
            return Err(invalid_data(
                "queue plan journal file, parent identity, or length changed while binding its cached handles",
            ));
        }
        Ok(Self {
            path,
            limits,
            durable_writes,
            file,
            file_identity,
            known_len,
            parent,
            parent_identity,
            tombstones: 0,
            poisoned: false,
            #[cfg(test)]
            replay_scans: AtomicUsize::new(0),
            #[cfg(test)]
            injected_faults: StdMutex::new(VecDeque::new()),
            #[cfg(test)]
            exact_remove_failure_after: None,
            #[cfg(test)]
            append_handoff: StdMutex::new(None),
        })
    }

    /// Return whether an append or durability boundary requires restart repair.
    #[cfg(test)]
    #[must_use]
    pub const fn is_poisoned(&self) -> bool {
        self.poisoned
    }

    /// Return the number of full content-bound replay scans performed by this open journal.
    #[cfg(test)]
    #[must_use]
    pub fn replay_scan_count(&self) -> usize {
        self.replay_scans.load(AtomicOrdering::Relaxed)
    }

    /// Reset the test-only full replay-scan counter.
    #[cfg(test)]
    pub fn reset_replay_scan_count(&self) {
        self.replay_scans.store(0, AtomicOrdering::Relaxed);
    }

    /// Durably replace the live record for one canonical queue identity.
    ///
    /// The replacement publishes its fixed header, body/checksum, and commit marker through three
    /// ordered file-durability phases, followed by parent-directory synchronization. Replay treats
    /// the latest complete Put for an entrypoint as authoritative, so a retry is idempotent and no
    /// compensating Remove is ever emitted. Replacement-only history is compacted proactively at
    /// the configured threshold and forced once before a capacity rejection. Once any replacement
    /// bytes may have been written, every failure is indeterminate and poisons this open journal
    /// until restart repair determines which complete frame is live.
    ///
    /// # Errors
    /// Returns a typed result distinguishing a pre-append rejection from an outcome requiring
    /// restart reconciliation.
    pub fn replace_strict_durable(
        &mut self,
        record: QueuePlanJournalRecordV4,
    ) -> Result<(), QueuePlanJournalStrictPutError> {
        if self.poisoned {
            return Err(QueuePlanJournalStrictPutError::indeterminate(
                poisoned_journal_error(),
            ));
        }

        let replacement = encode_frame(&QueuePlanJournalFrameV4::Put(record), self.limits)
            .map_err(|error| QueuePlanJournalStrictPutError::definitely_not_live(error, false))?;
        if let Err(initial_capacity_error) = self.ensure_append_capacity(replacement.len()) {
            if self.poisoned {
                return Err(QueuePlanJournalStrictPutError::indeterminate(
                    initial_capacity_error,
                ));
            }
            // Replacement-only histories have no tombstones, so waiting for a Remove-triggered
            // compaction can permanently exhaust `max_file_bytes`. A forced preflight rewrite
            // retains one latest Put per entrypoint in its original FIFO ownership order. The
            // incoming replacement is not part of that rewrite, hence any preflight failure is
            // definitely-not-live even though the journal itself must remain faulted.
            if let Err(error) = self.compact(true) {
                self.poisoned = true;
                return Err(QueuePlanJournalStrictPutError::definitely_not_live(
                    error, true,
                ));
            }
            if let Err(error) = self.ensure_append_capacity(replacement.len()) {
                return Err(if self.poisoned {
                    QueuePlanJournalStrictPutError::indeterminate(error)
                } else {
                    QueuePlanJournalStrictPutError::definitely_not_live(error, false)
                });
            }
        }

        if let Err(failure) = self.append_encoded(&replacement, AppendPhase::Replace) {
            let error = if failure.definitely_incomplete && !failure.journal_faulted {
                QueuePlanJournalStrictPutError::definitely_not_live(failure.source, false)
            } else {
                QueuePlanJournalStrictPutError::indeterminate(failure.source)
            };
            return Err(error);
        }

        if let Err(error) = self.sync_all_raw(SyncPhase::Replace) {
            return Err(QueuePlanJournalStrictPutError::indeterminate(error));
        }
        // Compact only after the replacement frame and its parent entry are durable. If this
        // rewrite fails, the replacement may be reachable through either the old append history
        // or the renamed compacted file, so the only sound result is indeterminate reconciliation.
        if self.known_len > self.limits.max_bytes_before_compact
            && let Err(error) = self.compact(false)
        {
            self.poisoned = true;
            return Err(QueuePlanJournalStrictPutError::indeterminate(error));
        }
        Ok(())
    }

    /// Durably tombstone the exact currently live routing plan for one entrypoint.
    ///
    /// The journal first reconstructs and content-binds its bounded live snapshot. An absent
    /// entrypoint is an idempotent success. A present entrypoint with any other plan digest fails
    /// closed without appending; a stale cleanup can therefore never delete a replacement plan
    /// for the same queue identity.
    ///
    /// # Errors
    /// Returns malformed-snapshot, mismatched-plan, capacity, compaction, append, or durability
    /// errors. Any ambiguous append or synchronization boundary poisons this open journal.
    pub fn remove_exact_strict_durable(
        &mut self,
        entrypoint_hash: HashOf<TransactionEntrypoint>,
        plan_digest: Hash,
        claim_digest: Hash,
    ) -> io::Result<QueuePlanJournalExactRemoveResult> {
        self.remove_many_exact_strict_durable([(entrypoint_hash, plan_digest, claim_digest)])?
            .into_iter()
            .next()
            .ok_or_else(|| invalid_data("queue plan journal exact tombstone result is missing"))
    }

    /// Durably tombstone a batch of exact currently live routing plans.
    ///
    /// The complete content-bound live snapshot and every requested identity are validated before
    /// the first Remove append. Absent targets are idempotent successes. If capacity requires a
    /// compaction, all targets are revalidated as one batch before append. A crash may therefore
    /// leave only a durable prefix of tombstones, and retry safely treats that prefix as absent.
    ///
    /// # Errors
    /// Returns malformed-snapshot, duplicate-target, mismatched-claim, capacity, compaction,
    /// append, or durability errors. Any ambiguous append or synchronization boundary poisons this
    /// open journal.
    pub fn remove_many_exact_strict_durable<I>(
        &mut self,
        removals: I,
    ) -> io::Result<Vec<QueuePlanJournalExactRemoveResult>>
    where
        I: IntoIterator<Item = (HashOf<TransactionEntrypoint>, Hash, Hash)>,
    {
        self.ensure_healthy()?;
        let removals = removals.into_iter().collect::<Vec<_>>();
        if removals.is_empty() {
            return Ok(Vec::new());
        }
        let mut unique_targets = BTreeMap::new();
        for (entrypoint_hash, plan_digest, claim_digest) in &removals {
            if unique_targets
                .insert(*entrypoint_hash, (*plan_digest, *claim_digest))
                .is_some()
            {
                return Err(invalid_input(
                    "queue plan journal exact tombstone batch contains a duplicate entrypoint",
                ));
            }
        }

        let classify =
            |mut replay: QueuePlanJournalReplay|
             -> io::Result<Vec<QueuePlanJournalExactRemoveResult>> {
                replay.verify_snapshot_content()?;
                removals
                    .iter()
                    .map(
                        |(entrypoint_hash, plan_digest, claim_digest)| match replay
                            .live_positions
                            .get(entrypoint_hash)
                        {
                            None => Ok(QueuePlanJournalExactRemoveResult::AlreadyAbsent),
                            Some(live)
                                if live.plan_digest != *plan_digest
                                    || live.claim_digest != *claim_digest =>
                            {
                                Err(invalid_data(
                                    "queue plan journal exact tombstone does not match the currently live claim",
                                ))
                            }
                            Some(_) => Ok(QueuePlanJournalExactRemoveResult::Removed),
                        },
                    )
                    .collect()
            };
        let results = classify(self.prepare_replay()?)?;
        let mut encoded_frames = Vec::new();
        let mut encoded_bytes = 0_usize;
        for ((entrypoint_hash, plan_digest, claim_digest), result) in removals.iter().zip(&results)
        {
            if *result == QueuePlanJournalExactRemoveResult::AlreadyAbsent {
                continue;
            }
            let encoded = encode_frame(
                &QueuePlanJournalFrameV4::Remove {
                    entrypoint_hash: *entrypoint_hash,
                    plan_digest: *plan_digest,
                    claim_digest: *claim_digest,
                },
                self.limits,
            )?;
            encoded_bytes = encoded_bytes.checked_add(encoded.len()).ok_or_else(|| {
                invalid_data("queue plan journal exact tombstone batch capacity overflow")
            })?;
            encoded_frames.push(encoded);
        }
        if encoded_frames.is_empty() {
            return Ok(results);
        }

        if let Err(initial_capacity_error) = self.ensure_append_capacity(encoded_bytes) {
            if self.poisoned {
                return Err(initial_capacity_error);
            }
            self.compact(true)?;
            if classify(self.prepare_replay()?)? != results {
                return Err(invalid_data(
                    "queue plan journal exact tombstone batch changed during preflight compaction",
                ));
            }
            self.ensure_append_capacity(encoded_bytes)?;
        }
        for encoded in encoded_frames {
            self.append_encoded(&encoded, AppendPhase::OrdinaryRemove)
                .map_err(|failure| failure.source)?;
            self.tombstones = self.tombstones.saturating_add(1);
            #[cfg(test)]
            if let Some(remaining) = self.exact_remove_failure_after {
                if remaining <= 1 {
                    self.exact_remove_failure_after = None;
                    self.poisoned = true;
                    return Err(io::Error::other(
                        "injected queue plan journal failure after a durable exact tombstone prefix",
                    ));
                }
                self.exact_remove_failure_after = Some(remaining - 1);
            }
        }
        self.sync_all_raw(SyncPhase::General)?;
        Ok(results)
    }

    /// Atomically and durably tombstone a bounded batch of exact queue-plan claims.
    ///
    /// Every `(entrypoint, plan, claim)` identity is checked against one complete,
    /// content-bound replay snapshot before append. A target must be either the exact currently
    /// live claim or the exact claim retained by its latest tombstone; an unproven absence,
    /// duplicate, mismatch, or ABA replacement rejects the complete batch without appending.
    /// All currently live targets are encoded in one staged `RemoveBatch` frame and that complete
    /// frame is synchronously persisted before success is returned. Replay therefore observes
    /// either every new tombstone or none of them, never a durable member prefix.
    ///
    /// # Errors
    /// Returns malformed-target, duplicate, absent, mismatched, snapshot, capacity, compaction,
    /// append, or synchronization errors. Any ambiguous append or synchronization boundary
    /// poisons this open journal.
    #[cfg(test)]
    pub fn remove_many_exact_atomic_strict_durable(
        &mut self,
        removals: &[(HashOf<TransactionEntrypoint>, Hash, Hash)],
    ) -> io::Result<Vec<QueuePlanJournalExactRemoveResult>> {
        self.remove_many_exact_atomic_strict_durable_inner(removals, false)
    }

    /// Atomically and durably tombstone a bounded batch that must be wholly live.
    ///
    /// Unlike `remove_many_exact_atomic_strict_durable`, this startup-publication form
    /// rejects an exactly retained tombstone before append. Success therefore proves that every
    /// requested live claim participated in the one durable `RemoveBatch`; the caller has no
    /// post-durability outcome vector to interpret.
    ///
    /// # Errors
    /// Returns the same errors as `remove_many_exact_atomic_strict_durable`, and rejects
    /// any target that is already absent before writing.
    pub fn remove_all_live_exact_atomic_strict_durable(
        &mut self,
        removals: &[(HashOf<TransactionEntrypoint>, Hash, Hash)],
    ) -> io::Result<()> {
        let _ = self.remove_many_exact_atomic_strict_durable_inner(removals, true)?;
        Ok(())
    }

    fn remove_many_exact_atomic_strict_durable_inner(
        &mut self,
        removals: &[(HashOf<TransactionEntrypoint>, Hash, Hash)],
        require_all_live: bool,
    ) -> io::Result<Vec<QueuePlanJournalExactRemoveResult>> {
        self.ensure_healthy()?;
        if removals.is_empty() {
            return Ok(Vec::new());
        }
        if removals.len() > self.limits.max_live_records {
            return Err(invalid_input(
                "queue plan journal atomic exact-removal batch exceeds the live-record limit",
            ));
        }

        let requested = removals
            .iter()
            .map(
                |(entrypoint_hash, plan_digest, claim_digest)| QueuePlanJournalRemovalV4 {
                    entrypoint_hash: *entrypoint_hash,
                    plan_digest: *plan_digest,
                    claim_digest: *claim_digest,
                },
            )
            .collect::<Vec<_>>();
        validate_frame(&QueuePlanJournalFrameV4::RemoveBatch(requested.clone()))?;
        let entrypoints = requested
            .iter()
            .map(|removal| removal.entrypoint_hash)
            .collect::<BTreeSet<_>>();

        let classify = |mut replay: QueuePlanJournalReplay| -> io::Result<(
            Vec<QueuePlanJournalExactRemoveResult>,
            Vec<QueuePlanJournalRemovalV4>,
        )> {
            replay.verify_snapshot_content()?;
            let mut outcomes = Vec::with_capacity(requested.len());
            let mut live_removals = Vec::with_capacity(requested.len());
            for requested in &requested {
                if let Some(live) = replay.live_positions.get(&requested.entrypoint_hash) {
                    if live.plan_digest != requested.plan_digest
                        || live.claim_digest != requested.claim_digest
                    {
                        return Err(invalid_data(
                            "queue plan journal atomic exact-removal target does not match the currently live claim",
                        ));
                    }
                    outcomes.push(QueuePlanJournalExactRemoveResult::Removed);
                    live_removals.push(requested.clone());
                    continue;
                }
                let Some(removed) = replay.removed_positions.get(&requested.entrypoint_hash) else {
                    return Err(invalid_data(
                        "queue plan journal atomic exact-removal target is neither live nor exactly tombstoned",
                    ));
                };
                if removed.plan_digest != requested.plan_digest
                    || removed.claim_digest != requested.claim_digest
                {
                    return Err(invalid_data(
                        "queue plan journal atomic exact-removal target does not match its retained tombstone",
                    ));
                }
                outcomes.push(QueuePlanJournalExactRemoveResult::AlreadyAbsent);
            }
            replay.verify_snapshot_content()?;
            Ok((outcomes, live_removals))
        };

        let (outcomes, live_removals) =
            classify(self.prepare_replay_with_removed_entrypoints(Some(&entrypoints))?)?;
        if require_all_live
            && (live_removals.len() != requested.len()
                || outcomes
                    .iter()
                    .any(|outcome| *outcome != QueuePlanJournalExactRemoveResult::Removed))
        {
            return Err(invalid_data(
                "queue plan journal atomic live-removal batch contains an already-absent target",
            ));
        }
        if live_removals.is_empty() {
            return Ok(outcomes);
        }
        let encoded = encode_frame(
            &QueuePlanJournalFrameV4::RemoveBatch(live_removals.clone()),
            self.limits,
        )?;
        if let Err(initial_capacity_error) = self.ensure_append_capacity(encoded.len()) {
            if self.poisoned {
                return Err(initial_capacity_error);
            }
            if outcomes.contains(&QueuePlanJournalExactRemoveResult::AlreadyAbsent) {
                // Compaction intentionally drops tombstone history. Preserve exact retry
                // provenance for the already-absent members instead of weakening their claims.
                return Err(initial_capacity_error);
            }
            self.compact(true)?;
            let compacted =
                classify(self.prepare_replay_with_removed_entrypoints(Some(&entrypoints))?)?;
            if compacted != (outcomes.clone(), live_removals.clone()) {
                return Err(invalid_data(
                    "queue plan journal atomic exact-removal batch changed during preflight compaction",
                ));
            }
            self.ensure_append_capacity(encoded.len())?;
        }

        self.append_encoded(&encoded, AppendPhase::OrdinaryRemove)
            .map_err(|failure| failure.source)?;
        self.tombstones = self
            .tombstones
            .saturating_add(u64::try_from(live_removals.len()).unwrap_or(u64::MAX));
        self.sync_all_raw(SyncPhase::General)?;
        Ok(outcomes)
    }

    /// Durably tombstone one live global admission using its externally committed binding hash.
    ///
    /// This restart-safe form does not trust the caller to retain the process-local journal claim
    /// digest. It reconstructs and validates the complete global admission binding from the live
    /// V4 record in a content-bound replay snapshot, checks the exact entrypoint, routing-plan
    /// digest, and canonical binding hash supplied by the caller, then delegates to the ordinary
    /// exact tombstone with the live record's claim digest. An absent entrypoint is an idempotent
    /// success; every mismatch against a live record fails closed without appending.
    ///
    /// # Errors
    /// Returns malformed-snapshot, non-global-record, binding-validation, identity, binding-hash,
    /// capacity, compaction, append, or durability errors. Any ambiguous append or
    /// synchronization boundary poisons this open journal.
    pub fn remove_exact_global_admission_binding_strict_durable(
        &mut self,
        key: &LaneQueueReservationKeyV2,
    ) -> io::Result<QueuePlanJournalExactRemoveResult> {
        self.ensure_healthy()?;
        key.validate().map_err(invalid_data)?;
        let entrypoint_hash = key.entrypoint_hash.clone();
        let (live_plan_digest, live_claim_digest) = {
            let mut replay = self.prepare_replay()?;
            replay.verify_snapshot_content()?;
            let Some(live) = replay.live_positions.get(&entrypoint_hash) else {
                return Ok(QueuePlanJournalExactRemoveResult::AlreadyAbsent);
            };
            live.validate_global_admission_for_reservation_commit(key)?;
            (live.plan_digest, live.claim_digest)
        };

        self.remove_exact_strict_durable(entrypoint_hash, live_plan_digest, live_claim_digest)
    }

    /// Atomically and durably tombstone a validated batch of global queue-plan admissions.
    ///
    /// The complete input is validated against one content-bound replay snapshot before any
    /// append. Each entrypoint may appear only once. Live entries must match the full externally
    /// committed reservation key; an absent entry is accepted only when this journal still
    /// carries the exact prior tombstone for the same global admission, which makes a crash
    /// between this batch and reservation-journal `ForgetCommit` safe to retry. One absent,
    /// mismatched, duplicate, or ABA-replaced entry rejects the entire batch without appending.
    /// Every newly removed claim is encoded in one staged `RemoveBatch` frame and synchronously
    /// persisted before success is returned.
    ///
    /// # Errors
    /// Returns malformed-key, duplicate, absent, mismatched, ABA, snapshot, capacity, compaction,
    /// append, or synchronization errors. Any ambiguous append or synchronization boundary
    /// poisons this open journal.
    #[cfg(test)]
    pub fn remove_exact_global_admission_bindings_strict_durable(
        &mut self,
        keys: &[LaneQueueReservationKeyV2],
    ) -> io::Result<Vec<QueuePlanJournalExactRemoveResult>> {
        self.ensure_healthy()?;
        if keys.is_empty() {
            return Ok(Vec::new());
        }
        if keys.len() > self.limits.max_live_records {
            return Err(invalid_input(
                "queue plan journal atomic removal batch exceeds the live-record limit",
            ));
        }

        let mut entrypoints = BTreeSet::new();
        for key in keys {
            key.validate().map_err(invalid_data)?;
            if !entrypoints.insert(key.entrypoint_hash.clone()) {
                return Err(invalid_data(
                    "queue plan journal atomic removal batch contains a duplicate entrypoint",
                ));
            }
        }

        let mut outcomes = Vec::with_capacity(keys.len());
        let mut live_candidates = Vec::with_capacity(keys.len());
        {
            let mut replay = self.prepare_replay_with_removed_entrypoints(Some(&entrypoints))?;
            replay.verify_snapshot_content()?;
            for key in keys {
                if let Some(live) = replay.live_positions.get(&key.entrypoint_hash) {
                    live.validate_global_admission_for_reservation_commit(key)?;
                    let removal = QueuePlanJournalRemovalV4 {
                        entrypoint_hash: key.entrypoint_hash.clone(),
                        plan_digest: live.plan_digest,
                        claim_digest: live.claim_digest,
                    };
                    outcomes.push(QueuePlanJournalExactRemoveResult::Removed);
                    live_candidates.push((*key, removal));
                    continue;
                }
                let Some(removed) = replay.removed_positions.get(&key.entrypoint_hash) else {
                    return Err(invalid_data(
                        "queue plan journal atomic removal target is neither live nor exactly tombstoned",
                    ));
                };
                removed.validate_global_admission_for_reservation_commit(key)?;
                outcomes.push(QueuePlanJournalExactRemoveResult::AlreadyAbsent);
            }
        }

        if live_candidates.is_empty() {
            return Ok(outcomes);
        }
        let removals = live_candidates
            .iter()
            .map(|(_key, removal)| removal.clone())
            .collect::<Vec<_>>();
        let encoded = encode_frame(&QueuePlanJournalFrameV4::RemoveBatch(removals), self.limits)?;
        if let Err(initial_capacity_error) = self.ensure_append_capacity(encoded.len()) {
            if self.poisoned {
                return Err(initial_capacity_error);
            }
            if outcomes.contains(&QueuePlanJournalExactRemoveResult::AlreadyAbsent) {
                // Compaction intentionally drops tombstone history. Keep exact retry evidence
                // intact when this batch contains barriers left over from a previously durable
                // batch; the operator can enlarge the bounded journal corridor and retry.
                return Err(initial_capacity_error);
            }
            self.compact(true)?;
            let mut replay = self.prepare_replay()?;
            replay.verify_snapshot_content()?;
            for (key, expected) in &live_candidates {
                let Some(live) = replay.live_positions.get(&key.entrypoint_hash) else {
                    return Err(invalid_data(
                        "queue plan journal atomic removal target disappeared during preflight compaction",
                    ));
                };
                live.validate_global_admission_for_reservation_commit(key)?;
                if live.plan_digest != expected.plan_digest
                    || live.claim_digest != expected.claim_digest
                {
                    return Err(invalid_data(
                        "queue plan journal atomic removal target changed during preflight compaction",
                    ));
                }
            }
            self.ensure_append_capacity(encoded.len())?;
        }
        self.append_encoded(&encoded, AppendPhase::OrdinaryRemove)
            .map_err(|failure| failure.source)?;
        self.tombstones = self
            .tombstones
            .saturating_add(u64::try_from(live_candidates.len()).unwrap_or(u64::MAX));
        self.sync_all_raw(SyncPhase::General)?;
        Ok(outcomes)
    }

    /// Append a Put frame and return deferred durability work for the caller.
    ///
    /// # Errors
    /// Returns validation, capacity, encoding, or I/O errors.
    #[cfg(test)]
    pub fn put_deferred_flush(
        &mut self,
        record: QueuePlanJournalRecordV4,
    ) -> io::Result<QueuePlanJournalFlush> {
        self.ensure_healthy()?;
        let encoded = encode_frame(&QueuePlanJournalFrameV4::Put(record), self.limits)?;
        self.ensure_append_capacity(encoded.len())?;
        self.append_encoded(&encoded, AppendPhase::OrdinaryPut)
            .map_err(|failure| failure.source)?;
        Ok(QueuePlanJournalFlush {
            sync_data: self.durable_writes,
            compact: false,
        })
    }

    /// Append multiple exact Remove frames and return deferred durability work.
    ///
    /// All frames are encoded and the complete batch is capacity-checked before the first append.
    ///
    /// # Errors
    /// Returns validation, capacity, encoding, or I/O errors.
    pub fn remove_many_deferred_flush<I>(
        &mut self,
        removals: I,
    ) -> io::Result<QueuePlanJournalFlush>
    where
        I: IntoIterator<Item = (HashOf<TransactionEntrypoint>, Hash, Hash)>,
    {
        self.ensure_healthy()?;
        let mut encoded_frames = Vec::new();
        let mut encoded_bytes = 0_usize;
        for (entrypoint_hash, plan_digest, claim_digest) in removals {
            let encoded = encode_frame(
                &QueuePlanJournalFrameV4::Remove {
                    entrypoint_hash,
                    plan_digest,
                    claim_digest,
                },
                self.limits,
            )?;
            encoded_bytes = encoded_bytes
                .checked_add(encoded.len())
                .ok_or_else(|| invalid_data("queue plan journal Remove batch capacity overflow"))?;
            let encoded_bytes_u64 = u64::try_from(encoded_bytes)
                .map_err(|_| invalid_data("queue plan journal Remove batch exceeds u64"))?;
            if encoded_bytes_u64 > self.limits.max_file_bytes {
                return Err(invalid_data(
                    "queue plan journal Remove batch exceeds the file limit",
                ));
            }
            encoded_frames.push(encoded);
        }
        if encoded_frames.is_empty() {
            return Ok(QueuePlanJournalFlush::default());
        }
        self.ensure_append_capacity(encoded_bytes)?;
        for encoded in encoded_frames {
            self.append_encoded(&encoded, AppendPhase::OrdinaryRemove)
                .map_err(|failure| failure.source)?;
            self.tombstones = self.tombstones.saturating_add(1);
        }
        Ok(QueuePlanJournalFlush {
            sync_data: self.durable_writes,
            compact: true,
        })
    }

    /// Run deferred durability work produced by append methods.
    ///
    /// # Errors
    /// Returns sync or compaction I/O errors.
    #[cfg(test)]
    pub fn flush_deferred(&mut self, flush: QueuePlanJournalFlush) -> io::Result<()> {
        self.ensure_healthy()?;
        if !flush.is_needed() {
            return Ok(());
        }
        if flush.sync_data {
            self.sync_data_verified()?;
        }
        if flush.compact
            && let Err(error) = self.compact_if_needed()
        {
            self.poisoned = true;
            return Err(error);
        }
        Ok(())
    }

    /// Synchronize appended data while retaining exclusive journal ownership.
    ///
    /// # Errors
    /// Returns path-identity, link-count, or synchronization errors. Every failure poisons this
    /// open journal because an unlocked or stale-inode synchronization cannot prove durability.
    pub fn sync_data_verified(&mut self) -> io::Result<()> {
        self.ensure_healthy()?;
        if let Err(error) = self.verify_cached_storage() {
            self.poisoned = true;
            return Err(error);
        }
        if let Err(error) = self.file.sync_data() {
            self.poisoned = true;
            return Err(error);
        }
        if let Err(error) = self.verify_cached_storage() {
            self.poisoned = true;
            return Err(error);
        }
        Ok(())
    }

    /// Force journal contents, file metadata, and its parent entry to stable storage.
    ///
    /// # Errors
    /// Returns file or parent-directory synchronization errors. Any failure poisons this open
    /// journal because the caller cannot prove which boundary reached stable storage.
    #[cfg(test)]
    pub fn sync_all_with_parent(&mut self) -> io::Result<()> {
        self.ensure_healthy()?;
        if let Err(error) = self.sync_all_raw(SyncPhase::General) {
            self.poisoned = true;
            return Err(error);
        }
        Ok(())
    }

    /// Install one phase fault after existing scripted faults.
    #[cfg(test)]
    pub(super) fn inject_fault(&self, fault: QueuePlanJournalTestFault) {
        self.injected_faults
            .lock()
            .expect("queue plan journal fault script mutex poisoned")
            .push_back(fault);
    }

    /// Replace the phase-fault script.
    #[cfg(test)]
    pub(super) fn inject_fault_script<I>(&self, faults: I)
    where
        I: IntoIterator<Item = QueuePlanJournalTestFault>,
    {
        let mut script = self
            .injected_faults
            .lock()
            .expect("queue plan journal fault script mutex poisoned");
        script.clear();
        script.extend(faults);
    }

    /// Pause the next append before it touches storage for queue-lock concurrency tests.
    #[cfg(test)]
    pub(super) fn install_append_handoff(&self, reached: Arc<Barrier>, resume: Arc<Barrier>) {
        *self
            .append_handoff
            .lock()
            .expect("queue plan journal append handoff mutex poisoned") = Some((reached, resume));
    }

    /// Fail a strict exact-removal batch after this many tombstones have been durably appended.
    #[cfg(test)]
    pub(super) fn inject_exact_remove_failure_after_durable_tombstones(
        &mut self,
        durable_tombstones: usize,
    ) {
        assert!(
            durable_tombstones > 0,
            "an exact-remove prefix fault requires at least one durable tombstone"
        );
        self.exact_remove_failure_after = Some(durable_tombstones);
    }

    /// Replay live records from disk.
    ///
    /// # Errors
    /// Returns I/O, bound, consistency, or malformed-frame errors.
    #[cfg(test)]
    pub fn replay(&self) -> io::Result<Vec<QueuePlanJournalRecordV4>> {
        self.prepare_replay()?.into_verified_records()
    }

    /// Prepare an inode- and length-stable replay snapshot.
    ///
    /// # Errors
    /// Returns I/O, bound, consistency, or malformed-frame errors.
    pub fn prepare_replay(&self) -> io::Result<QueuePlanJournalReplay> {
        self.prepare_replay_with_removed_entrypoints(None)
    }

    fn prepare_replay_with_removed_entrypoints(
        &self,
        removed_entrypoints: Option<&BTreeSet<QueuePlanJournalKey>>,
    ) -> io::Result<QueuePlanJournalReplay> {
        self.ensure_healthy()?;
        #[cfg(test)]
        self.replay_scans.fetch_add(1, AtomicOrdering::Relaxed);
        self.verify_cached_storage()?;
        let mut file = open_regular_read(&self.path)?;
        if verify_open_regular_path(&self.path, &file)? != self.file_identity {
            return Err(invalid_data(
                "queue plan journal replay handle does not match the cached append handle",
            ));
        }
        let snapshot_len = file.metadata()?.len();
        ensure_file_bound(snapshot_len, self.limits)?;
        let snapshot_digest = journal_snapshot_digest(&mut file, snapshot_len)?;
        if verify_open_regular_path(&self.path, &file)? != self.file_identity
            || file.metadata()?.len() != snapshot_len
        {
            return Err(invalid_data(
                "queue plan journal identity or length changed while starting replay content binding",
            ));
        }
        self.verify_cached_storage()?;
        let mut live_positions =
            BTreeMap::<QueuePlanJournalKey, QueuePlanJournalLivePosition>::new();
        let mut removed_positions =
            BTreeMap::<QueuePlanJournalKey, QueuePlanJournalLivePosition>::new();
        scan_file(
            &mut file,
            snapshot_len,
            self.limits,
            ScanMode::Strict,
            None,
            |position, frame| {
                match frame {
                    QueuePlanJournalFrameV4::Bootstrap { .. } => {}
                    QueuePlanJournalFrameV4::Put(record) => {
                        let key = record.entrypoint_hash;
                        if !live_positions.contains_key(&key)
                            && live_positions.len() >= self.limits.max_live_records
                        {
                            return Err(invalid_data(
                                "queue plan journal distinct live-record reconstruction limit exceeded",
                            ));
                        }
                        let plan_digest = record.plan_digest();
                        let claim_digest = record.claim_digest().map_err(|error| {
                            invalid_data(format!(
                                "queue plan journal live frame claim cannot be encoded: {error}"
                            ))
                        })?;
                        if removed_entrypoints.is_some_and(|entrypoints| entrypoints.contains(&key))
                        {
                            removed_positions.remove(&key);
                        }
                        match live_positions.entry(key) {
                            std::collections::btree_map::Entry::Occupied(mut entry) => {
                                let live = entry.get_mut();
                                live.plan_digest = plan_digest;
                                live.claim_digest = claim_digest;
                                live.record = record;
                            }
                            std::collections::btree_map::Entry::Vacant(entry) => {
                                entry.insert(QueuePlanJournalLivePosition {
                                    plan_digest,
                                    claim_digest,
                                    ownership_position: position,
                                    record,
                                });
                            }
                        }
                    }
                    QueuePlanJournalFrameV4::Remove {
                        entrypoint_hash,
                        plan_digest,
                        claim_digest,
                    } => {
                        if live_positions.get(&entrypoint_hash).is_some_and(|live| {
                            live.plan_digest == plan_digest && live.claim_digest == claim_digest
                        }) && let Some(removed) = live_positions.remove(&entrypoint_hash)
                        {
                            if removed_entrypoints
                                .is_some_and(|entrypoints| entrypoints.contains(&entrypoint_hash))
                            {
                                removed_positions.insert(entrypoint_hash, removed);
                            }
                        }
                    }
                    QueuePlanJournalFrameV4::RemoveBatch(removals) => {
                        if removals.iter().any(|removal| {
                            !live_positions
                                .get(&removal.entrypoint_hash)
                                .is_some_and(|live| {
                                    live.plan_digest == removal.plan_digest
                                        && live.claim_digest == removal.claim_digest
                                })
                        }) {
                            return Err(invalid_data(
                                "queue plan journal atomic RemoveBatch does not match its complete live prefix",
                            ));
                        }
                        for removal in removals {
                            let removed = live_positions.remove(&removal.entrypoint_hash).ok_or_else(
                                || {
                                    invalid_data(
                                        "queue plan journal atomic RemoveBatch target disappeared while applying",
                                    )
                                },
                            )?;
                            if removed_entrypoints.is_some_and(|entrypoints| {
                                entrypoints.contains(&removal.entrypoint_hash)
                            }) {
                                removed_positions.insert(removal.entrypoint_hash, removed);
                            }
                        }
                    }
                }
                Ok(())
            },
        )?;
        if verify_open_regular_path(&self.path, &file)? != self.file_identity
            || file.metadata()?.len() != snapshot_len
        {
            return Err(invalid_data(
                "queue plan journal identity or length changed while preparing replay",
            ));
        }
        self.verify_cached_storage()?;
        if journal_snapshot_digest(&mut file, snapshot_len)? != snapshot_digest {
            return Err(invalid_data(
                "queue plan journal content changed while preparing replay",
            ));
        }
        if verify_open_regular_path(&self.path, &file)? != self.file_identity
            || file.metadata()?.len() != snapshot_len
        {
            return Err(invalid_data(
                "queue plan journal identity or length changed while binding replay content",
            ));
        }
        self.verify_cached_storage()?;
        file.seek(SeekFrom::Start(0))?;
        Ok(QueuePlanJournalReplay {
            path: self.path.clone(),
            file,
            file_identity: self.file_identity,
            parent: self.parent.try_clone()?,
            parent_identity: self.parent_identity,
            snapshot_len,
            snapshot_digest,
            live_positions,
            removed_positions,
        })
    }

    /// Count live records through the same bounded, content-bound snapshot used by replay.
    ///
    /// # Errors
    /// Returns I/O, bound, consistency, or malformed-frame errors.
    pub fn live_record_count(&self) -> io::Result<usize> {
        Ok(self.prepare_replay()?.len())
    }

    /// Atomically rewrite only live records when the configured threshold warrants it.
    ///
    /// # Errors
    /// Returns I/O, collision, replay, bound, sync, or rename errors. Once the temporary
    /// replacement is created, every failure poisons this open journal.
    pub fn compact_if_needed(&mut self) -> io::Result<()> {
        self.compact(false)
    }

    fn compact(&mut self, force: bool) -> io::Result<()> {
        self.ensure_healthy()?;
        let size = self.verify_cached_storage_or_poison()?.len();
        ensure_file_bound(size, self.limits)?;
        let replay = if force || size > self.limits.max_bytes_before_compact {
            Some(self.prepare_replay()?)
        } else if self.tombstones == 0 {
            None
        } else {
            let replay = self.prepare_replay()?;
            let live_records = u64::try_from(replay.len()).unwrap_or(u64::MAX);
            (self.tombstones > live_records).then_some(replay)
        };
        let Some(replay) = replay else {
            return Ok(());
        };

        let tmp = self.path.with_extension("tmp");
        self.verify_cached_storage_or_poison()?;
        reject_existing_compaction_temp(&tmp)?;
        let compact_result = (|| -> io::Result<(File, JournalFileIdentity, u64)> {
            self.verify_cached_storage_or_poison()?;
            let mut replacement = open_new_regular(&tmp)?;
            let replacement_identity = verify_open_regular_path(&tmp, &replacement)?;
            if verify_open_regular_parent(&self.path, &self.parent)? != self.parent_identity {
                return Err(invalid_data(
                    "queue plan journal parent changed while creating compaction replacement",
                ));
            }
            replacement.sync_all()?;
            self.parent.sync_all()?;
            if verify_open_regular_path(&tmp, &replacement)? != replacement_identity
                || replacement.metadata()?.len() != 0
                || verify_open_regular_parent(&self.path, &self.parent)? != self.parent_identity
            {
                return Err(invalid_data(
                    "queue plan journal empty compaction replacement changed across creation synchronization",
                ));
            }
            #[cfg(test)]
            if self.take_fault(QueuePlanJournalTestFault::CompactionAfterTempCreate) {
                return Err(io::Error::other(
                    "injected queue plan journal compaction failure after temp creation",
                ));
            }
            let bootstrap = encode_bootstrap_frame(self.limits)?;
            write_staged_frame(&mut replacement, &bootstrap)?;
            let mut written = u64::try_from(bootstrap.len())
                .map_err(|_| invalid_data("queue plan journal bootstrap exceeds u64"))?;
            replay.for_each_record(|record| {
                let encoded = encode_frame(&QueuePlanJournalFrameV4::Put(record), self.limits)?;
                let encoded_len = u64::try_from(encoded.len())
                    .map_err(|_| invalid_data("queue plan journal frame exceeds u64"))?;
                written = written
                    .checked_add(encoded_len)
                    .ok_or_else(|| invalid_data("queue plan journal compaction size overflow"))?;
                if written > self.limits.max_file_bytes {
                    return Err(invalid_data(
                        "queue plan journal compacted file exceeds the file limit",
                    ));
                }
                write_staged_frame(&mut replacement, &encoded)
            })?;
            if verify_open_regular_path(&tmp, &replacement)? != replacement_identity
                || replacement.metadata()?.len() != written
            {
                return Err(invalid_data(
                    "queue plan journal compaction replacement identity or length changed while writing",
                ));
            }
            replacement.sync_all()?;
            if verify_open_regular_path(&tmp, &replacement)? != replacement_identity
                || replacement.metadata()?.len() != written
            {
                return Err(invalid_data(
                    "queue plan journal compaction replacement identity or length changed while synchronizing",
                ));
            }
            self.verify_cached_storage_or_poison()?;
            persist_atomic_replacement(&tmp, &self.path)?;
            if verify_open_regular_path(&self.path, &replacement)? != replacement_identity
                || replacement.metadata()?.len() != written
            {
                return Err(invalid_data(
                    "queue plan journal compaction rename did not install the verified replacement bytes",
                ));
            }
            if verify_open_regular_parent(&self.path, &self.parent)? != self.parent_identity {
                return Err(invalid_data(
                    "queue plan journal parent changed during compaction rename",
                ));
            }
            #[cfg(test)]
            if self.take_fault(QueuePlanJournalTestFault::CompactionAfterRename) {
                return Err(io::Error::other(
                    "injected queue plan journal compaction failure after rename",
                ));
            }
            self.parent.sync_all()?;
            if verify_open_regular_parent(&self.path, &self.parent)? != self.parent_identity
                || verify_open_regular_path(&self.path, &replacement)? != replacement_identity
                || replacement.metadata()?.len() != written
            {
                return Err(invalid_data(
                    "queue plan journal compaction identities changed across parent synchronization",
                ));
            }
            let append = open_regular_append(&self.path)?;
            if verify_open_regular_path(&self.path, &append)? != replacement_identity
                || append.metadata()?.len() != written
            {
                return Err(invalid_data(
                    "queue plan journal compaction append handle does not match replacement",
                ));
            }
            drop(replacement);
            Ok((append, replacement_identity, written))
        })();
        match compact_result {
            Ok((file, file_identity, known_len)) => {
                self.file = file;
                self.file_identity = file_identity;
                self.known_len = known_len;
                self.tombstones = 0;
                self.verify_cached_storage_or_poison().map(|_| ())
            }
            Err(error) => {
                self.poisoned = true;
                Err(error)
            }
        }
    }

    fn ensure_healthy(&self) -> io::Result<()> {
        if self.poisoned {
            Err(poisoned_journal_error())
        } else {
            Ok(())
        }
    }

    fn verify_cached_parent(&self) -> io::Result<()> {
        let identity = verify_open_regular_parent(&self.path, &self.parent)?;
        if identity != self.parent_identity {
            return Err(invalid_data(
                "queue plan journal cached parent identity no longer matches its canonical path",
            ));
        }
        Ok(())
    }

    fn verify_cached_storage(&self) -> io::Result<fs::Metadata> {
        self.verify_cached_storage_at_len(self.known_len)
    }

    fn verify_cached_storage_at_len(&self, expected_len: u64) -> io::Result<fs::Metadata> {
        self.verify_cached_parent()?;
        let identity = verify_open_regular_path(&self.path, &self.file)?;
        if identity != self.file_identity {
            return Err(invalid_data(
                "queue plan journal cached append handle no longer matches its canonical path",
            ));
        }
        let metadata = self.file.metadata()?;
        if journal_file_identity(&metadata) != self.file_identity
            || !journal_file_is_single_link(&metadata)
            || metadata.len() != expected_len
        {
            return Err(invalid_data(
                "queue plan journal cached append handle identity, link count, or length changed",
            ));
        }
        self.verify_cached_parent()?;
        Ok(metadata)
    }

    fn verify_cached_storage_or_poison(&mut self) -> io::Result<fs::Metadata> {
        match self.verify_cached_storage() {
            Ok(metadata) => Ok(metadata),
            Err(error) => {
                self.poisoned = true;
                Err(error)
            }
        }
    }

    fn sync_cached_parent(&mut self) -> io::Result<()> {
        if let Err(error) = self.verify_cached_parent() {
            self.poisoned = true;
            return Err(error);
        }
        if let Err(error) = self.parent.sync_all() {
            self.poisoned = true;
            return Err(error);
        }
        if let Err(error) = self.verify_cached_storage() {
            self.poisoned = true;
            return Err(error);
        }
        Ok(())
    }

    fn ensure_append_capacity(&mut self, additional_bytes: usize) -> io::Result<()> {
        let additional_bytes = u64::try_from(additional_bytes)
            .map_err(|_| invalid_data("queue plan journal append size exceeds u64"))?;
        let current_bytes = self.verify_cached_storage_or_poison()?.len();
        ensure_file_bound(current_bytes, self.limits)?;
        let resulting_bytes = current_bytes
            .checked_add(additional_bytes)
            .ok_or_else(|| invalid_data("queue plan journal append size overflow"))?;
        if resulting_bytes > self.limits.max_file_bytes {
            return Err(invalid_data(
                "queue plan journal append exceeds the file limit",
            ));
        }
        Ok(())
    }

    fn append_encoded(&mut self, encoded: &[u8], phase: AppendPhase) -> Result<(), AppendFailure> {
        let start_len = match self.verify_cached_storage_or_poison() {
            Ok(metadata) => metadata.len(),
            Err(source) => {
                return Err(AppendFailure {
                    source,
                    definitely_incomplete: true,
                    journal_faulted: true,
                });
            }
        };
        let (header_end_in_frame, commit_start_in_frame) = match staged_frame_boundaries(encoded) {
            Ok(boundaries) => boundaries,
            Err(source) => {
                return Err(AppendFailure {
                    source,
                    definitely_incomplete: true,
                    journal_faulted: false,
                });
            }
        };
        let expected_end = match u64::try_from(encoded.len())
            .ok()
            .and_then(|encoded_len| start_len.checked_add(encoded_len))
        {
            Some(expected_end) => expected_end,
            None => {
                return Err(AppendFailure {
                    source: invalid_data("queue plan journal append end offset overflow"),
                    definitely_incomplete: true,
                    journal_faulted: false,
                });
            }
        };
        let header_end = match u64::try_from(header_end_in_frame)
            .ok()
            .and_then(|bytes| start_len.checked_add(bytes))
        {
            Some(header_end) => header_end,
            None => {
                return Err(AppendFailure {
                    source: invalid_data("queue plan journal staged header end overflow"),
                    definitely_incomplete: true,
                    journal_faulted: false,
                });
            }
        };
        let body_end = match u64::try_from(commit_start_in_frame)
            .ok()
            .and_then(|bytes| start_len.checked_add(bytes))
        {
            Some(body_end) => body_end,
            None => {
                return Err(AppendFailure {
                    source: invalid_data("queue plan journal staged body end overflow"),
                    definitely_incomplete: true,
                    journal_faulted: false,
                });
            }
        };

        #[cfg(test)]
        if let Some((reached, resume)) = self
            .append_handoff
            .lock()
            .expect("queue plan journal append handoff mutex poisoned")
            .take()
        {
            reached.wait();
            resume.wait();
        }

        #[cfg(test)]
        if phase == AppendPhase::Replace
            && self.take_fault(QueuePlanJournalTestFault::ReplaceBeforeAppend)
        {
            return Err(AppendFailure {
                source: io::Error::other(
                    "injected queue plan journal failure before strict replacement append",
                ),
                definitely_incomplete: true,
                journal_faulted: false,
            });
        }

        #[cfg(test)]
        let inject_partial = match phase {
            AppendPhase::Replace => self.take_fault(QueuePlanJournalTestFault::ReplacePartialWrite),
            AppendPhase::OrdinaryPut | AppendPhase::OrdinaryRemove => false,
        };
        #[cfg(test)]
        let inject_full_header_tear = phase == AppendPhase::Replace
            && self.take_fault(QueuePlanJournalTestFault::ReplaceHeaderFullTear);
        #[cfg(test)]
        let inject_after_body_sync = phase == AppendPhase::Replace
            && self.take_fault(QueuePlanJournalTestFault::ReplaceAfterBodySync);
        #[cfg(test)]
        let inject_partial_commit = phase == AppendPhase::Replace
            && self.take_fault(QueuePlanJournalTestFault::ReplaceCommitPartialWrite);
        #[cfg(test)]
        let inject_after_full_write = phase == AppendPhase::Replace
            && self.take_fault(QueuePlanJournalTestFault::ReplaceAfterFullWrite);
        #[cfg(not(test))]
        let inject_partial = {
            let _ = phase;
            false
        };
        #[cfg(not(test))]
        let inject_full_header_tear = false;
        #[cfg(not(test))]
        let inject_after_body_sync = false;
        #[cfg(not(test))]
        let inject_partial_commit = false;
        #[cfg(not(test))]
        let inject_after_full_write = false;

        if inject_partial {
            let prefix_len = header_end_in_frame
                .div_ceil(2)
                .min(header_end_in_frame.saturating_sub(1));
            let write_result = self.file.write_all(&encoded[..prefix_len]);
            self.poisoned = true;
            if let Err(source) = write_result {
                return Err(AppendFailure {
                    source,
                    definitely_incomplete: self
                        .append_is_definitely_incomplete(start_len, encoded.len()),
                    journal_faulted: true,
                });
            }
            return Err(AppendFailure {
                source: io::Error::new(
                    io::ErrorKind::WriteZero,
                    "injected partial queue plan journal frame write",
                ),
                definitely_incomplete: true,
                journal_faulted: true,
            });
        }

        if inject_full_header_tear {
            let torn_header = vec![0xA5_u8; header_end_in_frame];
            let write_result = self.file.write_all(&torn_header);
            self.poisoned = true;
            if let Err(source) = write_result {
                return Err(AppendFailure {
                    source,
                    definitely_incomplete: self
                        .append_is_definitely_incomplete(start_len, encoded.len()),
                    journal_faulted: true,
                });
            }
            return Err(AppendFailure {
                source: io::Error::new(
                    io::ErrorKind::WriteZero,
                    "injected full-length torn queue plan journal header",
                ),
                definitely_incomplete: true,
                journal_faulted: true,
            });
        }

        if let Err(source) = self.file.write_all(&encoded[..header_end_in_frame]) {
            let definitely_incomplete =
                self.append_is_definitely_incomplete(start_len, encoded.len());
            self.poisoned = true;
            return Err(AppendFailure {
                source,
                definitely_incomplete,
                journal_faulted: true,
            });
        }
        if let Err(source) = self.verify_cached_storage_at_len(header_end) {
            self.poisoned = true;
            return Err(AppendFailure {
                source,
                definitely_incomplete: self
                    .append_is_definitely_incomplete(start_len, encoded.len()),
                journal_faulted: true,
            });
        }
        if let Err(source) = self.file.sync_all() {
            self.poisoned = true;
            return Err(AppendFailure {
                source,
                definitely_incomplete: self
                    .append_is_definitely_incomplete(start_len, encoded.len()),
                journal_faulted: true,
            });
        }
        if let Err(source) = self.verify_cached_storage_at_len(header_end) {
            self.poisoned = true;
            return Err(AppendFailure {
                source,
                definitely_incomplete: self
                    .append_is_definitely_incomplete(start_len, encoded.len()),
                journal_faulted: true,
            });
        }

        if let Err(source) = self
            .file
            .write_all(&encoded[header_end_in_frame..commit_start_in_frame])
        {
            self.poisoned = true;
            return Err(AppendFailure {
                source,
                definitely_incomplete: self
                    .append_is_definitely_incomplete(start_len, encoded.len()),
                journal_faulted: true,
            });
        }
        if let Err(source) = self.verify_cached_storage_at_len(body_end) {
            self.poisoned = true;
            return Err(AppendFailure {
                source,
                definitely_incomplete: self
                    .append_is_definitely_incomplete(start_len, encoded.len()),
                journal_faulted: true,
            });
        }
        if let Err(source) = self.file.sync_all() {
            self.poisoned = true;
            return Err(AppendFailure {
                source,
                definitely_incomplete: self
                    .append_is_definitely_incomplete(start_len, encoded.len()),
                journal_faulted: true,
            });
        }
        if let Err(source) = self.verify_cached_storage_at_len(body_end) {
            self.poisoned = true;
            return Err(AppendFailure {
                source,
                definitely_incomplete: self
                    .append_is_definitely_incomplete(start_len, encoded.len()),
                journal_faulted: true,
            });
        }
        if inject_after_body_sync {
            self.poisoned = true;
            return Err(AppendFailure {
                source: io::Error::other(
                    "injected queue plan journal failure after durable replacement body",
                ),
                definitely_incomplete: true,
                journal_faulted: true,
            });
        }

        if inject_partial_commit {
            let commit = &encoded[commit_start_in_frame..];
            let prefix_len = commit.len().div_ceil(2).min(commit.len().saturating_sub(1));
            if let Err(source) = self.file.write_all(&commit[..prefix_len]) {
                self.poisoned = true;
                return Err(AppendFailure {
                    source,
                    definitely_incomplete: self
                        .append_is_definitely_incomplete(start_len, encoded.len()),
                    journal_faulted: true,
                });
            }
            self.poisoned = true;
            return Err(AppendFailure {
                source: io::Error::new(
                    io::ErrorKind::WriteZero,
                    "injected partial queue plan journal commit-marker write",
                ),
                definitely_incomplete: true,
                journal_faulted: true,
            });
        }

        if let Err(source) = self.file.write_all(&encoded[commit_start_in_frame..]) {
            self.poisoned = true;
            return Err(AppendFailure {
                source,
                definitely_incomplete: self
                    .append_is_definitely_incomplete(start_len, encoded.len()),
                journal_faulted: true,
            });
        }
        if inject_after_full_write {
            self.poisoned = true;
            return Err(AppendFailure {
                source: io::Error::other(
                    "injected queue plan journal failure after complete replacement append",
                ),
                definitely_incomplete: false,
                journal_faulted: true,
            });
        }
        if let Err(source) = self.verify_cached_storage_at_len(expected_end) {
            self.poisoned = true;
            return Err(AppendFailure {
                source,
                definitely_incomplete: self
                    .append_is_definitely_incomplete(start_len, encoded.len()),
                journal_faulted: true,
            });
        }
        if let Err(source) = self.file.sync_all() {
            self.poisoned = true;
            return Err(AppendFailure {
                source,
                definitely_incomplete: self
                    .append_is_definitely_incomplete(start_len, encoded.len()),
                journal_faulted: true,
            });
        }
        if let Err(source) = self.verify_cached_storage_at_len(expected_end) {
            self.poisoned = true;
            return Err(AppendFailure {
                source,
                definitely_incomplete: self
                    .append_is_definitely_incomplete(start_len, encoded.len()),
                journal_faulted: true,
            });
        }
        self.known_len = expected_end;
        match self.verify_cached_storage_or_poison() {
            Ok(metadata) if metadata.len() == expected_end => {}
            Ok(metadata) => {
                self.poisoned = true;
                return Err(AppendFailure {
                    source: invalid_data(format!(
                        "queue plan journal append length changed concurrently: expected {expected_end}, observed {}",
                        metadata.len()
                    )),
                    definitely_incomplete: metadata.len() < expected_end,
                    journal_faulted: true,
                });
            }
            Err(source) => {
                return Err(AppendFailure {
                    source,
                    definitely_incomplete: false,
                    journal_faulted: true,
                });
            }
        }
        Ok(())
    }

    fn append_is_definitely_incomplete(&self, start_len: u64, encoded_len: usize) -> bool {
        let Ok(encoded_len) = u64::try_from(encoded_len) else {
            return false;
        };
        let Some(expected_end) = start_len.checked_add(encoded_len) else {
            return false;
        };
        self.file
            .metadata()
            .is_ok_and(|metadata| metadata.len() < expected_end)
    }

    fn sync_all_raw(&mut self, phase: SyncPhase) -> io::Result<()> {
        self.verify_cached_storage_or_poison()?;
        #[cfg(test)]
        {
            let injected = match phase {
                SyncPhase::Replace => self.take_fault(QueuePlanJournalTestFault::ReplaceSync),
                SyncPhase::General => false,
            };
            if injected {
                self.poisoned = true;
                return Err(io::Error::other(format!(
                    "injected queue plan journal {phase:?} sync failure"
                )));
            }
        }
        #[cfg(not(test))]
        let _ = phase;

        if let Err(error) = self.file.sync_all() {
            self.poisoned = true;
            return Err(error);
        }
        self.verify_cached_storage_or_poison()?;
        #[cfg(test)]
        {
            let injected = match phase {
                SyncPhase::Replace => self.take_fault(QueuePlanJournalTestFault::ReplaceParentSync),
                SyncPhase::General => self.take_fault(QueuePlanJournalTestFault::GeneralParentSync),
            };
            if injected {
                self.poisoned = true;
                return Err(io::Error::other(format!(
                    "injected queue plan journal {phase:?} parent-directory sync failure"
                )));
            }
        }
        self.sync_cached_parent()
    }

    #[cfg(test)]
    fn take_fault(&self, expected: QueuePlanJournalTestFault) -> bool {
        let mut faults = self
            .injected_faults
            .lock()
            .expect("queue plan journal fault script mutex poisoned");
        if faults.front().copied() == Some(expected) {
            faults.pop_front();
            true
        } else {
            false
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScanMode {
    RepairTerminalTear,
    Strict,
}

fn encode_frame(
    frame: &QueuePlanJournalFrameV4,
    limits: QueuePlanJournalLimits,
) -> io::Result<Vec<u8>> {
    validate_frame(frame)?;
    let payload = norito::encode_canonical(frame).map_err(io::Error::other)?;
    let payload_len = u64::try_from(payload.len())
        .map_err(|_| invalid_data("queue plan journal frame payload exceeds u64"))?;
    if payload_len == 0 || payload_len > limits.max_frame_payload_bytes {
        return Err(invalid_data(
            "queue plan journal frame exceeds the configured payload limit",
        ));
    }
    let len = u32::try_from(payload.len())
        .map_err(|_| invalid_data("queue plan journal frame payload exceeds u32"))?;
    encode_payload(&payload, len)
}

fn staged_frame_boundaries(encoded: &[u8]) -> io::Result<(usize, usize)> {
    let header_end = usize::try_from(FRAME_HEADER_BYTES)
        .map_err(|_| invalid_data("queue plan journal frame header exceeds usize"))?;
    let commit_bytes = QUEUE_PLAN_JOURNAL_FRAME_COMMIT.len();
    let commit_start = encoded.len().checked_sub(commit_bytes).ok_or_else(|| {
        invalid_data("queue plan journal frame is shorter than its commit marker")
    })?;
    if header_end >= commit_start
        || encoded
            .get(commit_start..)
            .is_none_or(|commit| commit != QUEUE_PLAN_JOURNAL_FRAME_COMMIT)
    {
        return Err(invalid_data(
            "queue plan journal staged frame has invalid header/body/commit boundaries",
        ));
    }
    Ok((header_end, commit_start))
}

fn write_staged_frame(file: &mut File, encoded: &[u8]) -> io::Result<()> {
    // Recovery relies on this order: no body byte is issued before the exact fixed header is
    // durable, and no commit-marker byte is issued before the exact body/checksum is durable.
    let (header_end, commit_start) = staged_frame_boundaries(encoded)?;
    file.write_all(&encoded[..header_end])?;
    file.sync_all()?;
    file.write_all(&encoded[header_end..commit_start])?;
    file.sync_all()?;
    file.write_all(&encoded[commit_start..])?;
    file.sync_all()
}

fn bootstrap_frame() -> QueuePlanJournalFrameV4 {
    QueuePlanJournalFrameV4::Bootstrap {
        version: QUEUE_PLAN_JOURNAL_VERSION,
        format_digest: Hash::new(QUEUE_PLAN_JOURNAL_BOOTSTRAP_DOMAIN),
    }
}

fn encode_bootstrap_frame(limits: QueuePlanJournalLimits) -> io::Result<Vec<u8>> {
    encode_frame(&bootstrap_frame(), limits)
}

fn encode_payload(payload: &[u8], len: u32) -> io::Result<Vec<u8>> {
    if usize::try_from(len).ok() != Some(payload.len()) {
        return Err(invalid_data(
            "queue plan journal payload length does not match its frame header",
        ));
    }
    let version = QUEUE_PLAN_JOURNAL_FRAME_FORMAT_VERSION.to_le_bytes();
    let len_bytes = len.to_le_bytes();
    let len_guard = (!len).to_le_bytes();
    let checksum = frame_checksum(&version, &len_bytes, &len_guard, payload);
    let framed_capacity = QUEUE_PLAN_JOURNAL_FRAME_MAGIC
        .len()
        .checked_add(version.len())
        .and_then(|bytes| bytes.checked_add(len_bytes.len()))
        .and_then(|bytes| bytes.checked_add(len_guard.len()))
        .and_then(|bytes| bytes.checked_add(payload.len()))
        .and_then(|bytes| bytes.checked_add(Hash::LENGTH))
        .and_then(|bytes| bytes.checked_add(QUEUE_PLAN_JOURNAL_FRAME_COMMIT.len()))
        .ok_or_else(|| invalid_data("queue plan journal framed size exceeds usize"))?;
    let mut framed = Vec::with_capacity(framed_capacity);
    framed.extend_from_slice(&QUEUE_PLAN_JOURNAL_FRAME_MAGIC);
    framed.extend_from_slice(&version);
    framed.extend_from_slice(&len_bytes);
    framed.extend_from_slice(&len_guard);
    framed.extend_from_slice(payload);
    framed.extend_from_slice(checksum.as_ref());
    framed.extend_from_slice(&QUEUE_PLAN_JOURNAL_FRAME_COMMIT);
    Ok(framed)
}

fn frame_checksum(version: &[u8; 2], len: &[u8; 4], len_guard: &[u8; 4], payload: &[u8]) -> Hash {
    let mut preimage = Vec::with_capacity(
        QUEUE_PLAN_JOURNAL_FRAME_DOMAIN
            .len()
            .saturating_add(version.len())
            .saturating_add(len.len())
            .saturating_add(len_guard.len())
            .saturating_add(payload.len()),
    );
    preimage.extend_from_slice(QUEUE_PLAN_JOURNAL_FRAME_DOMAIN);
    preimage.extend_from_slice(version);
    preimage.extend_from_slice(len);
    preimage.extend_from_slice(len_guard);
    preimage.extend_from_slice(payload);
    Hash::new(preimage)
}

fn validate_frame(frame: &QueuePlanJournalFrameV4) -> io::Result<()> {
    match frame {
        QueuePlanJournalFrameV4::Bootstrap {
            version,
            format_digest,
        } => {
            if *version != QUEUE_PLAN_JOURNAL_VERSION
                || *format_digest != Hash::new(QUEUE_PLAN_JOURNAL_BOOTSTRAP_DOMAIN)
            {
                return Err(invalid_data(
                    "queue plan journal bootstrap identity does not match V4",
                ));
            }
        }
        QueuePlanJournalFrameV4::Put(record) => {
            if record.version != QUEUE_PLAN_JOURNAL_VERSION {
                return Err(invalid_data(format!(
                    "unsupported queue plan journal record version {}; expected {}",
                    record.version, QUEUE_PLAN_JOURNAL_VERSION
                )));
            }
            if record.entrypoint_hash != record.entrypoint.hash() {
                return Err(invalid_data(
                    "queue plan journal entrypoint hash does not match its canonical entrypoint",
                ));
            }
            let expected_signed_hash = match &record.entrypoint {
                TransactionEntrypoint::External(signed) => Some(signed.hash()),
                TransactionEntrypoint::SealedReveal(reveal) => {
                    Some(reveal.signed_transaction().hash())
                }
                TransactionEntrypoint::SealedCommitment(_)
                | TransactionEntrypoint::PrivateKaigi(_)
                | TransactionEntrypoint::Time(_) => None,
            };
            if record.signed_transaction_hash != expected_signed_hash {
                return Err(invalid_data(
                    "queue plan journal signed-transaction hash does not match its entrypoint",
                ));
            }
            record
                .admission_context
                .validate_for_routing_plan(&record.routing_plan)
                .map_err(invalid_data)?;
            if let Some(identity) = record.global_admission_identity.as_ref() {
                if identity.version != super::QUEUE_PLAN_GLOBAL_ADMISSION_IDENTITY_VERSION_V2 {
                    return Err(invalid_data(
                        "queue plan journal global-admission identity version is unsupported",
                    ));
                }
                if identity.chain_id_digest == Hash::prehashed([0; Hash::LENGTH])
                    || identity.request_id == Hash::prehashed([0; Hash::LENGTH])
                {
                    return Err(invalid_data(
                        "queue plan journal global-admission identity contains a zero hash",
                    ));
                }
            }
        }
        QueuePlanJournalFrameV4::Remove {
            entrypoint_hash,
            plan_digest,
            claim_digest,
        } => {
            if entrypoint_hash.as_ref().iter().all(|byte| *byte == 0)
                || *plan_digest == Hash::prehashed([0; Hash::LENGTH])
                || *claim_digest == Hash::prehashed([0; Hash::LENGTH])
            {
                return Err(invalid_data(
                    "queue plan journal Remove contains a zero identity",
                ));
            }
        }
        QueuePlanJournalFrameV4::RemoveBatch(removals) => {
            if removals.is_empty() {
                return Err(invalid_data(
                    "queue plan journal RemoveBatch must not be empty",
                ));
            }
            let mut entrypoints = BTreeSet::new();
            for removal in removals {
                if removal
                    .entrypoint_hash
                    .as_ref()
                    .iter()
                    .all(|byte| *byte == 0)
                    || removal.plan_digest == Hash::prehashed([0; Hash::LENGTH])
                    || removal.claim_digest == Hash::prehashed([0; Hash::LENGTH])
                {
                    return Err(invalid_data(
                        "queue plan journal RemoveBatch contains a zero identity",
                    ));
                }
                if !entrypoints.insert(removal.entrypoint_hash.clone()) {
                    return Err(invalid_data(
                        "queue plan journal RemoveBatch contains a duplicate entrypoint",
                    ));
                }
            }
        }
    }
    Ok(())
}

fn decode_frame(
    payload: &[u8],
    limits: QueuePlanJournalLimits,
) -> io::Result<QueuePlanJournalFrameV4> {
    let configured_payload_limit =
        usize::try_from(limits.max_frame_payload_bytes).unwrap_or(usize::MAX);
    if payload.is_empty() || payload.len() > configured_payload_limit {
        return Err(invalid_data(
            "queue plan journal payload exceeds the configured frame limit",
        ));
    }
    // Journal writers emit only the canonical uncompressed archive.
    // Reject compressed envelopes before the owned decoder can decompress an
    // attacker-controlled archive whose wire size is much smaller than its
    // declared payload.
    let advertised_flags = payload
        .get(norito::core::Header::SIZE - 1)
        .copied()
        .unwrap_or_else(norito::core::default_encode_flags);
    let preflight = {
        let _payload_context = norito::core::PayloadCtxGuard::enter(payload);
        // Preflight the archive under its advertised layout so ambient caller
        // state cannot cause a false mismatch. The canonical decoder below
        // independently requires the one fixed durable layout.
        let _advertised_flags = norito::core::DecodeFlagsGuard::enter(advertised_flags);
        norito::core::from_bytes_view(payload).map(|_| ())
    };
    preflight.map_err(|error| {
        invalid_data(format!(
            "queue plan journal payload is not a canonical uncompressed archive: {error}"
        ))
    })?;
    let payload_budget = payload.len();
    // Norito retains an aligned archive copy while constructing the owned
    // entrypoint and routing plan. Bound that deterministic wire-to-owned
    // amplification separately from element counts. Small transactions have
    // a comparatively large fixed object-graph cost, so reserve 64 KiB for
    // decoder-owned archive and container metadata instead of leaving small
    // frames unaccounted. Allocation bombs remain capped by a fixed allowance
    // plus the calibrated multiple of the already bounded frame length.
    let aggregate_element_budget =
        payload_budget.saturating_mul(FRAME_DECODE_ELEMENT_AMPLIFICATION_LIMIT);
    let aggregate_allocation_budget = frame_decode_allocation_budget(payload_budget)
        .ok_or_else(|| invalid_data("queue plan journal payload allocation budget overflow"))?;
    let decode_limits = norito::DecodeLimits::new(
        payload_budget,
        payload_budget,
        aggregate_element_budget,
        aggregate_allocation_budget,
        128,
    );
    let frame =
        norito::decode_canonical_with_limits::<QueuePlanJournalFrameV4>(payload, decode_limits)
            .map_err(|error| {
                if matches!(&error, norito::Error::NonCanonicalEncoding) {
                    invalid_data("queue plan journal payload is not canonically encoded")
                } else {
                    invalid_data(format!(
                        "queue plan journal payload cannot be decoded: {error}"
                    ))
                }
            })?;
    validate_frame(&frame)?;
    Ok(frame)
}

fn frame_decode_allocation_budget(payload_bytes: usize) -> Option<usize> {
    payload_bytes
        .checked_mul(FRAME_DECODE_ALLOCATION_AMPLIFICATION_LIMIT)?
        .checked_add(FRAME_DECODE_ALLOCATION_FIXED_OVERHEAD_BYTES)
}

fn repair_incomplete_tail(path: &Path, limits: QueuePlanJournalLimits) -> io::Result<()> {
    let mut file = open_regular_read_write(path)?;
    let file_identity = verify_open_regular_path(path, &file)?;
    let parent = open_regular_parent(path)?;
    let parent_identity = verify_open_regular_parent(path, &parent)?;
    let file_len = file.metadata()?.len();
    ensure_file_bound(file_len, limits)?;
    scan_file(
        &mut file,
        file_len,
        limits,
        ScanMode::RepairTerminalTear,
        Some(path),
        |_position, _frame| Ok(()),
    )?;
    let repaired_len = file.metadata()?.len();
    if repaired_len > file_len {
        return Err(invalid_data(
            "queue plan journal length increased concurrently during startup repair",
        ));
    }
    if verify_open_regular_path(path, &file)? != file_identity
        || verify_open_regular_parent(path, &parent)? != parent_identity
        || file.metadata()?.len() != repaired_len
    {
        return Err(invalid_data(
            "queue plan journal identity or length changed while validating startup repair",
        ));
    }
    // Retry both durability boundaries unconditionally. A complete frame observed after an
    // indeterminate pre-sync append must itself become durable before startup publishes it; syncing
    // only the parent can otherwise replay page-cache bytes that a second crash subsequently loses.
    file.sync_all()?;
    if verify_open_regular_path(path, &file)? != file_identity
        || verify_open_regular_parent(path, &parent)? != parent_identity
        || file.metadata()?.len() != repaired_len
    {
        return Err(invalid_data(
            "queue plan journal identity or length changed while synchronizing adopted startup bytes",
        ));
    }
    parent.sync_all()?;
    if verify_open_regular_path(path, &file)? != file_identity
        || verify_open_regular_parent(path, &parent)? != parent_identity
        || file.metadata()?.len() != repaired_len
    {
        return Err(invalid_data(
            "queue plan journal identity or length changed while completing startup repair",
        ));
    }
    Ok(())
}

fn scan_file<F>(
    file: &mut File,
    scan_len: u64,
    limits: QueuePlanJournalLimits,
    mode: ScanMode,
    repair_path: Option<&Path>,
    mut handle: F,
) -> io::Result<()>
where
    F: FnMut(u64, QueuePlanJournalFrameV4) -> io::Result<()>,
{
    ensure_file_bound(scan_len, limits)?;
    let actual_len = file.metadata()?.len();
    if scan_len > actual_len {
        return Err(invalid_data(
            "queue plan journal replay snapshot exceeds the opened file",
        ));
    }
    if scan_len == 0 {
        return Err(invalid_data(
            "queue plan journal is missing its durable V4 bootstrap frame",
        ));
    }

    let mut position = 0_u64;
    let mut saw_bootstrap = false;
    while position < scan_len {
        let Some((frame_end, frame)) =
            read_frame_at_position(file, position, scan_len, limits, mode, repair_path)?
        else {
            return Ok(());
        };
        match &frame {
            QueuePlanJournalFrameV4::Bootstrap { .. } if position == 0 && !saw_bootstrap => {
                saw_bootstrap = true;
            }
            QueuePlanJournalFrameV4::Bootstrap { .. } => {
                return Err(invalid_data(
                    "queue plan journal bootstrap frame must appear exactly once at offset zero",
                ));
            }
            _ if !saw_bootstrap => {
                return Err(invalid_data(
                    "queue plan journal operation appears before its durable V4 bootstrap frame",
                ));
            }
            _ => {}
        }
        handle(position, frame)?;
        position = frame_end;
    }
    if !saw_bootstrap {
        return Err(invalid_data(
            "queue plan journal is missing its durable V4 bootstrap frame",
        ));
    }
    Ok(())
}

/// Read and validate one exact frame from an already length- and identity-bound snapshot.
///
/// `scan_file` validates the snapshot once before iterating. Keeping all envelope parsing here
/// gives startup repair, strict replay indexing, and adversarial frame tests one canonical decoder.
fn read_frame_at_position(
    file: &mut File,
    position: u64,
    scan_len: u64,
    limits: QueuePlanJournalLimits,
    mode: ScanMode,
    repair_path: Option<&Path>,
) -> io::Result<Option<(u64, QueuePlanJournalFrameV4)>> {
    ensure_file_bound(scan_len, limits)?;
    if position >= scan_len {
        return Err(invalid_data(
            "queue plan journal frame offset is outside the replay snapshot",
        ));
    }
    file.seek(SeekFrom::Start(position))?;
    let remaining = scan_len
        .checked_sub(position)
        .ok_or_else(|| invalid_data("queue plan journal scan position underflow"))?;
    // Phase one writes at most the fixed header, and phase two cannot start until that exact
    // header has survived `sync_all`. Therefore a short terminal suffix is an interrupted
    // phase-one write. A complete, structurally recognizable header must still have its declared
    // bound validated before repair; otherwise an attacker can disguise an oversized frame as a
    // crash tear. This deliberately does not apply at offset zero: a partial bootstrap cannot
    // establish that the file is a V4 journal.
    if mode == ScanMode::RepairTerminalTear && position != 0 && remaining <= FRAME_HEADER_BYTES {
        if remaining == FRAME_HEADER_BYTES {
            let header_len = usize::try_from(FRAME_HEADER_BYTES)
                .map_err(|_| invalid_data("queue plan journal header length exceeds usize"))?;
            let mut header = vec![0_u8; header_len];
            file.read_exact(&mut header)?;
            let version_offset = QUEUE_PLAN_JOURNAL_FRAME_MAGIC.len();
            let length_offset = version_offset + 2;
            let guard_offset = length_offset + 4;
            let magic_matches =
                header[..QUEUE_PLAN_JOURNAL_FRAME_MAGIC.len()] == QUEUE_PLAN_JOURNAL_FRAME_MAGIC;
            let version = u16::from_le_bytes(
                header[version_offset..length_offset]
                    .try_into()
                    .expect("fixed queue journal version field"),
            );
            let declared = u32::from_le_bytes(
                header[length_offset..guard_offset]
                    .try_into()
                    .expect("fixed queue journal length field"),
            );
            let guard = u32::from_le_bytes(
                header[guard_offset..guard_offset + 4]
                    .try_into()
                    .expect("fixed queue journal length guard"),
            );
            if magic_matches
                && version == QUEUE_PLAN_JOURNAL_FRAME_FORMAT_VERSION
                && guard == !declared
                && (declared == 0 || u64::from(declared) > limits.max_frame_payload_bytes)
            {
                return Err(invalid_data(
                    "queue plan journal frame exceeds the configured payload limit",
                ));
            }
        }
        let path = repair_path
            .ok_or_else(|| invalid_data("queue plan journal repair path is unavailable"))?;
        truncate_journal_tail(file, position, path)?;
        return Ok(None);
    }
    if remaining < FRAME_HEADER_BYTES {
        return Err(invalid_data(
            "queue plan journal has an invalid or legacy terminal header",
        ));
    }

    let mut magic = [0_u8; QUEUE_PLAN_JOURNAL_FRAME_MAGIC.len()];
    file.read_exact(&mut magic)?;
    if magic != QUEUE_PLAN_JOURNAL_FRAME_MAGIC {
        let message = if position == 0 {
            "queue plan journal uses an unsupported, legacy, or corrupt frame magic"
        } else {
            "queue plan journal frame magic mismatch"
        };
        return Err(invalid_data(message));
    }

    let mut version_bytes = [0_u8; 2];
    file.read_exact(&mut version_bytes)?;
    let version = u16::from_le_bytes(version_bytes);
    if version != QUEUE_PLAN_JOURNAL_FRAME_FORMAT_VERSION {
        return Err(invalid_data(format!(
            "unsupported queue plan journal frame version {version}"
        )));
    }

    let mut len_bytes = [0_u8; 4];
    file.read_exact(&mut len_bytes)?;
    let len = u32::from_le_bytes(len_bytes);
    let mut len_guard = [0_u8; 4];
    file.read_exact(&mut len_guard)?;
    if u32::from_le_bytes(len_guard) != !len {
        return Err(invalid_data(
            "queue plan journal frame length guard mismatch",
        ));
    }
    let payload_len = u64::from(len);
    if payload_len == 0 || payload_len > limits.max_frame_payload_bytes {
        return Err(invalid_data(
            "queue plan journal frame exceeds the configured payload limit",
        ));
    }
    let frame_len = FRAME_HEADER_BYTES
        .checked_add(payload_len)
        .and_then(|bytes| bytes.checked_add(FRAME_TRAILER_BYTES))
        .ok_or_else(|| invalid_data("queue plan journal frame length overflow"))?;
    let frame_end = position
        .checked_add(frame_len)
        .ok_or_else(|| invalid_data("queue plan journal frame position overflow"))?;
    if frame_end > scan_len {
        if mode == ScanMode::RepairTerminalTear && position != 0 {
            let path = repair_path
                .ok_or_else(|| invalid_data("queue plan journal repair path is unavailable"))?;
            truncate_journal_tail(file, position, path)?;
            return Ok(None);
        }
        if position == 0 {
            return Err(invalid_data(
                "queue plan journal has an incomplete bootstrap frame",
            ));
        }
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "queue plan journal has an incomplete frame",
        ));
    }

    let payload_len = usize::try_from(payload_len)
        .map_err(|_| invalid_data("queue plan journal payload length exceeds usize"))?;
    let mut payload = vec![0_u8; payload_len];
    file.read_exact(&mut payload)?;
    let mut checksum = [0_u8; Hash::LENGTH];
    file.read_exact(&mut checksum)?;
    let mut commit = [0_u8; QUEUE_PLAN_JOURNAL_FRAME_COMMIT.len()];
    file.read_exact(&mut commit)?;
    if commit != QUEUE_PLAN_JOURNAL_FRAME_COMMIT {
        if mode == ScanMode::RepairTerminalTear && position != 0 && frame_end == scan_len {
            let path = repair_path
                .ok_or_else(|| invalid_data("queue plan journal repair path is unavailable"))?;
            truncate_journal_tail(file, position, path)?;
            return Ok(None);
        }
        return Err(invalid_data(
            "queue plan journal frame commit marker mismatch",
        ));
    }
    if frame_checksum(&version_bytes, &len_bytes, &len_guard, &payload).as_ref() != &checksum {
        return Err(invalid_data("queue plan journal frame checksum mismatch"));
    }
    let frame = decode_frame(&payload, limits)?;
    Ok(Some((frame_end, frame)))
}

fn truncate_journal_tail(file: &mut File, valid_end: u64, path: &Path) -> io::Result<()> {
    truncate_journal_tail_with_parent_sync(file, valid_end, path, sync_parent_directory)
}

fn truncate_journal_tail_with_parent_sync<F>(
    file: &mut File,
    valid_end: u64,
    path: &Path,
    sync_parent: F,
) -> io::Result<()>
where
    F: FnOnce(&Path) -> io::Result<()>,
{
    let identity = verify_open_regular_path(path, file)?;
    let parent = open_regular_parent(path)?;
    let parent_identity = verify_open_regular_parent(path, &parent)?;
    file.set_len(valid_end)?;
    file.sync_all()?;
    if verify_open_regular_path(path, file)? != identity
        || verify_open_regular_parent(path, &parent)? != parent_identity
        || file.metadata()?.len() != valid_end
    {
        return Err(invalid_data(
            "queue plan journal file, parent identity, or length changed while truncating a torn tail",
        ));
    }
    sync_parent(path)?;
    if verify_open_regular_path(path, file)? != identity
        || verify_open_regular_parent(path, &parent)? != parent_identity
        || file.metadata()?.len() != valid_end
    {
        return Err(invalid_data(
            "queue plan journal file, parent identity, or length changed across torn-tail parent synchronization",
        ));
    }
    Ok(())
}

fn ensure_file_bound(file_len: u64, limits: QueuePlanJournalLimits) -> io::Result<()> {
    if file_len > limits.max_file_bytes {
        Err(invalid_data(format!(
            "queue plan journal file size {file_len} exceeds configured limit {}",
            limits.max_file_bytes
        )))
    } else {
        Ok(())
    }
}

fn journal_snapshot_digest(file: &mut File, snapshot_len: u64) -> io::Result<Hash> {
    file.seek(SeekFrom::Start(0))?;
    let snapshot_len_bytes = snapshot_len.to_le_bytes();
    let mut digest =
        Hash::new_from_chunks(&[QUEUE_PLAN_JOURNAL_SNAPSHOT_DOMAIN, &snapshot_len_bytes]);
    let mut offset = 0_u64;
    let mut buffer = [0_u8; 8 * 1024];
    while offset < snapshot_len {
        let remaining = snapshot_len
            .checked_sub(offset)
            .ok_or_else(|| invalid_data("queue plan journal snapshot offset underflow"))?;
        let take = usize::try_from(remaining.min(8 * 1024))
            .map_err(|_| invalid_data("queue plan journal snapshot chunk exceeds usize"))?;
        file.read_exact(&mut buffer[..take])?;
        let offset_bytes = offset.to_le_bytes();
        digest = Hash::new_from_chunks(&[
            QUEUE_PLAN_JOURNAL_SNAPSHOT_DOMAIN,
            digest.as_ref(),
            &offset_bytes,
            &buffer[..take],
        ]);
        offset = offset
            .checked_add(
                u64::try_from(take)
                    .map_err(|_| invalid_data("queue plan journal snapshot chunk exceeds u64"))?,
            )
            .ok_or_else(|| invalid_data("queue plan journal snapshot offset overflow"))?;
    }
    Ok(digest)
}

#[cfg(test)]
fn read_frames(
    path: &Path,
    limits: QueuePlanJournalLimits,
) -> io::Result<Vec<QueuePlanJournalFrameV4>> {
    let mut frames = Vec::new();
    let mut file = open_regular_read(path)?;
    let file_len = file.metadata()?.len();
    scan_file(
        &mut file,
        file_len,
        limits,
        ScanMode::Strict,
        None,
        |_position, frame| {
            if !matches!(&frame, QueuePlanJournalFrameV4::Bootstrap { .. }) {
                frames.push(frame);
            }
            Ok(())
        },
    )?;
    Ok(frames)
}

fn parent_directory(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

#[cfg(target_os = "macos")]
fn normalize_platform_managed_alias(path: &Path) -> io::Result<PathBuf> {
    const MANAGED_ALIASES: [(&str, &str); 2] = [("/var", "/private/var"), ("/tmp", "/private/tmp")];

    for (alias, destination) in MANAGED_ALIASES {
        let alias = Path::new(alias);
        let Ok(relative) = path.strip_prefix(alias) else {
            continue;
        };
        if relative
            .components()
            .any(|component| matches!(component, std::path::Component::ParentDir))
        {
            return Err(invalid_input(
                "queue plan journal path below a platform-managed alias cannot contain `..`",
            ));
        }
        let alias_metadata = fs::symlink_metadata(alias)?;
        if !alias_metadata.file_type().is_symlink() {
            return Ok(path.to_path_buf());
        }
        let destination = Path::new(destination);
        if fs::canonicalize(alias)? != destination {
            return Err(invalid_data(format!(
                "queue plan journal platform-managed alias {} does not resolve to {}",
                alias.display(),
                destination.display()
            )));
        }
        let destination_metadata = fs::symlink_metadata(destination)?;
        if journal_file_is_indirect(&destination_metadata) || !destination_metadata.is_dir() {
            return Err(invalid_data(format!(
                "queue plan journal platform-managed alias destination {} must be a direct directory",
                destination.display()
            )));
        }

        // Resolve only the fixed, root-owned macOS alias. Every caller-controlled component in
        // `relative` remains lexical and is subsequently checked by
        // `prepare_regular_journal_parent`, so a symlink below `/var` or `/tmp` still fails closed.
        return Ok(destination.join(relative));
    }
    Ok(path.to_path_buf())
}

#[cfg(not(target_os = "macos"))]
fn normalize_platform_managed_alias(path: &Path) -> io::Result<PathBuf> {
    Ok(path.to_path_buf())
}

fn canonical_journal_path(path: &Path) -> io::Result<PathBuf> {
    let file_name = path
        .file_name()
        .ok_or_else(|| invalid_input("queue plan journal path must end in a regular file name"))?;
    let parent = fs::canonicalize(parent_directory(path))?;
    Ok(parent.join(file_name))
}

#[cfg(unix)]
type JournalFileIdentity = (u64, u64);
#[cfg(windows)]
type JournalFileIdentity = (Option<u32>, Option<u64>);
#[cfg(not(any(unix, windows)))]
type JournalFileIdentity = ();

#[cfg(unix)]
fn journal_file_identity(metadata: &fs::Metadata) -> JournalFileIdentity {
    use std::os::unix::fs::MetadataExt as _;

    (metadata.dev(), metadata.ino())
}

#[cfg(windows)]
fn journal_file_identity(metadata: &fs::Metadata) -> JournalFileIdentity {
    use std::os::windows::fs::MetadataExt as _;

    (metadata.volume_serial_number(), metadata.file_index())
}

#[cfg(not(any(unix, windows)))]
fn journal_file_identity(_metadata: &fs::Metadata) -> JournalFileIdentity {}

#[cfg(unix)]
const fn journal_file_identity_available(_identity: JournalFileIdentity) -> bool {
    true
}

#[cfg(windows)]
const fn journal_file_identity_available(identity: JournalFileIdentity) -> bool {
    identity.0.is_some() && identity.1.is_some()
}

#[cfg(not(any(unix, windows)))]
const fn journal_file_identity_available(_identity: JournalFileIdentity) -> bool {
    false
}

fn journal_file_is_single_link(metadata: &fs::Metadata) -> bool {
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
fn journal_file_is_reparse_point(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt as _;

    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn journal_file_is_reparse_point(_metadata: &fs::Metadata) -> bool {
    false
}

fn journal_file_is_indirect(metadata: &fs::Metadata) -> bool {
    metadata.file_type().is_symlink() || journal_file_is_reparse_point(metadata)
}

fn verify_open_regular_directory(
    directory_path: &Path,
    directory: &File,
) -> io::Result<JournalFileIdentity> {
    let path_metadata = fs::symlink_metadata(directory_path)?;
    let opened = directory.metadata()?;
    let path_identity = journal_file_identity(&path_metadata);
    let opened_identity = journal_file_identity(&opened);
    if journal_file_is_indirect(&path_metadata)
        || journal_file_is_indirect(&opened)
        || !path_metadata.is_dir()
        || !opened.is_dir()
        || !journal_file_identity_available(path_identity)
        || !journal_file_identity_available(opened_identity)
    {
        return Err(invalid_data(
            "queue plan journal parent must be a direct directory with a stable filesystem identity",
        ));
    }
    if opened_identity != path_identity {
        return Err(invalid_data(
            "queue plan journal parent path changed while its directory handle was open",
        ));
    }
    Ok(opened_identity)
}

#[cfg(any(unix, windows))]
fn open_regular_directory(path: &Path) -> io::Result<File> {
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
        // `FlushFileBuffers`, which backs `File::sync_all`, requires a write-capable handle.
        options.write(true);
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS);
    }
    let directory = options.open(path)?;
    verify_open_regular_directory(path, &directory)?;
    Ok(directory)
}

#[cfg(not(any(unix, windows)))]
fn open_regular_directory(_path: &Path) -> io::Result<File> {
    Err(invalid_data(
        "queue plan journal directory identity is unsupported on this platform",
    ))
}

fn verify_open_regular_parent(path: &Path, parent: &File) -> io::Result<JournalFileIdentity> {
    verify_open_regular_directory(parent_directory(path), parent)
}

fn open_regular_parent(path: &Path) -> io::Result<File> {
    open_regular_directory(parent_directory(path))
}

fn sync_parent_directory(path: &Path) -> io::Result<()> {
    let parent = open_regular_parent(path)?;
    let identity = verify_open_regular_parent(path, &parent)?;
    parent.sync_all()?;
    if verify_open_regular_parent(path, &parent)? != identity {
        return Err(invalid_data(
            "queue plan journal parent identity changed while synchronizing",
        ));
    }
    Ok(())
}

fn persist_atomic_replacement(temporary: &Path, destination: &Path) -> io::Result<()> {
    // `std::fs::rename` atomically replaces an existing destination on Unix but rejects it on
    // Windows. `TempPath::persist` uses the native replace operation on both platforms. Cleanup is
    // deliberately disabled: after any failed promotion the recognizable `.tmp` artifact must
    // remain for fail-closed startup reconciliation instead of being silently discarded on drop.
    let mut temporary = tempfile::TempPath::try_from_path(temporary)?;
    temporary.disable_cleanup(true);
    temporary.persist(destination).map_err(|error| error.error)
}

fn ensure_durable_v4_bootstrap(path: &Path, limits: QueuePlanJournalLimits) -> io::Result<()> {
    let expected = encode_bootstrap_frame(limits)?;
    let canonical = open_regular_read(path)?;
    let canonical_identity = verify_open_regular_path(path, &canonical)?;
    let canonical_len = canonical.metadata()?.len();
    if canonical_len != 0 {
        reject_existing_bootstrap_temp(&path.with_extension("bootstrap.tmp"))?;
        return Ok(());
    }

    let parent = open_regular_parent(path)?;
    let parent_identity = verify_open_regular_parent(path, &parent)?;
    let temporary_path = path.with_extension("bootstrap.tmp");
    let mut replacement = match open_recoverable_bootstrap_temp(&temporary_path, &expected)? {
        Some(replacement) => replacement,
        None => {
            let mut replacement = open_new_regular(&temporary_path)?;
            let replacement_identity = verify_open_regular_path(&temporary_path, &replacement)?;
            replacement.sync_all()?;
            parent.sync_all()?;
            if verify_open_regular_path(&temporary_path, &replacement)? != replacement_identity
                || replacement.metadata()?.len() != 0
                || verify_open_regular_parent(path, &parent)? != parent_identity
            {
                return Err(invalid_data(
                    "queue plan journal empty bootstrap replacement changed across creation synchronization",
                ));
            }
            write_staged_frame(&mut replacement, &expected)?;
            if verify_open_regular_path(&temporary_path, &replacement)? != replacement_identity
                || replacement.metadata()?.len()
                    != u64::try_from(expected.len())
                        .map_err(|_| invalid_data("queue plan bootstrap exceeds u64"))?
            {
                return Err(invalid_data(
                    "queue plan journal bootstrap replacement changed while being written",
                ));
            }
            replacement
        }
    };
    let replacement_identity = verify_open_regular_path(&temporary_path, &replacement)?;
    if replacement.metadata()?.len()
        != u64::try_from(expected.len())
            .map_err(|_| invalid_data("queue plan bootstrap exceeds u64"))?
    {
        return Err(invalid_data(
            "queue plan journal bootstrap replacement has the wrong length",
        ));
    }
    replacement.seek(SeekFrom::Start(0))?;
    let mut actual = Vec::with_capacity(expected.len());
    replacement.read_to_end(&mut actual)?;
    if actual != expected {
        return Err(invalid_data(
            "queue plan journal bootstrap replacement bytes are not canonical V4",
        ));
    }
    if verify_open_regular_path(path, &canonical)? != canonical_identity
        || canonical.metadata()?.len() != 0
        || verify_open_regular_parent(path, &parent)? != parent_identity
    {
        return Err(invalid_data(
            "queue plan journal canonical file or parent changed before bootstrap publication",
        ));
    }
    persist_atomic_replacement(&temporary_path, path)?;
    if verify_open_regular_path(path, &replacement)? != replacement_identity
        || replacement.metadata()?.len()
            != u64::try_from(expected.len())
                .map_err(|_| invalid_data("queue plan bootstrap exceeds u64"))?
        || verify_open_regular_parent(path, &parent)? != parent_identity
    {
        return Err(invalid_data(
            "queue plan journal bootstrap publication changed file or parent identity",
        ));
    }
    parent.sync_all()?;
    if verify_open_regular_path(path, &replacement)? != replacement_identity
        || replacement.metadata()?.len()
            != u64::try_from(expected.len())
                .map_err(|_| invalid_data("queue plan bootstrap exceeds u64"))?
        || verify_open_regular_parent(path, &parent)? != parent_identity
    {
        return Err(invalid_data(
            "queue plan journal bootstrap publication changed across parent synchronization",
        ));
    }
    Ok(())
}

fn open_recoverable_bootstrap_temp(path: &Path, expected: &[u8]) -> io::Result<Option<File>> {
    let metadata = match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Ok(metadata) => metadata,
        Err(error) => return Err(error),
    };
    if journal_file_is_indirect(&metadata)
        || !metadata.is_file()
        || !journal_file_is_single_link(&metadata)
        || usize::try_from(metadata.len()).unwrap_or(usize::MAX) > expected.len()
    {
        return Err(invalid_data(
            "queue plan journal bootstrap temp must be a bounded single-link regular file",
        ));
    }
    let mut file = open_regular_read_write(path)?;
    let identity = verify_open_regular_path(path, &file)?;
    let (header_end, commit_start) = staged_frame_boundaries(expected)?;
    let mut bytes = Vec::with_capacity(expected.len());
    file.read_to_end(&mut bytes)?;
    if verify_open_regular_path(path, &file)? != identity
        || file.metadata()?.len() != metadata.len()
    {
        return Err(invalid_data(
            "queue plan journal bootstrap temp changed while being recovered",
        ));
    }
    if bytes == expected {
        file.sync_all()?;
        if verify_open_regular_path(path, &file)? != identity
            || file.metadata()?.len()
                != u64::try_from(expected.len())
                    .map_err(|_| invalid_data("queue plan bootstrap exceeds u64"))?
        {
            return Err(invalid_data(
                "queue plan journal complete bootstrap temp changed while synchronizing",
            ));
        }
        file.seek(SeekFrom::Start(0))?;
        return Ok(Some(file));
    }
    // Phase two cannot begin until the complete header is durable. An arbitrary terminal suffix
    // no longer than that header is therefore a recoverable phase-one tear; longer artifacts must
    // carry the exact staged header before their body can be classified as uncommitted residue.
    if bytes.len() > header_end && bytes[..header_end] != expected[..header_end] {
        return Err(invalid_data(
            "queue plan journal bootstrap temp does not have a recognizable staged V4 header",
        ));
    }
    let commit_is_valid = bytes.len() == expected.len()
        && bytes
            .get(commit_start..)
            .is_some_and(|commit| commit == QUEUE_PLAN_JOURNAL_FRAME_COMMIT);
    if commit_is_valid && bytes[..commit_start] != expected[..commit_start] {
        return Err(invalid_data(
            "queue plan journal bootstrap temp has a committed noncanonical staged body",
        ));
    }
    // A staged bootstrap crash can leave an exact header prefix, a full durable header followed
    // by an arbitrary full-length torn body, or a durable body followed by a torn commit marker.
    // The bootstrap payload is static and contains no queue ownership, so rebuild the recognized
    // artifact in place through the same three durability phases. Keeping the verified handle
    // avoids a close/reopen identity gap.
    file.set_len(0)?;
    file.sync_all()?;
    file.seek(SeekFrom::Start(0))?;
    write_staged_frame(&mut file, expected)?;
    if verify_open_regular_path(path, &file)? != identity
        || file.metadata()?.len()
            != u64::try_from(expected.len())
                .map_err(|_| invalid_data("queue plan bootstrap exceeds u64"))?
    {
        return Err(invalid_data(
            "queue plan journal bootstrap temp changed while extending its canonical prefix",
        ));
    }
    file.seek(SeekFrom::Start(0))?;
    let mut completed = Vec::with_capacity(expected.len());
    file.read_to_end(&mut completed)?;
    if completed != expected || verify_open_regular_path(path, &file)? != identity {
        return Err(invalid_data(
            "queue plan journal bootstrap temp extension is not canonical V4",
        ));
    }
    file.seek(SeekFrom::Start(0))?;
    Ok(Some(file))
}

fn reject_existing_bootstrap_temp(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "queue plan journal bootstrap temp conflicts with an initialized journal",
        )),
        Err(error) => Err(error),
    }
}

fn open_pending_compaction_temp(
    path: &Path,
    limits: QueuePlanJournalLimits,
) -> io::Result<Option<PendingCompactionTemp>> {
    let metadata = match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Ok(metadata) => metadata,
        Err(error) => return Err(error),
    };
    if journal_file_is_indirect(&metadata)
        || !metadata.is_file()
        || !journal_file_is_single_link(&metadata)
    {
        return Err(invalid_data(
            "queue plan journal compaction temp must be a direct single-link regular file",
        ));
    }
    ensure_file_bound(metadata.len(), limits).map_err(|_| {
        invalid_data("queue plan journal compaction temp exceeds the configured file limit")
    })?;
    let file = open_regular_read(path)?;
    let file_identity = verify_open_regular_path(path, &file)?;
    let parent = open_regular_parent(path)?;
    let parent_identity = verify_open_regular_parent(path, &parent)?;
    let pending = PendingCompactionTemp {
        path: path.to_path_buf(),
        file,
        file_identity,
        snapshot_len: metadata.len(),
        parent,
        parent_identity,
    };
    pending.verify()?;
    Ok(Some(pending))
}

fn reconcile_pending_compaction_temp(
    canonical_path: &Path,
    limits: QueuePlanJournalLimits,
    mut pending: PendingCompactionTemp,
) -> io::Result<()> {
    pending.verify()?;
    let mut canonical = open_regular_read(canonical_path)?;
    let canonical_identity = verify_open_regular_path(canonical_path, &canonical)?;
    let canonical_len = canonical.metadata()?.len();
    ensure_file_bound(canonical_len, limits)?;
    let canonical_parent = open_regular_parent(canonical_path)?;
    let canonical_parent_identity = verify_open_regular_parent(canonical_path, &canonical_parent)?;
    if canonical_parent_identity != pending.parent_identity {
        return Err(invalid_data(
            "queue plan journal canonical and compaction temp do not share one stable parent",
        ));
    }
    let canonical_digest = journal_snapshot_digest(&mut canonical, canonical_len)?;
    verify_bound_compaction_canonical(
        canonical_path,
        &canonical,
        canonical_identity,
        canonical_len,
        &canonical_parent,
        canonical_parent_identity,
    )?;

    let mut live_positions = BTreeMap::<QueuePlanJournalKey, QueuePlanJournalLivePosition>::new();
    scan_file(
        &mut canonical,
        canonical_len,
        limits,
        ScanMode::Strict,
        None,
        |position, frame| {
            match frame {
                QueuePlanJournalFrameV4::Bootstrap { .. } => {}
                QueuePlanJournalFrameV4::Put(record) => {
                    let key = record.entrypoint_hash;
                    if !live_positions.contains_key(&key)
                        && live_positions.len() >= limits.max_live_records
                    {
                        return Err(invalid_data(
                            "queue plan journal compaction recovery live-record limit exceeded",
                        ));
                    }
                    let plan_digest = record.plan_digest();
                    let claim_digest = record.claim_digest().map_err(|error| {
                        invalid_data(format!(
                            "queue plan journal compaction recovery claim cannot be encoded: {error}"
                        ))
                    })?;
                    match live_positions.entry(key) {
                        std::collections::btree_map::Entry::Occupied(mut entry) => {
                            let live = entry.get_mut();
                            live.plan_digest = plan_digest;
                            live.claim_digest = claim_digest;
                            live.record = record;
                        }
                        std::collections::btree_map::Entry::Vacant(entry) => {
                            entry.insert(QueuePlanJournalLivePosition {
                                plan_digest,
                                claim_digest,
                                ownership_position: position,
                                record,
                            });
                        }
                    }
                }
                QueuePlanJournalFrameV4::Remove {
                    entrypoint_hash,
                    plan_digest,
                    claim_digest,
                } => {
                    if live_positions.get(&entrypoint_hash).is_some_and(|live| {
                        live.plan_digest == plan_digest && live.claim_digest == claim_digest
                    }) {
                        live_positions.remove(&entrypoint_hash);
                    }
                }
                QueuePlanJournalFrameV4::RemoveBatch(removals) => {
                    if removals.iter().any(|removal| {
                        !live_positions
                            .get(&removal.entrypoint_hash)
                            .is_some_and(|live| {
                                live.plan_digest == removal.plan_digest
                                    && live.claim_digest == removal.claim_digest
                            })
                    }) {
                        return Err(invalid_data(
                            "queue plan journal compaction recovery RemoveBatch does not match its complete live prefix",
                        ));
                    }
                    for removal in removals {
                        live_positions.remove(&removal.entrypoint_hash);
                    }
                }
            }
            Ok(())
        },
    )?;
    verify_bound_compaction_canonical(
        canonical_path,
        &canonical,
        canonical_identity,
        canonical_len,
        &canonical_parent,
        canonical_parent_identity,
    )?;
    if journal_snapshot_digest(&mut canonical, canonical_len)? != canonical_digest {
        return Err(invalid_data(
            "queue plan journal canonical content changed while indexing compaction recovery",
        ));
    }

    let mut ordered = live_positions.into_iter().collect::<Vec<_>>();
    ordered.sort_unstable_by_key(|(_key, live)| live.ownership_position);
    pending.file.seek(SeekFrom::Start(0))?;
    let mut expected_len = 0_u64;
    let mut terminal_incomplete = compare_compaction_prefix_chunk(
        &mut pending.file,
        pending.snapshot_len,
        &mut expected_len,
        &encode_bootstrap_frame(limits)?,
    )?;
    for (entrypoint_hash, live) in ordered {
        pending.verify()?;
        let record = live.record;
        let claim_digest = record.claim_digest().map_err(|error| {
            invalid_data(format!(
                "queue plan journal compaction recovery materialized claim cannot be encoded: {error}"
            ))
        })?;
        if record.entrypoint_hash != entrypoint_hash
            || record.plan_digest() != live.plan_digest
            || claim_digest != live.claim_digest
        {
            return Err(invalid_data(
                "queue plan journal compaction recovery materialized live claim changed",
            ));
        }
        terminal_incomplete |= compare_compaction_prefix_chunk(
            &mut pending.file,
            pending.snapshot_len,
            &mut expected_len,
            &encode_frame(&QueuePlanJournalFrameV4::Put(record), limits)?,
        )?;
    }
    if pending.snapshot_len > expected_len {
        return Err(invalid_data(
            "queue plan journal compaction temp is longer than the deterministic compacted journal",
        ));
    }
    pending.verify()?;
    verify_bound_compaction_canonical(
        canonical_path,
        &canonical,
        canonical_identity,
        canonical_len,
        &canonical_parent,
        canonical_parent_identity,
    )?;
    if journal_snapshot_digest(&mut canonical, canonical_len)? != canonical_digest {
        return Err(invalid_data(
            "queue plan journal canonical content changed while reconciling compaction recovery",
        ));
    }
    if pending.snapshot_len == expected_len && !terminal_incomplete {
        pending.file.seek(SeekFrom::Start(0))?;
        scan_file(
            &mut pending.file,
            pending.snapshot_len,
            limits,
            ScanMode::Strict,
            None,
            |_position, _frame| Ok(()),
        )?;
        pending.verify()?;
    }

    // The canonical journal was independently repaired, strictly decoded, and bound to one
    // inode. An unpromoted compaction artifact is therefore non-authoritative. Keep its verified
    // handle open across unlink, bracket the pathname operation with identity checks, and durably
    // publish that deletion. Rust's portable filesystem API has no inode-conditional unlink, so
    // this still relies on the journal directory not being concurrently writable by an untrusted
    // process; the checks detect cooperative/concurrent replacement but cannot make a hostile
    // pathname race atomic. If a crash occurs before the directory sync, reconciliation is safe
    // to repeat.
    pending.verify()?;
    fs::remove_file(&pending.path)?;
    let removed_metadata = pending.file.metadata()?;
    if journal_file_identity(&removed_metadata) != pending.file_identity
        || removed_metadata.len() != pending.snapshot_len
    {
        return Err(invalid_data(
            "queue plan journal compaction temp handle changed while removing recovered artifact",
        ));
    }
    match fs::symlink_metadata(&pending.path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Ok(_) => {
            return Err(invalid_data(
                "queue plan journal compaction temp pathname was replaced during recovery",
            ));
        }
        Err(error) => return Err(error),
    }
    if verify_open_regular_parent(&pending.path, &pending.parent)? != pending.parent_identity {
        return Err(invalid_data(
            "queue plan journal compaction temp parent changed while removing recovered artifact",
        ));
    }
    pending.parent.sync_all()?;
    match fs::symlink_metadata(&pending.path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Ok(_) => {
            return Err(invalid_data(
                "queue plan journal compaction temp pathname reappeared during recovery",
            ));
        }
        Err(error) => return Err(error),
    }
    if verify_open_regular_parent(&pending.path, &pending.parent)? != pending.parent_identity {
        return Err(invalid_data(
            "queue plan journal compaction temp parent changed across recovery synchronization",
        ));
    }
    verify_bound_compaction_canonical(
        canonical_path,
        &canonical,
        canonical_identity,
        canonical_len,
        &canonical_parent,
        canonical_parent_identity,
    )
}

fn verify_bound_compaction_canonical(
    path: &Path,
    file: &File,
    file_identity: JournalFileIdentity,
    snapshot_len: u64,
    parent: &File,
    parent_identity: JournalFileIdentity,
) -> io::Result<()> {
    if verify_open_regular_parent(path, parent)? != parent_identity
        || verify_open_regular_path(path, file)? != file_identity
    {
        return Err(invalid_data(
            "queue plan journal canonical identity changed during compaction recovery",
        ));
    }
    let metadata = file.metadata()?;
    if journal_file_identity(&metadata) != file_identity
        || !journal_file_is_single_link(&metadata)
        || metadata.len() != snapshot_len
    {
        return Err(invalid_data(
            "queue plan journal canonical identity, link count, or length changed during compaction recovery",
        ));
    }
    if verify_open_regular_parent(path, parent)? != parent_identity {
        return Err(invalid_data(
            "queue plan journal canonical parent changed while validating compaction recovery",
        ));
    }
    Ok(())
}

fn compare_compaction_prefix_chunk(
    temporary: &mut File,
    temporary_len: u64,
    expected_offset: &mut u64,
    expected: &[u8],
) -> io::Result<bool> {
    let (header_end, commit_start) = staged_frame_boundaries(expected)?;
    let expected_bytes = u64::try_from(expected.len())
        .map_err(|_| invalid_data("queue plan journal compacted frame exceeds u64"))?;
    let chunk_start = *expected_offset;
    let chunk_end = chunk_start
        .checked_add(expected_bytes)
        .ok_or_else(|| invalid_data("queue plan journal deterministic compaction size overflow"))?;
    if chunk_start < temporary_len {
        let compared_bytes = temporary_len
            .min(chunk_end)
            .checked_sub(chunk_start)
            .ok_or_else(|| invalid_data("queue plan journal compaction prefix underflow"))?;
        let compared_bytes = usize::try_from(compared_bytes)
            .map_err(|_| invalid_data("queue plan journal compaction prefix exceeds usize"))?;
        if compared_bytes <= header_end && temporary_len <= chunk_end {
            // No body byte can be written before a complete exact header has been synchronized.
            // At this terminal bound, even a full-length garbage header is phase-one residue.
            *expected_offset = chunk_end;
            return Ok(true);
        }
        compare_file_bytes(
            temporary,
            chunk_start,
            &expected[..header_end],
            "queue plan journal compaction temp staged header is not deterministic",
        )?;

        let terminates_in_frame = temporary_len <= chunk_end;
        if terminates_in_frame {
            let commit_is_complete = compared_bytes == expected.len();
            let commit_is_valid = if commit_is_complete {
                let commit_offset = chunk_start
                    .checked_add(u64::try_from(commit_start).map_err(|_| {
                        invalid_data("queue plan journal compaction commit offset exceeds u64")
                    })?)
                    .ok_or_else(|| {
                        invalid_data("queue plan journal compaction commit offset overflow")
                    })?;
                let mut commit = [0_u8; QUEUE_PLAN_JOURNAL_FRAME_COMMIT.len()];
                temporary.seek(SeekFrom::Start(commit_offset))?;
                temporary.read_exact(&mut commit)?;
                commit == QUEUE_PLAN_JOURNAL_FRAME_COMMIT
            } else {
                false
            };
            if !commit_is_valid {
                // The durable staged header proves this is the terminal frame currently being
                // written. Without a complete commit marker, arbitrary payload/checksum bytes are
                // uncommitted crash residue and the independently validated canonical journal
                // remains authoritative.
                *expected_offset = chunk_end;
                return Ok(true);
            }
        }
        compare_file_bytes(
            temporary,
            chunk_start,
            &expected[..compared_bytes],
            "queue plan journal committed compaction frame differs from deterministic output",
        )?;
    }
    *expected_offset = chunk_end;
    Ok(false)
}

fn compare_file_bytes(
    file: &mut File,
    offset: u64,
    expected: &[u8],
    mismatch: &'static str,
) -> io::Result<()> {
    file.seek(SeekFrom::Start(offset))?;
    let mut checked = 0_usize;
    let mut buffer = [0_u8; 8 * 1024];
    while checked < expected.len() {
        let take = (expected.len() - checked).min(buffer.len());
        file.read_exact(&mut buffer[..take])?;
        if buffer[..take] != expected[checked..checked + take] {
            return Err(invalid_data(mismatch));
        }
        checked += take;
    }
    Ok(())
}

fn prepare_regular_journal_path(path: &Path) -> io::Result<()> {
    prepare_regular_journal_parent(path)?;
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            if journal_file_is_indirect(&metadata) || !metadata.is_file() {
                return Err(invalid_data(
                    "queue plan journal path must be a direct regular file",
                ));
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let file = open_new_regular(path)?;
            file.sync_all()?;
        }
        Err(error) => return Err(error),
    }
    sync_parent_directory(path)
}

fn validate_directory_chain(path: &Path, require_complete: bool) -> io::Result<()> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    let mut current = PathBuf::new();
    for component in absolute.components() {
        current.push(component.as_os_str());
        if matches!(component, std::path::Component::Prefix(_)) {
            continue;
        }
        match fs::symlink_metadata(&current) {
            Ok(metadata) => {
                if journal_file_is_indirect(&metadata) || !metadata.is_dir() {
                    return Err(invalid_data(format!(
                        "queue plan journal directory component {} must be a direct directory",
                        current.display()
                    )));
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound && !require_complete => {
                return Ok(());
            }
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn prepare_regular_journal_parent(path: &Path) -> io::Result<()> {
    let target = parent_directory(path);
    validate_directory_chain(target, false)?;

    let mut cursor = target.to_path_buf();
    let mut missing = Vec::new();
    let existing = loop {
        match fs::symlink_metadata(&cursor) {
            Ok(metadata) => {
                if journal_file_is_indirect(&metadata) || !metadata.is_dir() {
                    return Err(invalid_data(
                        "queue plan journal parent chain contains a non-directory or indirect component",
                    ));
                }
                break cursor;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                missing.push(cursor.clone());
                cursor = parent_directory(&cursor).to_path_buf();
            }
            Err(error) => return Err(error),
        }
    };
    let existing_handle = open_regular_directory(&existing)?;
    let existing_identity = verify_open_regular_directory(&existing, &existing_handle)?;
    if verify_open_regular_directory(&existing, &existing_handle)? != existing_identity {
        return Err(invalid_data(
            "queue plan journal existing parent identity changed during preparation",
        ));
    }

    for directory in missing.into_iter().rev() {
        let owner_path = parent_directory(&directory);
        let owner = open_regular_directory(owner_path)?;
        let owner_identity = verify_open_regular_directory(owner_path, &owner)?;
        match fs::symlink_metadata(&directory) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Ok(_) => {
                return Err(invalid_data(
                    "queue plan journal parent path appeared concurrently during creation",
                ));
            }
            Err(error) => return Err(error),
        }
        fs::create_dir(&directory)?;
        let child = open_regular_directory(&directory)?;
        let child_identity = verify_open_regular_directory(&directory, &child)?;
        child.sync_all()?;
        if verify_open_regular_directory(&directory, &child)? != child_identity
            || verify_open_regular_directory(owner_path, &owner)? != owner_identity
        {
            return Err(invalid_data(
                "queue plan journal nested parent identity changed while synchronizing the new directory",
            ));
        }
        owner.sync_all()?;
        if verify_open_regular_directory(&directory, &child)? != child_identity
            || verify_open_regular_directory(owner_path, &owner)? != owner_identity
        {
            return Err(invalid_data(
                "queue plan journal nested parent identity changed across parent synchronization",
            ));
        }
    }
    validate_directory_chain(target, true)?;
    if verify_open_regular_directory(&existing, &existing_handle)? != existing_identity {
        return Err(invalid_data(
            "queue plan journal existing parent identity changed across nested creation",
        ));
    }
    let target_handle = open_regular_directory(target)?;
    verify_open_regular_directory(target, &target_handle)?;
    Ok(())
}

fn reject_existing_compaction_temp(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Ok(metadata) => {
            let kind = if journal_file_is_indirect(&metadata) {
                "symlink or reparse point"
            } else if metadata.is_file() {
                "regular file"
            } else if metadata.is_dir() {
                "directory"
            } else {
                "non-regular file"
            };
            Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("queue plan journal compaction temp collision with {kind}"),
            ))
        }
        Err(error) => Err(error),
    }
}

fn validate_regular_path(path: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    let identity = journal_file_identity(&metadata);
    if journal_file_is_indirect(&metadata)
        || !metadata.is_file()
        || !journal_file_identity_available(identity)
    {
        return Err(invalid_data(
            "queue plan journal path must be a direct regular file with a stable filesystem identity",
        ));
    }
    if !journal_file_is_single_link(&metadata) {
        return Err(invalid_data(
            "queue plan journal must have exactly one filesystem link",
        ));
    }
    Ok(())
}

fn verify_open_regular_path(path: &Path, file: &File) -> io::Result<JournalFileIdentity> {
    let path_metadata = fs::symlink_metadata(path)?;
    let opened = file.metadata()?;
    let path_identity = journal_file_identity(&path_metadata);
    let opened_identity = journal_file_identity(&opened);
    if journal_file_is_indirect(&path_metadata)
        || journal_file_is_indirect(&opened)
        || !path_metadata.is_file()
        || !opened.is_file()
        || !journal_file_identity_available(path_identity)
        || !journal_file_identity_available(opened_identity)
    {
        return Err(invalid_data(
            "opened queue plan journal and its path must be direct regular files with stable filesystem identities",
        ));
    }
    if !journal_file_is_single_link(&path_metadata) || !journal_file_is_single_link(&opened) {
        return Err(invalid_data(
            "queue plan journal must have exactly one filesystem link",
        ));
    }
    if opened_identity != path_identity {
        return Err(invalid_data(
            "queue plan journal path changed while its file handle was open",
        ));
    }
    Ok(opened_identity)
}

fn configure_direct_regular_open(options: &mut OpenOptions) {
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
}

fn open_new_regular(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.create_new(true).read(true).write(true);
    configure_direct_regular_open(&mut options);
    let file = options.open(path)?;
    verify_open_regular_path(path, &file)?;
    Ok(file)
}

fn open_regular_append(path: &Path) -> io::Result<File> {
    validate_regular_path(path)?;
    let mut options = OpenOptions::new();
    options.append(true).read(true);
    configure_direct_regular_open(&mut options);
    let file = options.open(path)?;
    verify_open_regular_path(path, &file)?;
    Ok(file)
}

fn open_regular_read_write(path: &Path) -> io::Result<File> {
    validate_regular_path(path)?;
    let mut options = OpenOptions::new();
    options.read(true).write(true);
    configure_direct_regular_open(&mut options);
    let file = options.open(path)?;
    verify_open_regular_path(path, &file)?;
    Ok(file)
}

fn open_regular_read(path: &Path) -> io::Result<File> {
    validate_regular_path(path)?;
    let mut options = OpenOptions::new();
    options.read(true);
    configure_direct_regular_open(&mut options);
    let file = options.open(path)?;
    verify_open_regular_path(path, &file)?;
    Ok(file)
}

fn poisoned_journal_error() -> io::Error {
    io::Error::other("queue plan journal is poisoned after an ambiguous durability boundary")
}

fn invalid_data(error: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error.to_string())
}

fn invalid_input(error: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, error.to_string())
}

#[cfg(test)]
mod tests;
