//! Reads and writes on pipes that end at a deadline.

use std::{
    fs, io,
    io::{Read, Write as _},
    os::fd::{AsFd, AsRawFd as _},
    time::{Duration, Instant},
};

use zeroize::Zeroizing;

use crate::controller::error::{ControllerError, invalid, refused};

/// Time to receive or hand over a connect payload.
pub(crate) const INPUT_TIMEOUT: Duration = Duration::from_secs(10);
/// Limit of a connect payload. The network worker checks the limits of its fields.
pub(crate) const MAX_PAYLOAD_BYTES: usize = 1024 * 1024;
/// What is kept of the report of a process. The rest cannot be necessary to understand it.
const MAX_REPORT_BYTES: usize = 4 * 1024;

/// Read a connect payload from the standard input. The bytes stay opaque to this process.
pub(crate) fn read_payload() -> Result<Zeroizing<Vec<u8>>, ControllerError> {
    let payload = read_until(
        io::stdin(),
        MAX_PAYLOAD_BYTES,
        Instant::now() + INPUT_TIMEOUT,
        "the connect payload",
    )?;
    if payload.is_empty() {
        return Err(ControllerError::MissingPayload);
    }
    Ok(payload)
}

/// Read up to the end of the input.
fn read_until(
    input: impl AsFd,
    max_bytes: usize,
    deadline: Instant,
    label: &str,
) -> Result<Zeroizing<Vec<u8>>, ControllerError> {
    // A buffered reader would keep a copy of the secrets.
    let mut input = fs::File::from(input.as_fd().try_clone_to_owned()?);
    let mut bytes = Zeroizing::new(vec![0_u8; max_bytes + 1]);
    let mut length = 0;
    loop {
        if length > max_bytes {
            return invalid(format!("{label} exceeds the limit of {max_bytes} bytes"));
        }
        wait_until_ready(&input, nix::libc::POLLIN, deadline, label)?;
        match input.read(&mut bytes[length..]) {
            Ok(0) => break,
            Ok(count) => length += count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error.into()),
        }
    }
    bytes.truncate(length);
    Ok(bytes)
}

/// Write everything into the pipe of a child process.
pub(crate) fn write_until(
    pipe: &std::process::ChildStdin,
    bytes: &[u8],
    deadline: Instant,
    label: &str,
) -> Result<(), ControllerError> {
    set_non_blocking(pipe)?;
    let mut pipe = pipe;
    let mut written = 0;
    while written < bytes.len() {
        wait_until_ready(pipe, nix::libc::POLLOUT, deadline, label)?;
        match pipe.write(&bytes[written..]) {
            Ok(0) => return Err(io::Error::from(io::ErrorKind::WriteZero).into()),
            Ok(count) => written += count,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                ) => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

pub(crate) fn set_non_blocking(descriptor: &impl AsFd) -> io::Result<()> {
    let descriptor = descriptor.as_fd().as_raw_fd();
    // SAFETY: the descriptor stays open for both calls, which only read and change its flags.
    let is_set = unsafe {
        let flags = nix::libc::fcntl(descriptor, nix::libc::F_GETFL);
        flags >= 0
            && nix::libc::fcntl(
                descriptor,
                nix::libc::F_SETFL,
                flags | nix::libc::O_NONBLOCK,
            ) >= 0
    };
    if is_set {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Read what an ended process wrote about its failure. Nobody can write to the pipe any more.
///
/// The process may not be trustworthy, so only harmless characters of its text are kept.
pub(crate) fn read_report(pipe: impl Read) -> Option<String> {
    let mut bytes = Vec::new();
    // Whatever arrived before an error is still worth showing.
    let _ = pipe.take(MAX_REPORT_BYTES as u64).read_to_end(&mut bytes);
    let text: String = String::from_utf8_lossy(&bytes)
        .trim()
        .chars()
        .map(|character| match character {
            ' '..='~' => character,
            '\n' | '\t' => ' ',
            _ => '?',
        })
        .collect();
    (!text.is_empty()).then_some(text)
}

fn wait_until_ready(
    descriptor: impl AsFd,
    events: nix::libc::c_short,
    deadline: Instant,
    label: &str,
) -> Result<(), ControllerError> {
    if wait_for(descriptor, events, deadline)? {
        Ok(())
    } else {
        refused(format!("timed out while transferring {label}"))
    }
}

/// Wait until a descriptor can be used without blocking, or until its other end is gone. The
/// result is false at the deadline.
pub(crate) fn wait_for(
    descriptor: impl AsFd,
    events: nix::libc::c_short,
    deadline: Instant,
) -> io::Result<bool> {
    let mut poll = nix::libc::pollfd {
        fd: descriptor.as_fd().as_raw_fd(),
        events,
        revents: 0,
    };
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Ok(false);
        }
        // SAFETY: `poll` is one valid entry for the duration of the call.
        match unsafe { nix::libc::poll(&raw mut poll, 1, poll_timeout(remaining)) } {
            0 => {}
            count if count > 0 => return Ok(true),
            _ => {
                let error = io::Error::last_os_error();
                if error.kind() != io::ErrorKind::Interrupted {
                    return Err(error);
                }
            }
        }
    }
}

/// Whole milliseconds for `poll`, rounded up so that a short rest does not become a busy loop.
fn poll_timeout(remaining: Duration) -> nix::libc::c_int {
    nix::libc::c_int::try_from(remaining.as_micros().div_ceil(1_000))
        .unwrap_or(nix::libc::c_int::MAX)
}

#[cfg(test)]
mod tests {
    use std::{
        os::unix::net::UnixStream,
        process::{Command, Stdio},
    };

    use super::*;

    const LABEL: &str = "the test input";

    fn soon() -> Instant {
        Instant::now() + Duration::from_secs(20)
    }

    #[test]
    fn input_ends_with_the_writer_or_at_its_limit() {
        for (sent, limit, accepted) in [(0, 10, true), (10, 10, true), (11, 10, false)] {
            let (reader, mut writer) = UnixStream::pair().expect("sockets");
            writer.write_all(&vec![7; sent]).expect("write");
            drop(writer);
            let read = read_until(&reader, limit, soon(), LABEL);
            assert_eq!(read.is_ok(), accepted, "{sent} of {limit} bytes");
            if let Ok(bytes) = read {
                assert_eq!(*bytes, vec![7; sent]);
            }
        }
    }

    #[test]
    fn a_silent_writer_ends_the_read_at_the_deadline() {
        let (reader, mut writer) = UnixStream::pair().expect("sockets");
        writer.write_all(b"part").expect("write");
        let started = Instant::now();
        let deadline = started + Duration::from_millis(50);
        assert!(read_until(&reader, 10, deadline, LABEL).is_err());
        assert!(started.elapsed() >= Duration::from_millis(50));
    }

    #[test]
    fn a_payload_larger_than_the_pipe_reaches_the_child() {
        let mut child = Command::new("/usr/bin/wc")
            .arg("-c")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("child");
        let payload = vec![7; MAX_PAYLOAD_BYTES];
        let pipe = child.stdin.take().expect("pipe");
        write_until(&pipe, &payload, soon(), LABEL).expect("write");
        drop(pipe);
        let output = child.wait_with_output().expect("output");
        let count = String::from_utf8(output.stdout).expect("text");
        assert_eq!(count.trim(), MAX_PAYLOAD_BYTES.to_string());
    }

    #[test]
    fn a_child_that_does_not_read_ends_the_write_at_the_deadline() {
        let mut child = Command::new("/bin/sleep")
            .arg("60")
            .stdin(Stdio::piped())
            .spawn()
            .expect("child");
        let payload = vec![7; MAX_PAYLOAD_BYTES];
        let pipe = child.stdin.take().expect("pipe");
        let deadline = Instant::now() + Duration::from_millis(50);
        assert!(write_until(&pipe, &payload, deadline, LABEL).is_err());
        child.kill().expect("kill");
        child.wait().expect("wait");
        // A child that is gone is an error at once, not at the deadline.
        assert!(matches!(
            write_until(&pipe, &payload, soon(), LABEL),
            Err(ControllerError::Io(_))
        ));
    }

    #[test]
    fn a_report_is_short_and_harmless() {
        assert_eq!(read_report(&b""[..]), None);
        assert_eq!(read_report(&b" \n"[..]), None);
        assert_eq!(
            read_report(&b"the relay is gone\n"[..]).as_deref(),
            Some("the relay is gone")
        );
        let hostile = "one\ntwo\u{1b}[2J \u{fc}".as_bytes();
        assert_eq!(read_report(hostile).as_deref(), Some("one two?[2J ?"));
        let long = vec![b'x'; 2 * MAX_REPORT_BYTES];
        let report = read_report(long.as_slice()).expect("report");
        assert_eq!(report.len(), MAX_REPORT_BYTES);
    }

    #[test]
    fn a_wait_is_rounded_up() {
        assert_eq!(poll_timeout(Duration::from_nanos(1_000)), 1);
        assert_eq!(poll_timeout(Duration::from_millis(5)), 5);
        assert_eq!(poll_timeout(Duration::MAX), nix::libc::c_int::MAX);
    }
}
