//! Disk-backed snapshot of `RBC` session summaries for operator endpoints.
//! Not consensus-critical. Each Sumeragi instance registers its own handle
//! so concurrent actors do not trample one another.

use core::sync::atomic::{AtomicU64, Ordering};
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use iroha_crypto::{Hash, HashOf};
use iroha_data_model::block::BlockHeader;
use iroha_logger::prelude::*;
use norito::codec::{Decode, Encode};
use norito::{decode_from_bytes, to_bytes};

use super::status::{DataspaceRbcSnapshot, LaneRbcSnapshot};
use crate::panic_hook;

/// Active store used by `Torii` endpoints and other global queries.
static ACTIVE_STORE: OnceLock<Mutex<Option<Arc<Store>>>> = OnceLock::new();

fn active_slot() -> &'static Mutex<Option<Arc<Store>>> {
    ACTIVE_STORE.get_or_init(|| Mutex::new(None))
}

#[derive(Default)]
struct Inner {
    map: BTreeMap<(HashOf<BlockHeader>, u64, u64), Entry>,
    recent_recovered: BTreeMap<(HashOf<BlockHeader>, u64, u64), Entry>,
    disk: Option<DiskStore>,
}

#[derive(Clone)]
struct Entry {
    summary: Summary,
    updated_at: SystemTime,
}

struct Store {
    inner: Mutex<Inner>,
    active_count: AtomicU64,
}

impl Default for Store {
    fn default() -> Self {
        Self {
            inner: Mutex::new(Inner::default()),
            active_count: AtomicU64::new(0),
        }
    }
}

impl Store {
    fn snapshot(&self) -> Vec<Summary> {
        let mut inner = self.inner.lock().expect("rbc status lock poisoned");
        prune_recent_recovered(&mut inner.recent_recovered, SystemTime::now());
        inner
            .map
            .values()
            .chain(inner.recent_recovered.values())
            .map(|entry| entry.summary.clone())
            .collect()
    }

    fn sessions_active(&self) -> u64 {
        self.active_count.load(Ordering::Relaxed)
    }

    fn recovered_snapshot_from_disk(&self) -> Vec<Summary> {
        let file = {
            let inner = self.inner.lock().expect("rbc status lock poisoned");
            inner.disk.as_ref().map(|disk| disk.file.clone())
        };
        file.map_or_else(Vec::new, |file| {
            read_entries_with_fallback(&file)
                .into_iter()
                .map(|stored| stored.summary)
                .filter(|summary| summary.recovered_from_disk)
                .collect()
        })
    }
}

/// Handle bound to a single Sumeragi instance.
#[derive(Clone, Default)]
pub struct Handle {
    store: Arc<Store>,
}

impl Handle {
    /// Create a fresh handle with in-memory state.
    pub fn new() -> Self {
        Self {
            store: Arc::new(Store::default()),
        }
    }

    /// Configure the disk-backed snapshot for this handle.
    /// Passing `None` disables persistence and clears existing state.
    pub fn configure(&self, config: Option<StoreConfig>) {
        let mut inner = self.store.inner.lock().expect("rbc status lock poisoned");
        inner.map.clear();
        inner.recent_recovered.clear();
        match config {
            Some(cfg) => match DiskStore::new(&cfg) {
                Ok(disk) => {
                    load_into_map(&disk, &mut inner.map);
                    if let Err(err) = disk.persist(&inner.map) {
                        warn!(?err, "failed to persist RBC session store during configure");
                    }
                    inner.disk = Some(disk);
                }
                Err(err) => {
                    warn!(
                        ?err,
                        "failed to initialise RBC session store; persistence disabled"
                    );
                    inner.disk = None;
                }
            },
            None => {
                inner.disk = None;
            }
        }
        self.store
            .active_count
            .store(inner.map.len() as u64, Ordering::Relaxed);
    }

    /// Update or insert a session summary.
    pub fn update(&self, summary: Summary, updated_at: SystemTime) {
        let mut inner = self.store.inner.lock().expect("rbc status lock poisoned");
        let key = (summary.block_hash, summary.height, summary.view);
        inner.recent_recovered.remove(&key);
        let mut persist_needed = true;
        if let Some(entry) = inner.map.get_mut(&key) {
            if entry.summary == summary {
                entry.updated_at = updated_at;
                persist_needed = false;
            } else {
                entry.summary = summary;
                entry.updated_at = updated_at;
            }
        } else {
            inner.map.insert(
                key,
                Entry {
                    summary,
                    updated_at,
                },
            );
        }
        let disk_config = inner
            .disk
            .as_ref()
            .map(|disk| (disk.file.clone(), disk.ttl, disk.capacity));
        if let Some((file, ttl, capacity)) = disk_config {
            let should_persist = persist_needed || ttl > Duration::ZERO || capacity > 0;
            let summary = inner
                .map
                .get(&key)
                .map(|entry| entry.summary.clone())
                .expect("summary should exist after update");
            if should_persist && summary_disk_snapshot_ready(&file, &summary) {
                enforce_map_limits(&mut inner.map, ttl, capacity);
                let disk = DiskStore {
                    file,
                    ttl,
                    capacity,
                };
                if let Err(err) = disk.persist(&inner.map) {
                    warn!(?err, "failed to persist RBC session store after update");
                }
            }
        }
        self.store
            .active_count
            .store(inner.map.len() as u64, Ordering::Relaxed);
    }

    /// Fetch the stored summary for `key` if present.
    pub fn get(&self, key: &(HashOf<BlockHeader>, u64, u64)) -> Option<Summary> {
        let mut inner = self.store.inner.lock().expect("rbc status lock poisoned");
        prune_recent_recovered(&mut inner.recent_recovered, SystemTime::now());
        inner
            .map
            .get(key)
            .or_else(|| inner.recent_recovered.get(key))
            .map(|entry| entry.summary.clone())
    }

    /// Return session keys whose summaries are older than `ttl`.
    pub(super) fn stale_keys(
        &self,
        ttl: Duration,
        now: SystemTime,
    ) -> Vec<(HashOf<BlockHeader>, u64, u64)> {
        if ttl == Duration::ZERO {
            return Vec::new();
        }
        let inner = self.store.inner.lock().expect("rbc status lock poisoned");
        inner
            .map
            .iter()
            .filter_map(|(key, entry)| {
                let age = now
                    .duration_since(entry.updated_at)
                    .unwrap_or(Duration::ZERO);
                (age > ttl).then_some(*key)
            })
            .collect()
    }

    /// Return the duration until the next session summary becomes stale.
    pub(super) fn next_stale_due(&self, ttl: Duration, now: SystemTime) -> Option<Duration> {
        if ttl == Duration::ZERO {
            return None;
        }
        let inner = self.store.inner.lock().expect("rbc status lock poisoned");
        let mut next_due: Option<Duration> = None;
        for entry in inner.map.values() {
            let age = now
                .duration_since(entry.updated_at)
                .unwrap_or(Duration::ZERO);
            let remaining = if age >= ttl {
                Duration::ZERO
            } else {
                ttl.saturating_sub(age)
            };
            if remaining == Duration::ZERO {
                return Some(Duration::ZERO);
            }
            next_due = Some(next_due.map_or(remaining, |prev| prev.min(remaining)));
        }
        next_due
    }

    /// Remove a session summary by key.
    pub fn remove(&self, key: &(HashOf<BlockHeader>, u64, u64)) {
        let mut inner = self.store.inner.lock().expect("rbc status lock poisoned");
        prune_recent_recovered(&mut inner.recent_recovered, SystemTime::now());
        let mut preserve_disk_snapshot = false;
        match inner.map.remove(key) {
            Some(entry) => {
                preserve_disk_snapshot =
                    entry.summary.total_chunks > 0 && entry.summary.received_chunks > 0;
                inner.recent_recovered.insert(
                    *key,
                    Entry {
                        updated_at: SystemTime::now(),
                        ..entry
                    },
                );
                preserve_disk_snapshot = preserve_disk_snapshot
                    || inner
                        .recent_recovered
                        .get(key)
                        .map(|entry| entry.summary.recovered_from_disk)
                        .unwrap_or(false);
            }
            None => {
                inner.recent_recovered.remove(key);
            }
        }
        if inner.disk.is_some() && !preserve_disk_snapshot {
            let (ttl, capacity) = {
                let disk = inner
                    .disk
                    .as_ref()
                    .expect("disk store should exist when checked");
                (disk.ttl, disk.capacity)
            };
            enforce_map_limits(&mut inner.map, ttl, capacity);
            if let Some(disk) = inner.disk.as_ref() {
                if let Err(err) = disk.persist(&inner.map) {
                    warn!(?err, "failed to persist RBC session store after remove");
                }
            }
        }
        self.store
            .active_count
            .store(inner.map.len() as u64, Ordering::Relaxed);
    }

    /// Clear all session summaries.
    pub fn clear(&self) {
        let mut inner = self.store.inner.lock().expect("rbc status lock poisoned");
        let mut preserved = BTreeMap::new();
        let now = SystemTime::now();
        for (key, entry) in &inner.map {
            if entry.summary.total_chunks > 0 && entry.summary.received_chunks > 0 {
                preserved.insert(
                    *key,
                    Entry {
                        summary: entry.summary.clone(),
                        updated_at: now,
                    },
                );
            }
        }
        inner.map.clear();
        inner.recent_recovered = preserved;
        if let Some(disk) = inner.disk.as_ref()
            && inner.recent_recovered.is_empty()
        {
            if let Err(err) = disk.persist(&inner.map) {
                warn!(?err, "failed to persist RBC session store after clear");
            }
        }
        self.store.active_count.store(0, Ordering::Relaxed);
    }

    /// Snapshot all session summaries for this handle.
    pub fn snapshot(&self) -> Vec<Summary> {
        self.store.snapshot()
    }

    /// Gauge: number of active sessions for this handle.
    pub fn sessions_active(&self) -> u64 {
        self.store.sessions_active()
    }

    /// Check whether a delivered session exists for the given `(block_hash, height)` pair.
    pub fn is_delivered(&self, block_hash: &HashOf<BlockHeader>, height: u64) -> bool {
        let inner = self.store.inner.lock().expect("rbc status lock poisoned");
        let start = (*block_hash, height, 0);
        let end = (*block_hash, height, u64::MAX);
        inner
            .map
            .range(start..=end)
            .any(|(_, entry)| entry.summary.delivered)
    }

    /// Check whether a delivered session with a complete chunk set matches the provided payload.
    pub fn delivered_payload_matches(
        &self,
        block_hash: &HashOf<BlockHeader>,
        height: u64,
        payload_hash: &Hash,
    ) -> bool {
        let inner = self.store.inner.lock().expect("rbc status lock poisoned");
        let start = (*block_hash, height, 0);
        let end = (*block_hash, height, u64::MAX);
        inner.map.range(start..=end).any(|(_, entry)| {
            let summary = &entry.summary;
            summary.delivered
                && !summary.invalid
                && summary.received_chunks == summary.total_chunks
                && matches!(summary.payload_hash, Some(hash) if &hash == payload_hash)
        })
    }

    /// Test-only helper that overwrites the in-memory summary for a given
    /// `(block_hash, height, view)` tuple without touching the persisted store.
    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub fn update_at(
        &self,
        key: (HashOf<BlockHeader>, u64, u64),
        total_chunks: u32,
        received_chunks: u32,
        ready_count: u64,
        delivered: bool,
        payload_hash: Option<Hash>,
        updated_at: SystemTime,
        recovered_from_disk: bool,
    ) {
        let mut inner = self.store.inner.lock().expect("rbc status lock poisoned");
        let (block_hash, height, view) = key;
        inner.map.insert(
            key,
            Entry {
                summary: Summary {
                    block_hash,
                    height,
                    view,
                    total_chunks,
                    received_chunks,
                    ready_count,
                    delivered,
                    payload_hash,
                    recovered_from_disk,
                    invalid: false,
                    lane_backlog: Vec::new(),
                    dataspace_backlog: Vec::new(),
                },
                updated_at,
            },
        );
        if let Some(disk) = inner.disk.as_ref()
            && let Err(err) = disk.persist(&inner.map)
        {
            warn!(?err, "failed to persist RBC session store after update_at");
        }
        self.store
            .active_count
            .store(inner.map.len() as u64, Ordering::Relaxed);
    }
}

/// Register a fresh handle for a Sumeragi instance.
pub fn register_handle() -> Handle {
    Handle::new()
}

/// Mark the supplied handle as active for global snapshot queries.
pub fn set_active(handle: &Handle) {
    *active_slot().lock().expect("rbc active slot poisoned") = Some(handle.store.clone());
}

fn active_store() -> Option<Arc<Store>> {
    active_slot()
        .lock()
        .expect("rbc active slot poisoned")
        .clone()
}

/// Compact summary of an RBC session.
///
/// This carries non-consensus operator-facing state about a single RBC
/// session identified by `(block_hash, height, view)`.
#[derive(Clone, Debug, Encode, Decode, PartialEq, Eq)]
pub struct Summary {
    /// Block hash for which this RBC session is active.
    pub block_hash: HashOf<BlockHeader>,
    /// Block height corresponding to the session.
    pub height: u64,
    /// View (round) index at which the session is observed.
    pub view: u64,
    /// Total number of chunks expected in the RBC payload.
    pub total_chunks: u32,
    /// Number of chunks received so far.
    pub received_chunks: u32,
    /// Number of READY messages observed (for threshold heuristics).
    pub ready_count: u64,
    /// Whether the session reached DELIVER state.
    pub delivered: bool,
    /// Optional hash of the payload (when available).
    pub payload_hash: Option<Hash>,
    /// True when the session snapshot originated from disk recovery.
    pub recovered_from_disk: bool,
    /// True when the session detected an integrity failure (chunk-root mismatch, etc.).
    pub invalid: bool,
    /// Aggregated per-lane backlog snapshot for this session.
    pub lane_backlog: Vec<LaneRbcSnapshot>,
    /// Aggregated per-dataspace backlog snapshot for this session.
    pub dataspace_backlog: Vec<DataspaceRbcSnapshot>,
}

/// Persistent store configuration for RBC session metadata.
#[derive(Clone)]
pub struct StoreConfig {
    /// Directory where the persisted snapshot should be placed.
    pub dir: PathBuf,
    /// Session TTL after which entries are considered stale.
    pub ttl: Duration,
    /// Maximum number of session summaries retained on disk.
    pub capacity: usize,
}

/// Snapshot the active store (if any).
pub fn snapshot() -> Vec<Summary> {
    active_store().map_or_else(Vec::new, |store| {
        let snapshot = store.snapshot();
        if snapshot.is_empty() {
            let recovered = store.recovered_snapshot_from_disk();
            if !recovered.is_empty() {
                return recovered;
            }
        }
        snapshot
    })
}

/// Gauge: number of active sessions in the active store.
pub fn sessions_active() -> u64 {
    active_store().map_or(0, |store| {
        let active = store.sessions_active();
        if active == 0 {
            let recovered = store.recovered_snapshot_from_disk();
            if !recovered.is_empty() {
                return u64::try_from(recovered.len()).unwrap_or(u64::MAX);
            }
        }
        active
    })
}

/// Read persisted snapshot directly from disk without touching in-memory state.
pub fn read_persisted_snapshot(dir: impl AsRef<Path>) -> Vec<Summary> {
    let _suppressor = panic_hook::ScopedSuppressor::new();
    let file = dir.as_ref().join(FILE_NAME);
    read_entries_with_fallback(&file)
        .into_iter()
        .map(|stored| stored.summary)
        .collect()
}

const FILE_NAME: &str = "sessions.norito";
const RECOVERED_REMOVAL_GRACE: Duration = Duration::from_secs(120);

struct DiskStore {
    file: PathBuf,
    ttl: Duration,
    capacity: usize,
}

fn prune_recent_recovered(
    recent: &mut BTreeMap<(HashOf<BlockHeader>, u64, u64), Entry>,
    now: SystemTime,
) {
    recent.retain(|_, entry| {
        now.duration_since(entry.updated_at)
            .unwrap_or(Duration::ZERO)
            < RECOVERED_REMOVAL_GRACE
    });
}

fn summary_disk_snapshot_ready(store_file: &Path, summary: &Summary) -> bool {
    if summary.total_chunks == 0 || summary.received_chunks == 0 {
        return true;
    }
    let Some(dir) = store_file.parent() else {
        return false;
    };
    dir.join(summary_session_file_name(summary)).exists()
}

fn summary_session_file_name(summary: &Summary) -> String {
    format!(
        "{}_{}_{}.norito",
        hex::encode(summary.block_hash.as_ref().as_ref()),
        summary.height,
        summary.view
    )
}

#[derive(Clone, Encode, Decode)]
struct StoredEntry {
    summary: Summary,
    updated_at_ms: u64,
}

impl DiskStore {
    fn new(cfg: &StoreConfig) -> std::io::Result<Self> {
        fs::create_dir_all(&cfg.dir)?;
        Ok(Self {
            file: cfg.dir.join(FILE_NAME),
            ttl: cfg.ttl,
            capacity: cfg.capacity,
        })
    }

    fn persist(
        &self,
        map: &BTreeMap<(HashOf<BlockHeader>, u64, u64), Entry>,
    ) -> std::io::Result<()> {
        let mut entries: Vec<StoredEntry> = map
            .values()
            .map(|entry| StoredEntry {
                summary: entry.summary.clone(),
                updated_at_ms: system_time_to_ms(entry.updated_at),
            })
            .collect();
        entries.sort_by_key(|stored| stored.updated_at_ms);
        let encoded = to_bytes(&entries).map_err(io::Error::other)?;
        let tmp = temp_store_path(&self.file);
        {
            let mut file = fs::OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(&tmp)?;
            file.write_all(&encoded)?;
            file.sync_all()?;
        }
        if let Err(err) = fs::rename(&tmp, &self.file) {
            if err.kind() == io::ErrorKind::AlreadyExists {
                fs::remove_file(&self.file)?;
                fs::rename(&tmp, &self.file)?;
            } else {
                return Err(err);
            }
        }
        if let Some(parent) = self.file.parent() {
            if !parent.as_os_str().is_empty() {
                sync_dir(parent)?;
            }
        }
        Ok(())
    }
}

fn temp_store_path(path: &Path) -> PathBuf {
    path.with_added_extension("tmp")
}

fn load_into_map(disk: &DiskStore, map: &mut BTreeMap<(HashOf<BlockHeader>, u64, u64), Entry>) {
    let mut entries = read_entries_with_fallback(&disk.file);
    enforce_limits(&mut entries, disk.ttl, disk.capacity);
    for stored in entries {
        let updated_at = ms_to_system_time(stored.updated_at_ms);
        let summary = stored.summary;
        let key = (summary.block_hash, summary.height, summary.view);
        map.insert(
            key,
            Entry {
                summary,
                updated_at,
            },
        );
    }
}

fn read_entries_with_fallback(path: &Path) -> Vec<StoredEntry> {
    let tmp_path = temp_store_path(path);
    let tmp_bytes = match read_store_bytes(&tmp_path) {
        Ok(bytes) => bytes,
        Err(err) => {
            warn!(?err, ?tmp_path, "failed to read RBC session temp store");
            None
        }
    };
    let main_bytes = match read_store_bytes(path) {
        Ok(bytes) => bytes,
        Err(err) => {
            warn!(?err, ?path, "failed to read RBC session store");
            None
        }
    };

    if tmp_bytes.is_none() && main_bytes.is_none() {
        return Vec::new();
    }

    let mut selected = None;
    let mut used_tmp = false;
    if let Some(bytes) = tmp_bytes.as_deref() {
        match decode_entries(bytes) {
            Ok(entries) => {
                selected = Some(entries);
                used_tmp = true;
            }
            Err(err) => {
                warn!(?err, ?tmp_path, "failed to decode RBC session temp store");
                let _ = fs::remove_file(&tmp_path);
            }
        }
    }

    if selected.is_none() {
        if let Some(bytes) = main_bytes.as_deref() {
            match decode_entries(bytes) {
                Ok(entries) => {
                    selected = Some(entries);
                }
                Err(err) => {
                    warn!(?err, ?path, "failed to decode RBC session store");
                    let _ = fs::remove_file(path);
                }
            }
        }
    }

    if let Some(entries) = selected {
        if used_tmp {
            warn!(
                path = %tmp_path.display(),
                "read RBC session store from temp file"
            );
        }
        return entries;
    }

    Vec::new()
}

fn read_store_bytes(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

fn decode_entries(buf: &[u8]) -> Result<Vec<StoredEntry>, norito::Error> {
    let _suppressor = panic_hook::ScopedSuppressor::new();
    decode_from_bytes(buf)
}

fn sync_dir(path: &Path) -> io::Result<()> {
    let file = fs::File::open(path)?;
    file.sync_all()
}

fn enforce_limits(entries: &mut Vec<StoredEntry>, ttl: Duration, capacity: usize) {
    if ttl > Duration::ZERO {
        let now = SystemTime::now();
        entries.retain(|stored| {
            let updated_at = ms_to_system_time(stored.updated_at_ms);
            now.duration_since(updated_at).unwrap_or(Duration::ZERO) <= ttl
        });
    }
    if capacity == 0 {
        entries.clear();
    } else if entries.len() > capacity {
        let keep = entries.len() - capacity;
        entries.drain(..keep);
    }
}

fn enforce_map_limits(
    map: &mut BTreeMap<(HashOf<BlockHeader>, u64, u64), Entry>,
    ttl: Duration,
    capacity: usize,
) {
    if map.is_empty() {
        return;
    }

    let mut entries: Vec<StoredEntry> = map
        .values()
        .map(|entry| StoredEntry {
            summary: entry.summary.clone(),
            updated_at_ms: system_time_to_ms(entry.updated_at),
        })
        .collect();
    entries.sort_by_key(|stored| stored.updated_at_ms);
    enforce_limits(&mut entries, ttl, capacity);
    map.clear();
    for stored in entries {
        let key = (
            stored.summary.block_hash,
            stored.summary.height,
            stored.summary.view,
        );
        map.insert(
            key,
            Entry {
                summary: stored.summary,
                updated_at: ms_to_system_time(stored.updated_at_ms),
            },
        );
    }
}

fn system_time_to_ms(time: SystemTime) -> u64 {
    let duration = time
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_millis()
        .min(u128::from(u64::MAX));
    u64::try_from(duration).unwrap_or(u64::MAX)
}

fn ms_to_system_time(ms: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_millis(ms)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use iroha_crypto::{Hash, HashOf};
    use iroha_data_model::block::BlockHeader;
    use norito::to_bytes;
    use tempfile::tempdir;

    use super::*;

    fn hash(byte: u8) -> HashOf<BlockHeader> {
        HashOf::from_untyped_unchecked(Hash::prehashed([byte; 32]))
    }

    #[test]
    fn temp_store_path_preserves_extensions() {
        let base = Path::new("/var/lib/iroha/rbc/sessions.norito");
        let tmp = temp_store_path(base);
        assert_eq!(tmp, Path::new("/var/lib/iroha/rbc/sessions.norito.tmp"));
    }

    #[test]
    fn persisted_snapshot_reads_temp_file_without_promotion() {
        let dir = tempdir().expect("tempdir");
        let summary = Summary {
            block_hash: hash(7),
            height: 7,
            view: 0,
            total_chunks: 3,
            received_chunks: 1,
            ready_count: 0,
            delivered: false,
            payload_hash: None,
            recovered_from_disk: false,
            invalid: false,
            lane_backlog: Vec::new(),
            dataspace_backlog: Vec::new(),
        };
        let entry = StoredEntry {
            summary: summary.clone(),
            updated_at_ms: 42,
        };
        let encoded = to_bytes(&vec![entry]).expect("encode RBC status store");
        let file = dir.path().join(FILE_NAME);
        let tmp = temp_store_path(&file);
        fs::write(&tmp, encoded).expect("write temp store");

        let snapshot = read_persisted_snapshot(dir.path());
        assert_eq!(snapshot.len(), 1);
        assert_eq!(snapshot[0].block_hash, summary.block_hash);
        assert!(
            !file.exists(),
            "read-side fallback should not rename the temp file while a writer may still own it"
        );
        assert!(
            tmp.exists(),
            "temp store should remain available after a read-side fallback"
        );
    }

    #[test]
    fn persistence_roundtrip() {
        let dir = tempdir().expect("tempdir");
        let handle = register_handle();
        set_active(&handle);
        handle.configure(Some(StoreConfig {
            dir: dir.path().to_path_buf(),
            ttl: Duration::from_secs(60),
            capacity: 8,
        }));
        let summary = Summary {
            block_hash: hash(1),
            height: 1,
            view: 0,
            total_chunks: 4,
            received_chunks: 2,
            ready_count: 1,
            delivered: false,
            payload_hash: None,
            recovered_from_disk: false,
            invalid: false,
            lane_backlog: Vec::new(),
            dataspace_backlog: Vec::new(),
        };
        handle.update(summary, SystemTime::now());
        assert_eq!(handle.snapshot().len(), 1);

        let handle = register_handle();
        set_active(&handle);
        handle.configure(Some(StoreConfig {
            dir: dir.path().to_path_buf(),
            ttl: Duration::from_secs(60),
            capacity: 8,
        }));
        let items = handle.snapshot();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].block_hash, hash(1));
        assert_eq!(items[0].height, 1);
        assert!(!items[0].invalid);
        assert!(items[0].lane_backlog.is_empty());
        assert!(items[0].dataspace_backlog.is_empty());
    }

    #[test]
    fn next_stale_due_picks_earliest_entry() {
        let handle = Handle::new();
        let now = UNIX_EPOCH + Duration::from_secs(100);
        let summary_one = Summary {
            block_hash: hash(1),
            height: 1,
            view: 0,
            total_chunks: 0,
            received_chunks: 0,
            ready_count: 0,
            delivered: false,
            payload_hash: None,
            recovered_from_disk: false,
            invalid: false,
            lane_backlog: Vec::new(),
            dataspace_backlog: Vec::new(),
        };
        let summary_two = Summary {
            block_hash: hash(2),
            height: 2,
            view: 0,
            total_chunks: 0,
            received_chunks: 0,
            ready_count: 0,
            delivered: false,
            payload_hash: None,
            recovered_from_disk: false,
            invalid: false,
            lane_backlog: Vec::new(),
            dataspace_backlog: Vec::new(),
        };
        handle.update(summary_one, now - Duration::from_secs(5));
        handle.update(summary_two, now - Duration::from_secs(2));

        let due = handle
            .next_stale_due(Duration::from_secs(10), now)
            .expect("entries should report a due time");
        assert_eq!(due, Duration::from_secs(5));

        let due = handle
            .next_stale_due(Duration::from_secs(3), now)
            .expect("entries should be stale under shorter TTL");
        assert_eq!(due, Duration::ZERO);
    }

    #[test]
    fn delivered_payload_matches_requires_complete_chunks() {
        let handle = register_handle();
        set_active(&handle);

        let block_hash = hash(9);
        let payload_hash = Hash::new(b"payload");
        let summary = Summary {
            block_hash,
            height: 9,
            view: 0,
            total_chunks: 2,
            received_chunks: 1,
            ready_count: 0,
            delivered: true,
            payload_hash: Some(payload_hash),
            recovered_from_disk: false,
            invalid: false,
            lane_backlog: Vec::new(),
            dataspace_backlog: Vec::new(),
        };
        handle.update(summary.clone(), SystemTime::now());
        assert!(
            !handle.delivered_payload_matches(&block_hash, 9, &payload_hash),
            "incomplete chunks should not satisfy delivered payload match"
        );

        let summary = Summary {
            received_chunks: 2,
            ..summary
        };
        handle.update(summary, SystemTime::now());
        assert!(
            handle.delivered_payload_matches(&block_hash, 9, &payload_hash),
            "complete chunks should satisfy delivered payload match"
        );
    }

    #[test]
    fn update_persists_timestamp_when_summary_unchanged() {
        let dir = tempdir().expect("tempdir");
        let handle = register_handle();
        handle.configure(Some(StoreConfig {
            dir: dir.path().to_path_buf(),
            ttl: Duration::from_secs(60),
            capacity: 8,
        }));
        let block_hash = hash(9);
        let height = 9;
        let view = 0;
        let summary = Summary {
            block_hash,
            height,
            view,
            total_chunks: 3,
            received_chunks: 2,
            ready_count: 1,
            delivered: false,
            payload_hash: None,
            recovered_from_disk: false,
            invalid: false,
            lane_backlog: Vec::new(),
            dataspace_backlog: Vec::new(),
        };
        let initial_time = SystemTime::now();
        handle.update(summary.clone(), initial_time);
        let path = dir.path().join(FILE_NAME);
        let before = fs::read(&path).expect("read RBC snapshot");

        let updated_time = initial_time + Duration::from_secs(1);
        handle.update(summary, updated_time);
        let after = fs::read(&path).expect("read RBC snapshot");
        assert_ne!(before, after);

        let stored = decode_entries(&after).expect("decode RBC session store");
        let entry = stored
            .iter()
            .find(|entry| entry.summary.block_hash == block_hash)
            .expect("entry persisted");
        assert_eq!(entry.updated_at_ms, system_time_to_ms(updated_time));

        let key = (block_hash, height, view);
        let inner = handle.store.inner.lock().expect("rbc status lock poisoned");
        let entry = inner.map.get(&key).expect("entry exists");
        assert_eq!(
            system_time_to_ms(entry.updated_at),
            system_time_to_ms(updated_time)
        );
    }

    #[test]
    fn recovered_summary_lingers_briefly_after_remove() {
        let handle = register_handle();
        let block_hash = hash(42);
        let key = (block_hash, 42, 0);
        let summary = Summary {
            block_hash,
            height: 42,
            view: 0,
            total_chunks: 3,
            received_chunks: 2,
            ready_count: 1,
            delivered: false,
            payload_hash: None,
            recovered_from_disk: true,
            invalid: false,
            lane_backlog: Vec::new(),
            dataspace_backlog: Vec::new(),
        };

        handle.update(summary.clone(), SystemTime::now());
        assert_eq!(handle.sessions_active(), 1);

        handle.remove(&key);

        assert_eq!(
            handle.sessions_active(),
            0,
            "removed recovered entries should not count as active sessions"
        );
        assert_eq!(
            handle.get(&key),
            Some(summary),
            "recovered entry should remain visible during the grace window"
        );
        assert_eq!(
            handle.snapshot().len(),
            1,
            "recovered entry should stay in the endpoint snapshot briefly after removal"
        );
    }

    #[test]
    fn recovered_summary_grace_expires() {
        let handle = Handle::new();
        let block_hash = hash(43);
        let key = (block_hash, 43, 0);
        let summary = Summary {
            block_hash,
            height: 43,
            view: 0,
            total_chunks: 2,
            received_chunks: 1,
            ready_count: 1,
            delivered: false,
            payload_hash: None,
            recovered_from_disk: true,
            invalid: false,
            lane_backlog: Vec::new(),
            dataspace_backlog: Vec::new(),
        };
        let now = UNIX_EPOCH + Duration::from_secs(100);

        handle.update(summary, now);
        handle.remove(&key);

        {
            let mut inner = handle.store.inner.lock().expect("rbc status lock poisoned");
            let recent = inner
                .recent_recovered
                .get_mut(&key)
                .expect("recovered summary should be retained");
            recent.updated_at = now - RECOVERED_REMOVAL_GRACE - Duration::from_secs(1);
        }

        assert!(
            handle.get(&key).is_none(),
            "expired recovered entries should be pruned lazily on access"
        );
        assert!(
            handle.snapshot().is_empty(),
            "expired recovered entries should not remain in snapshots"
        );
    }

    #[test]
    fn status_disk_snapshot_waits_for_session_file() {
        let dir = tempdir().expect("tempdir");
        let handle = register_handle();
        handle.configure(Some(StoreConfig {
            dir: dir.path().to_path_buf(),
            ttl: Duration::from_secs(60),
            capacity: 8,
        }));
        let summary = Summary {
            block_hash: hash(44),
            height: 44,
            view: 0,
            total_chunks: 2,
            received_chunks: 1,
            ready_count: 1,
            delivered: false,
            payload_hash: None,
            recovered_from_disk: false,
            invalid: false,
            lane_backlog: Vec::new(),
            dataspace_backlog: Vec::new(),
        };

        handle.update(summary.clone(), SystemTime::now());
        assert!(
            read_persisted_snapshot(dir.path()).is_empty(),
            "status snapshot should stay off disk until the session file exists"
        );

        let session_path = dir.path().join(summary_session_file_name(&summary));
        fs::write(&session_path, b"stub").expect("write session stub");

        handle.update(summary.clone(), SystemTime::now());
        let persisted = read_persisted_snapshot(dir.path());
        assert_eq!(persisted, vec![summary]);
    }

    #[test]
    fn remove_keeps_chunk_bearing_summary_on_disk() {
        let dir = tempdir().expect("tempdir");
        let handle = register_handle();
        handle.configure(Some(StoreConfig {
            dir: dir.path().to_path_buf(),
            ttl: Duration::from_secs(60),
            capacity: 8,
        }));
        let summary = Summary {
            block_hash: hash(45),
            height: 45,
            view: 0,
            total_chunks: 2,
            received_chunks: 1,
            ready_count: 1,
            delivered: false,
            payload_hash: None,
            recovered_from_disk: false,
            invalid: false,
            lane_backlog: Vec::new(),
            dataspace_backlog: Vec::new(),
        };
        let key = (summary.block_hash, summary.height, summary.view);
        let session_path = dir.path().join(summary_session_file_name(&summary));
        fs::write(&session_path, b"stub").expect("write session stub");

        handle.update(summary.clone(), SystemTime::now());
        assert_eq!(read_persisted_snapshot(dir.path()), vec![summary.clone()]);

        handle.remove(&key);

        assert_eq!(
            handle.snapshot(),
            vec![summary.clone()],
            "removed chunk-bearing summaries should linger briefly in the in-memory snapshot"
        );
        assert_eq!(
            handle.get(&key),
            Some(summary.clone()),
            "removed chunk-bearing summaries should stay queryable during the grace window"
        );
        assert_eq!(handle.sessions_active(), 0);
        assert_eq!(
            read_persisted_snapshot(dir.path()),
            vec![summary],
            "disk snapshot should retain the last chunk-bearing summary across removal"
        );
    }

    #[test]
    fn remove_lingers_recovered_summary_briefly() {
        let dir = tempdir().expect("tempdir");
        let handle = register_handle();
        handle.configure(Some(StoreConfig {
            dir: dir.path().to_path_buf(),
            ttl: Duration::from_secs(60),
            capacity: 8,
        }));
        let summary = Summary {
            block_hash: hash(45),
            height: 46,
            view: 0,
            total_chunks: 2,
            received_chunks: 1,
            ready_count: 1,
            delivered: false,
            payload_hash: None,
            recovered_from_disk: true,
            invalid: true,
            lane_backlog: Vec::new(),
            dataspace_backlog: Vec::new(),
        };
        let key = (summary.block_hash, summary.height, summary.view);
        let session_path = dir.path().join(summary_session_file_name(&summary));
        fs::write(&session_path, b"stub").expect("write session stub");

        handle.update(summary.clone(), SystemTime::now());
        handle.remove(&key);

        assert_eq!(
            handle.snapshot(),
            vec![summary.clone()],
            "recovered summaries should also linger after removal"
        );
        assert_eq!(handle.get(&key), Some(summary));
    }

    #[test]
    fn remove_lingers_non_chunk_bearing_summary_briefly() {
        let handle = register_handle();
        let summary = Summary {
            block_hash: hash(48),
            height: 48,
            view: 0,
            total_chunks: 0,
            received_chunks: 0,
            ready_count: 0,
            delivered: false,
            payload_hash: None,
            recovered_from_disk: false,
            invalid: true,
            lane_backlog: Vec::new(),
            dataspace_backlog: Vec::new(),
        };
        let key = (summary.block_hash, summary.height, summary.view);

        handle.update(summary.clone(), SystemTime::now());
        handle.remove(&key);

        assert_eq!(
            handle.snapshot(),
            vec![summary.clone()],
            "even non-chunk-bearing summaries should linger briefly after removal"
        );
        assert_eq!(handle.get(&key), Some(summary));
        assert_eq!(handle.sessions_active(), 0);
    }

    #[test]
    fn clear_lingers_recovered_summary_briefly() {
        let dir = tempdir().expect("tempdir");
        let handle = register_handle();
        handle.configure(Some(StoreConfig {
            dir: dir.path().to_path_buf(),
            ttl: Duration::from_secs(60),
            capacity: 8,
        }));
        let summary = Summary {
            block_hash: hash(46),
            height: 46,
            view: 0,
            total_chunks: 3,
            received_chunks: 2,
            ready_count: 2,
            delivered: false,
            payload_hash: None,
            recovered_from_disk: true,
            invalid: false,
            lane_backlog: Vec::new(),
            dataspace_backlog: Vec::new(),
        };
        let session_path = dir.path().join(summary_session_file_name(&summary));
        fs::write(&session_path, b"stub").expect("write session stub");

        handle.update(summary.clone(), SystemTime::now());
        handle.clear();

        assert_eq!(handle.sessions_active(), 0);
        assert_eq!(
            handle.snapshot(),
            vec![summary],
            "clear should preserve recovered summaries briefly for operator visibility"
        );
        assert!(
            !read_persisted_snapshot(dir.path()).is_empty(),
            "clear should not immediately erase the recovered summary from disk"
        );
    }

    #[test]
    fn global_snapshot_falls_back_to_recovered_disk_entries() {
        let dir = tempdir().expect("tempdir");
        let handle = register_handle();
        set_active(&handle);
        handle.configure(Some(StoreConfig {
            dir: dir.path().to_path_buf(),
            ttl: Duration::from_secs(60),
            capacity: 8,
        }));
        let summary = Summary {
            block_hash: hash(47),
            height: 47,
            view: 0,
            total_chunks: 3,
            received_chunks: 2,
            ready_count: 2,
            delivered: true,
            payload_hash: Some(Hash::prehashed([0x47; 32])),
            recovered_from_disk: true,
            invalid: false,
            lane_backlog: Vec::new(),
            dataspace_backlog: Vec::new(),
        };
        let session_path = dir.path().join(summary_session_file_name(&summary));
        fs::write(&session_path, b"stub").expect("write session stub");
        handle.update(summary.clone(), SystemTime::now());

        {
            let mut inner = handle.store.inner.lock().expect("rbc status lock poisoned");
            inner.map.clear();
            inner.recent_recovered.clear();
        }
        handle
            .store
            .active_count
            .store(0, core::sync::atomic::Ordering::Relaxed);

        assert!(
            handle.snapshot().is_empty(),
            "instance snapshot should reflect the empty in-memory store"
        );
        assert_eq!(
            snapshot(),
            vec![summary.clone()],
            "global snapshot should fall back to recovered disk entries"
        );
        assert_eq!(
            sessions_active(),
            1,
            "global active count should surface recovered disk entries when memory is empty"
        );
    }

    #[test]
    fn ttl_prunes_on_init() {
        let dir = tempdir().expect("tempdir");
        let handle = register_handle();
        handle.configure(Some(StoreConfig {
            dir: dir.path().to_path_buf(),
            ttl: Duration::from_secs(1),
            capacity: 8,
        }));
        let summary = Summary {
            block_hash: hash(2),
            height: 2,
            view: 0,
            total_chunks: 1,
            received_chunks: 1,
            ready_count: 0,
            delivered: true,
            payload_hash: None,
            recovered_from_disk: false,
            invalid: false,
            lane_backlog: Vec::new(),
            dataspace_backlog: Vec::new(),
        };
        handle.update(summary, SystemTime::now() - Duration::from_secs(10));
        handle.configure(Some(StoreConfig {
            dir: dir.path().to_path_buf(),
            ttl: Duration::from_secs(1),
            capacity: 8,
        }));
        assert!(handle.snapshot().is_empty());
    }

    #[test]
    fn capacity_prunes_oldest_on_init() {
        let dir = tempdir().expect("tempdir");
        let base = SystemTime::now();
        let handle = register_handle();
        handle.configure(Some(StoreConfig {
            dir: dir.path().to_path_buf(),
            ttl: Duration::from_secs(120),
            capacity: 2,
        }));
        let summary1 = Summary {
            block_hash: hash(3),
            height: 1,
            view: 0,
            total_chunks: 1,
            received_chunks: 1,
            ready_count: 0,
            delivered: false,
            payload_hash: None,
            recovered_from_disk: false,
            invalid: false,
            lane_backlog: Vec::new(),
            dataspace_backlog: Vec::new(),
        };
        handle.update(summary1, base);
        let summary2 = Summary {
            block_hash: hash(4),
            height: 2,
            view: 0,
            total_chunks: 1,
            received_chunks: 1,
            ready_count: 0,
            delivered: false,
            payload_hash: None,
            recovered_from_disk: false,
            invalid: false,
            lane_backlog: Vec::new(),
            dataspace_backlog: Vec::new(),
        };
        handle.update(summary2, base + Duration::from_secs(1));
        let summary3 = Summary {
            block_hash: hash(5),
            height: 3,
            view: 0,
            total_chunks: 1,
            received_chunks: 1,
            ready_count: 0,
            delivered: false,
            payload_hash: None,
            recovered_from_disk: false,
            invalid: false,
            lane_backlog: Vec::new(),
            dataspace_backlog: Vec::new(),
        };
        handle.update(summary3, base + Duration::from_secs(2));
        handle.configure(Some(StoreConfig {
            dir: dir.path().to_path_buf(),
            ttl: Duration::from_secs(120),
            capacity: 2,
        }));
        let items = handle.snapshot();
        assert_eq!(items.len(), 2);
        let heights: Vec<u64> = items.iter().map(|s| s.height).collect();
        assert!(heights.contains(&2));
        assert!(heights.contains(&3));
    }
}
