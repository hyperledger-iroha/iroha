//! Produce fee evidence windows or their trust anchor on separate, matched offline replays.
//!
//! Anchor selection belongs to an independently trusted store. The proof producer must
//! receive its digest out of band. Neither a proof nor the manifest establishes trust.
//!
//! One anchor can span more blocks than one window proof holds. The producer then writes
//! consecutive windows from the same replay, in the order the verifier must read them. It
//! holds one window at a time and publishes the directory only after the last window reached
//! the pinned closing block.

use super::world_payout_export::{Descriptor, Original, retain_native};
use super::*;
use iroha_core::{
    query::native_receipts::{
        MAX_FEE_EVIDENCE_ANCHOR_BYTES as MAX_ANCHOR_BYTES, MAX_FEE_EVIDENCE_WINDOW_BYTES,
        fee_evidence_windows,
    },
    sumeragi::finality::{build_checkpoint, build_proof, build_taira_checkpoint},
};
use iroha_data_model::fee_evidence::FeeEvidenceTrustAnchorV1;
use iroha_fs::{PrivateDirectory, PublishMode};

/// Largest number of window files in one export, which also bounds its manifest.
const MAX_WINDOWS: usize = 4_096;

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
    /// A period that exceeds one window continues in proof-2.nrt, proof-3.nrt and so on.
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
    /// Portable checkpoint of the original Taira network, the trust root of its clients.
    #[command(flatten)]
    pub(crate) taira_checkpoint: super::taira_checkpoint_export::TairaCheckpointOptions,
}

fn range(input: &str) -> Result<(u64, u64), String> {
    let (start, end) = input.split_once(':').ok_or("expected OPENING:CLOSING")?;
    let opening = start.parse::<u64>().map_err(|_| "invalid opening height")?;
    let closing = end.parse::<u64>().map_err(|_| "invalid closing height")?;
    if opening < 2 || closing <= opening || input != format!("{opening}:{closing}") {
        return Err("expected canonical ascending non-genesis heights".into());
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
    /// The trust anchor, or the first window of the period.
    file: &'a Descriptor,
    /// Every later window in chain order. Each one opens on the previous closing block.
    continuation: Vec<&'a Descriptor>,
}

#[derive(JsonSerialize)]
struct RunReport {
    replay: ReplayCheckReportV1,
    fee_evidence: Option<norito::json::Value>,
    export_failure: Option<String>,
}

impl Options {
    /// Export into a fresh private directory that becomes visible only when it is complete.
    fn export(
        &self,
        matched: &MatchedReplay<'_>,
        parent: &PrivateDirectory,
        destination: &Path,
    ) -> Result<norito::json::Value, String> {
        self.export_bounded(matched, parent, destination, MAX_FEE_EVIDENCE_WINDOW_BYTES)
    }

    fn export_bounded(
        &self,
        matched: &MatchedReplay<'_>,
        parent: &PrivateDirectory,
        destination: &Path,
        maximum: usize,
    ) -> Result<norito::json::Value, String> {
        let name = destination
            .file_name()
            .ok_or("missing fee evidence output name")?;
        if parent
            .open_child_optional(name)
            .map_err(|error| error.to_string())?
            .is_some()
        {
            return Err("fee evidence output already exists".into());
        }
        let mut unpublished = name.to_os_string();
        unpublished.push(format!(".unpublished-{}", std::process::id()));
        let staging = parent
            .create_child(&unpublished)
            .map_err(|error| error.to_string())?;
        let written = self.write(matched, &staging, maximum).and_then(|manifest| {
            staging
                .write_atomic("manifest.json", &manifest, PublishMode::CreateNew)
                .map_err(|error| error.to_string())?;
            norito::json::from_slice(&manifest).map_err(|error| error.to_string())
        });
        match written {
            Ok(manifest) => {
                staging
                    .rename_to_sibling(name, PublishMode::CreateNew)
                    .and_then(|published| published.revalidate())
                    .map_err(|error| error.to_string())?;
                Ok(manifest)
            }
            Err(reason) => {
                let path = staging.path().to_path_buf();
                match staging
                    .clear_contents_preserving(&[])
                    .and_then(|()| staging.remove_empty())
                {
                    Ok(()) => Err(reason),
                    Err(error) => Err(format!(
                        "{reason}; unpublished files remain in {}: {error}",
                        path.display()
                    )),
                }
            }
        }
    }

    /// Write every artifact into the unpublished directory and describe it in the manifest.
    fn write(
        &self,
        matched: &MatchedReplay<'_>,
        staging: &PrivateDirectory,
        maximum: usize,
    ) -> Result<Box<[u8]>, String> {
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
        // Reserve space for one canonical graph separately from the exact output frame
        // and the source readers' own charges. The query bounds each retained payload.
        let graph = if self.fee_evidence_anchor_range.is_some() {
            MAX_ANCHOR_BYTES
        } else {
            maximum
        };
        let _graph = budget
            .try_reserve_bytes(norito::canonical_decode_limits(graph).max_total_allocated_bytes())
            .map_err(|error| error.to_string())?;
        // Each artifact retires before the next one is produced; only descriptors remain.
        let mut files = Vec::new();
        let mut retain = |artifact: Original| {
            staging
                .write_atomic(
                    &artifact.descriptor.name,
                    &artifact.bytes,
                    PublishMode::CreateNew,
                )
                .map_err(|error| error.to_string())?;
            files.push(artifact.descriptor);
            Ok::<_, String>(files.len())
        };
        let anchor = match (
            self.fee_evidence_anchor_range,
            self.fee_evidence_anchor.as_deref(),
            self.fee_evidence_anchor_sha256,
        ) {
            (Some((opening, closing)), None, None) => {
                if closing > matched.tip_height {
                    return Err("anchor closing height exceeds the matched replay tip".into());
                }
                // The original Taira network has no decodable genesis. Its checkpoints start
                // at the audited archive, and every other network keeps the ordinary builder.
                let opening_checkpoint =
                    if matched.state.kura().taira_encoding_boundary().is_some() {
                        build_taira_checkpoint(&view, opening)
                    } else {
                        build_checkpoint(&view, opening)
                    }
                    .map_err(|error| error.to_string())?;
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
                retain(retain_native(
                    "trust-anchor.nrt".into(),
                    &anchor,
                    MAX_ANCHOR_BYTES,
                    &budget,
                )?)?;
                anchor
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
                let mut ordinal = 1;
                fee_evidence_windows(&view, &anchor, maximum, |window| {
                    if ordinal > MAX_WINDOWS {
                        return Err(format!(
                            "the fee evidence period needs more than {MAX_WINDOWS} windows"
                        ));
                    }
                    let name = if ordinal == 1 {
                        "proof.nrt".into()
                    } else {
                        format!("proof-{ordinal}.nrt")
                    };
                    let artifact = retain_native(name, &window, maximum, &budget)?;
                    drop(window);
                    ordinal = retain(artifact)? + 1;
                    Ok(())
                })?;
                anchor
            }
            _ => {
                return Err(
                    "select either independent anchor generation or a pinned fee window".into(),
                );
            }
        };
        let (file, continuation) = files.split_first().ok_or("fee evidence has no artifact")?;
        norito::json::to_json_bounded_boxed(
            &Manifest {
                schema: "iroha.validation-fee-evidence-export.v1",
                network_id: hex::encode(anchor.network_id.as_bytes()),
                opening_height: anchor.opening_height(),
                opening_block_hash: hex::encode(anchor.opening_block_hash().as_ref()),
                closing_height: anchor.closing_height,
                closing_block_hash: hex::encode(anchor.closing_block_hash.as_ref()),
                supplied_anchor_sha256: self.fee_evidence_anchor_sha256.map(hex::encode),
                file,
                continuation: continuation.iter().collect(),
            },
            1024 * 1024,
        )
        .map_err(|error| error.to_string())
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
        let parent = PrivateDirectory::open(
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
                // Recheck exclusion after the replay, then use only the original parent handle.
                let result =
                    sorafs_authority_inspect::output_destination(config, output, config_path)
                        .and_then(|checked| {
                            if checked == destination {
                                self.export(&matched, &parent, &destination)
                            } else {
                                Err("fee evidence destination changed".into())
                            }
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

#[cfg(test)]
mod tests;
