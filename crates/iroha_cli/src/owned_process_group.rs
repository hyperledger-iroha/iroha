//! Child processes that this CLI starts as leaders of their own process groups, and their clean-up.
//!
//! A group is killed when its supervision fails. When the leader exits by itself and supervision
//! succeeds, [`OwnedProcessGroup::finish`] reaps the leader and does not look for descendants. One
//! that still runs then is not an error. It cannot hold an output pipe, because the runners accept
//! an exit only after both pipes have ended; a beacon seat, which has no pipes, starts no process.
//! It may also be about to exit, so a check would sometimes fail a command that has succeeded. And
//! Linux could not make that check: there an exited process that nobody has reaped still counts.
//!
//! Of the Unix targets, only Linux and macOS are supported. Nothing builds or packages this CLI for
//! another one, and how such a target signals a process group has not been reviewed.

use eyre::{Report, Result, WrapErr as _, eyre};
use std::{
    io::{self, Write as _},
    process::{Child, ChildStderr, ChildStdout, Command, ExitStatus},
};
#[cfg(unix)]
use std::{
    process::ChildStdin,
    thread::sleep,
    time::{Duration, Instant},
};

#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
compile_error!("review how this target signals a process group, then add it to terminate_group");

/// How long a killed group may take to disappear before clean-up reports a survivor.
#[cfg(unix)]
const EXIT_LIMIT: Duration = Duration::from_secs(10);
/// How many signals in a row must find nobody running. See [`terminate_group`].
#[cfg(unix)]
const QUIET_PASSES: u32 = 2;
#[cfg(unix)]
const PASS_INTERVAL: Duration = Duration::from_millis(1);

/// The caller's ends of a child's output streams.
pub(crate) struct OutputPipes {
    pub(crate) stdout: ChildStdout,
    pub(crate) stderr: ChildStderr,
}

/// A child process that leads its own process group, and the only owner that can reap it.
///
/// The unreaped leader keeps its process ID, which is also the group ID, from being reused. So the
/// group can be signalled for as long as this value exists, even after the leader has exited.
/// Dropping the value kills the whole group and reaps the leader.
///
/// The value also keeps the leader's input. End of input means "complete" or "release" to many
/// children, so a child whose supervision failed must be killed before its input ends. Nobody else
/// can own the input, so it ends only by [`Self::end_input`] or after the group has been killed,
/// also when a caller panics.
pub(crate) struct OwnedProcessGroup {
    leader: Child,
    ended: bool,
}

impl OwnedProcessGroup {
    /// Start `command` as the leader of a new process group.
    pub(crate) fn spawn(command: &mut Command) -> io::Result<Self> {
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(command, 0);
        let leader = command.spawn()?;
        Ok(Self {
            leader,
            ended: false,
        })
    }

    /// Take the output pipes of a child that was started with a pipe for all three streams.
    pub(crate) fn take_output(&mut self) -> Result<OutputPipes> {
        let leader = &mut self.leader;
        match (
            leader.stdin.is_some(),
            leader.stdout.take(),
            leader.stderr.take(),
        ) {
            (true, Some(stdout), Some(stderr)) => Ok(OutputPipes { stdout, stderr }),
            _ => Err(eyre!("child standard stream pipe missing")),
        }
    }

    /// The input pipe of the leader, until [`Self::end_input`].
    #[cfg(unix)]
    pub(crate) fn input(&self) -> Option<&ChildStdin> {
        self.leader.stdin.as_ref()
    }

    /// Let the leader read the end of its input.
    pub(crate) fn end_input(&mut self) {
        drop(self.leader.stdin.take());
    }

    /// Return the leader's exit status if it has exited, without reaping it.
    #[cfg(unix)]
    pub(crate) fn exit_status(&mut self) -> io::Result<Option<ExitStatus>> {
        leader_exit_status(&self.leader)
    }

    /// Return the leader's exit status if it has exited.
    #[cfg(not(unix))]
    pub(crate) fn exit_status(&mut self) -> io::Result<Option<ExitStatus>> {
        self.leader.try_wait()
    }

    /// Run `supervise`. Then reap the leader, which must have exited by itself, or kill the group
    /// if `supervise` failed.
    pub(crate) fn supervise<T>(
        mut self,
        supervise: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        match supervise(&mut self) {
            Ok(value) => self.finish().map(|_| value),
            Err(error) => Err(self.fail(error)),
        }
    }

    /// Reap a leader that has exited by itself, without looking for descendants (see the module
    /// documentation). A leader that is still running is an error, and its group is killed.
    pub(crate) fn finish(mut self) -> Result<ExitStatus> {
        match self.exit_status() {
            Ok(Some(_)) => {}
            Ok(None) => return Err(self.fail(eyre!("owned child process is still running"))),
            Err(error) => {
                let error = Report::new(error).wrap_err("failed to poll owned child process");
                return Err(self.fail(error));
            }
        }
        self.ended = true;
        self.leader
            .wait()
            .wrap_err("failed to reap owned child process")
    }

    /// Kill the group because of `error`. Return `error`, followed by any clean-up failure.
    pub(crate) fn fail(self, error: Report) -> Report {
        match self.terminate() {
            Ok(_) => error,
            Err(cleanup) => eyre!("{error:#}; process clean-up also failed: {cleanup:#}"),
        }
    }

    /// Kill the whole group and reap the leader. An error means that a process of the group may
    /// still be running.
    pub(crate) fn terminate(mut self) -> Result<ExitStatus> {
        self.ended = true;
        terminate_group(&mut self.leader)
    }
}

impl Drop for OwnedProcessGroup {
    fn drop(&mut self) {
        if !self.ended
            && let Err(error) = terminate_group(&mut self.leader)
        {
            let _ = writeln!(
                io::stderr().lock(),
                "failed to clean up an owned process group: {error:#}"
            );
        }
    }
}

#[cfg(unix)]
fn leader_exit_status(leader: &Child) -> io::Result<Option<ExitStatus>> {
    use rustix::process::{Pid, WaitId, WaitIdOptions, waitid};
    use std::os::unix::process::ExitStatusExt as _;

    let status = waitid(
        WaitId::Pid(Pid::from_child(leader)),
        WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT,
    )?;
    Ok(status.map(|status| {
        ExitStatus::from_raw(match status.exit_status() {
            Some(code) => (code & 0xff) << 8,
            None => {
                status.terminating_signal().unwrap_or_default() | (i32::from(status.dumped()) << 7)
            }
        })
    }))
}

/// Kill every process in the group that the unreaped `leader` leads, then reap the leader.
///
/// Every signal is sent while the unreaped leader still holds the group ID, so none can reach an
/// unrelated group that reuses the ID later.
///
/// On macOS one signal is not enough. A process that a member is forking at that moment joins the
/// group without receiving the signal, and outlives it. So this function signals the group until
/// nobody in it is running. While the leader is unreaped, macOS reports exactly that: the signal
/// succeeds if it reached a running member, and fails with `EPERM` if only exited members are left.
/// Measured under load against children that never stop forking: in 10,000 terminations, 11,897
/// signals still reached a member after the leader had exited, and no `EPERM` was premature.
/// After the leader is reaped, the group is only probed. This function succeeds only when `ESRCH`
/// shows that the group is empty, so on macOS no process of the group is left when it succeeds.
///
/// On Linux a group signal also reaches a process that is being forked, so one signal is complete.
/// When this function succeeds, every member has been sent `SIGKILL` and the leader is reaped, but
/// a descendant may not have exited yet. Linux cannot show that the group is empty: a probe counts
/// exited processes that init has not reaped, and in some containers init never reaps them.
#[cfg(unix)]
fn terminate_group(leader: &mut Child) -> Result<ExitStatus> {
    use rustix::{
        io::Errno,
        process::{Pid, Signal, kill_process_group, test_kill_process_group},
    };

    let group = Pid::from_child(leader);
    let deadline = Instant::now() + EXIT_LIMIT;
    let survived = |who: &str, last: &dyn std::fmt::Debug| {
        eyre!(
            "{who} survived SIGKILL to process group {} for {EXIT_LIMIT:?} (last result: {last:?})",
            group.as_raw_nonzero()
        )
    };
    let mut quiet_passes = 0;
    while quiet_passes < QUIET_PASSES {
        let leader_exited = leader_exit_status(leader)
            .wrap_err("failed to poll owned child process before signalling its group")?
            .is_some();
        let signalled = kill_process_group(group, Signal::KILL);
        let nobody_running = match signalled {
            Ok(()) => cfg!(target_os = "linux"),
            Err(error) => cfg!(target_os = "macos") && error == Errno::PERM,
        };
        if leader_exited && nobody_running {
            quiet_passes += 1;
        } else {
            quiet_passes = 0;
            if signalled.is_err() {
                let _ = leader.kill();
            }
            if Instant::now() >= deadline {
                return Err(survived(
                    if leader_exited {
                        "a descendant of the owned child process"
                    } else {
                        "the owned child process"
                    },
                    &signalled,
                ));
            }
        }
        sleep(PASS_INTERVAL);
    }
    let status = leader
        .wait()
        .wrap_err("failed to reap owned child process")?;
    while cfg!(target_os = "macos") {
        let probe = test_kill_process_group(group);
        if probe == Err(Errno::SRCH) {
            break;
        }
        if Instant::now() >= deadline {
            return Err(survived("a descendant of the owned child process", &probe));
        }
        sleep(PASS_INTERVAL);
    }
    Ok(status)
}

#[cfg(not(unix))]
fn terminate_group(leader: &mut Child) -> Result<ExitStatus> {
    let killed = leader.kill();
    let status = leader
        .wait()
        .wrap_err("failed to reap owned child process")?;
    killed.wrap_err("failed to terminate owned child process")?;
    Ok(status)
}

#[cfg(all(test, unix))]
pub(crate) mod tests {
    use super::*;
    use std::{
        fs::{File, OpenOptions},
        io::{ErrorKind, Read as _},
        os::unix::{fs::OpenOptionsExt as _, process::ExitStatusExt as _},
        path::PathBuf,
        process::Stdio,
    };

    /// A chain of processes in one group: each member forks its successor and exits, so some
    /// signals meet a fork. Every member holds a FIFO open, and end of file on it shows that all
    /// of them are gone. A chain that survives ends by itself after a minute.
    pub(crate) struct ForkChain {
        _directory: tempfile::TempDir,
        fifo: PathBuf,
        reader: File,
    }

    impl ForkChain {
        /// The Python program of the chain. Its arguments are the FIFO and a text to print first.
        pub(crate) const PROGRAM: &str = "\
import os, sys, time
end = time.monotonic() + 60
os.write(os.open(sys.argv[1], os.O_WRONLY), b'r')
os.write(1, sys.argv[2].encode())
while time.monotonic() < end:
    if os.fork():
        os._exit(0)
";

        pub(crate) fn new() -> Self {
            let directory = tempfile::tempdir().expect("fork chain directory");
            let fifo = directory.path().join("alive");
            let made = Command::new("mkfifo").arg(&fifo).status();
            assert!(made.expect("run mkfifo").success());
            let reader = OpenOptions::new()
                .read(true)
                .custom_flags(
                    i32::try_from(rustix::fs::OFlags::NONBLOCK.bits()).expect("open flag"),
                )
                .open(&fifo)
                .expect("open the FIFO before the chain does");
            Self {
                _directory: directory,
                fifo,
                reader,
            }
        }

        pub(crate) fn fifo(&self) -> &str {
            self.fifo.to_str().expect("UTF-8 test path")
        }

        pub(crate) fn python_args(&self, first_output: &str) -> [String; 5] {
            ["-I", "-c", Self::PROGRAM, self.fifo(), first_output].map(str::to_owned)
        }

        /// Wait until the chain has started.
        pub(crate) fn wait_started(&mut self) {
            self.wait_for(&[b'r'], Duration::from_secs(60));
        }

        /// Require that every member has closed the FIFO.
        pub(crate) fn assert_ended(&mut self) {
            self.wait_for(&[], Duration::from_secs(10));
        }

        /// Wait for one read to return exactly `expected`: the start byte, or end of file.
        fn wait_for(&mut self, expected: &[u8], limit: Duration) {
            let deadline = Instant::now() + limit;
            loop {
                let mut byte = [0];
                match self.reader.read(&mut byte) {
                    Ok(count) if byte[..count] == *expected => return,
                    // Before the chain opens the FIFO, a read reports end of file.
                    Ok(0) => {}
                    Err(error) if error.kind() == ErrorKind::WouldBlock => {}
                    other => panic!("unexpected FIFO content: {other:?}"),
                }
                assert!(
                    Instant::now() < deadline,
                    "{}",
                    if expected.is_empty() {
                        "a member of the ended group still runs"
                    } else {
                        "the fork chain did not start"
                    }
                );
                sleep(PASS_INTERVAL);
            }
        }
    }

    fn shell(script: &str) -> OwnedProcessGroup {
        OwnedProcessGroup::spawn(Command::new("/bin/sh").args(["-c", script])).expect("start shell")
    }

    fn wait_exit(group: &mut OwnedProcessGroup) -> ExitStatus {
        loop {
            if let Some(status) = group.exit_status().expect("poll the leader") {
                return status;
            }
            sleep(PASS_INTERVAL);
        }
    }

    #[test]
    fn termination_and_drop_leave_no_descendant_that_was_being_forked() {
        let mut chain = ForkChain::new();
        for round in 0..60 {
            let group = OwnedProcessGroup::spawn(
                Command::new("/usr/bin/python3")
                    .args(chain.python_args(""))
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null()),
            )
            .expect("start the chain");
            chain.wait_started();
            sleep(Duration::from_micros(1_000 + 700 * (round % 30)));
            if round % 2 == 0 {
                group.terminate().expect("terminate the whole group");
            } else {
                drop(group);
            }
            chain.assert_ended();
        }
    }

    #[test]
    fn polling_reports_the_status_and_keeps_the_leader() {
        for (script, code, signal) in [("exit 7", Some(7), None), ("kill -9 $$", None, Some(9))] {
            for finish in [true, false] {
                let mut group = shell(script);
                let observed = wait_exit(&mut group);
                assert_eq!((observed.code(), observed.signal()), (code, signal));
                let reaped = if finish {
                    group.finish()
                } else {
                    group.terminate()
                };
                assert_eq!(reaped.expect("the leader is still ours to reap"), observed);
            }
        }
    }

    #[test]
    fn a_missing_pipe_is_an_error_that_does_not_end_the_input() {
        let mut command = Command::new("/bin/cat");
        command.stdin(Stdio::piped()).stdout(Stdio::null());
        let mut group = OwnedProcessGroup::spawn(&mut command).expect("start cat");
        let error = group.take_output().err().expect("stdout is not a pipe");
        assert_eq!(error.to_string(), "child standard stream pipe missing");
        assert!(group.input().is_some(), "the input ended first");
    }

    #[test]
    fn a_panic_kills_the_group_before_its_input_ends() {
        let directory = tempfile::tempdir().expect("marker directory");
        let finished = directory.path().join("finished");
        for round in 0..60 {
            let unwound = std::panic::catch_unwind(|| {
                let mut command = Command::new("/bin/sh");
                command
                    .args(["-c", "echo; read -r _; : > \"$0\""])
                    .arg(&finished)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped());
                let mut group = OwnedProcessGroup::spawn(&mut command).expect("start shell");
                let mut output = group.take_output().expect("three pipes");
                let mut started = [0];
                output.stdout.read_exact(&mut started).expect("shell runs");
                // Unwind without a panic message, once from this frame and once from supervision.
                if round % 2 == 0 {
                    std::panic::resume_unwind(Box::new(()));
                }
                group.supervise(|_| -> Result<()> { std::panic::resume_unwind(Box::new(())) })
            });
            assert!(unwound.is_err(), "the supervisor did not unwind");
            assert!(!finished.exists(), "the shell saw the end of its input");
        }
    }

    #[test]
    fn supervision_returns_the_original_error_and_refuses_a_running_leader() {
        let error = shell("exec sleep 60")
            .supervise(|_| Err::<(), _>(eyre!("original")))
            .expect_err("the supervisor failed");
        assert_eq!(error.to_string(), "original");

        let error = shell("exec sleep 60")
            .supervise(|_| Ok(()))
            .expect_err("the leader has not exited");
        assert_eq!(error.to_string(), "owned child process is still running");

        let value = shell("exit 0").supervise(|group| {
            wait_exit(group);
            Ok(5)
        });
        assert_eq!(value.expect("the leader exited by itself"), 5);
    }
}
