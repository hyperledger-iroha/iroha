//! A validator guest under one private directory, for tests that run the real host actions.
//!
//! While a [`SimulatedGuest`] is active on a test's thread, the fixed guest paths resolve below
//! its directory, the test user stands for root, and `systemctl` and `systemd-run` act on the
//! service manager in this module. Nothing here starts a process or reaches another host, and
//! every other test and every release build keeps the real paths, owners and programs.

use super::*;
use std::{cell::RefCell, rc::Rc};

/// File that stands for the ledger in a validator's state root.
pub(super) const LEDGER: &str = "storage/ledger";

thread_local! {
    static ACTIVE: RefCell<Option<Rc<Guest>>> = const { RefCell::new(None) };
}

fn active() -> Option<Rc<Guest>> {
    ACTIVE.with(|guest| guest.borrow().clone())
}

pub(super) fn is_active() -> bool {
    active().is_some()
}

/// `id` as a root process on the guest reads it, for a file that `uid` owns.
pub(in super::super) fn custody_id(uid: u32, id: u32) -> u32 {
    if is_active() && uid == rustix::process::geteuid().as_raw() {
        0
    } else {
        id
    }
}

/// Fixed guest `path` inside the active guest.
pub(super) fn path(path: &str) -> Option<PathBuf> {
    active().map(|guest| guest.path(path))
}

/// Answer one fixed host command from the active guest's service manager.
pub(super) fn run(program: &str, args: &[&str]) -> Option<Result<Vec<u8>>> {
    active().map(|guest| guest.run(program, args))
}

/// Process census of the active guest: no daemon may still use the target's directories.
pub(super) fn require_no_process(target: &HostTarget) -> Option<Result<()>> {
    active().map(|guest| {
        let occupied = guest
            .manager
            .borrow()
            .services
            .values()
            .filter_map(|service| service.daemon.as_ref())
            .any(|daemon| daemon.executable.starts_with(target.service_root()));
        if occupied {
            return Err(eyre!("a simulated daemon still uses the stopped target"));
        }
        Ok(())
    })
}

/// File metadata as a root process on the active guest reads it.
///
/// The host actions use this trait in unit tests and `std::os::unix::fs::MetadataExt` in every
/// other build. Only the owner differs, and only while a guest is active.
pub(super) trait GuestMetadataExt {
    fn dev(&self) -> u64;
    fn ino(&self) -> u64;
    fn mode(&self) -> u32;
    fn nlink(&self) -> u64;
    fn uid(&self) -> u32;
    fn gid(&self) -> u32;
    fn mtime(&self) -> i64;
    fn mtime_nsec(&self) -> i64;
    #[cfg(target_os = "linux")]
    fn ctime(&self) -> i64;
    #[cfg(target_os = "linux")]
    fn ctime_nsec(&self) -> i64;
}

impl GuestMetadataExt for fs::Metadata {
    fn dev(&self) -> u64 {
        std::os::unix::fs::MetadataExt::dev(self)
    }

    fn ino(&self) -> u64 {
        std::os::unix::fs::MetadataExt::ino(self)
    }

    fn mode(&self) -> u32 {
        std::os::unix::fs::MetadataExt::mode(self)
    }

    fn nlink(&self) -> u64 {
        std::os::unix::fs::MetadataExt::nlink(self)
    }

    fn uid(&self) -> u32 {
        let uid = std::os::unix::fs::MetadataExt::uid(self);
        custody_id(uid, uid)
    }

    fn gid(&self) -> u32 {
        custody_id(
            std::os::unix::fs::MetadataExt::uid(self),
            std::os::unix::fs::MetadataExt::gid(self),
        )
    }

    fn mtime(&self) -> i64 {
        std::os::unix::fs::MetadataExt::mtime(self)
    }

    fn mtime_nsec(&self) -> i64 {
        std::os::unix::fs::MetadataExt::mtime_nsec(self)
    }

    #[cfg(target_os = "linux")]
    fn ctime(&self) -> i64 {
        std::os::unix::fs::MetadataExt::ctime(self)
    }

    #[cfg(target_os = "linux")]
    fn ctime_nsec(&self) -> i64 {
        std::os::unix::fs::MetadataExt::ctime_nsec(self)
    }
}

/// Keeps one guest active on this thread.
pub(super) struct SimulatedGuest {
    guest: Rc<Guest>,
}

impl SimulatedGuest {
    pub(super) fn activate(root: &Path) -> Result<Self> {
        ensure!(!is_active(), "this thread already runs a simulated guest");
        let guest = Rc::new(Guest {
            root: root.to_path_buf(),
            manager: RefCell::default(),
        });
        for directory in [
            "/etc/systemd/system",
            "/proc/sys/kernel/random",
            "/data/taira-kusd/srv/taira",
            "/data/taira-kusd/var/lib/taira",
        ] {
            fs::create_dir_all(guest.path(directory))?;
        }
        fs::write(
            guest.path("/proc/sys/kernel/random/boot_id"),
            "01234567-89ab-cdef-0123-456789abcdef\n",
        )?;
        ACTIVE.with(|active| *active.borrow_mut() = Some(Rc::clone(&guest)));
        Ok(Self { guest })
    }

    pub(super) fn path(&self, path: &str) -> PathBuf {
        self.guest.path(path)
    }

    /// Load a unit that was published before the test begins and start it on `state`.
    pub(super) fn boot(&self, unit: &str, state: &Path) -> Result<()> {
        let mut manager = self.guest.manager.borrow_mut();
        manager.services.insert(
            unit.to_owned(),
            Service {
                fragment: fs::read(self.guest.fragment(unit))?,
                state: state.to_path_buf(),
                daemon: None,
            },
        );
        self.guest.start(&mut manager, unit)
    }

    /// The daemon that `unit` runs now.
    pub(super) fn daemon(&self, unit: &str) -> Option<Daemon> {
        self.guest
            .manager
            .borrow()
            .services
            .get(unit)
            .and_then(|service| service.daemon.clone())
    }
}

impl Drop for SimulatedGuest {
    fn drop(&mut self) {
        ACTIVE.with(|active| *active.borrow_mut() = None);
    }
}

/// What a started daemon opened.
#[derive(Clone, Debug)]
pub(super) struct Daemon {
    pid: u32,
    pub(super) executable: PathBuf,
    pub(super) state: (u64, u64),
    pub(super) ledger: Vec<u8>,
}

struct Service {
    /// Unit bytes that the manager last loaded.
    fragment: Vec<u8>,
    state: PathBuf,
    daemon: Option<Daemon>,
}

#[derive(Default)]
struct Manager {
    services: BTreeMap<String, Service>,
    /// Finished transient units and the exact command that each one ran.
    operations: BTreeMap<String, String>,
    last_pid: u32,
}

struct Guest {
    root: PathBuf,
    manager: RefCell<Manager>,
}

impl Guest {
    fn path(&self, path: &str) -> PathBuf {
        self.root.join(path.trim_start_matches('/'))
    }

    fn fragment(&self, unit: &str) -> PathBuf {
        self.path("/etc/systemd/system").join(unit)
    }

    fn run(&self, program: &str, args: &[&str]) -> Result<Vec<u8>> {
        match (program, args) {
            ("/usr/bin/uname", ["-s"]) => Ok(b"Linux\n".to_vec()),
            ("/usr/bin/uname", ["-m"]) => Ok(b"x86_64\n".to_vec()),
            (SYSTEMCTL, ["show", options @ .., unit]) => self.show(options, unit),
            (
                SYSTEMD_RUN,
                [
                    operation,
                    "--property=Type=oneshot",
                    "--property=RemainAfterExit=yes",
                    "--no-block",
                    "--",
                    SYSTEMCTL,
                    command @ ..,
                ],
            ) => {
                let operation = operation
                    .strip_prefix("--unit=")
                    .ok_or_else(|| eyre!("simulated operation has no unit name"))?;
                self.operate(operation, command)
            }
            _ => Err(eyre!(
                "unexpected simulated host command {program} {args:?}"
            )),
        }
    }

    fn operate(&self, operation: &str, command: &[&str]) -> Result<Vec<u8>> {
        let mut manager = self.manager.borrow_mut();
        ensure!(
            !manager.operations.contains_key(operation),
            "simulated operation {operation} was submitted twice"
        );
        match command {
            ["stop", unit] => self.stop(&mut manager, unit)?,
            ["start", unit] => self.start(&mut manager, unit)?,
            ["daemon-reload"] => {
                for (unit, service) in &mut manager.services {
                    service.fragment = fs::read(self.fragment(unit))?;
                }
            }
            _ => return Err(eyre!("unexpected simulated manager command {command:?}")),
        }
        manager
            .operations
            .insert(operation.to_owned(), command.join(" "));
        Ok(Vec::new())
    }

    fn stop(&self, manager: &mut Manager, unit: &str) -> Result<()> {
        let service = manager
            .services
            .get_mut(unit)
            .ok_or_else(|| eyre!("simulated unit {unit} does not exist"))?;
        if let Some(daemon) = service.daemon.take() {
            fs::remove_dir_all(self.path("/proc").join(daemon.pid.to_string()))?;
        }
        Ok(())
    }

    /// Run the daemon that the loaded unit names, as its validator would start: it opens the
    /// ledger that its state root holds at this moment and fails without one.
    fn start(&self, manager: &mut Manager, unit: &str) -> Result<()> {
        manager.last_pid += 1;
        let pid = 1000 + manager.last_pid;
        let service = manager
            .services
            .get_mut(unit)
            .ok_or_else(|| eyre!("simulated unit {unit} does not exist"))?;
        if service.daemon.is_some() {
            return Ok(());
        }
        let command = std::str::from_utf8(&service.fragment)?
            .lines()
            .find_map(|line| line.strip_prefix("ExecStart="))
            .ok_or_else(|| eyre!("simulated unit {unit} has no command"))?
            .split(' ')
            .collect::<Vec<_>>();
        let executable = fs::canonicalize(command[0])?;
        let ledger = fs::read(service.state.join(LEDGER))
            .wrap_err_with(|| format!("simulated daemon of {unit} found no ledger"))?;
        let process = self.path("/proc").join(pid.to_string());
        fs::create_dir(&process)?;
        symlink(&executable, process.join("exe"))?;
        fs::write(process.join("cmdline"), command.join("\0") + "\0")?;
        let state = fs::symlink_metadata(&service.state)?;
        service.daemon = Some(Daemon {
            pid,
            executable,
            state: (state.dev(), state.ino()),
            ledger,
        });
        Ok(())
    }

    fn show(&self, options: &[&str], unit: &str) -> Result<Vec<u8>> {
        let manager = self.manager.borrow();
        let mut output = String::new();
        for name in options
            .iter()
            .filter_map(|option| option.strip_prefix("--property="))
        {
            let value = if let Some(service) = manager.services.get(unit) {
                self.service_property(unit, service, name)?
            } else if name == "ExecStart" && !manager.operations.contains_key(unit) {
                continue; // systemd prints no such line for a unit that does not exist.
            } else {
                operation_property(manager.operations.get(unit), name)?
            };
            if !options.contains(&"--value") {
                output.push_str(name);
                output.push('=');
            }
            output.push_str(&value);
            output.push('\n');
        }
        Ok(output.into_bytes())
    }

    fn service_property(&self, unit: &str, service: &Service, name: &str) -> Result<String> {
        let running = service.daemon.as_ref();
        Ok(match name {
            "ActiveState" => if running.is_some() {
                "active"
            } else {
                "inactive"
            }
            .to_owned(),
            "SubState" => if running.is_some() { "running" } else { "dead" }.to_owned(),
            "MainPID" => running.map_or(0, |daemon| daemon.pid).to_string(),
            "ControlPID" => "0".to_owned(),
            "ControlGroup" | "DropInPaths" | "Job" => String::new(),
            "FragmentPath" => self.fragment(unit).display().to_string(),
            "NeedDaemonReload" => if fs::read(self.fragment(unit))? == service.fragment {
                "no"
            } else {
                "yes"
            }
            .to_owned(),
            _ => return Err(eyre!("unexpected simulated unit property {name}")),
        })
    }
}

fn operation_property(command: Option<&String>, name: &str) -> Result<String> {
    Ok(match (name, command) {
        ("LoadState", None) => "not-found".to_owned(),
        ("ActiveState", None) => "inactive".to_owned(),
        ("SubState", None) => "dead".to_owned(),
        ("ExecMainCode" | "ExecMainStatus", None) | ("ExecMainStatus", Some(_)) => "0".to_owned(),
        ("InvocationID", None) | ("Job", _) => String::new(),
        ("Result", _) => "success".to_owned(),
        ("LoadState", Some(_)) => "loaded".to_owned(),
        ("ActiveState", Some(_)) => "active".to_owned(),
        ("SubState", Some(_)) => "exited".to_owned(),
        ("ExecMainCode", Some(_)) => "1".to_owned(),
        ("InvocationID", Some(_)) => "0123456789abcdef0123456789abcdef".to_owned(),
        ("ExecStart", Some(command)) => format!(
            "{{ path={SYSTEMCTL} ; argv[]={SYSTEMCTL} {command} ; ignore_errors=no ; code=exited ; status=0 }}"
        ),
        _ => return Err(eyre!("unexpected simulated operation property {name}")),
    })
}
