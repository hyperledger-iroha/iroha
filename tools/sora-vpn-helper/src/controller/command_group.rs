//! Kernel group (cgroup v2) for the commands of the controller.
//!
//! The controller can be killed while a command changes the network, and a command can start other
//! processes. The group has all of them, so the next action can end them before it goes on.

use std::{
    fs, io,
    io::Write as _,
    os::unix::fs::DirBuilderExt as _,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

use crate::controller::{error::ControllerError, files::check_directory};

#[cfg(target_os = "linux")]
const ROOT: &str = "/sys/fs/cgroup";
#[cfg(target_os = "linux")]
const NAME: &str = "sora-vpn-controller.system-command-v1";
/// Time that the kernel has to remove killed processes.
const KILL_TIMEOUT: Duration = Duration::from_secs(5);
const POLL_INTERVAL: Duration = Duration::from_millis(5);

pub(crate) struct CommandGroup {
    path: PathBuf,
}

impl CommandGroup {
    /// Open the group of this host. The first command creates it.
    #[cfg(target_os = "linux")]
    pub(crate) fn open() -> Result<Self, ControllerError> {
        use nix::sys::statfs::{CGROUP2_SUPER_MAGIC, statfs};

        if statfs(ROOT)?.filesystem_type() != CGROUP2_SUPER_MAGIC {
            return crate::controller::error::refused(format!(
                "the VPN needs control groups of version 2 at {ROOT}"
            ));
        }
        let group = Self::at(&Path::new(ROOT).join(NAME))?;
        if !group.path.join("cgroup.kill").try_exists()? {
            return crate::controller::error::refused("the VPN needs Linux 5.14 or newer");
        }
        Ok(group)
    }

    fn at(path: &Path) -> Result<Self, ControllerError> {
        match fs::DirBuilder::new().mode(0o700).create(path) {
            Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error.into()),
            _ => {}
        }
        check_directory(path)?;
        Ok(Self {
            path: path.to_owned(),
        })
    }

    /// File that puts the process which writes `0` to it into the group.
    pub(crate) fn membership(&self) -> io::Result<fs::File> {
        self.control("cgroup.procs")
    }

    /// Kill everything in the group and wait until nothing is left.
    pub(crate) fn end_all(&self) -> Result<(), ControllerError> {
        self.end_all_within(KILL_TIMEOUT).map_err(|error| {
            ControllerError::CommandCustody(format!("{}: {error}", self.path.display()))
        })
    }

    fn end_all_within(&self, time: Duration) -> io::Result<()> {
        if !self.is_populated()? {
            return Ok(());
        }
        self.control("cgroup.kill")?.write_all(b"1")?;
        let deadline = Instant::now() + time;
        while self.is_populated()? {
            if Instant::now() >= deadline {
                return Err(io::Error::other("a command cannot be killed"));
            }
            thread::sleep(POLL_INTERVAL);
        }
        Ok(())
    }

    fn is_populated(&self) -> io::Result<bool> {
        let events = fs::read_to_string(self.path.join("cgroup.events"))?;
        let mut values = events
            .lines()
            .filter_map(|line| line.strip_prefix("populated "));
        match (values.next(), values.next()) {
            (Some("0"), None) => Ok(false),
            (Some("1"), None) => Ok(true),
            _ => Err(io::Error::other("the kernel does not say what still runs")),
        }
    }

    fn control(&self, name: &str) -> io::Result<fs::File> {
        fs::OpenOptions::new()
            .write(true)
            .open(self.path.join(name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::controller::test_dir::TestDir;

    /// Directory with the files of a group.
    fn group(dir: &TestDir, events: &str) -> CommandGroup {
        let group = CommandGroup::at(&dir.path().join("group")).expect("group");
        for (name, content) in [
            ("cgroup.events", events),
            ("cgroup.kill", ""),
            ("cgroup.procs", ""),
        ] {
            fs::write(group.path.join(name), content).expect("file");
        }
        group
    }

    #[test]
    fn a_group_can_be_opened_again() {
        let dir = TestDir::new();
        let path = dir.path().join("group");
        for _ in 0..2 {
            assert_eq!(CommandGroup::at(&path).expect("group").path, path);
        }
        assert!(CommandGroup::at(&path.join("missing/group")).is_err());
    }

    #[test]
    fn an_empty_group_is_left_alone() {
        let dir = TestDir::new();
        let group = group(&dir, "populated 0\nfrozen 0\n");
        group.end_all().expect("empty");
        let kill = fs::read_to_string(group.path.join("cgroup.kill")).expect("file");
        assert_eq!(kill, "");
    }

    #[test]
    fn killing_waits_until_nothing_is_left() {
        let dir = TestDir::new();
        let group = group(&dir, "populated 1\nfrozen 0\n");
        let error = group
            .end_all_within(Duration::from_millis(20))
            .expect_err("still populated");
        assert!(error.to_string().contains("cannot be killed"), "{error}");

        fs::write(group.path.join("cgroup.kill"), "").expect("file");
        thread::scope(|scope| {
            scope.spawn(|| {
                while fs::read_to_string(group.path.join("cgroup.kill")).expect("file") != "1" {
                    thread::yield_now();
                }
                // Replacing the file is one step, like an answer of the kernel.
                let new = group.path.join("new");
                fs::write(&new, "populated 0\nfrozen 0\n").expect("file");
                fs::rename(new, group.path.join("cgroup.events")).expect("replace");
            });
            group.end_all_within(Duration::from_secs(20)).expect("end");
        });
    }

    #[test]
    fn an_unclear_answer_does_not_count_as_empty() {
        for events in [
            "",
            "frozen 0\n",
            "populated 2\n",
            "populated 0\npopulated 1\n",
        ] {
            let dir = TestDir::new();
            let error = group(&dir, events).end_all().expect_err(events);
            assert!(matches!(error, ControllerError::CommandCustody(_)));
        }
    }
}
