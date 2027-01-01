//! Start and replay the same original, strict, single-lane payment store.

use std::{path::Path, sync::Arc};

use iroha_config::{
    base::WithOrigin,
    kura::{FsyncMode, InitMode},
    parameters::{
        actual::{Kura as KuraConfig, LaneConfig},
        defaults::kura as defaults,
    },
};
use iroha_core::{
    kura::Kura,
    query::store::LiveQueryStore,
    state::State,
    sumeragi::{
        node::{self, PrepareInputs},
        startup,
        test_chain::{CertifiedTestChain, PreparedTestChainConfig, TestChainConfig},
    },
};
use iroha_data_model::{account::AccountId, nexus::LaneCatalog};

/// Bind the fixture's unapplied genesis World to the original disk owner.
/// No certified frame or post-genesis State is copied from another store.
fn disk_inputs(root: &Path, config: TestChainConfig, height: usize) -> PreparedTestChainConfig {
    let root = root
        .canonicalize()
        .expect("existing private Kura directory");
    assert_eq!(root.read_dir().unwrap().next().is_none(), height == 0);
    // This helper covers the default single-lane payment fixture only.
    assert!(config.nexus.is_none() && config.zk.is_none() && config.crypto.is_none());
    let mut fixture = CertifiedTestChain::prepare(config).expect("authenticated fixture genesis");
    let original = Arc::into_inner(fixture.state).expect("unshared pre-genesis State");
    assert_eq!(original.committed_height(), 0);
    assert_eq!(fixture.kura.exact_durable_blocks_count().unwrap(), 0);
    let settings = KuraConfig {
        init_mode: InitMode::Strict,
        store_dir: WithOrigin::inline(root.clone()),
        max_disk_usage_bytes: defaults::MAX_DISK_USAGE_BYTES,
        blocks_in_memory: defaults::BLOCKS_IN_MEMORY,
        debug_output_new_blocks: false,
        fsync_mode: FsyncMode::Always,
        fsync_interval: defaults::FSYNC_INTERVAL,
        native_context_archive_max_bytes: defaults::NATIVE_CONTEXT_ARCHIVE_MAX_BYTES,
        history_checkpoint_cache_capacity: defaults::HISTORY_CHECKPOINT_CACHE_CAPACITY,
        block_hash_history_bytes: defaults::BLOCK_HASH_HISTORY_BYTES,
        transaction_history_bytes: defaults::TRANSACTION_HISTORY_BYTES,
        resident_block_bytes: defaults::RESIDENT_BLOCK_BYTES,
        membership_storage: defaults::MEMBERSHIP_STORAGE_POLICY,
        fastpq_artifacts: defaults::FASTPQ_ARTIFACT_POLICY,
    };
    let catalog = LaneCatalog::default();
    let (kura, count) =
        Kura::new_with_configured_lane_catalog(&settings, &LaneConfig::default(), &catalog)
            .expect("strict startup of the original Kura");
    assert_eq!(kura.store_root(), root);
    assert_eq!(count.0, height);
    assert_eq!(kura.exact_durable_blocks_count().unwrap(), height);

    let nexus = original.nexus_snapshot();
    let manifests = original.lane_manifests.read().clone();
    let pipeline = original.installed_pipeline().clone();
    let governance = original.governance_snapshot();
    let fraud = original.fraud_monitoring_snapshot();
    let mut state = State::try_new_with_chain_and_network_id_with_default_telemetry(
        original.ivm_execution_budget(),
        original.world,
        Arc::clone(&kura),
        LiveQueryStore::start_test(),
        fixture.manifest.chain_id().clone(),
        iroha_data_model::NetworkId::from_genesis_hash(fixture.genesis.expected_hash()),
    )
    .expect("empty State bound to the signed genesis and original Kura");
    assert!(state.install_node_pipeline(pipeline).unwrap().is_empty());
    state.install_node_fraud_monitoring(fraud);
    state.set_gov(governance);
    state
        .install_materialized_lane_manifests_for_catalog(
            &manifests,
            &nexus.lane_catalog,
            &nexus.governance,
        )
        .expect("authenticated lane policies");
    state
        .prepare_configured_primary_geometry_anchor(&catalog)
        .expect("configured primary geometry");
    state
        .restore_kura_lane_segments_before_startup_replay()
        .expect("original Kura geometry");
    state.set_nexus_from_config(nexus).unwrap();
    assert_eq!(state.committed_height(), 0);
    assert!(!state.emergency_fast_startup_enabled());
    fixture.state = Arc::new(state);
    fixture.kura = kura;
    fixture
}

/// The child supplies a fresh, empty directory dedicated to Kura.
pub(super) fn start(root: &Path, config: TestChainConfig) -> CertifiedTestChain {
    CertifiedTestChain::from_prepared(disk_inputs(root, config, 0))
        .expect("execute signed genesis directly in the strict store")
}

/// Run only after the original process exited. The caller inspects the replayed State.
pub(super) fn from_disk(
    root: &Path,
    config: TestChainConfig,
    expected_height: usize,
) -> Arc<State> {
    assert!(expected_height > 0);
    let fixture = disk_inputs(root, config, expected_height);
    let state = fixture.state;
    let (stored, _, _) = startup::stored_genesis(&state)
        .unwrap()
        .expect("certified original genesis on disk");
    assert_eq!(
        stored.encode_wire().unwrap(),
        fixture.genesis.canonical_wire()
    );
    let (events, _receiver) = tokio::sync::broadcast::channel(4096);
    let prepared = node::prepare(PrepareInputs {
        state: Arc::clone(&state),
        events,
        genesis: None,
        genesis_account: AccountId::new(fixture.genesis.public_key().clone()),
        consensus_mode: fixture.genesis.consensus_metadata().mode.into(),
    })
    .expect("re-execute strict Kura genesis and all original certified successors");
    assert_eq!(state.committed_height(), expected_height);
    assert_eq!(
        state.kura().exact_durable_blocks_count().unwrap(),
        expected_height
    );
    drop(prepared);
    state
}
