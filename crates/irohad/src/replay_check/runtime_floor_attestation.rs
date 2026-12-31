//! Sign one startup floor only after restoring its exact checkpoint and replaying the locked store.
//!
//! The ordinary `--check-replay` command remains non-signing. This explicit stopped-node action
//! keeps the original Kura lock and bound snapshot artifacts until Core creates the statement.

use super::*;
use iroha_core::snapshot::checkpoints::{ReplayedFloorCheckpoint, SnapshotCheckpoints};
use iroha_data_model::runtime::checkpoint::{SignedStartupFloorAttestationV1, StartupFloorV1};

/// The existing floor-statement JSON shape, for relay through the ordinary runtime CLI.
#[derive(Debug, JsonSerialize)]
struct FloorStatement {
    floor: StartupFloorV1,
    attestation: SignedStartupFloorAttestationV1,
}

/// Rehearse the exact requested floor on a stopped store, then print this validator's statement.
///
/// # Errors
/// Missing or live store, untrusted genesis, absent exact checkpoint, incomplete or divergent
/// replay, changed source custody, local resource refusal, or a signer outside the final committee.
pub(crate) fn run_runtime_floor_attestation(
    config: &Config,
    height: u64,
) -> ReportResult<(), MainError> {
    let statement = floor_statement(config, height)?;
    let encoded = norito::json::to_json(&statement)
        .map_err(|error| Report::new(error).change_context(MainError::CheckReplay))?;
    println!("{encoded}");
    Ok(())
}

fn floor_statement(config: &Config, height: u64) -> ReportResult<FloorStatement, MainError> {
    let replayed = replay_exact_checkpoint(config, height)?;
    let (floor, attestation) =
        iroha_core::runtime::checkpoint::attest_replayed_floor(replayed, &config.common.key_pair)
            .map_err(|error| Report::new(error).change_context(MainError::CheckReplay))?;
    Ok(FloorStatement { floor, attestation })
}

/// Retain the locked original and the exact replayed checkpoint across a local snapshot
/// installation or an explicit floor attestation. This operation itself never signs.
pub(super) fn replay_exact_checkpoint(
    config: &Config,
    height: u64,
) -> ReportResult<ReplayedFloorCheckpoint, MainError> {
    if height == 0 {
        return Err(failure("checkpoint height must be positive"));
    }
    if !snapshot_mode_allows_restore(config.snapshot.mode) {
        return Err(failure(
            "exact checkpoint replay requires snapshot restoration",
        ));
    }
    let store_root = config.kura.store_dir.resolve_relative_path();
    // Emergency-Fast construction must never create a missing store for this action.
    std::fs::symlink_metadata(&store_root)
        .map_err(|error| Report::new(error).change_context(MainError::CheckReplay))?;
    let source = open_store_read_only(config)?;
    let tip = source
        .exact_durable_blocks_count()
        .map_err(|error| Report::new(error).change_context(MainError::CheckReplay))?;
    let tip_height = u64::try_from(tip)
        .map_err(|error| Report::new(error).change_context(MainError::CheckReplay))?;
    if height >= tip_height {
        return Err(failure(
            "exact checkpoint replay requires the checkpoint's certified successor",
        ));
    }
    let budget = AllocationBudget::new(config.pipeline.ivm_execution_max_bytes);
    let network = NetworkId::from_genesis_hash(config.genesis.expected_hash);
    let configured = config
        .snapshot
        .upgrade_checkpoint
        .checkpoint_for(&network)
        .map_err(failure)?;
    let approval = configured
        .as_ref()
        .map(|checkpoint| {
            if network.as_bytes() == &iroha_data_model::sumeragi_finality::pq::TAIRA_NETWORK_ID_V1 {
                return Err(failure(
                    "exact floor replay cannot read archived Taira genesis",
                ));
            }
            startup_preparation::authenticate_adoption(
                config,
                checkpoint,
                config.genesis.file.is_some(),
            )
            .map_err(failure)
        })
        .transpose()?;
    let (genesis, consensus_mode, context) = if let Some(approved) = &approval {
        let metadata = approved.facts().genesis.handshake;
        (None, metadata.mode.into(), metadata.sumeragi_context)
    } else {
        let stored_genesis = source
            .get_block(NonZeroUsize::MIN, &budget)
            .map_err(|error| Report::new(error).change_context(MainError::CheckReplay))?
            .ok_or_else(|| failure("exact checkpoint replay requires original signed genesis"))?;
        let genesis: &SignedBlock = stored_genesis.as_ref();
        ResolvedGenesisTrustAnchor::resolve(
            &config.genesis.public_key,
            config.genesis.expected_hash,
            None,
        )
        .and_then(|anchor| anchor.verify(genesis))
        .change_context(MainError::CheckReplay)?;
        require_authenticated_genesis_crypto_implementations(genesis, &config.genesis.public_key)
            .change_context(MainError::CheckReplay)?;
        let (consensus_mode, context) =
            signed_genesis_context_metadata(genesis).map_err(failure)?;
        (Some(stored_genesis), consensus_mode, context)
    };
    startup_root_topology::validate(&config.nexus, consensus_mode, context.root_scope)
        .map_err(failure)?;
    let manifests = freeze_lane_manifests_for_startup_replay(&config.nexus)
        .map_err(|error| Report::new(error).change_context(MainError::CheckReplay))?;
    let started = Instant::now();
    let mut reported = 0;
    eprintln!("checkpoint: copying the stopped store through height {tip_height}");
    let copy = replay_check::copy_store_with_history(
        &source,
        &config.kura,
        &config.nexus.lane_config,
        &config.nexus.configured_lane_catalog,
        approval.map(|a| iroha_core::kura::PredecessorHistory::Approved(Box::new(a))),
        &mut |bytes| {
            if bytes >= reported + COPY_PROGRESS_BYTES {
                reported = bytes;
                eprintln!(
                    "checkpoint: copied {} MiB ({} s)",
                    bytes >> 20,
                    started.elapsed().as_secs()
                );
            }
        },
    )
    .map_err(|error| Report::new(error).change_context(MainError::CheckReplay))?;
    // This empty object supplies configuration only. The opaque Core owner restores H into
    // a separate State; neither an empty fallback nor a different snapshot can satisfy it.
    let mut template =
        state_configuration_template(config, &copy, &budget, genesis.as_deref(), network)?;
    install_zk_config_before_kura_replay(&mut template, config)
        .change_context(MainError::CheckReplay)?;
    apply_state_runtime_config_before_snapshot_auth(&mut template, config)
        .map_err(|error| Report::new(error).change_context(MainError::CheckReplay))?;
    let verification_key = config
        .snapshot
        .verification_public_key
        .as_ref()
        .unwrap_or_else(|| config.common.key_pair.public_key());
    let checkpoints = SnapshotCheckpoints::from_config(
        &config.snapshot,
        verification_key.clone(),
        AllocationBudget::new(config.snapshot.max_read_buffer_bytes.get()),
    );
    let compliance = load_lane_compliance_for_startup_replay(&config.nexus)
        .change_context(MainError::CheckReplay)?;
    let restored = checkpoints
        .restore_exact_for_floor(
            height,
            source,
            &template,
            &config.nexus,
            &manifests,
            compliance,
            config.snapshot.resources,
        )
        .map_err(|error| Report::new(error).change_context(MainError::CheckReplay))?;
    drop(template);
    eprintln!("checkpoint: replaying exact checkpoint {height} to {tip_height}");
    let completed = restored
        .replay(&mut |height, stored| {
            if height.is_multiple_of(PROGRESS_INTERVAL) || height == stored {
                eprintln!("checkpoint: replayed {height}/{stored}");
            }
        })
        .map_err(|error| Report::new(error).change_context(MainError::CheckReplay))?;
    completed
        .require_adoption(configured.as_ref())
        .map_err(failure)?;
    Ok(completed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replay_check::tests::{populate_store, store_config, tree};

    #[test]
    fn floor_attestation_refuses_zero_missing_and_empty_stores_without_writing() {
        let root = tempfile::tempdir().unwrap();
        let config = store_config(root.path());
        assert!(run_runtime_floor_attestation(&config, 0).is_err());
        assert!(run_runtime_floor_attestation(&config, 1).is_err());
        assert!(!config.kura.store_dir.resolve_relative_path().exists());
        populate_store(&config, 0);
        let before = tree(root.path());
        assert!(floor_statement(&config, 1).is_err());
        assert_eq!(tree(root.path()), before);
    }

    #[test]
    fn floor_attestation_refuses_live_and_untrusted_stores_without_writing() {
        let root = tempfile::tempdir().unwrap();
        let config = store_config(root.path());
        populate_store(&config, 3);
        // The owner holds the exclusive store-root lock, as a running node does. Fast takes that
        // lock without the Strict canonical preflight, which refuses this fixture's populated
        // store because no State ever bound it.
        let mut owner_kura = config.kura.clone();
        owner_kura.init_mode = InitMode::Fast;
        let (owner, _) = Kura::new_with_configured_lane_catalog(
            &owner_kura,
            &config.nexus.lane_config,
            &config.nexus.configured_lane_catalog,
        )
        .unwrap();
        let error = floor_statement(&config, 1).unwrap_err();
        assert!(format!("{error:?}").contains("cannot open Kura store"));
        drop(owner);
        let before = tree(root.path());
        let error = floor_statement(&config, 1).unwrap_err();
        assert!(format!("{error:?}").contains("genesis"));
        assert_eq!(tree(root.path()), before);
    }
}
