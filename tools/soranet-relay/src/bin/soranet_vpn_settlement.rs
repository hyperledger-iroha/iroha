//! Prepares the ledger instruction that settles one paid VPN session.
//!
//! The relay writes a settlement file when a session ends. This tool verifies the file and prints
//! its instruction as JSON. It holds no key and opens no connection. `iroha tx prepare`, `submit`
//! and `resume` sign the instruction, send it once and report the outcome.
//!
//! The ledger refuses evidence that is dated after its block, and the evidence of a session that
//! has just ended can be. The tool therefore prints nothing until the newest time in the evidence
//! is [`SETTLEMENT_DELAY_MS`] old.

use std::{
    error::Error,
    io::{self, Write as _},
    path::{Path, PathBuf},
    process::ExitCode,
    time::{SystemTime, UNIX_EPOCH},
};

use clap::Parser;
use iroha_data_model::{
    isi::{InstructionBox, vpn::SettleVpnLease},
    parameter::system::MAX_CLOCK_DRIFT_BOUND_MS,
};
use norito::json;
use soranet_relay::vpn_settlement::read_settlement_instruction;

/// Age that the evidence must have before its settlement is submitted.
///
/// The client and the relay date the evidence with their own clocks, and a validator dates the
/// block with another one. No network may allow its validators a larger clock difference than this.
const SETTLEMENT_DELAY_MS: u64 = MAX_CLOCK_DRIFT_BOUND_MS;

type Failure = Box<dyn Error + Send + Sync>;

#[derive(Parser)]
#[command(
    name = "soranet_vpn_settlement",
    version,
    about = "Print the ledger instruction that settles a paid SoraNet VPN session"
)]
struct Cli {
    /// Absolute path of the settlement file that the relay wrote.
    ///
    /// The file must be a direct regular file without group or other permissions.
    #[arg(long)]
    artifact: PathBuf,
}

fn main() -> ExitCode {
    match run(&Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("soranet_vpn_settlement error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: &Cli) -> Result<(), Failure> {
    let now_ms = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
    let instruction = settlement_instruction(&cli.artifact, u64::try_from(now_ms)?)?;
    // An incomplete instruction must not look like a success to the next command.
    let mut output = io::stdout().lock();
    writeln!(output, "{instruction}")?;
    output.flush()?;
    Ok(())
}

/// Read a settlement file and return its instruction, if the evidence is old enough.
fn settlement_instruction(path: &Path, now_ms: u64) -> Result<String, Failure> {
    let rendered = read_settlement_instruction(path)?;
    // The times come from the instruction that is printed, not from the readable fields.
    let instructions: Vec<InstructionBox> = json::from_json(&rendered)?;
    let settlement = match instructions.as_slice() {
        [instruction] => instruction.as_any().downcast_ref::<SettleVpnLease>(),
        _ => None,
    };
    let settlement = settlement.ok_or("the settlement file has no settlement instruction")?;
    let newest_ms = settlement
        .relay_receipt
        .receipt
        .ended_at_ms
        .max(settlement.client_voucher.body.issued_at_ms);
    let wait_ms = newest_ms
        .saturating_add(SETTLEMENT_DELAY_MS)
        .saturating_sub(now_ms);
    if wait_ms > 0 {
        return Err(format!(
            "the session ended too recently, so the ledger could refuse its settlement as dated \
             in the future; try again in {} s",
            wait_ms.div_ceil(1_000)
        )
        .into());
    }
    Ok(rendered)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_data_model::soranet::vpn::{
        VpnExitClassV1, VpnSessionReceiptV1, VpnSignedSessionReceiptV1, VpnUsageVoucherBodyV1,
        VpnUsageVoucherV1,
    };
    use iroha_primitives::numeric::Quantity;
    use soranet_relay::vpn_settlement::{VpnSettlementArtifact, VpnSettlementEvidence};

    use super::*;

    /// Settlement file of a session with these two times.
    fn write_settlement(directory: &Path, ended_at_ms: u64, voucher_issued_at_ms: u64) -> PathBuf {
        let key = |seed: u8| {
            KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519).expect("fixture key")
        };
        let relay = key(3);
        let (_, relay_id) = relay.public_key().try_to_bytes().expect("relay key");
        let relay_id: [u8; 32] = relay_id.try_into().expect("Ed25519 key length");
        let voucher = VpnUsageVoucherV1::try_sign(
            VpnUsageVoucherBodyV1 {
                session_id: [1; 16],
                quote_id: [2; 32],
                relay_id,
                sequence: 7,
                ingress_bytes: 100,
                egress_bytes: 200,
                active_ms: 5_000,
                issued_at_ms: voucher_issued_at_ms,
            },
            key(4).private_key(),
        )
        .expect("fixture voucher");
        let receipt = VpnSessionReceiptV1 {
            session_id: [1; 16],
            quote_id: [2; 32],
            payment_tx_hash: [5; 32],
            account_hash: [6; 32],
            relay_id,
            ingress_bytes: 10,
            egress_bytes: 20,
            cover_bytes: 0,
            uptime_secs: 2,
            started_at_ms: 1_000,
            ended_at_ms,
            exit_class: VpnExitClassV1::Standard,
            meter_hash: [8; 32],
            earned_fee: Quantity::zero(),
            highest_voucher_sequence: 7,
            client_voucher_hash: voucher.hash(),
        };
        let evidence = VpnSettlementEvidence {
            receipt: VpnSignedSessionReceiptV1::try_sign(receipt, relay.private_key())
                .expect("fixture receipt"),
            voucher,
            lease_id: [9; 32],
        };
        let artifact = VpnSettlementArtifact::new(&evidence, ended_at_ms);
        let path = directory.join(format!("{ended_at_ms}-{voucher_issued_at_ms}.json"));
        fs::write(&path, artifact.to_json().expect("bounded artifact")).expect("settlement file");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).expect("private file");
        }
        path
    }

    #[test]
    fn a_settlement_waits_until_no_block_can_be_older_than_its_evidence() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let root = directory.path().canonicalize().expect("canonical path");
        for (ended_at_ms, voucher_issued_at_ms) in [(3_000, 1_000), (3_000, 4_500)] {
            let path = write_settlement(&root, ended_at_ms, voucher_issued_at_ms);
            let newest_ms = ended_at_ms.max(voucher_issued_at_ms);
            let allowed_at_ms = newest_ms + SETTLEMENT_DELAY_MS;
            for (now_ms, remaining) in [(newest_ms, "60 s"), (allowed_at_ms - 1, "1 s")] {
                let error = settlement_instruction(&path, now_ms).expect_err("too recent");
                assert!(
                    error.to_string().ends_with(&format!("in {remaining}")),
                    "{error}"
                );
            }
            assert_eq!(
                settlement_instruction(&path, allowed_at_ms).expect("old enough"),
                read_settlement_instruction(&path).expect("instruction")
            );
        }
    }
}
