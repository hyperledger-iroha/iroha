//! File-backed body store of the Sumeragi driver (`specs/sumeragi.md` §7.4 body durability,
//! §8.4, §12.3 O2): the bodies of blocks the core accepted and whose height is not applied yet.
//!
//! Layout: `<root>/bodies/<instance hex>/<height, 20 digits>/<block hash hex>`, each file the
//! canonical Norito encoding of the untrusted storage `BodyRecord`, written atomically (temp file,
//! sync, no-clobber publication, directory sync). A body already held for a block hash is never
//! replaced. On Apple the store's syncs are deferred (`iroha_fs::defer_syncs`) and the next
//! safety-record write persists them (`super::records`). A crash before that may lose the latest
//! operations; it never leaves a named body with partial contents, nor a body without the
//! operations before it. Elsewhere each sync is durable by itself.
//! [`BodyStore::prune_through`] drops every height at or below the applied height (the
//! committed body then lives in the block store).
//!
//! The store is bounded by a [`BodyCapacity`] shared with the driver: at least
//! [`BodyLimits::max_bytes`] (the floor), raised by the driver's admission ledger to the
//! records the committed maximum block needs (`driver::custody`). The ledger admits a body
//! before the core takes custody of it, so every body the driver writes fits. The store's own
//! check with the same limit is a defence against foreign writers: a body that would exceed it
//! fails like a full disk. Prepared bodies remain durable because a delayed valid certificate
//! can still require them; deleting superseded in-memory proposals alone is not authority to
//! evict their bodies.
//!
//! One publication is in flight at a time. A publication that failed keeps its prepared bytes
//! for retry. Application drops queued retries for the applied height. The driver publishes
//! the applied height before dispatching each body, so a later body can replace a retired
//! original even ahead of its prune.

use std::{
    fs::File,
    io,
    path::{Path, PathBuf},
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

use iroha_allocation::AllocationBudget;
use iroha_fs::{FileIdentity, OwnerDirectory};
use iroha_sumeragi::{
    availability::{AvailabilitySource, AvailableBody},
    types::Hash32,
};
use parking_lot::Mutex;
#[cfg(test)]
use std::fs;

use super::{
    body_read::{BodyReadError, BodyReadJob, BodyReader, FileBodyRead},
    body_record::PreparedBodyWrite,
    driver::{
        SharedCrypto,
        audit::StoreTiming,
        custody::{BodyCapacity, BodyCustody},
        traits::BodyStore,
    },
    durable_artifact,
    records::{Faults, FsStep, NoFaults},
};

/// Suffix of a temporary file before its rename (left behind only by a crash).
const TEMP_SUFFIX: &str = ".tmp";
const LOCK_NAME: &str = ".custody.lock";

/// Bounds of a body store.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BodyLimits {
    /// Floor of the total size of the stored body files, in bytes; the driver raises the
    /// limit to the records the committed maximum block needs (`driver::custody`).
    pub max_bytes: u64,
}

impl Default for BodyLimits {
    /// A 1 GiB floor per instance.
    fn default() -> Self {
        Self { max_bytes: 1 << 30 }
    }
}

/// Largest body file accepted on read (far above the largest block the core accepts).
const MAX_BODY_FILE_BYTES: usize = 80 * 1024 * 1024;

// The same prepared bytes and admitted height survive every publication refusal. Only an
// explicit local applied-height retirement may release that height while retaining the bytes.
struct PendingBodyPublication {
    prepared: PreparedBodyWrite,
    directory: Option<OwnerDirectory>,
}

/// The driver's [`BodyStore`] over files (see the module documentation).
pub struct FileBodyStore {
    // Configured spelling is diagnostic only; all native operations use original custody.
    dir: PathBuf,
    custody: BodyReadCustody,
    hasher: SharedCrypto,
    faults: Arc<dyn Faults>,
    limits: BodyLimits,
    capacity: BodyCapacity,
    instance: Hash32,
    execution_budget: AllocationBudget,
    pending_write: Mutex<Option<PendingBodyPublication>>,
    retirement_through: AtomicU64,
}

impl core::fmt::Debug for FileBodyStore {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("FileBodyStore")
            .field("dir", &self.dir)
            .field("limits", &self.limits)
            .finish_non_exhaustive()
    }
}

/// The name of a height directory.
fn height_name(height: u64) -> String {
    format!("{height:020}")
}

/// The height of a height directory's name.
fn parse_height(name: &str) -> Option<u64> {
    (name.len() == 20 && name.bytes().all(|b| b.is_ascii_digit()))
        .then(|| name.parse().ok())
        .flatten()
}

/// An unfinished file read belongs to one instance, logical name and physical object.
/// The retained descriptor prevents inode reuse for the lifetime of the read.
pub(super) struct BodyReadLease {
    height: u64,
    hash: Hash32,
    file: FileIdentity,
    released: AtomicBool,
}

impl BodyReadLease {
    pub(super) fn is_released(&self) -> bool {
        self.released.load(Ordering::Acquire)
    }
}

// Retain the original directory and lock identity without holding a cross-operation lock.
// Each writer opens its own descriptor of that exact lock so separate handles serialize.
pub(super) struct BodyReadCustody {
    pub(super) directory: OwnerDirectory,
    lock: File,
    // Weak registrations are swept at every admission and release. The high water
    // mark depends only on concurrent physical reads, never on chain history.
    readers: Arc<Mutex<Vec<Weak<BodyReadLease>>>>,
}
impl BodyReadCustody {
    /// Called under the operation lock, before open hands the descriptor to the worker.
    pub(super) fn track(
        &self,
        source: &AvailabilitySource,
        file: FileIdentity,
    ) -> Result<Arc<BodyReadLease>, BodyReadError> {
        let mut readers = self.readers.lock();
        readers.retain(|lease| lease.strong_count() != 0);
        readers.try_reserve(1).map_err(|_| {
            BodyReadError::Deferred(ivm::error::ExecutionDeferral::AllocationUnavailable.into())
        })?;
        let lease = Arc::new(BodyReadLease {
            height: source.height(),
            hash: source.block_hash(),
            file,
            released: AtomicBool::new(false),
        });
        readers.push(Arc::downgrade(&lease));
        Ok(lease)
    }

    /// Notify only readers of the exact removal. The operation lock serializes
    /// release with both admission and completion, including allocation retries.
    fn released(&self, height: u64, hash: Hash32, file: FileIdentity) {
        if cfg!(all(test, sumeragi_core_mutation = "HC828")) {
            return;
        }
        self.readers.lock().retain(|lease| {
            let Some(lease) = lease.upgrade() else {
                return false;
            };
            if lease.height != height || lease.hash != hash || lease.file != file {
                return true;
            }
            lease.released.store(true, Ordering::Release);
            true
        });
    }

    /// Some hosts keep the old name delete-pending until all its descriptors
    /// close. Let those reads drain before admitting another read of that name.
    pub(super) fn wait_for_removal(&self, source: &AvailabilitySource) -> io::Result<()> {
        if self
            .readers
            .lock()
            .iter()
            .filter_map(Weak::upgrade)
            .any(|lease| {
                lease.height == source.height()
                    && lease.hash == source.block_hash()
                    && lease.is_released()
            })
        {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        Ok(())
    }

    pub(super) fn revalidate(&self) -> io::Result<()> {
        self.directory.require_same_lock(LOCK_NAME, &self.lock)
    }
    fn retain(&self) -> io::Result<Self> {
        self.revalidate()?;
        let original = Self {
            directory: self.directory.retain()?,
            lock: self.lock.try_clone()?,
            readers: Arc::clone(&self.readers),
        };
        original.revalidate()?;
        Ok(original)
    }
    pub(super) fn lock(&self) -> io::Result<File> {
        self.revalidate()?;
        // A new open is required: a duplicate of one locked description would not serialize
        // cooperative operations. Never create or replace this already selected lock file.
        let operation = self.directory.open_existing_lock(LOCK_NAME)?;
        self.directory.require_same_lock(LOCK_NAME, &operation)?;
        self.revalidate()?;
        operation.lock()?;
        self.directory.require_same_lock(LOCK_NAME, &operation)?;
        self.revalidate()?;
        Ok(operation)
    }
}

/// Sum body sizes under the original operation lock, streaming every original child.
/// At open, also remove staged files and sync every body that is visible: a process that died
/// between a publication and its directory sync leaves one that no write would sync again.
fn scan(custody: &BodyReadCustody, open: bool) -> io::Result<u64> {
    let mut total = 0u64;
    custody.directory.visit_entries(|name| {
        custody.revalidate()?;
        if parse_height(&name.to_string_lossy()).is_none() {
            return Ok(());
        }
        let height = custody.directory.open_child(name)?;
        height.visit_entries(|name| {
            custody.revalidate()?;
            let file = height
                .open_regular_optional(name)?
                .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
            let length = file.metadata()?.len();
            height.require_same_regular_file(name, &file)?;
            drop(file);
            if name.to_string_lossy().ends_with(TEMP_SUFFIX) {
                if open {
                    height.remove_regular(name)?;
                }
            } else {
                total = total.checked_add(length).ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidData, "body storage size overflow")
                })?;
            }
            Ok(())
        })?;
        if open { height.sync() } else { Ok(()) }
    })?;
    custody.revalidate()?;
    Ok(total)
}

impl FileBodyStore {
    /// Open (creating if needed) the body store of `instance` under `root`, hashing blocks
    /// with `hasher` (the node's `H`).
    ///
    /// # Errors
    /// An I/O failure.
    pub fn open(
        root: &Path,
        instance: &Hash32,
        hasher: SharedCrypto,
        limits: BodyLimits,
        execution_budget: AllocationBudget,
    ) -> io::Result<Self> {
        Self::open_with_faults(
            root,
            instance,
            hasher,
            limits,
            execution_budget,
            Arc::new(NoFaults),
        )
    }

    /// [`FileBodyStore::open`] with a fault-injection hook.
    ///
    /// # Errors
    /// An I/O failure.
    pub fn open_with_faults(
        root: &Path,
        instance: &Hash32,
        hasher: SharedCrypto,
        limits: BodyLimits,
        execution_budget: AllocationBudget,
        faults: Arc<dyn Faults>,
    ) -> io::Result<Self> {
        let dir = root.join("bodies").join(hex::encode(instance.0));
        durable_artifact::establish_dir(&*faults, &dir)?;
        let directory = OwnerDirectory::open(&dir)?;
        let lock = directory.open_lock(LOCK_NAME)?;
        let custody = BodyReadCustody {
            directory,
            lock,
            readers: Arc::default(),
        };
        // This pin stays unlocked. The distinct operation descriptor owns initialization.
        let _guard = custody.lock()?;
        // `establish_dir` flushed what an earlier process of this node completed here. What it
        // left incomplete becomes durable, like every body, with the next safety record.
        iroha_fs::defer_syncs(|| scan(&custody, true))?;
        custody.revalidate()?;
        Ok(Self {
            dir,
            custody,
            hasher,
            faults,
            limits,
            capacity: BodyCapacity::sized(limits.max_bytes),
            instance: *instance,
            execution_budget,
            pending_write: Mutex::new(None),
            retirement_through: AtomicU64::new(0),
        })
    }

    /// The directory of this instance's bodies.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The file of the body of `(height, block_hash)`.
    pub fn body_path(&self, height: u64, block_hash: &Hash32) -> PathBuf {
        self.dir
            .join(height_name(height))
            .join(hex::encode(block_hash.0))
    }

    /// Total visible body bytes, including publication awaiting a successful durability retry.
    ///
    /// # Errors
    /// A lock or directory-read failure. Accounting errors are never treated as free space.
    pub fn bytes(&self) -> io::Result<u64> {
        let _guard = self.custody.lock()?;
        scan(&self.custody, false)
    }

    /// The stored records `(height, block hash, file bytes)`, ascending (temporary files of an
    /// interrupted write are not records).
    ///
    /// # Errors
    /// A lock or directory-read failure.
    pub fn stored(&self) -> io::Result<Vec<(u64, Hash32, u64)>> {
        let _guard = self.custody.lock()?;
        let mut stored = Vec::new();
        self.custody.directory.visit_entries(|name| {
            self.custody.revalidate()?;
            let Some(height) = parse_height(&name.to_string_lossy()) else {
                return Ok(());
            };
            let directory = self.custody.directory.open_child(name)?;
            directory.visit_entries(|name| {
                self.custody.revalidate()?;
                let name_text = name.to_string_lossy();
                let mut hash = [0_u8; 32];
                if name_text.ends_with(TEMP_SUFFIX)
                    || hex::decode_to_slice(name_text.as_bytes(), &mut hash).is_err()
                {
                    return Ok(());
                }
                let file = directory
                    .open_regular_optional(name)?
                    .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
                let length = file.metadata()?.len();
                directory.require_same_regular_file(name, &file)?;
                stored.push((height, Hash32(hash), length));
                Ok(())
            })
        })?;
        self.custody.revalidate()?;
        stored.sort_unstable();
        Ok(stored)
    }

    /// The heights that hold bodies, ascending.
    ///
    /// # Errors
    /// An I/O failure.
    pub fn heights(&self) -> io::Result<Vec<u64>> {
        let _guard = self.custody.lock()?;
        let mut heights = Vec::new();
        self.custody.directory.visit_entries(|name| {
            self.custody.revalidate()?;
            if let Some(height) = parse_height(&name.to_string_lossy()) {
                self.custody.directory.open_child(name)?.revalidate()?;
                heights.push(height);
            }
            Ok(())
        })?;
        self.custody.revalidate()?;
        heights.sort_unstable();
        Ok(heights)
    }
}

impl FileBodyStore {
    /// Run one operation as a custody transaction (`iroha_fs::custody_transaction`): the store's
    /// complete ancestry is checked at its start and before its result leaves. Each step in
    /// between works on names below held directories, so a changed ancestor cannot redirect it.
    fn in_custody<T>(&self, operation: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
        iroha_fs::custody_transaction(|| {
            self.custody.directory.join_custody_transaction()?;
            operation()
        })
    }
}

impl BodyStore for FileBodyStore {
    fn put(&self, block_hash: &Hash32, body: &AvailableBody) -> io::Result<()> {
        if body.header().instance != self.instance
            || body.header().hash(&*self.hasher) != *block_hash
            || !body.admitted_to(&self.execution_budget)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "body identity or original pool mismatch",
            ));
        }
        let timing = StoreTiming::start("body", self.instance, body.header().height);
        // Preparation and final byte retirement can refund this original pool. Every
        // physical guard must retire before an arbitrary waiter can reenter the store.
        self.execution_budget
            .with_deferred_refund_notifications(|_| {
                let mut pending = self.in_custody(|| {
                    self.custody.revalidate()?;
                    let mut pending = self.pending_write.lock();
                    // A failed publication whose height has since been retired by the applied
                    // height is abandoned: the persistence queue dropped its write with the
                    // prune. The next body may already precede that prune in the queue.
                    // Application permits dropping the pending bytes here. Only the actual
                    // prune publishes retirement authority to readers.
                    #[cfg(not(all(test, sumeragi_core_mutation = "HC824")))]
                    if pending.as_ref().is_some_and(|original| {
                        original.prepared.body() != body
                            && original.prepared.body().header().height
                                <= self
                                    .retirement_through
                                    .load(Ordering::Acquire)
                                    .max(self.capacity.applied_before_write())
                    }) {
                        *pending = None;
                    }
                    if let Some(original) = pending.as_ref() {
                        if original.prepared.body() != body {
                            return Err(io::Error::new(
                                io::ErrorKind::WouldBlock,
                                "another original body awaits durable publication",
                            ));
                        }
                    } else {
                        *pending = Some(PendingBodyPublication {
                            prepared: PreparedBodyWrite::new(body.clone()),
                            directory: None,
                        });
                    }
                    let original = pending.as_mut().expect("original prepared body retained");
                    if let Some(directory) = &original.directory {
                        directory.revalidate()?;
                    }
                    let bytes = original
                        .prepared
                        .prepare(&self.execution_budget)
                        .map_err(io::Error::other)?;
                    let len = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
                    if len > MAX_BODY_FILE_BYTES as u64 {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "body exceeds the read limit",
                        ));
                    }
                    let _guard = self.custody.lock()?;
                    let height = height_name(body.header().height);
                    let name = hex::encode(block_hash.0);
                    let candidate = if original.directory.is_none() {
                        self.custody.directory.open_child_optional(&height)?
                    } else {
                        None
                    };
                    let held = match original.directory.as_ref().or(candidate.as_ref()) {
                        Some(directory) => {
                            durable_artifact::check_exact_in(directory, &name, bytes)?
                        }
                        None => false,
                    };
                    if !held
                        && scan(&self.custody, false)?
                            .checked_add(len)
                            .is_none_or(|total| total > self.capacity.limit())
                    {
                        return Err(io::Error::new(
                            io::ErrorKind::StorageFull,
                            "sumeragi body store is full",
                        ));
                    }
                    let display = self.dir.join(&height);
                    // Publication syncs the file, the height directory and its retained parent in
                    // this order, including on retry after a partial write. The body only has to
                    // precede the safety record that covers it, whose write makes it durable.
                    iroha_fs::defer_syncs(|| {
                        if original.directory.is_none() {
                            if let Some(directory) = candidate {
                                original.directory = Some(directory);
                            } else {
                                self.faults.before(FsStep::CreateDir, &display)?;
                                self.custody.revalidate()?;
                                original.directory =
                                    Some(self.custody.directory.ensure_child(&height)?);
                            }
                        }
                        durable_artifact::publish_in(
                            &*self.faults,
                            original
                                .directory
                                .as_ref()
                                .expect("retained publication height"),
                            &display,
                            &name,
                            bytes,
                            || self.custody.revalidate(),
                        )
                    })?;
                    self.custody.revalidate()?;
                    Ok(pending)
                })?;
                *pending = None;
                StoreTiming::succeeded(timing);
                Ok(())
            })
    }

    fn prune_through(&self, height: u64) -> io::Result<()> {
        let timing = StoreTiming::start("prune", self.instance, height);
        // Match put's pending-owner then operation-lock order. Explicit retirement releases
        // the height handle only; the pending original bytes and their funding stay until the
        // next `put` of a different body, which finds the retired height and drops them.
        let mut pending = self.pending_write.lock();
        self.in_custody(|| {
            let _guard = self.custody.lock()?;
            // Publish local applied-height authority before removing any path. An open
            // read may race with removal, but must still verify the same source again
            // in committed storage. This frontier is never inferred from disk absence.
            self.retirement_through.fetch_max(height, Ordering::Release);
            if let Some(original) = pending.as_mut()
                && original.prepared.body().header().height <= height
            {
                original.directory = None;
            }
            // A crash may undo the removal until the next record write makes it durable. The next
            // applied height then prunes these bodies, as it does after a crash just before this.
            iroha_fs::defer_syncs(|| -> io::Result<()> {
                let mut parent_synced = false;
                self.custody.directory.visit_entries(|name| {
                    self.custody.revalidate()?;
                    let Some(h) = parse_height(&name.to_string_lossy()) else {
                        return Ok(());
                    };
                    if h > height {
                        return Ok(());
                    }
                    let directory = self.custody.directory.open_child(name)?;
                    self.faults.before(FsStep::Remove, &self.dir.join(name))?;
                    self.custody.revalidate()?;
                    directory.visit_entries(|body| {
                        self.custody.revalidate()?;
                        directory.unlink_regular(body, |_| ())?;
                        Ok(())
                    })?;
                    directory.sync()?;
                    self.custody.revalidate()?;
                    // remove_empty syncs this exact retained parent after unlink. Each
                    // later height removal does the same under the operation lock.
                    directory.remove_empty()?;
                    parent_synced = true;
                    Ok(())
                })?;
                self.faults.before(FsStep::SyncDir, &self.dir)?;
                self.custody.revalidate()?;
                if !parent_synced {
                    // Even an empty scan may be retrying an unlink whose parent sync
                    // failed. Never carry success across calls or infer it from absence.
                    #[cfg(test)]
                    tests::PRUNE_PARENT_REPAIRS.set(tests::PRUNE_PARENT_REPAIRS.get() + 1);
                    self.custody.directory.sync()?;
                }
                Ok(())
            })?;
            self.custody.revalidate()
        })?;
        StoreTiming::succeeded(timing);
        Ok(())
    }

    fn release(&self, height: u64, hashes: &[Hash32]) -> io::Result<()> {
        let timing = StoreTiming::start("release", self.instance, height);
        // Same owner order as `put`. The persistence queue performs a release only after every
        // earlier write, so no pending original is one of these bodies.
        let _pending = self.pending_write.lock();
        self.in_custody(|| {
            let _guard = self.custody.lock()?;
            let name = height_name(height);
            let Some(directory) = self.custody.directory.open_child_optional(&name)? else {
                return Ok(());
            };
            let display = self.dir.join(&name);
            self.faults.before(FsStep::Remove, &display)?;
            let late = cfg!(all(test, sumeragi_core_mutation = "HC829"));
            let mut unlinked = Vec::new();
            for hash in hashes {
                self.custody.revalidate()?;
                // A retry after a failed directory sync can see an absent name and
                // cannot recover the removed identity. Notify at the validated unlink.
                directory.unlink_regular(hex::encode(hash.0), |file| {
                    if late {
                        unlinked.push((*hash, file));
                    } else {
                        self.custody.released(height, *hash, file);
                    }
                })?;
            }
            // One sync serves the whole release. This lock also admits every body read, so a sync
            // for each file would stop serving for as long as a full store takes to flush one by
            // one. The sync also covers a retry where all the requested names are already absent.
            // It is deferred: every removal persists before a later body can take the released
            // space. A crash before that can bring back any of these bodies. Each was releasable
            // by itself, and the restart inventory counts it again.
            self.faults.before(FsStep::SyncDir, &display)?;
            self.custody.revalidate()?;
            iroha_fs::defer_syncs(|| directory.sync())?;
            for (hash, file) in unlinked {
                self.custody.released(height, hash, file);
            }
            self.custody.revalidate()
        })?;
        StoreTiming::succeeded(timing);
        Ok(())
    }

    fn retirement_authorized(&self, height: u64) -> bool {
        height > 0 && height <= self.retirement_through.load(Ordering::Acquire)
    }

    fn custody(&self) -> io::Result<BodyCustody> {
        Ok(BodyCustody {
            capacity: self.capacity.clone(),
            stored: self.stored()?,
        })
    }
}

impl BodyReader for FileBodyStore {
    fn begin_read(
        &self,
        source: AvailabilitySource,
    ) -> Result<Box<dyn BodyReadJob>, BodyReadError> {
        if source.instance() != self.instance {
            return Err(BodyReadError::Io(io::Error::new(
                io::ErrorKind::InvalidInput,
                "body read source belongs to another instance",
            )));
        }
        Ok(Box::new(FileBodyRead::open(
            self.custody.retain().map_err(BodyReadError::Io)?,
            source,
            MAX_BODY_FILE_BYTES,
            self.execution_budget.clone(),
        )?))
    }
}

#[cfg(test)]
#[path = "bodies/tests.rs"]
mod tests;
