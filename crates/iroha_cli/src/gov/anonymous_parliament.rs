//! Operator commands for anonymous SORA Parliament attempts.

mod actions;
mod driver;
pub(crate) use driver::{read_attempt, sortition_intent};
mod journal;
mod keepalive;
mod wallet;

use std::{fs::File, io::Read, path::PathBuf};

use eyre::{Result, WrapErr as _};
use sha2::{Digest as _, Sha256};

use crate::{Run, RunContext};

#[derive(Debug, clap::Subcommand)]
pub enum Command {
    /// Create an anonymous runtime-upgrade attempt.
    #[command(subcommand)]
    RuntimeUpgrade(actions::RuntimeUpgradeCommand),
    /// Register the initial draw after qualification.
    RegisterInitialSortition(actions::SortitionArgs),
    /// Respond to a public-body invitation, or decline a binding invitation.
    RecordInvitationResponse(actions::InvitationArgs),
    /// Endorse an agreed finding with the assigned citizen's signature.
    EndorsePublicFinding(actions::EndorseArgs),
    /// Accept a binding seat by registering its locally generated credential.
    RegisterCredential(wallet::RegisterCredentialArgs),
    /// Print the SHA-256 root of the exact bytes of a finding document.
    FindingRoot {
        /// Document as distributed to the citizens.
        #[arg(long)]
        file: PathBuf,
    },
    /// Show the committed attempt and its outstanding schedule.
    Plan(driver::Plan),
    /// Submit the citizens' outstanding actions until the attempt is terminal.
    #[command(
        after_help = "Use the same citizen directory on every restart. The driver retains each seat's credential, signed actions, and ballot choice there. HTTP 202 only acknowledges peer handling. Until inclusion on the public board, the driver retries the saved envelope at most once per minute or quarter of a short casting window. Repeat --ballot-peer URL to rotate through additional public peers. Direct submission exposes network metadata.\n\nSpecify the same-release wallet executables with --credential-draft-bin and --ballot-wallet-bin if they are outside PATH. The global --fee-payer selection applies to citizen actions and operator keepalive transactions."
    )]
    Drive(driver::Drive),
    /// Advance an idle chain with bounded, signed log transactions.
    Keepalive(keepalive::Keepalive),
}

impl Run for Command {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        match self {
            Self::FindingRoot { file } => {
                let input = File::open(&file)
                    .wrap_err_with(|| format!("open finding document {}", file.display()))?;
                context.println_data(hex::encode(finding_root(input)?))
            }
            Self::RuntimeUpgrade(args) => args.run(context),
            Self::RegisterInitialSortition(args) => args.run(context),
            Self::RecordInvitationResponse(args) => args.run(context),
            Self::EndorsePublicFinding(args) => args.run(context),
            Self::RegisterCredential(args) => args.run(context),
            Self::Plan(args) => args.run(context),
            Self::Drive(args) => args.run(context),
            Self::Keepalive(args) => args.run(context),
        }
    }
}

// The endorsement ISI accepts an opaque 32-byte result root. Operators can
// independently reproduce this convention with shasum -a 256 on the document.
fn finding_root(mut input: impl Read) -> Result<[u8; 32]> {
    let mut digest = Sha256::new();
    let mut buffer = [0; 8192];
    loop {
        match input.read(&mut buffer) {
            Ok(0) => return Ok(digest.finalize().into()),
            Ok(n) => digest.update(&buffer[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finding_root_matches_sha256_and_preserves_exact_file_bytes() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("finding.txt");
        std::fs::write(&path, b"abc").unwrap();
        let root = finding_root(File::open(path).unwrap()).unwrap();
        assert_eq!(
            hex::encode(root),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_ne!(root, finding_root(&b"abc\n"[..]).unwrap());
    }
}
