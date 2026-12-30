#![deny(unsafe_code)]
use iroha_python_rs::privacy_wallet_worker::run_pipe_session;
use std::io::{self, BufWriter, Read};
use std::process::ExitCode;
use zeroize::Zeroizing;
#[cfg(all(unix, not(target_os = "haiku")))]
fn harden_process() -> Result<(), ()> {
    rustix::process::setrlimit(
        rustix::process::Resource::Core,
        rustix::process::Rlimit {
            current: Some(0),
            maximum: Some(0),
        },
    )
    .map_err(|_| ())?;
    #[cfg(target_os = "linux")]
    rustix::process::set_dumpable_behavior(rustix::process::DumpableBehavior::NotDumpable)
        .map_err(|_| ())?;
    Ok(())
}
#[cfg(any(not(unix), target_os = "haiku"))]
fn harden_process() -> Result<(), ()> {
    Err(())
}
// A buffered stdin can retain the session and wrapping keys after the
// authenticated frame is wiped. Read directly into the zeroizing buffers.
#[cfg(unix)]
fn private_input() -> io::Result<std::fs::File> {
    use std::os::fd::AsFd;
    io::stdin()
        .as_fd()
        .try_clone_to_owned()
        .map(std::fs::File::from)
}
#[cfg(not(unix))]
fn private_input() -> io::Result<std::fs::File> {
    Err(io::ErrorKind::Unsupported.into())
}
fn main() -> ExitCode {
    if harden_process().is_err() {
        eprintln!("privacy wallet worker startup hardening failed");
        return ExitCode::from(63);
    }
    let Ok(mut input) = private_input() else {
        eprintln!("privacy wallet worker startup failed: missing private input");
        return ExitCode::from(64);
    };
    let mut output = BufWriter::new(io::stdout().lock());
    let mut auth_key = Zeroizing::new([0_u8; 32]);
    if input.read_exact(&mut auth_key[..]).is_err() || auth_key.iter().all(|byte| *byte == 0) {
        eprintln!("privacy wallet worker startup failed: missing authentication key");
        return ExitCode::from(64);
    }
    if let Err(error) = run_pipe_session(&mut input, &mut output, auth_key) {
        eprintln!("privacy wallet worker terminated: {}", error.message());
        return ExitCode::from(70);
    }
    ExitCode::SUCCESS
}
