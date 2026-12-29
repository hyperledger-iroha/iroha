use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    fs,
    num::{NonZeroU32, NonZeroU64, NonZeroUsize},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    thread,
    time::Duration,
};

use iroha_config::{
    base::WithOrigin,
    kura::InitMode,
    parameters::actual::{Kura as KuraConfig, LaneRoutingMatcher, LaneRoutingRule},
};
use iroha_crypto::{
    Algorithm, Hash, KeyPair, MerkleProof,
    privacy::{LaneCommitmentId, LanePrivacyCommitment, MerkleCommitment, MerkleWitness},
};
use iroha_data_model::{
    account::{AccountDetails, AccountValue},
    block::SignedBlock,
    events::pipeline::PipelineEventBox,
    isi::runtime_upgrade::ProposeRuntimeUpgrade,
    metadata::Metadata,
    name::Name,
    nexus::{
        AUTOSCALE_META_CREATED_HEIGHT, AUTOSCALE_META_MANAGED, AssetPermissionManifest,
        AuditControls, DataSpaceCatalog, DataSpaceId, DataSpaceMetadata, JurisdictionSet,
        LaneCatalog, LaneCompliancePolicy, LaneCompliancePolicyId, LaneComplianceRule, LaneConfig,
        LaneId, LaneLifecyclePlan, LanePrivacyMerkleWitness, LanePrivacyProof, LanePrivacyWitness,
        ManifestVersion, ParticipantSelector,
    },
    parameter::TransactionParameters,
    prelude::*,
    proof::{ProofAttachment, ProofAttachmentList, ProofBox},
    runtime::RuntimeUpgradeManifest,
    transaction::signed::{
        SealedTransactionCommitmentPayload, SignedSealedTransactionCommitment,
        compute_sealed_transaction_commitment,
    },
};
use iroha_executor_data_model::isi::multisig::{MultisigPropose, MultisigSpec};
use iroha_logger::Level;
use iroha_primitives::json::Json;
use iroha_schema::Ident;
#[cfg(feature = "telemetry")]
use iroha_telemetry::metrics::Metrics;
use iroha_test_samples::{ALICE_KEYPAIR, gen_account_in};
use mv::storage::StorageReadOnly;
use nonzero_ext::nonzero;
use tempfile::{TempDir, tempdir};

#[allow(unused_imports)]
use super::*;
use crate::{
    block::{BlockBuilder, EventProducer, ValidBlock},
    compliance::LaneComplianceEngine,
    governance::manifest::{
        GovernanceHooks, GovernanceRules, LaneManifestRegistry, LaneManifestStatus,
        RuntimeUpgradeHook,
    },
    kura::Kura,
    nexus::space_directory::{
        SpaceDirectoryManifestRecord, SpaceDirectoryManifestSet, UaidDataspaceBindings,
    },
    query::store::LiveQueryStore,
    state::{State, World},
};

static NEXT_TEST_DOMAIN_SUFFIX: AtomicU64 = AtomicU64::new(1);

fn synthetic_queue_plan_admission_context(
    routing_plan: &RoutingPlan,
) -> QueuePlanAdmissionContextV2 {
    let validator_key =
        iroha_crypto::KeyPair::from_seed(vec![0xA6; 32], iroha_crypto::Algorithm::Ed25519);
    let validators = vec![PeerId::new(validator_key.public_key().clone())];
    QueuePlanAdmissionContextV2 {
        version: QUEUE_PLAN_ADMISSION_CONTEXT_VERSION_V2,
        authority_height: 0,
        proposal_height: 1,
        predecessor_block_hash: None,
        routing_plan_digest: routing_plan.digest(),
        route_incarnations: routing_plan
            .legs()
            .into_iter()
            .map(|leg| QueuePlanRouteIncarnationV2 {
                leg,
                lane_incarnation: Hash::new(
                    norito::to_bytes(&leg).expect("encode synthetic context leg"),
                ),
                validator_set_hash_version:
                    iroha_data_model::consensus::VALIDATOR_SET_HASH_VERSION_V1,
                validator_set_hash: HashOf::new(&validators),
                validator_set: validators.clone(),
                validator_count: 1,
                durability_threshold: 1,
            })
            .collect(),
    }
}

fn install_single_validator_topology_for_queue_test(state: &State, seed: u8) {
    let validator_key =
        iroha_crypto::KeyPair::from_seed(vec![seed; 32], iroha_crypto::Algorithm::Ed25519);
    let mut topology = state.commit_topology.block();
    topology.clear();
    topology.push(PeerId::new(validator_key.public_key().clone()));
    topology.commit();
}

fn disable_nexus(state: &mut State, context: &str) {
    let mut nexus = state.nexus_snapshot();
    nexus.enabled = false;
    state.set_nexus(nexus).expect(context);
}

fn zero_nexus_fees(nexus: &mut Nexus) {
    nexus.fees.base_fee = Quantity::zero();
    nexus.fees.per_byte_fee = Quantity::zero();
    nexus.fees.per_instruction_fee = Quantity::zero();
    nexus.fees.per_gas_unit_fee = Quantity::zero();
}

fn managed_autoscale_lane(id: LaneId, alias: &str, created_height: u64) -> LaneConfig {
    let mut lane = LaneConfig {
        id,
        alias: alias.to_owned(),
        ..LaneConfig::default()
    };
    lane.metadata
        .insert(AUTOSCALE_META_MANAGED.to_owned(), "true".to_owned());
    lane.metadata.insert(
        AUTOSCALE_META_CREATED_HEIGHT.to_owned(),
        created_height.to_string(),
    );
    crate::state::attach_synthetic_autoscale_committee_for_test(&mut lane);
    lane
}

fn install_future_autoscale_lane(state: &mut State) {
    let future_elastic = managed_autoscale_lane(LaneId::new(1), "elastic-lane-1", 7);

    let nexus = state.nexus.get_mut();
    nexus.enabled = true;
    zero_nexus_fees(nexus);
    nexus.autoscale.enabled = true;
    nexus.autoscale.min_lanes = nonzero!(1_u32);
    nexus.autoscale.max_lanes = nonzero!(8_u32);
    nexus.lane_catalog =
        LaneCatalog::new(nonzero!(2_u32), vec![LaneConfig::default(), future_elastic])
            .expect("future-created lane catalog");
    nexus.lane_config =
        iroha_config::parameters::actual::LaneConfig::from_catalog(&nexus.lane_catalog);
}

fn install_manifest_lane_authority_for_queue_test(state: &mut State, queue: &Queue, seed: u8) {
    let validator_key =
        iroha_crypto::KeyPair::from_seed(vec![seed; 32], iroha_crypto::Algorithm::BlsNormal);
    let validator_peer = PeerId::new(validator_key.public_key().clone());
    let validator_account = AccountId::new(validator_key.public_key().clone());
    let validator_pop = iroha_crypto::bls_normal_pop_prove(validator_key.private_key())
        .expect("deterministic queue manifest validator PoP");

    {
        let mut world_block = state.world.block();
        {
            let mut peers = world_block.peers_mut_for_testing().transaction();
            if !peers.iter().any(|peer| peer == &validator_peer) {
                peers.push(validator_peer.clone());
            }
            peers.apply();
        }
        world_block.commit();
    }
    state
        .world
        .register_validator_pop_for_testing(validator_key.public_key().clone(), validator_pop);
    {
        let mut topology = state.commit_topology.block();
        topology.clear();
        topology.push(validator_peer);
        topology.commit();
    }

    let nexus = state.nexus_snapshot();
    let statuses = nexus
        .lane_catalog
        .lanes()
        .iter()
        .map(|lane| {
            (
                lane.id,
                LaneManifestStatus {
                    lane: lane.id,
                    alias: lane.alias.clone(),
                    dataspace: lane.dataspace_id,
                    visibility: lane.visibility.clone(),
                    storage: lane.storage.clone(),
                    governance: None,
                    manifest_path: Some(PathBuf::from(format!(
                        "/test/queue-lane-{}.json",
                        lane.id.as_u32()
                    ))),
                    governance_rules: Some(GovernanceRules {
                        validators: vec![validator_account.clone()],
                        ..GovernanceRules::default()
                    }),
                    privacy_commitments: Vec::new(),
                },
            )
        })
        .collect();
    let manifests = Arc::new(LaneManifestRegistry::from_statuses(statuses));
    queue.install_lane_manifests_with_state(&manifests, state);
}

struct GloballyBoundGuardFixture {
    state: State,
    queue: Arc<Queue>,
    time_handle: iroha_primitives::time::MockTimeHandle,
    transaction: AcceptedTransaction<'static>,
    follower_transaction: AcceptedTransaction<'static>,
    binding: crate::torii_proxy::QueuePlanAdmissionBindingV2,
    transaction_time_to_live: Duration,
    _dir: TempDir,
}

impl GloballyBoundGuardFixture {
    fn pop_guard(&self) -> TransactionGuard {
        let mut expired = Vec::new();
        let guard = self
            .queue
            .pop_from_queue(&self.state.view(), &mut expired)
            .expect("globally admitted transaction must be selectable");
        assert!(expired.is_empty());
        guard
    }

    fn assert_live_journal_claim(&self) {
        let records = self
            .queue
            .plan_journal
            .lock()
            .as_ref()
            .expect("fixture journal")
            .replay()
            .expect("replay fixture journal");
        assert!(
            records.iter().any(|record| {
                record
                    .claim_digest()
                    .is_ok_and(|digest| digest == self.binding.journal_record_digest)
            }),
            "exact globally admitted journal claim must remain live"
        );
    }

    fn assert_restored_fifo_owner(&self) {
        self.assert_restored_fifo_owner_with_order(&[self.transaction.hash()]);
    }

    fn assert_restored_fifo_owner_with_order(&self, expected_fifo: &[SignedTxHash]) {
        let hash = self.transaction.hash();
        assert_eq!(self.queue.active_len(), expected_fifo.len());
        assert_eq!(self.queue.queued_len(), expected_fifo.len());
        assert!(self.queue.txs.contains_key(&hash));
        assert!(self.queue.routing_decisions.contains_key(&hash));
        assert!(self.queue.routing_plans.contains_key(&hash));
        assert!(
            self.queue
                .durable_plan_claims
                .get(&hash)
                .is_some_and(|claim| claim.global_admission_identity.is_some())
        );
        {
            let _queue_guard = self.queue.push_remove_lock.lock();
            assert_eq!(self.queue.fifo_snapshot_locked(), expected_fifo);
        }
        assert_eq!(self.queue.inflight_guards.load(Ordering::Relaxed), 0);
        assert!(!self.queue.accepted_work_validation_faulted());
        self.assert_live_journal_claim();
    }

    fn assert_terminally_removed(&self) {
        let hash = self.transaction.hash();
        assert_eq!(self.queue.active_len(), 0);
        assert_eq!(self.queue.queued_len(), 0);
        assert!(!self.queue.txs.contains_key(&hash));
        assert!(!self.queue.routing_decisions.contains_key(&hash));
        assert!(!self.queue.routing_plans.contains_key(&hash));
        assert!(!self.queue.durable_plan_claims.contains_key(&hash));
        assert!(
            self.queue
                .plan_journal
                .lock()
                .as_ref()
                .expect("fixture journal")
                .replay()
                .expect("replay terminal fixture journal")
                .is_empty()
        );
        assert!(!self.queue.accepted_work_validation_faulted());
    }
}

fn globally_bound_guard_fixture() -> GloballyBoundGuardFixture {
    let dir = tempdir().expect("global guard fixture directory");
    let journal_path = dir.path().join("global_guard_queue_plan.norito");
    let mut state = test_state();
    disable_nexus(
        &mut state,
        "apply disabled Nexus state for global guard fixture",
    );
    install_single_validator_topology_for_queue_test(&state, 0xB9);

    let (time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let router: Arc<dyn LaneRouter> = single_lane_router();
    let config = config_factory();
    let transaction_time_to_live = config.transaction_time_to_live;
    let queue = Arc::new(Queue::test_with_router_for_routes(
        config,
        &time_source,
        router,
        &[],
    ));
    open_plan_journal(
        &queue,
        &journal_path,
        true,
        "install global guard fixture journal",
    );

    let transaction = accepted_tx_by_someone(&time_source);
    let follower_transaction = accepted_tx_by_someone(&time_source);
    register_accepted_tx_authority_for_queue_test(&mut state, &transaction);
    register_accepted_tx_authority_for_queue_test(&mut state, &follower_transaction);
    let routing_plan = queue
        .route_plan_with_state(&transaction, &state)
        .expect("route global guard fixture transaction");
    let admission_context = queue
        .plan_admission_context_with_state(&state, &routing_plan)
        .expect("capture global guard fixture context");
    let binding = crate::torii_proxy::QueuePlanAdmissionBindingV2::new(
        state.chain_id_ref(),
        transaction.entrypoint(),
        &routing_plan,
        admission_context,
        queue.queue_plan_admission_timestamp_ms(),
    )
    .expect("build global guard fixture binding");
    queue
        .push_with_lane_with_state_and_routing_plan_strict_global_admission_claim(
            transaction.clone(),
            &state,
            routing_plan,
            &binding,
        )
        .expect("admit global guard fixture binding");

    GloballyBoundGuardFixture {
        state,
        queue,
        time_handle,
        transaction,
        follower_transaction,
        binding,
        transaction_time_to_live,
        _dir: dir,
    }
}

fn install_queue_plan_registry_value_for_test(
    state: &State,
    binding: &crate::torii_proxy::QueuePlanAdmissionBindingV2,
    binding_hash: Hash,
) {
    let registry_key = binding.registry_key();
    let marker_key: StatePath = format!(
        "queue_plan_admission_v2_{}_{}",
        hex::encode(registry_key.chain_id_digest.as_ref()),
        hex::encode(registry_key.entrypoint_hash.as_ref()),
    )
    .parse()
    .expect("global guard fixture registry marker key");
    let marker_value = crate::torii_proxy::QueuePlanAdmissionRegistryValueV2 {
        version: crate::torii_proxy::QUEUE_PLAN_ADMISSION_BINDING_VERSION_V2,
        binding_hash,
    };
    let marker_payload =
        norito::to_bytes(&marker_value).expect("encode global guard fixture registry value");
    let mut world = state.world.block();
    world
        .smart_contract_state
        .insert(marker_key, marker_payload);
    world.commit();
}

fn admit_globally_certified_reservation_transaction_for_test(
    queue: &Queue,
    state: &State,
    transaction: AcceptedTransaction<'static>,
) -> crate::torii_proxy::QueuePlanAdmissionBindingV2 {
    assert!(
        queue.plan_journal.lock().is_some(),
        "globally certified reservation fixtures require a queue-plan journal"
    );
    let authority = transaction.authority().clone();
    if state.view().world().accounts().get(&authority).is_none() {
        let mut world = state.world.block();
        world
            .accounts
            .insert(authority, AccountValue::new(AccountDetails::default()));
        world.commit();
    }
    let routing_plan = queue
        .route_plan_with_state(&transaction, state)
        .expect("route globally certified reservation transaction");
    let admission_context = queue
        .plan_admission_context_with_state(state, &routing_plan)
        .expect("capture globally certified reservation context");
    let binding = crate::torii_proxy::QueuePlanAdmissionBindingV2::new(
        state.chain_id_ref(),
        transaction.entrypoint(),
        &routing_plan,
        admission_context,
        queue.queue_plan_admission_timestamp_ms(),
    )
    .expect("build globally certified reservation binding");
    queue
        .push_with_lane_with_state_and_routing_plan_strict_global_admission_claim(
            transaction,
            state,
            routing_plan,
            &binding,
        )
        .expect("durably admit globally certified reservation transaction");
    install_queue_plan_registry_value_for_test(state, &binding, binding.canonical_hash());
    assert_eq!(
        state
            .queue_plan_admission_binding_registry_match(&binding)
            .expect("read globally certified reservation registry marker"),
        QueuePlanAdmissionRegistryMatch::Exact
    );
    binding
}

fn seed_committed_height_for_queue_test(state: &State, height: u64) {
    let mut block_hashes = state.block_hashes.block();
    while u64::try_from(block_hashes.len()).unwrap_or(u64::MAX) < height {
        let next = u8::try_from(block_hashes.len() % usize::from(u8::MAX))
            .expect("modulo u8::MAX fits u8")
            .saturating_add(1);
        block_hashes.push_for_tests(
            HashOf::<iroha_data_model::block::BlockHeader>::from_untyped_unchecked(
                Hash::prehashed([next; Hash::LENGTH]),
            ),
        );
    }
    block_hashes.commit_for_tests();
}

fn install_active_single_lane_nexus(state: &State) {
    let lane_catalog =
        LaneCatalog::new(nonzero!(1_u32), vec![LaneConfig::default()]).expect("lane catalog");
    let mut nexus = state.nexus.write();
    nexus.enabled = true;
    nexus.autoscale.enabled = false;
    nexus.lane_catalog = lane_catalog;
    nexus.lane_config =
        iroha_config::parameters::actual::LaneConfig::from_catalog(&nexus.lane_catalog);
    nexus.dataspace_catalog = DataSpaceCatalog::default();
    nexus.routing_policy = iroha_config::parameters::actual::LaneRoutingPolicy::default();
    zero_nexus_fees(&mut nexus);
}

fn state_with_future_created_autoscale_lane(created_height: u64, committed_height: u64) -> State {
    let future_elastic = managed_autoscale_lane(LaneId::new(1), "elastic-lane-1", created_height);
    let lane_catalog =
        LaneCatalog::new(nonzero!(2_u32), vec![LaneConfig::default(), future_elastic])
            .expect("future-created autoscale lane catalog");
    let lane_config = iroha_config::parameters::actual::LaneConfig::from_catalog(&lane_catalog);
    let mut state = State::new(
        world_with_test_domains(),
        Kura::blank_kura_for_testing_with_lane_config(&lane_config),
        LiveQueryStore::start_test(),
    );
    let mut nexus = state.nexus_snapshot();
    nexus.enabled = true;
    zero_nexus_fees(&mut nexus);
    nexus.autoscale.enabled = true;
    nexus.autoscale.min_lanes = nonzero!(1_u32);
    nexus.autoscale.max_lanes = nonzero!(8_u32);
    nexus.lane_catalog = lane_catalog;
    nexus.lane_config = lane_config;
    *state.nexus.get_mut() = nexus;
    state.reseed_static_lane_incarnations_for_tests();
    state.install_active_lane_markers_for_tests();
    assert_eq!(
        crate::state::nexus_active_lane_dataspace_at_height(
            LaneId::new(1),
            &state.nexus_snapshot(),
            created_height,
        ),
        Some(DataSpaceId::UNIVERSAL),
        "future-created autoscale fixture must be valid once its creation height is reached"
    );
    if committed_height < created_height {
        assert_eq!(
            crate::state::nexus_active_lane_dataspace_at_height(
                LaneId::new(1),
                &state.nexus_snapshot(),
                committed_height,
            ),
            None,
            "future-created autoscale fixture must be inactive before its creation height"
        );
    }
    seed_committed_height_for_queue_test(&state, committed_height);
    state
}

fn install_autoscale_drain_close_for_queue_test(
    state: &State,
    lane_id: LaneId,
    close_global_height: u64,
) {
    use iroha_data_model::merge::{LaneDrainFrontierV1, LaneDrainIntentV1, LaneDrainStateV1};

    let lane_incarnation = Hash::new(b"queue-drain-close-incarnation");
    let mut nexus = state.nexus_snapshot();
    let mut lanes = nexus.lane_catalog.lanes().to_vec();
    let lane = lanes
        .iter_mut()
        .find(|lane| lane.id == lane_id)
        .expect("queue drain test lane");
    let validator_set = crate::state::autoscale_lane_pinned_committee_with_pops(lane)
        .expect("queue drain test committee")
        .into_iter()
        .map(|(peer, _)| peer)
        .collect::<Vec<_>>();
    let validator_count =
        u32::try_from(validator_set.len()).expect("queue drain validator count fits u32");
    let min_quorum = u32::try_from(crate::sumeragi::network_topology::commit_quorum_from_len(
        validator_set.len(),
    ))
    .expect("queue drain quorum fits u32");
    let drain_state = LaneDrainStateV1 {
        version: 1,
        intent: LaneDrainIntentV1 {
            version: 1,
            chain_id_digest: Hash::new(b"queue-drain-close-chain"),
            lane_id,
            dataspace_id: lane.dataspace_id,
            lane_incarnation,
            close_global_height,
            initial_frontier: LaneDrainFrontierV1::ordinary(
                lane_id,
                lane.dataspace_id,
                lane_incarnation,
                0,
                None,
            ),
            validator_set_hash_version: iroha_data_model::consensus::VALIDATOR_SET_HASH_VERSION_V1,
            validator_set_hash: HashOf::new(&validator_set),
            validator_set,
            validator_count,
            min_quorum,
        },
        commitment: None,
    };
    lane.metadata.insert(
        AUTOSCALE_META_DRAIN_STATE.to_owned(),
        hex::encode(norito::to_bytes(&drain_state).expect("canonical queue drain state")),
    );
    nexus.lane_catalog =
        LaneCatalog::new(nexus.lane_catalog.lane_count(), lanes).expect("queue drain test catalog");
    nexus.lane_config =
        iroha_config::parameters::actual::LaneConfig::from_catalog(&nexus.lane_catalog);
    *state.nexus.write() = nexus;
}

struct FutureCreatedNoStateRouter;

impl LaneRouter for FutureCreatedNoStateRouter {
    fn route(&self, _tx: &dyn TransactionRoutingView) -> RoutingDecision {
        RoutingDecision::new(LaneId::new(1), DataSpaceId::UNIVERSAL)
    }

    fn route_without_state(&self, _tx: &dyn TransactionRoutingView) -> Option<RoutingDecision> {
        Some(RoutingDecision::new(LaneId::new(1), DataSpaceId::UNIVERSAL))
    }
}

fn queue_with_state_free_future_created_router(state: &State, time_source: &TimeSource) -> Queue {
    let queue = Queue::test_with_router(
        config_factory(),
        time_source,
        Arc::new(FutureCreatedNoStateRouter),
    );
    let nexus = state.nexus_snapshot();
    *queue.routing_uses_config_router.write() = Queue::nexus_uses_config_router(&nexus);
    *queue.routing_policy.write() = nexus.routing_policy.clone();
    *queue.lane_catalog.write() = Arc::new(nexus.lane_catalog.clone());
    *queue.dataspace_catalog.write() = Arc::new(nexus.dataspace_catalog.clone());
    *queue.nexus_limits.write() = QueueLimits::from_nexus(&nexus);
    queue
}

fn unique_test_domain_name(prefix: &str) -> String {
    let suffix = NEXT_TEST_DOMAIN_SUFFIX.fetch_add(1, Ordering::Relaxed);
    format!("{prefix}{suffix}")
}

fn checked_random_queue_keypair() -> KeyPair {
    KeyPair::try_random().expect("queue fixture key generation should succeed")
}

fn queue_fixture(now: Duration) -> (iroha_primitives::time::MockTimeHandle, TimeSource, Queue) {
    let (time_handle, time_source) = TimeSource::new_mock(now);

    let queue = Queue::test(config_factory(), &time_source);
    (time_handle, time_source, queue)
}

fn shared_queue_fixture(
    now: Duration,
) -> (
    iroha_primitives::time::MockTimeHandle,
    TimeSource,
    Arc<Queue>,
) {
    let (time_handle, time_source, queue) = queue_fixture(now);
    (time_handle, time_source, Arc::new(queue))
}

fn static_router(lane: LaneId, dataspace: DataSpaceId) -> Arc<StaticRouter> {
    Arc::new(StaticRouter { lane, dataspace })
}

fn static_routed_queue(
    config: Config,
    time_source: &TimeSource,
    route: RoutingDecision,
    routes: &[(LaneId, DataSpaceId)],
) -> Queue {
    Queue::test_with_router_for_routes(
        config,
        time_source,
        static_router(route.lane_id, route.dataspace_id),
        routes,
    )
}

fn single_lane_routed_queue(time_source: &TimeSource) -> Queue {
    static_routed_queue(
        config_factory(),
        time_source,
        RoutingDecision::default(),
        &[],
    )
}

fn queue_test_transaction_limits() -> TransactionParameters {
    let defaults = TransactionParameters::default();
    TransactionParameters::with_max_signatures(
        nonzero!(16_u64),
        nonzero!(4096_u64),
        nonzero!(1024_u64),
        defaults.max_tx_bytes(),
        defaults.max_decompressed_bytes(),
        defaults.max_metadata_depth(),
    )
}

fn seed_divergent_route_indexes(
    queue: &Queue,
    hash: SignedTxHash,
    stale: RoutingDecision,
    expected: RoutingDecision,
) {
    queue.routing_decisions.insert(hash, stale);
    crate::queue::routing_ledger::record(hash, stale);
    queue
        .routing_plans
        .insert(hash, RoutingPlan::single(expected));
    crate::queue::routing_ledger::record_plan_bounded(
        hash,
        RoutingPlan::single(expected),
        queue.capacity.get(),
    );
    crate::queue::routing_ledger::record(hash, stale);
}

fn open_plan_journal(queue: &Queue, path: &Path, sync: bool, context: &str) -> usize {
    queue
        .install_plan_journal(path, 1024 * 1024, sync)
        .expect(context)
}

fn temp_plan_journal(name: &str) -> (TempDir, PathBuf) {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join(name);
    (directory, path)
}

fn persist_plan_journal_record(
    queue: &Queue,
    transaction: &AcceptedTransaction<'_>,
    plan: &RoutingPlan,
    admission_context: &QueuePlanAdmissionContextV2,
    time_source: &TimeSource,
    context: &str,
) {
    queue
        .record_plan_journal_put_durable(
            transaction,
            plan,
            admission_context,
            Queue::duration_to_millis(time_source.get_unix_time()),
            None,
            None,
            true,
        )
        .expect(context);
}

fn live_plan_journal_record_count(
    queue: &Queue,
    journal_context: &str,
    count_context: &str,
) -> usize {
    queue
        .plan_journal
        .lock()
        .as_ref()
        .expect(journal_context)
        .live_record_count()
        .expect(count_context)
}

fn assert_verbose_retained_plan_journal_record(
    queue: &Queue,
    hash: SignedTxHash,
    error: &std::io::Error,
    count_context: &str,
    retention_context: Option<&str>,
) {
    assert!(
        error.to_string().contains("retaining"),
        "unexpected replay error: {error}"
    );
    assert!(!queue.txs.contains_key(&hash));
    let retained = live_plan_journal_record_count(queue, "installed replay journal", count_context);
    if let Some(context) = retention_context {
        assert_eq!(retained, 1, "{context}");
    } else {
        assert_eq!(retained, 1);
    }
}

fn assert_cleared_plan_journal_replays_empty(
    path: &Path,
    time_source: &TimeSource,
    router: Arc<StaticRouter>,
    state: &State,
    hash: SignedTxHash,
) {
    let replay_queue =
        Queue::test_with_router_for_routes(config_factory(), time_source, router, &[]);
    assert_eq!(
        open_plan_journal(&replay_queue, path, true, "install tombstoned journal"),
        0
    );
    let summary = replay_queue
        .replay_plan_journal(state)
        .expect("replay tombstoned journal");
    assert_eq!(summary.records, 0);
    assert!(!replay_queue.txs.contains_key(&hash));
}

fn assert_default_plan_journal_retained(path: &Path, time_source: &TimeSource) {
    let queue = Queue::test(config_factory(), time_source);
    assert_eq!(
        open_plan_journal(&queue, path, true, "install retained journal"),
        1
    );
}

fn assert_live_guard_metadata(
    queue: &Queue,
    hash: SignedTxHash,
    authority: &AccountId,
    retained_bytes: u64,
) {
    assert!(retained_bytes > 0);
    assert_eq!(queue.queued_tx_count_for_user(authority), 1);
    assert!(queue.routing_decisions.contains_key(&hash));
    assert!(queue.routing_plans.contains_key(&hash));
    assert!(routing_ledger::get(&hash).is_some());
    assert!(routing_ledger::get_plan(&hash).is_some());
    assert!(queue.expiry_ring_members.contains_key(&hash));
    assert_eq!(
        live_plan_journal_record_count(queue, "installed journal", "count live journal records"),
        1
    );
}

fn assert_terminal_guard_metadata_cleared(
    queue: &Queue,
    hash: SignedTxHash,
    authority: &AccountId,
    age_context: &str,
    journal_context: &str,
) {
    assert_eq!(queue.active_len(), 0);
    assert_eq!(queue.queued_len(), 0);
    assert_eq!(queue.inflight_guards.load(Ordering::Relaxed), 0);
    assert!(!queue.queued_tx_enqueued_at_ms.contains_key(&hash));
    assert!(
        queue
            .queued_age_ring
            .lock()
            .iter()
            .all(|(queued_hash, _)| *queued_hash != hash),
        "{age_context}"
    );
    assert_eq!(queue.retained_bytes(), 0);
    assert_eq!(queue.queued_tx_count_for_user(authority), 0);
    assert!(!queue.txs.contains_key(&hash));
    assert!(!queue.routing_decisions.contains_key(&hash));
    assert!(!queue.routing_plans.contains_key(&hash));
    assert!(routing_ledger::get(&hash).is_none());
    assert!(routing_ledger::get_plan(&hash).is_none());
    assert!(!queue.expiry_ring_members.contains_key(&hash));
    assert_eq!(
        live_plan_journal_record_count(
            queue,
            "installed journal",
            "count tombstoned journal records"
        ),
        0,
        "{journal_context}"
    );
}

#[cfg(feature = "telemetry")]
fn assert_terminal_teu_metadata_cleared(queue: &Queue, hash: SignedTxHash, terminal: TxTeuInfo) {
    assert!(!queue.tx_teu.contains_key(&hash));
    assert_eq!(
        queue
            .lane_teu_pending
            .get(&terminal.lane_id)
            .map(|pending| (pending.teu, pending.tx_count))
            .unwrap_or_default(),
        (0, 0)
    );
    assert_eq!(
        queue
            .dataspace_teu_pending
            .get(&(terminal.lane_id, terminal.dataspace_id))
            .map(|pending| (pending.teu, pending.tx_count))
            .unwrap_or_default(),
        (0, 0)
    );
}

fn test_state() -> State {
    State::new(
        world_with_test_domains(),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    )
}

fn shared_test_state() -> Arc<State> {
    Arc::new(test_state())
}

struct SharedQueueTestState {
    state: Arc<State>,
    #[cfg(feature = "telemetry")]
    metrics: Arc<Metrics>,
}

fn shared_queue_test_state() -> SharedQueueTestState {
    let kura = Kura::blank_kura_for_testing();
    let query_handle = LiveQueryStore::start_test();
    #[cfg(feature = "telemetry")]
    let metrics = Arc::new(Metrics::default());
    #[cfg(feature = "telemetry")]
    let state = Arc::new(State::with_telemetry(
        world_with_test_domains(),
        kura.clone(),
        query_handle.clone(),
        StateTelemetry::new(metrics.clone(), true),
    ));
    #[cfg(not(feature = "telemetry"))]
    let state = Arc::new(State::new(world_with_test_domains(), kura, query_handle));

    SharedQueueTestState {
        state,
        #[cfg(feature = "telemetry")]
        metrics,
    }
}

fn full_replica_manifest_status(
    alias: &str,
    governance: Option<&str>,
    manifest_path: &str,
    governance_rules: GovernanceRules,
) -> LaneManifestStatus {
    LaneManifestStatus {
        lane: LaneId::SINGLE,
        alias: alias.to_owned(),
        dataspace: DataSpaceId::UNIVERSAL,
        visibility: LaneVisibility::Public,
        storage: LaneStorageProfile::FullReplica,
        governance: governance.map(str::to_owned),
        manifest_path: Some(PathBuf::from(manifest_path)),
        governance_rules: Some(governance_rules),
        privacy_commitments: Vec::new(),
    }
}

fn single_lane_manifest_registry(status: LaneManifestStatus) -> Arc<LaneManifestRegistry> {
    Arc::new(LaneManifestRegistry::from_statuses(BTreeMap::from([(
        LaneId::SINGLE,
        status,
    )])))
}

fn install_governed_manifest(queue: &Queue, alias: &str, governance_rules: GovernanceRules) {
    let status = full_replica_manifest_status(
        alias,
        Some("parliament"),
        "/tmp/manifest.json",
        governance_rules,
    );
    queue.install_lane_manifests(&single_lane_manifest_registry(status));
}

#[cfg(feature = "telemetry")]
struct TelemetryTeuFixture {
    metrics: Arc<Metrics>,
    state: Arc<State>,
    queue: Arc<Queue>,
}

#[cfg(feature = "telemetry")]
fn telemetry_teu_fixture(
    lane: LaneId,
    dataspace: DataSpaceId,
    lane_alias: &str,
    dataspace_alias: &str,
    lane_capacity: u64,
    time_source: &TimeSource,
) -> TelemetryTeuFixture {
    let metrics = Arc::new(Metrics::default());
    let telemetry = StateTelemetry::new(metrics.clone(), true);
    let lane_metadata = LaneConfig {
        id: lane,
        dataspace_id: dataspace,
        alias: lane_alias.to_owned(),
        metadata: BTreeMap::from([(
            "scheduler.teu_capacity".to_owned(),
            lane_capacity.to_string(),
        )]),
        ..LaneConfig::default()
    };
    let dataspace_metadata = DataSpaceMetadata {
        id: dataspace,
        alias: dataspace_alias.to_owned(),
        description: None,
        fault_tolerance: 1,
    };
    let lane_count = NonZeroU32::new(16).expect("nonzero lane count");
    let lane_catalog =
        LaneCatalog::new(lane_count, vec![lane_metadata.clone()]).expect("valid lane catalog");
    let dataspace_catalog =
        DataSpaceCatalog::new(vec![dataspace_metadata.clone()]).expect("valid dataspace catalog");
    telemetry.set_nexus_catalogs(&lane_catalog, &dataspace_catalog);

    let mut state = State::with_telemetry(
        world_with_test_domains(),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
        telemetry,
    );
    let mut nexus = state.nexus_snapshot();
    nexus.enabled = true;
    nexus.lane_catalog = LaneCatalog::new(lane_count, vec![LaneConfig::default(), lane_metadata])
        .expect("valid state lane catalog");
    nexus.lane_config = LaneGeometry::from_catalog(&nexus.lane_catalog);
    nexus.dataspace_catalog =
        DataSpaceCatalog::new(vec![DataSpaceMetadata::default(), dataspace_metadata])
            .expect("valid state dataspace catalog");
    nexus.routing_policy.default_lane = lane;
    nexus.routing_policy.default_dataspace = dataspace;
    state.set_nexus(nexus).expect("apply TEU test Nexus state");

    let router: Arc<dyn LaneRouter> = static_router(lane, dataspace);
    let scheduling = LaneSchedulingLimits::new(lane_capacity, 0);
    let queue = Queue::test_with_router_for_routes(
        config_factory(),
        time_source,
        router,
        &[(lane, dataspace)],
    );
    *queue.nexus_limits.write() = QueueLimits {
        fallback: scheduling,
        per_lane: BTreeMap::from([(lane, scheduling)]),
    };
    queue.lane_teu_pending.insert(lane, PendingTeu::default());
    queue
        .dataspace_teu_pending
        .insert((lane, dataspace), PendingTeu::default());

    TelemetryTeuFixture {
        metrics,
        state: Arc::new(state),
        queue: Arc::new(queue),
    }
}

struct UaidQueueFixture {
    state: Arc<State>,
    queue: Arc<Queue>,
}

fn assert_missing_uaid_dataspace_binding(result: Result<(), Failure>) {
    match result {
        Err(Failure {
            err: Error::LaneComplianceDenied { reason, .. },
            ..
        }) => assert!(
            reason.contains("not bound to dataspace"),
            "expected missing dataspace binding rejection, got {reason}"
        ),
        other => panic!("expected missing dataspace binding rejection, got {other:?}"),
    }
}

fn uaid_queue_fixture(
    world: World,
    dataspace: DataSpaceId,
    manifest_alias: &str,
    time_source: &TimeSource,
) -> UaidQueueFixture {
    let kura = Kura::blank_kura_for_testing();
    let query_handle = LiveQueryStore::start_test();
    #[cfg(feature = "telemetry")]
    let mut state = State::with_telemetry(
        world,
        kura.clone(),
        query_handle.clone(),
        StateTelemetry::new(Arc::new(Metrics::default()), true),
    );
    #[cfg(not(feature = "telemetry"))]
    let mut state = State::new(world, kura, query_handle);
    install_test_nexus_routes(&mut state, &[(LaneId::SINGLE, dataspace)]);

    let router: Arc<dyn LaneRouter> = static_router(LaneId::SINGLE, dataspace);
    let queue = Queue::test_with_router_for_routes(
        config_factory(),
        time_source,
        router,
        &[(LaneId::SINGLE, dataspace)],
    );
    let status = LaneManifestStatus {
        lane: LaneId::SINGLE,
        alias: manifest_alias.to_owned(),
        dataspace,
        visibility: LaneVisibility::Public,
        storage: LaneStorageProfile::FullReplica,
        governance: None,
        manifest_path: None,
        governance_rules: None,
        privacy_commitments: Vec::new(),
    };
    queue.install_lane_manifests(&single_lane_manifest_registry(status));

    UaidQueueFixture {
        state: Arc::new(state),
        queue: Arc::new(queue),
    }
}

fn queue_for_nexus(nexus: &Nexus, time_source: &TimeSource) -> Queue {
    let router: Arc<dyn LaneRouter> = Arc::new(ConfigLaneRouter::new(
        nexus.routing_policy.clone(),
        nexus.dataspace_catalog.clone(),
        nexus.lane_catalog.clone(),
    ));
    let lane_catalog = Arc::new(nexus.lane_catalog.clone());
    let dataspace_catalog = Arc::new(nexus.dataspace_catalog.clone());
    let mut queue = Queue::from_config_with_router_limits_and_catalogs(
        Config {
            transaction_time_to_live: Duration::from_secs(60),
            capacity: nonzero!(8_usize),
            capacity_per_user: nonzero!(4_usize),
            ..Config::default()
        },
        tokio::sync::broadcast::Sender::new(1),
        router,
        QueueLimits::from_nexus(nexus),
        &lane_catalog,
        &dataspace_catalog,
        None,
    );
    queue.time_source = time_source.clone();
    queue
}

struct PendingAutoscaleFixture {
    state: State,
    queue: Queue,
    tx_hash: SignedTxHash,
    _time_handle: iroha_primitives::time::MockTimeHandle,
}

fn pending_autoscale_fixture(log_prefix: &str) -> PendingAutoscaleFixture {
    let NexusRoutingFixture {
        mut state,
        authority_id,
        authority_keypair,
        ..
    } = nexus_routing_fixture();
    let mut nexus = state.nexus_snapshot();
    nexus.enabled = true;
    nexus.fees.base_fee = Quantity::zero();
    state
        .set_nexus(nexus)
        .expect("apply initial single-lane Nexus config");

    let (time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let queue = Queue::test(
        Config {
            transaction_time_to_live: Duration::from_secs(60),
            capacity: nonzero!(16_usize),
            capacity_per_user: nonzero!(16_usize),
            ..Config::default()
        },
        &time_source,
    );
    let tx = (0_u32..128)
        .map(|index| {
            accepted_tx_with(
                authority_id.clone(),
                &authority_keypair,
                &time_source,
                vec![InstructionBox::from(Log::new(
                    Level::INFO,
                    format!("{log_prefix} {index}").into(),
                ))],
                Metadata::default(),
            )
        })
        .find(|tx| {
            let hash = tx.as_ref().hash();
            let mut bytes = [0_u8; core::mem::size_of::<u64>()];
            bytes.copy_from_slice(&hash.as_ref()[..core::mem::size_of::<u64>()]);
            u64::from_le_bytes(bytes) % 2 == 1
        })
        .expect("fixture should find a transaction hashing to an elastic shard");
    let tx_hash = tx.as_ref().hash();
    queue.push(tx, state.view()).expect("push pending tx");
    assert_eq!(
        *queue
            .routing_decisions
            .get(&tx_hash)
            .expect("initial routing"),
        RoutingDecision::default()
    );

    PendingAutoscaleFixture {
        state,
        queue,
        tx_hash,
        _time_handle: time_handle,
    }
}

fn test_contract_address(
    authority: &AccountId,
    nonce: u64,
) -> iroha_data_model::smart_contract::ContractAddress {
    iroha_data_model::smart_contract::ContractAddress::derive(
        iroha_data_model::account::address::chain_discriminant(),
        authority,
        nonce,
        DataSpaceId::UNIVERSAL,
    )
    .expect("contract address")
}

fn test_contract_activation(
    authority: &AccountId,
) -> (
    iroha_data_model::smart_contract::ContractAddress,
    InstructionBox,
) {
    let contract_address = test_contract_address(authority, 0);
    let activate = InstructionBox::from(ActivateContractInstance {
        contract_address: contract_address.clone(),
        code_hash: Hash::new(b"demo"),
    });
    (contract_address, activate)
}

fn governance_contract_metadata(
    contract_address: &iroha_data_model::smart_contract::ContractAddress,
) -> Metadata {
    let mut metadata = Metadata::default();
    metadata.insert(
        (*super::GOV_CONTRACT_ADDRESS_METADATA_KEY).clone(),
        Json::new(contract_address.to_string()),
    );
    metadata
}

#[cfg(feature = "telemetry")]
fn assert_governance_manifest_admission_total(metrics: &Metrics, outcome: &str, expected: u64) {
    assert_eq!(
        metrics
            .governance_manifest_admission_total
            .with_label_values(&[outcome])
            .get(),
        expected
    );
}

#[cfg(feature = "telemetry")]
fn assert_governance_manifest_hook_total(
    metrics: &Metrics,
    hook: &str,
    outcome: &str,
    expected: u64,
) {
    assert_eq!(
        metrics
            .governance_manifest_hook_total
            .with_label_values(&[hook, outcome])
            .get(),
        expected
    );
}

#[cfg(feature = "telemetry")]
fn assert_governance_manifest_quorum_total(metrics: &Metrics, outcome: &str, expected: u64) {
    assert_eq!(
        metrics
            .governance_manifest_quorum_total
            .with_label_values(&[outcome])
            .get(),
        expected
    );
}

fn insert_committed_transaction_for_queue_test(state: &State, hash: SignedTxHash) {
    let (_, private_key) = checked_random_queue_keypair().into_parts();
    let block: SignedBlock = ValidBlock::new_dummy_and_modify_header(&private_key, |header| {
        header.height = nonzero!(1_u64);
    })
    .into();
    let mut state_block = state.block(block.header());
    let block_height = block
        .header()
        .height()
        .try_into()
        .expect("block height should fit into usize");
    state_block
        .transactions
        .insert_block_with_single_tx(hash, block_height);
    state_block.commit().unwrap();
}

fn protected_namespace_rules(validators: Vec<AccountId>) -> GovernanceRules {
    GovernanceRules {
        validators,
        protected_namespaces: BTreeSet::from([Name::from_str("apps").expect("static namespace")]),
        ..GovernanceRules::default()
    }
}

#[test]
fn queue_fixture_key_generation_preserves_default_algorithm() {
    assert_eq!(
        checked_random_queue_keypair().public_key().algorithm(),
        Algorithm::default()
    );
}

impl Queue {
    /// Construct a `Queue` instance suitable for unit tests.
    ///
    /// Initializes bounded queues and counters using the provided configuration
    /// and a controllable `time_source`.
    pub fn test(cfg: Config, time_source: &TimeSource) -> Self {
        let router: Arc<dyn LaneRouter> = Arc::new(SingleLaneRouter::new());
        Self::test_with_router(cfg, time_source, router)
    }

    /// Construct a `Queue` instance for unit tests with a custom router.
    pub fn test_with_router(
        cfg: Config,
        time_source: &TimeSource,
        router: Arc<dyn LaneRouter>,
    ) -> Self {
        let queue = Self::test_with_router_for_routes(cfg, time_source, router, &[]);
        queue.install_test_router_metadata_for_nexus(&Nexus::default());
        queue
    }

    /// Construct a `Queue` with synthetic Nexus catalogs matching static test routes.
    pub fn test_with_router_for_routes(
        cfg: Config,
        time_source: &TimeSource,
        router: Arc<dyn LaneRouter>,
        routes: &[(LaneId, DataSpaceId)],
    ) -> Self {
        let (lane_catalog, dataspace_catalog) = Self::test_catalogs_for_routes(routes);
        let mut queue = Self::from_config_with_router_limits_and_catalogs(
            cfg,
            tokio::sync::broadcast::Sender::new(1),
            router,
            QueueLimits::default(),
            &lane_catalog,
            &dataspace_catalog,
            None,
        );
        let mut nexus = Nexus::default();
        nexus.enabled = !routes.is_empty();
        nexus.lane_catalog = (*lane_catalog).clone();
        nexus.lane_config = LaneGeometry::from_catalog(&nexus.lane_catalog);
        nexus.dataspace_catalog = (*dataspace_catalog).clone();
        queue.install_test_router_metadata_for_nexus(&nexus);
        queue.time_source = time_source.clone();
        queue
    }

    fn test_catalogs_for_routes(
        routes: &[(LaneId, DataSpaceId)],
    ) -> (Arc<LaneCatalog>, Arc<DataSpaceCatalog>) {
        let mut lanes_by_id = BTreeMap::new();
        let mut dataspaces = BTreeSet::new();
        for (lane, dataspace) in routes {
            match lanes_by_id.insert(*lane, *dataspace) {
                Some(existing) if existing != *dataspace => {
                    panic!("test route catalog cannot bind lane {lane:?} to two dataspaces")
                }
                _ => {}
            }
            dataspaces.insert(*dataspace);
        }
        lanes_by_id
            .entry(LaneId::SINGLE)
            .or_insert(DataSpaceId::UNIVERSAL);
        dataspaces.insert(DataSpaceId::UNIVERSAL);

        let max_lane_id = lanes_by_id
            .keys()
            .map(|id| id.as_u32())
            .max()
            .expect("at least one lane");
        let lane_count =
            NonZeroU32::new(max_lane_id.saturating_add(1)).expect("lane count should be non-zero");
        let lanes = lanes_by_id
            .into_iter()
            .map(|(id, dataspace_id)| LaneConfig {
                id,
                dataspace_id,
                alias: if id == LaneId::SINGLE {
                    "default".to_string()
                } else {
                    format!("test-lane-{}", id.as_u32())
                },
                ..LaneConfig::default()
            })
            .collect();
        let lane_catalog =
            Arc::new(LaneCatalog::new(lane_count, lanes).expect("valid test lane catalog"));

        let entries = dataspaces
            .into_iter()
            .map(|id| DataSpaceMetadata {
                id,
                alias: if id == DataSpaceId::UNIVERSAL {
                    "universal".to_string()
                } else {
                    format!("test-dataspace-{}", id.as_u64())
                },
                description: None,
                fault_tolerance: 1,
            })
            .collect();
        let dataspace_catalog =
            Arc::new(DataSpaceCatalog::new(entries).expect("valid test dataspace catalog"));
        (lane_catalog, dataspace_catalog)
    }
}

struct StaticRouter {
    lane: LaneId,
    dataspace: DataSpaceId,
}

fn single_lane_router() -> Arc<StaticRouter> {
    static_router(LaneId::SINGLE, DataSpaceId::UNIVERSAL)
}

struct ViewOnlyRouter {
    lane: LaneId,
    dataspace: DataSpaceId,
}

impl LaneRouter for ViewOnlyRouter {
    fn route(&self, _tx: &dyn TransactionRoutingView) -> RoutingDecision {
        panic!("route() should not be used for view-only routers");
    }

    fn route_with_view(
        &self,
        _tx: &dyn TransactionRoutingView,
        _state_view: &StateView<'_>,
    ) -> RoutingDecision {
        RoutingDecision::new(self.lane, self.dataspace)
    }

    fn route_without_state(&self, _tx: &dyn TransactionRoutingView) -> Option<RoutingDecision> {
        None
    }
}

#[test]
fn queue_limits_default_matches_nexus_defaults() {
    let defaults = QueueLimits::default();
    let expected = QueueLimits::from_nexus(&Nexus::default());

    assert_eq!(
        defaults.fallback.teu_capacity,
        expected.fallback.teu_capacity
    );
    assert_eq!(
        defaults.fallback.starvation_bound_slots,
        expected.fallback.starvation_bound_slots
    );
    assert_eq!(defaults.per_lane, expected.per_lane);
    assert!(
        defaults.fallback.teu_capacity > 0,
        "fallback TEU capacity should remain non-zero without telemetry"
    );
}

#[test]
fn queue_limits_use_configured_fusion_teu_when_nexus_disabled() {
    let nexus = Nexus {
        enabled: false,
        fusion: iroha_config::parameters::actual::Fusion {
            exit_teu: 120_000,
            ..Default::default()
        },
        ..Default::default()
    };

    let limits = QueueLimits::from_nexus(&nexus);

    assert_eq!(limits.fallback.teu_capacity, 120_000);
    assert!(
        limits.per_lane.is_empty(),
        "disabled nexus should not apply lane overrides"
    );
}

#[test]
fn apply_lane_lifecycle_reconfigures_router_and_limits() {
    let NexusRoutingFixture {
        mut state,
        authority_id,
        authority_keypair,
        ..
    } = nexus_routing_fixture();
    let lane_catalog =
        LaneCatalog::new(nonzero!(1_u32), vec![LaneConfig::default()]).expect("lane catalog");
    let mut nexus = state.nexus_snapshot();
    nexus.enabled = true;
    nexus.lane_catalog = lane_catalog.clone();
    state
        .set_nexus(nexus.clone())
        .expect("apply initial Nexus config");

    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let queue = queue_for_nexus(&nexus, &time_source);

    let tx = accepted_tx_with(
        authority_id.clone(),
        &authority_keypair,
        &time_source,
        vec![InstructionBox::from(Log::new(
            Level::INFO,
            "lane lifecycle revalidation".into(),
        ))],
        Metadata::default(),
    );
    let tx_hash = tx.as_ref().hash();
    queue.push(tx, state.view()).expect("push");

    let mut metadata = BTreeMap::new();
    metadata.insert("scheduler.teu_capacity".to_string(), "123".to_string());
    let lane_b = LaneConfig {
        id: LaneId::new(1),
        alias: "beta".to_string(),
        metadata,
        ..LaneConfig::default()
    };
    let plan = LaneLifecyclePlan {
        additions: vec![lane_b.clone()],
        retire: Vec::new(),
    };
    state.nexus.get_mut().routing_policy.default_lane = lane_b.id;

    queue
        .apply_lane_lifecycle(&mut state, &plan)
        .expect("plan applied");

    let routing = queue
        .routing_decisions
        .get(&tx_hash)
        .expect("routing decision");
    assert_eq!(
        routing.lane_id,
        LaneId::SINGLE,
        "accepted work must retain its immutable routing plan across reconfiguration"
    );
    assert_eq!(queue.queue_limits().for_lane(lane_b.id).teu_capacity, 123);
    assert_eq!(queue.lane_catalog.read().lanes().len(), 2);

    let successor = accepted_tx_with(
        authority_id,
        &authority_keypair,
        &time_source,
        vec![InstructionBox::from(Log::new(
            Level::INFO,
            "lane lifecycle successor routing".into(),
        ))],
        Metadata::default(),
    );
    let successor_hash = successor.as_ref().hash();
    queue
        .push(successor, state.view())
        .expect("push after reconfiguration");
    assert_eq!(
        queue
            .routing_decisions
            .get(&successor_hash)
            .expect("successor routing decision")
            .lane_id,
        lane_b.id,
        "newly accepted work must use the reconfigured default lane"
    );
}

#[test]
fn apply_lane_lifecycle_error_preserves_router_and_limits() {
    let NexusRoutingFixture { mut state, .. } = nexus_routing_fixture();
    let lane_catalog =
        LaneCatalog::new(nonzero!(1_u32), vec![LaneConfig::default()]).expect("lane catalog");
    let mut nexus = state.nexus_snapshot();
    nexus.enabled = true;
    nexus.lane_catalog = lane_catalog;
    state
        .set_nexus(nexus.clone())
        .expect("apply initial Nexus config");

    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let queue = queue_for_nexus(&nexus, &time_source);

    let before_state_catalog = state.nexus_snapshot().lane_catalog;
    let before_queue_catalog = queue.lane_catalog.read().as_ref().clone();
    let before_limits = queue.queue_limits();

    let mut forged_metadata = BTreeMap::new();
    forged_metadata.insert(AUTOSCALE_META_MANAGED.to_owned(), "true".to_owned());
    forged_metadata.insert(AUTOSCALE_META_CREATED_HEIGHT.to_owned(), "2".to_owned());
    forged_metadata.insert("scheduler.teu_capacity".to_string(), "1".to_string());
    let plan = LaneLifecyclePlan {
        additions: vec![LaneConfig {
            id: LaneId::new(1),
            alias: "forged-elastic".to_string(),
            metadata: forged_metadata,
            ..LaneConfig::default()
        }],
        retire: Vec::new(),
    };

    let err = queue
        .apply_lane_lifecycle(&mut state, &plan)
        .expect_err("reserved autoscale metadata must reject before queue reconfiguration");
    assert!(matches!(
        err,
        LaneLifecycleError::ReservedAutoscaleManagedLane(id) if id == LaneId::new(1)
    ));
    assert_eq!(
        state.nexus_snapshot().lane_catalog,
        before_state_catalog,
        "rejected lifecycle plan must not mutate the committed catalog"
    );
    assert_eq!(
        queue.lane_catalog.read().as_ref(),
        &before_queue_catalog,
        "rejected lifecycle plan must not refresh queue catalogs"
    );
    assert_eq!(
        queue.queue_limits(),
        before_limits,
        "forged scheduler metadata from a rejected plan must not enter queue limits"
    );
    assert_eq!(
        queue.queue_limits().for_lane(LaneId::new(1)),
        before_limits.fallback,
        "rejected lane-specific TEU capacity must keep falling back"
    );
}

#[test]
fn apply_lane_lifecycle_repair_retire_clears_queue_limits() {
    let retired_lane = LaneId::new(1);
    let stale_teu_capacity = 321;
    let mut state = state_with_future_created_autoscale_lane(7, 0);
    assert!(
        state.lane_incarnation(retired_lane).is_some(),
        "repair fixture must keep exact incarnation coverage for every catalog lane"
    );
    {
        let nexus = state.nexus.get_mut();
        let mut lanes = nexus.lane_catalog.lanes().to_vec();
        lanes
            .iter_mut()
            .find(|lane| lane.id == retired_lane)
            .expect("future-created autoscale lane exists")
            .metadata
            .insert(
                "scheduler.teu_capacity".to_string(),
                stale_teu_capacity.to_string(),
            );
        nexus.lane_catalog =
            LaneCatalog::new(nexus.lane_catalog.lane_count(), lanes).expect("lane catalog");
        nexus.lane_config = LaneGeometry::from_catalog(&nexus.lane_catalog);
    }

    let nexus = state.nexus_snapshot();
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let queue = queue_for_nexus(&nexus, &time_source);
    assert_eq!(
        queue.queue_limits().for_lane(retired_lane).teu_capacity,
        stale_teu_capacity,
        "test setup must expose the stale lane-specific TEU override"
    );
    assert!(
        queue.queue_limits().per_lane.contains_key(&retired_lane),
        "test setup must cache a lane-specific queue limit before repair"
    );

    let plan = LaneLifecyclePlan {
        additions: Vec::new(),
        retire: vec![retired_lane],
    };
    queue
        .apply_lane_lifecycle(&mut state, &plan)
        .expect("future-created autoscale lane should be explicitly repair-retirable");

    assert!(
        state
            .nexus_snapshot()
            .lane_catalog
            .lanes()
            .iter()
            .all(|lane| lane.id != retired_lane),
        "repair retire must remove the future-created autoscale lane from state"
    );
    assert!(
        queue
            .lane_catalog
            .read()
            .lanes()
            .iter()
            .all(|lane| lane.id != retired_lane),
        "repair retire must refresh queue catalogs from accepted state"
    );
    let limits = queue.queue_limits();
    assert!(
        !limits.per_lane.contains_key(&retired_lane),
        "repair retire must remove the stale lane-specific queue limit"
    );
    assert_eq!(
        limits.for_lane(retired_lane),
        limits.fallback,
        "retired lane capacity must fall back after queue reconfiguration"
    );
}

#[test]
fn reconfiguration_evicts_only_transaction_whose_lane_was_removed() {
    let NexusRoutingFixture {
        mut state,
        authority_id,
        authority_keypair,
        ..
    } = nexus_routing_fixture();
    let retired_lane = LaneId::new(1);
    let lane_catalog = LaneCatalog::new(
        nonzero!(2_u32),
        vec![
            LaneConfig::default(),
            LaneConfig {
                id: retired_lane,
                alias: "retire-me".to_string(),
                ..LaneConfig::default()
            },
        ],
    )
    .expect("lane catalog");
    let mut nexus = state.nexus_snapshot();
    nexus.enabled = true;
    nexus.lane_catalog = lane_catalog.clone();
    nexus.routing_policy.default_lane = retired_lane;
    nexus.routing_policy.default_dataspace = DataSpaceId::UNIVERSAL;
    state
        .set_nexus(nexus.clone())
        .expect("apply initial Nexus config");

    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let router: Arc<dyn LaneRouter> = static_router(retired_lane, DataSpaceId::UNIVERSAL);
    let lane_catalog = Arc::new(nexus.lane_catalog.clone());
    let dataspace_catalog = Arc::new(nexus.dataspace_catalog.clone());
    let mut queue = Queue::from_config_with_router_limits_and_catalogs(
        Config {
            transaction_time_to_live: Duration::from_secs(60),
            capacity: nonzero!(8_usize),
            capacity_per_user: nonzero!(4_usize),
            ..Config::default()
        },
        tokio::sync::broadcast::Sender::new(1),
        Arc::clone(&router),
        QueueLimits::from_nexus(&nexus),
        &lane_catalog,
        &dataspace_catalog,
        None,
    );
    queue.time_source = time_source.clone();

    let tx = accepted_tx_with(
        authority_id.clone(),
        &authority_keypair,
        &time_source,
        vec![InstructionBox::from(Log::new(
            Level::INFO,
            "retired lane pending route".into(),
        ))],
        Metadata::default(),
    );
    let tx_hash = tx.as_ref().hash();
    queue.push(tx, state.view()).expect("push");
    assert_eq!(
        queue
            .routing_decisions
            .get(&tx_hash)
            .map(|entry| entry.value().lane_id),
        Some(retired_lane)
    );
    #[cfg(feature = "telemetry")]
    {
        let info = queue.tx_teu.get(&tx_hash).expect("queued TEU metadata");
        assert_eq!(info.lane_id, retired_lane);
        assert!(info.teu > 0);
        let retired_pending = queue
            .lane_teu_pending
            .get(&retired_lane)
            .expect("retired lane TEU aggregate");
        assert_eq!(retired_pending.tx_count, 1);
        assert_eq!(retired_pending.teu, info.teu);
    }
    assert!(
        routing_ledger::get_plan(&tx_hash).is_some(),
        "queued transaction should publish its initial routing plan"
    );

    let active_catalog =
        LaneCatalog::new(nonzero!(1_u32), vec![LaneConfig::default()]).expect("lane catalog");
    *queue.lane_catalog.write() = Arc::new(active_catalog.clone());
    queue.revalidate_pending_transactions_with_state(
        &router,
        &state,
        &active_catalog,
        dataspace_catalog.as_ref(),
        false,
    );

    assert_eq!(queue.active_len(), 0);
    assert_eq!(queue.queued_len(), 0);
    assert_eq!(queue.queued_tx_count_for_user(&authority_id), 0);
    assert!(queue.txs.get(&tx_hash).is_none());
    assert!(queue.routing_decisions.get(&tx_hash).is_none());
    assert!(queue.routing_plans.get(&tx_hash).is_none());
    assert!(routing_ledger::get_plan(&tx_hash).is_none());
    assert!(!queue.accepted_work_validation_faulted());
    assert!(!queue.transaction_selection_durability_faulted());
    assert!(
        active_catalog
            .lanes()
            .iter()
            .all(|lane| lane.id != retired_lane)
    );
    queue.assert_pressure_counters_consistent_for_tests();
}

#[test]
fn proposal_queue_preserves_admitted_route_across_policy_change() {
    let NexusRoutingFixture {
        mut state,
        authority_id,
        authority_keypair,
        ..
    } = nexus_routing_fixture();
    let lane_id = LaneId::new(3);
    let dataspace_id = DataSpaceId::new(10);
    let (lane_catalog, dataspace_catalog) = Queue::test_catalogs_for_routes(&[
        (LaneId::SINGLE, DataSpaceId::UNIVERSAL),
        (lane_id, dataspace_id),
    ]);
    let mut nexus = state.nexus_snapshot();
    nexus.enabled = true;
    nexus.lane_catalog = (*lane_catalog).clone();
    nexus.dataspace_catalog = (*dataspace_catalog).clone();
    nexus.routing_policy.default_lane = lane_id;
    nexus.routing_policy.default_dataspace = dataspace_id;
    nexus.fees.base_fee = Quantity::zero();

    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let queue = Arc::new(Queue::test(
        Config {
            transaction_time_to_live: Duration::from_secs(60),
            capacity: nonzero!(8_usize),
            capacity_per_user: nonzero!(4_usize),
            ..Config::default()
        },
        &time_source,
    ));

    let tx = accepted_tx_with(
        authority_id,
        &authority_keypair,
        &time_source,
        vec![InstructionBox::from(Log::new(
            Level::INFO,
            "stale router sync".into(),
        ))],
        Metadata::default(),
    );
    let tx_hash = tx.as_ref().hash();
    queue.push(tx, state.view()).expect("push");
    assert_eq!(
        *queue
            .routing_decisions
            .get(&tx_hash)
            .expect("initial routing"),
        RoutingDecision::default()
    );

    state.set_nexus(nexus.clone()).expect("set Nexus config");
    assert!(queue.reconfigure_nexus_with_state_if_needed(&nexus, &state, None));
    assert_eq!(
        *queue
            .routing_decisions
            .get(&tx_hash)
            .expect("immutable routing"),
        RoutingDecision::default()
    );
    let admitted = queue
        .txs
        .get(&tx_hash)
        .expect("tracked transaction")
        .as_accepted()
        .clone();
    assert_eq!(
        queue
            .route_plan_with_state(&admitted, &state)
            .expect("queued plan remains active")
            .coordinator_route(),
        RoutingDecision::default()
    );
    assert!(!queue.reconfigure_nexus_with_state_if_needed(&nexus, &state, None));
    assert!(!queue.accepted_work_validation_faulted());

    let mut popped = Vec::new();
    queue.get_transactions_for_block_with_state(&state, nonzero!(1_usize), &mut popped);
    assert_eq!(popped.len(), 1);
    assert_eq!(popped[0].routing(), RoutingDecision::default());
}

#[test]
fn autoscale_scale_out_preserves_pending_default_route() {
    let PendingAutoscaleFixture {
        mut state,
        queue,
        tx_hash,
        ..
    } = pending_autoscale_fixture("autoscale shard candidate");

    let elastic = managed_autoscale_lane(LaneId::new(1), "elastic-lane-1", 2);
    let lane_catalog = LaneCatalog::new(nonzero!(2_u32), vec![LaneConfig::default(), elastic])
        .expect("autoscale lane catalog");
    {
        let nexus = state.nexus.get_mut();
        nexus.lane_catalog = lane_catalog;
        nexus.lane_config =
            iroha_config::parameters::actual::LaneConfig::from_catalog(&nexus.lane_catalog);
        nexus.autoscale.enabled = true;
        nexus.autoscale.last_transition_height = 2;
    }
    seed_committed_height_for_queue_test(&state, 2);
    let committed_nexus = state.nexus_snapshot();
    let manifest_policy_digest_before = state.lane_manifests.read().consensus_policy_digest();

    assert!(queue.reconfigure_nexus_with_state_if_needed(&committed_nexus, &state, None));
    assert_eq!(
        *queue
            .routing_decisions
            .get(&tx_hash)
            .expect("immutable decision"),
        RoutingDecision::default()
    );
    let admitted_plan = queue
        .routing_plans
        .get(&tx_hash)
        .expect("admitted plan")
        .clone();
    assert_eq!(
        admitted_plan.coordinator_route(),
        RoutingDecision::default(),
        "autoscale scale-out must preserve the exact admitted proposal routing plan"
    );
    assert_eq!(
        routing_ledger::get_plan(&tx_hash).map(|plan| plan.coordinator_route()),
        Some(RoutingDecision::default()),
        "the local routing ledger must preserve the exact admitted plan"
    );
    assert!(!queue.accepted_work_validation_faulted());
    assert_eq!(queue.lane_catalog.read().lanes().len(), 2);
    assert!(
        state.lane_manifests.read().status(LaneId::new(1)).is_some(),
        "committed queue reconfiguration must publish the same manifest registry to consensus state even when background polling is disabled"
    );
    assert_eq!(
        state.lane_manifests.read().consensus_policy_digest(),
        manifest_policy_digest_before,
        "a manifest-free autoscale catalog transition must not change the static handshake policy digest"
    );
}

#[test]
fn proposal_queue_keeps_pending_default_route_off_future_created_autoscale_lane() {
    let PendingAutoscaleFixture {
        mut state,
        queue,
        tx_hash,
        ..
    } = pending_autoscale_fixture("future autoscale shard candidate");

    let future_elastic = managed_autoscale_lane(LaneId::new(1), "elastic-lane-1", 7);
    let lane_catalog =
        LaneCatalog::new(nonzero!(2_u32), vec![LaneConfig::default(), future_elastic])
            .expect("future autoscale lane catalog");
    {
        let nexus = state.nexus.get_mut();
        nexus.lane_catalog = lane_catalog;
        nexus.lane_config =
            iroha_config::parameters::actual::LaneConfig::from_catalog(&nexus.lane_catalog);
        nexus.autoscale.enabled = true;
        nexus.autoscale.last_transition_height = 7;
    }
    seed_committed_height_for_queue_test(&state, 6);
    let committed_nexus = state.nexus_snapshot();

    assert!(queue.reconfigure_nexus_with_state_if_needed(&committed_nexus, &state, None));
    assert_eq!(
        *queue
            .routing_decisions
            .get(&tx_hash)
            .expect("immutable decision"),
        RoutingDecision::default(),
        "future-created autoscale lanes must not receive pending default-route traffic before activation"
    );
    assert_eq!(
        queue
            .routing_plans
            .get(&tx_hash)
            .expect("immutable plan")
            .coordinator_route(),
        RoutingDecision::default(),
        "reconfiguration must preserve the admitted active default route"
    );
    assert_eq!(
        routing_ledger::get_plan(&tx_hash).map(|plan| plan.coordinator_route()),
        Some(RoutingDecision::default()),
        "local routing ledger must not advertise the future-created elastic lane"
    );
}

#[test]
fn forced_scale_in_evicts_retired_lane_work_without_global_fault() {
    let NexusRoutingFixture {
        mut state,
        authority_id,
        authority_keypair,
        ..
    } = nexus_routing_fixture();
    let initial_lane_1 = managed_autoscale_lane(LaneId::new(1), "elastic-lane-1", 2);
    let initial_lane_2 = managed_autoscale_lane(LaneId::new(2), "elastic-lane-2", 3);
    let initial_catalog = LaneCatalog::new(
        nonzero!(3_u32),
        vec![
            LaneConfig::default(),
            initial_lane_1.clone(),
            initial_lane_2.clone(),
        ],
    )
    .expect("initial autoscale lane catalog");
    {
        let nexus = state.nexus.get_mut();
        nexus.enabled = true;
        nexus.fees.base_fee = Quantity::zero();
        nexus.lane_catalog = initial_catalog;
        nexus.lane_config =
            iroha_config::parameters::actual::LaneConfig::from_catalog(&nexus.lane_catalog);
        nexus.autoscale.enabled = true;
        nexus.autoscale.min_lanes = nonzero!(1_u32);
        nexus.autoscale.max_lanes = nonzero!(8_u32);
        nexus.autoscale.last_transition_height = 3;
    }
    seed_committed_height_for_queue_test(&state, 3);
    let initial_nexus = state.nexus_snapshot();

    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let queue = Queue::test(
        Config {
            transaction_time_to_live: Duration::from_secs(60),
            capacity: nonzero!(16_usize),
            capacity_per_user: nonzero!(16_usize),
            ..Config::default()
        },
        &time_source,
    );
    assert!(queue.reconfigure_nexus_with_state_if_needed(&initial_nexus, &state, None));

    let tx = (0_u32..512)
        .map(|idx| {
            accepted_tx_with(
                authority_id.clone(),
                &authority_keypair,
                &time_source,
                vec![InstructionBox::from(Log::new(
                    Level::INFO,
                    format!("autoscale scale-in survivor {idx}").into(),
                ))],
                Metadata::default(),
            )
        })
        .find(|tx| {
            queue
                .route_with_state(tx, &state)
                .is_ok_and(|routing| routing.lane_id == LaneId::new(1))
        })
        .expect("fixture should find a transaction hashing to the lane that will retire");
    let tx_hash = tx.as_ref().hash();
    queue.push(tx, state.view()).expect("push pending tx");
    assert_eq!(
        *queue
            .routing_decisions
            .get(&tx_hash)
            .expect("initial routing"),
        RoutingDecision::new(LaneId::new(1), DataSpaceId::UNIVERSAL)
    );

    let survivor_catalog = LaneCatalog::new(
        nonzero!(3_u32),
        vec![LaneConfig::default(), initial_lane_2.clone()],
    )
    .expect("scale-in autoscale lane catalog");
    {
        let nexus = state.nexus.get_mut();
        nexus.lane_catalog = survivor_catalog;
        nexus.lane_config =
            iroha_config::parameters::actual::LaneConfig::from_catalog(&nexus.lane_catalog);
        nexus.autoscale.last_transition_height = 4;
    }
    let committed_nexus = state.nexus_snapshot();

    assert!(queue.reconfigure_nexus_with_state_if_needed(&committed_nexus, &state, None));
    assert_eq!(queue.active_len(), 0);
    assert_eq!(queue.queued_len(), 0);
    assert!(queue.routing_decisions.get(&tx_hash).is_none());
    assert!(queue.routing_plans.get(&tx_hash).is_none());
    assert!(routing_ledger::get_plan(&tx_hash).is_none());
    assert!(!queue.accepted_work_validation_faulted());
    assert!(!queue.transaction_selection_durability_faulted());
    assert!(
        queue
            .lane_catalog
            .read()
            .lanes()
            .iter()
            .all(|lane| lane.id != LaneId::new(1))
    );
}

impl LaneRouter for StaticRouter {
    fn route(&self, _tx: &dyn TransactionRoutingView) -> RoutingDecision {
        RoutingDecision::new(self.lane, self.dataspace)
    }
}

struct MutableRouter {
    decision: Arc<parking_lot::RwLock<Result<RoutingDecision, RoutingResolveError>>>,
}

impl MutableRouter {
    fn new(decision: RoutingDecision) -> Self {
        Self {
            decision: Arc::new(parking_lot::RwLock::new(Ok(decision))),
        }
    }

    fn set(&self, decision: RoutingDecision) {
        *self.decision.write() = Ok(decision);
    }

    fn set_error(&self, err: RoutingResolveError) {
        *self.decision.write() = Err(err);
    }

    fn current(&self) -> Result<RoutingDecision, RoutingResolveError> {
        self.decision.read().clone()
    }
}

impl LaneRouter for MutableRouter {
    fn route(&self, _tx: &dyn TransactionRoutingView) -> RoutingDecision {
        self.current()
            .expect("mutable test router should have a route")
    }

    fn try_route(
        &self,
        _tx: &dyn TransactionRoutingView,
    ) -> Result<RoutingDecision, RoutingResolveError> {
        self.current()
    }

    fn route_with_view(
        &self,
        tx: &dyn TransactionRoutingView,
        _state_view: &StateView<'_>,
    ) -> RoutingDecision {
        self.route(tx)
    }

    fn try_route_with_view(
        &self,
        _tx: &dyn TransactionRoutingView,
        _state_view: &StateView<'_>,
    ) -> Result<RoutingDecision, RoutingResolveError> {
        self.current()
    }

    fn route_without_state(&self, tx: &dyn TransactionRoutingView) -> Option<RoutingDecision> {
        Some(self.route(tx))
    }

    fn try_route_without_state(
        &self,
        _tx: &dyn TransactionRoutingView,
    ) -> Result<Option<RoutingDecision>, RoutingResolveError> {
        self.current().map(Some)
    }

    fn try_route_plan(
        &self,
        _tx: &dyn TransactionRoutingView,
    ) -> Result<RoutingPlan, RoutingResolveError> {
        self.current().map(RoutingPlan::single)
    }

    fn try_route_plan_with_view(
        &self,
        _tx: &dyn TransactionRoutingView,
        _state_view: &StateView<'_>,
    ) -> Result<RoutingPlan, RoutingResolveError> {
        self.current().map(RoutingPlan::single)
    }

    fn try_route_plan_with_state(
        &self,
        _tx: &dyn TransactionRoutingView,
        _state: &State,
    ) -> Result<RoutingPlan, RoutingResolveError> {
        self.current().map(RoutingPlan::single)
    }

    fn try_route_plan_without_state(
        &self,
        _tx: &dyn TransactionRoutingView,
    ) -> Result<Option<RoutingPlan>, RoutingResolveError> {
        self.current().map(|route| Some(RoutingPlan::single(route)))
    }
}

#[tokio::test]
async fn governance_manifest_allows_ordinary_transactions_from_non_validator_authorities() {
    let fixture = shared_queue_test_state();
    let state = fixture.state;
    #[cfg(feature = "telemetry")]
    let metrics = fixture.metrics;
    let time_source = TimeSource::new_system();

    let queue = Arc::new(Queue::test(config_factory(), &time_source));

    let (validator_id, validator_keypair) = gen_account_in("wonderland");
    let (other_id, other_keypair) = gen_account_in("wonderland");
    let rules = GovernanceRules {
        validators: vec![validator_id.clone()],
        ..GovernanceRules::default()
    };
    install_governed_manifest(&queue, "default", rules);

    let validator_tx = accepted_tx_by(validator_id.clone(), &validator_keypair, &time_source);
    queue
        .push(validator_tx, state.view())
        .expect("validator should be admitted");

    let other_tx = accepted_tx_by(other_id.clone(), &other_keypair, &time_source);
    queue
        .push(other_tx, state.view())
        .expect("ordinary governed-lane transactions must not require end users to be validators");
    #[cfg(feature = "telemetry")]
    assert_governance_manifest_admission_total(&metrics, "allowed", 2);
}

#[tokio::test]
async fn non_governed_manifest_validators_do_not_gate_admission() {
    let state = shared_queue_test_state().state;
    let time_source = TimeSource::new_system();

    let queue = Arc::new(Queue::test(config_factory(), &time_source));

    let (validator_id, _validator_keypair) = gen_account_in("wonderland");
    let (other_id, other_keypair) = gen_account_in("wonderland");
    let rules = GovernanceRules {
        validators: vec![validator_id],
        ..GovernanceRules::default()
    };
    let status = full_replica_manifest_status("default", None, "/tmp/manifest.json", rules);
    let manifests = single_lane_manifest_registry(status);
    queue.install_lane_manifests(&manifests);

    let other_tx = accepted_tx_by(other_id.clone(), &other_keypair, &time_source);
    queue
        .push(other_tx, state.view())
        .expect("non-governed manifest should not gate transaction authority");
}

#[test]
fn manifest_hot_reload_rejects_semantic_drift_atomically() {
    fn registry(path: &str, validator: AccountId, quorum: u32) -> LaneManifestRegistryHandle {
        let rules = GovernanceRules {
            validators: vec![validator],
            quorum: Some(quorum),
            ..GovernanceRules::default()
        };
        let status = full_replica_manifest_status("default", Some("parliament"), path, rules);
        Arc::new(LaneManifestRegistry::from_statuses(BTreeMap::from([(
            LaneId::SINGLE,
            status,
        )])))
    }

    let (_time_handle, _time_source, queue) = shared_queue_fixture(Duration::default());
    let (alice, _) = gen_account_in("wonderland");
    let (bob, _) = gen_account_in("wonderland");
    let baseline = registry("/srv/default.manifest.json", alice.clone(), 1);
    queue.install_lane_manifests(&baseline);
    let baseline_digest = baseline.consensus_policy_digest();

    let drift = registry("/srv/default.manifest.json", bob, 2);
    assert!(!queue.install_lane_manifests_if_consensus_compatible(&drift));
    let retained = queue.lane_manifests.read().clone();
    assert!(Arc::ptr_eq(&retained, &baseline));
    assert_eq!(retained.consensus_policy_digest(), baseline_digest);

    let relocated = registry("/relocated/default.manifest.json", alice, 1);
    assert!(queue.install_lane_manifests_if_consensus_compatible(&relocated));
    let installed = queue.lane_manifests.read().clone();
    assert!(Arc::ptr_eq(&installed, &relocated));
    assert_eq!(installed.consensus_policy_digest(), baseline_digest);
}

#[test]
fn nexus_reconfigure_rebinds_frozen_manifests_without_reading_drifted_files() {
    let dir = tempdir().expect("manifest directory");
    let manifest_path = dir.path().join("future.manifest.json");
    fs::write(
        &manifest_path,
        r#"{"lane":"future","governance":"parliament","version":1}"#,
    )
    .expect("write future manifest");
    let registry_cfg = LaneRegistry {
        manifest_directory: Some(dir.path().to_path_buf()),
        ..LaneRegistry::default()
    };
    let mut governance = GovernanceCatalog::default();
    governance.modules.insert(
        "parliament".to_owned(),
        iroha_config::parameters::actual::GovernanceModule::default(),
    );
    let frozen = Arc::new(LaneManifestRegistry::from_config(
        &LaneCatalog::default(),
        &governance,
        &registry_cfg,
    ));
    let frozen_digest = frozen.consensus_policy_digest();

    let (_time_handle, _time_source, queue) = queue_fixture(Duration::default());
    let state = State::new_for_testing(
        World::default(),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    );
    queue.install_lane_manifests_with_state(&frozen, &state);
    fs::write(&manifest_path, b"{drifted-after-startup")
        .expect("replace manifest after frozen load");

    let expanded = LaneCatalog::new(
        nonzero!(2_u32),
        vec![
            LaneConfig::default(),
            LaneConfig {
                id: LaneId::new(1),
                alias: "future".to_owned(),
                governance: Some("parliament".to_owned()),
                ..LaneConfig::default()
            },
        ],
    )
    .expect("expanded catalog");
    let mut nexus = state.nexus_snapshot();
    nexus.enabled = true;
    nexus.governance = governance;
    nexus.registry = registry_cfg;
    nexus.lane_catalog = expanded.clone();
    nexus.lane_config = iroha_config::parameters::actual::LaneConfig::from_catalog(&expanded);

    queue.reconfigure_nexus_with_state(&nexus, &state, None);
    let installed = queue.lane_manifests.read().clone();
    assert_eq!(installed.consensus_policy_digest(), frozen_digest);
    assert!(installed.ensure_lane_ready(LaneId::new(1)).is_ok());
    assert_eq!(
        installed
            .lane_rules(LaneId::new(1))
            .expect("frozen future rules")
            .version,
        1
    );
}
