//! Ask the selected daemon whether it accepts a generation before anything starts.
//!
//! A frontend and daemon built from different sources otherwise fail much later, with the cause
//! buried in a validator log. `--check-config` is read-only and never binds a port.
//! `--check-replay` re-executes a copy of a stopped validator's ledger and never writes it.

use super::{Error, Result, RootKind, runtime};
use std::{
    io::Read,
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Stdio},
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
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
    command.arg("--check-config").arg("--json");
    let (status, stdout, stderr) = run_bounded(command, deadline, timeout)?;
    Ok(interpret(
        status.success(),
        &status.to_string(),
        &stdout,
        &stderr,
    ))
}

/// Run `iroha3d --check-replay` on one stopped validator's exact configuration.
///
/// The daemon copies that validator's store, restores its newest snapshot (or re-executes signed
/// genesis) and re-executes every later block against its certificate, exactly as its next
/// start would; the store itself is only read. Returns why this daemon does not reproduce the
/// ledger, or `None` when every replayed block reproduced its certified result or the store holds
/// no blocks yet. The copy lives in a private scratch directory removed afterwards, also when the
/// deadline stops the daemon.
///
/// # Errors
/// The scratch directory or daemon could not be created, spawned or observed, or `deadline`
/// passed (`Error::Timeout(timeout)`).
pub(super) fn replay_refusal(
    daemon: &Path,
    config: &Path,
    root_kind: &RootKind,
    deadline: Instant,
    timeout: Duration,
) -> Result<Option<String>> {
    let scratch = Scratch::create()?;
    let mut command = runtime::daemon_command(daemon, config, root_kind)?;
    command.arg("--check-replay");
    // The daemon places its temporary store copy in the platform temporary directory.
    for variable in ["TMPDIR", "TMP", "TEMP"] {
        command.env(variable, scratch.path());
    }
    let (status, stdout, stderr) = run_bounded(command, deadline, timeout)?;
    drop(scratch);
    Ok(interpret_replay(
        status.success(),
        &status.to_string(),
        &stdout,
        &stderr,
    ))
}

/// Spawn `command` with captured output and wait for it until `deadline`, killing it then.
fn run_bounded(
    mut command: Command,
    deadline: Instant,
    timeout: Duration,
) -> Result<(ExitStatus, Vec<u8>, Vec<u8>)> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let stdout = read_in_background(child.stdout.take());
    let stderr = read_in_background(child.stderr.take());
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break Some(status);
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        thread::sleep(POLL);
    };
    let (stdout, stderr) = (finish(stdout), finish(stderr));
    status
        .map(|status| (status, stdout, stderr))
        .ok_or(Error::Timeout(timeout))
}

/// An owner-only directory under the platform temporary directory, removed with its contents.
struct Scratch(PathBuf);

impl Scratch {
    fn create() -> Result<Self> {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos());
        let path = std::env::temp_dir().join(format!(
            "kagami-check-replay-{}-{nonce}",
            std::process::id()
        ));
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        // A fresh name only: an existing entry is never adopted or cleared.
        builder.create(&path)?;
        Ok(Self(path))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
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

fn finish(reader: JoinHandle<Vec<u8>>) -> Vec<u8> {
    reader.join().unwrap_or_default()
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

/// Read the one-line `--check-replay` report: a `matched` replay and an `empty` store (nothing
/// to reproduce yet) accept; anything else refuses with the daemon's deepest diagnostic.
fn interpret_replay(succeeded: bool, exit: &str, stdout: &[u8], stderr: &[u8]) -> Option<String> {
    // Standard output ends with the report line.
    let report = String::from_utf8_lossy(stdout);
    let outcome = report
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .and_then(|line| norito::json::from_str::<norito::json::Value>(line).ok())
        .and_then(|report| {
            report
                .get("outcome")
                .and_then(norito::json::Value::as_str)
                .map(str::to_owned)
        });
    match outcome.as_deref() {
        Some("matched") if succeeded => None,
        Some("empty") => None,
        Some(other) => Some(
            last_diagnostic(stderr)
                .unwrap_or_else(|| format!("iroha3d reported the replay as `{other}`")),
        ),
        None if succeeded => Some("iroha3d did not print a readable --check-replay report".into()),
        None => Some(
            last_diagnostic(stderr)
                .or_else(|| last_diagnostic(stdout))
                .unwrap_or_else(|| format!("iroha3d exited without a diagnostic ({exit})")),
        ),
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
    fn replay_accepts_only_a_matched_or_empty_report() {
        let matched = b"progress\n{\"tip_height\":9,\"outcome\":\"matched\"}\n";
        assert_eq!(interpret_replay(true, "0", matched, b""), None);
        // A never-started validator has nothing to reproduce; the daemon still exits nonzero.
        assert_eq!(
            interpret_replay(false, "1", b"{\"outcome\":\"empty\"}\n", b"no blocks\n"),
            None
        );
        let diverged = b"{\"outcome\":\"diverged\"}\n";
        let summary = "Error: replay\n\
            \u{2570}\u{2500}\u{25b6} block 7 does not reproduce its certified result: root a != b\n";
        assert_eq!(
            interpret_replay(false, "1", diverged, summary.as_bytes()),
            Some("block 7 does not reproduce its certified result: root a != b".into())
        );
        assert_eq!(
            interpret_replay(false, "1", b"{\"outcome\":\"missing_history\"}", b""),
            Some("iroha3d reported the replay as `missing_history`".into())
        );
        // A matched report from a failed process is not a qualification.
        assert!(interpret_replay(false, "1", matched, b"late failure\n").is_some());
        assert_eq!(
            interpret_replay(true, "0", b"not a report", b""),
            Some("iroha3d did not print a readable --check-replay report".into())
        );
        assert_eq!(
            interpret_replay(false, "2", b"", b"cannot open Kura store\n"),
            Some("cannot open Kura store".into())
        );
    }

    #[test]
    fn long_causes_are_bounded() {
        let long = "x".repeat(MAX_REASON_CHARS * 2);
        let reason = interpret(false, "1", b"", long.as_bytes()).unwrap();
        assert_eq!(reason.chars().count(), MAX_REASON_CHARS);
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
