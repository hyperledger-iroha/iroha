//! Replay checks of genuine certified copies: a clean copy, a certified result this build does not
//! reproduce, an absent body, a snapshot start on a whole-store copy and the upgrade checkpoint.

pub(super) use super::super::tests::inventory;
use super::super::{
    NativeReplaySeed,
    tests::{fixture, keyed_fixture},
};
use super::*;
use crate::{
    governance::manifest::LaneManifestRegistry,
    state::upgrade_checkpoint::UpgradeCheckpointV1,
    sumeragi::test_chain::{CertifiedTestChain, Signers},
};
use iroha_data_model::prelude::*;
use iroha_test_samples::{ALICE_KEYPAIR, BOB_ID};
#[cfg(windows)]
use std::collections::BTreeMap;

pub(super) fn run<T: Send + 'static>(test: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new()
        .name("replay-check".into())
        .stack_size(32 * 1024 * 1024)
        .spawn(test)
        .unwrap()
        .join()
        .unwrap_or_else(|failure| std::panic::resume_unwind(failure))
}

#[test]
fn replay_copy_preserves_portable_prefix_and_sparse_body_unavailability() {
    run(|| {
        let (_directory, mut config, kura, fixture) =
            crate::kura::checkpoint_prefix::tests::imported();
        let boundary = UpgradeCheckpointV1 {
            height: 2,
            block_hash: fixture.hashes[1],
        };
        kura.record_history_boundary(&boundary).unwrap();
        drop(kura);
        config.init_mode = iroha_config::kura::InitMode::Fast;
        let (source, _) = Kura::open_test_kura_with_configured_lane_config(
            &config,
            &iroha_config::parameters::actual::LaneConfig::default(),
        )
        .unwrap();
        let before = inventory(&source.store_root());
        let mut copied = 0;
        let copy = copy_store(
            &source,
            &config,
            &iroha_config::parameters::actual::LaneConfig::default(),
            &iroha_data_model::nexus::LaneCatalog::default(),
            &mut |count| copied = count,
        )
        .unwrap();
        assert!(copied > 0);
        assert_eq!(inventory(&source.store_root()), before);
        assert_eq!(copy.history_boundary(), Some(boundary));
        assert_eq!(copy.checkpoint_prefix_height(), Some(2));
        assert!(
            copy.native_frame_read(2, fixture.hashes[1])
                .unwrap()
                .is_none()
        );
        assert_eq!(
            copy.checkpoint_prefix_frame(2).unwrap(),
            Some(fixture.frames[0].clone())
        );
        let after = inventory(&copy.store_root());
        for (path, bytes) in before
            .iter()
            .filter(|(path, _)| path.starts_with("checkpoint_prefix"))
        {
            assert_eq!(after.get(path), Some(bytes));
        }
    });
}

#[cfg(windows)]
#[test]
fn inventory_checks_the_locked_root_and_reads_nested_namesakes() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let name = crate::kura::STORE_ROOT_LOCK_FILE_NAME;
    let lock = Kura::acquire_store_root_lock(root, true).unwrap();
    let nested = Path::new("nested").join(name);
    std::fs::create_dir(root.join("nested")).unwrap();
    std::fs::write(root.join(&nested), b"nested bytes").unwrap();
    assert_eq!(
        inventory(root),
        BTreeMap::from([
            (PathBuf::from(name), Vec::new()),
            (nested, b"nested bytes".to_vec())
        ])
    );
    let destination = tempfile::tempdir().unwrap();
    let mut copied = 0;
    copy_tree(root, destination.path(), &mut copied, &mut |_| {}).unwrap();
    assert_eq!(copied, 12);
    assert!(!destination.path().join(name).exists());
    let child = destination.path().join("nested");
    iroha_fs::PrivateDirectory::open(&child).unwrap();
    let file = std::fs::File::open(child.join(name)).unwrap();
    iroha_fs::FileSnapshot::of(&file, true).unwrap();
    assert_eq!(std::fs::read(child.join(name)).unwrap(), b"nested bytes");
    drop(lock);
}

#[cfg(windows)]
#[test]
fn replay_copy_preserves_empty_locked_files_and_refuses_locked_data() {
    use iroha_fs::{FileIdentity, OwnerDirectory, PublishMode};
    use std::ffi::OsStr;

    let source = tempfile::tempdir().unwrap();
    let destination = tempfile::tempdir().unwrap();
    let input = OwnerDirectory::open(source.path()).unwrap();
    let output = OwnerDirectory::open(destination.path()).unwrap();
    let name = OsStr::new(".custody.lock");
    let lock = input.open_lock(name).unwrap();
    lock.try_lock().unwrap();
    assert_eq!(copy_private_file(&input, &output, name).unwrap(), 0);
    let copy = output.open_existing_lock(name).unwrap();
    assert_eq!(copy.metadata().unwrap().len(), 0);
    assert_ne!(
        FileIdentity::of(&copy).unwrap(),
        FileIdentity::of(&lock).unwrap()
    );
    copy.try_lock().unwrap();
    output.require_same_lock(name, &copy).unwrap();
    input.require_same_lock(name, &lock).unwrap();
    assert!(input.open_existing_lock(name).unwrap().try_lock().is_err());

    let data = OsStr::new("locked.data");
    input
        .write_private_atomic(data, b"data", PublishMode::CreateNew)
        .unwrap();
    let held = input.open_existing_lock(data).unwrap();
    held.try_lock().unwrap();
    let error = copy_private_file(&input, &output, data).unwrap_err();
    assert_eq!(error.raw_os_error(), Some(33));
    input.require_same_lock(data, &held).unwrap();
}

#[cfg(windows)]
fn linked_replay_files(first: &Path, second: &Path, bytes: &[u8]) {
    for path in [first, second] {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    }
    std::fs::write(first, bytes).unwrap();
    std::fs::hard_link(first, second).unwrap();
}

#[cfg(windows)]
#[test]
fn replay_copy_materializes_private_independent_tiered_and_offloaded_leaves() {
    use iroha_fs::{FileMetadata, PrivateDirectory};

    let from = tempfile::tempdir().unwrap();
    let to = tempfile::tempdir().unwrap();
    let previous = Path::new("da_wsv_snapshots/00000000000000000011");
    let latest = Path::new("tiered_state/00000000000000000012");
    let leaves = [
        (PathBuf::from("manifest/0.json"), b"chunk".as_slice()),
        (
            PathBuf::from(format!("accounts/7-{}.bin", "ab".repeat(32))),
            b"cold".as_slice(),
        ),
    ];
    let originals = leaves.map(|(leaf, bytes)| {
        let first = from.path().join(previous).join(&leaf);
        linked_replay_files(&first, &from.path().join(latest).join(&leaf), bytes);
        let original = FileMetadata::symlink_metadata(&first).unwrap();
        (leaf, bytes, original)
    });
    let mut copied = 0;
    let mut reported = 0;
    copy_tree(from.path(), to.path(), &mut copied, &mut |n| reported = n).unwrap();
    let expected = originals
        .iter()
        .map(|(_, _, file)| 2 * file.len())
        .sum::<u64>();
    assert_eq!(copied, expected);
    assert_eq!(reported, expected);
    for (leaf, bytes, original) in originals {
        let mut copies = Vec::new();
        for height in [previous, latest] {
            let path = height.join(&leaf);
            let source = from.path().join(&path);
            let retained = FileMetadata::symlink_metadata(&source).unwrap();
            assert_eq!(retained.identity(), original.identity());
            assert_eq!(retained.links(), 2);
            assert_eq!(std::fs::read(&source).unwrap(), bytes);
            let target = to.path().join(&path);
            let private = PrivateDirectory::open(target.parent().unwrap()).unwrap();
            let name = target.file_name().unwrap();
            let copy = private.open_retained_private(name).unwrap();
            assert_eq!(private.read(name, bytes.len()).unwrap().as_slice(), bytes);
            let id = copy.identity().unwrap();
            assert_ne!(id, original.identity());
            assert!(!copies.contains(&id));
            copies.push(id);
            copy.revalidate().unwrap();
        }
    }
}

#[cfg(windows)]
#[test]
fn replay_copy_refuses_journal_links_wrong_names_and_duplicate_heights() {
    let first = "tiered_state/00000000000000000001/manifest/0.json";
    for (a, b) in [
        ("blocks.data", "blocks.index"),
        (first, "tiered_state/00000000000000000002/manifest/1.json"),
        (
            first,
            "da_wsv_snapshots/00000000000000000001/manifest/0.json",
        ),
        (first, "other/00000000000000000002/manifest/0.json"),
    ] {
        let from = tempfile::tempdir().unwrap();
        let to = tempfile::tempdir().unwrap();
        linked_replay_files(&from.path().join(a), &from.path().join(b), b"data");
        let mut copied = 0;
        let result = copy_tree(from.path(), to.path(), &mut copied, &mut |_| {});
        assert!(
            matches!(result, Err(ReplayCheckError::Copy { .. })),
            "{a} -> {b}"
        );
    }
}

#[cfg(windows)]
#[test]
fn replay_copy_refuses_external_snapshot_links_before_and_during_copy() {
    for during_copy in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let from = directory.path().join("store");
        let to = tempfile::tempdir().unwrap();
        let first = from.join("tiered_state/00000000000000000001/manifest/0.json");
        let second = from.join("tiered_state/00000000000000000002/manifest/0.json");
        let outside = directory.path().join("outside");
        linked_replay_files(&first, &second, b"chunk");
        if !during_copy {
            std::fs::hard_link(&first, &outside).unwrap();
        }
        let mut copied = 0;
        let mut injected = false;
        let result = copy_tree(&from, to.path(), &mut copied, &mut |_| {
            if during_copy && !injected {
                std::fs::hard_link(&first, &outside).unwrap();
                injected = true;
            }
        });
        assert_eq!(injected, during_copy);
        assert!(matches!(result, Err(ReplayCheckError::Copy { .. })));
        for path in [first, second, outside] {
            assert_eq!(std::fs::read(path).unwrap(), b"chunk");
        }
    }
}

pub(super) fn index(height: u64) -> NonZeroUsize {
    NonZeroUsize::new(usize::try_from(height).unwrap()).unwrap()
}

/// Commit one genuine transfer at `time_ms`.
pub(super) fn transfer(chain: &mut CertifiedTestChain, asset: &AssetId, time_ms: u64) {
    let transaction = chain.sign(
        &ALICE_KEYPAIR,
        [Transfer::asset_quantity(asset.clone(), 1_u32, BOB_ID.clone()).into()],
        time_ms - 1,
    );
    assert_eq!(chain.commit_at(time_ms, vec![transaction]), [true]);
}

/// The original configuration's empty State on a temporary store holding the chain's blocks.
fn genesis_destination(chain: &CertifiedTestChain, seed: &NativeReplaySeed) -> Arc<State> {
    genesis_destination_from(chain.kura(), seed)
}

/// The original configuration's empty State on a temporary store holding every durable block of
/// `source`, which is only read.
pub(super) fn genesis_destination_from(source: &Kura, seed: &NativeReplaySeed) -> Arc<State> {
    let genesis = seed
        .source
        .get_block(NonZeroUsize::MIN, &seed.budget)
        .unwrap()
        .unwrap();
    let state = seed.initialize_destination(&genesis).unwrap();
    let tip = source.exact_durable_blocks_count().unwrap();
    for height in state.kura().blocks_count() + 1..=tip {
        let block = source
            .get_block(NonZeroUsize::new(height).unwrap(), &seed.budget)
            .unwrap()
            .unwrap();
        state.kura().store_block(block).unwrap();
    }
    state
}

/// The State a snapshot of the original chain restores on a copy, configured with the process
/// policies the original State executed with, as startup installs them from configuration.
pub(super) fn restored_destination(
    seed: &NativeReplaySeed,
    snapshot: &str,
    kura: &Arc<Kura>,
) -> Arc<State> {
    decode(seed, snapshot, kura)
        .expect("the copied certified successor authenticates the snapshot World")
}

/// Decode `snapshot` on `kura` and install the original process policies; see
/// [`restored_destination`].
pub(super) fn decode(
    seed: &NativeReplaySeed,
    snapshot: &str,
    kura: &Arc<Kura>,
) -> Result<Arc<State>, crate::state::deserialize::StateRestoreError> {
    let mut state = crate::state::deserialize::KuraSeed {
        execution_budget: seed.budget.clone(),
        kura: Arc::clone(kura),
        lane_manifests: Arc::new(
            LaneManifestRegistry::empty().rebind(&seed.nexus.lane_catalog, &seed.nexus.governance),
        ),
        query_handle: crate::query::store::LiveQueryStore::start_test(),
        #[cfg(feature = "telemetry")]
        telemetry: crate::telemetry::StateTelemetry::default(),
    }
    .into_state_from_json_str_with_configured_nexus(snapshot, seed.nexus.clone())?;
    state.install_node_zk(seed.zk.clone()).unwrap();
    state.install_crypto_snapshot_for_isolated_replay((*seed.crypto).clone());
    state.set_oracle(seed.oracle.clone());
    state.install_node_fraud_monitoring(seed.fraud.clone());
    state.set_gov(seed.governance.clone());
    let _ = state.install_node_content(seed.content.clone());
    Ok(Arc::from(state))
}

pub(super) fn inputs(seed: &NativeReplaySeed, state: Arc<State>) -> ReplayCheckInputs {
    ReplayCheckInputs {
        source_lanes: state.kura().store_root().join("lanes"),
        state,
        genesis_account: seed.genesis_account.clone(),
        consensus_mode: seed.consensus_mode,
    }
}

fn copy(
    chain: &CertifiedTestChain,
    seed: &NativeReplaySeed,
) -> Result<Arc<Kura>, ReplayCheckError> {
    copy_store(
        chain.kura(),
        &seed.kura_config,
        &seed.nexus.lane_config,
        &seed.nexus.configured_lane_catalog,
        &mut |_| {},
    )
}

fn stored_preimage(chain: &CertifiedTestChain, height: u64) -> Vec<u8> {
    chain
        .kura()
        .get_block(index(height), &chain.state().ivm_execution_budget())
        .unwrap()
        .unwrap()
        .commit_certificate()
        .unwrap()
        .result_preimage()
        .to_vec()
}

#[test]
fn clean_copy_replays_from_signed_genesis_without_touching_the_source() {
    run(|| {
        let (mut chain, seed, asset) = fixture();
        transfer(&mut chain, &asset, 1_200);
        let source = inventory(&chain.kura().store_root());
        let destination = genesis_destination(&chain, &seed);
        let mut replayed = Vec::new();
        let report = check_replay(inputs(&seed, destination), &mut |height, tip| {
            replayed.push((height, tip));
        })
        .unwrap();
        assert_eq!(
            report,
            ReplayCheckReport {
                start: ReplayCheckStart::Genesis,
                replayed_to: 3,
                outcome: ReplayCheckOutcome::Matched,
            }
        );
        assert_eq!(replayed, [(1, 3), (2, 3), (3, 3)]);
        assert_eq!(
            inventory(&chain.kura().store_root()),
            source,
            "the original store is only read"
        );
    });
}

#[test]
fn certified_result_this_build_does_not_reproduce_names_the_first_differing_component() {
    run(|| {
        let (mut chain, seed, asset) = fixture();
        transfer(&mut chain, &asset, 1_200);
        let (header, mut body) = decode_result_preimage(&stored_preimage(&chain, 3))
            .unwrap()
            .into_parts();
        let replayed_root = body.execution.world_state_root;
        let certified_root = Hash::new(b"a World this build never produces");
        body.execution.world_state_root = certified_root.into();
        let preimage = CertifiedResultV1::from_parts_unvalidated(header, body)
            .preimage()
            .unwrap();
        let result = result_of_preimage(&preimage).unwrap();
        // The exact committee certifies the altered result: only re-execution can tell.
        let qc = chain.commit_qc(3, chain.committed(3).core_hash(), result, Signers::Quorum);
        chain
            .kura()
            .corrupt_commit_result_for_testing(index(3), preimage)
            .unwrap();
        chain
            .kura()
            .corrupt_commit_certificate_for_testing(
                index(3),
                Some(norito::encode_canonical(&qc).unwrap()),
            )
            .unwrap();
        let (report, identity) = check_replay_with_identity(
            inputs(&seed, genesis_destination(&chain, &seed)),
            &mut |_, _| {},
        )
        .unwrap();
        assert!(
            identity.is_none(),
            "a divergent execution cannot attest identity"
        );
        assert_eq!(
            report,
            ReplayCheckReport {
                start: ReplayCheckStart::Genesis,
                replayed_to: 2,
                outcome: ReplayCheckOutcome::Diverged(Box::new(ReplayDivergence {
                    height: 3,
                    first: ComponentDifference {
                        component: ResultComponent::WorldStateRoot,
                        expected: certified_root.to_string(),
                        actual: replayed_root.to_string(),
                    },
                    components: vec![ResultComponent::WorldStateRoot],
                })),
            }
        );
    });
}

#[test]
fn absent_body_is_missing_history_above_the_reproduced_prefix() {
    let refused = run(|| {
        let (mut chain, seed, asset) = fixture();
        transfer(&mut chain, &asset, 1_200);
        let destination = genesis_destination(&chain, &seed);
        destination
            .kura()
            .corrupt_canonical_body_for_testing(index(3))
            .unwrap();
        let report = check_replay(inputs(&seed, Arc::clone(&destination)), &mut |_, _| {}).unwrap();
        assert_eq!(
            report,
            ReplayCheckReport {
                start: ReplayCheckStart::Genesis,
                replayed_to: 2,
                outcome: ReplayCheckOutcome::MissingHistory { height: 3 },
            }
        );
        assert_eq!(destination.committed_height(), 2);
        let mut progressed = false;
        let retry = check_replay(inputs(&seed, destination), &mut |_, _| progressed = true);
        !progressed
            && matches!(retry, Err(ReplayCheckError::Start(error))
                if matches!(error.as_ref(), NodeError::Input(reason)
                    if reason.contains("fresh authenticated snapshot claim")))
    });
    assert!(
        refused,
        "a cold replay prefix must never qualify as a snapshot"
    );
}

#[test]
fn whole_store_copy_replays_from_an_authenticated_snapshot_without_touching_the_source() {
    run(|| {
        // Snapshot restoration requires the keyed profile: an LtHash root binds only the World,
        // so a decoder refuses a nonempty LtHash snapshot as needing replay from genesis.
        let (mut chain, seed, asset) = keyed_fixture();
        transfer(&mut chain, &asset, 1_200);
        let snapshot = crate::snapshot::CapturedStateSnapshot::capture(chain.state())
            .expect("stable snapshot cut at height three");
        transfer(&mut chain, &asset, 1_300);
        transfer(&mut chain, &asset, 1_400);
        let source = inventory(&chain.kura().store_root());
        let mut copied_bytes = 0;
        let copy = copy_store(
            chain.kura(),
            &seed.kura_config,
            &seed.nexus.lane_config,
            &seed.nexus.configured_lane_catalog,
            &mut |bytes| copied_bytes = bytes,
        )
        .unwrap();
        assert!(copy.is_temporary_staging());
        assert_ne!(copy.store_root(), chain.kura().store_root());
        assert_eq!(copy.exact_durable_blocks_count().unwrap(), 5);
        assert!(copied_bytes > 0);
        let state = restored_destination(&seed, snapshot.as_json(), &copy);
        assert_eq!(state.committed_height(), 3);
        let mut replayed = Vec::new();
        let report = check_replay(inputs(&seed, Arc::clone(&state)), &mut |height, _| {
            replayed.push(height);
        })
        .unwrap();
        assert_eq!(
            report,
            ReplayCheckReport {
                start: ReplayCheckStart::Snapshot(3),
                replayed_to: 5,
                outcome: ReplayCheckOutcome::Matched,
            }
        );
        assert_eq!(replayed, [4, 5], "only blocks above the snapshot execute");
        assert!(matches!(
            check_replay(inputs(&seed, state), &mut |_, _| {
                panic!("a tip has no successor to replay");
            }),
            Err(ReplayCheckError::Destination(_))
        ));
        assert_eq!(
            inventory(&chain.kura().store_root()),
            source,
            "the original store is only read"
        );
    });
}

#[cfg(unix)]
#[test]
fn copy_refuses_a_store_entry_that_is_neither_a_file_nor_a_directory() {
    run(|| {
        let (chain, seed, _) = fixture();
        let stray = chain.kura().store_root().join("stray-link");
        std::os::unix::fs::symlink("/nonexistent", &stray).unwrap();
        let error = copy(&chain, &seed).map(|_| ()).unwrap_err();
        assert!(
            matches!(&error, ReplayCheckError::Copy { path, .. } if *path == stray),
            "{error}"
        );
    });
}

#[test]
fn replay_never_starts_below_the_upgrade_checkpoint() {
    run(|| {
        let (chain, seed, _) = fixture();
        let destination = genesis_destination(&chain, &seed);
        destination
            .kura()
            .set_upgrade_checkpoint(&UpgradeCheckpointV1 {
                height: 2,
                block_hash: chain.kura().get_block_hash(index(2)).unwrap(),
            })
            .unwrap();
        let mut replayed = Vec::new();
        let error = check_replay(inputs(&seed, destination), &mut |height, _| {
            replayed.push(height);
        })
        .unwrap_err();
        assert!(
            matches!(
                error,
                ReplayCheckError::BelowCheckpoint {
                    start: 0,
                    checkpoint: 2
                }
            ),
            "{error}"
        );
        assert!(replayed.is_empty(), "nothing executes below the checkpoint");
    });
}

#[test]
fn the_upgrade_checkpoint_names_the_block_kura_stores_at_its_height() {
    run(|| {
        let (chain, _, _) = fixture();
        let kura = chain.kura();
        let stored = kura.get_block_hash(index(2)).unwrap();
        let other = kura.get_block_hash(index(1)).unwrap();
        assert!(
            kura.set_upgrade_checkpoint(&UpgradeCheckpointV1 {
                height: 2,
                block_hash: other,
            })
            .is_err(),
            "another chain's checkpoint"
        );
        assert_eq!(kura.upgrade_checkpoint(), None);
        let checkpoint = UpgradeCheckpointV1 {
            height: 2,
            block_hash: stored,
        };
        kura.set_upgrade_checkpoint(&checkpoint).unwrap();
        assert_eq!(kura.upgrade_checkpoint(), Some(&checkpoint));
    });
}

#[test]
fn copied_store_remembers_its_runtime_floor_without_adoption_configuration() {
    run(|| {
        let (chain, seed, _) = fixture();
        let floor = UpgradeCheckpointV1 {
            height: 2,
            block_hash: chain.kura().get_block_hash(index(2)).unwrap(),
        };
        chain.kura().record_history_boundary(&floor).unwrap();
        let copied = copy(&chain, &seed).unwrap();
        assert_eq!(copied.upgrade_checkpoint(), None);
        assert_eq!(copied.history_boundary(), Some(floor));
        let source = inventory(&chain.kura().store_root());
        let destination = genesis_destination(&chain, &seed);
        destination.kura().record_history_boundary(&floor).unwrap();
        let mut replayed = Vec::new();
        let error = check_replay(inputs(&seed, destination), &mut |height, _| {
            replayed.push(height);
        })
        .unwrap_err();
        assert!(matches!(
            error,
            ReplayCheckError::BelowCheckpoint {
                start: 0,
                checkpoint: 2
            }
        ));
        assert!(replayed.is_empty());
        assert_eq!(source, inventory(&chain.kura().store_root()));
    });
}

#[test]
fn normal_startup_rejects_empty_state_below_the_store_boundary() {
    run(|| {
        let (chain, seed, _) = fixture();
        let destination = genesis_destination(&chain, &seed);
        destination
            .kura()
            .record_history_boundary(&UpgradeCheckpointV1 {
                height: 2,
                block_hash: chain.kura().get_block_hash(index(2)).unwrap(),
            })
            .unwrap();
        let result = crate::sumeragi::node::prepare(PrepareInputs {
            state: destination,
            events: tokio::sync::broadcast::channel(1).0,
            genesis: None,
            genesis_account: seed.genesis_account.clone(),
            consensus_mode: seed.consensus_mode,
        });
        assert!(
            matches!(result, Err(NodeError::Input(message)) if message.contains("below runtime history boundary 2"))
        );
    });
}

#[test]
fn differences_follow_report_order_and_fall_back_to_the_whole_result() {
    run(|| {
        let (chain, _, _) = fixture();
        let preimage = stored_preimage(&chain, 2);
        let certified = result_of_preimage(&preimage).unwrap();
        let stored = decode_result_preimage(&preimage).unwrap();
        assert!(result_differences(&stored, &stored).is_empty());
        let (header, mut body) = stored.clone().into_parts();
        body.execution.world_state_root = Hash::new(b"another World").into();
        body.execution.executed_block_wire_len += 1;
        let produced = CertifiedResultV1::from_parts_unvalidated(header, body);
        let divergence = ReplayDivergence::between(2, &preimage, certified, &produced);
        assert_eq!(divergence.height, 2);
        assert_eq!(
            divergence.components,
            [
                ResultComponent::TransactionResults,
                ResultComponent::WorldStateRoot
            ]
        );
        assert_eq!(
            divergence.first.component,
            ResultComponent::TransactionResults
        );
        let length = stored.commitment().execution.executed_block_wire_len;
        assert!(
            divergence
                .first
                .expected
                .ends_with(&format!("({length} bytes)"))
        );
        assert!(
            divergence
                .first
                .actual
                .ends_with(&format!("({} bytes)", length + 1))
        );
        let whole = ReplayDivergence::between(2, b"not a result preimage", certified, &produced);
        assert_eq!(whole.components, [ResultComponent::Result]);
        assert_eq!(whole.first.expected, certified.to_string());
        assert_eq!(whole.first.actual, produced.result().unwrap().to_string());
        assert_eq!(
            [
                ResultComponent::Validity,
                ResultComponent::ParentWorldStateRoot,
                ResultComponent::TransactionResults,
                ResultComponent::WorldStateRoot,
                ResultComponent::WorldStateAccumulator,
            ]
            .map(ResultComponent::name),
            [
                "validity",
                "parent_world_state_root",
                "transaction_results",
                "world_state_root",
                "world_state_accumulator",
            ]
        );
    });
}

#[test]
fn rejection_and_start_describe_themselves() {
    let rejected = ReplayDivergence::rejected(7);
    assert_eq!(rejected.height, 7);
    assert_eq!(rejected.components, [ResultComponent::Validity]);
    assert_eq!(rejected.first.expected, "valid");
    assert_eq!(rejected.first.actual, "rejected");
    assert_eq!(ReplayCheckStart::Genesis.height(), 0);
    assert_eq!(ReplayCheckStart::Snapshot(4).height(), 4);
}

#[test]
fn authenticated_restart_replays_the_original_suffix_after_reclaiming_merged_lane_history() {
    let kept_without_restore = run(|| {
        use crate::{
            runtime::checkpoint::History as _,
            snapshot::CapturedStateSnapshot,
            state::{StateReadOnly as _, StateReadOnlyWithTransactions as _},
            sumeragi::{
                certified_chain::CertifiedChain,
                lanes::{
                    lane_policy,
                    merge::{
                        advance_retirement, assert_original_burn, paid_instruction,
                        retirement_fixture,
                    },
                    store::{frame_name, retirement::pin_history},
                },
                test_chain::fixture_keys,
            },
        };
        use iroha_data_model::{
            isi::runtime_boundary::RatifyRuntimeAdoptionAnchorV1,
            runtime::checkpoint::RuntimeAdoptionAnchorV1,
        };

        let (mut chain, follower, stores, key, original) = retirement_fixture();
        let record = chain.state().view().world().sumeragi_lanes().lanes[0].clone();
        let instance = stores.instance(record.lane, &record.incarnation);
        drop((follower, stores));
        let mut policy = lane_policy(chain.state().view().world()).unwrap().unwrap();
        policy.fixed.clear();
        policy.routes.clear();
        let close = paid_instruction(
            &chain,
            &key,
            iroha_data_model::isi::SetParameter::new(
                iroha_data_model::parameter::Parameter::Custom(policy.into_custom_parameter()),
            )
            .into(),
            19_999,
        );
        assert_eq!(chain.commit_at(20_000, vec![close]), [true]);
        let retirement = chain
            .state()
            .view()
            .world()
            .sumeragi_lanes()
            .lane(record.lane)
            .unwrap()
            .retirement_height()
            .unwrap();
        while chain.height() < retirement + 3 {
            advance_retirement(&mut chain);
        }
        // The checkpoint covers both the last merge and the complete undo generation.
        // Every validator checks the real predecessor and successor before attesting.
        let height = retirement + 2;
        let floor = UpgradeCheckpointV1 {
            height,
            block_hash: chain.committed(height).block_hash(),
        };
        let anchor = {
            let view = chain.state().view();
            let history = CertifiedChain::new(&view).unwrap();
            use iroha_data_model::runtime::lifecycle::{AdoptionRecordV1, committee_digest};
            // This synthetic chain exercises ratification and replay. Each signer commits
            // the certified roots and a distinct, nonzero fixture authorization.
            let committee = history.committee(height).unwrap();
            let record = AdoptionRecordV1 {
                network: chain.network_id(),
                height,
                block_hash: history.block_hash(height).unwrap(),
                predecessor_world_root: history.world_root(height).unwrap(),
                imported_state_root: history.parent_world_root(height + 1).unwrap(),
                committee: committee_digest(&committee).unwrap(),
                selection: crate::runtime::release_catalog().unwrap().baseline_id,
                authorization: [6; 32],
            };
            let attestations = fixture_keys()
                .iter()
                .map(|validator| {
                    RuntimeAdoptionAnchorV1::statement(&record, validator.public_key().clone())
                        .unwrap()
                        .sign(validator.private_key())
                        .unwrap()
                })
                .collect();
            RuntimeAdoptionAnchorV1 {
                record,
                attestations,
            }
        };
        let ratify = paid_instruction(
            &chain,
            &key,
            RatifyRuntimeAdoptionAnchorV1 { anchor }.into(),
            29_999,
        );
        assert_eq!(chain.commit_at(30_000, vec![ratify]), [true]);
        assert_eq!(chain.kura().history_boundary(), Some(floor));
        let snapshot = CapturedStateSnapshot::capture(chain.state()).unwrap();
        advance_retirement(&mut chain);
        let tip = chain.state().view().native_execution_tip().unwrap();
        let root = chain.state().verify_replayed_state_commitment().unwrap();
        let directory = tempfile::tempdir().unwrap();
        let config = super::super::tests::store_config(directory.path());
        let seed = NativeReplaySeed::capture_restored(
            chain.state(),
            config.clone(),
            chain.genesis_account().clone(),
            ConsensusMode::Permissioned,
            chain.state().nexus_snapshot(),
            chain.state().lane_manifests.read().clone(),
            None,
        )
        .unwrap();
        let branch = directory.path().join("lanes").join(hex::encode(instance.0));
        let first = branch.join(frame_name(1));
        let mut copied = 0;
        copy_tree(
            &chain.kura().store_root(),
            directory.path(),
            &mut copied,
            &mut |_| {},
        )
        .unwrap();
        let original_bytes = std::fs::read(&first).unwrap();
        let boot = |already_discharged: bool| {
            let (kura, _) = Kura::new_with_configured_lane_catalog(
                &config,
                &seed.nexus.lane_config,
                &seed.nexus.configured_lane_catalog,
            )
            .unwrap();
            assert!(!kura.is_temporary_staging());
            assert_eq!(kura.history_boundary(), Some(floor));
            let state = restored_destination(&seed, snapshot.as_json(), &kura);
            if already_discharged {
                assert!(state.authenticate_restored_keyed_state().unwrap());
            }
            let prepared = crate::sumeragi::node::prepare(PrepareInputs {
                state: state.clone(),
                events: tokio::sync::broadcast::channel(16).0,
                genesis: None,
                genesis_account: seed.genesis_account.clone(),
                consensus_mode: seed.consensus_mode,
            })
            .unwrap();
            assert_eq!(state.view().native_execution_tip(), Some(tip));
            assert_eq!(state.verify_replayed_state_commitment().unwrap(), root);
            assert!(state.view().has_entrypoint(original.hash_as_entrypoint()));
            assert_original_burn(&state);
            drop(prepared);
        };
        boot(true);
        if !first.is_file() {
            return false;
        }
        let reader = pin_history(&iroha_fs::OwnerDirectory::open(&branch).unwrap()).unwrap();
        boot(false);
        assert_eq!(std::fs::read(&first).unwrap(), original_bytes);
        drop(reader);
        boot(false);
        assert!(
            !first.exists(),
            "released frames remained after a verified boot"
        );
        boot(false);
        assert!(!first.exists(), "replay reconstructed the retired branch");
        true
    });
    assert!(
        kept_without_restore,
        "a nonempty State alone cannot release retired history"
    );
}
