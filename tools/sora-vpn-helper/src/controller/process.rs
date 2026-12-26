//! Processes of the controller: starting them, finding them again, and ending them.

use std::{
    fs, io,
    os::fd::{AsFd as _, AsRawFd as _, FromRawFd as _, OwnedFd, RawFd},
    process::{Child, ChildStdin, Command},
    ptr, thread,
    time::{Duration, Instant},
};

use nix::{
    libc,
    sys::signal::{SigHandler, Signal},
};

use crate::controller::{
    error::{ControllerError, refused},
    input::{read_report, wait_for},
    procfs::parse_stat,
    state::ProcessIdentity,
};

/// The running program itself. Its path in the file system could name another file by now.
pub(crate) const EXECUTABLE: &str = "/proc/self/exe";
/// Time that the kernel has to remove a killed process.
const KILL_TIMEOUT: Duration = Duration::from_secs(5);
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// Undo what a caller could have passed on to this set-user-ID program.
///
/// Only the three standard descriptors are kept.
pub(crate) fn forget_inherited_settings() -> io::Result<()> {
    // SAFETY: the call takes only numbers. No value of this program owns a descriptor yet.
    if unsafe { libc::syscall(libc::SYS_close_range, 3_u32, u32::MAX, 0_u32) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // The files and directories must get exactly the mode that they are created with.
    nix::sys::stat::umask(nix::sys::stat::Mode::from_bits_truncate(0o077));
    // An ignored signal would hide how a child process ended.
    // SAFETY: this sets the default action, so no handler can run.
    unsafe { nix::sys::signal::signal(Signal::SIGCHLD, SigHandler::SigDfl) }?;
    Ok(())
}

/// Have the kernel kill this process when its parent ends. The parent must be the given one.
///
/// This is safe between `fork` and `exec`.
pub(crate) fn die_with_parent(parent: u32) -> io::Result<()> {
    nix::sys::prctl::set_pdeathsig(Signal::SIGKILL)?;
    // The parent may have ended before the call.
    if u32::try_from(nix::unistd::getppid().as_raw()) == Ok(parent) {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(libc::ESRCH))
    }
}

/// Handle of one process. It never refers to a later process with the same number.
struct Pidfd(OwnedFd);

impl Pidfd {
    /// Open the process that has this number now.
    fn open(pid: u32) -> io::Result<Option<Self>> {
        let Ok(pid) = libc::pid_t::try_from(pid) else {
            return Ok(None);
        };
        // SAFETY: the call takes only numbers.
        let result = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0_u32) };
        if let Ok(descriptor @ 0..) = RawFd::try_from(result) {
            // SAFETY: the kernel has just created this descriptor for this process.
            return Ok(Some(Self(unsafe { OwnedFd::from_raw_fd(descriptor) })));
        }
        gone_or_error()
    }

    /// Send a signal, or only look for the process without one. `None` means that it is gone.
    fn signal(&self, signal: Option<Signal>) -> io::Result<Option<()>> {
        let number = signal.map_or(0, |signal| signal as libc::c_int);
        // SAFETY: the descriptor is open, and the kernel accepts a null pointer here.
        let result = unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                self.0.as_raw_fd(),
                number,
                ptr::null::<libc::siginfo_t>(),
                0_u32,
            )
        };
        if result == 0 {
            Ok(Some(()))
        } else {
            gone_or_error()
        }
    }

    /// Wait until the process has ended. The result is false after the time.
    fn wait(&self, time: Duration) -> io::Result<bool> {
        wait_for(self.0.as_fd(), libc::POLLIN, Instant::now() + time)
    }
}

/// Turn the error of the last call into `None` if there is no such process.
fn gone_or_error<T>() -> io::Result<Option<T>> {
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(libc::ESRCH) {
        Ok(None)
    } else {
        Err(error)
    }
}

/// State letter and start time of a process, also if its parent has not taken note of its end yet.
fn read_stat(pid: u32) -> Result<Option<(char, u64)>, ControllerError> {
    let stat = match fs::read(format!("/proc/{pid}/stat")) {
        Ok(stat) => stat,
        Err(error)
            if error.kind() == io::ErrorKind::NotFound
                || error.raw_os_error() == Some(libc::ESRCH) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(error.into()),
    };
    parse_stat(&String::from_utf8_lossy(&stat)).map(Some)
}

/// Identify a process whose number cannot change its owner during the call. This holds for the
/// process itself and for its children.
pub(crate) fn identify(pid: u32) -> Result<ProcessIdentity, ControllerError> {
    match read_stat(pid)? {
        Some((_, start_time_ticks)) => Ok(ProcessIdentity {
            pid,
            start_time_ticks,
        }),
        None => refused(format!("the process {pid} does not exist")),
    }
}

/// Find a process again. `None` means that it has ended.
fn find(process: &ProcessIdentity) -> Result<Option<Pidfd>, ControllerError> {
    let Some(handle) = Pidfd::open(process.pid)? else {
        return Ok(None);
    };
    // An ended process that only waits for its parent holds nothing any more.
    let is_same = read_stat(process.pid)?.is_some_and(|(state, start_time)| {
        start_time == process.start_time_ticks && !matches!(state, 'Z' | 'X')
    });
    // The number belonged to the process of the handle all the time if that one is still there.
    let still_exists = handle.signal(None)?.is_some();
    Ok((is_same && still_exists).then_some(handle))
}

pub(crate) fn is_alive(process: &ProcessIdentity) -> Result<bool, ControllerError> {
    Ok(find(process)?.is_some())
}

/// End a process of an earlier action. It gets some time to do so itself.
///
/// After an error the process may still exist.
pub(crate) fn terminate(process: &ProcessIdentity, grace: Duration) -> Result<(), ControllerError> {
    let Some(handle) = find(process)? else {
        return Ok(());
    };
    handle.signal(Some(Signal::SIGTERM))?;
    if handle.wait(grace)? {
        return Ok(());
    }
    handle.signal(Some(Signal::SIGKILL))?;
    if handle.wait(KILL_TIMEOUT)? {
        Ok(())
    } else {
        refused(format!("the process {} cannot be killed", process.pid))
    }
}

/// Child process that ends with this value.
///
/// The number of a child belongs to it until it is reaped, so signals always reach the right one.
pub(crate) struct OwnChild {
    child: Child,
    identity: ProcessIdentity,
    outlives_this: bool,
}

impl OwnChild {
    pub(crate) fn spawn(command: &mut Command) -> Result<Self, ControllerError> {
        let mut child = command.spawn()?;
        match identify(child.id()) {
            Ok(identity) => Ok(Self {
                child,
                identity,
                outlives_this: false,
            }),
            Err(error) => {
                // The first error is the one that explains the problem.
                let _ = child.kill().and_then(|()| child.wait());
                Err(error)
            }
        }
    }

    pub(crate) const fn identity(&self) -> &ProcessIdentity {
        &self.identity
    }

    pub(crate) fn take_input(&mut self) -> Result<ChildStdin, ControllerError> {
        self.child
            .stdin
            .take()
            .ok_or_else(|| ControllerError::State("the process takes no more input".to_owned()))
    }

    pub(crate) fn has_ended(&mut self) -> io::Result<bool> {
        Ok(self.child.try_wait()?.is_some())
    }

    /// Wait for the end of the process, kill it after the given time, and return its report.
    ///
    /// After an error the process may still exist.
    pub(crate) fn end(&mut self, grace: Duration) -> Result<Option<String>, ControllerError> {
        if !self.wait(grace)? {
            self.child.kill()?;
            if !self.wait(KILL_TIMEOUT)? {
                return refused(format!(
                    "the process {} cannot be killed",
                    self.identity.pid
                ));
            }
        }
        Ok(self.child.stderr.take().and_then(read_report))
    }

    fn wait(&mut self, time: Duration) -> io::Result<bool> {
        let deadline = Instant::now() + time;
        while !self.has_ended()? {
            if Instant::now() >= deadline {
                return Ok(false);
            }
            thread::sleep(POLL_INTERVAL);
        }
        Ok(true)
    }

    /// Let the process go on without this one.
    pub(crate) fn release(mut self) {
        self.outlives_this = true;
    }
}

impl Drop for OwnChild {
    fn drop(&mut self) {
        if !self.outlives_this {
            // After an orderly end there is nothing left to do.
            let _ = self.end(Duration::ZERO);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::process::Stdio;

    use super::*;

    fn sleeping() -> Command {
        let mut command = Command::new("/bin/sleep");
        command.arg("60");
        command
    }

    #[test]
    fn a_process_is_found_until_it_ends() {
        let myself = identify(std::process::id()).expect("identity");
        assert!(is_alive(&myself).expect("process"));
        let mut child = OwnChild::spawn(&mut sleeping()).expect("child");
        let identity = child.identity().clone();
        assert_ne!(identity, myself);
        assert!(is_alive(&identity).expect("process"));
        // The same number with another start time is another process.
        let earlier = ProcessIdentity {
            start_time_ticks: identity.start_time_ticks.wrapping_sub(1),
            ..identity.clone()
        };
        assert!(!is_alive(&earlier).expect("process"));
        terminate(&earlier, Duration::ZERO).expect("nothing to do");
        assert!(!child.has_ended().expect("child"));

        terminate(&identity, Duration::from_secs(20)).expect("end");
        // The parent has not reaped it yet.
        assert!(!is_alive(&identity).expect("process"));
        assert!(child.has_ended().expect("child"));
        assert!(!is_alive(&identity).expect("process"));
        terminate(&identity, Duration::ZERO).expect("nothing to do");
    }

    #[test]
    fn a_process_that_ignores_the_request_is_killed() {
        let mut command = Command::new("/bin/sh");
        command
            .args([
                "-c",
                "trap '' TERM; echo ready >&2; while :; do sleep 1; done",
            ])
            .stderr(Stdio::piped());
        let mut child = OwnChild::spawn(&mut command).expect("child");
        let mut ready = [0; 6];
        let stderr = child.child.stderr.as_mut().expect("pipe");
        io::Read::read_exact(stderr, &mut ready).expect("trap");
        terminate(child.identity(), Duration::from_millis(100)).expect("end");
        assert!(child.has_ended().expect("child"));
    }

    #[test]
    fn the_report_of_a_child_is_read_when_it_has_ended() {
        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", "echo no route >&2; exit 1"])
            .stderr(Stdio::piped());
        let mut child = OwnChild::spawn(&mut command).expect("child");
        let report = child.end(Duration::from_secs(20)).expect("end");
        assert_eq!(report.as_deref(), Some("no route"));
    }

    #[test]
    fn a_child_ends_with_its_value_unless_it_is_released() {
        let child = OwnChild::spawn(&mut sleeping()).expect("child");
        let identity = child.identity().clone();
        drop(child);
        assert!(!is_alive(&identity).expect("process"));

        let child = OwnChild::spawn(&mut sleeping()).expect("child");
        let identity = child.identity().clone();
        child.release();
        assert!(is_alive(&identity).expect("process"));
        terminate(&identity, Duration::from_secs(20)).expect("end");
    }
}
