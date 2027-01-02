//! Durable query-index status persisted alongside the block store.
//!
//! The aggregate DSL currently executes against live state, but Torii still
//! needs a durable notion of the latest query snapshot that survived restarts.
//! This journal stores the latest indexed block height and hash under the Kura
//! root so aggregate responses can report a stable snapshot marker.
//!
//! Consecutive hashed markers can share the same durable directory entry. A
//! segment starts with one complete Norito frame and grows only by appending
//! equally sized frames. Startup verifies the complete prefix. A short final
//! append has no authority and a complete damaged frame is an error. Creation,
//! restart and rollover always go through the synced temporary and directory.
#[cfg(unix)]
use super::journal_io::{JournalParent, journal_file_metadata_unchanged};
use super::journal_io::{journal_parent, open_journal_parent, read_bounded_journal_file};
use iroha_crypto::HashOf;
use iroha_data_model::block::BlockHeader;
use norito::{
    codec::{Decode, Encode},
    core::{Compression, Header, payload_padding_for_layout},
    decode_from_bytes, encode_canonical,
};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};
use thiserror::Error;
/// Snapshot of the latest durable query index state.
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::query::index_status::QueryIndexStatus")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Encode, Decode)]
pub struct QueryIndexStatus {
    /// Latest block height covered by the query index.
    pub indexed_height: u64,
    /// Latest block hash covered by the query index.
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub indexed_block_hash: Option<HashOf<BlockHeader>>,
}
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::query::index_status::PersistedQueryIndexStatus")]
struct PersistedQueryIndexStatus {
    version: u32,
    status: QueryIndexStatus,
}
/// Errors returned when loading or persisting the query-index status journal.
#[derive(Debug, Error)]
pub enum QueryIndexJournalError {
    /// Failed to read the persisted journal.
    #[error("failed to read query index journal {path}: {source}")]
    Read {
        /// Path that failed.
        path: PathBuf,
        /// Source error.
        #[source]
        source: std::io::Error,
    },
    /// Failed to decode the persisted journal.
    #[error("failed to decode query index journal {path}: {source}")]
    Decode {
        /// Path that failed.
        path: PathBuf,
        /// Source decode error.
        #[source]
        source: norito::core::Error,
    },
    /// Failed to write the journal to disk.
    #[error("failed to persist query index journal {path}: {source}")]
    Write {
        /// Path that failed.
        path: PathBuf,
        /// Source error.
        #[source]
        source: std::io::Error,
    },
    /// Failed to encode the journal payload.
    #[error("failed to encode query index journal: {0}")]
    Encode(#[source] norito::core::Error),
    /// Persisted journal uses an unsupported version.
    #[error("unsupported query index journal version {version} at {path}")]
    UnsupportedVersion {
        /// Path for the journal.
        path: PathBuf,
        /// Unsupported version encountered.
        version: u32,
    },
}
/// Journal that records the latest query-index snapshot marker.
#[derive(Debug, Clone)]
pub struct QueryIndexJournal {
    path: PathBuf,
    status: QueryIndexStatus,
    // A clone has its own in-memory snapshot. Writes by clones share the
    // one file owner and cannot race an append against its replacement.
    #[cfg(unix)]
    append: std::sync::Arc<parking_lot::Mutex<Option<AppendTarget>>>,
}

/// Only a successfully promoted and synced file can seed this owner.
/// No file found by opening a path, including a restart, acquires this right.
#[cfg(unix)]
#[derive(Debug)]
struct AppendTarget {
    parent: JournalParent,
    file: fs::File,
    revision: fs::Metadata,
    bytes: Vec<u8>,
    height: u64,
    stride: usize,
}

#[cfg(unix)]
impl AppendTarget {
    /// Compare all retained bytes (at most 4 KiB), descriptor and named
    /// generation. A separate temporary could take precedence on restart.
    fn check(&self, path: &Path, temp: &Path) -> io::Result<fs::Metadata> {
        use std::os::unix::fs::FileExt as _;

        self.parent.verify()?;
        let opened = self.file.metadata()?;
        let mut actual = [0; QueryIndexJournal::JOURNAL_MAX_BYTES as usize];
        let actual = &mut actual[..self.bytes.len()];
        if opened.len() != self.bytes.len() as u64 {
            return Err(io::Error::other("query marker length changed"));
        }
        self.file.read_exact_at(actual, 0)?;
        if actual != self.bytes.as_slice()
            || !journal_file_metadata_unchanged(&opened, &fs::symlink_metadata(path)?)
            || !matches!(fs::symlink_metadata(temp), Err(err) if err.kind() == io::ErrorKind::NotFound)
        {
            return Err(io::Error::other("query marker binding changed"));
        }
        self.parent.verify()?;
        Ok(opened)
    }

    fn can_append(&self, height: u64, frame: &[u8]) -> bool {
        self.height.checked_add(1) == Some(height)
            && self.stride == frame.len()
            && self.bytes.len().saturating_add(frame.len())
                <= QueryIndexJournal::JOURNAL_MAX_BYTES as usize
            && same_frame_header(&self.bytes, frame)
    }

    fn append(&mut self, path: &Path, temp: &Path, height: u64, frame: &[u8]) -> io::Result<()> {
        let before = self.check(path, temp)?;
        if !journal_file_metadata_unchanged(&self.revision, &before) {
            return Err(io::Error::other("query marker changed since the last sync"));
        }
        // The original descriptor was created with O_APPEND. Never truncate
        // or seek over an acknowledged record, including after a short write.
        self.file.write_all(frame)?;
        iroha_fs::sync_file_deferred(&self.file)?;
        self.bytes.extend_from_slice(frame);
        self.revision = self.check(path, temp)?;
        self.height = height;
        Ok(())
    }
}

/// An append has the same header except for the payload checksum. For a torn
/// header, compare every available field byte with the first complete frame.
fn same_frame_header(first: &[u8], next: &[u8]) -> bool {
    let mut header = [0; Header::SIZE];
    header.copy_from_slice(&first[..Header::SIZE]);
    let len = next.len().min(Header::SIZE);
    header[..len].copy_from_slice(&next[..len]);
    let (Ok(a), Ok(b)) = (Header::read(first), Header::read(&header[..])) else {
        return false;
    };
    a.schema == b.schema
        && a.compression == b.compression
        && a.layout() == b.layout()
        && a.length == b.length
}

/// Closed deterministic recovery failures used only by real-file regression fixtures.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PromotionFailure {
    /// The initial rename fails while the main destination is absent.
    InitialRename,
    /// Removing an existing destination after a failed rename fails.
    RemoveExisting,
    /// The second rename fails after removing the destination.
    RetryRename,
    /// Opening the parent directory after promotion fails.
    OpenParent,
    /// Synchronizing the parent directory after promotion fails.
    SyncParent,
    /// Fail only the first rename, then execute every real fallback operation.
    InitialRenameForSuccessfulFallback,
}

/// Every recovery failure boundary in deterministic fixture order.
#[cfg(test)]
pub(crate) const PROMOTION_FAILURES: [PromotionFailure; 5] = [
    PromotionFailure::InitialRename,
    PromotionFailure::RemoveExisting,
    PromotionFailure::RetryRename,
    PromotionFailure::OpenParent,
    PromotionFailure::SyncParent,
];

#[cfg(test)]
std::thread_local! {
    static PROMOTION_FAILURE: std::cell::Cell<Option<PromotionFailure>> = const { std::cell::Cell::new(None) };
}

impl QueryIndexJournal {
    /// Filename used to persist query index status next to the block store.
    pub const JOURNAL_FILE: &'static str = "query-index-status.norito";
    const JOURNAL_VERSION: u32 = 1;
    /// Maximum encoded bytes in one journal, including every appended marker.
    pub(crate) const JOURNAL_MAX_BYTES: u64 = 4 * 1024;
    /// Build the canonical journal path under the provided root.
    #[must_use]
    pub fn journal_path(root: &Path) -> PathBuf {
        if root.as_os_str().is_empty() {
            PathBuf::new()
        } else {
            root.join(Self::JOURNAL_FILE)
        }
    }
    /// Construct a fresh journal with no indexed state.
    #[must_use]
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            status: QueryIndexStatus::default(),
            #[cfg(unix)]
            append: Default::default(),
        }
    }
    /// Load a journal from disk, preferring a valid temp file when present.
    ///
    /// Missing files are treated as an empty journal.
    ///
    /// # Errors
    ///
    /// Returns [`QueryIndexJournalError`] when persistence fails.
    pub fn load(path: impl Into<PathBuf>) -> Result<Self, QueryIndexJournalError> {
        let path = path.into();
        let mut journal = Self::new(path.clone());
        let tmp_path = Self::temp_path(&path);
        if path.as_os_str().is_empty() {
            return Ok(journal);
        }
        let main = Self::read_marker(&path, false).transpose();
        let tmp = Self::read_marker(&tmp_path, true).transpose();
        let (persisted, promote) = match (tmp, main) {
            (None, None) => return Ok(journal),
            (Some(Ok(persisted)), _) => (persisted, true),
            (Some(Err(tmp_err)), None) => return Err(tmp_err),
            (Some(Err(_)) | None, Some(Ok(persisted))) => (persisted, false),
            (None | Some(Err(_)), Some(Err(err))) => return Err(err),
        };
        journal.status = persisted.status;
        if promote {
            Self::promote_temp_journal(&tmp_path, &path)?;
        }
        Ok(journal)
    }

    fn read_marker(
        path: &Path,
        temporary: bool,
    ) -> Result<Option<PersistedQueryIndexStatus>, QueryIndexJournalError> {
        let bytes = read_bounded_journal_file(path, Self::JOURNAL_MAX_BYTES as usize).map_err(
            |source| QueryIndexJournalError::Read {
                path: path.to_path_buf(),
                source,
            },
        )?;
        bytes
            .map(|data| Self::last_marker(path, &data, temporary))
            .transpose()
    }

    fn last_marker(
        path: &Path,
        bytes: &[u8],
        temporary: bool,
    ) -> Result<PersistedQueryIndexStatus, QueryIndexJournalError> {
        let decode = |source| QueryIndexJournalError::Decode {
            path: path.to_path_buf(),
            source,
        };
        let invalid = || decode(norito::core::Error::LengthMismatch);
        let header = Header::read(bytes).map_err(decode)?;
        let stride = usize::try_from(header.length)
            .ok()
            .and_then(|len| {
                len.checked_add(
                    Header::SIZE
                        + payload_padding_for_layout::<PersistedQueryIndexStatus>(header.layout()),
                )
            })
            .ok_or_else(invalid)?;
        if header.compression != Compression::None
            || stride > bytes.len()
            || (temporary && stride != bytes.len())
        {
            return Err(invalid());
        }
        let mut last: Option<PersistedQueryIndexStatus> = None;
        for frame in bytes.chunks(stride) {
            if !same_frame_header(bytes, frame) {
                return Err(invalid());
            }
            if frame.len() != stride {
                // Only the main name can have an interrupted append. A
                // temporary always contains precisely one new complete tip.
                break;
            }
            let record: PersistedQueryIndexStatus = decode_from_bytes(frame).map_err(decode)?;
            if record.version != Self::JOURNAL_VERSION {
                return Err(QueryIndexJournalError::UnsupportedVersion {
                    path: path.to_path_buf(),
                    version: record.version,
                });
            }
            if (stride != bytes.len() && record.status.indexed_block_hash.is_none())
                || last.as_ref().is_some_and(|prev| {
                    prev.status.indexed_height.checked_add(1) != Some(record.status.indexed_height)
                })
            {
                return Err(invalid());
            }
            last = Some(record);
        }
        last.ok_or_else(invalid)
    }

    fn temp_path(path: &Path) -> PathBuf {
        path.with_extension("norito.tmp")
    }
    fn promote_temp_journal(from: &Path, to: &Path) -> Result<(), QueryIndexJournalError> {
        let rename = {
            #[cfg(test)]
            {
                Self::fail_promotion_step_for_tests(PromotionFailure::InitialRename)
                    .and_then(|()| fs::rename(from, to))
            }
            #[cfg(not(test))]
            {
                fs::rename(from, to)
            }
        };
        if let Err(source) = rename {
            if !to.exists() {
                return Err(QueryIndexJournalError::Write {
                    path: to.to_path_buf(),
                    source,
                });
            }
            // Platforms that cannot replace an existing destination must complete
            // both fallback operations before this recovery can report success.
            {
                #[cfg(test)]
                {
                    Self::fail_promotion_step_for_tests(PromotionFailure::RemoveExisting)
                        .and_then(|()| fs::remove_file(to))
                }
                #[cfg(not(test))]
                {
                    fs::remove_file(to)
                }
            }
            .map_err(|source| QueryIndexJournalError::Write {
                path: to.to_path_buf(),
                source,
            })?;
            {
                #[cfg(test)]
                {
                    Self::fail_promotion_step_for_tests(PromotionFailure::RetryRename)
                        .and_then(|()| fs::rename(from, to))
                }
                #[cfg(not(test))]
                {
                    fs::rename(from, to)
                }
            }
            .map_err(|source| QueryIndexJournalError::Write {
                path: to.to_path_buf(),
                source,
            })?;
        }
        {
            let parent = journal_parent(to);
            let dir = {
                #[cfg(test)]
                {
                    Self::fail_promotion_step_for_tests(PromotionFailure::OpenParent)
                        .and_then(|()| open_journal_parent(to))
                }
                #[cfg(not(test))]
                {
                    open_journal_parent(to)
                }
            }
            .map_err(|source| QueryIndexJournalError::Write {
                path: parent.to_path_buf(),
                source,
            })?;
            {
                #[cfg(test)]
                {
                    Self::fail_promotion_step_for_tests(PromotionFailure::SyncParent)
                        .and_then(|()| dir.sync_all())
                }
                #[cfg(not(test))]
                {
                    dir.sync_all()
                }
            }
            .map_err(|source| QueryIndexJournalError::Write {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        Ok(())
    }

    /// Inject exactly one recovery failure; fallback cases also reject the first rename.
    #[cfg(test)]
    pub(crate) fn fail_next_promotion_for_tests(failure: PromotionFailure) {
        PROMOTION_FAILURE.with(|slot| {
            assert!(
                slot.replace(Some(failure)).is_none(),
                "unconsumed journal promotion fault"
            );
        });
    }

    /// Report whether the exact injected recovery boundary has not yet executed.
    #[cfg(test)]
    pub(crate) fn promotion_failure_pending_for_tests() -> bool {
        PROMOTION_FAILURE.with(|slot| slot.get().is_some())
    }

    #[cfg(test)]
    fn fail_promotion_step_for_tests(step: PromotionFailure) -> std::io::Result<()> {
        let failed = PROMOTION_FAILURE.with(|slot| {
            let Some(failure) = slot.get() else {
                return false;
            };
            if failure == PromotionFailure::InitialRenameForSuccessfulFallback
                && step == PromotionFailure::InitialRename
            {
                slot.set(None);
                return true;
            }
            if failure == step {
                slot.set(None);
                return true;
            }
            step == PromotionFailure::InitialRename
                && matches!(
                    failure,
                    PromotionFailure::RemoveExisting | PromotionFailure::RetryRename
                )
        });
        if failed {
            return Err(std::io::Error::other(format!(
                "injected query journal promotion {step:?}"
            )));
        }
        Ok(())
    }
    /// Return the current in-memory snapshot.
    #[must_use]
    pub fn snapshot(&self) -> QueryIndexStatus {
        self.status
    }
    /// Update the latest indexed height/hash tracked by this journal.
    pub fn set_latest(
        &mut self,
        indexed_height: u64,
        indexed_block_hash: Option<HashOf<BlockHeader>>,
    ) {
        self.status.indexed_height = indexed_height;
        self.status.indexed_block_hash = indexed_block_hash;
    }
    /// Write the latest marker and sync it without a device flush of its own.
    ///
    /// On Apple the next durable sync on the device persists it, which is the flush that ends
    /// the same height's context publication; elsewhere it is durable when this returns. A power
    /// failure before that may lose or damage the last appended frame. No block or State recovery
    /// depends on it: startup takes the indexed tip from the committed State and refuses a damaged
    /// journal, and the next marker replaces the file. A refused journal leaves Kura's resource
    /// inventory unavailable until the next restart. New names appear only after their contents.
    ///
    /// # Errors
    ///
    /// Returns [`QueryIndexJournalError`] when encoding, binding or writing fails.
    pub fn persist(&self) -> Result<(), QueryIndexJournalError> {
        if self.path.as_os_str().is_empty() {
            return Ok(());
        }
        let payload = PersistedQueryIndexStatus {
            version: Self::JOURNAL_VERSION,
            status: self.status,
        };
        let bytes = encode_canonical(&payload).map_err(QueryIndexJournalError::Encode)?;
        let tmp_path = Self::temp_path(&self.path);
        let write = |source| QueryIndexJournalError::Write {
            path: self.path.clone(),
            source,
        };
        let stage = |source| QueryIndexJournalError::Write {
            path: tmp_path.clone(),
            source,
        };
        if bytes.len() > Self::JOURNAL_MAX_BYTES as usize {
            return Err(write(io::Error::other(
                "query marker exceeds its byte limit",
            )));
        }

        #[cfg(unix)]
        let eligible =
            self.status.indexed_block_hash.is_some() && norito::core::unmetered_encode_root();
        #[cfg(unix)]
        let mut owner = self.append.lock();
        // Take before any I/O. Short writes, sync failures, path changes or a
        // failed compaction leave no right to extend an uncertain generation.
        #[cfg(unix)]
        if let Some(mut target) = owner.take()
            && eligible
            && target.can_append(self.status.indexed_height, &bytes)
        {
            target
                .append(&self.path, &tmp_path, self.status.indexed_height, &bytes)
                .map_err(write)?;
            *owner = Some(target);
            return Ok(());
        }

        let parent = journal_parent(&self.path);
        let directory_error = |source| QueryIndexJournalError::Write {
            path: parent.to_path_buf(),
            source,
        };
        fs::create_dir_all(parent).map_err(directory_error)?;
        let directory = open_journal_parent(&self.path).map_err(directory_error)?;
        // Only unlink a direct regular recovery file. Never open a previously
        // named inode for truncation or append, even after a refused write.
        match crate::secure_file_metadata::from_path(&tmp_path) {
            Ok(metadata)
                if metadata.is_file() && crate::secure_file_metadata::is_single_link(&metadata) =>
            {
                fs::remove_file(&tmp_path).map_err(stage)?;
            }
            Ok(_) => return Err(stage(io::Error::other("invalid query marker temporary"))),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(stage(error)),
        }
        let mut options = fs::OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        options.read(true).append(true);
        let mut file = options.open(&tmp_path).map_err(stage)?;
        file.write_all(&bytes).map_err(stage)?;
        // The bytes persist before the name can.
        iroha_fs::sync_file_before_rename(&file).map_err(stage)?;
        #[cfg(not(unix))]
        drop(file);
        #[cfg(unix)]
        if !journal_file_metadata_unchanged(
            &file.metadata().map_err(stage)?,
            &fs::symlink_metadata(&tmp_path).map_err(stage)?,
        ) {
            return Err(stage(io::Error::other("query marker temporary changed")));
        }
        directory.verify().map_err(directory_error)?;
        fs::rename(&tmp_path, &self.path).map_err(write)?;
        directory.sync_deferred().map_err(directory_error)?;
        #[cfg(unix)]
        if eligible {
            let mut target = AppendTarget {
                parent: directory,
                revision: file.metadata().map_err(write)?,
                file,
                height: self.status.indexed_height,
                stride: bytes.len(),
                bytes,
            };
            target.revision = target.check(&self.path, &tmp_path).map_err(write)?;
            *owner = Some(target);
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::Hash;
    use norito::to_bytes;
    fn sample_hash(byte: u8) -> HashOf<BlockHeader> {
        HashOf::from_untyped_unchecked(Hash::new([byte; Hash::LENGTH]))
    }

    fn hashed_marker(height: u64) -> Vec<u8> {
        to_bytes(&PersistedQueryIndexStatus {
            version: QueryIndexJournal::JOURNAL_VERSION,
            status: QueryIndexStatus {
                indexed_height: height,
                indexed_block_hash: Some(sample_hash(height.to_le_bytes()[0])),
            },
        })
        .unwrap()
    }

    #[test]
    fn interrupted_appends_recover_only_complete_frames_and_never_promote_partial_temps() {
        let directory = tempfile::tempdir().unwrap();
        let path = QueryIndexJournal::journal_path(directory.path());
        let temp = QueryIndexJournal::temp_path(&path);
        let prefix = [hashed_marker(1), hashed_marker(2)].concat();
        let next = hashed_marker(3);
        for end in 0..next.len() {
            let segment = [prefix.as_slice(), &next[..end]].concat();
            let tip = QueryIndexJournal::last_marker(&path, &segment, false).unwrap();
            assert_eq!(tip.status.indexed_height, 2);
            assert_eq!(tip.status.indexed_block_hash, Some(sample_hash(2)));
            assert!(QueryIndexJournal::last_marker(&temp, &segment, true).is_err());
            assert!(QueryIndexJournal::last_marker(&path, &next[..end], false).is_err());
        }
        let interrupted = [prefix.as_slice(), &next[..next.len() - 1]].concat();
        fs::write(&temp, &interrupted).unwrap();
        assert!(QueryIndexJournal::load(&path).is_err());
        fs::write(&path, &interrupted).unwrap();
        let mut loaded = QueryIndexJournal::load(&path).unwrap();
        assert_eq!(loaded.snapshot().indexed_height, 2);
        assert_eq!(fs::read(&temp).unwrap(), interrupted);
        loaded.set_latest(3, Some(sample_hash(3)));
        loaded.persist().unwrap();
        assert_eq!(fs::read(&path).unwrap(), next);
        assert!(!temp.exists());
    }

    #[test]
    fn malformed_or_nonconsecutive_marker_segments_are_rejected() {
        let path = Path::new(QueryIndexJournal::JOURNAL_FILE);
        let first = hashed_marker(1);
        let mut corrupt = hashed_marker(2);
        *corrupt.last_mut().unwrap() ^= 1;
        let mut bad_header = hashed_marker(2);
        bad_header[0] ^= 1;
        bad_header.truncate(Header::SIZE - 1);
        for segment in [
            [first.clone(), bad_header].concat(),
            [first.clone(), corrupt.clone()].concat(),
            [corrupt, hashed_marker(3)].concat(),
            [first.clone(), first.clone()].concat(),
            [first, hashed_marker(3)].concat(),
            [hashed_marker(u64::MAX), hashed_marker(0)].concat(),
        ] {
            assert!(QueryIndexJournal::last_marker(path, &segment, false).is_err());
        }
    }

    #[cfg(unix)]
    #[test]
    fn consecutive_hashed_markers_share_one_inode_until_bounded_rollover() {
        use std::os::unix::fs::MetadataExt as _;

        let directory = tempfile::tempdir().unwrap();
        let path = QueryIndexJournal::journal_path(directory.path());
        let mut journal = QueryIndexJournal::new(&path);
        let mut expected = hashed_marker(1);
        let capacity = QueryIndexJournal::JOURNAL_MAX_BYTES / expected.len() as u64;
        assert!(capacity > 2);
        journal.set_latest(1, Some(sample_hash(1)));
        journal.persist().unwrap();
        let original = fs::File::open(&path).unwrap();
        let inode = original.metadata().unwrap().ino();
        let mut writer = journal.clone();
        for height in 2..=capacity + 1 {
            writer.set_latest(height, Some(sample_hash(height.to_le_bytes()[0])));
            writer.persist().unwrap();
            if height > capacity {
                expected.clear();
            }
            expected.extend(hashed_marker(height));
            assert_eq!(
                fs::metadata(&path).unwrap().ino() == inode,
                height <= capacity
            );
            assert_eq!(fs::read(&path).unwrap(), expected);
            assert!(!QueryIndexJournal::temp_path(&path).exists());
            assert_eq!(
                QueryIndexJournal::load(&path).unwrap().snapshot(),
                writer.snapshot()
            );
        }
        assert_eq!(journal.snapshot().indexed_height, 1);
        let mut restarted = QueryIndexJournal::load(&path).unwrap();
        restarted.set_latest(capacity + 2, Some(sample_hash(9)));
        restarted.persist().unwrap();
        // A fresh owner has replaced the cloned writer's last segment.
        journal.set_latest(capacity + 2, Some(sample_hash(10)));
        assert!(journal.persist().is_err());
        assert_eq!(
            QueryIndexJournal::load(&path).unwrap().snapshot(),
            restarted.snapshot()
        );
    }

    /// A power failure may damage frames that no later flush covered. The next marker of a new
    /// process replaces the journal.
    #[cfg(unix)]
    #[test]
    fn a_journal_damaged_by_a_power_failure_is_replaced_by_the_next_marker() {
        let directory = tempfile::tempdir().unwrap();
        let path = QueryIndexJournal::journal_path(directory.path());
        let mut journal = QueryIndexJournal::new(&path);
        for height in 1..=3 {
            journal.set_latest(height, Some(sample_hash(height.to_le_bytes()[0])));
            journal.persist().unwrap();
        }
        let whole = fs::read(&path).unwrap();
        let frame = hashed_marker(3).len();
        for kept in [0, 1, frame - 1] {
            // The length reached the device, the tail of the last frame did not.
            let mut damaged = whole.clone();
            damaged[2 * frame + kept..].fill(0);
            fs::write(&path, &damaged).unwrap();
            assert!(QueryIndexJournal::load(&path).is_err(), "{kept}");
            let mut restarted = QueryIndexJournal::new(&path);
            restarted.set_latest(4, Some(sample_hash(4)));
            restarted.persist().unwrap();
            assert_eq!(fs::read(&path).unwrap(), hashed_marker(4));
            assert_eq!(
                QueryIndexJournal::load(&path).unwrap().snapshot(),
                restarted.snapshot()
            );
        }
    }

    /// Neither a new marker file nor an append flushes the device: both leave it to the next
    /// durable sync, which has to cover them.
    #[cfg(target_vendor = "apple")]
    #[test]
    fn a_marker_leaves_its_flush_to_the_next_durable_sync() {
        if crate::unit_test_support::run_in_isolated_harness(
            "query::index_status::tests::a_marker_leaves_its_flush_to_the_next_durable_sync",
        ) {
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        let mut journal = QueryIndexJournal::new(QueryIndexJournal::journal_path(directory.path()));
        iroha_fs::durability_fence().unwrap();
        for height in 1..=2 {
            journal.set_latest(height, Some(sample_hash(height.to_le_bytes()[0])));
            journal.persist().unwrap();
            assert_eq!(
                iroha_fs::durability_fence().unwrap(),
                1,
                "marker {height} must be recorded for the next device flush"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn marker_append_refuses_mutation_rebinding_and_competing_temporaries() {
        use std::os::unix::fs::symlink;

        for change in [
            "rewrite",
            "replace",
            "hardlink",
            "symlink",
            "parent",
            "temporary",
        ] {
            let directory = tempfile::tempdir().unwrap();
            let root = directory.path().join("store");
            let path = QueryIndexJournal::journal_path(&root);
            let other = directory.path().join("other");
            let temp = QueryIndexJournal::temp_path(&path);
            let mut journal = QueryIndexJournal::new(&path);
            journal.set_latest(1, Some(sample_hash(1)));
            journal.persist().unwrap();
            match change {
                "rewrite" => fs::write(&path, hashed_marker(7)).unwrap(),
                "replace" => {
                    fs::rename(&path, &other).unwrap();
                    fs::write(&path, hashed_marker(1)).unwrap();
                }
                "hardlink" => fs::hard_link(&path, &other).unwrap(),
                "symlink" => {
                    fs::rename(&path, &other).unwrap();
                    symlink(&other, &path).unwrap();
                }
                "parent" => {
                    fs::rename(&root, &other).unwrap();
                    symlink(&other, &root).unwrap();
                }
                "temporary" => fs::write(&temp, hashed_marker(7)).unwrap(),
                _ => unreachable!(),
            }
            let before = fs::read(&path).unwrap();
            journal.set_latest(2, Some(sample_hash(2)));
            assert!(journal.persist().is_err(), "{change}");
            assert!(journal.append.lock().is_none());
            assert_eq!(fs::read(&path).unwrap(), before);
            if other.is_file() {
                assert_eq!(fs::read(&other).unwrap(), hashed_marker(1));
            }
            if temp.exists() {
                assert_eq!(fs::read(&temp).unwrap(), hashed_marker(7));
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn marker_temporary_must_be_a_direct_single_link_file() {
        let directory = tempfile::tempdir().unwrap();
        let path = QueryIndexJournal::journal_path(directory.path());
        let temp = QueryIndexJournal::temp_path(&path);
        let other = directory.path().join("other");
        fs::write(&other, hashed_marker(1)).unwrap();
        let mut journal = QueryIndexJournal::new(&path);
        journal.set_latest(2, Some(sample_hash(2)));
        for hard_link in [true, false] {
            if hard_link {
                fs::hard_link(&other, &temp).unwrap();
            } else {
                std::os::unix::fs::symlink(&other, &temp).unwrap();
            }
            assert!(journal.persist().is_err());
            assert!(QueryIndexJournal::load(&path).is_err());
            assert!(!path.exists());
            assert_eq!(fs::read(&other).unwrap(), hashed_marker(1));
            fs::remove_file(&temp).unwrap();
        }
    }

    #[cfg(unix)]
    #[test]
    fn nonconsecutive_hashless_and_metered_publications_use_a_fresh_segment() {
        use norito::core::{EncodeWorkLimits, with_bounded_encode_work, with_decode_limits_scope};

        let directory = tempfile::tempdir().unwrap();
        let path = QueryIndexJournal::journal_path(directory.path());
        let mut journal = QueryIndexJournal::new(&path);
        for height in [1, 7, 6, 6] {
            journal.set_latest(height, Some(sample_hash(height as u8)));
            journal.persist().unwrap();
            assert_eq!(fs::read(&path).unwrap(), hashed_marker(height));
        }
        journal.set_latest(7, Some(sample_hash(7)));
        let limits = EncodeWorkLimits {
            max_frame_bytes: 4096,
            max_byte_visits: 0,
            max_operations: 0,
            max_depth: 8,
        };
        let result = with_bounded_encode_work::<()>(limits, || match journal.persist() {
            Err(QueryIndexJournalError::Encode(error)) => Err(error),
            other => panic!("expected an encode refusal, got {other:?}"),
        });
        assert!(result.is_err());
        assert_eq!(fs::read(&path).unwrap(), hashed_marker(6));
        with_decode_limits_scope(norito::canonical_decode_limits(1 << 20), || {
            journal.persist().unwrap();
        });
        assert_eq!(fs::read(&path).unwrap(), hashed_marker(7));
        assert!(journal.append.lock().is_none());
        journal.set_latest(8, None);
        journal.persist().unwrap();
        assert!(journal.append.lock().is_none());
        assert_eq!(
            QueryIndexJournal::load(&path).unwrap().snapshot(),
            journal.snapshot()
        );
    }
    #[test]
    fn load_missing_query_index_journal_returns_empty_snapshot() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join(QueryIndexJournal::JOURNAL_FILE);
        let journal = QueryIndexJournal::load(path).expect("load empty journal");
        assert_eq!(journal.snapshot(), QueryIndexStatus::default());
    }
    #[test]
    fn query_index_journal_round_trips_latest_snapshot() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join(QueryIndexJournal::JOURNAL_FILE);
        let mut journal = QueryIndexJournal::new(path.clone());
        journal.set_latest(42, Some(sample_hash(0xAB)));
        {
            let _ambient = norito::core::DecodeFlagsGuard::enter(
                norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN,
            );
            journal.persist().expect("persist journal");
        }
        let persisted = PersistedQueryIndexStatus {
            version: QueryIndexJournal::JOURNAL_VERSION,
            status: journal.snapshot(),
        };
        crate::private_settlement::global_state::tests::assert_private_settlement_frame_v1(
            &persisted,
            "iroha_core::query::index_status::PersistedQueryIndexStatus",
        );
        assert_eq!(
            std::fs::read(&path).expect("actual persisted bytes"),
            norito::encode_canonical(&persisted).expect("declared journal owner frame")
        );
        let loaded = QueryIndexJournal::load(path).expect("reload journal");
        assert_eq!(loaded.snapshot(), journal.snapshot());
    }
    #[test]
    fn query_index_journal_promotes_temp_file_on_load() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join(QueryIndexJournal::JOURNAL_FILE);
        let tmp_path = path.with_extension("norito.tmp");
        let payload = PersistedQueryIndexStatus {
            version: QueryIndexJournal::JOURNAL_VERSION,
            status: QueryIndexStatus {
                indexed_height: 7,
                indexed_block_hash: Some(sample_hash(0x11)),
            },
        };
        let bytes = to_bytes(&payload).expect("encode temp journal");
        fs::write(&tmp_path, bytes).expect("write temp journal");
        let loaded = QueryIndexJournal::load(path.clone()).expect("load journal");
        assert_eq!(loaded.snapshot().indexed_height, 7);
        assert!(path.exists(), "temp journal should be promoted");
        assert!(!tmp_path.exists(), "temp journal should be consumed");
    }
    #[test]
    fn query_index_journal_rejects_oversized_file_before_decode() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join(QueryIndexJournal::JOURNAL_FILE);
        fs::write(
            &path,
            vec![
                0_u8;
                usize::try_from(QueryIndexJournal::JOURNAL_MAX_BYTES).expect("limit fits") + 1
            ],
        )
        .expect("write oversized journal");
        let error = QueryIndexJournal::load(path).expect_err("oversized journal must fail");
        assert!(
            error.to_string().contains("byte limit"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn index_status_load_propagates_every_promotion_failure_before_success() {
        for failure in PROMOTION_FAILURES {
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join(QueryIndexJournal::JOURNAL_FILE);
            let temporary = path.with_extension("norito.tmp");
            let main = PersistedQueryIndexStatus {
                version: QueryIndexJournal::JOURNAL_VERSION,
                status: QueryIndexStatus {
                    indexed_height: 1,
                    indexed_block_hash: None,
                },
            };
            let recovered = PersistedQueryIndexStatus {
                version: QueryIndexJournal::JOURNAL_VERSION,
                status: QueryIndexStatus {
                    indexed_height: 7,
                    indexed_block_hash: Some(sample_hash(0x31)),
                },
            };
            let main_bytes = to_bytes(&main).unwrap();
            let recovered_bytes = to_bytes(&recovered).unwrap();
            if failure != PromotionFailure::InitialRename {
                fs::write(&path, &main_bytes).unwrap();
            }
            fs::write(&temporary, &recovered_bytes).unwrap();
            QueryIndexJournal::fail_next_promotion_for_tests(failure);
            let error = QueryIndexJournal::load(&path)
                .expect_err("injected recovery must not report success");
            assert!(
                matches!(error, QueryIndexJournalError::Write { source, .. }
                if source.to_string() == format!("injected query journal promotion {failure:?}")),
                "{failure:?}"
            );
            assert!(
                !QueryIndexJournal::promotion_failure_pending_for_tests(),
                "{failure:?}"
            );
            match failure {
                PromotionFailure::InitialRename | PromotionFailure::RetryRename => {
                    assert!(!path.exists());
                    assert_eq!(fs::read(&temporary).unwrap(), recovered_bytes);
                }
                PromotionFailure::RemoveExisting => {
                    assert_eq!(fs::read(&path).unwrap(), main_bytes);
                    assert_eq!(fs::read(&temporary).unwrap(), recovered_bytes);
                }
                PromotionFailure::OpenParent | PromotionFailure::SyncParent => {
                    assert_eq!(fs::read(&path).unwrap(), recovered_bytes);
                    assert!(!temporary.exists());
                }
                PromotionFailure::InitialRenameForSuccessfulFallback => {
                    unreachable!("success-only fallback must not appear in PROMOTION_FAILURES");
                }
            }
            assert_eq!(
                QueryIndexJournal::load(&path).unwrap().snapshot(),
                recovered.status
            );
        }
    }

    #[test]
    fn index_status_load_completes_successful_replacement_fallback() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(QueryIndexJournal::JOURNAL_FILE);
        let temporary = path.with_extension("norito.tmp");
        let recovered = PersistedQueryIndexStatus {
            version: QueryIndexJournal::JOURNAL_VERSION,
            status: QueryIndexStatus {
                indexed_height: 37,
                indexed_block_hash: Some(sample_hash(0x47)),
            },
        };
        let bytes = to_bytes(&recovered).unwrap();
        fs::write(&path, b"old destination replaced by valid staged journal").unwrap();
        fs::write(&temporary, &bytes).unwrap();
        QueryIndexJournal::fail_next_promotion_for_tests(
            PromotionFailure::InitialRenameForSuccessfulFallback,
        );
        let loaded = QueryIndexJournal::load(&path).unwrap();
        assert!(!QueryIndexJournal::promotion_failure_pending_for_tests());
        assert_eq!(loaded.snapshot(), recovered.status);
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert!(!temporary.exists());
        assert_eq!(
            QueryIndexJournal::load(&path).unwrap().snapshot(),
            recovered.status
        );
    }

    #[test]
    fn index_status_relative_filename_recovery_and_persist_keep_directory_durability() {
        // A unique current-directory file permits a true bare filename without
        // mutating the process-wide current directory or sharing fixed names.
        let main_guard = tempfile::Builder::new()
            .prefix(".iroha-query-journal-")
            .suffix(".norito")
            .tempfile_in(".")
            .unwrap()
            .into_temp_path();
        let path = PathBuf::from(main_guard.file_name().unwrap());
        let temporary = path.with_extension("norito.tmp");
        let recovered = PersistedQueryIndexStatus {
            version: QueryIndexJournal::JOURNAL_VERSION,
            status: QueryIndexStatus {
                indexed_height: 37,
                indexed_block_hash: Some(sample_hash(0x47)),
            },
        };
        let bytes = to_bytes(&recovered).unwrap();
        let temporary_guard = {
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temporary)
                .unwrap();
            let guard = tempfile::TempPath::try_from_path(temporary.clone()).unwrap();
            file.write_all(&bytes).unwrap();
            file.sync_all().unwrap();
            guard
        };
        let loaded = QueryIndexJournal::load(&path).unwrap();
        assert_eq!(loaded.snapshot(), recovered.status);
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert!(!temporary.exists());
        loaded.persist().unwrap();
        assert_eq!(
            QueryIndexJournal::load(&path).unwrap().snapshot(),
            recovered.status
        );
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert!(!temporary.exists());
        drop(temporary_guard);
        drop(main_guard);
    }
}
