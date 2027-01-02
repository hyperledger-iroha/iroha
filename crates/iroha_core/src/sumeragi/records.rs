//! File-backed safety records of the Sumeragi driver (`specs/sumeragi.md` §7.4, §12.2).
//!
//! Layout:
//!
//! - `<records_dir>/<instance hex>/<H(key) hex>.record`: one file per `(instance, key)` holding
//!   the exact `SafetyRecord::encode` bytes, replaced atomically (ordered staged data, rename,
//!   durable directory sync). On Apple the body store defers its syncs. A record write first
//!   persists them on devices other than the record's own. There, the barrier on the staged record
//!   orders them before its name, and the final directory sync persists them with it. On Apple
//!   and Linux a record exchanges names with its staging file `<record>.tmp`, which then holds
//!   the previous record and is never read;
//! - `<records_dir>/store_id`: the random 128-bit store id, replaced by rename;
//! - `<records_dir>/<H(key) hex>.contradicted`: an empty directory whose presence refuses
//!   signing with that key across the global instance and every lane (§7.4 rule 6);
//! - the installation log, a separate append-only file **outside** `records_dir` (in the node's
//!   key store): one length-prefixed Norito entry per key installation and per `(instance, key)`
//!   ever started, each with its store id, fsynced on append. A torn or corrupt tail (a crash
//!   during an append) is ignored and cut off before the next append; the store-id check then
//!   sees a mismatch, which is always safe (every key counts as imported).
//!
//! Record files and the store-id file are never backed up or restored (§7.4 rule 1); after an
//! uncertain restoration [`quarantine_record_store`] renames them aside (§7.4 rule 5). The
//! provenance rules themselves (store-id check, installation event, never over an existing
//! record) are the driver's [`install_records`]; [`install`] runs them over this store with
//! random store ids and the operator's one-shot [`FreshKeyAssertion`].
//!
//! Every file-system step first asks a [`Faults`] hook, the fault-injection seam of the crash
//! and disk-error tests (a failed step behaves like `ENOSPC`/`EIO` there, or like a kill when
//! the test stops using the store). A failed write is retried by the persistence worker
//! (`specs/sumeragi.md` §12.3 O2) and never leaves a partial record visible.

use std::{
    collections::BTreeSet,
    fs::{self, OpenOptions},
    io::{self, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

use iroha_crypto::Hash;
pub use iroha_sumeragi::safety::SafetyRecord;
use iroha_sumeragi::{
    crypto::Crypto,
    safety::RecordState,
    types::{EpochId, Hash32, PublicKey},
};
use parking_lot::Mutex;

use super::driver::{
    persist::{install_records, reconcile_store_id},
    traits::{LogEntry, RecordStore},
};

/// Name of the store-id file inside the records directory.
pub const STORE_ID_FILE: &str = "store_id";
/// Extension of a record file.
const RECORD_EXTENSION: &str = "record";
/// Suffix of a temporary file before its rename.
const TEMP_SUFFIX: &str = "tmp";
/// Largest encoded installation-log entry (a key entry is about 100 bytes).
const MAX_LOG_ENTRY_BYTES: usize = 4096;
/// Infix of a quarantined records directory: `<records_dir name>.quarantined-<k>`.
const QUARANTINE_INFIX: &str = "quarantined";

/// The same refusal at the file store and at native node startup.
pub(in crate::sumeragi) const CONTRADICTED_KEY: &str = concat!(
    "A verified signature contradicts this key's safety record. ",
    "Restart with --sumeragi-storage-restored to quarantine the records or replace the signing key."
);

/// The active signing key has a durable SR46 refusal.
#[derive(Debug, thiserror::Error)]
#[error("{CONTRADICTED_KEY}")]
pub(in crate::sumeragi) struct ContradictedKey;

/// One step of a durable file operation, reported to the [`Faults`] hook before it runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FsStep {
    /// Create a directory.
    CreateDir,
    /// Create (truncate) a temporary file.
    CreateTemp,
    /// Write the first half of a temporary file.
    WriteTemp,
    /// Write the rest of a temporary file.
    WriteTempRest,
    /// fsync a temporary file.
    SyncFile,
    /// Rename a temporary file over its target.
    Rename,
    /// fsync a directory.
    SyncDir,
    /// Open the installation log.
    OpenLog,
    /// Cut a torn tail off the installation log.
    TruncateLog,
    /// Append the first half of a log entry.
    AppendLog,
    /// Append the rest of a log entry.
    AppendLogRest,
    /// fsync the installation log.
    SyncLog,
    /// Remove files or directories (body pruning).
    Remove,
    /// Persist earlier body writes on devices other than the record's own.
    Fence,
}

/// Fault-injection seam: asked before every file-system step; an error aborts the operation
/// at that step, as an I/O error (`ENOSPC`, `EIO`) or a crash would.
pub trait Faults: Send + Sync {
    /// Called before `step` on `path`.
    ///
    /// # Errors
    /// The injected failure.
    fn before(&self, step: FsStep, path: &Path) -> io::Result<()>;
}

/// No fault injection (production).
#[derive(Clone, Copy, Debug, Default)]
pub struct NoFaults;

impl Faults for NoFaults {
    fn before(&self, _step: FsStep, _path: &Path) -> io::Result<()> {
        Ok(())
    }
}

/// Flush every device but the one of `dir` that has pending body writes. The hook hears only from
/// a flush that ran, so that no test can take the announcement for the flush.
fn fence_bodies(faults: &dyn Faults, dir: &Path) -> io::Result<()> {
    iroha_fs::fence_other_devices(dir).and_then(|_devices| faults.before(FsStep::Fence, dir))
}

/// fsync the directory `dir` (makes its entries durable).
///
/// # Errors
/// The injected or I/O failure.
pub fn sync_dir(faults: &dyn Faults, dir: &Path) -> io::Result<()> {
    faults.before(FsStep::SyncDir, dir)?;
    #[cfg(windows)]
    {
        iroha_fs::OwnerDirectory::open(dir)?.sync()
    }
    #[cfg(not(windows))]
    {
        fs::File::open(dir)?.sync_all()
    }
}

/// Create `dir` and its missing ancestors; every directory created is made durable in its
/// parent.
///
/// # Errors
/// The injected or I/O failure.
pub fn create_dir_durable(faults: &dyn Faults, dir: &Path) -> io::Result<()> {
    if dir.is_dir() {
        return Ok(());
    }
    let parent = dir.parent().filter(|p| !p.as_os_str().is_empty());
    if let Some(parent) = parent {
        create_dir_durable(faults, parent)?;
    }
    faults.before(FsStep::CreateDir, dir)?;
    match fs::create_dir(dir) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists && dir.is_dir() => {}
        Err(error) => return Err(error),
    }
    parent.map_or(Ok(()), |parent| sync_dir(faults, parent))
}

/// Replace `dir/name` atomically. Order the complete staging file before its same-directory
/// rename and sync the directory durably before reporting success. A failed final sync may
/// leave the complete replacement visible, and a retry still has to make it durable.
///
/// # Errors
/// The injected or I/O failure at the step that failed.
pub fn write_atomic(faults: &dyn Faults, dir: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    write_staged(faults, dir, name, bytes, Takeover::Rename)
}

/// How the complete staging file takes the name of the previous file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Takeover {
    /// Rename it over the previous file.
    Rename,
    /// Exchange the two names where the platform can, so that the previous file becomes the next
    /// staging file. Nothing is created or unlinked, which can wait for the flushes of every other
    /// writer on the volume.
    Exchange {
        /// Whether the last exchange is durable. Otherwise a crash can still leave the staging
        /// file under the published name, and its bytes must not change.
        settled: bool,
    },
}

impl Takeover {
    /// Prepare the staging name before it is opened. Returns whether to overwrite the file there.
    fn prepare(self, temp: &Path) -> io::Result<bool> {
        let settled = match self {
            // This caller cannot tell where the file came from. For a record it could be left from
            // an exchange that a crash still undoes.
            Self::Rename => false,
            Self::Exchange { settled } => settled,
        } || cfg!(all(test, sumeragi_core_mutation = "HC1080"));
        if !settled {
            match fs::symlink_metadata(temp) {
                // Only the name goes. Until that is durable the bytes stay on the device.
                Ok(found) if found.is_file() => fs::remove_file(temp)?,
                // The open refuses anything else.
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        Ok(settled)
    }

    /// Give the staging file the published name.
    fn publish(self, temp: &Path, target: &Path) -> io::Result<()> {
        if matches!(self, Self::Exchange { .. }) && exchange(temp, target)? {
            return Ok(());
        }
        fs::rename(temp, target)
    }
}

/// Exchange two names in one atomic step. `false` if the target does not exist yet, as before the
/// first record of a key, or if the file system or the platform has no such operation.
fn exchange(temp: &Path, target: &Path) -> io::Result<bool> {
    #[cfg(any(target_vendor = "apple", target_os = "linux"))]
    {
        use rustix::{
            fs::{CWD, RenameFlags, renameat_with},
            io::Errno,
        };

        match renameat_with(CWD, temp, CWD, target, RenameFlags::EXCHANGE) {
            Ok(()) => Ok(true),
            Err(Errno::NOENT | Errno::NOSYS | Errno::NOTSUP | Errno::INVAL) => Ok(false),
            Err(error) => Err(error.into()),
        }
    }
    #[cfg(not(any(target_vendor = "apple", target_os = "linux")))]
    {
        let _ = (temp, target);
        Ok(false)
    }
}

fn write_staged(
    faults: &dyn Faults,
    dir: &Path,
    name: &str,
    bytes: &[u8],
    takeover: Takeover,
) -> io::Result<()> {
    if cfg!(windows) {
        use iroha_fs::{AtomicWriteStep, OwnerDirectory, PublishMode};

        // CREATE_NEW and the no-delete-sharing original pin keep the staged
        // bytes on the retained volume through the native handle rename.
        let owner = OwnerDirectory::open(dir)?;
        return owner.write_atomic_observed(name, bytes, PublishMode::Replace, 1, |step, path| {
            let step = match step {
                AtomicWriteStep::CreateTemp => FsStep::CreateTemp,
                AtomicWriteStep::WriteHead => FsStep::WriteTemp,
                AtomicWriteStep::WriteTail => FsStep::WriteTempRest,
                AtomicWriteStep::SyncFile => FsStep::SyncFile,
                AtomicWriteStep::Publish => FsStep::Rename,
                AtomicWriteStep::Published => return owner.revalidate(),
                AtomicWriteStep::SyncDirectory => FsStep::SyncDir,
            };
            faults.before(step, path)
        });
    }
    let temp = dir.join(format!("{name}.{TEMP_SUFFIX}"));
    let target = dir.join(name);
    faults.before(FsStep::CreateTemp, &temp)?;
    let overwrite = takeover.prepare(&temp)?;
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(!overwrite);
    // The staged data must belong to the entry renamed on this directory's device.
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        // Keep new safety records and store IDs owner-only from creation,
        // including on a managed host whose default umask permits group writes.
        options
            .mode(0o600)
            .custom_flags(rustix::fs::OFlags::NOFOLLOW.bits().cast_signed());
    }
    let mut file = options.open(&temp)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        // An exchanged staging file keeps the mode it was created with.
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    if overwrite {
        file.set_len(u64::try_from(bytes.len()).unwrap_or(u64::MAX))?;
    }
    let (head, tail) = bytes.split_at(bytes.len() / 2);
    faults.before(FsStep::WriteTemp, &temp)?;
    file.write_all(head)?;
    faults.before(FsStep::WriteTempRest, &temp)?;
    file.write_all(tail)?;
    faults.before(FsStep::SyncFile, &temp)?;
    iroha_fs::sync_file_before_rename(&file)?;
    drop(file);
    faults.before(FsStep::Rename, &target)?;
    takeover.publish(&temp, &target)?;
    sync_dir(faults, dir)
}

/// The persisted store id (`<records_dir>/store_id`).
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_core::sumeragi::records::StoreIdV1")]
struct StoreIdV1 {
    store_id: u128,
}

/// One persisted installation-log entry: a key entry when `instance` is `None`.
#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::sumeragi::records::LogEntryV1")]
struct LogEntryV1 {
    instance: Option<[u8; 32]>,
    key: Vec<u8>,
    generated: bool,
    store_id: u128,
}

impl LogEntryV1 {
    fn from_entry(entry: &LogEntry) -> Self {
        match entry {
            LogEntry::Key {
                key,
                generated,
                store_id,
            } => Self {
                instance: None,
                key: key.as_bytes().to_vec(),
                generated: *generated,
                store_id: *store_id,
            },
            LogEntry::Instance {
                instance,
                key,
                store_id,
            } => Self {
                instance: Some(instance.0),
                key: key.as_bytes().to_vec(),
                generated: false,
                store_id: *store_id,
            },
        }
    }

    fn into_entry(self) -> Option<LogEntry> {
        let key = PublicKey::new(self.key).ok()?;
        Some(match self.instance {
            None => LogEntry::Key {
                key,
                generated: self.generated,
                store_id: self.store_id,
            },
            Some(instance) => LogEntry::Instance {
                instance: Hash32(instance),
                key,
                store_id: self.store_id,
            },
        })
    }
}

/// Parse an installation log: the entries up to the first torn or corrupt one, and the byte
/// length they span (a tail beyond it is not part of the log).
fn parse_log(bytes: &[u8]) -> (Vec<LogEntry>, u64) {
    let mut entries = Vec::new();
    let mut offset = 0usize;
    while let Some(prefix) = bytes.get(offset..offset.saturating_add(4)) {
        let mut len = [0u8; 4];
        len.copy_from_slice(prefix);
        let len = usize::try_from(u32::from_le_bytes(len)).unwrap_or(usize::MAX);
        let start = offset + 4;
        let Some(frame) = (len <= MAX_LOG_ENTRY_BYTES)
            .then(|| bytes.get(start..start + len))
            .flatten()
        else {
            break;
        };
        let Some(entry) = norito::decode_canonical::<LogEntryV1>(frame)
            .ok()
            .and_then(LogEntryV1::into_entry)
        else {
            break;
        };
        entries.push(entry);
        offset = start + len;
    }
    if offset < bytes.len() {
        iroha_logger::warn!(
            valid = offset,
            len = bytes.len(),
            "sumeragi installation log has a torn or corrupt tail; it is ignored"
        );
    }
    (entries, u64::try_from(offset).unwrap_or(u64::MAX))
}

/// Encode one log entry with its length prefix.
fn encode_log_entry(entry: &LogEntry) -> io::Result<Vec<u8>> {
    let frame = norito::encode_canonical(&LogEntryV1::from_entry(entry))
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
    let len = u32::try_from(frame.len())
        .ok()
        .filter(|len| usize::try_from(*len).is_ok_and(|len| len <= MAX_LOG_ENTRY_BYTES))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "log entry too large"))?;
    let mut out = Vec::with_capacity(4 + frame.len());
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&frame);
    Ok(out)
}

/// The driver's [`RecordStore`] over files (see the module documentation).
pub struct FileRecordStore {
    records_dir: PathBuf,
    log_path: PathBuf,
    faults: Arc<dyn Faults>,
    /// Serializes installation-log appends.
    log_lock: Mutex<()>,
    /// Serializes installation (the store-id check, installation events and store-id writes)
    /// of every instance that shares this store.
    installation: Mutex<()>,
    /// Directories whose entry in their parent was made durable by this process.
    durable_dirs: Mutex<BTreeSet<PathBuf>>,
    /// Record files whose last replacement by this process is durable: their staging files are spare.
    settled: Mutex<BTreeSet<PathBuf>>,
}

impl core::fmt::Debug for FileRecordStore {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("FileRecordStore")
            .field("records_dir", &self.records_dir)
            .field("log_path", &self.log_path)
            .finish_non_exhaustive()
    }
}

impl FileRecordStore {
    /// Open (creating if needed) the record store in `records_dir` with the installation log
    /// at `log_path`, which must lie outside `records_dir` (§7.4 rule 2).
    ///
    /// # Errors
    /// `InvalidInput` if the log lies inside the records directory; an I/O failure.
    pub fn open(records_dir: impl Into<PathBuf>, log_path: impl Into<PathBuf>) -> io::Result<Self> {
        Self::open_with_faults(records_dir, log_path, Arc::new(NoFaults))
    }

    /// [`FileRecordStore::open`] with a fault-injection hook.
    ///
    /// # Errors
    /// As [`FileRecordStore::open`].
    pub fn open_with_faults(
        records_dir: impl Into<PathBuf>,
        log_path: impl Into<PathBuf>,
        faults: Arc<dyn Faults>,
    ) -> io::Result<Self> {
        let records_dir = records_dir.into();
        let log_path = log_path.into();
        if std::path::absolute(&log_path)?.starts_with(std::path::absolute(&records_dir)?) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the sumeragi installation log must lie outside the records directory",
            ));
        }
        create_dir_durable(&*faults, &records_dir)?;
        if let Some(parent) = log_path.parent().filter(|p| !p.as_os_str().is_empty()) {
            create_dir_durable(&*faults, parent)?;
        }
        Ok(Self {
            records_dir,
            log_path,
            faults,
            log_lock: Mutex::new(()),
            installation: Mutex::new(()),
            durable_dirs: Mutex::new(BTreeSet::new()),
            settled: Mutex::new(BTreeSet::new()),
        })
    }

    /// The records directory.
    pub fn records_dir(&self) -> &Path {
        &self.records_dir
    }

    /// The installation log.
    pub fn log_path(&self) -> &Path {
        &self.log_path
    }

    /// The directory of the records of `instance`.
    pub fn instance_dir(&self, instance: &Hash32) -> PathBuf {
        self.records_dir.join(hex::encode(instance.0))
    }

    /// The file name of the record of `key` (the hex of `H(key)`).
    pub fn record_name(key: &PublicKey) -> String {
        format!(
            "{}.{RECORD_EXTENSION}",
            hex::encode(<[u8; 32]>::from(Hash::new(key.as_bytes())))
        )
    }

    /// The record file of `(instance, key)`.
    pub fn record_path(&self, instance: &Hash32, key: &PublicKey) -> PathBuf {
        self.instance_dir(instance).join(Self::record_name(key))
    }

    /// A pending record write for any instance must leave the refusal intact.
    fn contradiction_path(&self, key: &PublicKey) -> PathBuf {
        self.records_dir
            .join(Self::record_name(key))
            .with_extension("contradicted")
    }

    /// Record an SR46 contradiction before announcing the halt. The directory entry alone
    /// carries the refusal, so even a crash just after creation leaves no partial data to parse.
    /// A retry must sync its parent again even when the previous creation is already visible.
    pub(in crate::sumeragi) fn mark_contradiction(&self, key: &PublicKey) -> io::Result<()> {
        let _installation = self.installation.lock();
        self.durable_dir(&self.records_dir)?;
        let path = self.contradiction_path(key);
        self.faults.before(FsStep::CreateDir, &path)?;
        if let Err(error) = fs::create_dir(&path)
            && error.kind() != io::ErrorKind::AlreadyExists
        {
            return Err(error);
        }
        sync_dir(&*self.faults, &self.records_dir)
    }

    /// Refuse the active key before installation. Retired keys never sign and retain their
    /// markers. Any entry, even a dangling symlink or malformed marker, blocks this key.
    pub(in crate::sumeragi) fn check_signing_key(&self, key: &PublicKey) -> io::Result<()> {
        let _installation = self.installation.lock();
        match fs::symlink_metadata(self.contradiction_path(key)) {
            Ok(_) => Err(io::Error::new(io::ErrorKind::InvalidData, ContradictedKey)),
            // A missing store would also give NotFound. Only its marker may be missing.
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                fs::metadata(&self.records_dir).map(|_| ())
            }
            Err(error) => Err(error),
        }
    }

    /// Make `dir` exist with a durable entry in its parent, once per process (a directory made
    /// by a crashed run may not be durable yet).
    fn durable_dir(&self, dir: &Path) -> io::Result<()> {
        if self.durable_dirs.lock().contains(dir) {
            return Ok(());
        }
        create_dir_durable(&*self.faults, dir)?;
        if let Some(parent) = dir.parent().filter(|p| !p.as_os_str().is_empty()) {
            sync_dir(&*self.faults, parent)?;
        }
        self.durable_dirs.lock().insert(dir.to_path_buf());
        Ok(())
    }

    /// The installation log and the byte length of its valid entries.
    fn read_log(&self) -> io::Result<(Vec<LogEntry>, u64)> {
        match fs::read(&self.log_path) {
            Ok(bytes) => Ok(parse_log(&bytes)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok((Vec::new(), 0)),
            Err(error) => Err(error),
        }
    }
}

/// Inspect the durable records of a stopped validator without installing keys or opening
/// the store for writing. Return the configured key's root height and the number of records,
/// including other instances and retired keys. This does not check installation provenance.
///
/// # Errors
/// Refuses an explicit contradiction of the configured key, a missing root record, corrupt
/// or misplaced records, unsafe file custody and I/O failures.
pub fn inspect_safety_records(
    records_dir: &Path,
    root: &Hash32,
    key: &PublicKey,
) -> io::Result<(u64, usize)> {
    use iroha_sumeragi::safety::{MAX_RECORD_BYTES, RecordError, read_record};
    use std::io::Read as _;

    let store = iroha_fs::OwnerDirectory::open(records_dir)?;
    let crypto = super::crypto::BlsCrypto::new();
    let root_name = hex::encode(root.0);
    let key_name = FileRecordStore::record_name(key);
    let marker = Path::new(&key_name).with_extension("contradicted");
    let mut root_height = None;
    let mut count = 0;
    store.visit_entries(|instance| {
        // Any entry carrying this name blocks the active signer, regardless of its type.
        if instance == marker.as_os_str() {
            return Err(io::Error::new(io::ErrorKind::InvalidData, ContradictedKey));
        }
        if instance == STORE_ID_FILE
            || matches!(
                Path::new(instance).extension().and_then(|ext| ext.to_str()),
                Some(TEMP_SUFFIX | "contradicted")
            )
        {
            return Ok(());
        }
        let directory = store.open_child(instance)?;
        directory.visit_entries(|name| {
            if Path::new(name).extension().and_then(|ext| ext.to_str()) != Some(RECORD_EXTENSION) {
                return Ok(());
            }
            let invalid = |error: RecordError| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "invalid Sumeragi safety record {}/{}: {error}",
                        instance.display(),
                        name.display()
                    ),
                )
            };
            let file = directory
                .open_retained_regular_optional(name)?
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::NotFound,
                        "Sumeragi safety record disappeared",
                    )
                })?;
            let length = file.file().metadata()?.len();
            if length > MAX_RECORD_BYTES as u64 {
                return Err(invalid(RecordError::TooLarge));
            }
            let mut bytes = vec![0; length as usize];
            file.file().read_exact(&mut bytes)?;
            file.revalidate()?;
            if instance == root_name.as_str() && name == key_name.as_str() {
                root_height = read_record(&crypto, root, key, &RecordState::Present(bytes))
                    .map_err(invalid)?
                    .map(|record| record.height);
            } else {
                // Retired keys need not be configured. Their identities must still name
                // the exact instance directory and record file the driver would use.
                let record = SafetyRecord::decode(&crypto, &bytes).map_err(invalid)?;
                if instance != hex::encode(record.instance.0).as_str() {
                    return Err(invalid(RecordError::WrongInstance));
                }
                if name != FileRecordStore::record_name(&record.key).as_str() {
                    return Err(invalid(RecordError::WrongKey));
                }
            }
            count += 1;
            Ok(())
        })
    })?;
    root_height.map(|height| (height, count)).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "missing root Sumeragi safety record",
        )
    })
}

impl RecordStore for FileRecordStore {
    fn load(&self, instance: &Hash32, key: &PublicKey) -> io::Result<RecordState> {
        match fs::read(self.record_path(instance, key)) {
            Ok(bytes) => {
                // The writer syncs the file before rename, but a crash or failed
                // final directory sync may leave its replacement merely visible.
                // Only a confirmed entry may seed retransmission after restart.
                #[cfg(not(all(test, sumeragi_core_mutation = "HC1010")))]
                sync_dir(&*self.faults, &self.instance_dir(instance))?;
                Ok(RecordState::Present(bytes))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(RecordState::Absent),
            Err(error) => Err(error),
        }
    }

    fn write(&self, instance: &Hash32, key: &PublicKey, bytes: &[u8]) -> io::Result<()> {
        let dir = self.instance_dir(instance);
        self.durable_dir(&dir)?;
        // O2: every earlier body is durable before this record can be. On the record's own
        // device `write_staged` orders them before its name and persists them with it.
        if !cfg!(all(test, sumeragi_core_mutation = "HC1081")) {
            fence_bodies(&*self.faults, &dir)?;
        }
        let name = Self::record_name(key);
        // Any refusal below leaves the record out of the set until its next durable write.
        let path = dir.join(&name);
        let settled = self.settled.lock().remove(&path);
        let takeover = Takeover::Exchange { settled };
        write_staged(&*self.faults, &dir, &name, bytes, takeover)?;
        self.settled.lock().insert(path);
        Ok(())
    }

    fn store_id(&self) -> io::Result<Option<u128>> {
        match fs::read(self.records_dir.join(STORE_ID_FILE)) {
            Ok(bytes) => match norito::decode_canonical::<StoreIdV1>(&bytes) {
                Ok(id) => Ok(Some(id.store_id)),
                // An unreadable id describes no record files. Like a missing one, it makes the
                // store-id check mark every logged key imported, which is always safe (§7.4).
                Err(error) => {
                    iroha_logger::warn!(
                        %error,
                        "sumeragi store-id file is corrupt; it counts as missing"
                    );
                    Ok(None)
                }
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn set_store_id(&self, id: u128) -> io::Result<()> {
        let bytes = norito::encode_canonical(&StoreIdV1 { store_id: id })
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
        self.durable_dir(&self.records_dir)?;
        write_atomic(&*self.faults, &self.records_dir, STORE_ID_FILE, &bytes)
    }

    fn log(&self) -> io::Result<Vec<LogEntry>> {
        Ok(self.read_log()?.0)
    }

    fn installation(&self) -> Option<parking_lot::MutexGuard<'_, ()>> {
        Some(self.installation.lock())
    }

    fn append_log(&self, entry: &LogEntry) -> io::Result<()> {
        let record = encode_log_entry(entry)?;
        let _guard = self.log_lock.lock();
        let (_, valid) = self.read_log()?;
        self.faults.before(FsStep::OpenLog, &self.log_path)?;
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&self.log_path)?;
        if file.metadata()?.len() != valid {
            self.faults.before(FsStep::TruncateLog, &self.log_path)?;
            file.set_len(valid)?;
        }
        file.seek(SeekFrom::Start(valid))?;
        let (head, tail) = record.split_at(record.len() / 2);
        self.faults.before(FsStep::AppendLog, &self.log_path)?;
        file.write_all(head)?;
        self.faults.before(FsStep::AppendLogRest, &self.log_path)?;
        file.write_all(tail)?;
        self.faults.before(FsStep::SyncLog, &self.log_path)?;
        file.sync_all()?;
        drop(file);
        // The log's directory entry (the file may have just been created) and that directory's
        // own entry.
        match self.log_path.parent().filter(|p| !p.as_os_str().is_empty()) {
            Some(parent) => {
                self.durable_dir(parent)?;
                sync_dir(&*self.faults, parent)
            }
            None => Ok(()),
        }
    }
}

/// The operator's one-shot assertion that the node's keys have never signed for the instances
/// started now (§7.4 rule 2), e.g. at a fresh network's genesis where every key was generated
/// off-node (kagami) and so counts as imported.
///
/// It comes only from the command-line flag of this boot (`--sumeragi-assert-fresh-key`), never
/// from a configuration key, so it cannot outlive the boot it was given for. Without it (or
/// without a key generated on this node) a fresh network never anchors its keys and never
/// commits.
#[derive(Debug)]
#[allow(missing_copy_implementations)] // a one-shot token: never copied or cloned
pub struct FreshKeyAssertion(());

impl FreshKeyAssertion {
    /// The assertion iff the operator passed the flag on this boot.
    pub fn from_operator_flag(asserted: bool) -> Option<Self> {
        asserted.then_some(Self(()))
    }
}

/// A fresh random 128-bit store id (§7.4 rule 3).
pub fn fresh_store_id() -> u128 {
    rand::random()
}

/// The §7.4 record-provenance steps when `instance` starts with `keys` (`(key, retired)`),
/// over `store` with random store ids ([`install_records`]): the store-id check, the
/// installation event of each `(instance, key)` the log lacks — an initial record only for a key
/// generated on this node or under the operator's [`FreshKeyAssertion`], and never over an
/// existing record file — and what is then on disk for each key (for `Init.records`).
///
/// # Errors
/// A store failure; the instance does not start.
pub fn install<R: RecordStore + ?Sized>(
    store: &R,
    crypto: &dyn Crypto,
    instance: &Hash32,
    genesis_epoch: EpochId,
    keys: &[(PublicKey, bool)],
    genesis_height: u64,
    assertion: Option<&FreshKeyAssertion>,
) -> io::Result<Vec<(PublicKey, RecordState, bool)>> {
    if assertion.is_some() {
        iroha_logger::warn!(
            %instance,
            "operator asserts that the node's consensus keys never signed for this instance"
        );
    }
    install_records(
        store,
        crypto,
        instance,
        genesis_epoch,
        keys,
        genesis_height,
        assertion.is_some(),
        &mut fresh_store_id,
    )
}

/// Record that `key` was generated on this node and never exported (§7.4 rule 3).
/// Lane records additionally require proof of a later activation under rule 2.
/// Check the store id first so a stale log is never made to look current.
///
/// # Errors
/// A store failure.
pub fn register_generated_key<R: RecordStore + ?Sized>(
    store: &R,
    key: &PublicKey,
) -> io::Result<()> {
    let _installation = store.installation();
    let mut log = store.log()?;
    reconcile_store_id(store, &mut log, &mut fresh_store_id)?;
    let store_id = fresh_store_id();
    store.set_store_id(store_id)?;
    store.append_log(&LogEntry::Key {
        key: key.clone(),
        generated: true,
        store_id,
    })
}

/// Quarantine the record store after an uncertain restoration (§7.4 rule 5, the operator's
/// one-shot `--sumeragi-storage-restored`, a node-local safety action): durably rename
/// `records_dir` to its first free sibling `<name>.quarantined-<k>` (`k = 1, 2, ...`), which is
/// never read again, and keep the installation log.
///
/// The next [`FileRecordStore::open`] creates an empty store without a store id while the log
/// has entries, so the store-id check marks every logged key imported (a key generated here
/// included) and every logged `(I, K)` is `Absent` and never re-created: every key anchors
/// through R2 before it signs, whatever the restored records said. Lost records are always
/// safe, restored ones are not. The rename is atomic: a crash leaves either the old store (the
/// operator passes the flag again) or the quarantined one, and a repetition quarantines the
/// store the previous start created, which is just as safe. The caller holds the store
/// exclusively (the node has not opened it).
///
/// Returns the quarantine path, or `None` when `records_dir` does not exist.
///
/// # Errors
/// Refuses a non-directory record store or a record path that overlaps the installation log
/// or another store (Kura and the retained body store). Propagates filesystem failures.
pub fn quarantine_record_store(
    records_dir: &Path,
    log_path: &Path,
    other_stores: &[&Path],
) -> io::Result<Option<PathBuf>> {
    quarantine_record_store_with_faults(&NoFaults, records_dir, log_path, other_stores)
}

/// Resolve through symlinks even when a suffix is missing. Every component traversed by a
/// protected path must survive the rename, including intermediate symlink targets.
fn resolved_quarantine_path(path: &Path, records: Option<&Path>) -> io::Result<PathBuf> {
    use std::path::Component;
    let mut pending = std::path::absolute(path)?;
    // Limit recursive symlink expansion just as a filesystem lookup does.
    'resolve: for _ in 0..=40 {
        let mut resolved = PathBuf::new();
        let mut components = pending.components();
        while let Some(component) = components.next() {
            if component == Component::ParentDir {
                resolved.pop();
                continue;
            }
            resolved.push(component.as_os_str());
            if let Component::Normal(_) = component {
                match fs::symlink_metadata(&resolved) {
                    Ok(metadata) if metadata.file_type().is_symlink() => {
                        let target = fs::read_link(&resolved)?;
                        resolved.pop();
                        pending = resolved.join(target).join(components.as_path());
                        continue 'resolve;
                    }
                    Ok(_) => resolved = fs::canonicalize(&resolved)?,
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error),
                }
                if records == Some(resolved.as_path()) {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        format!(
                            "protected storage path {} traverses the records directory",
                            path.display()
                        ),
                    ));
                }
            }
        }
        return Ok(resolved);
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        "too many symbolic links in storage path",
    ))
}

fn quarantine_record_store_with_faults(
    faults: &dyn Faults,
    records_dir: &Path,
    log_path: &Path,
    other_stores: &[&Path],
) -> io::Result<Option<PathBuf>> {
    let name = records_dir.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "the sumeragi records directory has no final component",
        )
    })?;
    let parent = records_dir
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    // Reconstruct the final entry without a trailing slash so lstat also checks a symlink
    // configured as `alias/` rather than following it.
    let source = parent.join(name);
    let resolved_records = resolved_quarantine_path(&source, None)?;
    let mut protected = Vec::new();
    for path in std::iter::once(log_path).chain(other_stores.iter().copied()) {
        let resolved = resolved_quarantine_path(path, Some(&resolved_records))?;
        if resolved.starts_with(&resolved_records) || resolved_records.starts_with(&resolved) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "sumeragi records directory {} overlaps protected path {}",
                    records_dir.display(),
                    path.display()
                ),
            ));
        }
        protected.push(resolved);
    }
    match fs::symlink_metadata(&source) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "sumeragi records path must be a directory",
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            // A previous rename may be visible even though the parent's sync failed.
            match fs::metadata(parent) {
                Ok(_) => sync_dir(faults, parent)?,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
            return Ok(None);
        }
        Err(error) => return Err(error),
    }
    let mut k = 1u64;
    let target = loop {
        let mut candidate = name.to_os_string();
        candidate.push(format!(".{QUARANTINE_INFIX}-{k}"));
        let resolved = resolved_records.with_file_name(&candidate);
        let candidate = parent.join(&candidate);
        if !protected.iter().any(|path| path.starts_with(&resolved)) {
            match fs::symlink_metadata(&candidate) {
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => break candidate,
                Err(error) => return Err(error),
            }
        }
        k = k
            .checked_add(1)
            .ok_or_else(|| io::Error::other("no free name"))?;
    };
    faults.before(FsStep::Rename, &target)?;
    fs::rename(&source, &target)?;
    sync_dir(faults, parent)?;
    Ok(Some(target))
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use iroha_sumeragi::testing::FakeCrypto;

    use super::*;

    const I: Hash32 = Hash32([0x11; 32]);
    const J: Hash32 = Hash32([0x22; 32]);

    fn key(byte: u8) -> PublicKey {
        PublicKey::new(vec![byte; 48]).unwrap()
    }

    /// A temporary node directory with `records/` and `keys/installation.log`.
    struct Node {
        dir: tempfile::TempDir,
    }

    impl Node {
        /// A node whose directories exist (so a store opens without file-system steps).
        fn new() -> Self {
            let node = Self {
                dir: tempfile::tempdir().unwrap(),
            };
            node.open();
            node
        }

        fn records(&self) -> PathBuf {
            self.dir.path().join("records")
        }

        fn log(&self) -> PathBuf {
            self.dir.path().join("keys").join("installation.log")
        }

        fn open(&self) -> FileRecordStore {
            FileRecordStore::open(self.records(), self.log()).unwrap()
        }

        fn open_faulty(&self, faults: Arc<dyn Faults>) -> FileRecordStore {
            FileRecordStore::open_with_faults(self.records(), self.log(), faults).unwrap()
        }
    }

    /// Fails every step from the `at`-th on (a crash, or a dead disk), or only the `at`-th with
    /// `once` (a transient `ENOSPC`/`EIO`); counts the steps.
    struct CrashAt {
        at: usize,
        once: bool,
        seen: AtomicUsize,
        error: fn() -> io::Error,
    }

    impl CrashAt {
        fn crash(at: usize) -> Arc<Self> {
            Arc::new(Self {
                at,
                once: false,
                seen: AtomicUsize::new(0),
                error: || io::Error::other("crash"),
            })
        }

        fn transient(at: usize, error: fn() -> io::Error) -> Arc<Self> {
            Arc::new(Self {
                at,
                once: true,
                seen: AtomicUsize::new(0),
                error,
            })
        }

        fn steps(&self) -> usize {
            self.seen.load(Ordering::SeqCst)
        }
    }

    impl Faults for CrashAt {
        fn before(&self, _step: FsStep, _path: &Path) -> io::Result<()> {
            let n = self.seen.fetch_add(1, Ordering::SeqCst);
            if n == self.at || (!self.once && n > self.at) {
                return Err((self.error)());
            }
            Ok(())
        }
    }

    fn enospc() -> io::Error {
        io::Error::from_raw_os_error(28)
    }

    fn eio() -> io::Error {
        io::Error::from_raw_os_error(5)
    }

    fn record(instance: Hash32, key: &PublicKey, height: u64) -> Vec<u8> {
        SafetyRecord::fresh(
            instance,
            iroha_sumeragi::testing::TEST_EPOCH.id,
            key.clone(),
            height,
            None,
        )
        .encode(&FakeCrypto::new())
        .unwrap()
    }

    /// The record of `(instance, key)` is absent or a complete, valid record — never torn.
    fn assert_whole(store: &FileRecordStore, instance: &Hash32, key: &PublicKey) -> Option<u64> {
        match store.load(instance, key).unwrap() {
            RecordState::Absent => None,
            RecordState::Present(bytes) => Some(
                SafetyRecord::decode(&FakeCrypto::new(), &bytes)
                    .expect("a record is never torn")
                    .height,
            ),
        }
    }

    fn started(store: &FileRecordStore, instance: &Hash32, k: &PublicKey) -> bool {
        store.log().unwrap().iter().any(
            |e| matches!(e, LogEntry::Instance { instance: i, key, .. } if i == instance && key == k),
        )
    }

    fn generated(store: &FileRecordStore, k: &PublicKey) -> Option<bool> {
        store.log().unwrap().iter().rev().find_map(|e| match e {
            LogEntry::Key { key, generated, .. } if key == k => Some(*generated),
            _ => None,
        })
    }

    fn native_record(instance: Hash32, key: &PublicKey, height: u64) -> Vec<u8> {
        SafetyRecord::fresh(
            instance,
            iroha_sumeragi::testing::TEST_EPOCH.id,
            key.clone(),
            height,
            None,
        )
        .encode(&crate::sumeragi::crypto::BlsCrypto::new())
        .unwrap()
    }

    #[test]
    fn inspect_safety_records_counts_lanes_and_retired_keys_without_installing() {
        let node = Node::new();
        let store = node.open();
        let dir = node.records().canonicalize().unwrap();
        let active = PublicKey::new(vec![7; iroha_crypto::ML_DSA_65_PUBLIC_KEY_BYTES]).unwrap();
        let retired = key(2);
        let bytes = native_record(I, &active, 8);
        store.write(&I, &active, &bytes).unwrap();
        store
            .write(&J, &active, &native_record(J, &active, 3))
            .unwrap();
        store
            .write(&I, &retired, &native_record(I, &retired, 6))
            .unwrap();
        store.mark_contradiction(&retired).unwrap();
        fs::write(
            store.instance_dir(&I).join("unfinished.record.tmp"),
            b"torn",
        )
        .unwrap();
        assert_eq!(inspect_safety_records(&dir, &I, &active).unwrap(), (8, 3));
        assert_eq!(fs::read(store.record_path(&I, &active)).unwrap(), bytes);
        assert!(!dir.join(STORE_ID_FILE).exists());
        assert!(!node.log().exists());
        let error = inspect_safety_records(&dir, &I, &retired).unwrap_err();
        assert!(error.get_ref().unwrap().is::<ContradictedKey>());
    }

    #[test]
    fn inspect_safety_records_requires_the_configured_root_without_creating_it() {
        let node = Node::new();
        let dir = node.records().canonicalize().unwrap();
        let store = node.open();
        let active = key(1);
        let retired = key(2);
        store
            .write(&J, &active, &native_record(J, &active, 4))
            .unwrap();
        store
            .write(&I, &retired, &native_record(I, &retired, 5))
            .unwrap();
        let error = inspect_safety_records(&dir, &I, &active).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert!(!store.record_path(&I, &active).exists());
        let missing = dir.join("missing");
        assert!(inspect_safety_records(&missing, &I, &active).is_err());
        assert!(!missing.exists());
    }

    #[test]
    fn inspect_safety_records_refuses_corruption_oversize_and_misplaced_records() {
        let node = Node::new();
        let store = node.open();
        let dir = node.records().canonicalize().unwrap();
        let active = key(1);
        let other = key(2);
        let mut corrupt = native_record(I, &active, 5);
        *corrupt.last_mut().unwrap() ^= 1;
        let check = |instance: Hash32, key: &PublicKey, reason: &str| {
            let error = inspect_safety_records(&dir, &I, &active).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
            assert_eq!(
                error.to_string(),
                format!(
                    "invalid Sumeragi safety record {}/{}: {reason}",
                    hex::encode(instance.0),
                    FileRecordStore::record_name(key)
                )
            );
        };
        store.write(&I, &active, &corrupt).unwrap();
        check(I, &active, "Checksum");
        store
            .write(
                &I,
                &active,
                &vec![0; iroha_sumeragi::safety::MAX_RECORD_BYTES + 1],
            )
            .unwrap();
        check(I, &active, "TooLarge");
        store
            .write(&I, &active, &native_record(I, &other, 5))
            .unwrap();
        check(I, &active, "WrongKey");
        store
            .write(&I, &active, &native_record(I, &active, 5))
            .unwrap();
        store
            .write(&J, &other, &native_record(I, &other, 5))
            .unwrap();
        check(J, &other, "WrongInstance");
        store
            .write(&J, &other, &native_record(J, &active, 5))
            .unwrap();
        check(J, &other, "WrongKey");
        store.write(&J, &other, &corrupt).unwrap();
        check(J, &other, "Checksum");
    }

    #[cfg(unix)]
    #[test]
    fn inspect_safety_records_refuses_an_indirect_root_record() {
        let node = Node::new();
        let store = node.open();
        let dir = node.records().canonicalize().unwrap();
        let active = key(1);
        let target = node.dir.path().join("outside");
        fs::write(&target, native_record(I, &active, 4)).unwrap();
        fs::create_dir(store.instance_dir(&I)).unwrap();
        std::os::unix::fs::symlink(target, store.record_path(&I, &active)).unwrap();
        assert!(inspect_safety_records(&dir, &I, &active).is_err());
    }

    #[test]
    fn records_round_trip_and_replace_atomically() {
        let node = Node::new();
        let store = node.open();
        let k = key(1);
        assert_eq!(store.load(&I, &k).unwrap(), RecordState::Absent);
        store.write(&I, &k, &record(I, &k, 3)).unwrap();
        store.write(&I, &k, &record(I, &k, 4)).unwrap();
        assert_eq!(
            store.load(&I, &k).unwrap(),
            RecordState::Present(record(I, &k, 4))
        );
        assert_eq!(store.load(&J, &k).unwrap(), RecordState::Absent);
        let path = store.record_path(&I, &k);
        assert!(path.starts_with(node.records().join(hex::encode(I.0))));
        assert!(path.to_string_lossy().ends_with(".record"));
        assert!(format!("{store:?}").contains("FileRecordStore"));
        assert_eq!(store.records_dir(), node.records());
        assert_eq!(store.log_path(), node.log());
        // Reopening sees the same files.
        assert_eq!(
            node.open().load(&I, &k).unwrap(),
            RecordState::Present(record(I, &k, 4))
        );
    }

    #[test]
    fn store_id_round_trip_and_corruption() {
        let node = Node::new();
        let store = node.open();
        assert_eq!(store.store_id().unwrap(), None);
        store.set_store_id(u128::MAX - 7).unwrap();
        assert_eq!(store.store_id().unwrap(), Some(u128::MAX - 7));
        // An unreadable id file counts as missing.
        fs::write(node.records().join(STORE_ID_FILE), b"garbage").unwrap();
        assert_eq!(store.store_id().unwrap(), None);
    }

    #[test]
    fn corrupt_store_id_marks_every_key_imported_and_is_rewritten() {
        let crypto = FakeCrypto::new();
        let node = Node::new();
        let store = node.open();
        let k = key(1);
        register_generated_key(&store, &k).unwrap();
        let epoch = iroha_sumeragi::testing::TEST_EPOCH.id;
        let got = install(&store, &crypto, &I, epoch, &[(k.clone(), false)], 1, None).unwrap();
        assert!(matches!(got[0].1, RecordState::Present(_)));
        // A torn id file, as concurrent installations once left it.
        fs::write(node.records().join(STORE_ID_FILE), b"garbage").unwrap();
        let store = node.open();
        let got = install(&store, &crypto, &J, epoch, &[(k.clone(), false)], 1, None).unwrap();
        assert_eq!(
            got[0].1,
            RecordState::Absent,
            "an imported key gets no initial record"
        );
        assert_eq!(generated(&store, &k), Some(false));
        let newest = store.log().unwrap().last().map(LogEntry::store_id);
        assert!(newest.is_some());
        assert_eq!(store.store_id().unwrap(), newest);
    }

    #[test]
    fn concurrent_installations_keep_one_whole_store_id() {
        let crypto = Arc::new(FakeCrypto::new());
        for _ in 0..8 {
            let node = Node::new();
            let store = Arc::new(node.open());
            let k = key(1);
            register_generated_key(&*store, &k).unwrap();
            let instances: Vec<Hash32> = (1..=8).map(|byte| Hash32([byte; 32])).collect();
            let threads: Vec<_> = instances
                .iter()
                .map(|instance| {
                    let (store, crypto, k, instance) = (
                        Arc::clone(&store),
                        Arc::clone(&crypto),
                        k.clone(),
                        *instance,
                    );
                    std::thread::spawn(move || {
                        install(
                            &*store,
                            &*crypto,
                            &instance,
                            iroha_sumeragi::testing::TEST_EPOCH.id,
                            &[(k, false)],
                            1,
                            None,
                        )
                    })
                })
                .collect();
            for thread in threads {
                let got = thread.join().unwrap().expect("every installation succeeds");
                assert!(matches!(got[0].1, RecordState::Present(_)));
            }
            let reopened = node.open();
            let newest = reopened.log().unwrap().last().map(LogEntry::store_id);
            assert!(newest.is_some());
            assert_eq!(reopened.store_id().unwrap(), newest, "no torn or stale id");
            assert!(
                instances
                    .iter()
                    .all(|instance| started(&reopened, instance, &k))
            );
        }
    }

    #[test]
    fn log_must_lie_outside_the_records_dir() {
        let node = Node::new();
        let inside = node.records().join("log");
        let err = FileRecordStore::open(node.records(), inside).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        let nested = node.records().join("a").join("..").join("log");
        assert!(FileRecordStore::open(node.records(), nested).is_err());
    }

    #[test]
    fn log_appends_and_survives_a_torn_or_corrupt_tail() {
        let node = Node::new();
        let store = node.open();
        let entries = [
            LogEntry::Key {
                key: key(1),
                generated: true,
                store_id: 1,
            },
            LogEntry::Instance {
                instance: I,
                key: key(1),
                store_id: 2,
            },
        ];
        for entry in &entries {
            store.append_log(entry).unwrap();
        }
        assert_eq!(store.log().unwrap(), entries);
        // A torn tail (half an entry) is ignored and cut off by the next append.
        let full = fs::read(node.log()).unwrap();
        let third = encode_log_entry(&LogEntry::Key {
            key: key(2),
            generated: false,
            store_id: 3,
        })
        .unwrap();
        let mut torn = full.clone();
        torn.extend_from_slice(&third[..third.len() / 2]);
        fs::write(node.log(), &torn).unwrap();
        assert_eq!(store.log().unwrap(), entries);
        let next = LogEntry::Key {
            key: key(3),
            generated: false,
            store_id: 4,
        };
        store.append_log(&next).unwrap();
        let mut expected = entries.to_vec();
        expected.push(next);
        assert_eq!(store.log().unwrap(), expected);
        // A corrupt entry ends the log there (every later entry is dropped: the store-id check
        // then sees a mismatch, which is safe).
        let mut corrupt = fs::read(node.log()).unwrap();
        let second_start = full.len() / 2;
        corrupt[second_start + 10] ^= 0xFF;
        fs::write(node.log(), &corrupt).unwrap();
        assert!(store.log().unwrap().len() < expected.len());
        // An absurd length prefix is a corrupt tail too.
        fs::write(node.log(), u32::MAX.to_le_bytes()).unwrap();
        assert!(store.log().unwrap().is_empty());
        assert_eq!(parse_log(&[1, 2]).0, Vec::new());
    }

    #[test]
    fn helpers_create_durable_dirs_and_write_atomically() {
        let node = Node::new();
        let dir = node.dir.path().join("a").join("b");
        create_dir_durable(&NoFaults, &dir).unwrap();
        assert!(dir.is_dir());
        create_dir_durable(&NoFaults, &dir).unwrap();
        write_atomic(&NoFaults, &dir, "f", b"one").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                fs::metadata(dir.join("f")).unwrap().permissions().mode() & 0o077,
                0
            );
        }
        // A failure before the rename keeps the old file.
        let fail = CrashAt::transient(4, enospc);
        assert!(write_atomic(&*fail, &dir, "f", b"two").is_err());
        assert_eq!(fs::read(dir.join("f")).unwrap(), b"one");
        // The file can be visible after rename while its publication still needs a retry.
        let fail = CrashAt::transient(5, eio);
        assert!(write_atomic(&*fail, &dir, "f", b"three").is_err());
        assert_eq!(fs::read(dir.join("f")).unwrap(), b"three");
        write_atomic(&NoFaults, &dir, "f", b"three").unwrap();
        assert_eq!(fs::read(dir.join("f")).unwrap(), b"three");
        sync_dir(&NoFaults, &dir).unwrap();
        assert!(NoFaults.before(FsStep::Remove, &dir).is_ok());
    }

    /// After its first two writes a record only overwrites its two files in turn. A write whose
    /// directory flush was refused may still find the acknowledged record under the staging name
    /// after a crash: the next one takes a new file.
    #[cfg(any(target_vendor = "apple", target_os = "linux"))]
    #[test]
    fn a_record_overwrites_its_previous_file_only_after_a_durable_exchange() {
        use std::{os::unix::fs::MetadataExt as _, sync::atomic::AtomicBool};

        struct RefuseFlush(AtomicBool);
        impl Faults for RefuseFlush {
            fn before(&self, step: FsStep, _path: &Path) -> io::Result<()> {
                if step == FsStep::SyncDir && self.0.load(Ordering::SeqCst) {
                    return Err(eio());
                }
                Ok(())
            }
        }
        let node = Node::new();
        let k = key(4);
        let faults = Arc::new(RefuseFlush(AtomicBool::new(false)));
        let store = node.open_faulty(faults.clone());
        let path = store.record_path(&I, &k);
        let staging = path.with_extension(format!("{RECORD_EXTENSION}.{TEMP_SUFFIX}"));
        let inode = |path: &Path| fs::metadata(path).unwrap().ino();
        let write = |height: u64| {
            let bytes = record(I, &k, height);
            store.write(&I, &k, &bytes).unwrap();
            assert_eq!(fs::read(&path).unwrap(), bytes);
        };
        write(1);
        assert!(!staging.exists());
        let first = inode(&path);
        write(2);
        let second = inode(&path);
        assert_eq!(inode(&staging), first);
        write(3);
        assert_eq!((inode(&path), inode(&staging)), (first, second));
        assert_eq!(fs::read(&staging).unwrap(), record(I, &k, 2));
        // A shorter record leaves nothing of the longer one it overwrites.
        store.write(&I, &k, b"short").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"short");
        write(4);
        assert_eq!((inode(&path), inode(&staging)), (first, second));

        // The names are exchanged but not flushed: `first` may still be the durable record.
        faults.0.store(true, Ordering::SeqCst);
        assert!(store.write(&I, &k, &record(I, &k, 5)).is_err());
        faults.0.store(false, Ordering::SeqCst);
        assert_eq!((inode(&path), inode(&staging)), (second, first));
        let mut durable = fs::File::open(&staging).unwrap();
        write(5);
        assert!(![first, second].contains(&inode(&path)));
        let mut kept = Vec::new();
        io::Read::read_to_end(&mut durable, &mut kept).unwrap();
        assert_eq!(kept, record(I, &k, 4));
    }

    /// A caller that replaces a record by rename need not know of an exchange before it. It must not
    /// write into the file that a crash can still bring back as the record.
    #[cfg(any(target_vendor = "apple", target_os = "linux"))]
    #[test]
    fn a_plain_replacement_never_writes_into_an_exchanged_record() {
        struct RefuseFlush;
        impl Faults for RefuseFlush {
            fn before(&self, step: FsStep, path: &Path) -> io::Result<()> {
                if step == FsStep::SyncDir && path.ends_with(hex::encode(I.0)) {
                    return Err(eio());
                }
                Ok(())
            }
        }
        let node = Node::new();
        let k = key(4);
        node.open().write(&I, &k, &record(I, &k, 1)).unwrap();
        // The names are exchanged but not flushed: the first record may still be the durable one.
        let refusing = node.open_faulty(Arc::new(RefuseFlush));
        assert!(refusing.write(&I, &k, &record(I, &k, 2)).is_err());
        let path = refusing.record_path(&I, &k);
        let staging = path.with_extension(format!("{RECORD_EXTENSION}.{TEMP_SUFFIX}"));
        let mut durable = fs::File::open(&staging).unwrap();

        let name = FileRecordStore::record_name(&k);
        let replacement = record(I, &k, 3);
        write_atomic(&NoFaults, path.parent().unwrap(), &name, &replacement).unwrap();
        assert_eq!(fs::read(&path).unwrap(), replacement);
        assert!(!staging.exists());
        let mut kept = Vec::new();
        io::Read::read_to_end(&mut durable, &mut kept).unwrap();
        assert_eq!(
            kept,
            record(I, &k, 1),
            "a plain replacement must leave the bytes that a crash can bring back"
        );
    }

    /// The exchange writes into the file of an earlier record, so it has to set the mode again: a
    /// record that an earlier build left open to its group must not return on every second write.
    #[cfg(unix)]
    #[test]
    fn a_group_accessible_record_never_returns_after_a_write() {
        use std::os::unix::fs::PermissionsExt as _;

        let node = Node::new();
        let k = key(4);
        let earlier = node.open();
        let path = earlier.record_path(&I, &k);
        earlier.write(&I, &k, &record(I, &k, 1)).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o664)).unwrap();
        drop(earlier);
        let store = node.open();
        for height in 2..=5 {
            let bytes = record(I, &k, height);
            store.write(&I, &k, &bytes).unwrap();
            assert_eq!(fs::read(&path).unwrap(), bytes);
            let mode = fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "record of height {height}");
        }
    }

    /// Only a file may be replaced under the staging name. Anything else refuses the write and
    /// stays, whether or not the last exchange of this store is durable.
    #[cfg(unix)]
    #[test]
    fn a_directory_under_the_staging_name_refuses_a_record() {
        let node = Node::new();
        let k = key(4);
        let store = node.open();
        store.write(&I, &k, &record(I, &k, 1)).unwrap();
        let path = store.record_path(&I, &k);
        let staging = path.with_extension(format!("{RECORD_EXTENSION}.{TEMP_SUFFIX}"));
        fs::create_dir(&staging).unwrap();
        assert!(store.write(&I, &k, &record(I, &k, 2)).is_err());
        drop(store);
        assert!(node.open().write(&I, &k, &record(I, &k, 3)).is_err());
        assert_eq!(fs::read(&path).unwrap(), record(I, &k, 1));
        assert!(staging.is_dir());
        fs::remove_dir(&staging).unwrap();
        node.open().write(&I, &k, &record(I, &k, 4)).unwrap();
        assert_eq!(fs::read(&path).unwrap(), record(I, &k, 4));
    }

    #[cfg(unix)]
    #[test]
    fn atomic_record_refuses_a_redirected_staging_file() {
        let node = Node::new();
        let dir = node.dir.path();
        fs::write(dir.join("unrelated"), b"original").unwrap();
        std::os::unix::fs::symlink(dir.join("unrelated"), dir.join("record.tmp")).unwrap();
        assert!(write_atomic(&NoFaults, dir, "record", b"replacement").is_err());
        assert_eq!(fs::read(dir.join("unrelated")).unwrap(), b"original");
        assert!(!dir.join("record").exists());
    }

    #[test]
    fn restart_retries_directory_sync_before_returning_visible_record() {
        struct RefusePublication;
        impl Faults for RefusePublication {
            fn before(&self, step: FsStep, path: &Path) -> io::Result<()> {
                if matches!(step, FsStep::SyncDir)
                    && path.file_name() == Some(std::ffi::OsStr::new(&hex::encode(I.0)))
                {
                    return Err(eio());
                }
                Ok(())
            }
        }
        let node = Node::new();
        let k = key(4);
        let original = node.open();
        original.write(&I, &k, &record(I, &k, 1)).unwrap();
        let replacement = record(I, &k, 2);
        let refuse = || node.open_faulty(Arc::new(RefusePublication));
        assert!(refuse().write(&I, &k, &replacement).is_err());
        assert_eq!(fs::read(original.record_path(&I, &k)).unwrap(), replacement);
        assert!(
            refuse().load(&I, &k).is_err(),
            "restart must confirm the visible safety record directory"
        );
        assert_eq!(
            node.open().load(&I, &k).unwrap(),
            RecordState::Present(replacement)
        );
    }

    #[cfg(windows)]
    #[test]
    fn native_atomic_record_refuses_redirected_staging_and_retries_every_step() {
        struct Redirect {
            target: PathBuf,
            steps: Mutex<Vec<FsStep>>,
        }
        impl Faults for Redirect {
            fn before(&self, step: FsStep, path: &Path) -> io::Result<()> {
                let mut steps = self.steps.lock();
                if steps.is_empty() && step == FsStep::CreateTemp {
                    std::os::windows::fs::symlink_file(&self.target, path).unwrap();
                }
                steps.push(step);
                Ok(())
            }
        }
        let node = Node::new();
        let dir = node.dir.path();
        let target = dir.join("unrelated");
        fs::write(&target, b"original").unwrap();
        let faults = Redirect {
            target,
            steps: Mutex::default(),
        };
        let error = write_atomic(&faults, dir, "record", b"replacement").unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(*faults.steps.lock(), [FsStep::CreateTemp]);
        assert!(!dir.join("record").exists());
        write_atomic(&faults, dir, "record", b"replacement").unwrap();
        assert_eq!(
            &faults.steps.lock()[1..],
            &[
                FsStep::CreateTemp,
                FsStep::WriteTemp,
                FsStep::WriteTempRest,
                FsStep::SyncFile,
                FsStep::Rename,
                FsStep::SyncDir,
            ]
        );
        assert_eq!(fs::read(dir.join("record")).unwrap(), b"replacement");
        assert_eq!(fs::read(faults.target).unwrap(), b"original");
    }

    /// `ENOSPC` and `EIO` at any step of a record write fail the write without leaving a
    /// partial record; the retry (the persistence worker's) succeeds.
    #[test]
    fn disk_errors_fail_writes_cleanly_and_retries_succeed() {
        let node = Node::new();
        let k = key(4);
        node.open().write(&I, &k, &record(I, &k, 1)).unwrap();
        let probe = CrashAt::crash(usize::MAX);
        node.open_faulty(probe.clone())
            .write(&I, &k, &record(I, &k, 2))
            .unwrap();
        let steps = probe.steps();
        assert!(steps >= 6, "temp, write, rest, sync, rename, dir sync");
        for error in [enospc, eio] {
            for at in 0..steps {
                let store = node.open_faulty(CrashAt::transient(at, error));
                let err = store.write(&I, &k, &record(I, &k, 5)).unwrap_err();
                assert!(matches!(err.raw_os_error(), Some(28 | 5)));
                assert!(matches!(assert_whole(&store, &I, &k), Some(2 | 5)));
                store.write(&I, &k, &record(I, &k, 5)).unwrap();
                assert_eq!(assert_whole(&store, &I, &k), Some(5));
                store.write(&I, &k, &record(I, &k, 2)).unwrap();
            }
        }
    }

    /// Crash matrix of a first boot under the operator's assertion (every key imported): a
    /// kill before each file-system step. Afterwards the record is never torn, an `(I, K)`
    /// entry never exists without the record, and the next boot — with the assertion again or
    /// without it — ends in a safe state: with it the key is installed; without it a record is
    /// present only if the crashed boot wrote it.
    #[test]
    fn crash_matrix_first_boot_with_assertion() {
        let crypto = FakeCrypto::new();
        let k = key(7);
        let keys = [(k.clone(), false)];
        let assertion = FreshKeyAssertion::from_operator_flag(true);
        let probe = CrashAt::crash(usize::MAX);
        {
            let node = Node::new();
            install(
                &node.open_faulty(probe.clone()),
                &crypto,
                &I,
                iroha_sumeragi::testing::TEST_EPOCH.id,
                &keys,
                1,
                assertion.as_ref(),
            )
            .unwrap();
        }
        let steps = probe.steps();
        assert!(steps > 20, "{steps} steps");
        for at in 0..steps {
            for again in [true, false] {
                let node = Node::new();
                let crashed = node.open_faulty(CrashAt::crash(at));
                assert!(
                    install(
                        &crashed,
                        &crypto,
                        &I,
                        iroha_sumeragi::testing::TEST_EPOCH.id,
                        &keys,
                        1,
                        assertion.as_ref()
                    )
                    .is_err()
                );
                drop(crashed);
                let store = node.open();
                let written = assert_whole(&store, &I, &k);
                assert!(
                    !started(&store, &I, &k) || written == Some(1),
                    "crash at {at}: an entry without its record"
                );
                let flag = FreshKeyAssertion::from_operator_flag(again);
                let got = install(
                    &store,
                    &crypto,
                    &I,
                    iroha_sumeragi::testing::TEST_EPOCH.id,
                    &keys,
                    1,
                    flag.as_ref(),
                )
                .unwrap();
                if again || written.is_some() {
                    assert_eq!(got[0].1, RecordState::Present(record(I, &k, 1)), "at {at}");
                } else {
                    assert_eq!(got[0].1, RecordState::Absent, "at {at}");
                }
                assert!(started(&store, &I, &k));
                assert_eq!(generated(&store, &k), Some(false), "an imported key");
            }
        }
    }

    /// Crash matrix of an installation event over a live record (a key store restored from a
    /// backup older than the `(I, K)` entry): whatever step the kill hits, the live record is
    /// never overwritten.
    #[test]
    fn crash_matrix_installation_never_overwrites_a_record() {
        let crypto = FakeCrypto::new();
        let k = key(8);
        let keys = [(k.clone(), false)];
        let live = record(I, &k, 9);
        let setup = |node: &Node| {
            let store = node.open();
            register_generated_key(&store, &k).unwrap();
            store.write(&I, &k, &live).unwrap();
        };
        let probe = CrashAt::crash(usize::MAX);
        {
            let node = Node::new();
            setup(&node);
            let flag = FreshKeyAssertion::from_operator_flag(true);
            install(
                &node.open_faulty(probe.clone()),
                &crypto,
                &I,
                iroha_sumeragi::testing::TEST_EPOCH.id,
                &keys,
                1,
                flag.as_ref(),
            )
            .unwrap();
        }
        for at in 0..probe.steps() {
            let node = Node::new();
            setup(&node);
            let flag = FreshKeyAssertion::from_operator_flag(true);
            let _ = install(
                &node.open_faulty(CrashAt::crash(at)),
                &crypto,
                &I,
                iroha_sumeragi::testing::TEST_EPOCH.id,
                &keys,
                1,
                flag.as_ref(),
            );
            let store = node.open();
            assert_eq!(assert_whole(&store, &I, &k), Some(9), "crash at {at}");
            let got = install(
                &store,
                &crypto,
                &I,
                iroha_sumeragi::testing::TEST_EPOCH.id,
                &keys,
                1,
                flag.as_ref(),
            )
            .unwrap();
            assert_eq!(
                got[0].1,
                RecordState::Present(live.clone()),
                "crash at {at}"
            );
        }
    }

    /// Crash matrix of the store-id check: two keys generated on the node, instance `I`
    /// started, then the record store is replaced (new disk). Whatever step a kill hits while
    /// the keys are marked imported, a later start of a new instance `J` writes no initial
    /// record for either key without the operator's assertion.
    #[test]
    fn crash_matrix_store_id_mismatch_marks_every_key_imported() {
        let crypto = FakeCrypto::new();
        let (a, b) = (key(1), key(2));
        let setup = |node: &Node| {
            let store = node.open();
            register_generated_key(&store, &a).unwrap();
            register_generated_key(&store, &b).unwrap();
            let got = install(
                &store,
                &crypto,
                &I,
                iroha_sumeragi::testing::TEST_EPOCH.id,
                &[(a.clone(), false), (b.clone(), false)],
                1,
                None,
            )
            .unwrap();
            assert!(
                got.iter()
                    .all(|(_, s, _)| matches!(s, RecordState::Present(_)))
            );
            // A new, empty record store (new disk).
            fs::remove_dir_all(node.records()).unwrap();
            node.open();
        };
        let keys = [(a.clone(), false), (b.clone(), false)];
        let probe = CrashAt::crash(usize::MAX);
        {
            let node = Node::new();
            setup(&node);
            let got = install(
                &node.open_faulty(probe.clone()),
                &crypto,
                &J,
                iroha_sumeragi::testing::TEST_EPOCH.id,
                &keys,
                1,
                None,
            )
            .unwrap();
            assert!(got.iter().all(|(_, s, _)| *s == RecordState::Absent));
        }
        for at in 0..probe.steps() {
            let node = Node::new();
            setup(&node);
            let _ = install(
                &node.open_faulty(CrashAt::crash(at)),
                &crypto,
                &J,
                iroha_sumeragi::testing::TEST_EPOCH.id,
                &keys,
                1,
                None,
            );
            let store = node.open();
            let got = install(
                &store,
                &crypto,
                &J,
                iroha_sumeragi::testing::TEST_EPOCH.id,
                &keys,
                1,
                None,
            )
            .unwrap();
            assert!(
                got.iter().all(|(_, s, _)| *s == RecordState::Absent),
                "crash at {at}: {got:?}"
            );
            assert_eq!(generated(&store, &a), Some(false), "crash at {at}");
            assert_eq!(generated(&store, &b), Some(false), "crash at {at}");
            // `I` was started: its records stay Absent (never re-created, rule 4).
            let got = install(
                &store,
                &crypto,
                &I,
                iroha_sumeragi::testing::TEST_EPOCH.id,
                &keys,
                1,
                None,
            )
            .unwrap();
            assert!(got.iter().all(|(_, s, _)| *s == RecordState::Absent));
        }
    }

    /// A key generated here gets its initial record at every instance it starts; registering
    /// it never hides a stale log (the store-id check runs first).
    #[test]
    fn generated_keys_install_automatically() {
        let crypto = FakeCrypto::new();
        let node = Node::new();
        let store = node.open();
        let (a, b) = (key(1), key(2));
        register_generated_key(&store, &a).unwrap();
        assert_eq!(generated(&store, &a), Some(true));
        for instance in [I, J] {
            let got = install(
                &store,
                &crypto,
                &instance,
                iroha_sumeragi::testing::TEST_EPOCH.id,
                &[(a.clone(), false)],
                1,
                None,
            )
            .unwrap();
            assert_eq!(got[0].1, RecordState::Present(record(instance, &a, 1)));
        }
        // The record store is replaced; registering another key first marks `a` imported.
        fs::remove_dir_all(node.records()).unwrap();
        let store = node.open();
        assert!(!store.instance_dir(&I).exists());
        register_generated_key(&store, &b).unwrap();
        assert_eq!(generated(&store, &a), Some(false));
        assert_eq!(generated(&store, &b), Some(true));
        let other = Hash32([0x33; 32]);
        let got = install(
            &store,
            &crypto,
            &other,
            iroha_sumeragi::testing::TEST_EPOCH.id,
            &[(a.clone(), false), (b.clone(), true)],
            1,
            None,
        )
        .unwrap();
        assert_eq!(got[0].1, RecordState::Absent);
        assert_eq!(got[1].1, RecordState::Present(record(other, &b, 1)));
        assert!(got[1].2, "retired flag passed through");
        assert_ne!(fresh_store_id(), fresh_store_id());
        assert!(FreshKeyAssertion::from_operator_flag(false).is_none());
    }

    /// A node whose generated key `a` and asserted key `b` signed at `I` up to height 7.
    fn signed_node(crypto: &FakeCrypto, a: &PublicKey, b: &PublicKey) -> Node {
        let node = Node::new();
        let store = node.open();
        register_generated_key(&store, a).unwrap();
        let assertion = FreshKeyAssertion::from_operator_flag(true);
        let got = install(
            &store,
            crypto,
            &I,
            iroha_sumeragi::testing::TEST_EPOCH.id,
            &[(a.clone(), false), (b.clone(), false)],
            1,
            assertion.as_ref(),
        )
        .unwrap();
        assert!(
            got.iter()
                .all(|(_, s, _)| matches!(s, RecordState::Present(_)))
        );
        store.write(&I, a, &record(I, a, 7)).unwrap();
        store.write(&I, b, &record(I, b, 7)).unwrap();
        node
    }

    /// After a quarantine every key, the generated one included, is `Absent` at every instance:
    /// at the started one (never re-created, rule 4) and at a new one (marked imported).
    fn assert_every_key_anchors(node: &Node, a: &PublicKey, b: &PublicKey) {
        let crypto = FakeCrypto::new();
        let store = node.open();
        for instance in [I, J] {
            let got = install(
                &store,
                &crypto,
                &instance,
                iroha_sumeragi::testing::TEST_EPOCH.id,
                &[(a.clone(), false), (b.clone(), false)],
                1,
                None,
            )
            .unwrap();
            assert!(
                got.iter().all(|(_, s, _)| *s == RecordState::Absent),
                "{instance:?}: {got:?}"
            );
        }
        assert_eq!(
            generated(&store, a),
            Some(false),
            "the generated key is imported"
        );
        assert!(
            started(&store, &I, a) && started(&store, &I, b),
            "the log is kept"
        );
    }

    fn assert_contradicted(store: &FileRecordStore, key: &PublicKey) {
        let error = store.check_signing_key(key).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(error.get_ref().unwrap().is::<ContradictedKey>());
        assert_eq!(error.to_string(), CONTRADICTED_KEY);
    }

    #[test]
    fn contradiction_follows_only_the_signing_key_until_quarantine() {
        let (a, b) = (key(1), key(2));
        let node = signed_node(&FakeCrypto::new(), &a, &b);
        let log = fs::read(node.log()).unwrap();
        let marker = {
            let store = node.open();
            store.check_signing_key(&a).unwrap();
            store.mark_contradiction(&a).unwrap();
            // A late persistence completion for either instance cannot clear the refusal.
            for instance in [I, J] {
                store
                    .write(&instance, &a, &record(instance, &a, 8))
                    .unwrap();
            }
            store.contradiction_path(&a)
        };
        assert_eq!(marker.parent(), Some(node.records().as_path()));
        assert!(marker.is_dir());
        let restarted = node.open();
        assert_contradicted(&restarted, &a);
        restarted.check_signing_key(&b).unwrap();
        restarted.check_signing_key(&key(3)).unwrap();
        assert_contradicted(&restarted, &a);
        drop(restarted);

        let aside = quarantine_record_store(&node.records(), &node.log(), &[])
            .unwrap()
            .unwrap();
        assert!(aside.join(marker.file_name().unwrap()).is_dir());
        assert_eq!(fs::read(node.log()).unwrap(), log);
        node.open().check_signing_key(&a).unwrap();
        assert_every_key_anchors(&node, &a, &b);
    }

    /// A process crash before mkdir leaves the previous image. Once the entry is visible,
    /// even a crash before the parent sync causes a refusal if that entry survives.
    #[test]
    fn contradiction_crash_matrix_refuses_every_surviving_marker() {
        let a = key(1);
        // Sync the store's parent, create the marker, sync the store.
        for at in 0..=3 {
            let node = Node::new();
            let result = node.open_faulty(CrashAt::crash(at)).mark_contradiction(&a);
            assert_eq!(result.is_ok(), at == 3, "crash at {at}");
            let restarted = node.open();
            if at < 2 {
                restarted.check_signing_key(&a).unwrap();
            } else {
                assert_contradicted(&restarted, &a);
            }
        }
    }

    #[test]
    fn contradiction_retries_the_parent_sync_for_a_visible_marker() {
        let node = Node::new();
        let a = key(1);
        let failed_sync = CrashAt::transient(2, eio);
        let store = node.open_faulty(failed_sync.clone());
        assert_eq!(
            store.mark_contradiction(&a).unwrap_err().raw_os_error(),
            Some(5)
        );
        assert_contradicted(&store, &a);
        store.mark_contradiction(&a).unwrap();
        assert_eq!(failed_sync.steps(), 5, "retry mkdir and sync the store");
        assert_contradicted(&node.open(), &a);
    }

    #[test]
    fn contradiction_check_refuses_malformed_entries_and_missing_store() {
        let node = Node::new();
        let a = key(1);
        let store = node.open();
        fs::write(store.contradiction_path(&a), b"unexpected").unwrap();
        assert_contradicted(&store, &a);
        #[cfg(unix)]
        {
            let b = key(2);
            std::os::unix::fs::symlink("absent", store.contradiction_path(&b)).unwrap();
            assert_contradicted(&store, &b);
        }
        fs::remove_dir_all(node.records()).unwrap();
        assert_eq!(
            store.check_signing_key(&a).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }

    #[test]
    fn quarantine_turns_restored_records_into_lost_ones() {
        let crypto = FakeCrypto::new();
        let (a, b) = (key(1), key(2));
        let node = signed_node(&crypto, &a, &b);
        let before = record(I, &a, 7);
        // An unflagged restart trusts the intact store id and the restored height-7 record.
        let unchanged = install(
            &node.open(),
            &crypto,
            &I,
            iroha_sumeragi::testing::TEST_EPOCH.id,
            &[(a.clone(), false)],
            1,
            None,
        )
        .unwrap();
        assert_eq!(unchanged[0].1, RecordState::Present(before.clone()));
        assert_eq!(
            unchanged.get(1),
            Some(&(b.clone(), RecordState::Present(record(I, &b, 7)), true))
        );
        let quarantined = quarantine_record_store(&node.records(), &node.log(), &[])
            .unwrap()
            .expect("the store exists");
        assert_eq!(quarantined, node.dir.path().join("records.quarantined-1"));
        assert!(!node.records().exists());
        assert!(node.log().is_file(), "the installation log stays");
        // Even the omitted generated key has lost its record. Reconciliation
        // demotes it and keeps its R2 slot without consulting quarantined bytes.
        let recovered = install(
            &node.open(),
            &crypto,
            &I,
            iroha_sumeragi::testing::TEST_EPOCH.id,
            &[(b.clone(), false)],
            1,
            None,
        )
        .unwrap();
        assert_eq!(
            recovered,
            vec![
                (b.clone(), RecordState::Absent, false),
                (a.clone(), RecordState::Absent, true)
            ]
        );
        assert_every_key_anchors(&node, &a, &b);
        // The quarantined store is never read or changed.
        let aside = quarantined
            .join(hex::encode(I.0))
            .join(FileRecordStore::record_name(&a));
        assert_eq!(fs::read(aside).unwrap(), before);
        assert!(quarantined.join(STORE_ID_FILE).is_file());
    }

    #[test]
    fn quarantine_repeats_safely_and_skips_an_absent_store() {
        let crypto = FakeCrypto::new();
        let (a, b) = (key(1), key(2));
        let node = signed_node(&crypto, &a, &b);
        let first = quarantine_record_store(&node.records(), &node.log(), &[]).unwrap();
        // Repeated before any start: nothing is left to quarantine.
        assert_eq!(
            quarantine_record_store(&node.records(), &node.log(), &[]).unwrap(),
            None
        );
        assert_every_key_anchors(&node, &a, &b);
        // Repeated after a start: the store that start created goes aside too.
        let second = quarantine_record_store(&node.records(), &node.log(), &[])
            .unwrap()
            .expect("the started store exists");
        assert_eq!(second, node.dir.path().join("records.quarantined-2"));
        assert!(first.is_some_and(|first| first.join(STORE_ID_FILE).is_file()));
        assert_every_key_anchors(&node, &a, &b);
    }

    /// A crash at every step, then a restart without the flag (the operator did not see the
    /// quarantine complete): either the old store is intact and nothing changed, or the
    /// quarantine is visible and every key anchors through R2. A crash after the quarantine and
    /// before the re-anchoring start behaves like the completed quarantine.
    #[test]
    fn crash_matrix_quarantine_then_restart() {
        let crypto = FakeCrypto::new();
        let (a, b) = (key(1), key(2));
        let probe = CrashAt::crash(usize::MAX);
        {
            let node = signed_node(&crypto, &a, &b);
            quarantine_record_store_with_faults(&*probe, &node.records(), &node.log(), &[])
                .unwrap();
        }
        assert_eq!(probe.steps(), 2, "the rename and the parent sync");
        for at in 0..=probe.steps() {
            let node = signed_node(&crypto, &a, &b);
            let crash = CrashAt::crash(at);
            let result =
                quarantine_record_store_with_faults(&*crash, &node.records(), &node.log(), &[]);
            assert_eq!(result.is_ok(), at == probe.steps(), "crash at {at}");
            if node.records().exists() {
                assert_eq!(at, 0, "only a crash before the rename keeps the store");
                assert_eq!(assert_whole(&node.open(), &I, &a), Some(7));
            } else {
                assert!(node.dir.path().join("records.quarantined-1").is_dir());
                assert_every_key_anchors(&node, &a, &b);
            }
        }
    }

    #[test]
    fn quarantine_refuses_a_log_inside_the_records_dir() {
        let node = Node::new();
        let inside = node.records().join("installation.log");
        let error = quarantine_record_store(&node.records(), &inside, &[]).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert!(node.records().is_dir(), "nothing is renamed");
        assert_eq!(
            quarantine_record_store(Path::new("/"), &node.log(), &[])
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
    }

    #[test]
    fn quarantine_retries_a_failed_parent_sync_even_when_records_are_absent() {
        let node = Node::new();
        let quarantine = |faults: &dyn Faults| {
            quarantine_record_store_with_faults(faults, &node.records(), &node.log(), &[])
        };
        assert!(quarantine(&*CrashAt::crash(1)).is_err());
        assert!(!node.records().exists());
        let failed_sync = CrashAt::transient(0, eio);
        assert_eq!(
            quarantine(&*failed_sync).unwrap_err().raw_os_error(),
            Some(5)
        );
        assert_eq!(quarantine(&*failed_sync).unwrap(), None);
        assert_eq!(failed_sync.steps(), 2);
    }

    #[test]
    fn quarantine_reserves_missing_protected_paths_and_rejects_a_regular_file() {
        let node = Node::new();
        let root = node.dir.path();
        let missing_log = root.join("records.quarantined-1/keys/log");
        assert_eq!(
            quarantine_record_store(&node.records(), &missing_log, &[]).unwrap(),
            Some(root.join("records.quarantined-2"))
        );
        let missing_store = root.join("absent/records");
        assert_eq!(
            quarantine_record_store(&missing_store, &node.log(), &[]).unwrap(),
            None
        );
        assert!(!root.join("absent").exists());
        fs::write(node.records(), b"unrelated").unwrap();
        let error = quarantine_record_store(&node.records(), &node.log(), &[]).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(fs::read(node.records()).unwrap(), b"unrelated");
    }

    #[cfg(unix)]
    #[test]
    fn quarantine_refuses_an_aliased_log_or_record_directory() {
        use std::os::unix::fs::symlink;
        let node = Node::new();
        let alias = node.dir.path().join("alias");
        symlink(node.records(), &alias).unwrap();
        for (records, log) in [
            (node.records(), alias.join("absent/log")),
            (alias.join(""), node.log()),
        ] {
            let error = quarantine_record_store(&records, &log, &[]).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        }
        let log = node.records().join("log");
        fs::write(&log, b"installation").unwrap();
        symlink(&log, node.log()).unwrap();
        let error = quarantine_record_store(&node.records(), &node.log(), &[]).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(fs::read(node.log()).unwrap(), b"installation");
        // The log itself can live outside records while its configured alias traverses a
        // link inside them. Its pathname must remain usable after quarantine.
        fs::remove_file(node.log()).unwrap();
        let retained = node.dir.path().join("retained");
        fs::write(&retained, b"retained").unwrap();
        let intermediate = node.records().join("log-alias");
        symlink(&retained, &intermediate).unwrap();
        symlink(&intermediate, node.log()).unwrap();
        let error = quarantine_record_store(&node.records(), &node.log(), &[]).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(fs::read(node.log()).unwrap(), b"retained");
        assert!(alias.is_symlink());
    }

    #[test]
    fn log_entries_round_trip_through_norito() {
        for entry in [
            LogEntry::Key {
                key: key(5),
                generated: true,
                store_id: u128::MAX,
            },
            LogEntry::Instance {
                instance: J,
                key: key(6),
                store_id: 0,
            },
        ] {
            let bytes = encode_log_entry(&entry).unwrap();
            assert_eq!(parse_log(&bytes), (vec![entry], bytes.len() as u64));
        }
        let bad_key = LogEntryV1 {
            instance: None,
            key: Vec::new(),
            generated: false,
            store_id: 1,
        };
        assert_eq!(bad_key.into_entry(), None);
    }
}
