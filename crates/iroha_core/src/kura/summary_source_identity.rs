// Identity of the canonical journals that derived block summaries may reuse.
//
// Torii caches per-block summaries in memory and reuses one only while its canonical
// source is unchanged. A block store's own tail append writes past every committed
// frame, so it keeps earlier sources; every other change to the journals does not.
// The store therefore records the journal image after each observation and after each
// of its own tail appends, all under the block-store lock. An observation that finds a
// different image (a write the store did not make, a replaced journal, or one of the
// store's own non-append writes, which forget the recorded image) advances the epoch.
// A reopened store gets a new nonce, so nothing derived from an earlier store survives.

/// Process-wide source of block-store nonces; every opened store takes the next one.
static NEXT_SUMMARY_SOURCE_NONCE: AtomicU64 = AtomicU64::new(1);

/// The block store's summary-source state, owned by and mutated under the store lock.
#[derive(Debug, Clone, Copy)]
struct SummarySourceIdentity {
    /// Distinguishes this open store from any other over the same files.
    nonce: u64,
    /// Advances whenever the journals change other than by this store's own tail append.
    epoch: u64,
    /// Journal image the store last observed or wrote itself; `None` forces a new epoch.
    expected: Option<[u8; 32]>,
}

/// The summary-source identity one read observed under the block-store lock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SummarySourceStamp {
    nonce: u64,
    epoch: u64,
}

impl SummarySourceIdentity {
    fn new() -> Self {
        Self {
            nonce: NEXT_SUMMARY_SOURCE_NONCE.fetch_add(1, Ordering::Relaxed),
            epoch: 0,
            expected: None,
        }
    }
}

impl Kura {
    /// Digest of everything about the four journals that any write changes: each file's
    /// canonical path, object identity, link count, length and modification and change
    /// times, and its directory's object identity. Directory times are left out because
    /// sibling publications advance them without touching a journal. `None` when this
    /// platform cannot identify the files.
    fn summary_source_image(journals: &StableCanonicalBlockStoreMetadata) -> Option<[u8; 32]> {
        let mut digest = blake3::Hasher::new();
        digest.update(b"iroha-canonical-summary-image-v1");
        for journal in [
            &journals.data,
            &journals.index,
            &journals.hashes,
            &journals.commit_marker,
        ] {
            Self::summary_source_path(&mut digest, &journal.canonical_path);
            Self::summary_source_file_image(&mut digest, &journal.file)?;
            Self::summary_source_object(&mut digest, &journal.directory)?;
        }
        Some(*digest.finalize().as_bytes())
    }

    /// Hash a canonical journal path with its length, so adjacent paths cannot collide.
    fn summary_source_path(digest: &mut blake3::Hasher, path: &Path) {
        let bytes = path.as_os_str().as_encoded_bytes();
        digest.update(&(bytes.len() as u64).to_le_bytes());
        digest.update(bytes);
    }

    /// Hash the object identity (device and inode) of a journal or its directory.
    #[cfg(unix)]
    fn summary_source_object(digest: &mut blake3::Hasher, metadata: &SecureMetadata) -> Option<()> {
        use std::os::unix::fs::MetadataExt as _;
        digest.update(&metadata.dev().to_le_bytes());
        digest.update(&metadata.ino().to_le_bytes());
        Some(())
    }
    #[cfg(windows)]
    fn summary_source_object(digest: &mut blake3::Hasher, metadata: &SecureMetadata) -> Option<()> {
        digest.update(&u64::from(metadata.volume_serial_number()?).to_le_bytes());
        digest.update(&metadata.file_index()?.to_le_bytes());
        Some(())
    }
    #[cfg(all(not(unix), not(windows)))]
    fn summary_source_object(
        _digest: &mut blake3::Hasher,
        _metadata: &SecureMetadata,
    ) -> Option<()> {
        None
    }

    /// Hash a journal file's identity together with every attribute a write changes.
    #[cfg(unix)]
    fn summary_source_file_image(
        digest: &mut blake3::Hasher,
        metadata: &SecureMetadata,
    ) -> Option<()> {
        use std::os::unix::fs::MetadataExt as _;
        Self::summary_source_object(digest, metadata)?;
        for value in [metadata.nlink(), metadata.len()] {
            digest.update(&value.to_le_bytes());
        }
        for value in [
            metadata.mtime(),
            metadata.mtime_nsec(),
            metadata.ctime(),
            metadata.ctime_nsec(),
        ] {
            digest.update(&value.to_le_bytes());
        }
        Some(())
    }
    #[cfg(windows)]
    fn summary_source_file_image(
        digest: &mut blake3::Hasher,
        metadata: &SecureMetadata,
    ) -> Option<()> {
        Self::summary_source_object(digest, metadata)?;
        for value in [
            u64::from(metadata.number_of_links()?),
            metadata.file_size(),
            metadata.creation_time(),
            metadata.last_write_time(),
        ] {
            digest.update(&value.to_le_bytes());
        }
        Some(())
    }
    #[cfg(all(not(unix), not(windows)))]
    fn summary_source_file_image(
        _digest: &mut blake3::Hasher,
        _metadata: &SecureMetadata,
    ) -> Option<()> {
        None
    }

    /// A journal's byte length as its metadata reports it.
    #[cfg(not(windows))]
    fn summary_source_len(metadata: &SecureMetadata) -> Option<u64> {
        Some(metadata.len())
    }
    #[cfg(windows)]
    fn summary_source_len(metadata: &SecureMetadata) -> Option<u64> {
        Some(metadata.file_size())
    }

    /// Whether `after` is exactly `before` plus one appended block at `start_height`
    /// whose new slot is `slot`: the same journal objects, one more index entry and
    /// hash, and an inline frame written at the previous end of the data journal (an
    /// evicted frame leaves the data journal as it was). Any other growth means bytes
    /// were written that this append did not account for.
    fn summary_source_extends_exactly(
        before: &StableCanonicalBlockStoreMetadata,
        after: &StableCanonicalBlockStoreMetadata,
        slot: &BlockIndex,
        start_height: u64,
    ) -> bool {
        let len = |metadata: &SecureMetadata| Self::summary_source_len(metadata);
        let Some(next) = start_height.checked_add(1) else {
            return false;
        };
        let data_extends = if slot.is_evicted() {
            len(&after.data.file) == len(&before.data.file)
        } else {
            len(&before.data.file) == Some(slot.start)
                && len(&after.data.file) == slot.start.checked_add(slot.length)
        };
        Self::native_frame_journal_objects_unchanged(before, after)
            && data_extends
            && len(&after.index.file) == next.checked_mul(BlockIndex::SIZE)
            && len(&after.hashes.file) == next.checked_mul(SIZE_OF_BLOCK_HASH)
    }
}

impl BlockStore {
    /// Forget the recorded journal image before a write other than a tail append, so the
    /// next observation advances the epoch however coarse the file timestamps are.
    fn invalidate_summary_source(&mut self) {
        self.summary_source.expected = None;
    }

    /// Stamp a read with the journals' summary-source identity. `journals` must have been
    /// captured under this same store lock. A different image than the recorded one
    /// advances the epoch and becomes the new record.
    fn observe_summary_source(
        &mut self,
        journals: &StableCanonicalBlockStoreMetadata,
    ) -> Option<SummarySourceStamp> {
        let image = Kura::summary_source_image(journals);
        if image.is_none() || image != self.summary_source.expected {
            self.summary_source.epoch = self.summary_source.epoch.wrapping_add(1);
            self.summary_source.expected = image;
        }
        image.map(|_| SummarySourceStamp {
            nonce: self.summary_source.nonce,
            epoch: self.summary_source.epoch,
        })
    }

    /// Remove the recorded image before a write; only a verified tail append restores it.
    fn take_summary_source_image(&mut self) -> Option<[u8; 32]> {
        self.summary_source.expected.take()
    }

    /// Record the image this store's own completed tail append left.
    fn rearm_summary_source(&mut self, image: Option<[u8; 32]>) {
        self.summary_source.expected = image;
    }

    /// A write at `start_height` only extends the store: nothing is pending, the durable
    /// marker ends there, and the index and hash journals (as captured in `journals`) hold
    /// exactly `start_height` whole entries, with no partial entry past them.
    fn is_pure_tail_append(
        &self,
        start_height: u64,
        journals: &StableCanonicalBlockStoreMetadata,
    ) -> bool {
        self.commit_marker_pending.is_none()
            && self.commit_marker_count == start_height
            && Kura::summary_source_len(&journals.index.file)
                == start_height.checked_mul(BlockIndex::SIZE)
            && Kura::summary_source_len(&journals.hashes.file)
                == start_height.checked_mul(SIZE_OF_BLOCK_HASH)
    }

    #[cfg(test)]
    fn summary_source_for_tests(&self) -> SummarySourceIdentity {
        self.summary_source
    }
}
