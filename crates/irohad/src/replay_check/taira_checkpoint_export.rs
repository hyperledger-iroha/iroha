//! Export a portable checkpoint of the original Taira network above its format cut.
//!
//! This release cannot decode the original genesis, so a new client of that network starts from
//! a checkpoint above the last archived block. No server answer may select that checkpoint.
//!
//! The report of this command is what the exporting host says. It proves nothing to the
//! publisher of a client release. The publisher runs `taira-checkpoint-check` on their own
//! machine. That program computes the same values from the file and compares its encoding
//! boundary with the handoff that the four validators signed. Only then does the file ship,
//! together with that boundary.
//!
//! Compare every field down to `context_id` with independent validators, never the file. Two
//! honest validators can keep different valid signer sets for the same decision, so their files
//! at one height can differ. The SHA-256 identifies this one file on its way into the release.
//!
//! The export continues the matched offline replay of `--check-replay`. It only reads the
//! stopped store, signs nothing and writes one new file. The export itself uses no key. The
//! process still reads the consensus key and the transport key that its configuration names, as
//! every start of the node does. So prefer a copy of the stopped store on another host.

use super::*;
use iroha_core::sumeragi::finality::build_taira_checkpoint;
use iroha_data_model::sumeragi_finality::{
    SumeragiFinalityCheckpoint, SumeragiFinalityVerifier, pq::TAIRA_NETWORK_ID_V1,
};
use iroha_fs::{PrivateDirectory, PublishMode};

/// Options of the checkpoint export for the original Taira network.
#[derive(clap::Args, Clone, Debug, Default)]
pub(crate) struct TairaCheckpointOptions {
    /// After matched replay of a stopped store of the original Taira network, export the
    /// portable checkpoint at this height above the last archived block. For a client release
    /// use the second block above it, which all four validators signed. The third is allowed.
    /// The signed handoff proves no higher tip.
    /// Prints the encoding boundary, the height, the block hash, the certified result and
    /// context, and the SHA-256 of the file. Compare all but the SHA-256 with independent
    /// validators: honest stores can hold different signer sets. Then check the file with
    /// taira-checkpoint-check on the publisher's own machine before a client release ships it.
    /// Signs nothing. The export uses no key, but the process reads the consensus and transport
    /// keys that the configuration names. Prefer a copy of the stopped store on another host.
    #[arg(long, value_name = "HEIGHT", value_parser = clap::value_parser!(u64).range(1..),
        requires_all = ["check_replay", "taira_checkpoint_output"],
        conflicts_with_all = ["export_taira_history", "export_runtime_checkpoint",
            "fee_evidence_output", "recover_stock_row", "rehearse_sorafs_repair",
            "rehearse_taira_activation", "rehearse_taira_keyed_state",
            "runtime_addition_review_request", "world_payout_export_request",
            "ironwood_context_export_request"])]
    pub(crate) export_taira_checkpoint: Option<u64>,
    /// New absolute file under a private parent outside all node and configuration stores.
    #[arg(long, value_name = "NEW_FILE", requires_all = ["check_replay", "export_taira_checkpoint"])]
    taira_checkpoint_output: Option<PathBuf>,
}

/// What a publisher checks before release. Every hash is lowercase hexadecimal.
///
/// The fields down to `context_id` are the same in every honest store. The last three describe
/// this one file, whose certificate can name another valid signer set elsewhere.
#[derive(JsonSerialize)]
struct CheckpointReport {
    schema: &'static str,
    network_id: String,
    chain_id: String,
    foundation_height: u64,
    foundation_block_hash: String,
    last_archived_height: u64,
    last_archived_block_hash: String,
    archived_result: String,
    first_current_block_hash: String,
    current_result: String,
    height: u64,
    block_hash: String,
    result_hash: String,
    context_id: String,
    file: String,
    size: u64,
    sha256: String,
}

#[derive(JsonSerialize)]
struct RunReport {
    replay: ReplayCheckReportV1,
    checkpoint: CheckpointReport,
}

struct Prepared {
    bytes: Vec<u8>,
    report: CheckpointReport,
}

/// Build the checkpoint on the replayed State and load it once, as a client does.
fn prepare(matched: &MatchedReplay<'_>, height: u64, file: &str) -> Result<Prepared, String> {
    if !matches!(matched.report.outcome, ReplayCheckOutcome::Matched)
        || matched.report.start.height() >= matched.tip_height
        || matched.report.replayed_to != matched.tip_height
    {
        return Err("a Taira checkpoint requires a complete nonempty matched replay".into());
    }
    let view = matched
        .state
        .try_view_once()
        .map_err(|error| error.to_string())?;
    if view.network_id.as_genesis_hash() != &matched.genesis_hash
        || u64::try_from(view.height()).ok() != Some(matched.tip_height)
    {
        return Err("Taira checkpoint replay tip or configured genesis mismatch".into());
    }
    let boundary = matched
        .state
        .kura()
        .taira_encoding_boundary()
        .ok_or("missing Taira archive boundary")?;
    let checkpoint = build_taira_checkpoint(&view, height).map_err(|error| error.to_string())?;
    let bytes = checkpoint
        .encode_canonical()
        .map_err(|error| error.to_string())?;
    let loaded =
        SumeragiFinalityCheckpoint::decode_canonical(&bytes).map_err(|error| error.to_string())?;
    let chain_id = matched.state.chain_id.as_str();
    let (client, tip) = SumeragiFinalityVerifier::from_trusted_checkpoint_at_boundary(
        &loaded,
        &view.network_id,
        chain_id,
        Some(boundary),
    )
    .map_err(|error| error.to_string())?;
    if loaded != checkpoint
        || client.authenticated_height() != Some(height)
        || tip.height() != height
    {
        return Err("the exported Taira checkpoint does not load at its own height".into());
    }
    let report = CheckpointReport {
        schema: "iroha.taira-checkpoint-export.v1",
        network_id: hex::encode(view.network_id.as_bytes()),
        chain_id: chain_id.to_owned(),
        foundation_height: boundary.foundation_height,
        foundation_block_hash: hex::encode(boundary.foundation_block.as_ref()),
        last_archived_height: boundary.last_archived,
        last_archived_block_hash: hex::encode(boundary.archived_block.as_ref()),
        archived_result: hex::encode(boundary.archived_result),
        first_current_block_hash: hex::encode(boundary.current_block.as_ref()),
        current_result: hex::encode(boundary.current_result),
        height,
        block_hash: hex::encode(tip.header().hash().as_ref()),
        result_hash: hex::encode(tip.result().0),
        context_id: hex::encode(tip.context_id().as_ref()),
        file: file.to_owned(),
        size: u64::try_from(bytes.len()).map_err(|error| error.to_string())?,
        sha256: hex::encode(iroha_crypto::sha256(&bytes)),
    };
    Ok(Prepared { bytes, report })
}

impl Prepared {
    /// Write the file once and read it back. An existing file always refuses.
    fn publish(&self, parent: &PrivateDirectory) -> Result<(), String> {
        let name = self.report.file.as_str();
        parent
            .write_atomic(name, &self.bytes, PublishMode::CreateNew)
            .map_err(|error| format!("cannot write the new Taira checkpoint {name}: {error}"))?;
        let written = parent
            .read(name, self.bytes.len())
            .map_err(|error| error.to_string())?;
        if written.as_slice() != self.bytes {
            return Err(format!("the Taira checkpoint {name} changed on readback"));
        }
        Ok(())
    }
}

/// A new file outside every store, including the commissioned Taira history.
fn destination(
    config: &Config,
    output: &Path,
    config_path: Option<&Path>,
) -> Result<PathBuf, String> {
    let path = sorafs_authority_inspect::output_destination(config, output, config_path)?;
    let custody = std::env::current_dir()
        .map_err(|error| error.to_string())?
        .join("pq-finality");
    if path.starts_with(custody) {
        return Err("the Taira checkpoint overlaps the commissioned Taira history".into());
    }
    Ok(path)
}

impl TairaCheckpointOptions {
    /// Replay a copy of the stopped store, then export the checkpoint at `height`.
    ///
    /// # Errors
    /// Another network, an unsafe or existing output, a replay that does not match through the
    /// durable tip, or a height that is not a certified block above the last archived one.
    pub(crate) fn run(
        &self,
        config: &Config,
        pq_launcher: bool,
        height: u64,
        config_path: Option<&Path>,
    ) -> ReportResult<(), MainError> {
        let output = self
            .taira_checkpoint_output
            .as_deref()
            .ok_or_else(|| failure("the Taira checkpoint export requires an output file"))?;
        if NetworkId::from_genesis_hash(config.genesis.expected_hash).as_bytes()
            != &TAIRA_NETWORK_ID_V1
        {
            return Err(failure(
                "the Taira checkpoint export requires the original Taira network",
            ));
        }
        let path = destination(config, output, config_path).map_err(failure)?;
        let name = path
            .file_name()
            .and_then(std::ffi::OsStr::to_str)
            .ok_or_else(|| failure("the Taira checkpoint needs a UTF-8 file name"))?;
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
                let prepared = prepare(&matched, height, name).map_err(failure)?;
                // Check the path again after the long replay. Then use only the original handle.
                if destination(config, output, config_path).map_err(failure)? != path {
                    return Err(failure("the Taira checkpoint destination changed"));
                }
                prepared.publish(&parent).map_err(failure)?;
                exported = Some(prepared.report);
                Ok(())
            },
        )?;
        let Some(checkpoint) = exported else {
            return Err(failure(replay.failure_summary()));
        };
        let report = RunReport { replay, checkpoint };
        println!(
            "{}",
            norito::json::to_json(&report).map_err(|error| failure(error.to_string()))?
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests;
