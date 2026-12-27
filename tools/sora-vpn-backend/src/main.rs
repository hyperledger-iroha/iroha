//! Runs the privileged relay-side Sora VPN exit backend.
use std::process::ExitCode;

#[cfg(unix)]
#[tokio::main(flavor = "multi_thread")]
async fn main() -> ExitCode {
    use clap::Parser as _;
    match sora_vpn_backend::daemon::run(sora_vpn_backend::daemon::Cli::parse()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

/// Unix peer credentials and durable replay custody are required, so nothing is opened here.
#[cfg(not(unix))]
fn main() -> ExitCode {
    eprintln!("sora-vpn-backend requires a Unix host");
    ExitCode::FAILURE
}
