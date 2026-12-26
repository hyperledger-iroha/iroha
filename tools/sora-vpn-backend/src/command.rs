//! Trusted host commands: fixed system paths, no inherited environment, bounded time and output.
use crate::error::BackendError;
use std::{
    fs, io,
    os::{
        fd::AsRawFd as _,
        unix::{fs::MetadataExt as _, process::CommandExt as _},
    },
    path::PathBuf,
    process::{Child, Command as ProcessCommand, ExitStatus, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
const TRUSTED_COMMAND_TIMEOUT_V1: Duration = Duration::from_secs(10);
const TRUSTED_COMMAND_MAX_OUTPUT_BYTES_V1: usize = 64 * 1024;
const TRUSTED_COMMAND_MAX_ARGUMENTS_V1: usize = 32;
const TRUSTED_COMMAND_MAX_ARGUMENT_BYTES_V1: usize = 256;

/// Runs the commands that change host network state.
pub trait HostCommands: Send + Sync {
    /// Runs one system program to completion and returns its standard output.
    ///
    /// # Errors
    ///
    /// Returns an error when the program is missing, fails or exceeds its bounds.
    fn run(&self, program: &str, arguments: &[String]) -> Result<String, BackendError>;
    /// Like [`Self::run`] for a program whose output is long or names the peers of a client. The
    /// output has no limit and is discarded.
    ///
    /// # Errors
    ///
    /// Returns an error when the program is missing, fails or exceeds its time limit.
    fn run_quietly(&self, program: &str, arguments: &[String]) -> Result<(), BackendError> {
        self.run(program, arguments).map(drop)
    }
}
/// Runs commands from root-owned system directories.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemCommands;
impl HostCommands for SystemCommands {
    fn run(&self, program: &str, arguments: &[String]) -> Result<String, BackendError> {
        run_system_command(program, arguments, Stdout::Returned)
    }
    fn run_quietly(&self, program: &str, arguments: &[String]) -> Result<(), BackendError> {
        run_system_command(program, arguments, Stdout::Discarded).map(drop)
    }
}
/// What happens to the standard output of a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stdout {
    Returned,
    Discarded,
}
fn run_system_command(
    program: &str,
    arguments: &[String],
    output: Stdout,
) -> Result<String, BackendError> {
    check_command_arguments(arguments)?;
    let program_path = resolve_trusted_command(program).ok_or_else(|| {
        BackendError::State(format!("{program} was not found in trusted system paths"))
    })?;
    execute_trusted_command(
        program,
        &program_path,
        arguments,
        TRUSTED_COMMAND_TIMEOUT_V1,
        output,
    )
}
fn check_command_arguments(arguments: &[String]) -> Result<(), BackendError> {
    if arguments.len() > TRUSTED_COMMAND_MAX_ARGUMENTS_V1
        || arguments
            .iter()
            .any(|argument| argument.len() > TRUSTED_COMMAND_MAX_ARGUMENT_BYTES_V1)
    {
        return Err(BackendError::State(
            "trusted command arguments exceed the first-release corridor".to_owned(),
        ));
    }
    Ok(())
}
#[derive(Debug)]
struct BoundedCommandOutput {
    bytes: Vec<u8>,
    exceeded_limit: bool,
}
fn read_bounded_command_output_until<R: io::Read>(
    mut reader: R,
    cancelled: &AtomicBool,
) -> io::Result<BoundedCommandOutput> {
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(TRUSTED_COMMAND_MAX_OUTPUT_BYTES_V1)
        .map_err(|error| io::Error::other(format!("failed to reserve command output: {error}")))?;
    let mut exceeded_limit = false;
    let mut buffer = [0_u8; 4096];
    // Cancellation must not discard bytes a short-lived command already
    // placed in its pipe: callers rely on outputs such as `sysctl -n` to
    // restore privileged state safely. At the same time, an escaped
    // descendant may keep writing forever, so post-cancellation draining has
    // a strict byte budget and also stops as soon as the nonblocking pipe is
    // empty.
    let mut cancelled_drain_remaining =
        TRUSTED_COMMAND_MAX_OUTPUT_BYTES_V1.saturating_add(buffer.len());
    loop {
        let cancellation_requested = cancelled.load(Ordering::Acquire);
        if cancellation_requested && cancelled_drain_remaining == 0 {
            break;
        }
        let read = match reader.read(&mut buffer) {
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted && !cancellation_requested => {
                continue;
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => break,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                if cancellation_requested || cancelled.load(Ordering::Acquire) {
                    break;
                }
                thread::sleep(Duration::from_millis(2));
                continue;
            }
            Err(error) => return Err(error),
        };
        if read == 0 {
            break;
        }
        if cancellation_requested {
            cancelled_drain_remaining = cancelled_drain_remaining.saturating_sub(read);
        }
        let remaining = TRUSTED_COMMAND_MAX_OUTPUT_BYTES_V1.saturating_sub(bytes.len());
        let retained = read.min(remaining);
        bytes.extend_from_slice(&buffer[..retained]);
        exceeded_limit |= retained != read;
    }
    Ok(BoundedCommandOutput {
        bytes,
        exceeded_limit,
    })
}
fn set_nonblocking(descriptor: i32) -> io::Result<()> {
    // SAFETY: `descriptor` is an open child-pipe descriptor, and both fcntl
    // operations only query/update its status flags.
    let flags = unsafe { nix::libc::fcntl(descriptor, nix::libc::F_GETFL) };
    if flags < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the descriptor remains owned by the corresponding `ChildStdout`
    // or `ChildStderr`; setting O_NONBLOCK does not transfer ownership.
    if unsafe {
        nix::libc::fcntl(
            descriptor,
            nix::libc::F_SETFL,
            flags | nix::libc::O_NONBLOCK,
        )
    } < 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
fn resolve_trusted_command(program: &str) -> Option<PathBuf> {
    if program.contains('/') {
        return None;
    }
    ["/usr/sbin", "/sbin", "/usr/bin", "/bin"]
        .into_iter()
        .map(|dir| PathBuf::from(dir).join(program))
        .find_map(|candidate| validate_trusted_command_path(&candidate))
}
fn validate_trusted_command_path(candidate: &std::path::Path) -> Option<PathBuf> {
    let canonical = fs::canonicalize(candidate).ok()?;
    let metadata = fs::symlink_metadata(&canonical).ok()?;
    if metadata.file_type().is_symlink()
        || !metadata.is_file()
        || metadata.uid() != 0
        || metadata.mode() & 0o022 != 0
        || metadata.mode() & 0o111 == 0
    {
        return None;
    }
    let parent = canonical.parent()?;
    for ancestor in parent.ancestors() {
        let metadata = fs::symlink_metadata(ancestor).ok()?;
        if metadata.file_type().is_symlink()
            || !metadata.is_dir()
            || metadata.uid() != 0
            || metadata.mode() & 0o022 != 0
        {
            return None;
        }
    }
    Some(canonical)
}
fn execute_trusted_command(
    program: &str,
    program_path: &std::path::Path,
    arguments: &[String],
    deadline: Duration,
    output: Stdout,
) -> Result<String, BackendError> {
    let mut command = ProcessCommand::new(program_path);
    // `iptables` is usually a link to a program with many functions, which it selects by the name
    // it was called with. `program_path` is the end of that link.
    command
        .arg0(program)
        .env_clear()
        .env("PATH", "/usr/sbin:/sbin:/usr/bin:/bin")
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command.process_group(0);
    let mut child = command.spawn()?;
    let stdout = match child.stdout.take() {
        Some(stdout) => stdout,
        None => {
            let _ = kill_trusted_command_process_group(child.id());
            let _ = child.wait();
            return Err(BackendError::State(
                "trusted command stdout pipe is missing".to_owned(),
            ));
        }
    };
    let stderr = match child.stderr.take() {
        Some(stderr) => stderr,
        None => {
            let _ = kill_trusted_command_process_group(child.id());
            let _ = child.wait();
            return Err(BackendError::State(
                "trusted command stderr pipe is missing".to_owned(),
            ));
        }
    };
    if let Err(error) =
        set_nonblocking(stdout.as_raw_fd()).and_then(|()| set_nonblocking(stderr.as_raw_fd()))
    {
        let _ = terminate_trusted_command(&mut child);
        return Err(error.into());
    }
    let reader_cancelled = Arc::new(AtomicBool::new(false));
    let stdout_cancelled = Arc::clone(&reader_cancelled);
    let stdout_reader = match thread::Builder::new()
        .name("sora-vpn-command-stdout".to_owned())
        .spawn(move || read_bounded_command_output_until(stdout, &stdout_cancelled))
    {
        Ok(reader) => reader,
        Err(error) => {
            let _ = terminate_trusted_command(&mut child);
            return Err(error.into());
        }
    };
    let stderr_cancelled = Arc::clone(&reader_cancelled);
    let stderr_reader = match thread::Builder::new()
        .name("sora-vpn-command-stderr".to_owned())
        .spawn(move || read_bounded_command_output_until(stderr, &stderr_cancelled))
    {
        Ok(reader) => reader,
        Err(error) => {
            let _ = terminate_trusted_command(&mut child);
            reader_cancelled.store(true, Ordering::Release);
            let _ = stdout_reader.join();
            return Err(error.into());
        }
    };
    let started = Instant::now();
    let (status, timed_out) = loop {
        match trusted_command_leader_exited(child.id()) {
            Ok(true) => break (terminate_trusted_command(&mut child), false),
            Ok(false) => {}
            Err(error) => {
                let status = terminate_trusted_command(&mut child).and(Err(error));
                break (status, false);
            }
        }
        if started.elapsed() >= deadline {
            break (terminate_trusted_command(&mut child), true);
        }
        thread::sleep(Duration::from_millis(10));
    };
    // A descendant may have deliberately changed process groups while
    // retaining an inherited pipe. Nonblocking readers honor this flag, so
    // their joins cannot hold the privileged daemon indefinitely.
    reader_cancelled.store(true, Ordering::Release);
    let stdout = stdout_reader
        .join()
        .map_err(|_| BackendError::State("trusted command stdout reader panicked".to_owned()))??;
    let stderr = stderr_reader
        .join()
        .map_err(|_| BackendError::State("trusted command stderr reader panicked".to_owned()))??;
    let status = status?;
    if timed_out {
        return Err(BackendError::State(format!(
            "{program} timed out after {} seconds",
            deadline.as_secs_f64()
        )));
    }
    if (stdout.exceeded_limit && output == Stdout::Returned) || stderr.exceeded_limit {
        return Err(BackendError::State(format!(
            "{program} output exceeded the first-release {TRUSTED_COMMAND_MAX_OUTPUT_BYTES_V1}-byte per-stream limit"
        )));
    }
    if status.success() {
        return Ok(String::from_utf8_lossy(&stdout.bytes).into_owned());
    }
    let stderr = String::from_utf8_lossy(&stderr.bytes).trim().to_owned();
    let detail = if stderr.is_empty() {
        format!("exit status {status}")
    } else {
        stderr
    };
    Err(BackendError::CommandFailed {
        program: program.to_owned(),
        arguments: arguments.join(" "),
        status: status.to_string(),
        exit_code: status.code(),
        detail,
    })
}
fn trusted_command_leader_exited(child_pid: u32) -> io::Result<bool> {
    let mut information = std::mem::MaybeUninit::<nix::libc::siginfo_t>::zeroed();
    // SAFETY: `information` points to writable storage for one siginfo_t.
    // WNOWAIT observes only this direct child and deliberately leaves it
    // unreaped, pinning the numeric PID/process-group ID until killpg runs.
    let result = unsafe {
        nix::libc::waitid(
            nix::libc::P_PID,
            child_pid,
            information.as_mut_ptr(),
            nix::libc::WEXITED | nix::libc::WNOHANG | nix::libc::WNOWAIT,
        )
    };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: successful waitid initializes siginfo_t; with WNOHANG libc
    // reports si_pid == 0 when the child has not exited.
    let information = unsafe { information.assume_init() };
    // SAFETY: waitid(WEXITED) populates the SIGCHLD variant of siginfo_t.
    let observed_pid = unsafe { information.si_pid() };
    Ok(observed_pid > 0 && u32::try_from(observed_pid).ok() == Some(child_pid))
}
fn terminate_trusted_command(child: &mut Child) -> io::Result<ExitStatus> {
    let group_result = kill_trusted_command_process_group(child.id());
    if group_result.is_err() {
        // If group signalling failed, still prevent a live leader from making
        // `wait` unbounded. The original group error is returned after reap.
        let _ = child.kill();
    }
    let wait_result = child.wait();
    match (group_result, wait_result) {
        (Err(error), _) => Err(error),
        (Ok(()), result) => result,
    }
}
fn kill_trusted_command_process_group(child_pid: u32) -> io::Result<()> {
    let process_group = i32::try_from(child_pid)
        .map_err(|_| io::Error::other("child PID does not fit a Unix process-group identifier"))?;
    match nix::sys::signal::killpg(
        nix::unistd::Pid::from_raw(process_group),
        nix::sys::signal::Signal::SIGKILL,
    ) {
        Ok(()) | Err(nix::errno::Errno::ESRCH) => Ok(()),
        // The answer of macOS, where only tests run this, when nothing but the zombie of the
        // leader is left.
        Err(nix::errno::Errno::EPERM) if cfg!(target_os = "macos") => Ok(()),
        Err(error) => Err(io::Error::from_raw_os_error(error as i32)),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TestDirectory;
    use std::{io::Write as _, os::unix::fs::PermissionsExt as _};
    /// Far more than a command of these tests needs, and as long as a stalled one lasts.
    const LONG: Duration = Duration::from_secs(60);
    #[test]
    fn command_resolution_ignores_untrusted_paths() {
        assert!(resolve_trusted_command("../ip").is_none());
        assert!(resolve_trusted_command("/tmp/ip").is_none());
        assert!(resolve_trusted_command("soranet-command-that-does-not-exist").is_none());
    }
    #[test]
    fn trusted_command_path_rejects_writable_executable() {
        let directory = TestDirectory::new("command");
        let command = directory.path().join("command");
        fs::write(&command, b"#!/bin/sh\nexit 0\n").expect("write command fixture");
        fs::set_permissions(&command, fs::Permissions::from_mode(0o777))
            .expect("make command writable");
        assert!(validate_trusted_command_path(&command).is_none());
    }
    #[test]
    fn command_output_reader_caps_retained_bytes() {
        let cancelled = AtomicBool::new(false);
        let exact = read_bounded_command_output_until(
            io::Cursor::new(vec![0xAA; TRUSTED_COMMAND_MAX_OUTPUT_BYTES_V1]),
            &cancelled,
        )
        .expect("read exact command output");
        assert_eq!(exact.bytes.len(), TRUSTED_COMMAND_MAX_OUTPUT_BYTES_V1);
        assert!(!exact.exceeded_limit);
        let oversized = read_bounded_command_output_until(
            io::Cursor::new(vec![0xAA; TRUSTED_COMMAND_MAX_OUTPUT_BYTES_V1 + 1]),
            &cancelled,
        )
        .expect("drain oversized command output");
        assert_eq!(oversized.bytes.len(), TRUSTED_COMMAND_MAX_OUTPUT_BYTES_V1);
        assert!(oversized.exceeded_limit);
    }
    #[test]
    fn cancelled_nonblocking_command_reader_does_not_wait_for_inherited_writer() {
        let (reader, _writer) = std::os::unix::net::UnixStream::pair().expect("pipe fixture");
        set_nonblocking(reader.as_raw_fd()).expect("make reader nonblocking");
        let cancelled = Arc::new(AtomicBool::new(false));
        let reader_cancelled = Arc::clone(&cancelled);
        let handle = thread::spawn(move || {
            read_bounded_command_output_until(reader, &reader_cancelled)
                .expect("cancelled read must finish")
        });
        thread::sleep(Duration::from_millis(10));
        cancelled.store(true, Ordering::Release);
        let started = Instant::now();
        let output = handle.join().expect("reader thread");
        assert!(output.bytes.is_empty());
        assert!(started.elapsed() < LONG);
    }
    #[test]
    fn cancelled_nonblocking_command_reader_drains_already_buffered_output() {
        let (reader, mut writer) = std::os::unix::net::UnixStream::pair().expect("pipe fixture");
        writer
            .write_all(b"required-state\n")
            .expect("buffer command output");
        set_nonblocking(reader.as_raw_fd()).expect("make reader nonblocking");
        let cancelled = AtomicBool::new(true);
        let output = read_bounded_command_output_until(reader, &cancelled)
            .expect("cancelled reader must drain buffered output");
        assert_eq!(output.bytes, b"required-state\n");
        assert!(!output.exceeded_limit);
    }
    #[test]
    fn cancelled_command_reader_has_bounded_drain_when_writer_never_blocks() {
        struct EndlessReader;

        impl io::Read for EndlessReader {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                buffer.fill(0xA5);
                Ok(buffer.len())
            }
        }

        let cancelled = AtomicBool::new(true);
        let output = read_bounded_command_output_until(EndlessReader, &cancelled)
            .expect("pre-cancelled endless reader must finish");
        assert_eq!(output.bytes.len(), TRUSTED_COMMAND_MAX_OUTPUT_BYTES_V1);
        assert!(output.exceeded_limit);
    }
    #[test]
    fn waitid_observes_child_exit_without_reaping_it() {
        let Some(program) = resolve_trusted_command("true") else {
            return;
        };
        let mut child = ProcessCommand::new(program).spawn().expect("spawn true");
        let deadline = Instant::now() + LONG;
        loop {
            if trusted_command_leader_exited(child.id()).expect("observe child") {
                break;
            }
            assert!(Instant::now() < deadline, "child did not exit in time");
            thread::sleep(Duration::from_millis(2));
        }
        assert!(
            child
                .wait()
                .expect("wait after non-reaping observation")
                .success(),
            "waitid(WNOWAIT) must leave the child available for the owning Child handle"
        );
    }
    #[test]
    fn a_program_sees_the_name_that_was_asked_for() {
        let shell = std::path::Path::new("/bin/sh");
        if !shell.exists() {
            return;
        }
        // A shell without a script name reports the name it was called with.
        let name = execute_trusted_command(
            "iptables",
            shell,
            &["-c".to_owned(), "echo \"$0\"".to_owned()],
            LONG,
            Stdout::Returned,
        )
        .expect("shell");
        assert_eq!(name.trim_end(), "iptables");
    }
    #[test]
    fn trusted_command_deadline_terminates_stalled_process() {
        let Some(sleep) = resolve_trusted_command("sleep") else {
            return;
        };
        let error = execute_trusted_command(
            "sleep",
            &sleep,
            &["60".to_owned()],
            Duration::from_millis(10),
            Stdout::Returned,
        )
        .expect_err("stalled command must be terminated");
        assert!(error.to_string().contains("timed out"));
    }
    #[test]
    fn trusted_command_deadline_terminates_descendants_holding_pipes() {
        let shell = std::path::Path::new("/bin/sh");
        if !shell.exists() {
            return;
        }
        let started = Instant::now();
        let error = execute_trusted_command(
            "sh",
            shell,
            &["-c".to_owned(), "sleep 60 & wait".to_owned()],
            Duration::from_millis(25),
            Stdout::Returned,
        )
        .expect_err("the complete stalled command group must be terminated");
        assert!(error.to_string().contains("timed out"));
        assert!(
            started.elapsed() < LONG,
            "a descendant retained the command output pipes"
        );
    }
    #[test]
    fn trusted_command_normal_exit_sweeps_descendants_before_reaping_leader() {
        let shell = std::path::Path::new("/bin/sh");
        if !shell.exists() {
            return;
        }
        let started = Instant::now();
        execute_trusted_command(
            "sh",
            shell,
            &["-c".to_owned(), "sleep 60 & exit 0".to_owned()],
            LONG,
            Stdout::Returned,
        )
        .expect("successful leader exit should still sweep descendants");
        assert!(
            started.elapsed() < LONG,
            "a descendant retained the command output pipes"
        );
    }
    #[test]
    fn only_a_quiet_command_may_print_more_than_the_limit() {
        let shell = std::path::Path::new("/bin/sh");
        if !shell.exists() {
            return;
        }
        let run = |output| {
            execute_trusted_command(
                "sh",
                shell,
                &[
                    "-c".to_owned(),
                    format!(
                        "head -c {} /dev/zero",
                        4 * TRUSTED_COMMAND_MAX_OUTPUT_BYTES_V1
                    ),
                ],
                LONG,
                output,
            )
        };
        run(Stdout::Discarded).expect("the output does not matter");
        let error = run(Stdout::Returned).expect_err("too much output");
        assert!(error.to_string().contains("output exceeded"), "{error}");
    }
    #[test]
    fn trusted_command_arguments_are_bounded() {
        let many = vec!["x".to_owned(); TRUSTED_COMMAND_MAX_ARGUMENTS_V1 + 1];
        let long = vec!["x".repeat(TRUSTED_COMMAND_MAX_ARGUMENT_BYTES_V1 + 1)];
        for arguments in [many, long] {
            let error = SystemCommands
                .run("sh", &arguments)
                .expect_err("oversized arguments must fail before execution");
            assert!(error.to_string().contains("arguments exceed"));
        }
    }
}
