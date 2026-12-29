//! Check refusal and panic diagnostics in the separate Taira adoption processes.

#![cfg(any(feature = "seat-sign", feature = "cut-run"))]

use std::{io, process::Command};

fn closed_stderr() -> io::PipeWriter {
    let (reader, writer) = io::pipe().unwrap();
    drop(reader);
    writer
}

fn check_diagnostics(bin: &str) {
    let refusal = Command::new(bin).stderr(closed_stderr()).status().unwrap();
    assert_eq!(refusal.code(), Some(1), "usage refusal from {bin}");

    #[cfg(all(unix, panic = "unwind"))]
    {
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt as _};

        // A non-Unicode argument makes std::env::args panic before any file is read.
        let mut command = Command::new(bin);
        command.arg(OsStr::from_bytes(b"invalid-\xff"));
        let observed = command.output().unwrap();
        assert!(!observed.status.success());
        assert!(observed.status.code().is_some(), "aborted in {bin}");
        assert_eq!(observed.stderr, b"refused: internal error\n");
        let closed = command.stderr(closed_stderr()).status().unwrap();
        assert_eq!(closed, observed.status, "panic with closed stderr in {bin}");
    }
}

#[cfg(feature = "seat-sign")]
#[test]
fn seat_signer_reports_failures_even_if_stderr_closes() {
    check_diagnostics(env!("CARGO_BIN_EXE_taira-seat-sign"));
}

#[cfg(feature = "cut-run")]
#[test]
fn cut_runner_reports_failures_even_if_stderr_closes() {
    check_diagnostics(env!("CARGO_BIN_EXE_taira-cut-run"));
}
