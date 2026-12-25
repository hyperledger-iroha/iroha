//! Durable, namespace-bound replay ledgers for `SoraNet` admission credentials.
//!
//! Replay records are security state rather than cache entries. Active records are never evicted to
//! make room, and every credential-consumption decision or explicit prune durably advances a
//! monotonic wall-clock high-water mark before it returns. A process-lifetime sidecar lock prevents
//! concurrent writers from forking ledger history. The writer retains its last snapshot and
//! checks both names before and after publication. Losing custody invalidates the handle.
//! Snapshots use canonical, checksum-protected Norito frames.
//! Loading admits only a stable direct regular file under capacity-derived byte and
//! decoder-allocation limits.
use super::{
    replay_lock::ExclusiveLedgerLock,
    snapshot_file::{
        BoundedWriter, create_temporary_direct_regular_file, read_optional_bounded_regular_file,
    },
};
#[cfg(test)]
use norito::encode_canonical;
use norito::{DecodeLimits, NoritoDeserialize, NoritoSerialize, decode_canonical_with_limits};
#[cfg(test)]
use std::fs;
use std::{collections::HashMap, fmt, io, path::PathBuf};
use thiserror::Error;
const SNAPSHOT_VERSION_V1: u8 = 1;
const NAMESPACE_DOMAIN_V1: &[u8] = b"iroha.soranet.replay-ledger.namespace.v1";
const SNAPSHOT_BASE_LIMIT_BYTES: usize = 4 * 1024;
const SNAPSHOT_ENTRY_LIMIT_BYTES: usize = 128;
const SNAPSHOT_DECODE_MAX_NESTING_DEPTH_V1: usize = 8;
/// First-release hard ceiling for every persistent replay ledger.
pub const REPLAY_LEDGER_MAX_ENTRIES_V1: usize = 65_536;
/// Resource bounds for a durable replay ledger.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReplayLedgerLimits {
    /// Maximum number of unexpired records retained by the ledger.
    pub max_entries: usize,
    /// Maximum accepted credential lifetime in milliseconds.
    pub max_ttl_ms: u64,
}
impl ReplayLedgerLimits {
    /// Construct validated replay-ledger limits.
    ///
    /// # Errors
    ///
    /// Returns [`ReplayLedgerError`] when either bound is zero, capacity exceeds
    /// the first-release ceiling, or the snapshot envelope cannot be represented.
    pub fn new(max_entries: usize, max_ttl_ms: u64) -> Result<Self, ReplayLedgerError> {
        if max_entries == 0 {
            return Err(ReplayLedgerError::CapacityZero);
        }
        if max_entries > REPLAY_LEDGER_MAX_ENTRIES_V1 {
            return Err(ReplayLedgerError::CapacityTooLarge {
                requested: max_entries,
                limit: REPLAY_LEDGER_MAX_ENTRIES_V1,
            });
        }
        if max_ttl_ms == 0 {
            return Err(ReplayLedgerError::TtlZero);
        }
        max_entries
            .checked_mul(SNAPSHOT_ENTRY_LIMIT_BYTES)
            .and_then(|bytes| bytes.checked_add(SNAPSHOT_BASE_LIMIT_BYTES))
            .ok_or(ReplayLedgerError::CapacityOverflow)?;
        Ok(Self {
            max_entries,
            max_ttl_ms,
        })
    }
    fn max_snapshot_bytes(self) -> usize {
        self.max_entries
            .checked_mul(SNAPSHOT_ENTRY_LIMIT_BYTES)
            .and_then(|bytes| bytes.checked_add(SNAPSHOT_BASE_LIMIT_BYTES))
            .expect("validated replay-ledger capacity")
    }
    fn decode_limits(self) -> DecodeLimits {
        let max_snapshot_bytes = self.max_snapshot_bytes();
        DecodeLimits::new(
            REPLAY_LEDGER_MAX_ENTRIES_V1,
            max_snapshot_bytes,
            REPLAY_LEDGER_MAX_ENTRIES_V1.saturating_add(8),
            max_snapshot_bytes.saturating_mul(2),
            SNAPSHOT_DECODE_MAX_NESTING_DEPTH_V1,
        )
    }
}
/// Result of attempting to consume a replay-protected identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplayInsertStatus {
    /// The identifier was recorded durably.
    Accepted,
    /// An unexpired record already exists for the identifier.
    Duplicate,
    /// The credential expired before it could be consumed.
    Expired,
    /// The credential lifetime exceeds the ledger policy.
    TtlExceeded,
    /// No slot is available. Preflight also reports zero available slots after
    /// the handle has lost exclusive custody.
    Capacity,
}
/// Errors surfaced by durable replay-ledger operations.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ReplayLedgerError {
    /// Ledger capacity cannot be zero.
    #[error("replay ledger capacity must be greater than zero")]
    CapacityZero,
    /// Ledger capacity exceeds the first-release hard ceiling.
    #[error("replay ledger capacity {requested} exceeds first-release limit {limit}")]
    CapacityTooLarge {
        /// Requested entry count.
        requested: usize,
        /// First-release entry ceiling.
        limit: usize,
    },
    /// Credential lifetime bound cannot be zero.
    #[error("replay ledger max_ttl_ms must be greater than zero")]
    TtlZero,
    /// Capacity cannot be represented as a bounded snapshot size.
    #[error("replay ledger capacity is too large for this platform")]
    CapacityOverflow,
    /// A bounded in-memory collection could not reserve its configured capacity.
    #[error("replay ledger allocation failed while reserving {entries} entries")]
    Allocation {
        /// Number of entries requested from the allocator.
        entries: usize,
    },
    /// The namespace must be explicit so ledgers cannot be substituted.
    #[error("replay ledger namespace must not be empty")]
    NamespaceEmpty,
    /// Namespace length cannot be encoded canonically on this platform.
    #[error("replay ledger namespace length exceeds u64")]
    NamespaceTooLong,
    /// Persistent ledger paths must identify a concrete file.
    #[error("replay ledger path must not be empty")]
    PathEmpty,
    /// Filesystem operation failed.
    #[error("replay ledger io error: {0}")]
    Io(String),
    /// Persisted bytes did not contain a valid, policy-compliant snapshot.
    #[error("replay ledger snapshot error: {0}")]
    Snapshot(String),
    /// Snapshot encoding failed.
    #[error("replay ledger encode error: {0}")]
    Encode(String),
}
#[derive(Clone, NoritoSerialize, NoritoDeserialize)]
#[norito(decode_from_slice)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_crypto::soranet::replay::ReplayLedgerSnapshotV1")]
struct ReplayLedgerSnapshotV1 {
    version: u8,
    namespace_digest: [u8; 32],
    high_watermark_ms: u64,
    entries: Vec<ReplayLedgerSnapshotEntryV1>,
}
#[derive(Clone, NoritoSerialize, NoritoDeserialize, norito::NoritoSchema)]
#[norito_schema(name = "iroha_crypto::soranet::replay::ReplayLedgerSnapshotEntryV1")]
struct ReplayLedgerSnapshotEntryV1 {
    id: [u8; 32],
    expires_at_ms: u64,
}
/// Persistent set of consumed credential identifiers with exact millisecond expiry.
pub struct PersistentReplayLedger {
    limits: ReplayLedgerLimits,
    namespace_digest: [u8; 32],
    high_watermark_ms: u64,
    records: HashMap<[u8; 32], u64>,
    dirty: bool,
    ledger_lock: Option<ExclusiveLedgerLock>,
}
impl fmt::Debug for PersistentReplayLedger {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PersistentReplayLedger")
            .field("capacity", &self.capacity())
            .field("records", &self.records.len())
            .finish_non_exhaustive()
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum OpenMode {
    CreateNew,
    Existing,
    LoadOrCreate,
}

impl PersistentReplayLedger {
    /// Create an in-memory ledger for tests or non-persistent tooling.
    ///
    /// # Errors
    ///
    /// Returns [`ReplayLedgerError`] if the namespace or limits are invalid.
    #[cfg(test)]
    fn in_memory(namespace: &[u8], limits: ReplayLedgerLimits) -> Result<Self, ReplayLedgerError> {
        Ok(Self {
            limits: ReplayLedgerLimits::new(limits.max_entries, limits.max_ttl_ms)?,
            namespace_digest: namespace_digest(namespace)?,
            high_watermark_ms: 0,
            records: HashMap::new(),
            dirty: false,
            ledger_lock: None,
        })
    }
    /// Load or create a durable replay ledger at `path`.
    ///
    /// A fresh ledger is materialized immediately, proving that replay state is writable before
    /// the caller begins accepting credentials. A surviving enrollment marker in the sidecar
    /// forbids recreating a missing snapshot. Existing ledgers are bound to `namespace`; a file
    /// copied from another credential class is rejected. `path` must be absolute and its parent
    /// chain must be custodied by the process owner or root; snapshots and sidecar locks are
    /// owner-private. Unix enforces owner/mode custody and Windows retains protected NTFS originals.
    ///
    /// # Errors
    ///
    /// Returns [`ReplayLedgerError`] if the path, namespace, bounds, lock,
    /// persisted snapshot, or initial durability check is invalid.
    pub fn load(
        path: impl Into<PathBuf>,
        namespace: &[u8],
        limits: ReplayLedgerLimits,
        now_ms: u64,
    ) -> Result<Self, ReplayLedgerError> {
        Self::open(
            path.into(),
            namespace,
            limits,
            now_ms,
            OpenMode::LoadOrCreate,
        )
    }

    /// Enroll a fresh ledger, refusing to overwrite an existing snapshot.
    ///
    /// # Errors
    /// Refuses an occupied path and all custody, namespace, resource and
    /// durability failures described by [`Self::load`].
    pub fn create_new(
        path: impl Into<PathBuf>,
        namespace: &[u8],
        limits: ReplayLedgerLimits,
        now_ms: u64,
    ) -> Result<Self, ReplayLedgerError> {
        Self::open(path.into(), namespace, limits, now_ms, OpenMode::CreateNew)
    }

    /// Reopen an enrolled ledger. Check mandatory snapshot presence under
    /// the same exclusive lock used to validate and retain the ledger.
    ///
    /// # Errors
    /// Refuses missing snapshots and all failures described by [`Self::load`].
    pub fn open_existing(
        path: impl Into<PathBuf>,
        namespace: &[u8],
        limits: ReplayLedgerLimits,
        now_ms: u64,
    ) -> Result<Self, ReplayLedgerError> {
        Self::open(path.into(), namespace, limits, now_ms, OpenMode::Existing)
    }

    fn open(
        path: PathBuf,
        namespace: &[u8],
        limits: ReplayLedgerLimits,
        now_ms: u64,
        mode: OpenMode,
    ) -> Result<Self, ReplayLedgerError> {
        let limits = ReplayLedgerLimits::new(limits.max_entries, limits.max_ttl_ms)?;
        if path.as_os_str().is_empty() {
            return Err(ReplayLedgerError::PathEmpty);
        }
        let namespace_digest = namespace_digest(namespace)?;
        let ledger_lock = ExclusiveLedgerLock::acquire(&path)
            .map_err(|error| ReplayLedgerError::Io(error.to_string()))?;
        let mut ledger = Self {
            limits,
            namespace_digest,
            high_watermark_ms: now_ms,
            records: HashMap::new(),
            dirty: true,
            ledger_lock: Some(ledger_lock),
        };
        ledger.load_from_disk(now_ms, mode)?;
        Ok(ledger)
    }
    fn require_owned(&mut self) -> Result<(), ReplayLedgerError> {
        if let Some(lock) = &mut self.ledger_lock {
            lock.require_owned().map_err(|error| io_error(&error))?;
        }
        Ok(())
    }
    /// Atomically consume `id` until `expires_at_ms`.
    ///
    /// Accepted records are flushed before this method returns. Active records
    /// are never evicted; capacity exhaustion therefore fails closed.
    ///
    /// # Errors
    ///
    /// Returns [`ReplayLedgerError`] when custody fails or the durable snapshot
    /// cannot be updated. An ordinary failed write retains the in-memory record.
    /// Losing the named lock or snapshot permanently disables consumption on this handle.
    pub fn insert(
        &mut self,
        id: [u8; 32],
        expires_at_ms: u64,
        now_ms: u64,
    ) -> Result<ReplayInsertStatus, ReplayLedgerError> {
        self.require_owned()?;
        let effective_now_ms = self.observe_now(now_ms);
        if expires_at_ms <= effective_now_ms {
            if self.dirty {
                self.persist()?;
            }
            return Ok(ReplayInsertStatus::Expired);
        }
        if expires_at_ms.saturating_sub(effective_now_ms) > self.limits.max_ttl_ms {
            if self.dirty {
                self.persist()?;
            }
            return Ok(ReplayInsertStatus::TtlExceeded);
        }
        if self.contains_active(&id, effective_now_ms) {
            if self.dirty {
                self.persist()?;
            }
            return Ok(ReplayInsertStatus::Duplicate);
        }
        if self.active_len(effective_now_ms) >= self.limits.max_entries {
            if self.dirty {
                self.persist()?;
            }
            return Ok(ReplayInsertStatus::Capacity);
        }
        self.prune_expired_in_memory(effective_now_ms);
        if self.records.try_reserve(1).is_err() {
            if self.dirty {
                self.persist()?;
            }
            return Err(ReplayLedgerError::Allocation { entries: 1 });
        }
        let replaced = self.records.insert(id, expires_at_ms);
        debug_assert!(replaced.is_none());
        self.dirty = true;
        self.persist()?;
        Ok(ReplayInsertStatus::Accepted)
    }
    /// Check whether an identifier is eligible for an in-process reservation
    /// without consuming or persisting it.
    ///
    /// This is intended for callers that install their own bounded pending set
    /// before expensive work and later call [`Self::insert`] only at the
    /// durable commit point. `Accepted` means eligible, not consumed. This check
    /// performs no I/O. [`Self::insert`] revalidates both retained files on disk.
    #[must_use]
    pub fn preflight(&self, id: &[u8; 32], expires_at_ms: u64, now_ms: u64) -> ReplayInsertStatus {
        if self
            .ledger_lock
            .as_ref()
            .is_some_and(ExclusiveLedgerLock::is_poisoned)
        {
            return ReplayInsertStatus::Capacity;
        }
        let effective_now_ms = self.effective_now(now_ms);
        if expires_at_ms <= effective_now_ms {
            return ReplayInsertStatus::Expired;
        }
        if expires_at_ms.saturating_sub(effective_now_ms) > self.limits.max_ttl_ms {
            return ReplayInsertStatus::TtlExceeded;
        }
        if self.contains_active(id, effective_now_ms) {
            return ReplayInsertStatus::Duplicate;
        }
        if self.active_len(effective_now_ms) >= self.limits.max_entries {
            return ReplayInsertStatus::Capacity;
        }
        ReplayInsertStatus::Accepted
    }

    /// Number of durable records active at the monotonic effective timestamp.
    #[must_use]
    pub fn active_len_at(&self, now_ms: u64) -> usize {
        self.active_len(now_ms)
    }

    /// How far the latest time that this ledger has seen lies ahead of `now_ms`, in milliseconds.
    ///
    /// The ledger never goes back in time, because it may have forgotten what expired until then. It
    /// therefore refuses everything that expires before that time.
    #[must_use]
    pub const fn clock_lead_ms(&self, now_ms: u64) -> u64 {
        self.high_watermark_ms.saturating_sub(now_ms)
    }

    /// Configured maximum number of active records.
    #[must_use]
    pub const fn capacity(&self) -> usize {
        self.limits.max_entries
    }
    fn contains_active(&self, id: &[u8; 32], now_ms: u64) -> bool {
        let effective_now_ms = self.effective_now(now_ms);
        self.records
            .get(id)
            .is_some_and(|expires_at_ms| *expires_at_ms > effective_now_ms)
    }
    fn active_len(&self, now_ms: u64) -> usize {
        let effective_now_ms = self.effective_now(now_ms);
        self.records
            .values()
            .filter(|expires_at_ms| **expires_at_ms > effective_now_ms)
            .count()
    }
    /// Remove expired records and persist the compacted snapshot.
    ///
    /// # Errors
    ///
    /// Returns [`ReplayLedgerError`] on lost custody or failed persistence.
    pub fn purge_expired(&mut self, now_ms: u64) -> Result<usize, ReplayLedgerError> {
        self.require_owned()?;
        let before = self.records.len();
        let effective_now_ms = self.observe_now(now_ms);
        self.prune_expired_in_memory(effective_now_ms);
        let removed = before.saturating_sub(self.records.len());
        if self.dirty {
            self.persist()?;
        }
        Ok(removed)
    }
    fn load_from_disk(&mut self, now_ms: u64, mode: OpenMode) -> Result<(), ReplayLedgerError> {
        let ledger_lock = self
            .ledger_lock
            .as_ref()
            .expect("persistent ledger has a lock");
        let max_snapshot_bytes = self.limits.max_snapshot_bytes();
        let Some(bytes) = read_optional_bounded_regular_file(
            ledger_lock.custody(),
            max_snapshot_bytes,
            "replay ledger snapshot",
        )
        .map_err(|error| ReplayLedgerError::Snapshot(error.to_string()))?
        else {
            if mode == OpenMode::Existing {
                return Err(ReplayLedgerError::Snapshot(
                    "required snapshot is missing".to_owned(),
                ));
            }
            return self.persist();
        };
        if mode == OpenMode::CreateNew {
            return Err(ReplayLedgerError::Snapshot(
                "ledger already exists".to_owned(),
            ));
        }
        if bytes.is_empty() {
            return Err(ReplayLedgerError::Snapshot("snapshot is empty".to_owned()));
        }
        let snapshot: ReplayLedgerSnapshotV1 =
            decode_canonical_with_limits(&bytes, self.limits.decode_limits())
                .map_err(|error| ReplayLedgerError::Snapshot(error.to_string()))?;
        drop(bytes);
        if snapshot.version != SNAPSHOT_VERSION_V1 {
            let version = snapshot.version;
            return Err(ReplayLedgerError::Snapshot(format!(
                "unsupported snapshot version {version}"
            )));
        }
        if snapshot.namespace_digest != self.namespace_digest {
            return Err(ReplayLedgerError::Snapshot(
                "namespace digest does not match configured credential class".to_owned(),
            ));
        }
        if snapshot
            .entries
            .windows(2)
            .any(|pair| replay_entry_order(&pair[0], &pair[1]) != std::cmp::Ordering::Less)
        {
            return Err(ReplayLedgerError::Snapshot(
                "snapshot entries are not in strict canonical order".to_owned(),
            ));
        }
        if snapshot.entries.len() > self.limits.max_entries {
            return Err(ReplayLedgerError::Snapshot(
                "snapshot exceeds configured capacity".to_owned(),
            ));
        }
        self.high_watermark_ms = self.high_watermark_ms.max(snapshot.high_watermark_ms);
        let effective_now_ms = self.observe_now(now_ms);
        self.records
            .try_reserve(snapshot.entries.len())
            .map_err(|_| ReplayLedgerError::Allocation {
                entries: snapshot.entries.len(),
            })?;
        for entry in snapshot.entries {
            if self.records.insert(entry.id, entry.expires_at_ms).is_some() {
                return Err(ReplayLedgerError::Snapshot(
                    "snapshot contains a duplicate identifier".to_owned(),
                ));
            }
            if entry.expires_at_ms <= effective_now_ms {
                continue;
            }
            if entry.expires_at_ms.saturating_sub(effective_now_ms) > self.limits.max_ttl_ms {
                let max_ttl_ms = self.limits.max_ttl_ms;
                return Err(ReplayLedgerError::Snapshot(format!(
                    "active record expiry exceeds max_ttl_ms {max_ttl_ms}"
                )));
            }
        }
        self.prune_expired_in_memory(effective_now_ms);
        self.persist()
    }
    fn prune_expired_in_memory(&mut self, now_ms: u64) {
        let previous_len = self.records.len();
        self.records
            .retain(|_, expires_at_ms| *expires_at_ms > now_ms);
        self.dirty |= self.records.len() != previous_len;
    }
    fn effective_now(&self, now_ms: u64) -> u64 {
        self.high_watermark_ms.max(now_ms)
    }
    fn observe_now(&mut self, now_ms: u64) -> u64 {
        if now_ms > self.high_watermark_ms {
            self.high_watermark_ms = now_ms;
            self.dirty = true;
        }
        self.high_watermark_ms
    }
    fn persist(&mut self) -> Result<(), ReplayLedgerError> {
        let Some(ledger_lock) = &mut self.ledger_lock else {
            self.dirty = false;
            return Ok(());
        };
        let mut entries = Vec::new();
        entries.try_reserve_exact(self.records.len()).map_err(|_| {
            ReplayLedgerError::Allocation {
                entries: self.records.len(),
            }
        })?;
        entries.extend(self.records.iter().map(|(id, expires_at_ms)| {
            ReplayLedgerSnapshotEntryV1 {
                id: *id,
                expires_at_ms: *expires_at_ms,
            }
        }));
        entries.sort_by(replay_entry_order);
        let snapshot = ReplayLedgerSnapshotV1 {
            version: SNAPSHOT_VERSION_V1,
            namespace_digest: self.namespace_digest,
            high_watermark_ms: self.high_watermark_ms,
            entries,
        };
        let temporary = create_temporary_direct_regular_file(
            ledger_lock.custody(),
            "temporary replay ledger snapshot",
        )
        .map_err(|error| io_error(&error))?;
        let mut bounded = BoundedWriter::new(
            temporary,
            self.limits.max_snapshot_bytes(),
            "replay ledger snapshot",
        );
        norito::core::write_canonical_to_writer(&snapshot, &mut bounded)
            .map_err(|error| ReplayLedgerError::Encode(error.to_string()))?;
        let temporary = bounded.into_inner();
        temporary
            .as_file()
            .sync_all()
            .map_err(|error| io_error(&error))?;
        ledger_lock
            .publish(temporary, "replay ledger snapshot")
            .map_err(|error| io_error(&error))?;
        self.dirty = false;
        Ok(())
    }
}
fn namespace_digest(namespace: &[u8]) -> Result<[u8; 32], ReplayLedgerError> {
    if namespace.is_empty() {
        return Err(ReplayLedgerError::NamespaceEmpty);
    }
    let namespace_len =
        u64::try_from(namespace.len()).map_err(|_| ReplayLedgerError::NamespaceTooLong)?;
    let mut hasher = blake3::Hasher::new();
    hasher.update(NAMESPACE_DOMAIN_V1);
    hasher.update(&namespace_len.to_be_bytes());
    hasher.update(namespace);
    Ok(*hasher.finalize().as_bytes())
}
fn replay_entry_order(
    left: &ReplayLedgerSnapshotEntryV1,
    right: &ReplayLedgerSnapshotEntryV1,
) -> std::cmp::Ordering {
    left.expires_at_ms
        .cmp(&right.expires_at_ms)
        .then_with(|| left.id.cmp(&right.id))
}
fn io_error(error: &io::Error) -> ReplayLedgerError {
    ReplayLedgerError::Io(error.to_string())
}
#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;
    const NAMESPACE: &[u8] = b"test.soranet.replay-ledger.v1";
    fn limits(capacity: usize) -> ReplayLedgerLimits {
        ReplayLedgerLimits::new(capacity, 1_000).expect("valid limits")
    }
    use crate::soranet::snapshot_file::write_private_test_file;
    fn persisted_high_watermark(path: &std::path::Path, limits: ReplayLedgerLimits) -> u64 {
        let bytes = fs::read(path).expect("read replay snapshot");
        let snapshot: ReplayLedgerSnapshotV1 =
            decode_canonical_with_limits(&bytes, limits.decode_limits())
                .expect("decode replay snapshot");
        snapshot.high_watermark_ms
    }
    #[test]
    fn limits_and_namespace_reject_zero_or_excessive_bounds() {
        assert_eq!(
            ReplayLedgerLimits::new(0, 1).expect_err("zero capacity"),
            ReplayLedgerError::CapacityZero
        );
        assert_eq!(
            ReplayLedgerLimits::new(1, 0).expect_err("zero ttl"),
            ReplayLedgerError::TtlZero
        );
        assert_eq!(
            ReplayLedgerLimits::new(REPLAY_LEDGER_MAX_ENTRIES_V1, 1)
                .expect("exact first-release capacity"),
            ReplayLedgerLimits {
                max_entries: REPLAY_LEDGER_MAX_ENTRIES_V1,
                max_ttl_ms: 1,
            }
        );
        assert_eq!(
            ReplayLedgerLimits::new(REPLAY_LEDGER_MAX_ENTRIES_V1 + 1, 1)
                .expect_err("capacity above first-release limit"),
            ReplayLedgerError::CapacityTooLarge {
                requested: REPLAY_LEDGER_MAX_ENTRIES_V1 + 1,
                limit: REPLAY_LEDGER_MAX_ENTRIES_V1,
            }
        );
        assert_eq!(
            PersistentReplayLedger::in_memory(b"", limits(1)).expect_err("empty namespace"),
            ReplayLedgerError::NamespaceEmpty
        );
        assert_eq!(
            PersistentReplayLedger::load(PathBuf::new(), NAMESPACE, limits(1), 0)
                .expect_err("empty path"),
            ReplayLedgerError::PathEmpty
        );
    }
    #[test]
    fn insert_enforces_exact_expiry_ttl_duplicates_and_capacity() {
        let mut ledger = PersistentReplayLedger::in_memory(NAMESPACE, limits(1)).expect("ledger");
        let first = [0x11; 32];
        let second = [0x22; 32];
        assert_eq!(
            ledger.insert(first, 100, 100).expect("expired status"),
            ReplayInsertStatus::Expired
        );
        assert_eq!(
            ledger.insert(first, 1_101, 100).expect("ttl status"),
            ReplayInsertStatus::TtlExceeded
        );
        assert_eq!(
            ledger.insert(first, 1_100, 100).expect("accepted"),
            ReplayInsertStatus::Accepted
        );
        assert!(ledger.contains_active(&first, 1_099));
        assert!(!ledger.contains_active(&first, 1_100));
        assert_eq!(ledger.active_len(1_099), 1);
        assert_eq!(ledger.active_len(1_100), 0);
        assert_eq!(
            ledger.insert(first, 1_100, 101).expect("duplicate"),
            ReplayInsertStatus::Duplicate
        );
        assert_eq!(
            ledger.insert(second, 1_100, 101).expect("capacity"),
            ReplayInsertStatus::Capacity
        );
        assert_eq!(ledger.purge_expired(1_100).expect("purge"), 1);
        assert_eq!(
            ledger.insert(second, 2_100, 1_100).expect("reclaimed slot"),
            ReplayInsertStatus::Accepted
        );
    }
    #[test]
    fn preflight_is_non_consuming_and_reflects_durable_state() {
        let mut ledger = PersistentReplayLedger::in_memory(NAMESPACE, limits(2)).expect("ledger");
        let first = [0xA1; 32];
        let second = [0xA2; 32];
        assert_eq!(
            ledger.preflight(&first, 500, 100),
            ReplayInsertStatus::Accepted
        );
        assert_eq!(
            ledger.preflight(&first, 500, 100),
            ReplayInsertStatus::Accepted,
            "preflight must not consume the identifier"
        );
        assert_eq!(ledger.capacity(), 2);
        assert_eq!(ledger.active_len_at(100), 0);
        assert_eq!(
            ledger.insert(first, 500, 100).expect("consume first"),
            ReplayInsertStatus::Accepted
        );
        assert_eq!(
            ledger.preflight(&first, 500, 100),
            ReplayInsertStatus::Duplicate
        );
        assert_eq!(
            ledger.preflight(&second, 100, 100),
            ReplayInsertStatus::Expired
        );
        assert_eq!(
            ledger.preflight(&second, 1_101, 100),
            ReplayInsertStatus::TtlExceeded
        );
    }
    #[test]
    fn strict_enrollment_never_resets_missing_or_occupied_ledgers() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("read-tickets.norito");
        let create = || PersistentReplayLedger::create_new(&path, NAMESPACE, limits(4), 10);
        let resume = || PersistentReplayLedger::open_existing(&path, NAMESPACE, limits(4), 20);
        assert!(resume().is_err());
        assert!(!path.exists());
        let mut ledger = create().unwrap();
        assert_eq!(
            ledger.insert([3; 32], 500, 10).unwrap(),
            ReplayInsertStatus::Accepted
        );
        assert!(resume().is_err());
        drop(ledger);
        let saved = fs::read(&path).unwrap();
        assert!(create().is_err());
        assert_eq!(fs::read(&path).unwrap(), saved);
        assert_eq!(
            resume().unwrap().preflight(&[3; 32], 500, 20),
            ReplayInsertStatus::Duplicate
        );
        fs::remove_file(&path).unwrap();
        assert!(resume().is_err());
        assert!(create().is_err());
        assert!(PersistentReplayLedger::load(&path, NAMESPACE, limits(4), 20).is_err());
        assert!(!path.exists());
    }
    #[test]
    fn durable_ledger_rejects_replay_after_restart() {
        let directory = tempdir().expect("temporary directory");
        let path = directory.path().join("helper-replays.norito");
        let id = [0x33; 32];
        {
            let mut ledger =
                PersistentReplayLedger::load(&path, NAMESPACE, limits(4), 10).expect("load");
            assert_eq!(
                ledger.insert(id, 500, 10).expect("persist consumption"),
                ReplayInsertStatus::Accepted
            );
        }
        let mut reloaded =
            PersistentReplayLedger::load(&path, NAMESPACE, limits(4), 20).expect("reload");
        assert_eq!(
            reloaded.insert(id, 500, 20).expect("replay status"),
            ReplayInsertStatus::Duplicate
        );
    }
    #[test]
    fn a_full_ledger_can_be_reopened() {
        fn id(index: usize) -> [u8; 32] {
            *blake3::hash(&index.to_be_bytes()).as_bytes()
        }
        let directory = tempdir().expect("temporary directory");
        for capacity in [1, 100, REPLAY_LEDGER_MAX_ENTRIES_V1] {
            let path = directory.path().join(format!("full-{capacity}.norito"));
            let mut ledger =
                PersistentReplayLedger::load(&path, NAMESPACE, limits(capacity), 10).expect("load");
            // One write for each entry would take minutes. The last one writes them all.
            ledger
                .records
                .extend((1..capacity).map(|index| (id(index), 500)));
            assert_eq!(
                ledger.insert(id(0), 500, 10).expect("last free place"),
                ReplayInsertStatus::Accepted
            );
            drop(ledger);
            let mut reopened = PersistentReplayLedger::load(&path, NAMESPACE, limits(capacity), 20)
                .unwrap_or_else(|error| panic!("reopen {capacity} entries: {error}"));
            assert_eq!(reopened.active_len_at(20), capacity);
            for index in [0, capacity - 1] {
                assert_eq!(
                    reopened.insert(id(index), 500, 20).expect("replay status"),
                    ReplayInsertStatus::Duplicate
                );
            }
            assert_eq!(
                reopened.insert(id(capacity), 500, 20).expect("no place"),
                ReplayInsertStatus::Capacity
            );
        }
    }
    #[test]
    fn durable_high_watermark_prevents_clock_rollback_replay() {
        let directory = tempdir().expect("temporary directory");
        let path = directory.path().join("clock-rollback.norito");
        let id = [0x44; 32];
        {
            let mut ledger =
                PersistentReplayLedger::load(&path, NAMESPACE, limits(4), 100).expect("load");
            assert_eq!(
                ledger.insert(id, 500, 100).expect("consume ticket"),
                ReplayInsertStatus::Accepted
            );
            assert_eq!(ledger.purge_expired(500).expect("prune expired"), 1);
            assert_eq!(
                ledger.insert(id, 500, 400).expect("rollback status"),
                ReplayInsertStatus::Expired,
                "a regressed wall clock must not reopen the consumed ticket"
            );
        }
        let mut reloaded =
            PersistentReplayLedger::load(&path, NAMESPACE, limits(4), 400).expect("reload");
        assert_eq!(
            reloaded
                .insert(id, 500, 400)
                .expect("restart rollback status"),
            ReplayInsertStatus::Expired,
            "the persisted high-water mark must survive restart"
        );
    }
    #[test]
    fn rejected_inserts_durably_advance_clock_high_watermark() {
        let directory = tempdir().expect("temporary directory");
        let path = directory.path().join("rejected-clock-high-water.norito");
        let ledger_limits = limits(1);
        let mut ledger =
            PersistentReplayLedger::load(&path, NAMESPACE, ledger_limits, 100).expect("load");
        assert_eq!(
            ledger.insert([0x11; 32], 200, 200).expect("expired"),
            ReplayInsertStatus::Expired
        );
        assert_eq!(persisted_high_watermark(&path, ledger_limits), 200);
        assert_eq!(
            ledger.insert([0x22; 32], 1_301, 300).expect("ttl exceeded"),
            ReplayInsertStatus::TtlExceeded
        );
        assert_eq!(persisted_high_watermark(&path, ledger_limits), 300);
        assert_eq!(
            ledger.insert([0x33; 32], 900, 400).expect("accepted"),
            ReplayInsertStatus::Accepted
        );
        assert_eq!(
            ledger.insert([0x33; 32], 900, 500).expect("duplicate"),
            ReplayInsertStatus::Duplicate
        );
        assert_eq!(persisted_high_watermark(&path, ledger_limits), 500);
        assert_eq!(
            ledger.insert([0x44; 32], 900, 600).expect("capacity"),
            ReplayInsertStatus::Capacity
        );
        assert_eq!(persisted_high_watermark(&path, ledger_limits), 600);
        drop(ledger);

        let mut reloaded =
            PersistentReplayLedger::load(&path, NAMESPACE, ledger_limits, 450).expect("reload");
        assert_eq!(
            reloaded
                .insert([0x55; 32], 550, 450)
                .expect("rollback insert"),
            ReplayInsertStatus::Expired,
            "the last rejected decision must survive restart and clock rollback"
        );
    }
    #[test]
    fn dirty_snapshot_is_retried_after_failed_write() {
        let directory = tempdir().expect("temporary directory");
        let path = directory.path().join("dirty-retry.norito");
        let ledger_limits = limits(4);
        let mut ledger =
            PersistentReplayLedger::load(&path, NAMESPACE, ledger_limits, 100).expect("load");
        let blocker = fs::File::open(&path).expect("open original snapshot");
        blocker.try_lock().expect("block publication before rename");
        let error = ledger
            .insert([0xA5; 32], 500, 100)
            .expect_err("the first snapshot write must fail");
        assert!(matches!(error, ReplayLedgerError::Io(_)));
        drop(blocker);

        assert_eq!(
            ledger
                .insert([0xA5; 32], 500, 100)
                .expect("duplicate decision must retry the dirty snapshot"),
            ReplayInsertStatus::Duplicate
        );
        drop(ledger);

        let mut reloaded =
            PersistentReplayLedger::load(&path, NAMESPACE, ledger_limits, 100).expect("reload");
        assert_eq!(
            reloaded
                .insert([0xA5; 32], 500, 100)
                .expect("failed-write replay record must survive restart after retry"),
            ReplayInsertStatus::Duplicate
        );
    }
    #[test]
    fn durable_ledger_fails_closed_on_corruption_or_namespace_substitution() {
        let directory = tempdir().expect("temporary directory");
        let corrupt_path = directory.path().join("corrupt.norito");
        write_private_test_file(&corrupt_path, &[0xFF, 0x00, 0xAA]);
        assert!(matches!(
            PersistentReplayLedger::load(&corrupt_path, NAMESPACE, limits(4), 10),
            Err(ReplayLedgerError::Snapshot(_))
        ));
        let noncanonical_order_path = directory.path().join("noncanonical-order.norito");
        let noncanonical_order_snapshot = ReplayLedgerSnapshotV1 {
            version: SNAPSHOT_VERSION_V1,
            namespace_digest: namespace_digest(NAMESPACE).expect("namespace digest"),
            high_watermark_ms: 10,
            entries: vec![
                ReplayLedgerSnapshotEntryV1 {
                    id: [0x02; 32],
                    expires_at_ms: 30,
                },
                ReplayLedgerSnapshotEntryV1 {
                    id: [0x01; 32],
                    expires_at_ms: 20,
                },
            ],
        };
        write_private_test_file(
            &noncanonical_order_path,
            &encode_canonical(&noncanonical_order_snapshot).expect("encode unsorted snapshot"),
        );
        assert!(matches!(
            PersistentReplayLedger::load(&noncanonical_order_path, NAMESPACE, limits(4), 10),
            Err(ReplayLedgerError::Snapshot(message)) if message.contains("canonical order")
        ));
        let substituted_path = directory.path().join("substituted.norito");
        drop(
            PersistentReplayLedger::load(&substituted_path, NAMESPACE, limits(4), 10)
                .expect("create ledger"),
        );
        assert!(matches!(
            PersistentReplayLedger::load(
                &substituted_path,
                b"different.credential.class",
                limits(4),
                10,
            ),
            Err(ReplayLedgerError::Snapshot(message)) if message.contains("namespace")
        ));
    }
    #[test]
    fn durable_ledger_rejects_over_ttl_or_over_capacity_snapshots() {
        let directory = tempdir().expect("temporary directory");
        let namespace_digest = namespace_digest(NAMESPACE).expect("namespace digest");
        let over_ttl_path = directory.path().join("over-ttl.norito");
        let over_ttl = ReplayLedgerSnapshotV1 {
            version: SNAPSHOT_VERSION_V1,
            namespace_digest,
            high_watermark_ms: 10,
            entries: vec![ReplayLedgerSnapshotEntryV1 {
                id: [0x01; 32],
                expires_at_ms: 1_011,
            }],
        };
        write_private_test_file(
            &over_ttl_path,
            &encode_canonical(&over_ttl).expect("encode over-TTL snapshot"),
        );
        assert!(matches!(
            PersistentReplayLedger::load(&over_ttl_path, NAMESPACE, limits(4), 10),
            Err(ReplayLedgerError::Snapshot(message)) if message.contains("max_ttl_ms")
        ));
        let over_capacity_path = directory.path().join("over-capacity.norito");
        let over_capacity = ReplayLedgerSnapshotV1 {
            version: SNAPSHOT_VERSION_V1,
            namespace_digest,
            high_watermark_ms: 10,
            entries: vec![
                ReplayLedgerSnapshotEntryV1 {
                    id: [0x01; 32],
                    expires_at_ms: 20,
                },
                ReplayLedgerSnapshotEntryV1 {
                    id: [0x02; 32],
                    expires_at_ms: 30,
                },
            ],
        };
        write_private_test_file(
            &over_capacity_path,
            &encode_canonical(&over_capacity).expect("encode over-capacity snapshot"),
        );
        assert!(matches!(
            PersistentReplayLedger::load(&over_capacity_path, NAMESPACE, limits(1), 10),
            Err(ReplayLedgerError::Snapshot(message)) if message.contains("capacity")
        ));
    }
    #[test]
    fn durable_ledger_excludes_concurrent_owners() {
        let directory = tempdir().expect("temporary directory");
        let path = directory.path().join("locked.norito");
        let first =
            PersistentReplayLedger::load(&path, NAMESPACE, limits(4), 10).expect("first owner");
        let error = PersistentReplayLedger::load(&path, NAMESPACE, limits(4), 10)
            .expect_err("second owner must fail");
        assert!(matches!(error, ReplayLedgerError::Io(_)));
        drop(first);
        PersistentReplayLedger::load(&path, NAMESPACE, limits(4), 10)
            .expect("lock released on drop");
    }

    #[cfg(unix)]
    #[test]
    fn sleeping_writer_cannot_erase_consumption_after_sidecar_round_trip() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("tickets.nrt");
        let sidecar = directory.path().join("tickets.nrt.lock");
        let saved = directory.path().join("saved.lock");
        let mut sleeping =
            PersistentReplayLedger::create_new(&path, NAMESPACE, limits(4), 10).unwrap();
        fs::rename(&sidecar, &saved).unwrap();
        let mut current =
            PersistentReplayLedger::open_existing(&path, NAMESPACE, limits(4), 10).unwrap();
        let spent = [7; 32];
        assert_eq!(
            current.insert(spent, 500, 10).unwrap(),
            ReplayInsertStatus::Accepted
        );
        drop(current);
        let committed = fs::read(&path).unwrap();
        fs::rename(saved, sidecar).unwrap();

        // The sleeping owner never observed the sidecar change. The retained
        // predecessor must independently block a second spend before mutation.
        assert!(matches!(
            sleeping.insert(spent, 500, 10),
            Err(ReplayLedgerError::Io(_))
        ));
        assert!(sleeping.records.is_empty());
        assert_eq!(
            sleeping.preflight(&spent, 500, 10),
            ReplayInsertStatus::Capacity
        );
        assert!(sleeping.purge_expired(600).is_err());
        assert_eq!(fs::read(&path).unwrap(), committed);
        drop(sleeping);
        let mut recovered =
            PersistentReplayLedger::open_existing(&path, NAMESPACE, limits(4), 10).unwrap();
        assert_eq!(
            recovered.insert(spent, 500, 10).unwrap(),
            ReplayInsertStatus::Duplicate
        );
    }

    #[cfg(unix)]
    #[test]
    fn replaced_lock_permanently_refuses_consumption_and_pruning() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("tickets.nrt");
        let sidecar = directory.path().join("tickets.nrt.lock");
        let saved = directory.path().join("saved.lock");
        let mut stale =
            PersistentReplayLedger::create_new(&path, NAMESPACE, limits(4), 10).unwrap();
        fs::rename(&sidecar, &saved).unwrap();
        let mut current =
            PersistentReplayLedger::open_existing(&path, NAMESPACE, limits(4), 20).unwrap();
        assert_eq!(
            current.insert([7; 32], 500, 20).unwrap(),
            ReplayInsertStatus::Accepted
        );
        let committed = fs::read(&path).unwrap();
        assert!(matches!(
            stale.insert([8; 32], 500, 30),
            Err(ReplayLedgerError::Io(_))
        ));
        assert_eq!(fs::read(&path).unwrap(), committed);
        drop(current);
        fs::rename(saved, sidecar).unwrap();

        assert_ne!(
            stale.preflight(&[7; 32], 500, 40),
            ReplayInsertStatus::Accepted
        );
        assert!(stale.insert([7; 32], 500, 40).is_err());
        assert!(stale.purge_expired(600).is_err());
        assert_eq!(fs::read(&path).unwrap(), committed);
        drop(stale);
        let mut recovered =
            PersistentReplayLedger::open_existing(&path, NAMESPACE, limits(4), 40).unwrap();
        assert_eq!(
            recovered.insert([7; 32], 500, 40).unwrap(),
            ReplayInsertStatus::Duplicate
        );
    }

    #[cfg(unix)]
    #[test]
    fn ledger_debug_only_reports_capacity_and_count() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("sensitive-operator-path.nrt");
        let mut ledger =
            PersistentReplayLedger::create_new(path, NAMESPACE, limits(4), 100).unwrap();
        ledger.insert([0xAB; 32], 1013, 101).unwrap();
        assert_eq!(
            format!("{ledger:?}"),
            "PersistentReplayLedger { capacity: 4, records: 1, .. }"
        );
        let pretty = format!("{ledger:#?}");
        assert!(!pretty.contains("sensitive-operator-path"));
        assert!(!pretty.contains("1013"));
        assert!(!pretty.contains("171"));
    }
}

#[cfg(test)]
mod captured_schema_tests;
