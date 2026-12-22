//! Output the World commitments used by the SCCP CLI after an offline replay.
use super::*;
use iroha_core::sumeragi::certified_chain::{CurrentCutSourceLimits, read_current_certified_cut};
use iroha_data_model::{
    block::consensus::SumeragiRootScope,
    sumeragi::finality::{
        NATIVE_FINALITY_MAX_BLOCK_BYTES, NATIVE_FINALITY_MAX_BLOCK_COUNT,
        NATIVE_FINALITY_MAX_JOURNAL_BYTES,
    },
    sumeragi_finality::MAX_WORLD_STATE_SNAPSHOT_BYTES_V1,
};
use std::io::Write;

#[derive(JsonSerialize)]
struct SnapshotReceipt {
    height: u64,
    block_hash: String,
    genesis_hash: String,
    world_root: String,
    schema_hash: String,
    sha256: String,
}

fn export(matched: &MatchedReplay<'_>, path: &Path) -> Result<SnapshotReceipt, String> {
    let height = matched.tip_height;
    if height < 2 || matched.report.start.height() >= height {
        return Err(
            "SCCP World export requires an executed successor after the replay start".into(),
        );
    }
    const MIB: usize = 1024 * 1024;
    let _reservation = matched
        .state
        .ivm_execution_budget()
        .try_reserve_bytes(640 * MIB)
        .map_err(|error| error.to_string())?;
    let frames = AllocationBudget::new(128 * MIB);
    let graphs = AllocationBudget::new(256 * MIB);
    let world = AllocationBudget::new(128 * MIB);
    let output = AllocationBudget::new(128 * MIB);
    let view = matched
        .state
        .try_view_once()
        .map_err(|error| error.to_string())?;
    if view.network_id.as_genesis_hash() != &matched.genesis_hash
        || u64::try_from(view.height()).ok() != Some(height)
    {
        return Err("SCCP World replay height or genesis differs from the matched store".into());
    }
    let tip = read_current_certified_cut(
        &view,
        height,
        SumeragiRootScope::Global,
        CurrentCutSourceLimits::new(
            NATIVE_FINALITY_MAX_BLOCK_BYTES,
            NATIVE_FINALITY_MAX_JOURNAL_BYTES,
            NATIVE_FINALITY_MAX_BLOCK_COUNT,
        )?,
        &frames,
        &graphs,
    )
    .map_err(|error| error.to_string())?;
    if Some(tip.block_hash()) != view.latest_block_hash() || tip.height() != height {
        return Err("SCCP World certified block differs from replay".into());
    }
    drop(view);
    let (wire, schema_hash) = matched
        .state
        .with_native_sccp_origin_snapshot_v1(&tip, &world, |snapshot| {
            let wire = world_payout_export::retain_native(
                "world-snapshot.norito".into(),
                snapshot,
                MAX_WORLD_STATE_SNAPSHOT_BYTES_V1,
                &output,
            )?;
            Ok((wire, hex::encode(snapshot.schema_hash.as_ref())))
        })
        .map_err(|error| error.to_string())?;
    let receipt = SnapshotReceipt {
        height,
        block_hash: hex::encode(tip.block_hash().as_ref()),
        genesis_hash: hex::encode(matched.genesis_hash.as_ref()),
        world_root: hex::encode(tip.world_state_root().as_ref()),
        schema_hash,
        sha256: hex::encode(iroha_crypto::sha256(&wire.bytes)),
    };
    let mut temp = tempfile::NamedTempFile::new_in(path.parent().ok_or("missing output parent")?)
        .map_err(|error| error.to_string())?;
    temp.write_all(&wire.bytes)
        .map_err(|error| error.to_string())?;
    temp.as_file()
        .sync_all()
        .map_err(|error| error.to_string())?;
    temp.persist_noclobber(path)
        .map_err(|error| error.to_string())?;
    Ok(receipt)
}

/// Export the native snapshot consumed by SCCP origin authentication.
///
/// # Errors
/// Refuses an unmatched replay, an existing destination or a snapshot outside the native bounds.
pub fn run_sccp_world_export(
    config: &Config,
    path: &Path,
    config_path: Option<&Path>,
) -> ReportResult<(), MainError> {
    let output =
        sorafs_authority_inspect::output_destination(config, path, config_path).map_err(failure)?;
    let mut receipt = None;
    let report = check_replay_with_matched(config, |matched| {
        let dest = sorafs_authority_inspect::output_destination(config, &output, config_path)
            .map_err(failure)?;
        receipt = Some(export(&matched, &dest).map_err(failure)?);
        Ok(())
    })?;
    if !report.is_ok() {
        return Err(failure(report.failure_summary()));
    }
    let receipt =
        receipt.ok_or_else(|| failure("SCCP World export requires nonempty matched replay"))?;
    println!(
        "{}",
        norito::json::to_json(&receipt).map_err(|error| failure(error.to_string()))?
    );
    Ok(())
}
