//! Canonical owner slots, their exclusive lock and their process census.

use std::{
    fs::{self, File, OpenOptions},
    os::unix::fs::{MetadataExt as _, OpenOptionsExt as _},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use eyre::{Result, WrapErr as _, bail, eyre};
use iroha_config::parameters::defaults::soracloud_runtime::{
    INROU_PORTABLE_VM_ID_BASE, INROU_PORTABLE_VM_ID_SLOT_COUNT, inrou_portable_vm_identity_slot,
};

use crate::{custody, require_time};

/// Pause between two censuses while a killed process still ends.
const PROCESS_POLL: Duration = Duration::from_millis(50);

/// One of the four canonical Inrou identities that may own workers on a host.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct OwnerSlot(u32);

impl OwnerSlot {
    /// Select a slot by its zero-based index.
    ///
    /// # Errors
    ///
    /// Fails when `index` is outside the canonical reservation.
    pub fn new(index: usize) -> Result<Self> {
        u32::try_from(index)
            .ok()
            .filter(|index| *index < INROU_PORTABLE_VM_ID_SLOT_COUNT)
            .map(Self)
            .ok_or_else(|| eyre!("Inrou owner slot {index} is outside the canonical range"))
    }

    /// Select the slot that owns one exact worker uid and primary gid.
    ///
    /// # Errors
    ///
    /// Fails unless both ids are the same canonical identity.
    pub fn from_identity(uid: u32, gid: u32) -> Result<Self> {
        inrou_portable_vm_identity_slot(uid, gid)
            .map(Self)
            .ok_or_else(|| {
                eyre!("Inrou owner requires one equal canonical uid/gid slot pair, not {uid}/{gid}")
            })
    }

    /// Read the owner from a canonical `worker-<slot>-<64 lowercase hex>` cgroup name.
    ///
    /// # Errors
    ///
    /// Fails for every other spelling, including one that only pads or signs the slot.
    pub fn from_worker_name(name: &str) -> Result<Self> {
        name.strip_prefix("worker-")
            .and_then(|rest| rest.split_once('-'))
            .filter(|(slot, digest)| {
                slot.len() == 1
                    && digest.len() == 64
                    && digest
                        .bytes()
                        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            })
            .and_then(|(slot, _)| slot.parse::<usize>().ok())
            .and_then(|index| Self::new(index).ok())
            .ok_or_else(|| eyre!("`{name}` is not a canonical Inrou worker cgroup name"))
    }

    /// Zero-based slot index.
    #[must_use]
    pub const fn index(self) -> u32 {
        self.0
    }

    /// Dedicated worker uid, which is also its primary gid.
    #[must_use]
    pub const fn identity(self) -> u32 {
        INROU_PORTABLE_VM_ID_BASE + self.0
    }

    /// Advisory lock held by the supervisor for as long as it may own a worker.
    #[must_use]
    pub fn lock_path(self) -> PathBuf {
        PathBuf::from(format!("/run/iroha-inrou-firewall-v1-slot-{}.lock", self.0))
    }

    /// Require that no process on this host uses the slot's uid or gid.
    ///
    /// The shared KVM group is not evidence of ownership and is not checked.
    ///
    /// # Errors
    ///
    /// Fails when such a process exists or when any process cannot be classified.
    pub fn require_no_process(self, deadline: Instant) -> Result<()> {
        require_identity_absent_in(Path::new("/proc"), self.identity(), deadline)
    }

    /// Wait until no process on this host uses the slot's uid or gid.
    ///
    /// Use this after a kill. A killed process keeps its entry until its parent has reaped it.
    ///
    /// # Errors
    ///
    /// Fails with the last finding when such a process, or one that cannot be classified, is
    /// still there at `deadline`.
    pub fn wait_for_no_process(self, deadline: Instant) -> Result<()> {
        await_identity_absent_in(Path::new("/proc"), self.identity(), deadline)
    }
}

/// Exclusive proof that no other live supervisor owns one slot.
///
/// The kernel releases the lock when its holder exits, so a supervisor that was killed never
/// keeps its successor out.
#[derive(Debug)]
pub struct OwnerSlotLock {
    slot: OwnerSlot,
    _file: File,
}

impl OwnerSlotLock {
    /// Take the slot's lock without waiting, creating its file when `create` is set.
    ///
    /// # Errors
    ///
    /// Fails when another supervisor holds the slot or when the lock file is not one direct,
    /// root-owned and owner-private regular file.
    pub fn acquire(slot: OwnerSlot, create: bool) -> Result<Self> {
        let path = slot.lock_path();
        custody::require_root_ancestors(&path, "Inrou owner lock")?;
        Self::acquire_at(slot, &path, 0, create)
    }

    pub(crate) fn acquire_at(
        slot: OwnerSlot,
        path: &Path,
        owner: u32,
        create: bool,
    ) -> Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(create)
            .mode(0o600)
            .custom_flags(
                (rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::CLOEXEC)
                    .bits()
                    .cast_signed(),
            )
            .open(path)
            .wrap_err_with(|| format!("open Inrou owner lock {}", path.display()))?;
        let opened = file.metadata()?;
        let named = fs::symlink_metadata(path)?;
        if !opened.is_file()
            || opened.nlink() != 1
            || opened.uid() != owner
            || (owner == 0 && opened.gid() != 0)
            || opened.mode() & 0o7777 != 0o600
            || named.file_type().is_symlink()
            || (opened.dev(), opened.ino()) != (named.dev(), named.ino())
        {
            bail!(
                "Inrou owner lock {} must be one direct root-owned, owner-private regular file",
                path.display()
            );
        }
        rustix::fs::flock(&file, rustix::fs::FlockOperation::NonBlockingLockExclusive)
            .wrap_err_with(|| {
                format!(
                    "acquire Inrou owner slot {}; another supervisor for that canonical identity is still running",
                    slot.index()
                )
            })?;
        Ok(Self { slot, _file: file })
    }

    /// Slot protected by this lock.
    #[must_use]
    pub const fn slot(&self) -> OwnerSlot {
        self.slot
    }
}

fn await_identity_absent_in(root: &Path, identity: u32, deadline: Instant) -> Result<()> {
    let mut found = None;
    loop {
        match require_identity_absent_in(root, identity, deadline) {
            Ok(()) => return Ok(()),
            Err(error) if Instant::now() < deadline => found = Some(error),
            // The deadline may have ended this census. What the one before it found says more.
            Err(error) => return Err(found.unwrap_or(error)),
        }
        std::thread::sleep(PROCESS_POLL);
    }
}

pub(crate) fn require_identity_absent_in(
    root: &Path,
    identity: u32,
    deadline: Instant,
) -> Result<()> {
    for entry in fs::read_dir(root).wrap_err("enumerate processes for the Inrou owner census")? {
        require_time(deadline)?;
        let entry = entry?;
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
        else {
            continue;
        };
        let status = custody::open_directory(&entry.path())
            .and_then(|process| custody::read_text_at(&process, "status"));
        match status {
            Ok(status) => {
                if status_uses_identity(&status, identity)
                    .wrap_err_with(|| format!("classify process {pid}"))?
                {
                    bail!(
                        "dedicated Inrou identity {identity} is already active in process {pid}; it must be locked and exclusive to one worker"
                    );
                }
            }
            Err(error) if process_is_gone(&error) => {}
            Err(error) => {
                return Err(error).wrap_err_with(|| format!("inspect process {pid}"));
            }
        }
    }
    Ok(())
}

/// Whether a procfs error means that the process exited during the census.
///
/// Opening a vanished entry reports `ENOENT`, while reading one that was already open reports
/// `ESRCH`. Treating the second as a failure would make an unrelated exiting process look like a
/// custody violation on a busy host.
fn process_is_gone(error: &std::io::Error) -> bool {
    [rustix::io::Errno::NOENT, rustix::io::Errno::SRCH]
        .iter()
        .any(|gone| error.raw_os_error() == Some(gone.raw_os_error()))
}

fn status_uses_identity(status: &str, identity: u32) -> Result<bool> {
    let mut used = false;
    for (field, exact) in [("Uid:", Some(4)), ("Gid:", Some(4)), ("Groups:", None)] {
        let mut lines = status.lines().filter_map(|line| line.strip_prefix(field));
        let (Some(line), None) = (lines.next(), lines.next()) else {
            bail!("process identity evidence omits or repeats `{field}`");
        };
        let values = line
            .split_ascii_whitespace()
            .map(str::parse::<u32>)
            .collect::<std::result::Result<Vec<_>, _>>()?;
        if exact.is_some_and(|exact| values.len() != exact) {
            bail!("process identity evidence has a malformed `{field}`");
        }
        used |= values.contains(&identity);
    }
    Ok(used)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    fn soon() -> Instant {
        Instant::now() + Duration::from_secs(30)
    }

    #[test]
    fn slots_are_the_four_canonical_identities() -> Result<()> {
        for index in 0..4 {
            let slot = OwnerSlot::new(index)?;
            let identity = 70_000 + u32::try_from(index)?;
            assert_eq!(slot.identity(), identity);
            assert_eq!(OwnerSlot::from_identity(identity, identity)?, slot);
            assert!(OwnerSlot::from_identity(identity, identity ^ 1).is_err());
            assert_eq!(
                slot.lock_path(),
                Path::new(&format!("/run/iroha-inrou-firewall-v1-slot-{index}.lock"))
            );
        }
        assert!(OwnerSlot::new(4).is_err());
        for outside in [0, 69_999, 70_004, u32::MAX] {
            assert!(OwnerSlot::from_identity(outside, outside).is_err());
        }
        Ok(())
    }

    #[test]
    fn worker_names_have_one_spelling_per_owner() -> Result<()> {
        let digest = "0f".repeat(32);
        for index in 0..4 {
            assert_eq!(
                OwnerSlot::from_worker_name(&format!("worker-{index}-{digest}"))?,
                OwnerSlot::new(index)?
            );
        }
        for name in [
            format!("worker-{digest}"),
            format!("worker-4-{digest}"),
            format!("worker-01-{digest}"),
            format!("worker--1-{digest}"),
            format!("worker-+-{digest}"),
            format!("worker-1-{}", digest.to_uppercase()),
            format!("worker-1-{digest}0"),
            "worker-1-short".to_owned(),
            "foreign".to_owned(),
        ] {
            assert!(OwnerSlot::from_worker_name(&name).is_err(), "{name}");
        }
        Ok(())
    }

    #[test]
    fn lock_is_exclusive_until_its_holder_is_gone() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("slot.lock");
        let uid = rustix::process::geteuid().as_raw();
        let slot = OwnerSlot::new(2)?;
        assert!(OwnerSlotLock::acquire_at(slot, &path, uid, false).is_err());
        let held = OwnerSlotLock::acquire_at(slot, &path, uid, true)?;
        assert_eq!(held.slot(), slot);
        let refused = OwnerSlotLock::acquire_at(slot, &path, uid, true).unwrap_err();
        assert!(refused.to_string().contains("still running"), "{refused}");
        drop(held);
        OwnerSlotLock::acquire_at(slot, &path, uid, false)?;
        Ok(())
    }

    #[test]
    fn lock_rejects_shared_linked_or_foreign_files() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("slot.lock");
        let uid = rustix::process::geteuid().as_raw();
        let slot = OwnerSlot::new(0)?;
        drop(OwnerSlotLock::acquire_at(slot, &path, uid, true)?);
        assert!(OwnerSlotLock::acquire_at(slot, &path, uid ^ 1, true).is_err());
        fs::hard_link(&path, directory.path().join("alias"))?;
        assert!(OwnerSlotLock::acquire_at(slot, &path, uid, true).is_err());
        fs::remove_file(&path)?;
        symlink("alias", &path)?;
        assert!(OwnerSlotLock::acquire_at(slot, &path, uid, true).is_err());
        Ok(())
    }

    #[test]
    fn census_finds_the_identity_in_every_credential_field() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let process = directory.path().join("123");
        fs::create_dir(&process)?;
        fs::create_dir(directory.path().join("self"))?;
        let status = process.join("status");
        for used in [
            "Uid:\t0 70002 0 0\nGid:\t0 0 0 0\nGroups:\t\n",
            "Uid:\t0 0 0 0\nGid:\t0 0 70002 0\nGroups:\t\n",
            "Uid:\t0 0 0 0\nGid:\t0 0 0 0\nGroups:\t70002\n",
        ] {
            fs::write(&status, used)?;
            let error = require_identity_absent_in(directory.path(), 70_002, soon()).unwrap_err();
            assert!(
                error.to_string().contains("active in process 123"),
                "{error}"
            );
        }
        for malformed in [
            "Uid:\t0 0 0 0\nGid:\t0 0 0 0\n",
            "Uid:\t0 0 0\nGid:\t0 0 0 0\nGroups:\t\n",
            "Uid:\t0 0 0 0\nUid:\t0 0 0 0\nGid:\t0 0 0 0\nGroups:\t\n",
            "Uid:\tx 0 0 0\nGid:\t0 0 0 0\nGroups:\t\n",
        ] {
            fs::write(&status, malformed)?;
            assert!(require_identity_absent_in(directory.path(), 70_002, soon()).is_err());
        }
        fs::write(&status, "Uid:\t0 0 0 0\nGid:\t0 0 0 0\nGroups:\t70003\n")?;
        require_identity_absent_in(directory.path(), 70_002, soon())?;
        assert!(require_identity_absent_in(directory.path(), 70_002, Instant::now()).is_err());
        Ok(())
    }

    #[test]
    fn a_killed_process_is_awaited_until_it_is_reaped_but_not_beyond_the_deadline() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let process = directory.path().join("123");
        fs::create_dir(&process)?;
        fs::write(
            process.join("status"),
            "Uid:\t70002 70002 70002 70002\nGid:\t70002 70002 70002 70002\nGroups:\t\n",
        )?;
        let started = Instant::now();
        let deadline = started + Duration::from_millis(200);
        let error = await_identity_absent_in(directory.path(), 70_002, deadline).unwrap_err();
        assert!(Instant::now() >= deadline);
        assert!(
            error.to_string().contains("active in process 123"),
            "the refusal names the process and not the deadline: {error}"
        );
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(100));
                // Its parent reaps it: the entry disappears as a whole.
                fs::rename(&process, directory.path().join("reaped")).unwrap();
            });
            assert!(require_identity_absent_in(directory.path(), 70_002, soon()).is_err());
            await_identity_absent_in(directory.path(), 70_002, soon())
        })
    }

    #[test]
    fn census_ignores_processes_that_exit_while_it_runs() -> Result<()> {
        let directory = tempfile::tempdir()?;
        // The entry is listed, but its status is already gone.
        fs::create_dir(directory.path().join("123"))?;
        require_identity_absent_in(directory.path(), 70_002, soon())?;
        for (errno, gone) in [
            (rustix::io::Errno::NOENT, true),
            (rustix::io::Errno::SRCH, true),
            (rustix::io::Errno::ACCESS, false),
            (rustix::io::Errno::IO, false),
        ] {
            assert_eq!(process_is_gone(&errno.into()), gone, "{errno:?}");
        }
        Ok(())
    }
}
