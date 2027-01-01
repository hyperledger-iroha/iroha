//! Export what an AXT issuer needs to prove and sign the spends of one finalized source call.
//!
//! The export continues the matched offline replay of `--check-replay`. It reads the certified
//! source call and the current issuing authority from the replayed State, and writes one new
//! private file. It uses no issuer key, signs nothing, reserves no handle counter and publishes
//! no State. The process still reads the node keys that its configuration names, as every start
//! of the node does, so prefer a copy of the stopped store on another host.
//!
//! The file holds the complete quantity effects of the selected call, including its other
//! transfers and fees. Keep it inside the disclosure boundary of that call. `iroha offline axt
//! prove` and `iroha offline axt sign` take the printed SHA-256: that pin is what carries this
//! node's authentication of the source to the proving and signing machines.

use super::*;
use iroha_core::fastpq::{AxtIssuanceBundleV1, encode_axt_issuance_v1};
use iroha_crypto::Hash;
use iroha_data_model::smart_contract::ContractArtifactId;
use iroha_fs::{PrivateDirectory, PublishMode};

const REQUEST_SCHEMA: &str = "iroha.axt-issuance-export-request.v1";
const EXPORT_SCHEMA: &str = "iroha.axt-issuance-export.v1";

/// Options of the AXT issuance export.
#[derive(clap::Args, Clone, Debug, Default)]
pub struct AxtIssuanceExportArgs {
    /// After matched `--check-replay`, export the finalized source call and the current issuing
    /// authority selected by this closed JSON request, for `iroha offline axt prove`. The call
    /// must contain one or two transfers. Signs nothing and uses no issuer key.
    #[arg(long, value_name = "REQUEST_JSON",
        requires_all = ["check_replay", "axt_issuance_output"],
        conflicts_with_all = ["export_taira_history", "export_taira_checkpoint",
            "export_runtime_checkpoint", "fee_evidence_output", "recover_stock_row",
            "rehearse_sorafs_repair", "rehearse_taira_activation", "rehearse_taira_keyed_state",
            "runtime_addition_review_request", "world_payout_export_request",
            "ironwood_context_export_request"])]
    pub(crate) axt_issuance_request: Option<PathBuf>,
    /// New absolute file under a private parent outside all node and configuration stores.
    #[arg(long, value_name = "NEW_FILE", requires_all = ["check_replay", "axt_issuance_request"])]
    axt_issuance_output: Option<PathBuf>,
}

/// Exact source call and redeeming contract, chosen by the operator.
#[derive(Debug, Clone, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct ExportRequest {
    schema: String,
    network_id: NetworkId,
    /// Finalized height of the source call.
    source_height: u64,
    /// Zero-based Network input position of the call in that block.
    source_tx_index: u32,
    /// Execution-call hash at that position.
    source_call: Hash,
    /// Deployed contract that will redeem the spends.
    target: ContractArtifactId,
}

impl ExportRequest {
    fn read(path: &Path) -> Result<Self, String> {
        let bytes = world_payout_export::read_request_bytes(path)?;
        let request: Self = norito::json::from_slice(&bytes)
            .map_err(|error| format!("invalid AXT issuance request: {error}"))?;
        if request.schema != REQUEST_SCHEMA || request.source_height < 2 {
            return Err(format!(
                "an AXT issuance request needs schema {REQUEST_SCHEMA} and a source height above genesis"
            ));
        }
        Ok(request)
    }
}

#[derive(JsonSerialize)]
struct TransferReport {
    from: String,
    to: String,
    amount: String,
}

/// What the operator compares before proving. Every hash is lowercase hexadecimal.
#[derive(JsonSerialize)]
struct ExportReport {
    schema: &'static str,
    network_id: String,
    source_height: u64,
    source_block_hash: String,
    source_tx_index: u32,
    source_call: String,
    asset_dataspace_id: u64,
    asset_definition: String,
    transfers: Vec<TransferReport>,
    target_dataspace_id: u64,
    target_code_hash: String,
    issuer: String,
    issuer_public_key: String,
    observed_height: u64,
    observed_slot: u64,
    slot_length_ms: u64,
    next_handle_counter: u64,
    file: String,
    size: u64,
    sha256: String,
}

#[derive(JsonSerialize)]
struct RunReport {
    replay: ReplayCheckReportV1,
    axt_issuance: ExportReport,
}

struct Prepared {
    bytes: Vec<u8>,
    report: ExportReport,
}

/// Collect the bundle on the replayed State and describe it for the operator.
fn prepare(
    matched: &MatchedReplay<'_>,
    request: &ExportRequest,
    file: &str,
) -> Result<Prepared, String> {
    if !matches!(matched.report.outcome, ReplayCheckOutcome::Matched)
        || matched.report.start.height() >= matched.tip_height
        || matched.report.replayed_to != matched.tip_height
    {
        return Err("an AXT issuance export requires a complete nonempty matched replay".into());
    }
    if matched.state.network_id != request.network_id
        || request.network_id.as_genesis_hash() != &matched.genesis_hash
    {
        return Err("the AXT issuance request names another network".into());
    }
    let bundle = matched
        .state
        .axt_issuance_bundle_v1(
            request.source_height,
            request.source_tx_index,
            request.source_call,
            &request.target,
        )
        .map_err(|error| error.to_string())?;
    if bundle.authority.observed_height != matched.tip_height {
        return Err("the AXT issuing authority was not read at the replayed tip".into());
    }
    let bytes = encode_axt_issuance_v1(&bundle).map_err(|error| error.to_string())?;
    let report = describe(&bundle, file, &bytes)?;
    Ok(Prepared { bytes, report })
}

fn describe(
    bundle: &AxtIssuanceBundleV1,
    file: &str,
    bytes: &[u8],
) -> Result<ExportReport, String> {
    let AxtIssuanceBundleV1 { source, authority } = bundle;
    let deltas = source.transcripts.iter().flat_map(|row| &row.deltas);
    let asset = deltas
        .clone()
        .next()
        .ok_or("the source call has no transfer")?;
    Ok(ExportReport {
        schema: EXPORT_SCHEMA,
        network_id: hex::encode(source.anchor.network_id.as_bytes()),
        source_height: source.anchor.finalized_height,
        source_block_hash: hex::encode(source.anchor.block_header_hash.as_ref()),
        source_tx_index: source.receipt.source_tx_index,
        source_call: hex::encode(source.receipt.source_tx_commitment),
        asset_dataspace_id: source.anchor.dataspace_id.as_u64(),
        asset_definition: asset.asset_definition.to_string(),
        transfers: deltas
            .map(|delta| TransferReport {
                from: delta.from_account.to_string(),
                to: delta.to_account.to_string(),
                amount: delta.amount.to_string(),
            })
            .collect(),
        target_dataspace_id: authority.target.dataspace_id.as_u64(),
        target_code_hash: hex::encode(authority.target.code_hash.as_ref()),
        issuer: authority.context.issuer.to_string(),
        issuer_public_key: authority.issuer_public_key.to_string(),
        observed_height: authority.observed_height,
        observed_slot: authority.observed_slot,
        slot_length_ms: authority.slot_length_ms,
        next_handle_counter: authority.next_handle_counter,
        file: file.to_owned(),
        size: u64::try_from(bytes.len()).map_err(|error| error.to_string())?,
        sha256: hex::encode(iroha_crypto::sha256(bytes)),
    })
}

impl Prepared {
    /// Write the file once and read it back. An existing file always refuses.
    fn publish(&self, parent: &PrivateDirectory) -> Result<(), String> {
        let name = self.report.file.as_str();
        parent
            .write_atomic(name, &self.bytes, PublishMode::CreateNew)
            .map_err(|error| format!("cannot write the new AXT issuance file {name}: {error}"))?;
        let written = parent
            .read(name, self.bytes.len())
            .map_err(|error| error.to_string())?;
        if written.as_slice() != self.bytes {
            return Err(format!("the AXT issuance file {name} changed on readback"));
        }
        Ok(())
    }
}

impl AxtIssuanceExportArgs {
    /// Replay a copy of the stopped store, then export the requested source call.
    ///
    /// # Errors
    /// An invalid request, an unsafe or existing output, a replay that does not match through
    /// the durable tip, or a source call that cannot be issued. No file exists after an error
    /// from any of these checks.
    pub(crate) fn run(
        &self,
        config: &Config,
        pq_launcher: bool,
        request: &Path,
        config_path: Option<&Path>,
    ) -> ReportResult<(), MainError> {
        let output = self
            .axt_issuance_output
            .as_deref()
            .ok_or_else(|| failure("the AXT issuance export requires an output file"))?;
        let request = ExportRequest::read(request).map_err(failure)?;
        let destination =
            || sorafs_authority_inspect::output_destination(config, output, config_path);
        let path = destination().map_err(failure)?;
        let name = path
            .file_name()
            .and_then(std::ffi::OsStr::to_str)
            .ok_or_else(|| failure("the AXT issuance export needs a UTF-8 file name"))?;
        let parent = PrivateDirectory::open(
            path.parent()
                .ok_or_else(|| failure("missing private output parent"))?,
        )
        .change_context(MainError::CheckReplay)?;
        let mut exported = None;
        let replay = check_replay_observed(
            config,
            pq_launcher,
            |_, _| {},
            |matched, _| {
                let prepared = prepare(&matched, &request, name).map_err(failure)?;
                // Check the path again after the long replay. Then use only the original handle.
                if destination().map_err(failure)? != path {
                    return Err(failure("the AXT issuance destination changed"));
                }
                prepared.publish(&parent).map_err(failure)?;
                exported = Some(prepared.report);
                Ok(())
            },
        )?;
        let Some(axt_issuance) = exported else {
            return Err(failure(replay.failure_summary()));
        };
        let report = RunReport {
            replay,
            axt_issuance,
        };
        println!(
            "{}",
            norito::json::to_json(&report).map_err(|error| failure(error.to_string()))?
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests;
