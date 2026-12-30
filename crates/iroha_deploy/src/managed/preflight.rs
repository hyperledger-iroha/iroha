//! Ask the selected daemon whether it accepts a generation before anything starts.
//!
//! A frontend and daemon built from different sources otherwise fail much later, with the cause
//! buried in a validator log. `--check-config` is read-only and never binds a port.

use super::{Error, Result, RootKind, runtime};
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const POLL: Duration = Duration::from_millis(50);
// A reason is one line of a larger message; the daemon's report stays available by rerunning it.
const MAX_REASON_CHARS: usize = 300;

/// Run `iroha3d --check-config --json` on one exact peer configuration.
///
/// Returns why the daemon refused it, or `None` when it reported the configuration ready.
///
/// # Errors
/// The daemon could not be spawned or observed, or `deadline` passed. Running out of time says
/// nothing about the configuration, so it is reported as `Error::Timeout(timeout)`.
pub(super) fn daemon_refusal(
    daemon: &Path,
    config: &Path,
    root_kind: &RootKind,
    deadline: Instant,
    timeout: Duration,
) -> Result<Option<String>> {
    let mut command = runtime::daemon_command(daemon, config, root_kind)?;
    command.stdin(Stdio::null());
    DaemonCheck::spawn(command, config.to_owned())?.check(config, deadline, timeout)
}

/// A read-only check owned by the operation holding the generation lock. The
/// fresh path can build the daemon's immutable catalog during genesis signing.
/// No validator, listener handoff or configuration read is authorized by spawn.
pub(super) struct DaemonCheck {
    child: Child,
    config: PathBuf,
}

impl DaemonCheck {
    /// Peer zero's final directory does not exist until atomic publication.
    /// Start in its parent and let the daemon enter it after the pipe handoff.
    pub(super) fn prepare_global(daemon: &Path, directory: &Path) -> Result<Self> {
        let config = directory
            .join(super::generation::DIRECTORY)
            .join("peer0.toml");
        let mut command = runtime::daemon_command(daemon, &config, &RootKind::Global)?;
        command
            .current_dir(directory)
            .arg("--managed-wait-for-generation")
            .stdin(Stdio::piped());
        Self::spawn(command, config)
    }

    fn spawn(mut command: Command, config: PathBuf) -> Result<Self> {
        let child = command
            .arg("--check-config")
            .arg("--json")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        Ok(Self { child, config })
    }

    /// Release only the check for the exact published path, then require the
    /// ordinary successful exit and Ready report within the original budget.
    pub(super) fn check(
        mut self,
        published: &Path,
        deadline: Instant,
        timeout: Duration,
    ) -> Result<Option<String>> {
        if published.as_os_str() != self.config.as_os_str() {
            return Err(Error::Invalid(
                "preflight configuration path changed".into(),
            ));
        }
        if Instant::now() >= deadline {
            return Err(Error::Timeout(timeout));
        }
        let released = match self.child.stdin.take() {
            // A single byte followed by EOF. Keep an early refusal's diagnostics,
            // but never accept a success from a child that missed publication.
            Some(mut gate) => self.child.try_wait()?.is_none() && gate.write_all(&[1]).is_ok(),
            None => true,
        };
        let readers = [
            read_in_background(self.child.stdout.take()),
            read_in_background(self.child.stderr.take()),
        ];
        let status = loop {
            if Instant::now() >= deadline {
                break Err(Error::Timeout(timeout));
            }
            match self.child.try_wait() {
                Ok(Some(status)) if readers.iter().all(JoinHandle::is_finished) => {
                    break Ok(status);
                }
                Err(error) => break Err(Error::from(error)),
                _ => {}
            }
            thread::sleep(POLL.min(deadline.saturating_duration_since(Instant::now())));
        };
        // Reap the owned child even if observation failed. A descendant could
        // still hold a pipe open past the deadline, so only join finished readers.
        drop(self);
        let output = finish(readers);
        let status = status?;
        let [stdout, stderr] = output.ok_or(Error::Timeout(timeout))?;
        if Instant::now() >= deadline {
            return Err(Error::Timeout(timeout));
        }
        if status.success() && !released {
            return Ok(Some("iroha3d exited before generation publication".into()));
        }
        Ok(interpret(
            status.success(),
            &status.to_string(),
            &stdout,
            &stderr,
        ))
    }
}

impl Drop for DaemonCheck {
    fn drop(&mut self) {
        // Preparation, publication and context binding may each fail before
        // check(). Reap only this operation's own child on every early return.
        drop(self.child.stdin.take());
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

fn read_in_background(stream: Option<impl Read + Send + 'static>) -> JoinHandle<Vec<u8>> {
    thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(mut stream) = stream {
            // A truncated diagnostic is still a refusal; the exit status decides the outcome.
            let _ = stream.read_to_end(&mut bytes);
        }
        bytes
    })
}

fn finish(readers: [JoinHandle<Vec<u8>>; 2]) -> Option<[Vec<u8>; 2]> {
    // Collect both outcomes before resuming a worker panic. A missing stream
    // can never turn a partial or failed check into a successful Ready report.
    let joined = readers.map(|reader| reader.is_finished().then(|| reader.join()));
    let [stdout, stderr] = joined.map(|outcome| {
        outcome.map(|result| result.unwrap_or_else(|payload| std::panic::resume_unwind(payload)))
    });
    Some([stdout?, stderr?])
}

fn interpret(succeeded: bool, exit: &str, stdout: &[u8], stderr: &[u8]) -> Option<String> {
    if !succeeded {
        return Some(
            last_diagnostic(stderr)
                .or_else(|| last_diagnostic(stdout))
                .unwrap_or_else(|| format!("iroha3d exited without a diagnostic ({exit})")),
        );
    }
    let status = norito::json::from_slice::<norito::json::Value>(stdout)
        .ok()
        .and_then(|report| {
            report
                .get("status")
                .and_then(norito::json::Value::as_str)
                .map(str::to_owned)
        });
    match status.as_deref() {
        Some("ready") => None,
        Some(other) => Some(format!("iroha3d reported the configuration as `{other}`")),
        None => Some("iroha3d did not print a readable --check-config report".into()),
    }
}

/// The deepest line of a report tree is its cause. Advice after the first `; ` is written for
/// operators copying configuration between nodes, which never applies to a generated network.
fn last_diagnostic(bytes: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(bytes);
    let line = text
        .lines()
        .rev()
        .map(|line| line.trim_start_matches(|c: char| c.is_whitespace() || "│├╰╴─▶".contains(c)))
        .find(|line| !line.is_empty())?;
    let cause = line.split("; ").next().unwrap_or(line).trim_end();
    Some(cause.chars().take(MAX_REASON_CHARS).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ready_report_cannot_hide_a_reader_panic() {
        let readers = [
            read_in_background(Some(&br#"{"status":"ready"}"#[..])),
            thread::spawn(|| std::panic::panic_any(42_u32)),
        ];
        while !readers.iter().all(JoinHandle::is_finished) {
            thread::yield_now();
        }
        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| finish(readers)))
            .expect_err("stderr reader panic must propagate");
        assert_eq!(panic.downcast_ref::<u32>(), Some(&42));
    }

    #[test]
    fn ready_report_accepts_and_other_statuses_refuse() {
        assert_eq!(interpret(true, "0", br#"{"status":"ready"}"#, b""), None);
        assert_eq!(
            interpret(true, "0", br#"{"status":"pending"}"#, b""),
            Some("iroha3d reported the configuration as `pending`".into())
        );
        assert_eq!(
            interpret(true, "0", b"not json", b""),
            Some("iroha3d did not print a readable --check-config report".into())
        );
    }

    #[test]
    fn failure_reports_the_deepest_cause_without_operator_advice() {
        let report = "Configuration error\n\
            ├╴native genesis execution failed\n\
            │\n\
            ╰─▶ Signed genesis policy mismatch: execution a != b; copy them from the network\n";
        assert_eq!(
            interpret(false, "1", b"", report.as_bytes()),
            Some("Signed genesis policy mismatch: execution a != b".into())
        );
        assert_eq!(
            interpret(
                false,
                "2",
                b"",
                b"error: unexpected argument '--check-config' found\n\n"
            ),
            Some("error: unexpected argument '--check-config' found".into())
        );
    }

    #[test]
    fn failure_without_stderr_falls_back_to_stdout_then_a_fixed_message() {
        assert_eq!(
            interpret(false, "1", b"from stdout\n", b""),
            Some("from stdout".into())
        );
        assert_eq!(
            interpret(false, "signal: 9 (SIGKILL)", b"", b" \n"),
            Some("iroha3d exited without a diagnostic (signal: 9 (SIGKILL))".into())
        );
    }

    #[test]
    fn long_causes_are_bounded() {
        let long = "x".repeat(MAX_REASON_CHARS * 2);
        let reason = interpret(false, "1", b"", long.as_bytes()).unwrap();
        assert_eq!(reason.chars().count(), MAX_REASON_CHARS);
    }

    #[cfg(unix)]
    fn staged_probe(directory: &Path, body: &str) -> DaemonCheck {
        let daemon = directory.join("check");
        std::fs::write(&daemon, format!("#!/bin/sh\nset -eu\n{body}\n")).unwrap();
        std::fs::set_permissions(&daemon, std::os::unix::fs::PermissionsExt::from_mode(0o700))
            .unwrap();
        DaemonCheck::prepare_global(&daemon, directory).unwrap()
    }

    #[cfg(unix)]
    #[test]
    fn managed_generation_check_waits_for_the_exact_published_config() {
        let temp = tempfile::tempdir().unwrap();
        let directory = temp.path();
        let config = directory.join("generation/peer0.toml");
        let timeout = Duration::from_secs(10);
        let deadline = Instant::now() + timeout;
        let probe = staged_probe(
            directory,
            r#"
            test "$1" = --config
            test "$3" = --managed-wait-for-generation
            test "$4" = --check-config
            test "$5" = --json
            test ! -e "$2"
            touch prepared
            test "$(cat)" = "$(printf '\001')"
            test "$(cat "$2")" = published
            printf '{"status":"ready"}'
        "#,
        );
        while !directory.join("prepared").exists() {
            assert!(Instant::now() < deadline, "daemon never entered preflight");
            thread::sleep(Duration::from_millis(5));
        }
        std::fs::create_dir(config.parent().unwrap()).unwrap();
        std::fs::write(&config, "published").unwrap();
        assert_eq!(probe.check(&config, deadline, timeout).unwrap(), None);
    }

    #[cfg(unix)]
    #[test]
    fn managed_generation_rejects_early_success_and_preserves_daemon_refusal() {
        let temp = tempfile::tempdir().unwrap();
        let directory = temp.path();
        let config = directory.join("generation/peer0.toml");
        let timeout = Duration::from_secs(10);
        for (body, reason) in [
            (
                r#"printf '{"status":"ready"}'"#,
                "iroha3d exited before generation publication",
            ),
            ("echo 'invalid genesis' >&2; exit 1", "invalid genesis"),
        ] {
            let mut probe = staged_probe(directory, body);
            let deadline = Instant::now() + timeout;
            while probe.child.try_wait().unwrap().is_none() {
                assert!(Instant::now() < deadline);
                thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(
                probe.check(&config, deadline, timeout).unwrap().as_deref(),
                Some(reason)
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn managed_generation_cancels_without_releasing_a_replaced_or_late_config() {
        let temp = tempfile::tempdir().unwrap();
        let directory = temp.path();
        let config = directory.join("generation/peer0.toml");
        let timeout = Duration::from_secs(10);
        let body = r#"if test -n "$(cat)"; then touch released; fi"#;
        let check = staged_probe(directory, body);
        assert!(matches!(
            check.check(
                &config.with_file_name("peer1.toml"),
                Instant::now() + timeout,
                timeout
            ),
            Err(Error::Invalid(_))
        ));
        let check = staged_probe(directory, body);
        assert!(matches!(
            check.check(&config, Instant::now(), timeout),
            Err(Error::Timeout(value)) if value == timeout
        ));
        drop(staged_probe(directory, body));
        assert!(!directory.join("released").exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_daemon_that_cannot_be_run_is_an_error_and_a_hung_one_is_bounded() {
        let temporary = tempfile::tempdir().unwrap();
        let config = temporary.path().join("peer0.toml");
        std::fs::write(&config, "").unwrap();
        let missing = temporary.path().join("missing");
        let far = Instant::now() + Duration::from_secs(30);
        let budget = Duration::from_secs(30);
        assert!(daemon_refusal(&missing, &config, &RootKind::Global, far, budget).is_err());

        let sleeper = temporary.path().join("sleeper");
        std::fs::write(&sleeper, "#!/bin/sh\nexec sleep 30\n").unwrap();
        std::fs::set_permissions(
            &sleeper,
            std::os::unix::fs::PermissionsExt::from_mode(0o700),
        )
        .unwrap();
        let started = Instant::now();
        let error = daemon_refusal(
            &sleeper,
            &config,
            &RootKind::Global,
            started + Duration::from_millis(200),
            budget,
        )
        .unwrap_err();
        assert!(matches!(error, Error::Timeout(value) if value == budget));
        assert!(started.elapsed() < Duration::from_secs(10));
    }
}
