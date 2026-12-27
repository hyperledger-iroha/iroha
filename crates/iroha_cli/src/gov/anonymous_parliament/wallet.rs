//! Prepare binding credentials and cast through the existing private Parliament wallets.
//! A wallet directory belongs to exactly one network, election, authority and assignment.

mod voting;

use std::{
    io,
    path::{Path, PathBuf},
    process::Command,
};

use eyre::{Result, WrapErr as _, ensure, eyre};
use iroha::client::Client;
use iroha_core::governance::parliament_anonymous::AnonymousParliamentAttemptStateV1 as Attempt;
use iroha_data_model::{
    NetworkId,
    governance::{
        anonymous_ballot::RegisterParliamentCredentialV1,
        types::{AssignmentId, BodyElectionAttemptId, GovernanceAttemptId},
    },
    isi::InstructionBox,
};
use iroha_fs::{PrivateDirectory, PublishMode};

use crate::{Run, RunContext};
pub(super) use voting::{board, cast};

/// Wallet programs built from the same release (Cargo examples in the iroha crate).
#[derive(clap::Args, Debug)]
pub struct WalletTools {
    /// Path to the same-release parliament_credential_draft executable.
    #[arg(long, default_value = "parliament_credential_draft")]
    credential_draft_bin: PathBuf,
    /// Path to the same-release parliament_ballot_wallet executable.
    #[arg(long, default_value = "parliament_ballot_wallet")]
    ballot_wallet_bin: PathBuf,
    /// Additional public Torii endpoint for relaying an unconfirmed ballot. Repeat to rotate peers.
    #[arg(long = "ballot-peer", value_parser = ballot_peer)]
    ballot_peers: Vec<url::Url>,
}

fn ballot_peer(raw: &str) -> Result<url::Url, String> {
    let url = raw.parse().map_err(|_| "invalid ballot peer URL")?;
    Client::validate_anonymous_ballot_endpoint(&url).map_err(|error| error.to_string())?;
    Ok(url)
}

/// Open the private state shared by manual registration and the batch driver.
pub(super) fn attempt_directory(
    citizens: &Path,
    network: &NetworkId,
    attempt: GovernanceAttemptId,
) -> Result<PrivateDirectory> {
    Ok(PrivateDirectory::open(citizens)?
        .ensure_child(".anonymous-parliament")?
        .ensure_child(hex::encode(network.as_bytes()))?
        .ensure_child(attempt.to_hex())?)
}

fn publish_exact(dir: &PrivateDirectory, name: &str, bytes: &[u8]) -> Result<()> {
    match dir.write_atomic(name, bytes, PublishMode::CreateNew) {
        Ok(()) => (),
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => (),
        Err(err) => return Err(err.into()),
    }
    dir.sync()?;
    ensure!(
        dir.read(name, bytes.len())?.as_slice() == bytes,
        "wallet file {name} belongs to a different enrollment or ballot"
    );
    Ok(())
}

/// Prepare the create-only enrollment locally and check Torii drafts exactly those public bytes.
pub(super) fn credential(
    client: &Client,
    state: &Attempt,
    election: BodyElectionAttemptId,
    assignment: AssignmentId,
    dir: &Path,
    tools: &WalletTools,
) -> Result<InstructionBox> {
    prepare_credential(
        client,
        state,
        election,
        assignment,
        dir,
        &tools.credential_draft_bin,
    )
}

fn prepare_credential(
    client: &Client,
    state: &Attempt,
    election: BodyElectionAttemptId,
    assignment: AssignmentId,
    dir: &Path,
    executable: &Path,
) -> Result<InstructionBox> {
    let context = state.binding_body_context(client.network_id(), election)?;
    let directory = PrivateDirectory::open_or_create(dir)?;
    publish_exact(&directory, "body.nrt", &norito::encode_canonical(&context)?)?;
    // The offline example has no client configuration; its AccountId parser uses
    // the process default SORA I105 discriminant. The body binds the real NetworkId.
    let output = Command::new(executable)
        .arg(client.network_id().to_string())
        .arg(client.account().to_i105_for_discriminant(0x02f1)?)
        .arg(dir.join("body.nrt"))
        .arg(hex::encode(assignment.as_bytes()))
        .arg(dir)
        .output()
        .wrap_err_with(|| {
            format!(
                "running {} (build the iroha parliament_credential_draft example)",
                executable.display()
            )
        })?;
    // The subprocess has access to the credential. Never echo its diagnostics.
    ensure!(
        output.status.success(),
        "credential wallet exited with {}",
        output.status
    );
    let request: RegisterParliamentCredentialV1 = norito::json::from_slice(&output.stdout)?;
    ensure!(
        request.governance_attempt_id == state.attempt().id
            && request.election_attempt_id == election,
        "credential wallet returned another election"
    );
    let stored: RegisterParliamentCredentialV1 = norito::decode_canonical(&directory.read(
        "registration.nrt",
        RegisterParliamentCredentialV1::MAX_FRAME_BYTES,
    )?)?;
    ensure!(
        stored == request,
        "credential wallet output differs from durable registration"
    );
    client.post_parliament_credential_draft(&request)
}

/// Accept a binding jury invitation using the configured citizen and an owner-only wallet.
#[derive(clap::Args, Debug)]
pub struct RegisterCredentialArgs {
    /// Governance attempt ID.
    #[arg(long)]
    attempt: GovernanceAttemptId,
    /// Binding jury election ID.
    #[arg(long)]
    election: BodyElectionAttemptId,
    /// Directory of citizen configs. The credential is stored where drive will resume voting.
    #[arg(
        long,
        required_unless_present = "wallet_dir",
        conflicts_with = "wallet_dir"
    )]
    citizens: Option<PathBuf>,
    /// Explicit owner-only wallet directory for this seat.
    #[arg(long, required_unless_present = "citizens")]
    wallet_dir: Option<PathBuf>,
    /// Path to the same-release parliament_credential_draft executable.
    #[arg(long, default_value = "parliament_credential_draft")]
    credential_draft_bin: PathBuf,
}

impl RegisterCredentialArgs {
    fn directory(
        &self,
        network: &NetworkId,
        assignment: AssignmentId,
    ) -> Result<(PrivateDirectory, Option<PrivateDirectory>)> {
        match (&self.citizens, &self.wallet_dir) {
            (Some(citizens), None) => {
                let root = attempt_directory(citizens, network, self.attempt)?;
                Ok((root.ensure_child(assignment.to_hex())?, Some(root)))
            }
            (None, Some(wallet)) => Ok((PrivateDirectory::open_or_create(wallet)?, None)),
            _ => Err(eyre!("select one of --citizens or --wallet-dir")),
        }
    }
}

impl Run for RegisterCredentialArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let client = context.client_from_config()?;
        let state = super::driver::read_attempt(&client, &self.attempt)?;
        let election = state
            .generations()
            .iter()
            .flat_map(|generation| generation.elections())
            .find(|e| e.id() == self.election)
            .ok_or_else(|| eyre!("unknown election"))?;
        let assignment = election
            .primaries()
            .iter()
            .chain(election.alternates())
            .find(|s| &s.member == client.account())
            .ok_or_else(|| eyre!("the configured citizen has no invitation in this election"))?
            .assignment_id;
        let body = state.binding_body_context(client.network_id(), self.election)?;
        let (directory, batch_root) = self.directory(client.network_id(), assignment)?;
        if election.accepted().contains(&assignment) {
            // Accepted state is authoritative, so never create a replacement secret.
            let binding = norito::encode_canonical(&(body, client.account().clone(), assignment))?;
            ensure!(
                directory.read("enrollment.nrt", binding.len())?.as_slice() == binding
                    && directory.read("credential", 48)?.len() == 48,
                "registered seat requires its original wallet directory"
            );
            return context.println("credential registration already committed");
        }
        let instruction = prepare_credential(
            &client,
            &state,
            self.election,
            assignment,
            directory.path(),
            &self.credential_draft_bin,
        )?;
        if let Some(root) = batch_root
            && !context.output_instructions()
        {
            ensure!(
                !context.input_instructions(),
                "batch credential registration submits one direct instruction"
            );
            let journal = super::journal::account_directory(&root, client.account())?;
            let signer = iroha::blocking::Client::from_client(client)?;
            let mut current = state;
            let fee = context.transaction_fee_payment()?;
            let metadata = context.transaction_metadata().cloned().unwrap_or_default();
            loop {
                if current
                    .accepted_assignments(self.election)?
                    .contains(&assignment)
                {
                    return context.println_data("credential registration committed");
                }
                current.invitation(
                    self.attempt,
                    self.election,
                    body.body_role,
                    signer.client().account(),
                    signer.status().get()?.observed_at_ms,
                )?;
                super::journal::submit(
                    &signer,
                    &journal,
                    instruction.clone(),
                    fee.clone(),
                    metadata.clone(),
                )?;
                current = super::driver::read_attempt(signer.client(), &self.attempt)?;
            }
        }
        context.finish(vec![instruction])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser as _;

    #[derive(clap::Parser)]
    struct Cli {
        #[command(flatten)]
        args: RegisterCredentialArgs,
    }

    #[test]
    fn an_unknown_election_never_starts_a_credential_wallet_or_draft() -> Result<()> {
        let state: Attempt = norito::decode_canonical(include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/governance/anonymous_ballot_http_v1/attempt.nrt"
        )))?;
        let config = iroha::config::Config::load_file(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../defaults/client.toml"),
        )?;
        let client = Client::builder(config).build()?;
        let temp = tempfile::tempdir()?;
        let dir = temp.path().join("wallet");
        let election = BodyElectionAttemptId::new([0; 32]);
        let expected = state
            .binding_body_context(client.network_id(), election)
            .unwrap_err();
        let error = prepare_credential(
            &client,
            &state,
            election,
            AssignmentId::new([1; 32]),
            &dir,
            &temp.path().join("unused-wallet-program"),
        )
        .unwrap_err();
        assert_eq!(error.to_string(), expected.to_string());
        assert!(!dir.exists());
        Ok(())
    }

    #[test]
    fn registration_and_drive_share_seat_state_and_accept_exactly_one_location() -> Result<()> {
        let attempt = "13".repeat(32);
        let election = "21".repeat(32);
        let base = [
            "register-credential",
            "--attempt",
            attempt.as_str(),
            "--election",
            election.as_str(),
        ];
        let temp = tempfile::tempdir()?;
        let citizens = PrivateDirectory::open_or_create(temp.path().join("citizens"))?;
        let path = citizens.path().to_str().unwrap();
        let parse = |location: &[&str]| {
            Cli::try_parse_from(base.iter().copied().chain(location.iter().copied()))
        };
        assert!(parse(&[]).is_err());
        assert!(parse(&["--wallet-dir", path, "--citizens", path]).is_err());
        let registration = parse(&["--citizens", path])?.args;
        let network = iroha::config::Config::load_file(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../defaults/client.toml"),
        )?
        .network_id;
        let seat = AssignmentId::new([0x37; 32]);
        let (registered, batch_root) = registration.directory(&network, seat)?;
        assert!(batch_root.is_some());
        publish_exact(&registered, "marker", b"retained")?;
        let resumed = attempt_directory(citizens.path(), &network, registration.attempt)?
            .open_child(seat.to_hex())?;
        assert_eq!(resumed.read("marker", 8)?.as_slice(), b"retained");
        let explicit = parse(&["--wallet-dir", registered.path().to_str().unwrap()])?.args;
        let (standalone, batch_root) = explicit.directory(&network, seat)?;
        assert!(batch_root.is_none());
        assert_eq!(standalone.read("marker", 8)?.as_slice(), b"retained");
        Ok(())
    }
}
