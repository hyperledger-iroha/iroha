//! Runs the privileged Sora VPN controller.
use std::process::ExitCode;

#[cfg(unix)]
mod controller;

#[cfg(target_os = "linux")]
fn main() -> ExitCode {
    controller::run()
}

/// The controller needs the tunnel interface, the control groups and the process handles of Linux.
#[cfg(not(target_os = "linux"))]
fn main() -> ExitCode {
    eprintln!("sora-vpn-controller requires Linux");
    ExitCode::FAILURE
}
