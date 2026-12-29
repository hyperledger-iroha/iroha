#![allow(clippy::all, clippy::pedantic, clippy::nursery, clippy::restriction)]
//! Regression tests for Nexus lane commitment fixtures.

use std::{fs, path::PathBuf};

use eyre::{Result, WrapErr, ensure};
use iroha_data_model::block::consensus::LaneBlockCommitment;
use iroha_primitives::numeric::{Numeric, Quantity};
use norito::{core::NoritoDeserialize as _, json};

struct CommitmentFixture {
    name: String,
    json_path: PathBuf,
    to_path: PathBuf,
    commitment: LaneBlockCommitment,
}

#[derive(Clone, Copy)]
enum ReceiptTotal {
    Local,
    XorDue,
    XorAfterHaircut,
    XorVariance,
}

fn receipt_total(commitment: &LaneBlockCommitment, total: ReceiptTotal) -> Result<Quantity> {
    commitment
        .receipts
        .iter()
        .try_fold(Quantity::zero(), |sum, receipt| {
            let amount = match total {
                ReceiptTotal::Local => &receipt.local_amount,
                ReceiptTotal::XorDue => &receipt.xor_due,
                ReceiptTotal::XorAfterHaircut => &receipt.xor_after_haircut,
                ReceiptTotal::XorVariance => &receipt.xor_variance,
            };
            sum.checked_add(amount)
        })
}

fn ensure_receipt_total(fixture: &CommitmentFixture, total: ReceiptTotal) -> Result<()> {
    let commitment = &fixture.commitment;
    let (label, expected) = match total {
        ReceiptTotal::Local => ("local totals", &commitment.total_local_amount),
        ReceiptTotal::XorDue => ("xor_due totals", &commitment.total_xor_due),
        ReceiptTotal::XorAfterHaircut => (
            "xor_after_haircut totals",
            &commitment.total_xor_after_haircut,
        ),
        ReceiptTotal::XorVariance => ("per-receipt variance", &commitment.total_xor_variance),
    };
    let actual = receipt_total(commitment, total)?;
    ensure!(
        &actual == expected,
        "{label} mismatch for {} (expected {}, got {})",
        fixture.name,
        expected,
        actual
    );
    Ok(())
}

fn lane_commitment_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("workspace root")
        .join("fixtures/nexus/lane_commitments")
}

fn load_lane_commitments() -> Result<Vec<CommitmentFixture>> {
    let dir = lane_commitment_dir();
    let mut fixtures = Vec::new();
    for entry in fs::read_dir(&dir).wrap_err_with(|| format!("read {}", dir.display()))? {
        let entry = entry.wrap_err("read fixture entry")?;
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        let file_stem = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .ok_or_else(|| eyre::eyre!("invalid fixture name {:?}", path))?;
        let raw = fs::read_to_string(&path)
            .wrap_err_with(|| format!("read lane commitment JSON {}", path.display()))?;
        let commitment: LaneBlockCommitment = json::from_str(&raw)
            .wrap_err_with(|| format!("decode lane commitment JSON fixture {}", path.display()))?;
        let to_path = dir.join(format!("{file_stem}.to"));
        fixtures.push(CommitmentFixture {
            name: file_stem.to_string(),
            json_path: path.clone(),
            to_path,
            commitment,
        });
    }
    fixtures.sort_by(|a, b| a.name.cmp(&b.name));
    ensure!(
        !fixtures.is_empty(),
        "no lane commitment fixtures found under {}",
        dir.display()
    );
    Ok(fixtures)
}

#[test]
fn lane_commitment_json_matches_norito_payloads() -> Result<()> {
    for fixture in load_lane_commitments()? {
        let bytes = fs::read(&fixture.to_path).wrap_err_with(|| {
            format!(
                "read lane commitment Norito payload for {}",
                fixture.to_path.display()
            )
        })?;
        let decoded = norito::from_bytes::<LaneBlockCommitment>(&bytes)
            .and_then(LaneBlockCommitment::try_deserialize)
            .map_err(|err| {
                eyre::eyre!(
                    "failed to decode {} for fixture {}: {err}",
                    fixture.to_path.display(),
                    fixture.name
                )
            })?;
        assert_eq!(
            decoded,
            fixture.commitment,
            "Norito payload mismatch for fixture {} ({})",
            fixture.name,
            fixture.json_path.display()
        );
    }
    Ok(())
}

#[test]
#[allow(clippy::too_many_lines)] // fixture validation requires exhaustive assertions
fn lane_commitment_receipt_totals_are_consistent() -> Result<()> {
    for fixture in load_lane_commitments()? {
        ensure_receipt_total(&fixture, ReceiptTotal::Local)?;
        ensure_receipt_total(&fixture, ReceiptTotal::XorDue)?;
        ensure_receipt_total(&fixture, ReceiptTotal::XorAfterHaircut)?;

        ensure!(
            fixture.commitment.total_xor_due >= fixture.commitment.total_xor_after_haircut,
            "variance underflow for {}: due {} < after haircut {}",
            fixture.name,
            fixture.commitment.total_xor_due,
            fixture.commitment.total_xor_after_haircut
        );
        let expected_variance = fixture
            .commitment
            .total_xor_due
            .checked_sub(&fixture.commitment.total_xor_after_haircut)?;
        ensure!(
            expected_variance == fixture.commitment.total_xor_variance,
            "variance mismatch for {} (expected {}, got {})",
            fixture.name,
            fixture.commitment.total_xor_variance,
            expected_variance
        );
        ensure_receipt_total(&fixture, ReceiptTotal::XorVariance)?;

        let receipt_count = u64::try_from(fixture.commitment.receipts.len())
            .expect("receipt vector length fits in u64");
        ensure!(
            fixture.commitment.tx_count == receipt_count,
            "tx_count mismatch for {} (expected {}, got {})",
            fixture.name,
            fixture.commitment.tx_count,
            receipt_count
        );

        if let Some(metadata) = &fixture.commitment.swap_metadata {
            ensure!(
                metadata.epsilon_bps > 0,
                "epsilon must be > 0 for {}",
                fixture.name
            );
            ensure!(
                metadata.twap_window_seconds > 0,
                "twap window must be > 0 for {}",
                fixture.name
            );
            ensure!(
                metadata.twap_local_per_xor > Numeric::zero(),
                "twap_local_per_xor must be positive for {}",
                fixture.name
            );
        }

        for (idx, receipt) in fixture.commitment.receipts.iter().enumerate() {
            ensure!(
                receipt.xor_due >= receipt.xor_after_haircut,
                "receipt {} in {} has xor_due < xor_after_haircut",
                idx,
                fixture.name
            );
            let expected_receipt_variance =
                receipt.xor_due.checked_sub(&receipt.xor_after_haircut)?;
            ensure!(
                receipt.xor_variance == expected_receipt_variance,
                "receipt {} in {} has inconsistent variance field",
                idx,
                fixture.name
            );
            if idx > 0 {
                let prev = &fixture.commitment.receipts[idx - 1];
                ensure!(
                    receipt.timestamp_ms >= prev.timestamp_ms,
                    "receipt timestamps must be non-decreasing in {}",
                    fixture.name
                );
            }
        }
    }
    Ok(())
}
