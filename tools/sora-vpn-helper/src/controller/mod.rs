//! Program that sets up the paid VPN on a Linux host.
//!
//! It is installed with the set-user-ID bit and runs as three processes. Each has only the rights
//! that it needs:
//!
//! 1. An action of the user, such as `connect`. It starts the supervisor and waits for the result.
//! 2. The supervisor. It has root rights, owns the interface, the routes and the saved state, and
//!    never talks to the network.
//! 3. The network worker. It gives up every right, also those of the user, before it reads the
//!    credentials, and talks to the relay.
//!
//! The supervisor trusts nothing that the worker says without checking it. Whatever happens to the
//! processes, the saved state lets the next action undo all changes of the host.

// Only the Linux modules use everything. The other modules are built and tested on every Unix.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

#[cfg(target_os = "linux")]
use std::io::{self, Write as _};
#[cfg(target_os = "linux")]
use std::process::ExitCode;

mod caller;
mod cli;
mod clock;
mod command;
mod command_group;
#[cfg(target_os = "linux")]
mod control;
mod error;
mod files;
mod hex_text;
mod input;
mod ipc;
#[cfg(target_os = "linux")]
mod ipc_socket;
mod issuer;
mod network;
mod payload;
mod plan;
mod policy;
#[cfg(target_os = "linux")]
mod privilege;
#[cfg(target_os = "linux")]
mod process;
mod procfs;
mod relay_address;
mod resolver;
mod seccomp;
#[cfg(test)]
mod session_tests;
mod state;
mod status;
mod store;
mod supervisor;
#[cfg(target_os = "linux")]
mod system_host;
#[cfg(test)]
mod test_dir;
#[cfg(test)]
mod test_host;
#[cfg(test)]
mod test_policy;
#[cfg(target_os = "linux")]
mod tun;
mod worker;
#[cfg(target_os = "linux")]
mod worker_process;

/// Do what the command line asks for.
#[cfg(target_os = "linux")]
pub(crate) fn run() -> ExitCode {
    match dispatch() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            // Nobody may be listening any more, which must not become a panic.
            let _ = writeln!(io::stderr(), "{error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(target_os = "linux")]
fn dispatch() -> Result<(), error::ControllerError> {
    let command = cli::parse(std::env::args_os().skip(1))?;
    process::forget_inherited_settings()?;
    match command {
        cli::Command::InstallCheck => control::install_check(),
        cli::Command::Status => control::status(),
        cli::Command::Connect => control::connect(),
        cli::Command::Disconnect { session_id } | cli::Command::Repair { session_id } => {
            control::disconnect(&session_id)
        }
        cli::Command::RunTunnel => control::run_tunnel(),
        cli::Command::RunNetworkWorker => worker_process::run(),
    }
}
