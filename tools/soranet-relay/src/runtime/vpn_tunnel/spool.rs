//! Crash-safe private directory that holds paid-session records and settlement artifacts.
//!
//! One process owns the directory through a file lock. Every file is written to a private
//! temporary file, synced, renamed and followed by a directory sync. An uncertain write poisons
//! the spool: the relay then refuses paid service until it restarts and recovers.

#[cfg(not(windows))]
use std::io::Write as _;
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Mutex as StdMutex,
        atomic::{AtomicBool, Ordering},
    },
};

use crate::{
    config,
    vpn_settlement::{VPN_SETTLEMENT_SPOOL_MAX_BYTES_V1, VPN_SETTLEMENT_SPOOL_MAX_ENTRIES_V1},
};

const VPN_SETTLEMENT_SPOOL_MAX_RECOVERY_ENTRIES_V1: usize = VPN_SETTLEMENT_SPOOL_MAX_ENTRIES_V1 + 1;
#[cfg(not(windows))]
const VPN_SETTLEMENT_TEMP_PREFIX_V1: &str = ".vpn-settlement-tmp-";
// Keep the native writer's staging inventory separate from replay and receipt files.
// Its directory occupies the same single stable spool entry as the Unix owner lock.
#[cfg(windows)]
const VPN_SETTLEMENT_STAGING_DIR_V1: &str = ".vpn-settlement-staging";
const VPN_SETTLEMENT_OWNER_LOCK_V1: &str = ".vpn-settlement-owner.lock";

/// Name and content of every file that a spool directory held when it was opened.
pub(super) type SpoolFiles = Vec<(String, Vec<u8>)>;

/// Exclusively owned spool directory.
#[derive(Debug)]
pub(super) struct SettlementSpool {
    directory_path: PathBuf,
    _owner_lock: fs::File,
    #[cfg(windows)]
    staging: iroha_fs::PrivateDirectory,
    #[cfg(windows)]
    directory: iroha_fs::PrivateDirectory,
    operation: StdMutex<EntryBudget>,
    poisoned: AtomicBool,
}

#[derive(Debug, Default)]
struct EntryBudget {
    stable_entries: usize,
    reserved_new_entries: usize,
}
impl EntryBudget {
    fn reconcile(&mut self, stable_entries: usize) -> Result<(), String> {
        if self.reserved_new_entries != 0 {
            return Err(
                "vpn settlement entry budget changed while a reservation was live".to_owned(),
            );
        }
        if stable_entries > VPN_SETTLEMENT_SPOOL_MAX_ENTRIES_V1 {
            return Err(format!(
                "vpn settlement spool exceeds the first-release limit of {VPN_SETTLEMENT_SPOOL_MAX_ENTRIES_V1} stable entries"
            ));
        }
        self.stable_entries = stable_entries;
        Ok(())
    }

    fn reserve_new_entry(&mut self) -> Result<EntryReservation<'_>, String> {
        let occupied = self
            .stable_entries
            .checked_add(self.reserved_new_entries)
            .ok_or_else(|| "vpn settlement entry budget overflowed usize".to_owned())?;
        if occupied >= VPN_SETTLEMENT_SPOOL_MAX_ENTRIES_V1 {
            return Err(format!(
                "vpn settlement spool reached the first-release limit of {VPN_SETTLEMENT_SPOOL_MAX_ENTRIES_V1} stable entries; drain submitted final artifacts before accepting more sessions"
            ));
        }
        self.reserved_new_entries = self
            .reserved_new_entries
            .checked_add(1)
            .ok_or_else(|| "vpn settlement entry reservation overflowed usize".to_owned())?;
        Ok(EntryReservation {
            state: self,
            committed: false,
        })
    }

    fn release_stable_entry(&mut self) -> Result<(), String> {
        self.stable_entries = self
            .stable_entries
            .checked_sub(1)
            .ok_or_else(|| "vpn settlement stable entry accounting underflowed".to_owned())?;
        Ok(())
    }
}
struct EntryReservation<'a> {
    state: &'a mut EntryBudget,
    committed: bool,
}
impl EntryReservation<'_> {
    fn commit(mut self) {
        self.state.reserved_new_entries -= 1;
        self.state.stable_entries += 1;
        self.committed = true;
    }
}
impl Drop for EntryReservation<'_> {
    fn drop(&mut self) {
        if !self.committed {
            self.state.reserved_new_entries -= 1;
        }
    }
}
#[cfg(unix)]
fn open_private_vpn_spool_lock(path: &Path) -> io::Result<fs::File> {
    use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _};

    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(iroha_primitives::fs::secure_no_follow_nonblocking_flags())
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file()
        || metadata.uid() != config::effective_uid()?
        || metadata.nlink() != 1
        || metadata.permissions().mode() & 0o777 != 0o600
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "VPN settlement owner lock must be an owner-owned, single-link regular file with mode 0600",
        ));
    }
    file.try_lock().map_err(|error| {
        io::Error::other(format!(
            "failed to acquire exclusive VPN settlement spool ownership: {error}"
        ))
    })?;
    let metadata = file.metadata()?;
    let path_metadata = fs::symlink_metadata(path)?;
    if !metadata.is_file()
        || metadata.uid() != config::effective_uid()?
        || metadata.nlink() != 1
        || metadata.permissions().mode() & 0o777 != 0o600
        || path_metadata.dev() != metadata.dev()
        || path_metadata.ino() != metadata.ino()
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "VPN settlement owner lock changed identity during acquisition",
        ));
    }
    Ok(file)
}
#[cfg(not(any(unix, windows)))]
fn open_private_vpn_spool_lock(_path: &Path) -> io::Result<fs::File> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "secure VPN settlement spool ownership requires Unix file locks",
    ))
}
#[cfg(not(windows))]
fn sync_vpn_spool_directory(spool_dir: &Path) -> Result<(), String> {
    fs::File::open(spool_dir)
        .and_then(|directory| directory.sync_all())
        .map_err(|error| {
            format!(
                "failed to sync vpn settlement spool directory `{}`: {error}",
                spool_dir.display()
            )
        })
}
fn vpn_settlement_spool_entry_count(spool_dir: &Path) -> Result<usize, String> {
    vpn_settlement_spool_entry_count_with_limit(spool_dir, VPN_SETTLEMENT_SPOOL_MAX_ENTRIES_V1)
}
fn vpn_settlement_spool_entry_count_with_limit(
    spool_dir: &Path,
    maximum: usize,
) -> Result<usize, String> {
    let entries = fs::read_dir(spool_dir).map_err(|error| {
        format!(
            "failed to enumerate vpn settlement spool `{}`: {error}",
            spool_dir.display()
        )
    })?;
    let mut count = 0usize;
    for entry in entries {
        entry.map_err(|error| format!("failed to inspect vpn settlement spool entry: {error}"))?;
        count = count.checked_add(1).ok_or_else(|| {
            "vpn settlement spool directory entry count overflowed usize".to_owned()
        })?;
        if count > maximum {
            return Err(format!(
                "vpn settlement spool contains more than the configured limit of {maximum} entries; drain submitted final artifacts before restarting"
            ));
        }
    }
    Ok(count)
}
fn private_vpn_spool_file_exists(path: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            #[cfg(unix)]
            {
                use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
                if !metadata.is_file()
                    || metadata.uid()
                        != config::effective_uid().map_err(|error| error.to_string())?
                    || metadata.nlink() != 1
                    || metadata.permissions().mode() & 0o777 != 0o600
                {
                    return Err(format!(
                        "vpn settlement path `{}` is not an owner-owned, single-link regular file with mode 0600",
                        path.display()
                    ));
                }
            }
            #[cfg(windows)]
            {
                let _ = metadata;
                iroha_fs::RetainedFile::open_private(path).map_err(|error| {
                    format!(
                        "vpn settlement path `{}` is not an owner-owned, private single-link regular file: {error}",
                        path.display()
                    )
                })?;
            }
            #[cfg(not(any(unix, windows)))]
            {
                let _ = metadata;
                return Err(
                    "secure VPN settlement file validation requires Unix custody guarantees"
                        .to_owned(),
                );
            }
            Ok(true)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!(
            "failed to inspect vpn settlement path `{}`: {error}",
            path.display()
        )),
    }
}
impl SettlementSpool {
    fn acquire_owner(spool_dir: &Path) -> Result<Self, String> {
        let artifact = "VPN settlement receipt spool directory";
        let insecure = |error| {
            format!(
                "vpn receipt spool directory `{}` is not secure: {error}",
                spool_dir.display()
            )
        };
        #[cfg(windows)]
        let directory =
            config::open_trusted_private_directory(spool_dir, artifact).map_err(insecure)?;
        #[cfg(windows)]
        let spool_dir = directory.path().to_owned();
        #[cfg(not(windows))]
        let spool_dir =
            config::trusted_private_directory_path(spool_dir, artifact).map_err(insecure)?;
        #[cfg(windows)]
        let owner_lock_path = spool_dir.join(VPN_SETTLEMENT_STAGING_DIR_V1);
        #[cfg(not(windows))]
        let owner_lock_path = spool_dir.join(VPN_SETTLEMENT_OWNER_LOCK_V1);
        let owner_lock_exists = match fs::symlink_metadata(&owner_lock_path) {
            Ok(_) => true,
            Err(error) if error.kind() == io::ErrorKind::NotFound => false,
            Err(error) => {
                return Err(format!(
                    "failed to inspect vpn settlement owner lock `{}`: {error}",
                    owner_lock_path.display()
                ));
            }
        };
        let entry_count = vpn_settlement_spool_entry_count_with_limit(
            &spool_dir,
            VPN_SETTLEMENT_SPOOL_MAX_RECOVERY_ENTRIES_V1,
        )?;
        if !owner_lock_exists && entry_count >= VPN_SETTLEMENT_SPOOL_MAX_ENTRIES_V1 {
            return Err(format!(
                "vpn settlement spool has no capacity for its owner lock; drain submitted final artifacts below {VPN_SETTLEMENT_SPOOL_MAX_ENTRIES_V1} entries"
            ));
        }
        #[cfg(windows)]
        let staging = directory
            .ensure_child(VPN_SETTLEMENT_STAGING_DIR_V1)
            .map_err(|error| {
                format!("failed to retain vpn settlement staging directory: {error}")
            })?;
        #[cfg(windows)]
        let owner_lock = {
            let lock = staging
                .open_ownership_lock(VPN_SETTLEMENT_OWNER_LOCK_V1)
                .map_err(|error| {
                    format!("failed to open exclusive VPN settlement lock: {error}")
                })?;
            lock.try_lock().map_err(|error| {
                format!("failed to acquire exclusive VPN settlement lock: {error}")
            })?;
            staging
                .require_same_lock(VPN_SETTLEMENT_OWNER_LOCK_V1, &lock)
                .map_err(|error| format!("invalid vpn settlement owner lock: {error}"))?;
            // The single writer can leave at most one unpublished private file. Never
            // consider files from other subsystems in the shared spool for removal.
            staging
                .reconcile_atomic_staging(
                    &[VPN_SETTLEMENT_OWNER_LOCK_V1],
                    1,
                    1,
                    VPN_SETTLEMENT_SPOOL_MAX_BYTES_V1,
                )
                .map_err(|error| format!("invalid vpn settlement staging inventory: {error}"))?;
            lock
        };
        #[cfg(not(windows))]
        let owner_lock = open_private_vpn_spool_lock(&owner_lock_path).map_err(|error| {
            format!(
                "failed to open vpn settlement owner lock `{}`: {error}",
                owner_lock_path.display()
            )
        })?;
        vpn_settlement_spool_entry_count_with_limit(
            &spool_dir,
            VPN_SETTLEMENT_SPOOL_MAX_RECOVERY_ENTRIES_V1,
        )?;
        owner_lock.sync_all().map_err(|error| {
            format!(
                "failed to sync vpn settlement owner lock `{}`: {error}",
                owner_lock_path.display()
            )
        })?;
        #[cfg(windows)]
        directory
            .sync()
            .map_err(|error| format!("failed to sync vpn settlement directory: {error}"))?;
        #[cfg(not(windows))]
        sync_vpn_spool_directory(&spool_dir)?;
        Ok(Self {
            directory_path: spool_dir,
            _owner_lock: owner_lock,
            #[cfg(windows)]
            staging,
            #[cfg(windows)]
            directory,
            operation: StdMutex::new(EntryBudget::default()),
            poisoned: AtomicBool::new(false),
        })
    }
    pub(super) fn ensure_healthy(&self) -> Result<(), String> {
        if self.poisoned.load(Ordering::Acquire) {
            return Err(
                "vpn settlement persistence is poisoned; refusing further service".to_owned(),
            );
        }
        #[cfg(windows)]
        if let Err(error) = self
            .staging
            .require_same_lock(VPN_SETTLEMENT_OWNER_LOCK_V1, &self._owner_lock)
        {
            return self.poison(format!("vpn settlement owner custody changed: {error}"));
        }
        Ok(())
    }
    /// Install a complete file under `path`. Unless `replace` is set, the operating system refuses
    /// a destination that exists, also one that appeared after the caller looked.
    fn publish(&self, path: &Path, bytes: &[u8], replace: bool) -> Result<(), String> {
        #[cfg(windows)]
        {
            self.ensure_healthy()?;
            let mode = if replace {
                iroha_fs::PublishMode::Replace
            } else {
                iroha_fs::PublishMode::CreateNew
            };
            let name = path
                .file_name()
                .filter(|_| path.parent() == Some(self.directory_path.as_path()))
                .ok_or_else(|| "invalid vpn settlement destination".to_owned())?;
            self.directory
                .write_atomic_from_staging(&self.staging, name, bytes, mode)
                .map_err(|error| {
                    format!(
                        "failed to publish vpn settlement file `{}`: {error}",
                        path.display()
                    )
                })
        }
        #[cfg(not(windows))]
        {
            let failed = |error: io::Error| {
                format!(
                    "failed to publish vpn settlement file `{}`: {error}",
                    path.display()
                )
            };
            // The temporary file has mode 0600 and is removed unless it is persisted.
            let mut file = tempfile::Builder::new()
                .prefix(VPN_SETTLEMENT_TEMP_PREFIX_V1)
                .tempfile_in(&self.directory_path)
                .map_err(failed)?;
            file.write_all(bytes)
                .and_then(|()| file.as_file().sync_all())
                .map_err(failed)?;
            if replace {
                file.persist(path)
            } else {
                file.persist_noclobber(path)
            }
            .map_err(|error| failed(error.error))?;
            sync_vpn_spool_directory(&self.directory_path)
        }
    }
    fn remove_file(&self, path: &Path) -> Result<(), String> {
        #[cfg(windows)]
        {
            self.ensure_healthy()?;
            let name = path
                .file_name()
                .filter(|_| path.parent() == Some(self.directory_path.as_path()))
                .ok_or_else(|| "invalid vpn settlement file path".to_owned())?;
            if !self.directory.remove_private(name).map_err(|error| {
                format!(
                    "failed to remove vpn settlement file `{}`: {error}",
                    path.display()
                )
            })? {
                return Err(format!(
                    "vpn settlement file `{}` disappeared",
                    path.display()
                ));
            }
            Ok(())
        }
        #[cfg(not(windows))]
        {
            fs::remove_file(path).map_err(|error| {
                format!(
                    "failed to remove vpn settlement file `{}`: {error}",
                    path.display()
                )
            })?;
            sync_vpn_spool_directory(&self.directory_path)
        }
    }
    fn poison<T>(&self, error: String) -> Result<T, String> {
        self.poisoned.store(true, Ordering::Release);
        Err(error)
    }
    fn operation_guard(&self) -> Result<std::sync::MutexGuard<'_, EntryBudget>, String> {
        self.ensure_healthy()?;
        self.operation.lock().map_err(|_| {
            self.poisoned.store(true, Ordering::Release);
            "vpn settlement persistence operation lock is poisoned".to_owned()
        })
    }

    /// Take ownership of the directory and return its files that start with `prefix`.
    ///
    /// Interrupted temporary files are removed first.
    pub(super) fn open(spool_dir: &Path, prefix: &str) -> Result<(Self, SpoolFiles), String> {
        let spool = Self::acquire_owner(spool_dir)?;
        let mut names = Vec::new();
        for entry in fs::read_dir(&spool.directory_path)
            .map_err(|error| format!("failed to enumerate vpn settlement spool: {error}"))?
        {
            let entry = entry.map_err(|error| {
                format!("failed to inspect vpn settlement spool entry: {error}")
            })?;
            // Names outside this module's ASCII scheme belong to the operator.
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            #[cfg(not(windows))]
            if name.starts_with(VPN_SETTLEMENT_TEMP_PREFIX_V1) {
                // On a filesystem without an exclusive rename, a crash can leave this name as a
                // second link to a file that is already published. Removing it completes that step.
                spool.remove_file(&entry.path())?;
                continue;
            }
            if name.starts_with(prefix) {
                names.push(name);
            }
        }
        names.sort();
        let mut files = Vec::with_capacity(names.len());
        for name in names {
            let bytes = spool.read(&name)?;
            files.push((name, bytes));
        }
        let entries = vpn_settlement_spool_entry_count_with_limit(
            &spool.directory_path,
            VPN_SETTLEMENT_SPOOL_MAX_RECOVERY_ENTRIES_V1,
        )?;
        spool.operation_guard()?.stable_entries = entries;
        Ok((spool, files))
    }

    fn read(&self, name: &str) -> Result<Vec<u8>, String> {
        let path = self.directory_path.join(name);
        config::read_bounded_private_regular_file(
            &path,
            VPN_SETTLEMENT_SPOOL_MAX_BYTES_V1,
            "VPN settlement spool file",
        )
        .map(|bytes| bytes.to_vec())
        .map_err(|error| {
            format!(
                "failed to read vpn settlement file `{}`: {error}",
                path.display()
            )
        })
    }

    /// Create a file that must not exist yet. The directory entry limit applies.
    pub(super) fn create(&self, name: &str, bytes: &[u8]) -> Result<(), String> {
        let mut budget = self.operation_guard()?;
        let path = self.directory_path.join(name);
        if private_vpn_spool_file_exists(&path)? {
            return Err("a vpn settlement file of this session already exists".to_owned());
        }
        budget.reconcile(vpn_settlement_spool_entry_count(&self.directory_path)?)?;
        let reservation = budget.reserve_new_entry()?;
        if let Err(error) = self.publish(&path, bytes, false) {
            drop(reservation);
            drop(budget);
            return self.poison(error);
        }
        reservation.commit();
        Ok(())
    }

    /// Replace an existing file.
    pub(super) fn replace(&self, name: &str, bytes: &[u8]) -> Result<(), String> {
        let _budget = self.operation_guard()?;
        self.replace_owned(name, bytes)
    }

    fn replace_owned(&self, name: &str, bytes: &[u8]) -> Result<(), String> {
        let path = self.directory_path.join(name);
        match private_vpn_spool_file_exists(&path) {
            Ok(true) => self
                .publish(&path, bytes, true)
                .or_else(|error| self.poison(error)),
            Ok(false) => self.poison("a live vpn settlement file is missing".to_owned()),
            Err(error) => self.poison(error),
        }
    }

    /// Remove a file created by this spool.
    pub(super) fn remove(&self, name: &str) -> Result<(), String> {
        let mut budget = self.operation_guard()?;
        self.remove_file(&self.directory_path.join(name))
            .or_else(|error| self.poison(error))?;
        budget.release_stable_entry()
    }

    /// Turn a live record into its final artifact.
    ///
    /// The order makes each step repeatable after a crash: the closed record is durable first,
    /// then the artifact, and only then is the record removed. The directory may exceed its entry
    /// limit by the one record that is being replaced.
    pub(super) fn finalize(
        &self,
        record: (&str, &[u8]),
        artifact: Option<(&str, &[u8])>,
    ) -> Result<(), String> {
        let mut budget = self.operation_guard()?;
        self.replace_owned(record.0, record.1)?;
        let mut created = false;
        if let Some((name, bytes)) = artifact {
            let path = self.directory_path.join(name);
            match private_vpn_spool_file_exists(&path) {
                Ok(false) => {
                    self.publish(&path, bytes, false)
                        .or_else(|error| self.poison(error))?;
                    created = true;
                }
                Ok(true) if self.read(name)? == bytes => {}
                Ok(true) => {
                    return self.poison(
                        "an existing vpn settlement artifact conflicts with its live record"
                            .to_owned(),
                    );
                }
                Err(error) => return self.poison(error),
            }
        }
        self.remove_file(&self.directory_path.join(record.0))
            .or_else(|error| self.poison(error))?;
        if !created {
            budget.release_stable_entry()?;
        }
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn poison_for_test(&self) {
        self.poisoned.store(true, Ordering::Release);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    use super::super::test_support::private_directory;
    use super::*;

    const PREFIX: &str = ".live-";

    fn open(path: &Path) -> (SettlementSpool, Vec<(String, Vec<u8>)>) {
        SettlementSpool::open(path, PREFIX).expect("open spool")
    }

    fn write_private(path: &Path, bytes: &[u8]) {
        fs::write(path, bytes).expect("private file");
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).expect("mode");
    }

    fn names(path: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(path)
            .expect("list spool")
            .map(|entry| {
                entry
                    .expect("entry")
                    .file_name()
                    .into_string()
                    .expect("name")
            })
            .filter(|name| name != VPN_SETTLEMENT_OWNER_LOCK_V1)
            .collect();
        names.sort();
        names
    }

    #[test]
    fn live_files_survive_a_restart_and_temporary_files_do_not() {
        let directory = private_directory();
        let (spool, found) = open(directory.path());
        assert!(found.is_empty());
        spool.create(".live-a", b"one").expect("create");
        assert!(spool.create(".live-a", b"two").is_err());
        spool.replace(".live-a", b"two").expect("replace");
        drop(spool);
        let temporary = directory
            .path()
            .join(format!("{VPN_SETTLEMENT_TEMP_PREFIX_V1}1-1.tmp"));
        write_private(&temporary, b"interrupted");
        let (spool, found) = open(directory.path());
        assert_eq!(found, [(".live-a".to_owned(), b"two".to_vec())]);
        assert!(!temporary.exists());
        spool.remove(".live-a").expect("remove");
        assert!(names(directory.path()).is_empty());
    }

    #[test]
    fn a_file_that_appears_after_the_check_is_refused_and_kept() {
        let directory = private_directory();
        let (spool, _) = open(directory.path());
        // `publish` is what runs after the callers' own check.
        let artifact = directory.path().join("final-a");
        write_private(&artifact, b"settlement of another writer");
        assert!(spool.publish(&artifact, b"new", false).is_err());
        assert_eq!(
            fs::read(&artifact).expect("artifact"),
            b"settlement of another writer"
        );
        assert_eq!(names(directory.path()), ["final-a"]);
        spool
            .publish(&artifact, b"next", true)
            .expect("explicit replacement");
        assert_eq!(fs::read(&artifact).expect("artifact"), b"next");
        let mode = fs::metadata(&artifact)
            .expect("metadata")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn a_publication_interrupted_between_link_and_unlink_is_completed() {
        let directory = private_directory();
        let (spool, _) = open(directory.path());
        spool.create(".live-a", b"one").expect("create");
        drop(spool);
        let temporary = directory
            .path()
            .join(format!("{VPN_SETTLEMENT_TEMP_PREFIX_V1}linked"));
        fs::hard_link(directory.path().join(".live-a"), &temporary).expect("second link");
        let (_spool, found) = open(directory.path());
        assert_eq!(found, [(".live-a".to_owned(), b"one".to_vec())]);
        assert!(!temporary.exists());
    }

    #[test]
    fn only_one_owner_may_open_the_directory() {
        let directory = private_directory();
        let (_spool, _) = open(directory.path());
        let error = SettlementSpool::open(directory.path(), PREFIX).expect_err("second owner");
        assert!(error.contains("exclusive"), "{error}");
    }

    #[test]
    fn finalization_is_repeatable_and_refuses_a_conflicting_artifact() {
        let directory = private_directory();
        let (spool, _) = open(directory.path());
        for _ in 0..2 {
            // The second round repeats a crash after the artifact became durable.
            spool.create(".live-a", b"open").expect("create");
            spool
                .finalize((".live-a", b"closed"), Some(("final-a", b"artifact")))
                .expect("finalize");
            assert_eq!(names(directory.path()), ["final-a"]);
        }
        spool.create(".live-b", b"open").expect("create");
        spool
            .finalize((".live-b", b"closed"), None)
            .expect("nothing to settle");
        assert_eq!(names(directory.path()), ["final-a"]);
        spool.create(".live-a", b"open").expect("create");
        assert!(
            spool
                .finalize((".live-a", b"closed"), Some(("final-a", b"other")))
                .is_err()
        );
        assert!(spool.ensure_healthy().is_err());
        assert_eq!(names(directory.path()), [".live-a", "final-a"]);
    }

    #[test]
    fn a_missing_live_file_poisons_the_spool() {
        let directory = private_directory();
        let (spool, _) = open(directory.path());
        spool.create(".live-a", b"open").expect("create");
        fs::remove_file(directory.path().join(".live-a")).expect("foreign removal");
        assert!(spool.replace(".live-a", b"next").is_err());
        assert!(spool.create(".live-b", b"open").is_err());
    }

    #[test]
    fn unsafe_files_are_refused() {
        let directory = private_directory();
        let (spool, _) = open(directory.path());
        let target = directory.path().join("target");
        fs::write(&target, b"x").expect("target");
        symlink(&target, directory.path().join(".live-link")).expect("symlink");
        assert!(spool.create(".live-link", b"x").is_err());
        drop(spool);
        assert!(SettlementSpool::open(directory.path(), PREFIX).is_err());
        fs::remove_file(directory.path().join(".live-link")).expect("remove link");
        let public = directory.path().join(".live-public");
        fs::write(&public, b"x").expect("public file");
        fs::set_permissions(&public, fs::Permissions::from_mode(0o644)).expect("mode");
        assert!(SettlementSpool::open(directory.path(), PREFIX).is_err());
    }

    #[test]
    fn the_entry_budget_counts_reservations_and_releases_failures() {
        let mut budget = EntryBudget::default();
        budget
            .reconcile(VPN_SETTLEMENT_SPOOL_MAX_ENTRIES_V1 - 1)
            .expect("below the limit");
        drop(budget.reserve_new_entry().expect("last entry"));
        budget.reserve_new_entry().expect("released").commit();
        assert_eq!(budget.stable_entries, VPN_SETTLEMENT_SPOOL_MAX_ENTRIES_V1);
        assert!(budget.reserve_new_entry().is_err());
        budget.release_stable_entry().expect("release");
        assert!(budget.reserve_new_entry().is_ok());
        assert!(
            budget
                .reconcile(VPN_SETTLEMENT_SPOOL_MAX_ENTRIES_V1 + 1)
                .is_err()
        );
    }

    #[test]
    fn a_full_directory_is_reported_at_the_exact_limit() {
        let directory = private_directory();
        for index in 0..3 {
            fs::write(directory.path().join(format!("{index}")), b"").expect("entry");
        }
        assert_eq!(
            vpn_settlement_spool_entry_count_with_limit(directory.path(), 3),
            Ok(3)
        );
        assert!(vpn_settlement_spool_entry_count_with_limit(directory.path(), 2).is_err());
    }
}
