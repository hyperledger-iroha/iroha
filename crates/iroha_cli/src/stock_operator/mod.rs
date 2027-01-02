//! Offline deployment, validator witness and unprivileged publication commands.
//! Only witness initialization and witnessing ever open private signing material.

use std::{
    path::{Path, PathBuf},
    process::ExitCode,
};

use clap::{Args, Parser, Subcommand};
use eyre::{Result, WrapErr as _, ensure, eyre};
use iroha_core::sumeragi::finality::pq::{PqVoteCollectorV1, archive::PqArchivedDecisionV1};
use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair, PublicKey};
use iroha_data_model::{
    NetworkId,
    block::decode_framed_signed_block,
    game::ReplayGameSessionV1,
    parameter::system::ConsensusMode,
    sumeragi_finality::{
        KeyedStateRowsV1, MAX_SIGNED_GENESIS_BYTES_V1, MAX_STATE_ROWS_FRAME_BYTES_V1,
        SignedGenesisPinsV1, SumeragiFinalityProof, VerifiedSumeragiBlock,
        authenticate_signed_genesis_v1, pq::SumeragiPqVerifierV1,
    },
};
use iroha_fs::{OwnerDirectory, PrivateDirectory, PublishMode};
use iroha_model_base::peer::PeerId;
use iroha_wallet::stock::{
    StockDeploymentPolicyV1, StockFinalityPolicyV1, StockHistoryPageV1, StockHistoryV1,
    StockMembershipV1, StockObservationV1, StockStatePolicyV1, StockSuccessorV1, StockTrustV1,
    StockWitnessCollectorV1, TairaStockFinalityPolicyV1,
};
use norito::codec::{DecodeAll as _, Encode as _};
use sha2::{Digest as _, Sha256};

mod commissioning;
pub(crate) use commissioning::{GenesisPlan, check_taira_fees};
mod publication;
#[cfg(test)]
mod tests;

const POLICY_LIMIT: usize = StockFinalityPolicyV1::MAX_POLICY_BYTES;
const FRAME_LIMIT: usize = StockFinalityPolicyV1::MAX_EVIDENCE_BYTES;

#[derive(Parser)]
#[command(
    name = "iroha-stock",
    about = "Verify and publish Stock proofs offline. Never submits transactions."
)]
struct Options {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Prepare the unsigned keyed State parameter and schema for a new Global genesis.
    GenesisPlan(commissioning::GenesisPlan),
    /// Check Taira's proposed network-wide fees and wallet bounds without changing the policy.
    CheckTairaFees {
        /// Exact custom parameters JSON object containing the proposed root_fees_v1.
        #[arg(long)]
        custom: PathBuf,
    },
    /// Provision a separate witness key once in a new child directory.
    WitnessInit {
        /// Existing owner directory. Creates stock-witness beneath it.
        #[arg(long)]
        home: PathBuf,
        #[arg(long)]
        network_id: NetworkId,
        /// This validator's native ML-DSA-65 public key.
        #[arg(long)]
        validator: PublicKey,
    },
    /// Reissue the public enrollment from existing custody. Never generates a key.
    WitnessExport {
        #[arg(long)]
        home: PathBuf,
    },
    /// Check independently obtained public enrollments and build the deployment pins.
    Policy(commissioning::Policy),
    /// Compare adjacent PQ policy pins offline. Wallet history replay is still required.
    VerifyRenewal(commissioning::Renewal),
    /// Pin Taira's original NPoS genesis and its certified change to ML-DSA-65 voters.
    TairaPolicy(commissioning::TairaPolicy),
    /// Publish verified genesis and successor pages through an exact height.
    History {
        #[command(flatten)]
        source: Prefix,
        /// Parent of the public directory named by network hex.
        #[arg(long)]
        mirror: PathBuf,
    },
    /// Witness an exact session at a locally executed, signed decision.
    Witness {
        #[command(flatten)]
        read: Read,
        #[arg(long)]
        home: PathBuf,
    },
    /// Check a quorum of public witness frames and publish an observation and history.
    Publish {
        #[command(flatten)]
        read: Read,
        /// One directory per validator containing public witness frames.
        #[arg(long, required=true, action=clap::ArgAction::Append)]
        responses: Vec<PathBuf>,
        #[arg(long)]
        mirror: PathBuf,
    },
    /// Reuse one authenticated prefix for successive local selections on standard input.
    Stream(publication::Stream),
    /// Verify an executed transaction against published history and archive its receipt.
    Receipt(publication::Receipt),
}

#[derive(Args)]
struct Prefix {
    /// Independently installed policy.norito.
    #[arg(long)]
    policy: PathBuf,
    /// Validator export directory with genesis-proof.norito and archive/.
    #[arg(long)]
    export: PathBuf,
    /// Read PQ decisions from this export's archive/ instead. Genesis, local
    /// votes and retained session rows still come from --export.
    #[arg(long, value_name = "DIR")]
    decision_export: Option<PathBuf>,
    #[arg(long)]
    height: u64,
}

#[derive(Args)]
struct Read {
    #[command(flatten)]
    source: Prefix,
    /// Lowercase marked session hash, without a prefix.
    #[arg(long, value_parser=parse_hash)]
    session: Hash,
    /// Original scoped KeyedStateRowsV1. Defaults to the retained row in export/sessions/.
    #[arg(long)]
    row: Option<PathBuf>,
}

fn parse_digest(value: &str) -> Result<[u8; 32], String> {
    let mut digest = [0; 32];
    if value.bytes().any(|c| c.is_ascii_uppercase())
        || hex::decode_to_slice(value, &mut digest).is_err()
    {
        return Err("expected 64 lowercase hex digits".to_owned());
    }
    Ok(digest)
}

fn parse_hash(value: &str) -> Result<Hash, String> {
    let bytes = parse_digest(value)?;
    if bytes[31] & 1 == 0 {
        return Err("expected a marked hash".to_owned());
    }
    Ok(Hash::prehashed(bytes))
}

fn decode<T>(bytes: &[u8]) -> Result<T>
where
    T: norito::NoritoSerialize + for<'de> norito::NoritoDeserialize<'de>,
{
    ensure!(!bytes.is_empty(), "empty Norito input");
    Ok(norito::decode_canonical_with_limits(
        bytes,
        norito::canonical_decode_limits(bytes.len()),
    )?)
}

// Safe after a crash and during retries. Never replace an earlier enrollment,
// public history page, signed response or receipt with conflicting bytes.
fn immutable(dir: &PrivateDirectory, name: &str, bytes: &[u8]) -> Result<()> {
    if let Some(previous) = dir.read_optional(name, bytes.len())? {
        ensure!(
            previous.as_slice() == bytes,
            "conflicting immutable Stock artifact {name}"
        );
    } else {
        dir.write_atomic(name, bytes, PublishMode::CreateNew)?;
    }
    Ok(())
}

fn run(command: Command) -> Result<()> {
    match command {
        Command::GenesisPlan(options) => options.create(),
        Command::CheckTairaFees { custom } => commissioning::check_taira_fees(&custom),
        Command::WitnessInit {
            home,
            network_id,
            validator,
        } => commissioning::init(&home, network_id, validator),
        Command::WitnessExport { home } => commissioning::export(&home),
        Command::Policy(options) => options.create(),
        Command::VerifyRenewal(options) => options.verify(),
        Command::TairaPolicy(options) => options.create(),
        Command::History { source, mirror } => publication::history(&source, &mirror),
        Command::Witness { read, home } => publication::witness(&read, &home),
        Command::Publish {
            read,
            responses,
            mirror,
        } => publication::publish(&read, &responses, &mirror),
        Command::Stream(options) => options.run(),
        Command::Receipt(options) => options.publish(),
    }
}

/// Run the standalone operator tool on a stack sized for bounded native proofs.
pub fn main_entry() -> ExitCode {
    let command = Options::parse().command;
    iroha_genesis::init_instruction_registry();
    let result = std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(move || run(command))
        .map_err(eyre::Report::from)
        .and_then(|task| task.join().map_err(|_| eyre!("Stock worker failed"))?);
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Stock operation refused: {error:#}");
            ExitCode::FAILURE
        }
    }
}
