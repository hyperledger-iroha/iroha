//! Command line of the controller.

use std::ffi::OsString;

use crate::controller::{
    error::{ControllerError, refused},
    hex_text::parse_session_id,
};

const MAX_ARGUMENTS: usize = 4;
const MAX_ARGUMENT_BYTES: usize = 256;
/// Argument of the supervisor that `connect` starts.
pub(crate) const RUN_TUNNEL: &str = "run-tunnel";
/// Argument of the isolated process that the supervisor starts.
pub(crate) const RUN_NETWORK_WORKER: &str = "run-network-worker";
const USAGE: &str = "usage: sora-vpn-controller [--json] \
     <install-check|status|connect|disconnect --session-id ID|repair --session-id ID>";

/// What this process does.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Command {
    InstallCheck,
    Status,
    Connect,
    Disconnect { session_id: String },
    Repair { session_id: String },
    RunTunnel,
    RunNetworkWorker,
}

/// Parse the arguments after the name of the program. No secret is ever accepted here, because
/// other local users can read the arguments of a process.
pub(crate) fn parse(
    arguments: impl IntoIterator<Item = OsString>,
) -> Result<Command, ControllerError> {
    let mut words = Vec::with_capacity(MAX_ARGUMENTS);
    for argument in arguments {
        let argument = argument
            .into_string()
            .ok()
            .filter(|argument| argument.len() <= MAX_ARGUMENT_BYTES);
        match argument {
            Some(argument) if words.len() < MAX_ARGUMENTS => words.push(argument),
            _ => return refused(USAGE),
        }
    }
    match words.as_slice() {
        [command] if command == RUN_TUNNEL => return Ok(Command::RunTunnel),
        [command] if command == RUN_NETWORK_WORKER => return Ok(Command::RunNetworkWorker),
        _ => {}
    }
    if let Some(index) = words.iter().position(|word| word == "--json") {
        // The output is always JSON.
        words.remove(index);
    }
    let words: Vec<_> = words.iter().map(String::as_str).collect();
    Ok(match words.as_slice() {
        ["install-check"] => Command::InstallCheck,
        ["status"] => Command::Status,
        ["connect"] => Command::Connect,
        [
            action @ ("disconnect" | "repair"),
            "--session-id",
            session_id,
        ] => {
            parse_session_id(session_id)?;
            let session_id = (*session_id).to_owned();
            if *action == "disconnect" {
                Command::Disconnect { session_id }
            } else {
                Command::Repair { session_id }
            }
        }
        _ => return refused(USAGE),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_words(words: &[&str]) -> Result<Command, ControllerError> {
        parse(words.iter().map(OsString::from))
    }

    #[test]
    fn every_command_has_exactly_one_form() {
        let id = "00112233445566778899aabbccddeeff";
        let session_id = id.to_owned();
        for (words, command) in [
            (&["install-check"][..], Command::InstallCheck),
            (&["status"], Command::Status),
            (&["--json", "status"], Command::Status),
            (&["connect", "--json"], Command::Connect),
            (
                &["disconnect", "--session-id", id],
                Command::Disconnect {
                    session_id: session_id.clone(),
                },
            ),
            (
                &["--json", "repair", "--session-id", id],
                Command::Repair { session_id },
            ),
            (&["run-tunnel"], Command::RunTunnel),
            (&["run-network-worker"], Command::RunNetworkWorker),
        ] {
            assert_eq!(parse_words(words).expect("command"), command, "{words:?}");
        }
        for words in [
            &["--json"][..],
            &[],
            &["--json", "--json", "status"],
            &["status", "extra"],
            &["connect", "{\"meteringPrivateKeySeedHex\":\"00\"}"],
            &["disconnect"],
            &["disconnect", id],
            &["disconnect", "--session-id", &id[1..]],
            &["repair", "--session-id", "00112233445566778899AABBCCDDEEFF"],
            &["--json", "disconnect", "--session-id", id, "extra"],
            &["--json", "run-tunnel"],
            &["run-network-worker", "extra"],
        ] {
            assert!(parse_words(words).is_err(), "{words:?}");
        }
        assert!(parse_words(&["x".repeat(MAX_ARGUMENT_BYTES + 1).as_str()]).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn arguments_that_are_no_text_are_refused() {
        use std::os::unix::ffi::OsStringExt as _;

        assert!(parse([OsString::from_vec(vec![0xff])]).is_err());
    }
}
