//! Produce a fee window or its trust anchor on separate, matched offline replays.
//!
//! Anchor selection belongs to an independently trusted store. The proof producer must
//! receive its digest out of band. Neither the proof nor its manifest establishes trust.

use super::world_payout_export::{Descriptor, Original, retain_native};
use super::*;
use iroha_core::{
    query::native_receipts::{
        MAX_FEE_EVIDENCE_ANCHOR_BYTES as MAX_ANCHOR_BYTES, MAX_FEE_EVIDENCE_WINDOW_BYTES,
        fee_evidence_window_proof,
    },
    sumeragi::finality::{build_checkpoint, build_proof},
};
use iroha_data_model::{
    fee_evidence::FeeEvidenceTrustAnchorV1, sumeragi::finality::NATIVE_FINALITY_MAX_BLOCK_COUNT,
};

/// Mutually exclusive continuations of the stopped-store replay.
#[derive(clap::Args, Clone, Debug, Default)]
#[command(group(clap::ArgGroup::new("fee_evidence_operation")
    .args(["fee_evidence_anchor_range", "fee_evidence_anchor"])
    .multiple(false)))]
pub struct Options {
    /// On an independently trusted store, export trust-anchor.nrt for these inclusive heights.
    /// Pin its SHA-256 independently before obtaining a proof from another store.
    #[arg(long, value_name = "OPENING:CLOSING", value_parser = range, requires = "fee_evidence_output")]
    fee_evidence_anchor_range: Option<(u64, u64)>,
    /// Export proof.nrt from original certified fee records using this independent anchor.
    #[arg(long, value_name = "TRUST_ANCHOR", requires_all = ["fee_evidence_output", "fee_evidence_anchor_sha256"])]
    fee_evidence_anchor: Option<PathBuf>,
    /// Lowercase SHA-256 obtained from the independently trusted anchor producer.
    #[arg(long, value_name = "SHA256", value_parser = pin, requires = "fee_evidence_anchor")]
    fee_evidence_anchor_sha256: Option<[u8; 32]>,
    /// Fresh absolute directory under a private parent outside all node and configuration stores.
    #[arg(long, value_name = "NEW_DIRECTORY", requires_all = ["check_replay", "fee_evidence_operation"],
        conflicts_with_all = ["export_runtime_checkpoint", "recover_stock_row",
            "rehearse_sorafs_repair", "rehearse_taira_activation", "rehearse_taira_keyed_state",
            "runtime_addition_review_request", "world_payout_export_request", "ironwood_context_export_request"])]
    pub(crate) fee_evidence_output: Option<PathBuf>,
}

fn range(input: &str) -> Result<(u64, u64), String> {
    let (start, end) = input.split_once(':').ok_or("expected OPENING:CLOSING")?;
    let opening = start.parse::<u64>().map_err(|_| "invalid opening height")?;
    let closing = end.parse::<u64>().map_err(|_| "invalid closing height")?;
    if opening < 2
        || closing <= opening
        || closing - opening >= NATIVE_FINALITY_MAX_BLOCK_COUNT as u64
        || input != format!("{opening}:{closing}")
    {
        return Err(
            "expected canonical ascending non-genesis heights spanning 2..=65536 blocks".into(),
        );
    }
    Ok((opening, closing))
}

fn pin(input: &str) -> Result<[u8; 32], String> {
    let mut bytes = [0; 32];
    if hex::decode_to_slice(input, &mut bytes).is_err() || hex::encode(bytes) != input {
        return Err("expected a lowercase SHA-256 digest of the independent anchor".into());
    }
    Ok(bytes)
}

#[derive(JsonSerialize)]
struct Manifest<'a> {
    schema: &'static str,
    network_id: String,
    opening_height: u64,
    opening_block_hash: String,
    closing_height: u64,
    closing_block_hash: String,
    supplied_anchor_sha256: Option<String>,
    file: &'a Descriptor,
}

struct Prepared {
    artifact: Original,
    manifest: Box<[u8]>,
}

#[derive(JsonSerialize)]
struct RunReport {
    replay: ReplayCheckReportV1,
    fee_evidence: Option<norito::json::Value>,
    export_failure: Option<String>,
}

impl Options {
    fn prepare(&self, matched: &MatchedReplay<'_>) -> Result<Prepared, String> {
        if !matches!(matched.report.outcome, ReplayCheckOutcome::Matched)
            || matched.report.start.height() >= matched.tip_height
            || matched.report.replayed_to != matched.tip_height
        {
            return Err("fee evidence requires a complete nonempty matched replay".into());
        }
        let view = matched
            .state
            .try_view_once()
            .map_err(|error| error.to_string())?;
        if view.network_id.as_genesis_hash() != &matched.genesis_hash
            || u64::try_from(view.height()).ok() != Some(matched.tip_height)
        {
            return Err("fee evidence replay tip or configured genesis mismatch".into());
        }
        let budget = matched.state.ivm_execution_budget();
        // Reserve space for the canonical graph separately from the exact output frame
        // and the source readers' own charges. The query bounds each retained payload.
        let maximum = if self.fee_evidence_anchor_range.is_some() {
            MAX_ANCHOR_BYTES
        } else {
            MAX_FEE_EVIDENCE_WINDOW_BYTES
        };
        let _graph = budget
            .try_reserve_bytes(norito::canonical_decode_limits(maximum).max_total_allocated_bytes())
            .map_err(|error| error.to_string())?;
        let (anchor, artifact) = match (
            self.fee_evidence_anchor_range,
            self.fee_evidence_anchor.as_deref(),
            self.fee_evidence_anchor_sha256,
        ) {
            (Some((opening, closing)), None, None) => {
                if closing > matched.tip_height {
                    return Err("anchor closing height exceeds the matched replay tip".into());
                }
                let opening_checkpoint =
                    build_checkpoint(&view, opening).map_err(|error| error.to_string())?;
                let closing_block_hash = build_proof(&view, closing)
                    .map_err(|error| error.to_string())?
                    .block_header
                    .hash();
                let anchor = FeeEvidenceTrustAnchorV1 {
                    network_id: view.network_id,
                    opening_checkpoint,
                    closing_height: closing,
                    closing_block_hash,
                };
                let artifact = retain_native(
                    "trust-anchor.nrt".into(),
                    &anchor,
                    MAX_ANCHOR_BYTES,
                    &budget,
                )?;
                (anchor, artifact)
            }
            (None, Some(path), Some(expected)) => {
                if !path.is_absolute() {
                    return Err("fee evidence requires an absolute independent anchor path".into());
                }
                let bytes = iroha_fs::read_regular(path, MAX_ANCHOR_BYTES)
                    .map_err(|error| error.to_string())?;
                if iroha_crypto::sha256(bytes.as_slice()) != expected {
                    return Err("independent fee evidence anchor SHA-256 mismatch".into());
                }
                let anchor: FeeEvidenceTrustAnchorV1 = norito::decode_canonical(&bytes)
                    .map_err(|error| format!("invalid independent fee evidence anchor: {error}"))?;
                drop(bytes);
                let proof = fee_evidence_window_proof(&view, &anchor)?;
                let artifact = retain_native(
                    "proof.nrt".into(),
                    &proof,
                    MAX_FEE_EVIDENCE_WINDOW_BYTES,
                    &budget,
                )?;
                (anchor, artifact)
            }
            _ => {
                return Err(
                    "select either independent anchor generation or a pinned fee window".into(),
                );
            }
        };
        let manifest = norito::json::to_json_bounded_boxed(
            &Manifest {
                schema: "iroha.validation-fee-evidence-export.v1",
                network_id: hex::encode(anchor.network_id.as_bytes()),
                opening_height: anchor.opening_height(),
                opening_block_hash: hex::encode(anchor.opening_block_hash().as_ref()),
                closing_height: anchor.closing_height,
                closing_block_hash: hex::encode(anchor.closing_block_hash.as_ref()),
                supplied_anchor_sha256: self.fee_evidence_anchor_sha256.map(hex::encode),
                file: &artifact.descriptor,
            },
            64 * 1024,
        )
        .map_err(|error| error.to_string())?;
        Ok(Prepared { artifact, manifest })
    }

    pub(crate) fn run(
        &self,
        config: &Config,
        pq_launcher: bool,
        output: &Path,
        config_path: Option<&Path>,
    ) -> ReportResult<(), MainError> {
        let destination = sorafs_authority_inspect::output_destination(config, output, config_path)
            .map_err(failure)?;
        let parent = iroha_fs::PrivateDirectory::open(
            destination
                .parent()
                .ok_or_else(|| failure("missing private output parent"))?,
        )
        .change_context(MainError::CheckReplay)?;
        let mut fee_evidence = None;
        let mut export_failure = None;
        let replay = check_replay_observed(
            config,
            pq_launcher,
            |_, _| {},
            |matched, _| {
                let result = self.prepare(&matched).and_then(|prepared| {
                    // Recheck exclusion after the replay, then use only the original parent handle.
                    let checked =
                        sorafs_authority_inspect::output_destination(config, output, config_path)?;
                    if checked != destination {
                        return Err("fee evidence destination changed".into());
                    }
                    prepared.publish(&parent, &destination)
                });
                match result {
                    Ok(manifest) => fee_evidence = Some(manifest),
                    Err(reason) => export_failure = Some(reason),
                }
                Ok(())
            },
        )?;
        let report = RunReport {
            replay,
            fee_evidence,
            export_failure,
        };
        println!(
            "{}",
            norito::json::to_json(&report).map_err(|error| failure(error.to_string()))?
        );
        if report.replay.is_ok() && report.fee_evidence.is_some() {
            Ok(())
        } else {
            Err(failure(
                report
                    .export_failure
                    .unwrap_or_else(|| report.replay.failure_summary()),
            ))
        }
    }
}

impl Prepared {
    fn publish(
        &self,
        parent: &iroha_fs::PrivateDirectory,
        destination: &Path,
    ) -> Result<norito::json::Value, String> {
        let manifest =
            norito::json::from_slice(&self.manifest).map_err(|error| error.to_string())?;
        let name = destination
            .file_name()
            .ok_or("missing fee evidence output name")?;
        parent
            .publish_private_child(
                name,
                &[
                    (&self.artifact.descriptor.name, &self.artifact.bytes),
                    ("manifest.json", &self.manifest),
                ],
            )
            .and_then(|published| published.revalidate())
            .map_err(|error| error.to_string())?;
        Ok(manifest)
    }
}

#[cfg(test)]
mod tests;
