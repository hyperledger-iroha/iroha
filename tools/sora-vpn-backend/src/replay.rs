//! Durable single use of bootstrap nonces.
//!
//! Freshness and expiry use one clock that never moves backwards: the later of
//! the wall clock and a high-water mark kept on disk. A wall-clock step
//! backwards therefore cannot reopen the replay window, and service resumes by
//! itself. Only a failed write disables admission.
use crate::{
    custody::validate_trusted_directory_chain, error::BackendError,
    wire::VPN_BACKEND_BOOTSTRAP_MAX_SKEW_MS,
};
use std::{
    collections::{HashSet, VecDeque},
    fs::{self, File, OpenOptions},
    io::{self, Read as _, Seek as _, SeekFrom, Write as _},
    os::{
        fd::AsRawFd as _,
        unix::fs::{DirBuilderExt as _, MetadataExt as _, OpenOptionsExt as _},
    },
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

/// A frame may arrive at either edge of the accepted window, so its nonce is
/// kept through both.
const NONCE_RETENTION_MS: u64 = VPN_BACKEND_BOOTSTRAP_MAX_SKEW_MS * 2;
const NONCE_CAPACITY_V1: usize = 65_536;
const LOCK_FILE: &str = ".lock";
const HIGH_WATER_FILE: &str = ".time-high-water";
/// Record of host settings changed by the daemon; see [`crate::host`].
pub(crate) const HOST_FORWARDING_FILE: &str = ".host-forwarding";
const ENTRY_SUFFIX: &str = ".nonce";

/// Nonces accepted within the replay window, held under an exclusive lock.
pub struct DurableBootstrapReplay {
    nonces: HashSet<[u8; 16]>,
    /// Admission order, which is also expiry order because the clock is monotone.
    expiries: VecDeque<(u64, [u8; 16])>,
    directory: PathBuf,
    _lock: File,
    high_water_file: File,
    high_water_ms: u64,
    durability_failed: bool,
}
impl DurableBootstrapReplay {
    /// Opens or creates the private replay directory and drops expired nonces.
    ///
    /// # Errors
    ///
    /// Returns an error when custody is unsafe, another process holds the
    /// directory, or its contents are not understood.
    pub fn open(directory: &Path, wall_clock_ms: u64) -> Result<Self, BackendError> {
        let directory = prepare_private_replay_directory(directory)?;
        let lock = open_private_replay_file(&directory.join(LOCK_FILE), "bootstrap replay lock")?;
        // SAFETY: the descriptor is open for the duration of the call.
        if unsafe { nix::libc::flock(lock.as_raw_fd(), nix::libc::LOCK_EX | nix::libc::LOCK_NB) }
            != 0
        {
            return Err(BackendError::State(format!(
                "failed to lock bootstrap replay directory {}: {}",
                directory.display(),
                io::Error::last_os_error()
            )));
        }
        let mut high_water_file = open_private_replay_file(
            &directory.join(HIGH_WATER_FILE),
            "bootstrap replay time high-water file",
        )?;
        let recorded_ms = read_replay_high_water(&mut high_water_file)?;
        let now_ms = wall_clock_ms.max(recorded_ms.unwrap_or(0));
        if recorded_ms != Some(now_ms) {
            write_replay_high_water(&mut high_water_file, now_ms)?;
        }
        if now_ms > wall_clock_ms {
            eprintln!(
                "system clock is {}ms behind the bootstrap replay high-water mark; bootstraps stay stale until it catches up",
                now_ms - wall_clock_ms
            );
        }

        let mut active = Vec::new();
        let mut expired = false;
        for (index, entry) in fs::read_dir(&directory)?.enumerate() {
            // The reserved files below are not nonces.
            if index >= NONCE_CAPACITY_V1 + 4 {
                return Err(BackendError::State(format!(
                    "bootstrap replay directory exceeds its first-release capacity of {NONCE_CAPACITY_V1} entries"
                )));
            }
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_str().ok_or_else(|| {
                BackendError::State(
                    "bootstrap replay directory contains a non-UTF-8 entry".to_owned(),
                )
            })?;
            if matches!(name, LOCK_FILE | HIGH_WATER_FILE) || name.starts_with(HOST_FORWARDING_FILE)
            {
                continue;
            }
            let (nonce, expires_at_ms) = parse_replay_entry_name(name)?;
            // Expiry is inclusive: a frame first accepted at the future edge is
            // still fresh in its expiry millisecond.
            if expires_at_ms < now_ms {
                remove_replay_entry(&entry.path())?;
                expired = true;
            } else {
                check_replay_entry(&entry.path())?;
                if expires_at_ms - now_ms > NONCE_RETENTION_MS {
                    return Err(BackendError::State(format!(
                        "bootstrap replay entry {name:?} exceeds the retention window"
                    )));
                }
                active.push((expires_at_ms, nonce));
            }
        }
        if expired {
            sync_replay_directory(&directory)?;
        }
        active.sort_unstable();
        let nonces: HashSet<_> = active.iter().map(|(_, nonce)| *nonce).collect();
        if nonces.len() != active.len() {
            return Err(BackendError::State(
                "bootstrap replay directory contains a duplicate nonce".to_owned(),
            ));
        }
        Ok(Self {
            nonces,
            expiries: active.into(),
            directory,
            _lock: lock,
            high_water_file,
            high_water_ms: now_ms,
            durability_failed: false,
        })
    }

    /// Directory held by this lock.
    #[must_use]
    pub fn directory(&self) -> &Path {
        &self.directory
    }

    /// Accepts an authenticated frame once, if its timestamp is fresh.
    ///
    /// # Errors
    ///
    /// Returns an error for a stale or replayed frame and at capacity. After a
    /// failed write every later admission fails, because a restart could then
    /// accept a replay.
    pub fn admit(
        &mut self,
        nonce: [u8; 16],
        frame_timestamp_ms: u64,
        wall_clock_ms: u64,
    ) -> Result<(), BackendError> {
        if self.durability_failed {
            return Err(BackendError::State(
                "bootstrap replay persistence previously failed; refusing further sessions"
                    .to_owned(),
            ));
        }
        let now_ms = wall_clock_ms.max(self.high_water_ms);
        if now_ms.abs_diff(frame_timestamp_ms) > VPN_BACKEND_BOOTSTRAP_MAX_SKEW_MS {
            return Err(BackendError::InvalidConfig(
                "vpn backend bootstrap timestamp is stale".to_owned(),
            ));
        }
        self.persist(|replay| replay.advance(now_ms))?;
        if self.nonces.contains(&nonce) {
            return Err(BackendError::InvalidConfig(
                "vpn backend bootstrap nonce was replayed".to_owned(),
            ));
        }
        if self.nonces.len() >= NONCE_CAPACITY_V1 {
            return Err(BackendError::InvalidConfig(format!(
                "vpn backend bootstrap nonce cache reached its first-release capacity of {NONCE_CAPACITY_V1}"
            )));
        }
        let expires_at_ms = now_ms
            .checked_add(NONCE_RETENTION_MS)
            .ok_or_else(|| BackendError::State("bootstrap replay expiry overflow".to_owned()))?;
        self.persist(|replay| replay.record(nonce, expires_at_ms))
    }

    fn persist(
        &mut self,
        write: impl FnOnce(&mut Self) -> Result<(), BackendError>,
    ) -> Result<(), BackendError> {
        let result = write(self);
        self.durability_failed |= result.is_err();
        result
    }
    /// Moves the clock forward and forgets nonces whose frames are now stale.
    fn advance(&mut self, now_ms: u64) -> Result<(), BackendError> {
        if now_ms > self.high_water_ms {
            write_replay_high_water(&mut self.high_water_file, now_ms)?;
            self.high_water_ms = now_ms;
        }
        let mut removed = false;
        while let Some(&(expires_at_ms, nonce)) = self.expiries.front()
            && expires_at_ms < now_ms
        {
            remove_replay_entry(&replay_entry_path(&self.directory, nonce, expires_at_ms))?;
            self.expiries.pop_front();
            self.nonces.remove(&nonce);
            removed = true;
        }
        if removed {
            sync_replay_directory(&self.directory)?;
        }
        Ok(())
    }
    fn record(&mut self, nonce: [u8; 16], expires_at_ms: u64) -> Result<(), BackendError> {
        let entry = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(nix::libc::O_NOFOLLOW)
            .open(replay_entry_path(&self.directory, nonce, expires_at_ms))?;
        validate_replay_entry_metadata(&entry.metadata()?, "bootstrap replay entry")?;
        entry.sync_all()?;
        sync_replay_directory(&self.directory)?;
        self.nonces.insert(nonce);
        self.expiries.push_back((expires_at_ms, nonce));
        Ok(())
    }
}

/// Reads the wall clock in Unix milliseconds.
pub(crate) fn unix_time_ms() -> Result<u64, BackendError> {
    unix_time_ms_at(SystemTime::now())
}
fn unix_time_ms_at(now: SystemTime) -> Result<u64, BackendError> {
    let duration = now
        .duration_since(UNIX_EPOCH)
        .map_err(|_| BackendError::State("system clock is before the Unix epoch".to_owned()))?;
    u64::try_from(duration.as_millis())
        .map_err(|_| BackendError::State("system clock exceeds u64 milliseconds".to_owned()))
}
fn prepare_private_replay_directory(path: &Path) -> Result<PathBuf, BackendError> {
    if !path.is_absolute() {
        return Err(BackendError::InvalidConfig(
            "bootstrap replay directory must be absolute".to_owned(),
        ));
    }
    let parent = path.parent().ok_or_else(|| {
        BackendError::InvalidConfig("bootstrap replay directory has no parent".to_owned())
    })?;
    let canonical_parent = fs::canonicalize(parent)?;
    if canonical_parent != parent {
        return Err(BackendError::InvalidConfig(
            "bootstrap replay directory parent must not contain symlinks or traversal".to_owned(),
        ));
    }
    validate_trusted_directory_chain(&canonical_parent, "bootstrap replay directory")?;
    match fs::symlink_metadata(path) {
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let mut builder = fs::DirBuilder::new();
            builder.mode(0o700);
            builder.create(path)?;
            sync_replay_directory(&canonical_parent)?;
        }
        Err(error) => return Err(error.into()),
    }
    let metadata = fs::symlink_metadata(path)?;
    let effective_uid = unsafe { nix::libc::geteuid() };
    if metadata.file_type().is_symlink()
        || !metadata.is_dir()
        || metadata.uid() != effective_uid
        || metadata.mode() & 0o7777 != 0o700
    {
        return Err(BackendError::InvalidConfig(format!(
            "bootstrap replay directory {} must be a direct, effective-user-owned directory with mode 0700",
            path.display()
        )));
    }
    let canonical = fs::canonicalize(path)?;
    if canonical != path {
        return Err(BackendError::InvalidConfig(
            "bootstrap replay directory must not be reached through a symlink".to_owned(),
        ));
    }
    Ok(canonical)
}

fn open_private_replay_file(path: &Path, label: &str) -> Result<File, BackendError> {
    let before = fs::symlink_metadata(path).ok();
    if let Some(metadata) = &before {
        validate_replay_entry_metadata(metadata, label)?;
    }
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(nix::libc::O_NOFOLLOW)
        .open(path)?;
    let opened = file.metadata()?;
    validate_replay_entry_metadata(&opened, label)?;
    if let Some(before) = before
        && (before.dev() != opened.dev() || before.ino() != opened.ino())
    {
        return Err(BackendError::State(format!(
            "{label} changed identity while opening"
        )));
    }
    Ok(file)
}

fn validate_replay_entry_metadata(
    metadata: &fs::Metadata,
    label: &str,
) -> Result<(), BackendError> {
    let effective_uid = unsafe { nix::libc::geteuid() };
    if metadata.file_type().is_symlink()
        || !metadata.is_file()
        || metadata.uid() != effective_uid
        || metadata.nlink() != 1
        || metadata.mode() & 0o7777 != 0o600
    {
        return Err(BackendError::InvalidConfig(format!(
            "{label} must be a direct, single-link, effective-user-owned regular file with mode 0600"
        )));
    }
    Ok(())
}

fn read_replay_high_water(file: &mut File) -> Result<Option<u64>, BackendError> {
    let length = file.metadata()?.len();
    if length == 0 {
        return Ok(None);
    }
    if length != 8 {
        return Err(BackendError::State(
            "bootstrap replay time high-water file has an invalid length".to_owned(),
        ));
    }
    file.seek(SeekFrom::Start(0))?;
    let mut bytes = [0_u8; 8];
    file.read_exact(&mut bytes)?;
    Ok(Some(u64::from_be_bytes(bytes)))
}

fn write_replay_high_water(file: &mut File, now_ms: u64) -> Result<(), BackendError> {
    file.seek(SeekFrom::Start(0))?;
    file.write_all(&now_ms.to_be_bytes())?;
    file.set_len(8)?;
    file.sync_all()?;
    Ok(())
}

fn replay_entry_path(directory: &Path, nonce: [u8; 16], expiry_ms: u64) -> PathBuf {
    directory.join(format!("{}.{expiry_ms}{ENTRY_SUFFIX}", hex::encode(nonce)))
}

fn parse_replay_entry_name(name: &str) -> Result<([u8; 16], u64), BackendError> {
    let body = name
        .strip_suffix(ENTRY_SUFFIX)
        .ok_or_else(|| BackendError::State(format!("unknown bootstrap replay entry {name:?}")))?;
    let (nonce_hex, expiry) = body
        .rsplit_once('.')
        .ok_or_else(|| BackendError::State(format!("malformed bootstrap replay entry {name:?}")))?;
    if nonce_hex.len() != 32
        || !nonce_hex
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(BackendError::State(format!(
            "malformed bootstrap replay nonce in {name:?}"
        )));
    }
    let nonce: [u8; 16] = hex::decode(nonce_hex)
        .map_err(|error| BackendError::State(format!("invalid replay nonce: {error}")))?
        .try_into()
        .map_err(|_| BackendError::State("invalid bootstrap replay nonce length".to_owned()))?;
    let expires_at_ms = expiry.parse::<u64>().map_err(|_| {
        BackendError::State(format!("malformed bootstrap replay expiry in {name:?}"))
    })?;
    if expiry != expires_at_ms.to_string() {
        return Err(BackendError::State(format!(
            "non-canonical bootstrap replay expiry in {name:?}"
        )));
    }
    Ok((nonce, expires_at_ms))
}

fn check_replay_entry(path: &Path) -> Result<(), BackendError> {
    let metadata = fs::symlink_metadata(path)?;
    validate_replay_entry_metadata(&metadata, "bootstrap replay entry")?;
    if metadata.len() != 0 {
        return Err(BackendError::State(format!(
            "bootstrap replay entry {} must be empty",
            path.display()
        )));
    }
    Ok(())
}

fn remove_replay_entry(path: &Path) -> Result<(), BackendError> {
    check_replay_entry(path)?;
    fs::remove_file(path)?;
    Ok(())
}

pub(crate) fn sync_replay_directory(directory: &Path) -> Result<(), BackendError> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_DIRECTORY)
        .open(directory)?;
    file.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TestDirectory;
    use std::{os::unix::fs::PermissionsExt as _, time::Duration};

    const NOW: u64 = 1_000_000;

    fn open(parent: &TestDirectory, wall_clock_ms: u64) -> DurableBootstrapReplay {
        DurableBootstrapReplay::open(&parent.path().join("replay"), wall_clock_ms)
            .expect("open replay state")
    }
    fn refusal(result: Result<(), BackendError>) -> String {
        result.expect_err("must be refused").to_string()
    }
    #[test]
    fn unix_clock_conversion_fails_closed_before_epoch() {
        let error = unix_time_ms_at(UNIX_EPOCH - Duration::from_millis(1))
            .expect_err("pre-epoch clocks must not panic or authenticate frames");
        assert!(error.to_string().contains("before the Unix epoch"));
        assert_eq!(
            unix_time_ms_at(UNIX_EPOCH + Duration::from_millis(42)).expect("valid clock"),
            42
        );
    }
    #[test]
    fn out_of_order_clock_samples_do_not_disable_admission() {
        let parent = TestDirectory::new("replay-order");
        let mut replay = open(&parent, NOW);
        replay
            .admit([1; 16], NOW, NOW + 1)
            .expect("later sample first");
        replay
            .admit([2; 16], NOW, NOW)
            .expect("earlier sample second");
        assert!(refusal(replay.admit([2; 16], NOW, NOW)).contains("replayed"));
        replay
            .admit([3; 16], NOW, NOW + 2)
            .expect("service continues");
    }
    #[test]
    fn clock_rollback_neither_reopens_the_replay_window_nor_latches() {
        let parent = TestDirectory::new("replay-rollback");
        let mut replay = open(&parent, NOW);
        // A frame from the future edge stays fresh for the whole retention.
        let edge = NOW + VPN_BACKEND_BOOTSTRAP_MAX_SKEW_MS;
        replay.admit([1; 16], edge, NOW).expect("future edge");
        let day = 86_400_000;
        assert!(refusal(replay.admit([1; 16], edge, NOW - day / 100)).contains("replayed"));
        // Frames stamped by the rolled-back clock are stale, but only until it recovers.
        assert!(refusal(replay.admit([2; 16], NOW - day / 100, NOW - day / 100)).contains("stale"));
        replay
            .admit([3; 16], NOW + 5, NOW + 5)
            .expect("recovered clock");
        drop(replay);

        let mut reopened = open(&parent, NOW - day / 100);
        assert!(refusal(reopened.admit([1; 16], edge, NOW - day / 100)).contains("replayed"));
        reopened
            .admit([4; 16], NOW + 6, NOW + 6)
            .expect("recovered clock");
    }
    #[test]
    fn nonce_survives_restart() {
        let parent = TestDirectory::new("replay-restart");
        open(&parent, NOW)
            .admit([1; 16], NOW, NOW)
            .expect("durably admit nonce");
        assert!(refusal(open(&parent, NOW + 1).admit([1; 16], NOW, NOW + 1)).contains("replayed"));
    }
    #[test]
    fn nonce_is_forgotten_only_after_both_skew_edges() {
        let parent = TestDirectory::new("replay-expiry");
        let edge = NOW + VPN_BACKEND_BOOTSTRAP_MAX_SKEW_MS;
        open(&parent, NOW)
            .admit([1; 16], edge, NOW)
            .expect("future edge");
        let last = NOW + NONCE_RETENTION_MS;
        assert!(refusal(open(&parent, last).admit([1; 16], edge, last)).contains("replayed"));
        assert!(refusal(open(&parent, last + 1).admit([1; 16], edge, last + 1)).contains("stale"));
        open(&parent, last + 1)
            .admit([1; 16], last + 1, last + 1)
            .expect("the nonce may serve a new frame");
    }
    #[test]
    fn full_nonce_cache_refuses_and_recovers_after_expiry() {
        let parent = TestDirectory::new("replay-capacity");
        let mut replay = open(&parent, NOW);
        let expires_at_ms = NOW + NONCE_RETENTION_MS;
        for index in 0..NONCE_CAPACITY_V1 as u128 {
            replay.nonces.insert(index.to_be_bytes());
        }
        assert!(refusal(replay.admit([0xFF; 16], NOW, NOW)).contains("capacity"));
        // One tracked entry expires and frees one slot.
        let oldest = 0u128.to_be_bytes();
        File::create(replay_entry_path(&replay.directory, oldest, expires_at_ms))
            .expect("entry file")
            .set_permissions(fs::Permissions::from_mode(0o600))
            .expect("entry mode");
        replay.expiries.push_back((expires_at_ms, oldest));
        let later = expires_at_ms + 1;
        replay
            .admit([0xFF; 16], later, later)
            .expect("expired slot is reused");
    }
    #[test]
    fn failed_write_disables_admission() {
        let parent = TestDirectory::new("replay-io");
        let mut replay = open(&parent, NOW);
        fs::remove_dir_all(parent.path().join("replay")).expect("lose the directory");
        assert!(matches!(
            replay.admit([1; 16], NOW, NOW),
            Err(BackendError::Io(_))
        ));
        assert!(refusal(replay.admit([2; 16], NOW, NOW)).contains("previously failed"));
    }
    #[test]
    fn replay_directory_is_exclusive_and_ignores_the_forwarding_record() {
        let parent = TestDirectory::new("replay-lock");
        let first = open(&parent, NOW);
        fs::write(first.directory().join(HOST_FORWARDING_FILE), b"record").expect("record");
        assert!(DurableBootstrapReplay::open(&parent.path().join("replay"), NOW).is_err());
        drop(first);
        open(&parent, NOW);
    }
    #[test]
    fn bootstrap_replay_directory_rejects_symlinks_and_permissive_custody() {
        use std::os::unix::fs::symlink;

        let parent = TestDirectory::new("durable-replay-custody");
        let target = parent.path().join("target");
        fs::create_dir(&target).expect("create target");
        fs::set_permissions(&target, fs::Permissions::from_mode(0o700)).expect("protect target");
        let link = parent.path().join("link");
        symlink(&target, &link).expect("create replay directory symlink");
        assert!(prepare_private_replay_directory(&link).is_err());

        let permissive = parent.path().join("permissive");
        fs::create_dir(&permissive).expect("create permissive directory");
        fs::set_permissions(&permissive, fs::Permissions::from_mode(0o750))
            .expect("set permissive mode");
        assert!(prepare_private_replay_directory(&permissive).is_err());
    }
}
