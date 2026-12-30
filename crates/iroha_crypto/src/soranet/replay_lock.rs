//! Process-lifetime ownership lock for durable replay ledgers.
#[cfg(unix)]
use super::snapshot_file::SNAPSHOT_O_NOFOLLOW_FLAG;
#[cfg(windows)]
use super::snapshot_file::Temporary;
use super::snapshot_file::{CustodiedSnapshotPath, persist_temporary_snapshot};
use std::{
    ffi::OsString,
    fmt, io,
    path::{Path, PathBuf},
};
#[cfg(not(windows))]
use std::{
    fs::{self, File, OpenOptions},
    io::Write as _,
};
#[cfg(not(windows))]
use tempfile::NamedTempFile;

pub(super) const ENROLLED: [u8; 1] = [1];

// Keep the actual predecessor open, so a replacement cannot reuse its inode
// while this writer sleeps. A sidecar may move away and back between checks.
#[cfg(not(windows))]
struct Snapshot {
    file: File,
    #[cfg(unix)]
    metadata: fs::Metadata,
}
#[cfg(not(windows))]
impl Snapshot {
    fn new(file: File) -> io::Result<Self> {
        Ok(Self {
            #[cfg(unix)]
            metadata: file.metadata()?,
            file,
        })
    }

    fn open(custody: &CustodiedSnapshotPath) -> io::Result<Option<Self>> {
        let path = custody.destination();
        match fs::symlink_metadata(path) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err),
            Ok(entry) if !entry.is_file() => return Err(io::ErrorKind::InvalidData.into()),
            Ok(_) => {}
        }
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.custom_flags(SNAPSHOT_O_NOFOLLOW_FLAG);
        }
        let file = options.open(path)?;
        custody.validate_opened_file(path, &file, "replay ledger snapshot")?;
        Ok(Some(Self::new(file)?))
    }

    fn verify(&self, custody: &CustodiedSnapshotPath) -> io::Result<()> {
        custody.validate_opened_file(
            custody.destination(),
            &self.file,
            "replay ledger snapshot",
        )?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            let stamp = |m: &fs::Metadata| {
                (
                    m.len(),
                    m.mtime(),
                    m.mtime_nsec(),
                    m.ctime(),
                    m.ctime_nsec(),
                )
            };
            if stamp(&self.metadata) != stamp(&self.file.metadata()?) {
                return Err(io::Error::other("replay ledger snapshot modified in place"));
            }
        }
        Ok(())
    }
}

/// Exclusive lock held for as long as a persistent ledger is open.
pub(super) struct ExclusiveLedgerLock {
    #[cfg(not(windows))]
    file: File,
    #[cfg(not(windows))]
    path: PathBuf,
    custody: CustodiedSnapshotPath,
    #[cfg(not(windows))]
    snapshot: Option<Snapshot>,
    #[cfg(not(windows))]
    poisoned: bool,
}
impl fmt::Debug for ExclusiveLedgerLock {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ExclusiveLedgerLock(<redacted>)")
    }
}
impl ExclusiveLedgerLock {
    /// Acquire the sidecar lock associated with `ledger_path`.
    pub(super) fn acquire(ledger_path: &Path) -> io::Result<Self> {
        // A ledger named `foo.lock` could otherwise replace the lock inode
        // protecting `foo` while its original owner is still running.
        if has_reserved_lock_suffix(ledger_path) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "replay ledger path uses the reserved .lock suffix",
            ));
        }
        let custody = CustodiedSnapshotPath::prepare(ledger_path)?;
        // The Windows custody object acquires the exclusive handle before selecting
        // the predecessor and keeps it through the last journal validation.
        #[cfg(windows)]
        {
            Ok(Self { custody })
        }
        #[cfg(not(windows))]
        Self::lock_sidecar(custody)
    }
    pub(super) fn custody(&self) -> &CustodiedSnapshotPath {
        &self.custody
    }
}
#[cfg(windows)]
impl ExclusiveLedgerLock {
    pub(super) fn require_owned(&self) -> io::Result<()> {
        self.custody.require_owned()
    }
    pub(super) fn is_poisoned(&self) -> bool {
        self.custody.is_poisoned()
    }
    pub(super) fn publish(
        &self,
        temporary: Temporary<'_>,
        subject: &'static str,
    ) -> io::Result<()> {
        persist_temporary_snapshot(temporary, &self.custody, subject)
    }
}
#[cfg(not(windows))]
impl ExclusiveLedgerLock {
    fn lock_sidecar(custody: CustodiedSnapshotPath) -> io::Result<Self> {
        let lock_path = lock_path(custody.destination());
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600).custom_flags(SNAPSHOT_O_NOFOLLOW_FLAG);
        }
        custody.verify_parent()?;
        let file = options.open(&lock_path)?;
        custody.validate_opened_file(&lock_path, &file, "replay ledger lock")?;
        file.try_lock().map_err(|error| {
            io::Error::other(format!(
                "failed to acquire exclusive replay-ledger lock: {error}"
            ))
        })?;
        let snapshot = Snapshot::open(&custody)?;
        let mut lock = Self {
            file,
            path: lock_path,
            custody,
            snapshot,
            poisoned: false,
        };
        if let Some(snapshot) = &lock.snapshot {
            // Repair a missing sidecar before parsing an existing ledger. A
            // failed open must never leave existing history looking unenrolled.
            lock.custody
                .validate_opened_file(&lock.path, &lock.file, "replay ledger lock")?;
            snapshot.verify(&lock.custody)?;
            lock.sync_enrollment()?;
            #[cfg(unix)]
            lock.custody.sync_parent()?;
        }
        lock.require_owned()?;
        Ok(lock)
    }

    // An empty sidecar can be left by an open_existing probe on a new path.
    // Once enrolled, both the marker and the original file must survive.
    fn enrolled(&self) -> io::Result<bool> {
        match self.file.metadata()?.len() {
            0 => return Ok(false),
            1 => {}
            _ => return Err(io::ErrorKind::InvalidData.into()),
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::FileExt as _;
            let mut marker = [0];
            self.file.read_exact_at(&mut marker, 0)?;
            if marker != ENROLLED {
                return Err(io::ErrorKind::InvalidData.into());
            }
            Ok(true)
        }
        #[cfg(not(unix))]
        Err(io::ErrorKind::Unsupported.into())
    }

    fn sync_enrollment(&mut self) -> io::Result<()> {
        if !self.enrolled()? {
            self.file.write_all(&ENROLLED)?;
        }
        // A previous attempt may have written the byte but failed to sync it.
        self.file.sync_all()
    }

    /// A failed identity check invalidates this handle even if its original
    /// inode reappears. Another owner may have advanced the ledger meanwhile.
    pub(super) fn require_owned(&mut self) -> io::Result<()> {
        if self.poisoned
            || self
                .custody
                .validate_opened_file(&self.path, &self.file, "replay ledger lock")
                .is_err()
            || self.enrolled().ok() != Some(self.snapshot.is_some())
            || match &self.snapshot {
                Some(snapshot) => snapshot.verify(&self.custody).is_err(),
                None => !matches!(
                    fs::symlink_metadata(self.custody.destination()),
                    Err(err) if err.kind() == io::ErrorKind::NotFound
                ),
            }
        {
            self.poisoned = true;
            return Err(io::Error::other(
                "replay ledger lock or snapshot custody lost, reopen required",
            ));
        }
        Ok(())
    }
    /// Report an observed loss of custody without performing filesystem I/O.
    pub(super) fn is_poisoned(&self) -> bool {
        self.poisoned
    }
    /// Publish a synced snapshot under the same named lock. Recheck even if
    /// the write fails so an observed lock loss cannot turn into a dirty retry.
    pub(super) fn publish(
        &mut self,
        temporary: NamedTempFile,
        subject: &'static str,
    ) -> io::Result<()> {
        self.require_owned()?;
        let result = self.publish_owned(temporary, subject);
        self.require_owned()?;
        result
    }

    fn publish_owned(&mut self, temporary: NamedTempFile, subject: &'static str) -> io::Result<()> {
        // Both persist variants rename a path. Check its binding to the
        // synchronized file before allowing it to replace the predecessor.
        self.custody
            .validate_opened_file(temporary.path(), temporary.as_file(), subject)?;
        // Serialize the check-and-replace across owners of different sidecar
        // generations. Hold this second lock only for publication, so a new
        // owner can recover from a missing sidecar while the old owner sleeps.
        let file = if let Some(previous) = &self.snapshot {
            previous.file.try_lock().map_err(io::Error::from)?;
            let result = self
                .require_owned()
                .and_then(|()| persist_temporary_snapshot(temporary, &self.custody, subject));
            if let Err(err) = self
                .snapshot
                .as_ref()
                .expect("retained predecessor")
                .file
                .unlock()
            {
                self.poisoned = true;
                return Err(err);
            }
            result?
        } else {
            // With no predecessor to lock, only an exclusive create may win.
            let file = temporary
                .persist_noclobber(self.custody.destination())
                .map_err(|err| err.error)?;
            self.sync_enrollment()?;
            file
        };
        self.snapshot = Some(Snapshot::new(file)?);
        #[cfg(unix)]
        self.custody.sync_parent()?;
        Ok(())
    }
}
fn has_reserved_lock_suffix(path: &Path) -> bool {
    path.file_name().is_some_and(|file_name| {
        if let Some(file_name) = file_name.to_str() {
            // Case-insensitive filesystems can apply Unicode case mappings in
            // addition to ASCII folding (for example, Kelvin sign U+212A maps
            // to `k` on the default macOS filesystem).
            return file_name
                .trim_end_matches(['.', ' '])
                .to_lowercase()
                .ends_with(".lock");
        }
        let bytes = file_name.as_encoded_bytes();
        // Preserve the ASCII check for non-UTF-8 Unix names. Win32 normalizes
        // terminal spaces and dots for non-verbatim paths, so `foo.lock.` can
        // name the same file as `foo.lock`.
        let normalized_len = bytes
            .iter()
            .rposition(|byte| !matches!(byte, b'.' | b' '))
            .map_or(0, |index| index + 1);
        bytes[..normalized_len]
            .get(normalized_len.saturating_sub(5)..)
            .is_some_and(|suffix| suffix.eq_ignore_ascii_case(b".lock"))
    })
}
pub(super) fn lock_path(ledger_path: &Path) -> PathBuf {
    let mut path = OsString::from(ledger_path.as_os_str());
    path.push(".lock");
    PathBuf::from(path)
}
#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[cfg(unix)]
    fn stage(owner: &ExclusiveLedgerLock, bytes: &[u8]) -> NamedTempFile {
        use super::super::snapshot_file::create_temporary_direct_regular_file;
        use std::io::Write as _;

        let mut staged =
            create_temporary_direct_regular_file(owner.custody(), "test snapshot").unwrap();
        staged.write_all(bytes).unwrap();
        staged.as_file().sync_all().unwrap();
        staged
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn failed_recovery_preserves_enrollment_before_accepting_a_namespace() {
        use super::super::replay::{
            PersistentReplayLedger, ReplayInsertStatus, ReplayLedgerLimits,
        };
        use std::fs;

        let directory = tempdir().unwrap();
        let path = directory.path().join("tickets.nrt");
        let sidecar = lock_path(&path);
        let saved = directory.path().join("saved.nrt");
        let limits = ReplayLedgerLimits::new(4, 1000).unwrap();
        let mut owner = PersistentReplayLedger::create_new(&path, b"read", limits, 10).unwrap();
        let spent = [7; 32];
        assert_eq!(
            owner.insert(spent, 500, 10).unwrap(),
            ReplayInsertStatus::Accepted
        );
        drop(owner);
        fs::remove_file(&sidecar).unwrap();
        assert!(PersistentReplayLedger::open_existing(&path, b"wrong", limits, 20).is_err());
        assert_eq!(fs::read(&sidecar).unwrap(), ENROLLED);
        fs::rename(&path, &saved).unwrap();
        assert!(PersistentReplayLedger::load(&path, b"read", limits, 20).is_err());
        assert!(PersistentReplayLedger::create_new(&path, b"read", limits, 20).is_err());
        assert!(!path.exists());
        fs::rename(saved, &path).unwrap();
        let mut resumed =
            PersistentReplayLedger::open_existing(&path, b"read", limits, 20).unwrap();
        assert_eq!(
            resumed.insert(spent, 500, 20).unwrap(),
            ReplayInsertStatus::Duplicate
        );
    }

    #[cfg(windows)]
    #[test]
    fn displaced_snapshot_permanently_disables_windows_writer() {
        use super::super::snapshot_file::create_temporary_direct_regular_file;
        use std::{fs, io::Write as _};

        let directory = tempdir().unwrap();
        let path = directory.path().join("ledger.nrt");
        let saved = directory.path().join("saved.nrt");
        let owner = ExclusiveLedgerLock::acquire(&path).unwrap();
        let mut staged =
            create_temporary_direct_regular_file(owner.custody(), "test snapshot").unwrap();
        staged.write_all(b"history").unwrap();
        staged.as_file().sync_all().unwrap();
        owner.publish(staged, "test snapshot").unwrap();
        assert!(!owner.is_poisoned());
        fs::rename(&path, &saved).unwrap();
        assert!(owner.require_owned().is_err());
        fs::rename(saved, &path).unwrap();
        assert!(owner.is_poisoned());
        assert!(owner.require_owned().is_err());
        drop(owner);
        let sidecar = lock_path(&path);
        assert_eq!(fs::read(&sidecar).unwrap(), ENROLLED);
        for invalid in [&[0][..], &[1, 1]] {
            fs::write(&sidecar, invalid).unwrap();
            assert!(ExclusiveLedgerLock::acquire(&path).is_err());
            assert_eq!(fs::read(&sidecar).unwrap(), invalid);
        }
    }

    #[cfg(unix)]
    #[test]
    fn marker_loss_or_corruption_disables_the_live_writer() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("ledger.nrt");
        let sidecar = lock_path(&path);
        let mut first = ExclusiveLedgerLock::acquire(&path).unwrap();
        assert!(!first.enrolled().unwrap());
        first
            .publish(stage(&first, b"history"), "test snapshot")
            .unwrap();
        drop(first);
        for damaged in [&[][..], &[0], &[1, 1]] {
            let mut owner = ExclusiveLedgerLock::acquire(&path).unwrap();
            let pending = stage(&owner, b"pending");
            fs::write(&sidecar, damaged).unwrap();
            assert!(owner.publish(pending, "test snapshot").is_err());
            assert!(owner.is_poisoned());
            assert_eq!(fs::read(&path).unwrap(), b"history");
            fs::write(&sidecar, ENROLLED).unwrap();
            assert!(owner.require_owned().is_err());
            drop(owner);

            fs::write(&sidecar, damaged).unwrap();
            if damaged.is_empty() {
                let recovered = ExclusiveLedgerLock::acquire(&path).unwrap();
                assert!(recovered.enrolled().unwrap());
            } else {
                assert!(ExclusiveLedgerLock::acquire(&path).is_err());
                assert_eq!(fs::read(&sidecar).unwrap(), damaged);
                fs::write(&sidecar, ENROLLED).unwrap();
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn replaced_staging_path_never_displaces_the_published_snapshot() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("ledger.nrt");
        let mut owner = ExclusiveLedgerLock::acquire(&path).unwrap();
        owner
            .publish(stage(&owner, b"history"), "test snapshot")
            .unwrap();
        let pending = stage(&owner, b"pending");
        fs::rename(pending.path(), directory.path().join("displaced")).unwrap();
        let other = stage(&owner, b"other");
        other.persist(pending.path()).unwrap();
        assert!(owner.publish(pending, "test snapshot").is_err());
        assert_eq!(fs::read(&path).unwrap(), b"history");
        owner.require_owned().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn staged_snapshot_cannot_publish_after_lock_replacement() {
        use super::super::snapshot_file::create_temporary_direct_regular_file;
        use std::{fs, io::Write as _};

        let directory = tempdir().unwrap();
        let ledger = directory.path().join("private-replay.nrt");
        let mut owner = ExclusiveLedgerLock::acquire(&ledger).unwrap();
        assert_eq!(format!("{owner:#?}"), "ExclusiveLedgerLock(<redacted>)");
        let mut staged =
            create_temporary_direct_regular_file(owner.custody(), "test snapshot").unwrap();
        staged.write_all(b"stale writer").unwrap();
        staged.as_file().sync_all().unwrap();

        let sidecar = lock_path(&ledger);
        let saved = directory.path().join("original");
        fs::rename(&sidecar, &saved).unwrap();
        let replacement = ExclusiveLedgerLock::acquire(&ledger).unwrap();
        assert!(owner.publish(staged, "test snapshot").is_err());
        assert!(!ledger.exists());
        assert!(owner.is_poisoned());
        drop(replacement);
        fs::rename(saved, sidecar).unwrap();
        assert!(owner.require_owned().is_err());
    }
    #[cfg(unix)]
    #[test]
    fn staged_snapshot_cannot_replace_an_unobserved_successor() {
        let directory = tempdir().unwrap();
        let ledger = directory.path().join("tickets.nrt");
        let mut first = ExclusiveLedgerLock::acquire(&ledger).unwrap();
        let initial = stage(&first, b"old");
        first.publish(initial, "test snapshot").unwrap();
        let stale = stage(&first, b"stale");
        let sidecar = lock_path(&ledger);
        let saved = directory.path().join("original");
        fs::rename(&sidecar, &saved).unwrap();
        let mut second = ExclusiveLedgerLock::acquire(&ledger).unwrap();
        let next = stage(&second, b"new");
        second.publish(next, "test snapshot").unwrap();
        drop(second);
        fs::rename(saved, sidecar).unwrap();
        assert!(first.publish(stale, "test snapshot").is_err());
        assert!(first.is_poisoned());
        assert_eq!(fs::read(ledger).unwrap(), b"new");
    }
    #[cfg(any(unix, windows))]
    #[test]
    fn ledger_lock_excludes_concurrent_owner_and_releases_on_drop() {
        let directory = tempdir().expect("temporary directory");
        let ledger = directory.path().join("replays.norito");
        let first = ExclusiveLedgerLock::acquire(&ledger).expect("first owner");
        let error =
            ExclusiveLedgerLock::acquire(&ledger).expect_err("second owner must be rejected");
        assert!(
            error.to_string().contains("exclusive replay-ledger lock"),
            "unexpected lock error: {error}"
        );
        drop(first);
        ExclusiveLedgerLock::acquire(&ledger).expect("lock released with owner");
    }
    #[cfg(unix)]
    #[test]
    fn ledger_lock_is_owner_private_and_rejects_symlinks_or_hard_links() {
        use std::{
            io::Write as _,
            os::unix::fs::{MetadataExt as _, OpenOptionsExt as _, symlink},
        };
        let directory = tempdir().expect("temporary directory");
        let canonical_parent = std::fs::canonicalize(directory.path()).expect("canonical parent");

        let ledger = directory.path().join("private.norito");
        let owner = ExclusiveLedgerLock::acquire(&ledger).expect("create private lock");
        let created_lock = lock_path(&canonical_parent.join("private.norito"));
        let metadata = std::fs::symlink_metadata(&created_lock).expect("lock metadata");
        assert_eq!(metadata.mode() & 0o777, 0o600);
        assert_eq!(metadata.nlink(), 1);
        drop(owner);

        let symlink_ledger = directory.path().join("symlink.norito");
        let symlink_lock = lock_path(&canonical_parent.join("symlink.norito"));
        symlink(&created_lock, &symlink_lock).expect("create lock symlink");
        ExclusiveLedgerLock::acquire(&symlink_ledger)
            .expect_err("a symlinked lock path must fail closed");

        let hardlink_ledger = directory.path().join("hardlink.norito");
        let hardlink_lock = lock_path(&canonical_parent.join("hardlink.norito"));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true).mode(0o600);
        let mut seed = options.open(&hardlink_lock).expect("create lock fixture");
        seed.write_all(b"lock").expect("write lock fixture");
        std::fs::hard_link(&hardlink_lock, canonical_parent.join("lock-alias"))
            .expect("create lock hard link");
        ExclusiveLedgerLock::acquire(&hardlink_ledger)
            .expect_err("a multiply-linked lock file must fail closed");
    }
    #[test]
    fn ledger_lock_rejects_reserved_sidecar_suffix() {
        let unicode_kelvin_suffix = format!("unicode.loc{}", '\u{212a}');
        for path in [
            "replays.norito.lock",
            "other.LoCk",
            "windows.lock.",
            "windows.LOCK ... ",
            &unicode_kelvin_suffix,
        ] {
            assert!(has_reserved_lock_suffix(Path::new(path)));
            let error = ExclusiveLedgerLock::acquire(Path::new(path))
                .expect_err("the reserved sidecar suffix must be rejected before custody");
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
            assert!(error.to_string().contains("reserved .lock suffix"));
        }
        assert!(!has_reserved_lock_suffix(Path::new("ledger.lock.backup")));
    }
    #[cfg(any(unix, windows))]
    #[test]
    fn ledger_lock_reserves_its_live_sidecar_name() {
        let directory = tempdir().expect("temporary directory");
        let ledger = directory.path().join("replays.norito");
        let owner = ExclusiveLedgerLock::acquire(&ledger).expect("primary ledger owner");

        let colliding_ledger = lock_path(&ledger);
        let error = ExclusiveLedgerLock::acquire(&colliding_ledger)
            .expect_err("a sidecar path must not become another ledger path");
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert!(error.to_string().contains("reserved .lock suffix"));

        #[cfg(unix)]
        let non_utf8 = {
            use std::os::unix::ffi::OsStringExt as _;

            let mut name = vec![0xFF];
            name.extend_from_slice(b".LOCK");
            directory.path().join(OsString::from_vec(name))
        };
        #[cfg(windows)]
        let non_utf8 = {
            use std::os::windows::ffi::OsStringExt as _;

            let mut name = OsString::from_wide(&[0xD800]);
            name.push(".LOCK");
            directory.path().join(name)
        };
        let error = ExclusiveLedgerLock::acquire(&non_utf8)
            .expect_err("non-UTF-8 names must retain the reserved suffix check");
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);

        ExclusiveLedgerLock::acquire(&directory.path().join("ledger.lock.backup"))
            .expect("non-terminal lock text is not reserved");
        drop(owner);
    }
}
