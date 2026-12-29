//! The compliance log on disk: custody checks, rotation and the shipping spool.
use super::{ComplianceError, timestamp_string, writer::RecordSink};
use crate::config::ComplianceConfig;
#[cfg(unix)]
use crate::config::effective_uid;
use norito::json;
use std::{
    fs::File,
    io::{self, Read as _, Seek as _, SeekFrom},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
#[cfg(unix)]
use std::{
    fs::{self, OpenOptions},
    io::Write as _,
    os::unix::fs::{MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _},
};
#[cfg(unix)]
use tempfile::NamedTempFile;

#[cfg(windows)]
mod windows;

#[cfg(unix)]
const FILE_MODE: u32 = 0o600;
#[cfg(unix)]
const DIRECTORY_MODE: u32 = 0o700;
const SPOOL_NAME_ATTEMPTS: u32 = 1_024;
const UNFINISHED_PREFIX: &str = ".compliance-spool-";

/// The JSON Lines file that receives every record, and its rotated predecessors.
#[derive(Debug)]
pub(super) struct LogFile {
    path: PathBuf,
    file: File,
    /// Bytes of complete records in `file`.
    length: u64,
    /// The file may end in the middle of a record.
    torn: bool,
    max_bytes: u64,
    max_backups: u8,
    spool: Option<Spool>,
    #[cfg(unix)]
    owner: u32,
    #[cfg(windows)]
    custody: windows::Custody,
}

impl LogFile {
    /// Open the configured log for appending.
    ///
    /// # Errors
    /// Refuses files and directories that anyone else could replace or read.
    pub(super) fn open(config: &ComplianceConfig) -> Result<Self, ComplianceError> {
        let configured = config.log_path().ok_or_else(|| {
            ComplianceError::Config("compliance logging requires an absolute log path".to_owned())
        })?;
        if config.max_log_bytes == 0 || config.max_backup_files == 0 {
            return Err(ComplianceError::Config(
                "compliance rotation size and backup count must be non-zero".to_owned(),
            ));
        }
        Self::open_native(config, configured)
    }

    #[cfg(unix)]
    fn open_native(config: &ComplianceConfig, configured: &Path) -> Result<Self, ComplianceError> {
        let owner = effective_uid().map_err(|error| {
            ComplianceError::Config(format!("failed to determine effective user: {error}"))
        })?;
        let path = private_log_path(configured, owner)?;
        let spool = config
            .pipeline_spool_dir()
            .map(|path| Spool::open(path, owner))
            .transpose()?;
        let (file, length, torn) = open_log(&path, owner)?;
        Ok(Self {
            path,
            file,
            length,
            torn,
            max_bytes: config.max_log_bytes,
            max_backups: config.max_backup_files,
            spool,
            owner,
        })
    }

    /// Write complete lines, or leave the file as it was.
    #[cfg(unix)]
    fn write(&mut self, lines: &str) -> Result<(), ComplianceError> {
        if lines.is_empty() {
            return Ok(());
        }
        let result = if self.torn {
            // Keep a torn record away from the next one.
            self.file.write_all(b"\n")
        } else {
            Ok(())
        }
        .and_then(|()| self.file.write_all(lines.as_bytes()))
        .and_then(|()| self.file.sync_data())
        .and_then(|()| self.file.metadata());
        match result {
            Ok(metadata) => {
                self.length = metadata.len();
                self.torn = false;
                Ok(())
            }
            Err(source) => {
                self.torn |= self.file.set_len(self.length).is_err();
                Err(failed(&self.path, source))
            }
        }
    }

    #[cfg(unix)]
    fn rotate(&mut self) -> Result<(), ComplianceError> {
        // An interrupted rotation has moved the backups already.
        if self.is_private_file(&self.path)? {
            self.shift_backups()?;
        }
        (self.file, self.length, self.torn) = open_log(&self.path, self.owner)?;
        // The new file is durable. This covers the renames as well.
        sync_parent(&self.path)
    }

    /// Move the log and its backups one name further, up to the first free name.
    ///
    /// An interrupted rotation leaves a name free. The backups behind it have moved already, so the
    /// oldest one stays. Without a free name it is replaced.
    #[cfg(unix)]
    fn shift_backups(&self) -> Result<(), ComplianceError> {
        let mut last = 1;
        while self.is_private_file(&self.backup_path(last))? && last < self.max_backups {
            last += 1;
        }
        for index in (0..last).rev() {
            let from = if index == 0 {
                self.path.clone()
            } else {
                self.backup_path(index)
            };
            let to = self.backup_path(index + 1);
            fs::rename(&from, &to).map_err(|source| failed(&to, source))?;
        }
        Ok(())
    }

    fn backup_path(&self, index: u8) -> PathBuf {
        let mut name = self
            .path
            .file_name()
            .expect("validated compliance path has a file name")
            .to_os_string();
        name.push(format!(".{index}"));
        self.path.with_file_name(name)
    }

    #[cfg(unix)]
    fn is_private_file(&self, path: &Path) -> Result<bool, ComplianceError> {
        match fs::symlink_metadata(path) {
            Ok(metadata) => check_file(path, &metadata, self.owner).map(|()| true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(source) => Err(failed(path, source)),
        }
    }
}

impl RecordSink for LogFile {
    type Error = ComplianceError;

    fn append(&mut self, records: &[String], lost: u64) -> Result<(), ComplianceError> {
        let gap = (lost > 0)
            .then(|| {
                json::to_string(&norito::json!({
                    "timestamp": (timestamp_string()),
                    "event": "records_lost",
                    "count": lost,
                }))
            })
            .transpose()?;
        let records = || gap.iter().chain(records).map(String::as_str);
        // A full spool must not leave records in the log for actions that the
        // relay then refuses.
        let spooled = match &self.spool {
            Some(spool) => records()
                .map(|record| spool.prepare(record))
                .collect::<Result<Vec<_>, _>>()?,
            None => Vec::new(),
        };
        #[cfg(windows)]
        self.finish_rotation()?;
        let mut lines = String::new();
        for record in records() {
            let next = lines.len() + record.len() + 1;
            let size = self
                .length
                .saturating_add(u64::try_from(next).unwrap_or(u64::MAX));
            if size > self.max_bytes && (self.length > 0 || !lines.is_empty()) {
                self.write(&lines)?;
                lines.clear();
                self.rotate()?;
            }
            lines.push_str(record);
            lines.push('\n');
        }
        self.write(&lines)?;
        match &mut self.spool {
            Some(spool) => spool.publish(spooled),
            None => Ok(()),
        }
    }
}

/// The directory from which a separate program ships one file for each record.
#[derive(Debug)]
struct Spool {
    directory: PathBuf,
    /// Names never go back, also when the clock does.
    last_name: u128,
    #[cfg(unix)]
    owner: u32,
    #[cfg(windows)]
    parent: iroha_fs::PrivateDirectory,
}

impl Spool {
    fn next_name(&mut self) -> String {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |time| time.as_nanos());
        self.last_name = now.max(self.last_name + 1);
        format!("compliance-{}.json", self.last_name)
    }

    /// Use a directory that no other relay writes to.
    #[cfg(unix)]
    fn open(path: &Path, owner: u32) -> Result<Self, ComplianceError> {
        let directory = private_directory(path, "compliance spool", owner)?;
        // A relay that was killed leaves records behind that nobody will complete. It has not
        // acted on them.
        for entry in fs::read_dir(&directory).map_err(|source| failed(&directory, source))? {
            let entry = entry.map_err(|source| failed(&directory, source))?;
            let name = entry.file_name();
            if name
                .as_encoded_bytes()
                .starts_with(UNFINISHED_PREFIX.as_bytes())
            {
                let path = entry.path();
                fs::remove_file(&path).map_err(|source| failed(&path, source))?;
            }
        }
        Ok(Self {
            directory,
            last_name: 0,
            owner,
        })
    }

    /// Write a record where the shipping program does not look for it.
    #[cfg(unix)]
    fn prepare(&self, record: &str) -> Result<NamedTempFile, ComplianceError> {
        let mut file = tempfile::Builder::new()
            .prefix(UNFINISHED_PREFIX)
            .tempfile_in(&self.directory)
            .map_err(|source| failed(&self.directory, source))?;
        file.write_all(record.as_bytes())
            .and_then(|()| file.as_file().sync_all())
            .and_then(|()| file.as_file().metadata())
            .map_err(|source| failed(file.path(), source))
            .and_then(|metadata| check_file(file.path(), &metadata, self.owner))?;
        Ok(file)
    }

    /// Make complete records visible to the shipping program.
    #[cfg(unix)]
    fn publish(&mut self, files: Vec<NamedTempFile>) -> Result<(), ComplianceError> {
        for mut file in files {
            let mut attempts = 0;
            loop {
                let name = self.next_name();
                let path = self.directory.join(name);
                match file.persist_noclobber(&path) {
                    Ok(_) => break,
                    Err(error)
                        if error.error.kind() == io::ErrorKind::AlreadyExists
                            && attempts < SPOOL_NAME_ATTEMPTS =>
                    {
                        attempts += 1;
                        file = error.file;
                    }
                    Err(error) => return Err(failed(&path, error.error)),
                }
            }
        }
        sync_directory(&self.directory)
    }
}

fn failed(path: &Path, source: io::Error) -> ComplianceError {
    ComplianceError::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// Open or create the log. Returns its length and whether its last record is torn.
#[cfg(unix)]
fn open_log(path: &Path, owner: u32) -> Result<(File, u64, bool), ComplianceError> {
    let failed = |source| failed(path, source);
    let before = match fs::symlink_metadata(path) {
        Ok(metadata) => {
            check_file(path, &metadata, owner)?;
            Some(metadata)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(source) => return Err(failed(source)),
    };
    let mut file = OpenOptions::new()
        .create(true)
        .read(true)
        .append(true)
        .mode(FILE_MODE)
        .custom_flags(iroha_primitives::fs::secure_no_follow_nonblocking_flags())
        .open(path)
        .map_err(failed)?;
    let opened = file.metadata().map_err(failed)?;
    check_file(path, &opened, owner)?;
    let named = fs::symlink_metadata(path).map_err(failed)?;
    check_file(path, &named, owner)?;
    let same = |other: &fs::Metadata| (other.dev(), other.ino()) == (opened.dev(), opened.ino());
    if !same(&named) || before.as_ref().is_some_and(|before| !same(before)) {
        return Err(ComplianceError::Config(format!(
            "compliance file `{}` changed while it was opened",
            path.display()
        )));
    }
    if before.is_none() {
        sync_parent(path)?;
    }
    let torn = has_torn_record(&mut file, opened.len()).map_err(failed)?;
    Ok((file, opened.len(), torn))
}

fn has_torn_record(file: &mut File, length: u64) -> io::Result<bool> {
    let mut last = *b"\n";
    if length > 0 {
        file.seek(SeekFrom::End(-1))
            .and_then(|_| file.read_exact(&mut last))?;
    }
    Ok(last != *b"\n")
}

#[cfg(unix)]
fn private_log_path(path: &Path, owner: u32) -> Result<PathBuf, ComplianceError> {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(ComplianceError::Config(format!(
            "compliance log path `{}` does not name a file",
            path.display()
        )));
    };
    Ok(private_directory(parent, "compliance log", owner)?.join(name))
}

/// Resolve a directory that only this user can read or replace.
#[cfg(unix)]
fn private_directory(path: &Path, purpose: &str, owner: u32) -> Result<PathBuf, ComplianceError> {
    let refused = |path: &Path, reason: &str| {
        ComplianceError::Config(format!("{purpose} directory `{}` {reason}", path.display()))
    };
    if !path.is_absolute() {
        return Err(refused(path, "must be absolute"));
    }
    let canonical = fs::canonicalize(path).map_err(|source| failed(path, source))?;
    for ancestor in canonical.ancestors() {
        let metadata = fs::symlink_metadata(ancestor).map_err(|source| failed(ancestor, source))?;
        let mode = metadata.permissions().mode();
        let trusted_owner = metadata.uid() == 0 || metadata.uid() == owner;
        let root_sticky = metadata.uid() == 0 && mode & 0o1000 != 0;
        if !metadata.is_dir() {
            return Err(refused(ancestor, "is not a directory"));
        }
        if !trusted_owner || (mode & 0o022 != 0 && !root_sticky) {
            return Err(refused(ancestor, "is replaceable by another principal"));
        }
    }
    let leaf = fs::metadata(&canonical).map_err(|source| failed(&canonical, source))?;
    if leaf.permissions().mode() & 0o777 != DIRECTORY_MODE {
        return Err(refused(&canonical, "must have mode 0700"));
    }
    Ok(canonical)
}

#[cfg(unix)]
fn check_file(path: &Path, metadata: &fs::Metadata, owner: u32) -> Result<(), ComplianceError> {
    if !metadata.is_file()
        || metadata.uid() != owner
        || metadata.nlink() != 1
        || metadata.permissions().mode() & 0o777 != FILE_MODE
    {
        return Err(ComplianceError::Config(format!(
            "compliance file `{}` must be an owner-owned, single-link regular file with mode 0600",
            path.display()
        )));
    }
    Ok(())
}

#[cfg(unix)]
fn sync_parent(path: &Path) -> Result<(), ComplianceError> {
    path.parent().map_or(Ok(()), sync_directory)
}

#[cfg(unix)]
fn sync_directory(path: &Path) -> Result<(), ComplianceError> {
    File::open(path)
        .and_then(|directory| directory.sync_all())
        .map_err(|source| failed(path, source))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::os::unix::fs::{DirBuilderExt as _, symlink};
    #[cfg(windows)]
    use std::{
        fs::{self, OpenOptions},
        io::Write as _,
        os::windows::fs::symlink_file as symlink,
    };

    struct Fixture {
        directory: crate::tests::PrivateTestDir,
        config: ComplianceConfig,
    }
    impl Fixture {
        fn new(max_log_bytes: u64, max_backup_files: u8, spool: bool) -> Self {
            #[cfg(windows)]
            let directory = crate::tests::private_test_tempdir_in(std::env::temp_dir());
            #[cfg(unix)]
            let directory = tempfile::tempdir().expect("directory");
            #[cfg(unix)]
            fs::set_permissions(directory.path(), fs::Permissions::from_mode(DIRECTORY_MODE))
                .expect("private directory");
            let spool = spool.then(|| {
                let path = directory.path().join("spool");
                #[cfg(windows)]
                iroha_fs::PrivateDirectory::open_or_create(&path).expect("private spool");
                #[cfg(unix)]
                fs::DirBuilder::new()
                    .mode(DIRECTORY_MODE)
                    .create(&path)
                    .expect("spool directory");
                path
            });
            let config = ComplianceConfig {
                enable: true,
                log_path: Some(directory.path().join("log")),
                hash_salt_path: None,
                max_log_bytes,
                max_backup_files,
                pipeline_spool_dir: spool,
            };
            Self { directory, config }
        }
        fn open(&self) -> LogFile {
            LogFile::open(&self.config).expect("log")
        }
        fn read(&self, name: &str) -> Vec<String> {
            fs::read_to_string(self.directory.path().join(name))
                .expect("log file")
                .lines()
                .map(str::to_owned)
                .collect()
        }
        /// The visible spool files in the order of their names.
        fn spooled(&self) -> Vec<String> {
            let mut files: Vec<_> = fs::read_dir(self.directory.path().join("spool"))
                .expect("spool")
                .map(|entry| entry.expect("spool entry").path())
                .filter(|path| path.extension().is_some_and(|kind| kind == "json"))
                .collect();
            files.sort();
            files
                .iter()
                .map(|path| fs::read_to_string(path).expect("spool file"))
                .collect()
        }
    }
    fn records(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| format!("\"{name}\"")).collect()
    }

    #[test]
    fn a_batch_rotates_between_records_and_keeps_every_line() {
        // Three records of four bytes fill a file.
        let fixture = Fixture::new(12, 2, true);
        let mut log = fixture.open();
        log.append(&records(&["a", "b"]), 0).expect("append");
        log.append(&records(&["c", "d", "e", "f", "g"]), 0)
            .expect("append");
        assert_eq!(fixture.read("log.2"), records(&["a", "b", "c"]));
        assert_eq!(fixture.read("log.1"), records(&["d", "e", "f"]));
        assert_eq!(fixture.read("log"), records(&["g"]));
        let all = records(&["a", "b", "c", "d", "e", "f", "g"]);
        assert_eq!(fixture.spooled(), all, "names keep the order of the log");

        log.append(&records(&["h", "i", "j"]), 0).expect("append");
        assert_eq!(fixture.read("log.2"), records(&["d", "e", "f"]));
        assert!(!fixture.directory.path().join("log.3").exists());
    }

    #[test]
    fn a_record_after_a_torn_one_starts_a_new_line() {
        let fixture = Fixture::new(1_024, 1, false);
        fixture
            .open()
            .append(&records(&["a"]), 0)
            .expect("complete record");
        // The machine stopped in the middle of the next write.
        let path = fixture.directory.path().join("log");
        let mut file = OpenOptions::new().append(true).open(path).expect("log");
        file.write_all(b"\"tor").expect("torn record");
        drop(file);
        let mut log = fixture.open();
        log.append(&records(&["b"]), 0).expect("append");
        log.append(&records(&["c"]), 0).expect("append");
        assert_eq!(fixture.read("log"), ["\"a\"", "\"tor", "\"b\"", "\"c\""]);
    }

    #[test]
    fn a_failed_write_leaves_no_part_of_a_record() {
        let fixture = Fixture::new(1_024, 1, false);
        let mut log = fixture.open();
        log.append(&records(&["a"]), 0).expect("append");
        let path = fixture.directory.path().join("log");
        let writable = std::mem::replace(&mut log.file, File::open(&path).expect("read only"));
        assert!(matches!(
            log.append(&records(&["b"]), 0),
            Err(ComplianceError::Io { .. })
        ));
        // The file could not be cut back either, so its end is unknown.
        assert!(log.torn);
        log.file = writable;
        log.append(&records(&["c"]), 0)
            .expect("the disk works again");
        assert_eq!(fixture.read("log"), ["\"a\"", "", "\"c\""]);
    }

    #[test]
    fn lost_records_are_stated_in_the_log_and_the_spool() {
        let fixture = Fixture::new(1_024, 1, true);
        fixture.open().append(&[], 3).expect("append");
        let lines = fixture.read("log");
        assert_eq!(lines.len(), 1);
        assert_eq!(fixture.spooled(), lines);
        let event: json::Value = json::from_str(&lines[0]).expect("event");
        assert_eq!(event["event"].as_str(), Some("records_lost"));
        assert_eq!(event["count"].as_u64(), Some(3));
        assert!(event["timestamp"].as_str().is_some());
    }

    #[test]
    fn a_restart_removes_only_unfinished_records_from_the_spool() {
        let fixture = Fixture::new(1_024, 1, true);
        fixture.open().append(&records(&["a"]), 0).expect("append");
        let spool = fixture.config.pipeline_spool_dir().expect("spool");
        let unfinished = spool.join(".compliance-spool-AbCdEf");
        #[cfg(windows)]
        drop(iroha_fs::RetainedFile::create_new_private(&unfinished).expect("private stage"));
        fs::write(&unfinished, "{").expect("leftover");
        drop(fixture.open());
        assert!(!unfinished.exists());
        assert_eq!(fixture.spooled(), ["\"a\""]);
    }
    #[cfg(unix)]
    #[test]
    fn an_unusable_spool_leaves_the_log_untouched() {
        let fixture = Fixture::new(1_024, 1, true);
        let mut log = fixture.open();
        fs::remove_dir(fixture.directory.path().join("spool")).expect("remove spool");
        log.append(&records(&["a"]), 0)
            .expect_err("a record that cannot be shipped is refused");
        assert!(fixture.read("log").is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn an_unusable_spool_leaves_the_log_untouched() {
        let fixture = Fixture::new(1_024, 1, true);
        fixture
            .open()
            .append(&records(&["a"]), 0)
            .expect("first record");
        let spool = fixture.config.pipeline_spool_dir().expect("spool");
        // An abandoned stage must never cause recovery to remove a linked original.
        let alias = spool.join(".compliance-spool-unsafe");
        let target = spool.join("retained");
        drop(iroha_fs::RetainedFile::create_new_private(&target).expect("private target"));
        fs::write(&target, b"original").expect("write target");
        fs::hard_link(&target, &alias).expect("link");
        assert!(LogFile::open(&fixture.config).is_err());
        assert_eq!(fs::read(&alias).expect("still linked"), b"original");
        assert_eq!(fixture.read("log"), records(&["a"]));
        assert_eq!(fixture.spooled(), records(&["a"]));
    }

    #[cfg(windows)]
    #[test]
    fn spool_collision_preserves_the_previous_record_and_the_new_one() {
        let fixture = Fixture::new(1_024, 1, true);
        let mut log = fixture.open();
        let spool = log.spool.as_mut().expect("spool");
        spool.last_name = u128::MAX / 2;
        let name = format!("compliance-{}.json", spool.last_name + 1);
        spool
            .parent
            .write_atomic(name, b"previous", iroha_fs::PublishMode::CreateNew)
            .expect("occupied name");
        log.append(&records(&["new"]), 0).expect("no-clobber retry");
        assert_eq!(fixture.spooled(), ["previous", "\"new\""]);
    }

    #[cfg(windows)]
    #[test]
    fn log_rejects_competing_writers_and_detects_name_substitution() {
        let fixture = Fixture::new(1_024, 1, true);
        let mut log = fixture.open();
        log.append(&records(&["a"]), 0).expect("first record");
        assert!(LogFile::open(&fixture.config).is_err());
        let parent = fixture.directory.path();
        fs::rename(parent.join("log"), parent.join("displaced")).expect("move live name");
        iroha_fs::PrivateDirectory::open(parent)
            .expect("parent")
            .write_atomic("log", b"replacement", iroha_fs::PublishMode::CreateNew)
            .expect("replacement");
        log.append(&records(&["b"]), 0)
            .expect_err("reject changed name");
        assert_eq!(fixture.read("log"), ["replacement"]);
        assert_eq!(fixture.read("displaced"), records(&["a"]));
        assert_eq!(fixture.spooled(), records(&["a"]));
        assert_eq!(
            fs::read_dir(parent.join("spool")).expect("spool").count(),
            1
        );
    }

    #[test]
    fn a_clock_set_back_does_not_reorder_the_spool() {
        let fixture = Fixture::new(1_024, 1, true);
        let mut log = fixture.open();
        log.append(&records(&["a"]), 0).expect("append");
        let spool = log.spool.as_mut().expect("spool");
        // The clock was a century ahead when the last name was made.
        spool.last_name += 100 * 365 * 86_400 * 1_000_000_000;
        log.append(&records(&["b", "c"]), 0).expect("append");
        assert_eq!(fixture.spooled(), records(&["a", "b", "c"]));
    }

    #[test]
    fn an_interrupted_rotation_does_not_shift_the_backups_again() {
        let fixture = Fixture::new(12, 1, false);
        let mut log = fixture.open();
        log.append(&records(&["a", "b", "c"]), 0).expect("append");
        // The new file could not be opened after the rename.
        log.shift_backups().expect("first half of a rotation");
        #[cfg(windows)]
        assert!(
            LogFile::open(&fixture.config).is_err(),
            "the retiring writer must retain the vacant log name"
        );
        log.append(&records(&["d"]), 0).expect("append");
        assert_eq!(fixture.read("log.1"), records(&["a", "b", "c"]));
        assert_eq!(fixture.read("log"), records(&["d"]));
        #[cfg(windows)]
        {
            drop(log);
            drop(fixture.open());
        }
    }

    #[test]
    fn an_interrupted_rotation_costs_no_further_backup() {
        // Each file holds one record.
        let fixture = Fixture::new(4, 3, false);
        let mut log = fixture.open();
        log.append(&records(&["a", "b", "c", "d"]), 0)
            .expect("append");
        assert_eq!(fixture.read("log.3"), records(&["a"]));
        // The relay was killed after the first rename.
        let path = |name| fixture.directory.path().join(name);
        fs::rename(path("log.2"), path("log.3")).expect("first step of a rotation");

        log.append(&records(&["e"]), 0).expect("append");
        for (name, record) in [("log.3", "b"), ("log.2", "c"), ("log.1", "d"), ("log", "e")] {
            assert_eq!(fixture.read(name), records(&[record]), "{name}");
        }
    }

    #[test]
    fn rotation_refuses_a_backup_that_is_a_link() {
        let fixture = Fixture::new(12, 2, false);
        let target = fixture.directory.path().join("target");
        #[cfg(windows)]
        drop(iroha_fs::RetainedFile::create_new_private(&target).expect("private original"));
        fs::write(&target, b"operator data").expect("target");
        #[cfg(unix)]
        fs::set_permissions(&target, fs::Permissions::from_mode(FILE_MODE)).expect("private");
        let mut log = fixture.open();
        log.append(&records(&["a", "b", "c"]), 0).expect("append");
        symlink(&target, fixture.directory.path().join("log.1")).expect("link");
        #[cfg(windows)]
        assert!(matches!(
            log.append(&records(&["d"]), 0),
            Err(ComplianceError::Io { .. })
        ));
        #[cfg(unix)]
        assert!(matches!(
            log.append(&records(&["d"]), 0),
            Err(ComplianceError::Config(_))
        ));
        assert_eq!(fs::read(&target).expect("target"), b"operator data");
        assert_eq!(fixture.read("log"), records(&["a", "b", "c"]));
    }
}
