//! `--check-replay` store handling, report and flag tests. Replay of genuine certified copies
//! (match, divergence, missing history, snapshot start, upgrade checkpoint) is covered by
//! `iroha_core`'s `sumeragi::node::replay::check` tests.

use super::*;
use crate::config_tests::minimal_config_table;
use iroha_config::base::toml::TomlSource;
use iroha_core::sumeragi::{
    node::replay_check::{ComponentDifference, ReplayDivergence, ResultComponent},
    test_chain::{CertifiedTestChain, TestChainConfig},
};
use std::{collections::BTreeMap, io::Read, time::SystemTime};

/// A minimal configuration whose Kura and snapshot roots live under `root`.
pub(super) fn store_config(root: &Path) -> Config {
    let mut config = Config::from_toml_source(TomlSource::inline(minimal_config_table()))
        .expect("minimal config parses");
    config.kura.store_dir = WithOrigin::inline(root.join("kura"));
    // The minimal fixture's 4 KiB budget cannot hold Kura's fixed baseline.
    config.kura.max_disk_usage_bytes = iroha_config::base::util::Bytes(0);
    // Publish the commit marker with every fixture append, as a committed node store has it.
    config.kura.fsync_mode = iroha_config::kura::FsyncMode::Always;
    config.snapshot.store_dir = WithOrigin::inline(root.join("snapshot"));
    config
}

/// Persist original signed genesis and certified successors of a chain the configuration does
/// not trust into a Strict Kura.
pub(super) fn populate_store(config: &Config, blocks: u64) {
    let (kura, _) = Kura::new_with_configured_lane_catalog(
        &config.kura,
        &config.nexus.lane_config,
        &config.nexus.configured_lane_catalog,
    )
    .expect("initialize Strict Kura");
    let mut chain =
        CertifiedTestChain::start(TestChainConfig::new(iroha_core::state::World::new(), 1_000))
            .expect("execute original signed genesis");
    for height in 1..=blocks {
        if height > 1 {
            chain.commit(Vec::new());
        }
        kura.persist_block_immediate_for_bench(chain.committed(height).block())
            .expect("persist fixture block");
    }
    drop(kura);
}

#[test]
fn pinned_adoption_refuses_portable_prefix_before_export_or_transport() {
    let root = tempfile::tempdir().unwrap();
    let mut config = store_config(root.path());
    require_portable_history(&config).unwrap();
    config.snapshot.upgrade_checkpoint =
        iroha_config::parameters::user::SnapshotUpgradeCheckpoint {
            height: Some(2),
            block_hash: Some("01".repeat(32)),
            adoption_record: Some("02".repeat(32)),
        };
    let destination = root.path().join("package");
    let before = tree(root.path());
    for refusal in [
        run_runtime_checkpoint_export(&config, 3, &destination, None),
        run_runtime_checkpoint_receive(&config, "invalid", None, &destination, None),
    ] {
        let error = refusal.unwrap_err();
        assert!(
            format!("{error:?}").contains("cannot authenticate a pinned adoption"),
            "{error:?}"
        );
    }
    assert!(!destination.exists());
    assert_eq!(tree(root.path()), before);
}

#[test]
fn replay_refuses_incomplete_adoption_before_releasing_an_export_or_changing_the_source() {
    let root = tempfile::tempdir().unwrap();
    let mut config = store_config(root.path());
    populate_store(&config, 2);
    let before = tree(root.path());
    config.kura.init_mode = InitMode::Strict;
    config.genesis.file = None;
    config.snapshot.mode = SnapshotMode::Readonly;
    config.snapshot.upgrade_checkpoint =
        iroha_config::parameters::user::SnapshotUpgradeCheckpoint {
            height: Some(2),
            block_hash: Some("01".repeat(32)),
            adoption_record: None,
        };
    for (pin, reason) in [
        (None, "needs adoption_record"),
        (Some("02".repeat(32)), "reading adoption certificate"),
    ] {
        config.snapshot.upgrade_checkpoint.adoption_record = pin;
        let error = check_replay_then(&config, |_| panic!("unapproved replay released an export"))
            .unwrap_err();
        assert!(format!("{error:?}").contains(reason), "{error:?}");
        assert_eq!(tree(root.path()), before);
    }
}

/// Keep the adopted store and its nested replay and export checks on one worker.
/// The archive and State frames together can exceed libtest's stack in debug builds.
pub(super) fn run_taira_case(test: fn()) {
    std::thread::Builder::new()
        .name("taira-replay".into())
        .stack_size(32 * 1024 * 1024)
        .spawn(test)
        .expect("spawn Taira replay fixture")
        .join()
        .unwrap_or_else(|failure| std::panic::resume_unwind(failure));
}

#[test]
fn replayed_adoption_anchor_requires_the_operator_checkpoint_even_after_snapshot_restore() {
    run_taira_case(check_replayed_adoption_anchor);
}

fn check_replayed_adoption_anchor() {
    use iroha_config::parameters::user::UpgradeCheckpoint;
    use iroha_core::state::upgrade_checkpoint::{
        require_replayed_anchor, require_restored_adoption,
    };
    let store = iroha_core::sumeragi::certified_chain::AdoptedTairaStore::new(3, 3);
    let state = store.state();
    let network = state.network_id_ref();
    let anchor = iroha_core::runtime::checkpoint::committed_anchor(&state.world_view()).unwrap();
    let mut configured = UpgradeCheckpoint {
        height: anchor.record.height,
        block_hash: anchor.record.block_hash,
        adoption_record: None,
    };
    let height = u64::try_from(state.committed_height()).unwrap();
    require_restored_adoption(state, network, Some(&configured), Some(height)).unwrap();
    assert!(require_restored_adoption(state, network, Some(&configured), None).is_err());
    require_replayed_anchor(state, network, Some(&configured)).unwrap();
    assert!(require_replayed_anchor(state, network, None).is_err());
    configured.block_hash[0] ^= 1;
    assert!(require_replayed_anchor(state, network, Some(&configured)).is_err());
}

/// Every file under `root` with its bytes and modification time.
pub(super) fn tree(root: &Path) -> BTreeMap<PathBuf, (Vec<u8>, SystemTime)> {
    let mut files = BTreeMap::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&directory) else {
            continue;
        };
        for entry in entries {
            let path = entry.expect("directory entry").path();
            let metadata = std::fs::symlink_metadata(&path).expect("entry metadata");
            if metadata.is_dir() {
                pending.push(path);
            } else if metadata.is_file() {
                // A read past EOF on the empty Kura lock conflicts with the live
                // byte-range lock on Windows. Check every byte in the observed extent.
                let mut file = std::fs::File::open(&path).expect("open store file");
                let mut bytes = vec![0; usize::try_from(metadata.len()).expect("store file size")];
                file.read_exact(&mut bytes).expect("read store file");
                assert_eq!(file.metadata().unwrap().len(), metadata.len());
                files.insert(
                    path,
                    (bytes, metadata.modified().expect("modification time")),
                );
            }
        }
    }
    files
}

#[test]
fn inventory_keeps_empty_locked_files_and_complete_nonempty_bytes() {
    let root = tempfile::tempdir().unwrap();
    let lock_path = root.path().join("locked");
    let lock = std::fs::File::create_new(&lock_path).unwrap();
    lock.lock().unwrap();
    let data = root.path().join("block");
    std::fs::write(&data, b"\0block\xff").unwrap();
    let files = tree(root.path());
    assert_eq!(files.len(), 2);
    assert!(files[&lock_path].0.is_empty());
    assert_eq!(files[&data].0, b"\0block\xff");
}

#[test]
fn configuration_template_keeps_original_funding_without_claiming_executed_history() {
    let root = tempfile::tempdir().unwrap();
    let config = store_config(root.path());
    let (kura, _) = Kura::new_with_configured_lane_catalog(
        &config.kura,
        &config.nexus.lane_config,
        &config.nexus.configured_lane_catalog,
    )
    .unwrap();
    let chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
    let committed = chain.committed(1);
    let genesis = committed.block();
    kura.persist_block_immediate_for_bench(genesis).unwrap();
    let budget = AllocationBudget::new(config.pipeline.ivm_execution_max_bytes);
    let before = tree(root.path());
    let template =
        state_configuration_template(&config, &kura, &budget, Some(genesis), chain.network_id())
            .unwrap();
    assert!(template.ivm_execution_budget().same_pool(&budget));
    assert_eq!(template.committed_height(), 0);
    assert!(template.view().native_execution_tip().is_none());
    assert_eq!(kura.exact_durable_blocks_count().unwrap(), 1);
    assert_eq!(tree(root.path()), before);
}

#[test]
fn repair_continuation_never_runs_without_authenticated_replay() {
    let root = tempfile::tempdir().expect("temporary store root");
    let mut called = false;
    let report = check_replay_then(&store_config(root.path()), |_| {
        called = true;
        Ok(())
    })
    .expect("missing store remains an ordinary empty replay report");
    assert!(!report.is_ok());
    assert!(
        !called,
        "an unstarted replay cannot grant a repair execution context"
    );
    assert!(!root.path().join("kura").exists());
}

#[test]
fn check_replay_reports_a_missing_store_as_nothing_to_replay() {
    let root = tempfile::tempdir().expect("temporary store root");
    let report = check_replay(&store_config(root.path())).expect("inspect missing store");
    assert_eq!(
        report,
        ReplayCheckReportV1 {
            tip_height: 0,
            start: ReplayStartV1 {
                height: 0,
                source: START_NONE.to_owned(),
            },
            replayed_to: 0,
            outcome: OUTCOME_EMPTY.to_owned(),
            divergence: None,
            missing_height: None,
            kagemusha_suffix_rows: None,
            sorafs_authority_inventory: None,
            taira_replay_compatibility: None,
        }
    );
    assert!(
        !report.is_ok(),
        "a store with nothing to replay qualifies no build"
    );
    assert!(report.failure_summary().contains("holds no blocks"));
    assert!(
        !root.path().join("kura").exists(),
        "the check never creates a store"
    );
}

#[test]
fn check_replay_reads_an_empty_store_without_writing() {
    let root = tempfile::tempdir().expect("temporary store root");
    let config = store_config(root.path());
    populate_store(&config, 0);
    let before = tree(root.path());
    let report = check_replay(&config).expect("inspect empty store");
    assert_eq!(report, ReplayCheckReportV1::unstarted(0, None));
    assert_eq!(report.outcome, OUTCOME_EMPTY);
    assert!(!report.is_ok(), "an empty store qualifies no build");
    assert_eq!(
        tree(root.path()),
        before,
        "the check never writes the store"
    );
}

#[test]
fn check_replay_refuses_a_store_owned_by_a_running_node() {
    let root = tempfile::tempdir().expect("temporary store root");
    let config = store_config(root.path());
    populate_store(&config, 0);
    let (owner, _) = Kura::new_with_configured_lane_catalog(
        &config.kura,
        &config.nexus.lane_config,
        &config.nexus.configured_lane_catalog,
    )
    .expect("a node owns the store");
    let error = check_replay(&config).expect_err("a locked store is refused");
    assert!(matches!(error.current_context(), MainError::CheckReplay));
    assert!(
        format!("{error:?}").contains("cannot open Kura store"),
        "{error:?}"
    );
    drop(owner);
    check_replay(&config).expect("the released store opens");
}

#[test]
fn adopted_replay_and_storage_require_the_original_checkpoint_before_genesis_decode() {
    let root = tempfile::tempdir().unwrap();
    let mut config = store_config(root.path());
    populate_store(&config, 1);
    let before = tree(root.path());
    assert!(commissioned_history(&config).unwrap().is_none());
    config.kura.init_mode = InitMode::Strict;
    config.genesis.file = None;
    config.snapshot.mode = SnapshotMode::Readonly;
    config.snapshot.upgrade_checkpoint =
        iroha_config::parameters::user::SnapshotUpgradeCheckpoint {
            height: Some(3),
            block_hash: Some("11".repeat(32)),
            adoption_record: Some("22".repeat(32)),
        };
    let missing = crate::compatibility_probe::check_storage(&config).unwrap_err();
    assert!(missing.contains("adoption certificate"), "{missing}");
    assert_eq!(tree(root.path()), before);
    config.genesis.expected_hash = iroha_crypto::HashOf::from_untyped_unchecked(
        iroha_crypto::Hash::prehashed(iroha_data_model::sumeragi_finality::pq::TAIRA_NETWORK_ID_V1),
    );
    config.kura.init_mode = InitMode::Strict;
    config.genesis.file = None;
    config.snapshot.mode = SnapshotMode::Readonly;
    config.snapshot.upgrade_checkpoint = Default::default();
    let error = check_replay(&config).unwrap_err();
    assert!(format!("{error:?}").contains("original foundation checkpoint"));
    let error = crate::compatibility_probe::check_storage(&config).unwrap_err();
    assert!(error.contains("original foundation checkpoint"));
    config.genesis.file = Some(WithOrigin::inline(root.path().join("unused")));
    assert!(
        format!("{:?}", commissioned_history(&config).unwrap_err()).contains("replacement genesis")
    );
    config.genesis.file = None;
    config.kura.init_mode = InitMode::Fast;
    assert!(
        format!("{:?}", commissioned_history(&config).unwrap_err()).contains("strict snapshot")
    );
    assert_eq!(tree(root.path()), before);
}

#[test]
fn check_replay_authenticates_signed_genesis_before_replay_and_never_writes() {
    let root = tempfile::tempdir().expect("temporary store root");
    let config = store_config(root.path());
    populate_store(&config, 3);
    let before = tree(root.path());
    let error = check_replay(&config).expect_err("a genesis the configuration does not trust");
    assert!(matches!(error.current_context(), MainError::CheckReplay));
    let rendered = format!("{error:?}");
    assert!(rendered.contains("genesis"), "{rendered}");
    assert_eq!(
        tree(root.path()),
        before,
        "the check never writes the store"
    );
}

#[test]
fn checkpoint_receive_rejects_copied_tip_drift() {
    let root = tempfile::tempdir().unwrap();
    let config = store_config(root.path());
    populate_store(&config, 2);
    let copy = open_store_read_only(&config).unwrap();
    let second = NonZeroUsize::new(2).unwrap();
    let expected = copy.get_durable_block_hash(second).unwrap();
    require_copied_tip(&copy, second, expected).unwrap();
    let foreign = copy.get_durable_block_hash(NonZeroUsize::MIN).unwrap();
    assert!(require_copied_tip(&copy, second, foreign).is_err());
    for expected_height in [1, 3] {
        assert!(
            require_copied_tip(&copy, NonZeroUsize::new(expected_height).unwrap(), expected)
                .is_err()
        );
    }
}

#[test]
fn replay_history_conflict_requires_the_specific_refusal_and_durable_identities() {
    let root = tempfile::tempdir().unwrap();
    let config = store_config(root.path());
    populate_store(&config, 3);
    let kura = open_store_read_only(&config).unwrap();
    let hash = |height| {
        kura.get_durable_block_hash(NonZeroUsize::new(height).unwrap())
            .unwrap()
    };
    let network = NetworkId::from_genesis_hash(hash(1));
    let checkpoint = UpgradeCheckpointV1 {
        height: 2,
        block_hash: hash(2),
    };
    let required = TryReadSnapshotError::NativeExecutionReplayRequired;
    let conflict = replay_history_conflict(&required, &kura, network, checkpoint, 3).unwrap();
    let json = norito::json::to_json(&conflict).unwrap();
    let value: norito::json::Value = norito::json::from_str(&json).unwrap();
    let text = |key: &str| value.get(key).unwrap().as_str().unwrap();
    assert_eq!(text("outcome"), "incompatible");
    assert_eq!(text("reason"), "history_boundary_requires_genesis_replay");
    assert_eq!(text("network_id"), network.to_string());
    assert_eq!(value.get("tip_height").unwrap().as_u64(), Some(3));
    assert_eq!(
        text("tip_hash"),
        crate::compatibility_probe::hex_hash(hash(3))
    );
    assert_eq!(value.get("boundary_height").unwrap().as_u64(), Some(2));
    assert_eq!(
        text("boundary_hash"),
        crate::compatibility_probe::hex_hash(hash(2))
    );
    assert!(value.get("selection_id").is_none());
    assert!(value.get("missing_definition").is_none());
    for error in [
        TryReadSnapshotError::NotFound,
        TryReadSnapshotError::SignatureInvalid("fixture".into()),
        TryReadSnapshotError::SuccessorRequired { snapshot_height: 3 },
        TryReadSnapshotError::NonCanonicalSnapshotPayload,
    ] {
        assert!(replay_history_conflict(&error, &kura, network, checkpoint, 3).is_none());
    }
    for height in [0, 2, 4] {
        assert!(replay_history_conflict(&required, &kura, network, checkpoint, height).is_none());
    }
    let other = NetworkId::from_genesis_hash(hash(2));
    assert!(replay_history_conflict(&required, &kura, other, checkpoint, 3).is_none());
    let first = UpgradeCheckpointV1 {
        height: 1,
        block_hash: hash(1),
    };
    assert!(replay_history_conflict(&required, &kura, network, first, 3).is_none());
    let foreign = UpgradeCheckpointV1 {
        block_hash: hash(3),
        ..checkpoint
    };
    assert!(replay_history_conflict(&required, &kura, network, foreign, 3).is_none());
}

#[test]
fn reports_project_the_core_verdict_and_roundtrip_through_norito_json() {
    let diverged = ReplayCheckReportV1::from_core(
        9,
        &ReplayCheckReport {
            start: ReplayCheckStart::Snapshot(5),
            replayed_to: 7,
            outcome: ReplayCheckOutcome::Diverged(Box::new(ReplayDivergence {
                height: 8,
                first: ComponentDifference {
                    component: ResultComponent::WorldStateRoot,
                    expected: "aa".repeat(32),
                    actual: "bb".repeat(32),
                },
                components: vec![ResultComponent::WorldStateRoot, ResultComponent::Schedule],
            })),
        },
    );
    assert_eq!(
        diverged,
        ReplayCheckReportV1 {
            tip_height: 9,
            start: ReplayStartV1 {
                height: 5,
                source: START_SNAPSHOT.to_owned(),
            },
            replayed_to: 7,
            outcome: OUTCOME_DIVERGED.to_owned(),
            divergence: Some(ReplayDivergenceV1 {
                height: 8,
                component: "world_state_root".to_owned(),
                expected: "aa".repeat(32),
                actual: "bb".repeat(32),
                differing_components: vec!["world_state_root".to_owned(), "schedule".to_owned()],
            }),
            missing_height: None,
            kagemusha_suffix_rows: None,
            sorafs_authority_inventory: None,
            taira_replay_compatibility: None,
        }
    );
    assert!(!diverged.is_ok());
    let summary = diverged.failure_summary();
    assert!(
        summary.contains("block 8") && summary.contains("world_state_root"),
        "{summary}"
    );
    let json = norito::json::to_json(&diverged).expect("encode replay report");
    assert_eq!(
        norito::json::from_str::<ReplayCheckReportV1>(&json).expect("decode replay report"),
        diverged
    );
    assert!(
        norito::json::from_str::<ReplayCheckReportV1>(&json.replacen('{', "{\"unexpected\":1,", 1))
            .is_err(),
        "unknown fields are rejected"
    );

    let missing = ReplayCheckReportV1::from_core(
        9,
        &ReplayCheckReport {
            start: ReplayCheckStart::Genesis,
            replayed_to: 6,
            outcome: ReplayCheckOutcome::MissingHistory { height: 7 },
        },
    );
    assert_eq!(missing.outcome, OUTCOME_MISSING_HISTORY);
    assert_eq!(missing.missing_height, Some(7));
    assert_eq!(missing.divergence, None);
    assert_eq!(
        missing.start,
        ReplayStartV1 {
            height: 0,
            source: START_GENESIS.to_owned(),
        }
    );
    assert!(!missing.is_ok());
    assert!(missing.failure_summary().contains("height 7"));

    let matched = ReplayCheckReportV1::from_core(
        9,
        &ReplayCheckReport {
            start: ReplayCheckStart::Genesis,
            replayed_to: 9,
            outcome: ReplayCheckOutcome::Matched,
        },
    );
    assert!(matched.is_ok());
    assert_eq!(matched.replayed_to, 9);

    let unstarted = ReplayCheckReportV1::unstarted(4, Some(1));
    assert_eq!(unstarted.outcome, OUTCOME_MISSING_HISTORY);
    assert_eq!(unstarted.start.source, START_NONE);
    assert!(!unstarted.is_ok());
    for projection in [&diverged, &missing, &unstarted, &matched] {
        assert!(projection.taira_replay_compatibility.is_none());
        assert!(
            !norito::json::to_json(projection)
                .unwrap()
                .contains("taira_replay_compatibility")
        );
    }
}

#[test]
fn check_replay_flag_excludes_the_other_offline_checks() {
    let args = crate::Args::try_parse_from(["iroha3d", "--check-replay"]).expect("flag parses");
    assert!(args.startup.check_replay);
    for other in ["--check-storage", "--check-config"] {
        assert!(
            crate::Args::try_parse_from(["iroha3d", "--check-replay", other]).is_err(),
            "--check-replay with {other}"
        );
    }
}

#[test]
fn check_replay_error_is_described() {
    let message = MainError::CheckReplay.to_string();
    assert!(message.contains("replay"), "{message}");
}

/// Re-execute the original signed frames from height zero into a separate, pristine State.
/// A live fixture tip has no snapshot claim and cannot authorize an inspection.
pub(super) fn replay_certified_fixture(
    mut config: TestChainConfig,
    tip: u64,
) -> (
    CertifiedTestChain,
    Arc<State>,
    ReplayCheckReport,
    replay_check::PreparedReplayIdentity,
) {
    config.clock_bootstrap_in_genesis = true;
    let mut destination = TestChainConfig::new(World::new(), config.genesis_time_ms);
    destination.clock_bootstrap_in_genesis = true;
    destination.genesis_instructions = config.genesis_instructions.clone();
    let mut chain = CertifiedTestChain::start(config).expect("original signed genesis");
    for _ in 2..=tip {
        chain.commit(Vec::new());
    }
    assert_eq!(chain.height(), tip);
    let before = tree(&chain.kura().store_root());
    let destination = CertifiedTestChain::prepare(destination).unwrap();
    let state = destination.state;
    assert_eq!(state.network_id, chain.network_id());
    assert_eq!(state.committed_height(), 0);
    for height in 1..=tip {
        destination
            .kura
            .store_block(chain.committed(height).block().clone())
            .unwrap();
    }
    let mut replayed = Vec::new();
    let (core, prepared) = replay_check::check_replay_with_identity(
        ReplayCheckInputs {
            state: Arc::clone(&state),
            source_lanes: chain.kura().store_root().join("lanes"),
            genesis_account: chain.genesis_account().clone(),
            consensus_mode: iroha_data_model::parameter::system::ConsensusMode::Permissioned,
        },
        &mut |height, _| replayed.push(height),
    )
    .expect("replay the original frames in a pristine State");
    assert_eq!(core.start, ReplayCheckStart::Genesis);
    assert_eq!(replayed, (1..=tip).collect::<Vec<_>>());
    assert_eq!(core.outcome, ReplayCheckOutcome::Matched);
    assert_eq!(core.replayed_to, tip);
    assert_eq!(
        state.view().native_execution_tip(),
        chain.state().view().native_execution_tip()
    );
    assert_eq!(tree(&chain.kura().store_root()), before);
    let identity = prepared.expect("a matched nonempty replay must retain its prepared identity");
    assert_eq!(identity.consensus_fingerprint, chain.instance().0);
    (chain, state, core, identity)
}

#[test]
fn matched_genesis_replay_cannot_authorize_taira_archive_inspection() {
    let (chain, state, core, identity) =
        replay_certified_fixture(TestChainConfig::new(World::new(), 1_000), 2);
    let probe = store_config(&state.kura().store_root());
    let refused = taira_compatibility::capture(
        &probe,
        crate::test_build_metadata(),
        &state,
        &core,
        chain.height(),
        Some(identity),
    )
    .expect_err("a matched current genesis has no Taira archive authority");
    assert!(format!("{refused:?}").contains("missing signed Taira origin"));
}

#[test]
fn matched_replay_inventory_uses_real_final_state_and_keeps_replay_success_on_refusal() {
    use iroha_data_model::{
        isi::{Grant, Register},
        permission::Permission,
        role::Role,
    };
    use iroha_executor_data_model::permission::sorafs::CanSetSorafsReservePolicy;

    // Replay both signed genesis and its certified successor. A live State at the
    // source tip cannot serve as an authenticated snapshot start.
    for protected in 0..3 {
        let mut config = TestChainConfig::new(World::new(), 1_000);
        let authority = AccountId::new(config.genesis_key.public_key().clone());
        match protected {
            0 => {}
            1 => config.genesis_instructions.push(
                Grant::account_permission(Permission::from(CanSetSorafsReservePolicy), authority)
                    .into(),
            ),
            2 => config.genesis_instructions.push(
                Register::role(Role::new(
                    "sorafs_gateway_compliance_operator".parse().unwrap(),
                    authority,
                ))
                .into(),
            ),
            _ => unreachable!(),
        }
        let (chain, state, core, _) = replay_certified_fixture(config, 2);
        let selection = chain
            .state()
            .view()
            .world()
            .runtime_selection()
            .id()
            .unwrap();
        let tip = chain.height();
        let mut report = ReplayCheckReportV1::from_core(tip, &core);
        assert!(report.taira_replay_compatibility.is_none());
        assert_eq!(
            report.sorafs_authority_inventory, None,
            "verdict projection alone has no inventory"
        );
        report.sorafs_authority_inventory =
            inventory_after_matched_replay(tip, &core, &state).expect("same final State view");
        let inventory = report.sorafs_authority_inventory.as_ref().unwrap();
        assert_eq!(inventory.height, tip);
        assert_eq!(inventory.selection_id, hex::encode(selection.0));
        assert_eq!(inventory.inventory_clear, protected == 0);
        let exact_native_reason =
            iroha_core::runtime::validate_sorafs_authority_activation_inventory(
                state.view().world(),
            )
            .err();
        assert_eq!(inventory.failure_reason, exact_native_reason);
        if protected == 1 {
            assert_eq!(
                inventory.failure_reason.as_deref(),
                Some("SoraFS authority activation requires no preexisting protected direct grants")
            );
        } else if protected == 2 {
            assert_eq!(
                inventory.failure_reason.as_deref(),
                Some(
                    "SoraFS authority activation requires no protected role grants and an absent compliance role"
                )
            );
        }
        assert!(
            report.is_ok(),
            "an inventory refusal must not change the replay verdict/exit"
        );
        assert_eq!(report.outcome, OUTCOME_MATCHED);
        assert_eq!(state.committed_height() as u64, tip);
        assert_eq!(
            state.view().world().runtime_selection().id().unwrap(),
            selection
        );
        let json = norito::json::to_json(&report).unwrap();
        assert_eq!(
            norito::json::from_str::<ReplayCheckReportV1>(&json).unwrap(),
            report
        );
    }
}

#[test]
fn inventory_observation_requires_a_matched_nonempty_exact_final_cut() {
    let chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000))
        .expect("real original signed genesis");
    let state = chain.state();
    let tip = chain.height();
    let matched = ReplayCheckReport {
        start: ReplayCheckStart::Snapshot(tip),
        replayed_to: tip,
        outcome: ReplayCheckOutcome::Matched,
    };
    let missing = ReplayCheckReport {
        outcome: ReplayCheckOutcome::MissingHistory { height: tip + 1 },
        ..matched.clone()
    };
    let diverged = ReplayCheckReport {
        outcome: ReplayCheckOutcome::Diverged(Box::new(ReplayDivergence {
            height: tip,
            first: ComponentDifference {
                component: ResultComponent::WorldStateRoot,
                expected: "aa".repeat(32),
                actual: "bb".repeat(32),
            },
            components: vec![ResultComponent::WorldStateRoot],
        })),
        ..matched.clone()
    };
    for report in [&missing, &diverged] {
        assert_eq!(
            inventory_after_matched_replay(tip, report, state).unwrap(),
            None
        );
        assert_eq!(
            ReplayCheckReportV1::from_core(tip, report).sorafs_authority_inventory,
            None
        );
    }
    assert_eq!(
        inventory_after_matched_replay(0, &matched, state).unwrap(),
        None
    );
    assert_eq!(
        ReplayCheckReportV1::unstarted(0, None).sorafs_authority_inventory,
        None
    );
    assert_eq!(
        ReplayCheckReportV1::unstarted(tip, Some(1)).sorafs_authority_inventory,
        None
    );
    assert!(inventory_after_matched_replay(tip + 1, &matched, state).is_err());
    let foreign_height = ReplayCheckReport {
        replayed_to: tip + 1,
        ..matched
    };
    assert!(inventory_after_matched_replay(tip, &foreign_height, state).is_err());
    assert!(
        ReplayCheckReportV1::from_core(tip, &foreign_height).is_ok(),
        "diagnostic inconsistency cannot overwrite the original Core verdict"
    );
}
