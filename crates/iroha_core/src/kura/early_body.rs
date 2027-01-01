//! Write an executed block's body to its final place before its certificate arrives.
//!
//! A sealed execution fixes every byte of its stored frame except the frame header and the
//! last field, the commit certificate. One helper thread per store writes the fixed bytes
//! above the committed journals while validation finishes and the committee votes. The append
//! waits for that thread and then writes only the header and the certificate field. Its
//! hash, index, marker and syncs do not change, so a block becomes durable exactly when it
//! did without an early body.
//!
//! Until the append, no reader sees these bytes: the commit marker does not count them and
//! [`BlockStore::published_data_len`] ends before them. A clean stop or the next start cuts
//! them off like the bytes of an interrupted append. They serve only the same height and
//! offset and the same certificate-free identity, measured at the seal. In every other case
//! the append writes the whole frame.

use super::{
    BlockIndex, BlockStore, CanonicalPhysicalOperation, Error, FsyncTarget, Kura, Result,
    SIZE_OF_BLOCK_HASH, SignedBlock, order_before_marker,
    retained_result::{self, Opening, ResultHandle},
};
use iroha_crypto::Hash;
use iroha_data_model::account::address::{ChainDiscriminantGuard, chain_discriminant};
use iroha_logger::prelude::*;
use iroha_sumeragi::availability::PayloadBytes;
use parking_lot::Mutex;
use std::{
    io::{Seek, SeekFrom, Write},
    path::PathBuf,
    sync::Arc,
    thread::JoinHandle,
    time::Instant,
};

/// The thread and the additional sync cost a smaller block more than they save it.
const MIN_BYTES: u64 = 1024 * 1024;
/// Longest write under the block-store lock. Readers get their turn between two pieces.
const PIECE_BYTES: usize = 4 * 1024 * 1024;
/// Room that a finite disk limit must leave for the certificate and the append's metadata.
const APPEND_ROOM_BYTES: u64 = 1024 * 1024;

/// The only helper thread of one store.
#[derive(Debug)]
pub(crate) struct EarlyBodies {
    /// Held while joining, so every caller of [`Self::settle`] returns after the write ended.
    job: Mutex<Option<JoinHandle<()>>>,
    /// Lets one program measure and compare both ways of writing a block.
    #[cfg(any(test, feature = "iroha-core-tests"))]
    min_bytes: std::sync::atomic::AtomicU64,
}

impl Default for EarlyBodies {
    fn default() -> Self {
        Self {
            job: Mutex::new(None),
            #[cfg(any(test, feature = "iroha-core-tests"))]
            min_bytes: std::sync::atomic::AtomicU64::new(MIN_BYTES),
        }
    }
}

impl EarlyBodies {
    /// Smallest frame that is written early.
    fn min_bytes(&self) -> u64 {
        let _ = self;
        #[cfg(any(test, feature = "iroha-core-tests"))]
        return self.min_bytes.load(std::sync::atomic::Ordering::Relaxed);
        #[cfg(not(any(test, feature = "iroha-core-tests")))]
        MIN_BYTES
    }

    /// Wait until no early body is being written. Call this without any store lock.
    pub(crate) fn settle(&self) {
        let mut job = self.job.lock();
        // The last owner of a store can be its own helper, which must not wait for itself.
        if let Some(job) = job.take()
            && job.thread().id() != std::thread::current().id()
        {
            // A panicked helper leaves an unfinished record, which no append uses.
            let _ = job.join();
        }
    }
}

/// Where one early body lies and which execution it belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Slot {
    /// One-based height of the block.
    height: u64,
    /// Offset of its frame in the data file.
    start: u64,
    /// Certificate-free length and hash measured at the seal.
    identity: (u64, Hash),
}

/// The bytes above the last indexed frame that belong to an execution without certificate.
#[derive(Debug)]
pub(super) struct EarlyBody {
    slot: Slot,
    /// Present only after every byte was written and synced.
    opening: Option<Opening>,
}

/// Everything the helper needs. It shares the sealed image and never takes it.
struct Job {
    kura: Arc<Kura>,
    image: ResultHandle,
    source: PayloadBytes,
    signatures: Vec<u8>,
    height: u64,
    identity: (u64, Hash),
    chain: u16,
}

impl Job {
    fn run(self) {
        let _chain = ChainDiscriminantGuard::enter(self.chain);
        let Self {
            kura,
            image,
            source,
            signatures,
            height,
            identity,
            ..
        } = self;
        let sealed = retained_result::uncertified(&image, &signatures, source.as_slice(), identity);
        // The append withdraws the image, and an abandoned execution releases it.
        drop((image, source, signatures));
        let Some((frame, opening)) = sealed else {
            return;
        };
        if let Err(error) = kura.write_early_body(height, &frame, opening) {
            warn!(
                height,
                ?error,
                "could not write a block body before its certificate"
            );
        }
    }
}

impl Kura {
    /// Write the body of a block whose execution was just sealed, beside its remaining
    /// validation. `identity` is the measurement of this very seal and `source` the signed
    /// proposal that the seal compared. Every refusal leaves the block to its ordinary append.
    pub(crate) fn begin_early_body(
        self: &Arc<Self>,
        block: &SignedBlock,
        identity: (u64, Hash),
        image: &ResultHandle,
        source: PayloadBytes,
    ) {
        let height = block.header().height().get();
        if identity.0 < self.early_bodies.min_bytes()
            || height < 2
            || block.commit_certificate().is_some()
            || self.store_root.as_os_str().is_empty()
        {
            return;
        }
        let Some(mut job) = self.early_bodies.job.try_lock() else {
            return;
        };
        if job.as_ref().is_some_and(|job| !job.is_finished()) {
            return;
        }
        if let Some(finished) = job.take() {
            let _ = finished.join();
        }
        let Some(signatures) = retained_result::bare(&block.storage_signatures()) else {
            return;
        };
        let work = Job {
            kura: Arc::clone(self),
            image: image.clone(),
            source,
            signatures,
            height,
            identity,
            chain: chain_discriminant(),
        };
        *job = std::thread::Builder::new()
            .name("early-body".to_owned())
            .spawn(move || work.run())
            .ok();
    }

    /// Wait until no early body is being written. Call this without any store lock.
    pub(crate) fn settle_early_body(&self) {
        self.early_bodies.settle();
    }

    /// Choose between writing large bodies early and writing every block at its append.
    #[cfg(any(test, feature = "iroha-core-tests"))]
    pub fn set_smallest_early_body_for_testing(&self, bytes: Option<u64>) {
        self.early_bodies.min_bytes.store(
            bytes.unwrap_or(u64::MAX),
            std::sync::atomic::Ordering::Relaxed,
        );
    }

    /// Count the appends of this store that finished an early body.
    #[cfg(any(test, feature = "iroha-core-tests"))]
    pub fn early_bodies_finished_for_testing(&self) -> usize {
        self.block_store.lock().early_bodies_finished
    }

    /// Bytes above the published data that an append replaces or finishes. Disk use counts
    /// them once they are written, and the append's own requirement counts them again.
    pub(super) fn early_tail_bytes(&self) -> Result<u64> {
        let mut store = self.block_store.lock();
        if store.early_body.is_none() {
            return Ok(0);
        }
        Ok(store
            .data_file_len()?
            .saturating_sub(store.published_data_len()?))
    }

    /// Write and sync the bytes before the certificate field, unless the store must refuse them.
    pub(super) fn write_early_body(
        &self,
        height: u64,
        frame: &[u8],
        opening: Opening,
    ) -> Result<()> {
        self.durable_mutation_authorized()?;
        self.ensure_prune_recovery_not_required()?;
        if self.max_disk_usage_bytes != 0 {
            // Near the limit the append decides alone, with its exact requirement.
            let room = u64::try_from(frame.len())?
                .saturating_add(height.saturating_mul(BlockIndex::SIZE + SIZE_OF_BLOCK_HASH))
                .saturating_add(APPEND_ROOM_BYTES);
            let projected = self.kura_total_disk_usage_bytes()?.saturating_add(room);
            if projected > self.max_disk_usage_bytes {
                return Ok(());
            }
        }
        // One writer at a time, in the store's lock order.
        let _writer = self.lock_block_store_for_write();
        let Some(slot) = self
            .block_store
            .lock()
            .reserve_early_body(height, opening.identity())?
        else {
            return Ok(());
        };
        let body = frame
            .get(..usize::try_from(opening.end())?)
            .unwrap_or_default();
        let mut start = slot.start;
        for piece in body.chunks(PIECE_BYTES) {
            if !self.write_early_piece(slot, start, piece)? {
                return Ok(());
            }
            start = start.saturating_add(u64::try_from(piece.len())?);
        }
        self.sync_early_body(slot, opening)
    }

    /// Write one piece. `false` means that another owner has withdrawn the reservation. A
    /// failed write gives its space back.
    fn write_early_piece(&self, slot: Slot, start: u64, piece: &[u8]) -> Result<bool> {
        let mut store = self.block_store.lock();
        if !store.holds_early_body(&slot) {
            return Ok(false);
        }
        self.account_early_change(&mut store, slot.height, |store| {
            let written = store.ensure_data_file().and_then(|file| {
                file.try_io(|file| {
                    file.seek(SeekFrom::Start(start))?;
                    file.write_all(piece)?;
                    file.flush()
                })
            });
            #[cfg(test)]
            let written = if std::mem::take(&mut store.fail_next_early_write) {
                Err(Error::IO(
                    std::io::Error::other("injected early body write failure"),
                    store.path_to_blockchain.clone(),
                ))
            } else {
                written
            };
            if written.is_err() {
                // The first error is the one to report. The next append cuts these bytes too.
                let _ = store.withdraw_early_body();
            }
            written
        })?;
        Ok(true)
    }

    /// Change the unpublished end of the data file with the append's accounting.
    fn account_early_change(
        &self,
        store: &mut BlockStore,
        height: u64,
        change: impl FnOnce(&mut BlockStore) -> Result<()>,
    ) -> Result<()> {
        let before = Self::block_store_tracked_bytes(store);
        let accounting = self.begin_canonical_physical_mutation(
            store,
            CanonicalPhysicalOperation::Append {
                start_height: height.saturating_sub(1),
                block_count: 1,
            },
        );
        let changed = change(store);
        // An unmeasured change leaves the accounting open, which orders a new scan.
        if let (Ok(before), Ok(after)) = (before, Self::block_store_tracked_bytes(store)) {
            self.update_disk_usage_delta(before, after);
            accounting.finish();
        }
        changed
    }

    /// Cut off a body that never got its certificate, so that the next start finds a data file
    /// that ends with its last block and need not audit the whole chain. Call this at shutdown,
    /// without any store lock.
    pub(super) fn abandon_early_body(&self) -> Result<()> {
        self.settle_early_body();
        let _writer = self.lock_block_store_for_write();
        let mut store = self.block_store.lock();
        let Some(height) = store.early_body.as_ref().map(|early| early.slot.height) else {
            return Ok(());
        };
        // After a failed sync only a new start decides what the journals hold.
        store.ensure_journal_syncs_succeeded()?;
        self.account_early_change(&mut store, height, BlockStore::withdraw_early_body)
    }

    /// Start the device's write now. The append syncs the same file again before its marker.
    fn sync_early_body(&self, slot: Slot, opening: Opening) -> Result<()> {
        let (file, path, refused) = {
            let mut store = self.block_store.lock();
            if !store.holds_early_body(&slot) {
                return Ok(());
            }
            #[cfg(test)]
            let refused = store
                .fail_next_journal_sync
                .take_if(|target| *target == FsyncTarget::Data)
                .is_some();
            #[cfg(not(test))]
            let refused = false;
            let data = store.ensure_data_file()?;
            let path: PathBuf = data.path.clone();
            let file = data
                .file
                .try_clone()
                .map_err(|error| Error::IO(error, path.clone()))?;
            (file, path, refused)
        };
        let started = Instant::now();
        // Readers keep the store's lock available to them while the device writes.
        let synced = if refused {
            Err(std::io::Error::other("injected early body sync failure"))
        } else {
            order_before_marker(&file)
        };
        let mut store = self.block_store.lock();
        if !store.holds_early_body(&slot) {
            // Prune cut these bytes. No other byte of this file was waiting for a sync.
            return Ok(());
        }
        match synced {
            Ok(()) => {
                store
                    .fsync_telemetry
                    .record_success(FsyncTarget::Data, started.elapsed());
                if let Some(early) = &mut store.early_body {
                    early.opening = Some(opening);
                }
                Ok(())
            }
            Err(error) => {
                store
                    .fsync_telemetry
                    .record_failure(FsyncTarget::Data, Some(started.elapsed()));
                // §13.4 HC1126 forgets the failed sync of an early body. The kernel may drop
                // its pages and report the append's own sync as successful.
                store.journal_sync_failed = !cfg!(all(test, sumeragi_core_mutation = "HC1126"));
                Err(Error::IO(error, path))
            }
        }
    }
}

impl BlockStore {
    /// Length of the data file as its readers may use it, without an early body.
    pub(super) fn published_data_len(&mut self) -> Result<u64> {
        let len = self.data_file_len()?;
        Ok(self
            .early_body
            .as_ref()
            .map_or(len, |early| len.min(early.slot.start)))
    }

    /// Reserve the end of settled journals for the next height. A newer execution of the same
    /// height replaces the bytes of an older one.
    fn reserve_early_body(&mut self, height: u64, identity: (u64, Hash)) -> Result<Option<Slot>> {
        let parents = height.saturating_sub(1);
        // A marker that names every parent also keeps the first block of a new store out: a
        // start refuses data without a marker.
        if self.path_to_blockchain.as_os_str().is_empty()
            || self.read_only
            || parents == 0
            || self.commit_marker_count != parents
            || self.commit_marker_pending.is_some()
            || self.journal_sync_failed
            || self.deferred_da_recovery_fault.is_some()
            || self.da_block_rewrite_stage_path().exists()
            || self.eviction_compaction_stage_path().exists()
            || self.read_index_count()? != parents
            || self.read_hashes_count()? != parents
        {
            return Ok(None);
        }
        let start = self.append_start(parents)?;
        let replaces = self
            .early_body
            .as_ref()
            .is_some_and(|early| early.slot.start == start);
        if !replaces && self.data_file_len()? != start {
            return Ok(None);
        }
        let slot = Slot {
            height,
            start,
            identity,
        };
        self.early_body = Some(EarlyBody {
            slot,
            opening: None,
        });
        Ok(Some(slot))
    }

    fn holds_early_body(&self, slot: &Slot) -> bool {
        self.early_body
            .as_ref()
            .is_some_and(|early| early.slot == *slot)
    }

    /// The finished early body of this height, for the append's encoder to compare and close.
    pub(super) fn early_opening(&self, height: u64) -> Option<Opening> {
        self.early_body
            .as_ref()
            .filter(|early| early.slot.height == height)?
            .opening
    }

    /// Whether these journals hold the body that `identity` names at the append's own place.
    pub(super) fn can_finish_early_body(
        &mut self,
        height: u64,
        start: u64,
        identity: (u64, Hash),
    ) -> Result<bool> {
        let held = self.early_body.as_ref().is_some_and(|early| {
            early.opening.is_some()
                && early.slot
                    == Slot {
                        height,
                        start,
                        identity,
                    }
        });
        Ok(held && self.read_index_count()? == height.saturating_sub(1))
    }

    /// Give up an early body and its space, so that the data file ends with its last frame.
    pub(super) fn withdraw_early_body(&mut self) -> Result<()> {
        let Some(early) = self.early_body.take() else {
            return Ok(());
        };
        if cfg!(windows) {
            // Windows may refuse to shorten a file that is still mapped.
            self.invalidate_data_mmap();
        }
        self.ensure_data_file()?.try_io(|file| {
            if file.metadata()?.len() > early.slot.start {
                file.set_len(early.slot.start)?;
            }
            Ok(())
        })
    }
}
