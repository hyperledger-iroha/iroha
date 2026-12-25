//! System commands that change the host network.
//!
//! A command inherits nothing from the caller, and its time and its output are limited. All its
//! processes have ended before the next command starts.

use std::{
    fs, io,
    io::Read as _,
    os::{
        fd::OwnedFd,
        unix::{fs::MetadataExt as _, process::CommandExt as _},
    },
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};

use crate::controller::{error::ControllerError, files::check_directory, input::set_non_blocking};

const DIRECTORIES: [&str; 4] = ["/usr/sbin", "/usr/bin", "/sbin", "/bin"];
const PATH: &str = "/usr/sbin:/usr/bin:/sbin:/bin";
const TIMEOUT: Duration = Duration::from_secs(10);
/// Time for what remains to be done when the processes of a command have ended.
const END_TIMEOUT: Duration = Duration::from_secs(5);
const POLL_INTERVAL: Duration = Duration::from_millis(5);
const MAX_OUTPUT_BYTES: usize = 256 * 1024;
/// The rest of a longer message is dropped.
const MAX_ERROR_BYTES: usize = 4 * 1024;

/// All commands of the host share one kernel group, and each one ends what is left in it. A process
/// of the controller holds the lock of the store meanwhile. Tests that run commands hold this one.
#[cfg(all(test, target_os = "linux"))]
pub(crate) static COMMAND_TESTS: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Run a command to its end and return its output.
#[cfg(target_os = "linux")]
pub(crate) fn run(program: &str, arguments: &[String]) -> Result<String, ControllerError> {
    use std::io::Write as _;

    use crate::controller::{
        command_group::CommandGroup, error::refused, process::die_with_parent,
    };

    let Some(path) = find(program) else {
        return refused(format!("{program} was not found"));
    };
    let group = CommandGroup::open()?;
    // A command of a process that was killed could still be running.
    group.end_all()?;
    let mut membership = group.membership()?;
    let parent = std::process::id();
    let mut command = command(program, &path, arguments);
    // With the real user of this process, the user could stop the command, and the kernel would
    // forget at `exec` that it ends with its parent.
    command.uid(0).gid(0);
    // SAFETY: the closure makes only system calls that are allowed between `fork` and `exec`, and
    // it owns the descriptor.
    unsafe {
        command.pre_exec(move || {
            die_with_parent(parent)?;
            membership.write_all(b"0")
        });
    }
    execute(command, TIMEOUT, |_| group.end_all())
        .map_err(|error| error.explain(program, arguments))
}

pub(crate) fn is_available(program: &str) -> bool {
    find(program).is_some()
}

/// Find a command in the system directories.
fn find(program: &str) -> Option<PathBuf> {
    DIRECTORIES
        .iter()
        .find_map(|directory| trusted_file(&Path::new(directory).join(program)))
}

/// End of all links, if only root can write to the program there.
fn trusted_file(path: &Path) -> Option<PathBuf> {
    let path = path.canonicalize().ok()?;
    let metadata = fs::symlink_metadata(&path).ok()?;
    let mode = metadata.mode();
    let is_trusted =
        metadata.is_file() && metadata.uid() == 0 && mode & 0o022 == 0 && mode & 0o111 != 0;
    (is_trusted && check_directory(path.parent()?).is_ok()).then_some(path)
}

fn command(program: &str, path: &Path, arguments: &[String]) -> Command {
    let mut command = Command::new(path);
    command
        // Some systems have one program with many functions behind links. It selects the function
        // by the name that it was called with, and `path` is the end of the link.
        .arg0(program)
        .args(arguments)
        .env_clear()
        .env("PATH", PATH)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

/// Why a command did not do what it should.
#[derive(Debug)]
enum Failure {
    /// The command has ended, and this is the reason.
    Ended(String),
    /// Something of the command may still be running.
    MayStillRun(ControllerError),
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        Self::Ended(error.to_string())
    }
}

impl Failure {
    fn explain(self, program: &str, arguments: &[String]) -> ControllerError {
        match self {
            Self::Ended(reason) => ControllerError::State(format!(
                "`{program} {}` failed: {reason}",
                arguments.join(" ")
            )),
            Self::MayStillRun(error) => error,
        }
    }
}

/// Run a command. `end_all` ends its processes, also those that the first one has left behind.
fn execute(
    mut command: Command,
    timeout: Duration,
    end_all: impl Fn(&Child) -> Result<(), ControllerError>,
) -> Result<String, Failure> {
    let mut child = command.spawn()?;
    let observed = Outputs::observe(&mut child, Instant::now() + timeout);
    // Whatever has happened, nothing of the command may go on.
    end_all(&child).map_err(Failure::MayStillRun)?;
    let deadline = Instant::now() + END_TIMEOUT;
    let status = reap(&mut child, deadline)?;
    let Some(mut outputs) = observed? else {
        return Err(Failure::Ended("it took too long".to_owned()));
    };
    outputs.finish(deadline)?;
    let text = |capture: &Capture| String::from_utf8_lossy(&capture.bytes).into_owned();
    if !status.success() {
        let message = text(&outputs.error);
        return Err(Failure::Ended(match message.trim() {
            "" => status.to_string(),
            message => message.to_owned(),
        }));
    }
    if outputs.output.is_cut {
        return Err(Failure::Ended("its output is too long".to_owned()));
    }
    Ok(text(&outputs.output))
}

/// Take note of the end of the first process.
fn reap(child: &mut Child, deadline: Instant) -> Result<ExitStatus, Failure> {
    loop {
        let problem = match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) if Instant::now() < deadline => {
                thread::sleep(POLL_INTERVAL);
                continue;
            }
            Ok(None) => "a command cannot be killed".to_owned(),
            Err(error) => error.to_string(),
        };
        return Err(Failure::MayStillRun(ControllerError::CommandCustody(
            problem,
        )));
    }
}

/// Both output pipes of a command.
struct Outputs {
    output: Capture,
    error: Capture,
}

impl Outputs {
    /// Read the output until the first process has ended. The result is `None` if the deadline
    /// came first.
    fn observe(child: &mut Child, deadline: Instant) -> io::Result<Option<Self>> {
        let mut outputs = Self {
            output: Capture::new(child.stdout.take(), MAX_OUTPUT_BYTES)?,
            error: Capture::new(child.stderr.take(), MAX_ERROR_BYTES)?,
        };
        loop {
            let has_read = outputs.read_some()?;
            if child.try_wait()?.is_some() {
                return Ok(Some(outputs));
            }
            if Instant::now() >= deadline {
                return Ok(None);
            }
            if !has_read {
                thread::sleep(POLL_INTERVAL);
            }
        }
    }

    /// Read the rest. Nobody can write to the pipes any more.
    fn finish(&mut self, deadline: Instant) -> io::Result<()> {
        while self.output.pipe.is_some() || self.error.pipe.is_some() {
            if !self.read_some()? {
                if Instant::now() >= deadline {
                    return Err(io::Error::other("its output does not end"));
                }
                thread::sleep(POLL_INTERVAL);
            }
        }
        Ok(())
    }

    /// Read what is there without waiting. The result says whether there was anything.
    fn read_some(&mut self) -> io::Result<bool> {
        Ok(self.output.read_some()? | self.error.read_some()?)
    }
}

struct Capture {
    /// `None` after the end of the output.
    pipe: Option<fs::File>,
    bytes: Vec<u8>,
    limit: usize,
    is_cut: bool,
}

impl Capture {
    fn new(pipe: Option<impl Into<OwnedFd>>, limit: usize) -> io::Result<Self> {
        let pipe = pipe.map(|pipe| fs::File::from(pipe.into()));
        if let Some(pipe) = &pipe {
            set_non_blocking(pipe)?;
        }
        Ok(Self {
            pipe,
            bytes: Vec::new(),
            limit,
            is_cut: false,
        })
    }

    fn read_some(&mut self) -> io::Result<bool> {
        let Some(pipe) = &mut self.pipe else {
            return Ok(false);
        };
        let mut chunk = [0; 8 * 1024];
        match pipe.read(&mut chunk) {
            Ok(0) => self.pipe = None,
            Ok(count) => {
                let kept = count.min(self.limit - self.bytes.len());
                self.bytes.extend_from_slice(&chunk[..kept]);
                self.is_cut |= kept < count;
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) =>
            {
                return Ok(false);
            }
            Err(error) => return Err(error),
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, os::unix::fs::PermissionsExt as _};

    use nix::{
        sys::signal::{Signal, killpg},
        unistd::Pid,
    };

    use super::*;
    use crate::controller::test_dir::TestDir;

    /// Far more than a command of these tests needs.
    const LONG: Duration = Duration::from_secs(60);

    fn shell(script: &str) -> Command {
        let mut command = command(
            "ip",
            Path::new("/bin/sh"),
            &["-c".to_owned(), script.to_owned()],
        );
        command.process_group(0);
        command
    }

    /// End the process group of a command. The controller uses a kernel group that only Linux has.
    fn end_group(child: &Child) -> Result<(), ControllerError> {
        let leader = Pid::from_raw(child.id().try_into().expect("process"));
        // There may be nothing left to end.
        let _ = killpg(leader, Signal::SIGKILL);
        Ok(())
    }

    fn run_shell(script: &str, timeout: Duration) -> Result<String, String> {
        execute(shell(script), timeout, end_group)
            .map_err(|failure| failure.explain("ip", &["route".to_owned()]).to_string())
    }

    #[test]
    fn a_program_sees_the_name_that_was_asked_for() {
        // A shell without a script name reports the name that it was called with.
        assert_eq!(run_shell("echo \"$0\"", LONG).as_deref(), Ok("ip\n"));
    }

    #[test]
    fn a_program_inherits_nothing_but_a_fixed_path() {
        let output = execute(
            command("env", Path::new("/usr/bin/env"), &[]),
            LONG,
            end_group,
        );
        assert_eq!(output.expect("output"), format!("PATH={PATH}\n"));
    }

    #[test]
    fn a_failure_shows_the_command_and_its_message() {
        assert_eq!(
            run_shell("echo wrong prefix >&2; exit 2", LONG),
            Err("`ip route` failed: wrong prefix".to_owned())
        );
        let silent = run_shell("exit 2", LONG).expect_err("failure");
        assert!(silent.contains("status: 2"), "{silent}");
    }

    #[test]
    fn long_output_is_an_error_and_a_long_message_is_cut() {
        let print = |bytes: usize| format!("head -c {bytes} /dev/zero | tr '\\0' x");
        let output = run_shell(&print(MAX_OUTPUT_BYTES), LONG).expect("output");
        assert_eq!(output.len(), MAX_OUTPUT_BYTES);
        let error = run_shell(&print(MAX_OUTPUT_BYTES + 1), LONG).expect_err("too long");
        assert!(error.contains("too long"), "{error}");
        let script = format!("({}) >&2; exit 1", print(4 * MAX_ERROR_BYTES));
        let error = run_shell(&script, LONG).expect_err("failure");
        assert_eq!(error.matches('x').count(), MAX_ERROR_BYTES);
    }

    #[test]
    fn a_command_ends_at_the_deadline_whatever_it_does() {
        for script in [
            "sleep 60",
            "while :; do echo x; done",
            "exec >&- 2>&-; sleep 60",
        ] {
            let started = Instant::now();
            let error = run_shell(script, Duration::from_millis(50)).expect_err(script);
            assert!(error.contains("too long"), "{error}");
            assert!(started.elapsed() < LONG, "{script}");
        }
    }

    #[test]
    fn processes_that_a_command_leaves_behind_do_not_delay_it() {
        let started = Instant::now();
        let output = run_shell("echo done; sleep 60 &", LONG).expect("output");
        assert_eq!(output, "done\n");
        assert!(started.elapsed() < LONG);
    }

    #[test]
    fn a_command_that_may_still_run_is_reported_as_such() {
        let ended = Cell::new(false);
        let result = execute(shell("exit 1"), LONG, |child| {
            ended.set(true);
            end_group(child)?;
            Err(ControllerError::CommandCustody("test".to_owned()))
        });
        assert!(ended.get());
        let error = result.expect_err("custody").explain("ip", &[]);
        assert!(matches!(error, ControllerError::CommandCustody(_)));
    }

    #[test]
    fn only_programs_of_the_system_are_found() {
        assert!(is_available("sh"));
        assert!(!is_available("sora-vpn-program-that-does-not-exist"));
        let dir = TestDir::new();
        let program = dir.path().join("ip");
        fs::write(&program, "#!/bin/sh\n").expect("write");
        fs::set_permissions(&program, fs::Permissions::from_mode(0o775)).expect("mode");
        // Its group can change it, whoever runs the test.
        assert!(trusted_file(&program).is_none());
        assert!(trusted_file(Path::new("/bin")).is_none());
        let link = dir.path().join("link");
        std::os::unix::fs::symlink("/bin/sh", &link).expect("link");
        assert_eq!(
            trusted_file(&link),
            Path::new("/bin/sh").canonicalize().ok()
        );
    }

    // TODO: on Linux with control groups of version 2, run as root
    // `cargo test -p sora-vpn-helper --bin sora-vpn-controller -- --ignored command`.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "needs root and control groups of version 2"]
    fn a_descendant_in_a_new_session_does_not_survive() {
        let _alone = COMMAND_TESTS.lock();
        let dir = TestDir::new();
        let file = dir.path().join("pid");
        let script = format!(
            "setsid sh -c 'echo $$ > {0}; sleep 60' & while ! [ -s {0} ]; do :; done",
            file.display()
        );
        run("sh", &["-c".to_owned(), script]).expect("command");
        let pid: u32 = fs::read_to_string(&file)
            .expect("process")
            .trim()
            .parse()
            .expect("number");
        let stat = fs::read_to_string(format!("/proc/{pid}/stat"));
        let survives = stat.is_ok_and(|stat| !stat.contains(") Z "));
        assert!(!survives, "the process {pid} still runs");
    }
}
