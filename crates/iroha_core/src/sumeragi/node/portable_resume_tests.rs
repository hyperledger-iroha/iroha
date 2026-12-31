//! Real restored-State replay and driver startup from body-independent checkpoint history.

use super::*;
use crate::sumeragi::{
    availability_schedule::AvailabilitySchedule,
    certified_chain::CertifiedChain,
    driver::traits::{Frame, SendOutcome},
    runtime_availability::NativeGlobalAvailability,
};
use iroha_data_model::sumeragi_finality::ScheduledSlot;

struct UnroutedTransport;
impl Net for UnroutedTransport {
    fn send(&self, _to: &PublicKey, _frame: &Frame) -> SendOutcome {
        SendOutcome::Rejected
    }
}

#[test]
fn portable_resume_pins_genesis_and_restarts_at_a_newer_local_snapshot() {
    use crate::{
        governance::manifest::LaneManifestRegistry,
        kura::BlockCount,
        snapshot::{canonical_state_snapshot_hash, try_read_snapshot, try_write_snapshot},
        state::WorldStateVerificationError,
    };
    use iroha_allocation::AllocationBudget;
    use iroha_config::parameters::actual::{LaneConfig, Nexus, Pipeline};

    std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(|| {
            let mut fixture = crate::snapshot::tests::transferred_checkpoint_fixture();
            let chain = fixture.source.state().chain_id_ref().clone();
            let network = fixture.source.network_id();
            let authority = fixture.source.genesis_account().clone();
            let chunk = fixture.snapshot_config.merkle_chunk_size_bytes;
            let source_key = fixture.key.public_key().clone();
            let recipient = KeyPair::from_seed(vec![0x91; 32], iroha_crypto::Algorithm::Ed25519);
            let local = fixture.directory.path().join("recipient-snapshots");
            let received = fixture.directory.path().join("transfer/snapshots");
            let config = fixture.kura_config;
            let omitted = fixture.source.committed(2).block_hash();
            drop(fixture.restored);

            // The receiver acquired another certified block after H+1 and crashed before
            // applying either. Obtain expected roots independently from the full chain.
            fixture.source.commit(Vec::new());
            let expected_four = fixture
                .source
                .state()
                .verify_replayed_state_commitment()
                .unwrap();
            // The fixture uses batched fsync. Only the production append publishes the
            // durable marker before this simulated crash, even with no writer thread.
            fixture
                .kura
                .store_block(fixture.source.committed(4).block().clone())
                .unwrap();
            assert_eq!(fixture.kura.exact_durable_blocks_count().unwrap(), 4);
            drop(fixture.kura);
            fixture.source.commit(Vec::new());
            let five = fixture.source.committed(5);
            let expected_five = fixture
                .source
                .state()
                .verify_replayed_state_commitment()
                .unwrap();
            let expected_snapshot = canonical_state_snapshot_hash(fixture.source.state()).unwrap();
            drop(fixture.source);

            // Rebuild the fixture network policy independently. The diagnostic switch is
            // local, whereas a substituted bond amount must fail the complete root check.
            let reopen = |path: &std::path::Path, key: &iroha_crypto::PublicKey, tip: usize| {
                let (kura, count) = Kura::open_test_kura_with_configured_lane_config(
                    &config,
                    &LaneConfig::default(),
                )
                .unwrap();
                assert_eq!(count.0, tip, "reopen truncated the certified suffix");
                assert_eq!(kura.exact_durable_blocks_count().unwrap(), tip);
                assert_eq!(kura.checkpoint_prefix_height(), Some(2));
                assert!(kura.native_frame_read(2, omitted).unwrap().is_none());
                let nexus = Nexus::default();
                let manifests = Arc::new(
                    LaneManifestRegistry::empty().rebind(&nexus.lane_catalog, &nexus.governance),
                );
                let pipeline = Pipeline::default();
                let mut claim = try_read_snapshot(
                    &AllocationBudget::new(pipeline.ivm_execution_max_bytes),
                    path,
                    &kura,
                    &manifests,
                    &nexus,
                    crate::query::store::LiveQueryStore::start_test,
                    BlockCount(tip),
                    chunk,
                    key,
                    &chain,
                    &network,
                    &crate::state::default_zk_config(),
                    #[cfg(feature = "telemetry")]
                    crate::telemetry::StateTelemetry::default(),
                    &crate::snapshot::tests::snapshot_read_budget_for_testing(),
                )
                .unwrap();
                let mut gov = claim.gov.clone();
                gov.citizenship_bond_amount = 0_u64.into();
                gov.debug_trace_pipeline = !gov.debug_trace_pipeline;
                claim.set_gov(gov);
                claim.set_pipeline(pipeline);
                claim
            };
            let inputs = |state: &Arc<State>| PrepareInputs {
                state: Arc::clone(state),
                events: tokio::sync::broadcast::channel(64).0,
                genesis: None,
                genesis_account: authority.clone(),
                consensus_mode: ConsensusMode::Permissioned,
            };
            // Logical publication alone cannot extend the authenticated suffix.
            {
                let claim: Arc<State> = Arc::from(reopen(&received, &source_key, 4));
                claim
                    .kura()
                    .append_pending_block_for_bench(five.block().clone());
                assert_eq!(claim.kura().blocks_count(), 5);
                assert_eq!(claim.kura().exact_durable_blocks_count().unwrap(), 4);
                assert!(
                    matches!(prepare(inputs(&claim)), Err(NodeError::Input(reason))
                    if reason.contains("suffix height 5 differs from durable height 4"))
                );
                assert_eq!(claim.committed_height(), 2);
            }
            {
                let mut claim = reopen(&received, &source_key, 4);
                let mut foreign = claim.gov.clone();
                foreign.citizenship_bond_amount = 1_u64.into();
                claim.set_gov(foreign);
                assert!(matches!(
                    claim.authenticate_restored_keyed_state(),
                    Err(WorldStateVerificationError::RestoredKeyedMismatch { height: 2, .. })
                ));
            }
            {
                let claim: Arc<State> = Arc::from(reopen(&received, &source_key, 4));
                let mut wrong_key = inputs(&claim);
                wrong_key.genesis_account = AccountId::new(recipient.public_key().clone());
                let mut wrong_mode = inputs(&claim);
                wrong_mode.consensus_mode = ConsensusMode::Npos;
                for wrong in [wrong_key, wrong_mode] {
                    assert!(matches!(prepare(wrong), Err(NodeError::Input(reason))
                        if reason.contains("pinned genesis")));
                    assert_eq!(claim.committed_height(), 2);
                }
                assert!(
                    claim.authenticate_restored_keyed_state().unwrap(),
                    "a wrong caller must not consume the original claim"
                );
            }
            {
                let state: Arc<State> = Arc::from(reopen(&received, &source_key, 4));
                assert_eq!(state.committed_height(), 2);
                let _prepared = prepare(inputs(&state)).unwrap();
                assert_eq!(state.committed_height(), 4);
                assert_eq!(
                    state.verify_replayed_state_commitment().unwrap(),
                    expected_four
                );
                try_write_snapshot(&state, &local, &recipient, chunk).unwrap();
                state.kura().store_block(five.block().clone()).unwrap();
                assert_eq!(state.kura().exact_durable_blocks_count().unwrap(), 5);
            }
            // This time both the checkpoint and its successor are in the native suffix.
            // Verification must still traverse the sealed prefix without opening body H.
            let state: Arc<State> = Arc::from(reopen(&local, recipient.public_key(), 5));
            assert_eq!(state.committed_height(), 4);
            let _prepared = prepare(inputs(&state)).unwrap();
            assert_eq!(state.committed_height(), 5);
            assert_eq!(
                state.verify_replayed_state_commitment().unwrap(),
                expected_five
            );
            assert_eq!(
                canonical_state_snapshot_hash(&state).unwrap(),
                expected_snapshot
            );
        })
        .unwrap()
        .join()
        .unwrap_or_else(|failure| std::panic::resume_unwind(failure));
}

#[test]
fn portable_resume_restored_state_replays_original_successor_and_reexports_checkpoint() {
    std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(|| {
            use crate::sumeragi::driver::traits::BlockStore as _;
            let fixture = crate::snapshot::tests::transferred_checkpoint_fixture();
            let instance = fixture.source.instance();
            let crypto = Arc::new(BlsCrypto::new());
            let schedule = Arc::new(
                NativeGlobalAvailability::new(fixture.restored.clone(), instance, crypto.clone())
                    .unwrap(),
            );
            let expected = match &fixture.source.committed(2).commitment().schedule.next {
                ScheduledSlot::Ready(config) => config.height_config().unwrap(),
                _ => panic!("original H2 selected H3 authority"),
            };
            assert_eq!(
                schedule.height_config(3).unwrap(),
                Some(expected.clone().into())
            );
            {
                let view = fixture.restored.view();
                let original = fixture.source.committed(2);
                let incumbent = &original.commitment().schedule.current;
                assert_eq!(
                    crate::state::validator_committee::current_authority(&view).unwrap(),
                    (incumbent.generation(), incumbent.authorization),
                );
                let reader = CertifiedChain::new(&view).unwrap();
                assert_eq!(reader.instance(), instance);
                assert!(reader.committed(2).is_err());
            }
            let store = crate::sumeragi::block_store::KuraBlockStore::new(
                fixture.kura.clone(),
                crypto,
                1,
                fixture.source.root_scope(),
                crate::sumeragi::block_store::Staging::new(),
                fixture.restored.ivm_execution_budget(),
                schedule.clone(),
            );
            assert!(store.committed_body(2).is_err());
            assert_eq!(
                store.startup_headers(2, 2).unwrap().unwrap(),
                vec![fixture.source.committed(2).header().unwrap().clone()],
            );
            assert!(
                store.entry(2).is_err(),
                "header history conveys no full native metadata entry"
            );
            // A peer may still ask for that history. The request gets no entries: an error
            // here would stop the serving worker, and with it the node.
            assert_eq!(store.first_servable_height(), 3);
            let entries = |from| {
                crate::sumeragi::driver::serve::entries(&store, from, 4, u32::MAX)
                    .expect("a peer request below the retained history is not a fault")
            };
            assert!(entries(1).is_empty() && entries(2).is_empty());
            assert_eq!(
                entries(3)
                    .iter()
                    .map(|entry| entry.manifest.header.height)
                    .collect::<Vec<_>>(),
                [3],
            );
            let (body, qc) = store
                .committed_body(3)
                .unwrap()
                .expect("actual native successor custody");
            assert_eq!(
                body.header().hash(&BlsCrypto::new()),
                fixture.source.committed(3).core_hash()
            );
            assert_eq!(qc.result, fixture.source.committed(3).result());
            drop(body);
            let (events, _) = tokio::sync::broadcast::channel(64);
            let prepared = crate::sumeragi::node::prepare(crate::sumeragi::node::PrepareInputs {
                state: fixture.restored.clone(),
                events,
                genesis: None,
                genesis_account: fixture.source.genesis_account().clone(),
                consensus_mode: iroha_data_model::parameter::system::ConsensusMode::Permissioned,
            })
            .expect("native checkpoint resume replays actual H3");
            assert_eq!(prepared.instance(), instance);
            assert_eq!(fixture.restored.committed_height(), 3);
            assert_eq!(
                fixture.restored.latest_block_hash_fast(),
                Some(fixture.source.committed(3).block_hash())
            );
            assert_eq!(
                crate::snapshot::canonical_state_snapshot_hash(&fixture.restored).unwrap(),
                crate::snapshot::canonical_state_snapshot_hash(fixture.source.state()).unwrap(),
            );
            assert_eq!(schedule.height_config(3).unwrap(), Some(expected.into()));
            let genesis = fixture.source.committed(1);
            let history = crate::sumeragi::driver::assemble_startup_history(
                &store,
                1,
                (genesis.core_hash(), genesis.result()),
                20,
            )
            .unwrap();
            assert_eq!(history.tip.height, 3);
            assert_eq!(
                history.recent_headers,
                (2..=3)
                    .map(|height| fixture.source.committed(height).header().unwrap().clone())
                    .collect::<Vec<_>>()
            );
            {
                let view = fixture.restored.view();
                let reader = CertifiedChain::new(&view).unwrap();
                assert_eq!(
                    reader.certified(3).unwrap().committed().block_hash(),
                    fixture.source.committed(3).block_hash()
                );
                assert!(reader.committed(2).is_err());
                assert!(reader.certified(2).is_err());
            }
            let mut config = fixture.kura_config.clone();
            config.store_dir = iroha_config_base::WithOrigin::inline(
                fixture.directory.path().join("second-transfer-kura"),
            );
            let mut exporter = crate::sumeragi::checkpoint_prefix::CheckpointPrefixExport::new(
                fixture.restored.clone(),
                2,
            )
            .unwrap();
            let sealed = exporter
                .write_kura(&config)
                .expect("re-export retains original portable prefix DATA");
            assert_eq!(
                sealed.checkpoint().header().hash(),
                fixture.source.committed(2).block_hash()
            );
            assert_eq!(
                sealed.successor_core_hash(),
                fixture.source.committed(3).core_hash()
            );
            // A genuinely unused observer key can truthfully assert first installation.
            // Its local transport rejects all routes; no simulated consensus branch runs.
            let key = KeyPair::from_seed(vec![0xfa; 32], iroha_crypto::Algorithm::BlsNormal);
            assert!(
                fixture
                    .source
                    .committed(3)
                    .commitment()
                    .schedule
                    .current
                    .committee
                    .iter()
                    .all(|member| member.validator.public_key() != key.public_key())
            );
            let (_, clock) = iroha_primitives::time::TimeSource::new_mock(Duration::ZERO);
            let node = prepared
                .start(StartInputs {
                    net: Arc::new(UnroutedTransport),
                    queue: Arc::new(Queue::test(
                        iroha_config::parameters::actual::Queue::default(),
                        &clock,
                    )),
                    key_pair: key,
                    beacon_signer: None,
                    config: NodeConfig {
                        role: iroha_config::parameters::actual::NodeRole::Validator,
                        records_dir: fixture.directory.path().join("observer-records"),
                        installation_log: fixture.directory.path().join("observer-installation"),
                        bodies_dir: fixture.directory.path().join("observer-bodies"),
                        local: SumeragiLocalOverrides::default(),
                        assert_fresh_key: true,
                        retired_keys: Vec::new(),
                    },
                    observer: Arc::new(super::super::driver::traits::NoObserver),
                    driver: DriverConfig::default(),
                })
                .expect("production driver initializes its demotion window from sealed history");
            assert_eq!(node.instance, instance);
            let recovery = node.handle().startup_recovery();
            assert!(recovery.is_ready());
            drop(node.queue_wake);
            node.lanes.shutdown();
            node.driver.shutdown();
            assert!(
                recovery.is_ready(),
                "orderly shutdown retains authenticated replay"
            );
            assert_eq!(fixture.restored.committed_height(), 3);
        })
        .unwrap()
        .join()
        .unwrap_or_else(|failure| std::panic::resume_unwind(failure));
}
