#[test]
fn contains_pending_hash_ignores_committed_entries() {
    let state = test_state();
    let (_time_handle, time_source, queue) = queue_fixture(Duration::default());
    let tx = accepted_tx_by_someone(&time_source);
    let hash = tx.as_ref().hash();
    queue.push(tx, state.view()).expect("push tx");
    assert!(queue.contains_pending_hash(hash, &state));

    {
        let mut transactions = state.transactions.block();
        transactions.insert_block_with_single_tx(hash, nonzero!(1_usize));
        transactions
            .commit()
            .expect("transactions block should commit");
    }

    assert!(!queue.contains_pending_hash(hash, &state));
}

#[test]
fn gossip_batch_with_state_removes_committed_entries() {
    let state = test_state();
    let (_time_handle, time_source, queue) = queue_fixture(Duration::default());
    let tx = accepted_tx_by_someone(&time_source);
    let hash = tx.as_ref().hash();
    queue.push(tx, state.view()).expect("push tx");
    {
        let mut transactions = state.transactions.block();
        transactions.insert_block_with_single_tx(hash, nonzero!(1_usize));
        transactions
            .commit()
            .expect("transactions block should commit");
    }

    let batch = queue.gossip_batch_with_state(1, &state);
    assert!(
        batch.is_empty(),
        "committed transaction must not be selected for gossip"
    );
    assert_eq!(queue.active_len(), 0);
    assert_eq!(queue.queued_len(), 0);
    assert!(!queue.current_backpressure().is_saturated());
}

#[tokio::test]
async fn push_rejects_without_governance_manifest() {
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
    let state = State::new(world_with_test_domains(), kura, query_handle);
    let (_time_handle, time_source, queue) = shared_queue_fixture(Duration::default());
    let mut statuses = BTreeMap::new();
    statuses.insert(
        LaneId::SINGLE,
        LaneManifestStatus {
            lane: LaneId::SINGLE,
            alias: "default".to_string(),
            dataspace: DataSpaceId::UNIVERSAL,
            visibility: LaneVisibility::Public,
            storage: LaneStorageProfile::FullReplica,
            governance: Some("parliament".to_string()),
            manifest_path: None,
            governance_rules: None,
            privacy_commitments: Vec::new(),
        },
    );
    let manifests = Arc::new(LaneManifestRegistry::from_statuses(statuses));
    queue.install_lane_manifests(&manifests);

    let result = queue.push(accepted_tx_by_someone(&time_source), state.view());
    assert!(matches!(
        result,
        Err(Failure {
            err: Error::Governance(_),
            ..
        })
    ));
    #[cfg(feature = "telemetry")]
    assert_governance_manifest_admission_total(&metrics, "missing_manifest", 1);
}

#[tokio::test]
async fn uaid_without_dataspace_binding_is_rejected() {
    let uaid = UniversalAccountId::from_hash(Hash::new(b"uaid::missing-binding"));
    let dataspace = DataSpaceId::new(7);
    let (world, account_id, key_pair) = world_with_uaid_account(uaid, dataspace, false);
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let UaidQueueFixture { state, queue } =
        uaid_queue_fixture(world, dataspace, "uaid-enforcement", &time_source);

    let result = queue.push(
        accepted_tx_by(account_id.clone(), &key_pair, &time_source),
        state.view(),
    );
    assert_missing_uaid_dataspace_binding(result);
}

#[tokio::test]
async fn space_directory_manifest_publish_bypasses_uaid_binding_admission() {
    let uaid = UniversalAccountId::from_hash(Hash::new(b"uaid::manifest-publish"));
    let manifest_dataspace = DataSpaceId::new(10);
    let (world, account_id, key_pair) = world_with_uaid_account(uaid, manifest_dataspace, false);
    let kura = Kura::blank_kura_for_testing();
    let query_handle = LiveQueryStore::start_test();
    let state = Arc::new(State::new(world, kura, query_handle));
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());

    let queue = Queue::test_with_router(
        config_factory(),
        &time_source,
        static_router(LaneId::SINGLE, DataSpaceId::UNIVERSAL),
    );
    let manifest = AssetPermissionManifest {
        version: ManifestVersion::default(),
        uaid,
        dataspace: manifest_dataspace,
        issued_ms: 1,
        activation_epoch: 0,
        expiry_epoch: None,
        entries: Vec::new(),
    };
    let tx = accepted_tx_with(
        account_id,
        &key_pair,
        &time_source,
        vec![
            iroha_data_model::isi::space_directory::PublishSpaceDirectoryManifest { manifest }
                .into(),
        ],
        Metadata::default(),
    );

    queue
        .push(tx, state.view())
        .expect("manifest publication creates the UAID dataspace binding");
}

#[tokio::test]
async fn uaid_binding_allows_lane_identity_extraction() {
    let dataspace = DataSpaceId::new(11);
    let uaid = UniversalAccountId::from_hash(Hash::new(b"uaid::bound"));
    let (world, account_id, key_pair) = world_with_uaid_account(uaid, dataspace, true);
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let UaidQueueFixture { state, queue } =
        uaid_queue_fixture(world, dataspace, "uaid-binding", &time_source);

    queue
        .push(
            accepted_tx_by(account_id.clone(), &key_pair, &time_source),
            state.view(),
        )
        .expect("UAID with active dataspace binding should be admitted");
}

#[tokio::test]
async fn uaid_routing_rejects_foreign_dataspace_without_binding() {
    let bound = DataSpaceId::new(42);
    let uaid = UniversalAccountId::from_hash(Hash::new(b"uaid::rebind"));
    let (world, account_id, key_pair) = world_with_uaid_account(uaid, bound, true);
    let kura = Kura::blank_kura_for_testing();
    let query_handle = LiveQueryStore::start_test();
    let state = Arc::new(State::new(world, kura, query_handle));
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());

    let target = DataSpaceId::UNIVERSAL;
    let queue = Queue::test_with_router(
        config_factory(),
        &time_source,
        static_router(LaneId::SINGLE, target),
    );

    let result = queue.push(
        accepted_tx_by(account_id.clone(), &key_pair, &time_source),
        state.view(),
    );
    assert_missing_uaid_dataspace_binding(result);
}

#[tokio::test]
async fn uaid_binding_allows_matching_dataspace() {
    let dataspace = DataSpaceId::new(24);
    let uaid = UniversalAccountId::from_hash(Hash::new(b"uaid::aligned"));
    let (world, account_id, key_pair) = world_with_uaid_account(uaid, dataspace, true);
    let kura = Kura::blank_kura_for_testing();
    let query_handle = LiveQueryStore::start_test();
    let mut state = State::new(world, kura, query_handle);
    install_test_nexus_routes(&mut state, &[(LaneId::SINGLE, dataspace)]);
    let state = Arc::new(state);
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());

    let queue = Queue::test_with_router_for_routes(
        config_factory(),
        &time_source,
        static_router(LaneId::SINGLE, dataspace),
        &[(LaneId::SINGLE, dataspace)],
    );

    queue
        .push(
            accepted_tx_by(account_id.clone(), &key_pair, &time_source),
            state.view(),
        )
        .expect("UAID bound to dataspace should be admitted");
}

#[tokio::test]
async fn uaid_with_inactive_target_dataspace_manifest_is_rejected() {
    let dataspace = DataSpaceId::new(24);
    let uaid = UniversalAccountId::from_hash(Hash::new(b"uaid::inactive-manifest"));
    let (mut world, account_id, key_pair) = world_with_uaid_account(uaid, dataspace, true);
    let mut set = world
        .space_directory_manifests
        .view()
        .get(&uaid)
        .cloned()
        .expect("manifest set must exist");
    let record = set
        .get(&dataspace)
        .cloned()
        .expect("manifest record must exist");
    let mut inactive = record;
    inactive.lifecycle.mark_expired(2);
    set.upsert(inactive);
    world.space_directory_manifests.insert(uaid, set);

    let kura = Kura::blank_kura_for_testing();
    let query_handle = LiveQueryStore::start_test();
    let mut state = State::new(world, kura, query_handle);
    install_test_nexus_routes(&mut state, &[(LaneId::SINGLE, dataspace)]);
    let state = Arc::new(state);
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());

    let queue = Queue::test_with_router_for_routes(
        config_factory(),
        &time_source,
        static_router(LaneId::SINGLE, dataspace),
        &[(LaneId::SINGLE, dataspace)],
    );

    let result = queue.push(
        accepted_tx_by(account_id.clone(), &key_pair, &time_source),
        state.view(),
    );

    match result {
        Err(Failure {
            err: Error::LaneComplianceDenied { .. },
            ..
        }) => {}
        other => panic!("expected inactive manifest rejection, got {other:?}"),
    }
}

fn minimal_contract_bytes() -> (iroha_crypto::Hash, Vec<u8>) {
    let mut program = ivm::ProgramMetadata {
        version_major: 1,
        version_minor: 0,
        mode: 0,
        vector_length: 0,
        max_cycles: 1,
        abi_version: 1,
    }
    .encode();
    program.extend_from_slice(&ivm::encoding::wide::encode_halt().to_le_bytes());
    ProgramMetadata::parse(&program).expect("parse minimal program");
    let code_hash = ivm::contract_code_hash(&program);
    (code_hash, program)
}

fn sample_unregister_instruction() -> InstructionBox {
    let domain_name = unique_test_domain_name("dummy");
    InstructionBox::from(Unregister::domain(
        DomainId::try_new(&domain_name, "universal").unwrap(),
    ))
}

const RUNTIME_UPGRADE_ALLOWED_ID: &str = "upgrade-q1";

fn sample_runtime_upgrade_manifest_bytes() -> Vec<u8> {
    RuntimeUpgradeManifest {
        name: "upgrade.v1.test".to_string(),
        description: "test upgrade for runtime hook enforcement (v1)".to_string(),
        abi_version: 1,
        abi_hash: ivm::syscalls::compute_abi_hash(ivm::SyscallPolicy::AbiV1),
        added_syscalls: vec![],
        added_pointer_types: vec![],
        start_height: 42,
        end_height: 84,
        sbom_digests: Vec::new(),
        slsa_attestation: Vec::new(),
        provenance: Vec::new(),
    }
    .canonical_bytes()
}

fn runtime_upgrade_instruction() -> InstructionBox {
    InstructionBox::from(ProposeRuntimeUpgrade {
        manifest_bytes: sample_runtime_upgrade_manifest_bytes(),
    })
}

fn accepted_tx_by(
    account_id: AccountId,
    key_pair: &KeyPair,
    time_source: &TimeSource,
) -> AcceptedTransaction<'static> {
    let instructions = vec![sample_unregister_instruction()];
    accepted_tx_with(
        account_id,
        key_pair,
        time_source,
        instructions,
        Metadata::default(),
    )
}

fn accepted_tx_with(
    account_id: AccountId,
    key_pair: &KeyPair,
    time_source: &TimeSource,
    instructions: Vec<InstructionBox>,
    metadata: Metadata,
) -> AcceptedTransaction<'static> {
    accepted_tx_with_attachments(
        account_id,
        key_pair,
        time_source,
        instructions,
        metadata,
        None,
    )
}

fn accepted_tx_with_attachments(
    account_id: AccountId,
    key_pair: &KeyPair,
    time_source: &TimeSource,
    instructions: Vec<InstructionBox>,
    metadata: Metadata,
    attachments: Option<ProofAttachmentList>,
) -> AcceptedTransaction<'static> {
    let chain_id = ChainId::from("00000000-0000-0000-0000-000000000000");
    let mut builder = TransactionBuilder::new_with_time_source(
        chain_id.clone(),
        account_id,
        time_source,
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions(instructions)
    .with_metadata(metadata);
    if let Some(att) = attachments {
        builder = builder.with_attachments(att);
    }
    let tx = builder.sign(key_pair.private_key());
    let tx_limits = queue_test_transaction_limits();
    let crypto_cfg = iroha_config::parameters::actual::Crypto::default();
    AcceptedTransaction::accept_with_time_source(
        tx,
        &chain_id,
        Duration::from_millis(10),
        tx_limits,
        &crypto_cfg,
        time_source,
    )
    .expect("Failed to accept Transaction.")
}

#[cfg(feature = "telemetry")]
fn accepted_ivm_tx_by(
    account_id: AccountId,
    key_pair: &KeyPair,
    time_source: &TimeSource,
    max_cycles: u64,
) -> AcceptedTransaction<'static> {
    let chain_id = ChainId::from("00000000-0000-0000-0000-000000000000");
    let program = minimal_ivm_program_with_max_cycles(1, max_cycles);
    let gas_limit = crate::smartcontracts::ivm::gas_limit_for_cycles(
        std::num::NonZeroU64::new(max_cycles)
            .expect("queue IVM fixture requires a positive cycle limit"),
    );
    let tx = TransactionBuilder::new_with_time_source(
        chain_id.clone(),
        account_id,
        time_source,
        iroha_data_model::transaction::FeePaymentIntent::authority(
            Vec::new(),
            std::num::NonZeroU64::new(gas_limit),
        ),
    )
    .with_executable(Executable::Ivm(IvmBytecode::from_compiled(program)))
    .sign(key_pair.private_key());
    let tx_limits = queue_test_transaction_limits();
    let crypto_cfg = iroha_config::parameters::actual::Crypto::default();
    AcceptedTransaction::accept_with_time_source(
        tx,
        &chain_id,
        Duration::from_millis(10),
        tx_limits,
        &crypto_cfg,
        time_source,
    )
    .expect("Failed to accept IVM transaction.")
}

#[cfg(feature = "telemetry")]
fn minimal_ivm_program_with_max_cycles(abi_version: u8, max_cycles: u64) -> Vec<u8> {
    let mut program = ProgramMetadata {
        version_major: 1,
        version_minor: 0,
        mode: 0,
        vector_length: 0,
        max_cycles,
        abi_version,
    }
    .encode();
    program.extend_from_slice(&ivm::encoding::wide::encode_halt().to_le_bytes());
    ProgramMetadata::parse(&program).expect("parse minimal IVM program");
    program
}

/// Build a minimal world with a single domain and account for tests.
pub fn world_with_test_domains() -> World {
    let domain_id: DomainId = DomainId::try_new("wonderland", "universal").expect("Valid");
    let (account_id, _account_keypair) = gen_account_in("wonderland");
    let domain = Domain::new(domain_id.clone()).build(&account_id);
    let account = Account::new(account_id.clone()).build(&account_id);
    World::with([domain], [account], [])
}

fn register_test_authority(state: &mut State, authority: &AccountId) {
    state.world.accounts.insert(
        authority.clone(),
        AccountValue::new(AccountDetails::default()),
    );
}

struct NexusRoutingFixture {
    state: State,
    authority_id: AccountId,
    authority_keypair: KeyPair,
}

fn nexus_routing_fixture() -> NexusRoutingFixture {
    let (authority_id, authority_keypair) = gen_account_in("wonderland");
    let domain_id = DomainId::try_new("wonderland", "universal").expect("domain id");
    let domain = Domain::new(domain_id).build(&authority_id);
    let authority = Account::new(authority_id.clone()).build(&authority_id);
    let state = State::new(
        World::with([domain], [authority], []),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    );
    NexusRoutingFixture {
        state,
        authority_id,
        authority_keypair,
    }
}

#[test]
fn gossip_batch_returns_routing_metadata() {
    let state = shared_test_state();
    let (_time_handle, time_source, queue) = queue_fixture(Duration::default());

    let tx = accepted_tx_by_someone(&time_source);
    let hash = tx.as_ref().hash();
    queue
        .push(tx, state.view())
        .expect("enqueue accepted transaction");

    let batch = queue.gossip_batch(1, &state.view());
    assert_eq!(batch.len(), 1);
    let entry = &batch[0];
    assert_eq!(entry.tx.as_ref().hash(), hash);
    let expected_payload =
        ncore::to_bytes(entry.tx.entrypoint()).expect("encode transaction entrypoint");
    assert_eq!(entry.payload.as_slice(), expected_payload.as_slice());
    assert_eq!(entry.routing.lane_id, LaneId::SINGLE);
    assert_eq!(entry.routing.dataspace_id, DataSpaceId::UNIVERSAL);
}

#[test]
fn gossip_batch_preserves_admitted_routing_across_policy_change() {
    let mut state = test_state();
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let refreshed = RoutingDecision::new(LaneId::new(3), DataSpaceId::UNIVERSAL);
    let (fresh_lanes, fresh_dataspaces) = Queue::test_catalogs_for_routes(&[
        (LaneId::SINGLE, DataSpaceId::UNIVERSAL),
        (refreshed.lane_id, refreshed.dataspace_id),
    ]);
    let queue = Queue::test(config_factory(), &time_source);

    let (account_id, key_pair) = gen_account_in("wonderland");
    let tx = accepted_tx_with(
        account_id,
        &key_pair,
        &time_source,
        vec![InstructionBox::from(Log::new(
            Level::INFO,
            "fresh gossip route".into(),
        ))],
        Metadata::default(),
    );
    let hash = tx.as_ref().hash();
    queue.push(tx.clone(), state.view()).expect("push tx");
    assert_eq!(
        queue
            .routing_decisions
            .get(&hash)
            .map(|entry| *entry.value()),
        Some(RoutingDecision::default())
    );

    let mut nexus = state.nexus_snapshot();
    nexus.enabled = true;
    nexus.lane_catalog = (*fresh_lanes).clone();
    nexus.dataspace_catalog = (*fresh_dataspaces).clone();
    zero_nexus_fees(&mut nexus);
    nexus.routing_policy.default_lane = refreshed.lane_id;
    nexus.routing_policy.default_dataspace = refreshed.dataspace_id;
    state.set_nexus(nexus).expect("apply fresh Nexus state");

    let immutable_route = queue
        .route_plan_with_state(&tx, &state)
        .map(|plan| plan.coordinator_route())
        .expect("admitted route should remain active");
    assert_eq!(immutable_route, RoutingDecision::default());

    let batch = queue.gossip_batch_with_state(1, &state);

    assert_eq!(batch.len(), 1);
    assert_eq!(batch[0].routing, RoutingDecision::default());
    assert_eq!(
        queue
            .routing_decisions
            .get(&hash)
            .map(|entry| *entry.value()),
        Some(RoutingDecision::default())
    );
    assert_eq!(
        crate::queue::routing_ledger::get(&hash),
        Some(RoutingDecision::default())
    );
    assert!(!queue.accepted_work_validation_faulted());
    let _ = crate::queue::routing_ledger::take(&hash);
}

#[test]
fn gossip_batch_fails_closed_on_corrupt_native_amx_plan_index() {
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let CorruptNativeAmxQueueFixture {
        participant: fixture,
        queue,
        hash,
    } = corrupt_native_amx_queue_fixture(&time_source);

    let batch = queue.gossip_batch_with_state(1, &fixture.state);

    assert!(batch.is_empty());
    assert!(queue.accepted_work_validation_faulted());
    assert_eq!(queue.active_len(), 1);
    assert_eq!(queue.queued_len(), 1);
    assert_eq!(
        queue.routing_plans.get(&hash).map(|entry| entry.clone()),
        Some(fixture.stale_plan.clone())
    );
    assert_eq!(
        crate::queue::routing_ledger::get_plan(&hash),
        Some(fixture.stale_plan)
    );
    let _ = crate::queue::routing_ledger::take_plan(&hash);
    let _ = crate::queue::routing_ledger::take(&hash);
}

#[test]
fn route_for_gossip_with_state_uses_router_decision() {
    let state = shared_test_state();
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());

    let expected_lane = LaneId::SINGLE;
    let expected_dataspace = DataSpaceId::UNIVERSAL;
    let queue = Queue::test_with_router(
        config_factory(),
        &time_source,
        static_router(expected_lane, expected_dataspace),
    );

    let tx = accepted_tx_by_someone(&time_source);
    let routing = queue
        .route_plan_for_gossip_with_state(&tx, state.as_ref())
        .map(|plan| plan.coordinator_route())
        .expect("route should resolve with configured catalogs");

    assert_eq!(routing.lane_id, expected_lane);
    assert_eq!(routing.dataspace_id, expected_dataspace);
}

#[test]
fn route_for_gossip_with_state_prefers_no_state_router_path() {
    struct PanicOnViewRouter {
        lane: LaneId,
        dataspace: DataSpaceId,
    }

    impl LaneRouter for PanicOnViewRouter {
        fn route(&self, _tx: &dyn TransactionRoutingView) -> RoutingDecision {
            panic!("route() should not be called when route_without_state is available");
        }

        fn route_without_state(&self, _tx: &dyn TransactionRoutingView) -> Option<RoutingDecision> {
            Some(RoutingDecision::new(self.lane, self.dataspace))
        }
    }

    let state = shared_test_state();
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());

    let expected_lane = LaneId::SINGLE;
    let expected_dataspace = DataSpaceId::UNIVERSAL;
    let queue = Queue::test_with_router(
        config_factory(),
        &time_source,
        Arc::new(PanicOnViewRouter {
            lane: expected_lane,
            dataspace: expected_dataspace,
        }),
    );

    let tx = accepted_tx_by_someone(&time_source);
    let routing = queue
        .route_plan_for_gossip_with_state(&tx, state.as_ref())
        .map(|plan| plan.coordinator_route())
        .expect("route should resolve with configured catalogs");

    assert_eq!(routing.lane_id, expected_lane);
    assert_eq!(routing.dataspace_id, expected_dataspace);
}

#[test]
fn state_backed_queue_routes_reject_state_free_future_created_autoscale_hint() {
    let state = state_with_future_created_autoscale_lane(7, 6);
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let queue = queue_with_state_free_future_created_router(&state, &time_source);
    let tx = accepted_tx_by_someone(&time_source);
    let hash = tx.hash();

    let route_err = queue
        .route_plan_with_state(&tx, &state)
        .expect_err("state-backed route must reject future-created state-free hint");
    assert_eq!(route_err.as_label(), "inactive_lane");
    assert!(matches!(
        route_err,
        RoutingResolveError::InactiveLane {
            lane_id,
            dataspace_id,
        } if lane_id == LaneId::new(1) && dataspace_id == DataSpaceId::UNIVERSAL
    ));

    let gossip_err = queue
        .route_plan_for_gossip_with_state(&tx, &state)
        .expect_err("state-backed gossip route must reject future-created state-free hint");
    assert_eq!(gossip_err.as_label(), "inactive_lane");
    assert!(matches!(
        gossip_err,
        RoutingResolveError::InactiveLane {
            lane_id,
            dataspace_id,
        } if lane_id == LaneId::new(1) && dataspace_id == DataSpaceId::UNIVERSAL
    ));

    let push_err = queue
        .push_with_gossip_payload_with_state(tx, &state, None)
        .expect_err("admission must reject future-created state-free hint");
    assert!(
        matches!(
            &push_err,
            Failure {
                err: Error::UnresolvedRoute { .. },
                ..
            }
        ),
        "unexpected admission error: {push_err:?}"
    );
    if let Error::UnresolvedRoute { reason } = &push_err.err {
        assert!(
            reason.contains("not active"),
            "inactive-lane admission rejection should explain the active-height boundary: {reason}"
        );
    }
    assert!(!queue.txs.contains_key(&hash));
    assert!(queue.routing_decisions.get(&hash).is_none());
    assert!(queue.routing_plans.get(&hash).is_none());
    assert_eq!(
        routing_ledger::get_plan(&hash),
        None,
        "rejected inactive state-free route must not enter the local routing ledger"
    );
}

#[test]
fn state_backed_queue_rejects_new_ownership_at_committed_drain_close() {
    let close_height = 5;
    let lane_id = LaneId::new(1);
    let state = state_with_future_created_autoscale_lane(1, close_height);
    install_autoscale_drain_close_for_queue_test(&state, lane_id, close_height);
    let nexus = state.nexus_snapshot();
    let plan = RoutingPlan::single(RoutingDecision::new(lane_id, DataSpaceId::UNIVERSAL));

    assert_eq!(
        resolve_routing_plan_against_nexus_at_height(plan.clone(), &nexus, close_height)
            .expect("the closing lane remains valid for its exact close-height proposal"),
        plan
    );
    assert!(matches!(
        resolve_routing_plan_for_queue_admission(plan, &nexus, close_height),
        Err(RoutingResolveError::InactiveLane {
            lane_id: rejected_lane,
            dataspace_id: DataSpaceId::UNIVERSAL,
        }) if rejected_lane == lane_id
    ));

    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let queue = queue_with_state_free_future_created_router(&state, &time_source);
    let tx = accepted_tx_by_someone(&time_source);
    let hash = tx.hash();
    let failure = queue
        .push_with_lane_with_state(tx, &state)
        .expect_err("post-close ingress must not acquire ordinary queue ownership");
    assert!(matches!(failure.err, Error::UnresolvedRoute { .. }));
    assert!(!queue.txs.contains_key(&hash));
    assert!(queue.routing_plans.get(&hash).is_none());
    assert_eq!(routing_ledger::get_plan(&hash), None);
}

#[test]
fn state_backed_queue_rechecks_late_drain_publication_under_lifecycle_fence() {
    let close_height = 5;
    let lane_id = LaneId::new(1);
    let state = Arc::new(state_with_future_created_autoscale_lane(1, close_height));
    {
        let mut nexus = state.nexus.write();
        nexus.routing_policy.rules = vec![LaneRoutingRule {
            lane: lane_id,
            dataspace: Some(DataSpaceId::UNIVERSAL),
            matcher: LaneRoutingMatcher {
                account: None,
                instruction: Some("unregister::domain".to_owned()),
                description: Some("late drain lifecycle-fence fixture".to_owned()),
            },
        }];
    }
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let queue = Arc::new(queue_with_state_free_future_created_router(
        state.as_ref(),
        &time_source,
    ));
    let tx = accepted_tx_by_someone(&time_source);
    let hash = tx.hash();

    let lifecycle_guard = state.lock_lane_lifecycle_work_admission();
    let (started_sender, started_receiver) = mpsc::sync_channel(0);
    let worker_state = Arc::clone(&state);
    let worker_queue = Arc::clone(&queue);
    let worker = thread::spawn(move || {
        started_sender
            .send(())
            .expect("announce queue admission attempt");
        worker_queue.push_with_lane_with_state(tx, worker_state.as_ref())
    });
    started_receiver
        .recv()
        .expect("queue admission worker started");

    install_autoscale_drain_close_for_queue_test(state.as_ref(), lane_id, close_height);
    drop(lifecycle_guard);

    let failure = worker
        .join()
        .expect("queue admission worker")
        .expect_err("late committed drain must win before queue ownership publication");
    assert!(matches!(failure.err, Error::UnresolvedRoute { .. }));
    assert!(!queue.txs.contains_key(&hash));
    assert!(queue.routing_plans.get(&hash).is_none());
    assert_eq!(routing_ledger::get_plan(&hash), None);
}

#[test]
fn state_backed_queue_routes_reject_inactive_catalog_lane_when_nexus_forcibly_disabled() {
    let mut state = state_with_future_created_autoscale_lane(7, 6);
    // Simulate stale or corrupted persisted state. `State::set_nexus` rejects this
    // disabled multi-lane shape, but queue admission must still fail closed if it
    // ever observes one.
    state.nexus.get_mut().enabled = false;
    let nexus = state.nexus_snapshot();
    assert!(!nexus.enabled);
    assert!(nexus.uses_multilane_catalogs());
    assert_eq!(
        crate::state::nexus_active_lane_dataspace_at_height(
            LaneId::new(1),
            &nexus,
            state_height_for_routing(&state),
        ),
        None
    );

    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let queue = queue_with_state_free_future_created_router(&state, &time_source);
    let tx = accepted_tx_by_someone(&time_source);

    let route_err = queue
        .route_plan_with_state(&tx, &state)
        .expect_err("disabled Nexus must reject inactive catalog lanes");
    assert!(matches!(
        route_err,
        RoutingResolveError::InactiveLane {
            lane_id,
            dataspace_id,
        } if lane_id == LaneId::new(1) && dataspace_id == DataSpaceId::UNIVERSAL
    ));

    let gossip_err = queue
        .route_plan_for_gossip_with_state(&tx, &state)
        .expect_err("disabled Nexus gossip routing must reject inactive catalog lanes");
    assert!(matches!(
        gossip_err,
        RoutingResolveError::InactiveLane {
            lane_id,
            dataspace_id,
        } if lane_id == LaneId::new(1) && dataspace_id == DataSpaceId::UNIVERSAL
    ));
}

#[test]
fn state_backed_queue_routes_allow_disabled_nexus_legacy_default_public_lane_dynamic_dataspace() {
    let mut state = test_state();
    state.nexus.get_mut().enabled = false;
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let dynamic_dataspace = DataSpaceId::new(4_242);
    let queue = Queue::test_with_router(
        config_factory(),
        &time_source,
        static_router(LaneId::SINGLE, dynamic_dataspace),
    );
    queue.install_test_router_metadata_for_nexus(&state.nexus_snapshot());
    let tx = accepted_tx_by_someone(&time_source);
    let expected = RoutingPlan::single(RoutingDecision::new(LaneId::SINGLE, dynamic_dataspace));

    assert_eq!(
        queue
            .route_plan_with_state(&tx, &state)
            .expect("legacy default public lane route should resolve with state"),
        expected
    );
    assert_eq!(
        queue
            .route_plan_for_gossip_with_state(&tx, &state)
            .expect("legacy default public lane gossip route should resolve with state"),
        expected
    );
}

#[test]
fn legacy_default_route_rejects_every_consensus_autoscale_marker() {
    let route = RoutingDecision::new(LaneId::SINGLE, DataSpaceId::new(4_242));
    for marker in [AUTOSCALE_META_DRAIN_STATE, AUTOSCALE_META_COMMITTEE] {
        let mut nexus = Nexus::default();
        nexus.enabled = false;
        let mut lane = nexus.lane_catalog.lanes()[0].clone();
        lane.metadata
            .insert(marker.to_owned(), "malformed-but-reserved".to_owned());
        nexus.lane_catalog = LaneCatalog::new(nonzero!(1_u32), vec![lane])
            .expect("single-lane malformed-marker fixture");

        assert!(
            !route_uses_legacy_default_public_lane(route, &nexus),
            "reserved marker {marker} must disable the legacy routing exception"
        );
    }
}

#[test]
fn state_backed_queue_routes_allow_disabled_nexus_default_universal_lane() {
    let mut state = test_state();
    disable_nexus(
        &mut state,
        "apply disabled Nexus state for default route test",
    );
    let (_time_handle, time_source, queue) = queue_fixture(Duration::default());
    let (authority, key_pair) = gen_account_in("wonderland");
    let tx = accepted_tx_with(
        authority,
        &key_pair,
        &time_source,
        vec![InstructionBox::from(Log::new(
            Level::INFO,
            "disabled Nexus default universal route".into(),
        ))],
        Metadata::default(),
    );
    let expected =
        RoutingPlan::single(RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL));

    assert_eq!(
        queue
            .route_plan_with_state(&tx, &state)
            .expect("disabled Nexus should keep the default universal route admissible"),
        expected
    );
    assert_eq!(
        queue
            .route_plan_for_gossip_with_state(&tx, &state)
            .expect("disabled Nexus gossip should keep the default route admissible"),
        expected
    );
}

#[test]
fn route_for_gossip_with_state_falls_back_to_view_router_path() {
    let state = shared_test_state();
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());

    let expected_lane = LaneId::SINGLE;
    let expected_dataspace = DataSpaceId::UNIVERSAL;
    let queue = Queue::test_with_router(
        config_factory(),
        &time_source,
        Arc::new(ViewOnlyRouter {
            lane: expected_lane,
            dataspace: expected_dataspace,
        }),
    );

    let tx = accepted_tx_by_someone(&time_source);
    let routing = queue
        .route_plan_for_gossip_with_state(&tx, state.as_ref())
        .map(|plan| plan.coordinator_route())
        .expect("route should resolve with configured catalogs");

    assert_eq!(routing.lane_id, expected_lane);
    assert_eq!(routing.dataspace_id, expected_dataspace);
}

#[test]
fn route_plan_with_state_syncs_queue_router_to_fresh_default_lane() {
    let mut state = test_state();
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());

    let fresh = RoutingDecision::new(LaneId::new(3), DataSpaceId::UNIVERSAL);
    let (fresh_lanes, fresh_dataspaces) = Queue::test_catalogs_for_routes(&[
        (LaneId::SINGLE, DataSpaceId::UNIVERSAL),
        (fresh.lane_id, fresh.dataspace_id),
    ]);
    let mut nexus = state.nexus_snapshot();
    nexus.enabled = true;
    nexus.lane_catalog = (*fresh_lanes).clone();
    nexus.dataspace_catalog = (*fresh_dataspaces).clone();
    zero_nexus_fees(&mut nexus);
    nexus.routing_policy.default_lane = fresh.lane_id;
    nexus.routing_policy.default_dataspace = fresh.dataspace_id;
    state.set_nexus(nexus).expect("apply fresh Nexus state");

    let queue = Queue::test(config_factory(), &time_source);
    assert_eq!(
        queue.routing_policy.read().default_lane,
        LaneId::SINGLE,
        "queue fixture should intentionally start with stale routing policy"
    );

    let (account_id, key_pair) = gen_account_in("wonderland");
    let tx = accepted_tx_with(
        account_id,
        &key_pair,
        &time_source,
        vec![InstructionBox::from(Log::new(
            Level::INFO,
            "fresh default route".into(),
        ))],
        Metadata::default(),
    );
    let routing = queue
        .route_plan_with_state(&tx, &state)
        .map(|plan| plan.coordinator_route())
        .expect("state-aware routing should sync to the fresh default lane");
    assert_eq!(routing, fresh);
    assert_eq!(queue.routing_policy.read().default_lane, fresh.lane_id);

    let gossip_routing = queue
        .route_plan_for_gossip_with_state(&tx, &state)
        .map(|plan| plan.coordinator_route())
        .expect("gossip routing should use the synchronized default lane");
    assert_eq!(gossip_routing, fresh);
}

#[test]
fn push_in_view_syncs_queue_router_to_fresh_default_lane() {
    let mut state = test_state();
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());

    let fresh = RoutingDecision::new(LaneId::new(3), DataSpaceId::UNIVERSAL);
    let (fresh_lanes, fresh_dataspaces) = Queue::test_catalogs_for_routes(&[
        (LaneId::SINGLE, DataSpaceId::UNIVERSAL),
        (fresh.lane_id, fresh.dataspace_id),
    ]);
    let mut nexus = state.nexus_snapshot();
    nexus.enabled = true;
    nexus.autoscale.enabled = false;
    nexus.lane_catalog = (*fresh_lanes).clone();
    nexus.lane_config =
        iroha_config::parameters::actual::LaneConfig::from_catalog(&nexus.lane_catalog);
    nexus.dataspace_catalog = (*fresh_dataspaces).clone();
    zero_nexus_fees(&mut nexus);
    nexus.routing_policy.default_lane = fresh.lane_id;
    nexus.routing_policy.default_dataspace = fresh.dataspace_id;
    *state.nexus.get_mut() = nexus;

    let queue = Queue::test(config_factory(), &time_source);
    assert_eq!(
        queue.routing_policy.read().default_lane,
        LaneId::SINGLE,
        "queue fixture should intentionally start with stale routing policy"
    );

    let (account_id, key_pair) = gen_account_in("wonderland");
    let tx = accepted_tx_with(
        account_id,
        &key_pair,
        &time_source,
        vec![InstructionBox::from(Log::new(
            Level::INFO,
            "fresh default push route".into(),
        ))],
        Metadata::default(),
    );
    let hash = tx.hash();
    queue
        .push(tx, state.view())
        .expect("push should sync route");

    assert_eq!(
        queue
            .routing_decisions
            .get(&hash)
            .map(|entry| *entry.value()),
        Some(fresh)
    );
    assert_eq!(queue.routing_policy.read().default_lane, fresh.lane_id);
}

#[test]
fn route_plan_with_state_rejects_stale_policy_even_when_old_lane_still_exists() {
    let mut state = test_state();
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());

    let old_route = RoutingDecision::new(LaneId::new(3), DataSpaceId::UNIVERSAL);
    let current_route = RoutingDecision::new(LaneId::new(4), DataSpaceId::UNIVERSAL);
    let (lane_catalog, dataspace_catalog) = Queue::test_catalogs_for_routes(&[
        (LaneId::SINGLE, DataSpaceId::UNIVERSAL),
        (old_route.lane_id, old_route.dataspace_id),
        (current_route.lane_id, current_route.dataspace_id),
    ]);
    let current_rule = LaneRoutingRule {
        lane: current_route.lane_id,
        dataspace: Some(current_route.dataspace_id),
        matcher: LaneRoutingMatcher {
            account: None,
            instruction: Some("unregister::domain".to_string()),
            description: None,
        },
    };
    let mut current_nexus = state.nexus_snapshot();
    current_nexus.enabled = true;
    current_nexus.lane_catalog = (*lane_catalog).clone();
    current_nexus.dataspace_catalog = (*dataspace_catalog).clone();
    current_nexus.routing_policy.rules = vec![current_rule.clone()];
    state
        .set_nexus(current_nexus.clone())
        .expect("apply current Nexus state");

    let mut stale_nexus = current_nexus;
    stale_nexus.routing_policy.rules = vec![LaneRoutingRule {
        lane: old_route.lane_id,
        dataspace: Some(old_route.dataspace_id),
        matcher: current_rule.matcher,
    }];
    let queue = Queue::test(config_factory(), &time_source);
    queue.reconfigure_nexus_with_state(&stale_nexus, &state, None);
    assert!(
        queue
            .routing_policy
            .read()
            .rules
            .iter()
            .any(|rule| rule.lane == old_route.lane_id),
        "queue fixture should intentionally retain the stale routing rule"
    );

    let tx = accepted_tx_by_someone(&time_source);
    let routing = queue
        .route_plan_with_state(&tx, &state)
        .map(|plan| plan.coordinator_route())
        .expect("state-aware routing should sync away from the stale routing rule");
    assert_eq!(routing, current_route);
    assert!(
        queue
            .routing_policy
            .read()
            .rules
            .iter()
            .any(|rule| rule.lane == current_route.lane_id)
    );

    let gossip_routing = queue
        .route_plan_for_gossip_with_state(&tx, &state)
        .map(|plan| plan.coordinator_route())
        .expect("gossip routing should use the synchronized routing rule");
    assert_eq!(gossip_routing, current_route);
}

#[test]
fn precomputed_state_routing_plan_rejects_stale_policy_even_when_old_lane_still_exists() {
    let mut state = test_state();
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());

    let old_route = RoutingDecision::new(LaneId::new(3), DataSpaceId::UNIVERSAL);
    let current_route = RoutingDecision::new(LaneId::new(4), DataSpaceId::UNIVERSAL);
    let (lane_catalog, dataspace_catalog) = Queue::test_catalogs_for_routes(&[
        (LaneId::SINGLE, DataSpaceId::UNIVERSAL),
        (old_route.lane_id, old_route.dataspace_id),
        (current_route.lane_id, current_route.dataspace_id),
    ]);
    let matcher = LaneRoutingMatcher {
        account: None,
        instruction: Some("unregister::domain".to_string()),
        description: None,
    };
    let mut current_nexus = state.nexus_snapshot();
    current_nexus.enabled = true;
    current_nexus.lane_catalog = (*lane_catalog).clone();
    current_nexus.dataspace_catalog = (*dataspace_catalog).clone();
    current_nexus.routing_policy.rules = vec![LaneRoutingRule {
        lane: current_route.lane_id,
        dataspace: Some(current_route.dataspace_id),
        matcher: matcher.clone(),
    }];
    state
        .set_nexus(current_nexus.clone())
        .expect("apply current Nexus state");

    let mut stale_nexus = current_nexus;
    stale_nexus.routing_policy.rules = vec![LaneRoutingRule {
        lane: old_route.lane_id,
        dataspace: Some(old_route.dataspace_id),
        matcher,
    }];
    let queue = Queue::test(config_factory(), &time_source);
    queue.reconfigure_nexus_with_state(&stale_nexus, &state, None);

    let tx = accepted_tx_by_someone(&time_source);
    let hash = tx.hash();
    let stale_plan = queue
        .router
        .read()
        .try_route_plan_with_state(&tx, &state)
        .and_then(|plan| {
            resolve_routing_plan_against_catalogs(
                plan,
                &stale_nexus.lane_catalog,
                &stale_nexus.dataspace_catalog,
            )
        })
        .expect("stale plan resolves against stale Nexus catalogs");
    assert_eq!(stale_plan.coordinator_route(), old_route);

    let err = queue
        .push_with_gossip_payload_with_state_and_routing_plan(tx, &state, stale_plan, None)
        .expect_err("stale precomputed plan should be rejected");
    assert!(
        matches!(
            &err,
            Failure {
                err: Error::UnresolvedRoute { .. },
                ..
            }
        ),
        "unexpected stale-plan rejection: {err:?}"
    );
    assert!(!queue.txs.contains_key(&hash));
    assert_eq!(
        queue.routing_policy.read().rules[0].lane,
        current_route.lane_id,
        "admission should synchronize from committed Nexus before validating the plan"
    );
}

#[test]
fn resolve_routing_plan_rejects_stale_native_amx_participant_legs() {
    let coordinator = RoutingDecision::default();
    let participant_lane = LaneId::new(2);
    let participant_dataspace = DataSpaceId::new(8);
    let mismatched_dataspace = DataSpaceId::new(9);
    let unknown_dataspace = DataSpaceId::new(77);
    let unknown_lane = LaneId::new(99);
    let (lane_catalog, dataspace_catalog) = Queue::test_catalogs_for_routes(&[
        (coordinator.lane_id, coordinator.dataspace_id),
        (participant_lane, participant_dataspace),
        (LaneId::new(3), mismatched_dataspace),
    ]);

    let stale_lane_plan = RoutingPlan::native_amx(
        coordinator,
        vec![RouteLeg::new(
            RoutingDecision::new(unknown_lane, participant_dataspace),
            RouteLegRole::Participant,
        )],
    );
    let stale_lane_err = resolve_routing_plan_against_catalogs(
        stale_lane_plan,
        lane_catalog.as_ref(),
        dataspace_catalog.as_ref(),
    )
    .expect_err("stale participant lane must be rejected");
    assert_eq!(stale_lane_err.as_label(), "unknown_lane");
    assert!(matches!(
        stale_lane_err,
        RoutingResolveError::UnknownLane { lane_id } if lane_id == unknown_lane
    ));

    let unknown_dataspace_plan = RoutingPlan::native_amx(
        coordinator,
        vec![RouteLeg::new(
            RoutingDecision::new(participant_lane, unknown_dataspace),
            RouteLegRole::Participant,
        )],
    );
    let unknown_dataspace_err = resolve_routing_plan_against_catalogs(
        unknown_dataspace_plan,
        lane_catalog.as_ref(),
        dataspace_catalog.as_ref(),
    )
    .expect_err("stale participant dataspace must be rejected");
    assert_eq!(unknown_dataspace_err.as_label(), "unknown_dataspace");
    assert!(matches!(
        unknown_dataspace_err,
        RoutingResolveError::UnknownDataspace { dataspace_id } if dataspace_id == unknown_dataspace
    ));

    let mismatch_plan = RoutingPlan::native_amx(
        coordinator,
        vec![RouteLeg::new(
            RoutingDecision::new(participant_lane, mismatched_dataspace),
            RouteLegRole::Participant,
        )],
    );
    let mismatch_err = resolve_routing_plan_against_catalogs(
        mismatch_plan,
        lane_catalog.as_ref(),
        dataspace_catalog.as_ref(),
    )
    .expect_err("stale participant lane/dataspace binding must be rejected");
    assert_eq!(mismatch_err.as_label(), "lane_dataspace_mismatch");
    assert!(matches!(
        mismatch_err,
        RoutingResolveError::LaneDataspaceMismatch {
            lane_id,
            lane_dataspace_id,
            dataspace_id,
        } if lane_id == participant_lane
            && lane_dataspace_id == participant_dataspace
            && dataspace_id == mismatched_dataspace
    ));
}

#[test]
fn reconfiguration_does_not_consult_replacement_router_for_pending_work() {
    let state = shared_test_state();
    let (_time_handle, time_source, queue) = queue_fixture(Duration::default());

    let tx = accepted_tx_by_someone(&time_source);
    let hash = tx.as_ref().hash();
    queue.push(tx, state.view()).expect("push");

    let expected_lane = LaneId::SINGLE;
    let expected_dataspace = DataSpaceId::UNIVERSAL;
    let router: Arc<dyn LaneRouter> = Arc::new(ViewOnlyRouter {
        lane: expected_lane,
        dataspace: expected_dataspace,
    });
    let lane_catalog = queue.lane_catalog.read().clone();
    let dataspace_catalog = queue.dataspace_catalog.read().clone();

    queue.revalidate_pending_transactions_with_state(
        &router,
        state.as_ref(),
        &lane_catalog,
        &dataspace_catalog,
        true,
    );

    let routing = queue
        .routing_decisions
        .get(&hash)
        .expect("routing decision should exist");
    assert_eq!(routing.lane_id, expected_lane);
    assert_eq!(routing.dataspace_id, expected_dataspace);
}

#[test]
fn reconfiguration_ignores_state_free_future_lane_hint_for_pending_work() {
    let state = state_with_future_created_autoscale_lane(7, 6);
    let (_time_handle, time_source, queue) = queue_fixture(Duration::default());
    let tx = accepted_tx_by_someone(&time_source);
    let hash = tx.hash();

    queue
        .push(tx, state.view())
        .expect("initial live route should enqueue on active default lane");
    assert_eq!(queue.active_len(), 1);
    assert_eq!(
        queue
            .routing_plans
            .get(&hash)
            .expect("initial plan")
            .coordinator_route(),
        RoutingDecision::default()
    );

    let router: Arc<dyn LaneRouter> = Arc::new(FutureCreatedNoStateRouter);
    let nexus = state.nexus_snapshot();
    queue.revalidate_pending_transactions_with_state(
        &router,
        &state,
        &nexus.lane_catalog,
        &nexus.dataspace_catalog,
        true,
    );

    assert_eq!(queue.active_len(), 1);
    assert_eq!(queue.queued_len(), 1);
    assert!(queue.txs.get(&hash).is_some());
    assert_eq!(
        queue
            .routing_decisions
            .get(&hash)
            .map(|entry| *entry.value()),
        Some(RoutingDecision::default())
    );
    assert_eq!(
        queue
            .routing_plans
            .get(&hash)
            .map(|entry| entry.coordinator_route()),
        Some(RoutingDecision::default())
    );
    assert_eq!(
        routing_ledger::get_plan(&hash).map(|plan| plan.coordinator_route()),
        Some(RoutingDecision::default()),
        "replacement router hints must not rewrite the admitted routing ledger"
    );
    assert!(!queue.accepted_work_validation_faulted());
}

#[test]
fn push_with_gossip_payload_with_state_and_routing_validates_precomputed_plan() {
    struct CountingRouter {
        calls: Arc<AtomicUsize>,
    }

    impl LaneRouter for CountingRouter {
        fn route(&self, _tx: &dyn TransactionRoutingView) -> RoutingDecision {
            self.calls.fetch_add(1, Ordering::Relaxed);
            RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL)
        }
    }

    let state = shared_test_state();
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let calls = Arc::new(AtomicUsize::new(0));
    let queue = Queue::test_with_router(
        config_factory(),
        &time_source,
        Arc::new(CountingRouter {
            calls: Arc::clone(&calls),
        }),
    );

    let tx = accepted_tx_by_someone(&time_source);
    let hash = tx.as_ref().hash();
    let payload = tx.entrypoint_bytes();
    queue
        .push_with_gossip_payload_with_state_and_routing_plan(
            tx,
            state.as_ref(),
            RoutingPlan::single(RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL)),
            Some(Arc::clone(&payload)),
        )
        .expect("push with precomputed routing should succeed");
    assert!(
        calls.load(Ordering::Relaxed) > 0,
        "precomputed plan admission should validate against current routing"
    );

    let routing = queue
        .routing_decisions
        .get(&hash)
        .expect("routing decision should exist");
    assert_eq!(routing.lane_id, LaneId::SINGLE);
    assert_eq!(routing.dataspace_id, DataSpaceId::UNIVERSAL);
    assert_eq!(
        queue.tx_gossip.pop(),
        Some(hash),
        "successful gossip admission should still enqueue the gossip side channel"
    );
}

struct NativeAmxParticipantDriftFixture {
    state: State,
    tx: AcceptedTransaction<'static>,
    stale_plan: RoutingPlan,
    current_plan: RoutingPlan,
}

fn assert_native_amx_drift_rejection(
    error: &Failure,
    queue: &Queue,
    transaction: &AcceptedTransaction<'_>,
    state: &State,
    current_plan: &RoutingPlan,
    hash: SignedTxHash,
    unexpected_context: &str,
    gossip_context: &str,
    check_route_indexes: bool,
) {
    assert!(
        matches!(
            error,
            Failure {
                err: Error::UnresolvedRoute { .. },
                ..
            }
        ),
        "{unexpected_context}: {error:?}"
    );
    if let Error::UnresolvedRoute { reason } = &error.err {
        assert!(
            reason.contains("does not match the current Nexus routing policy")
                || reason.contains("not active"),
            "stale-plan rejection should explain current-policy or active-height mismatch: {reason}"
        );
    }
    let resolved = queue
        .route_plan_with_state(transaction, state)
        .expect("current Native AMX plan should resolve");
    assert_eq!(&resolved, current_plan);
    assert!(!queue.txs.contains_key(&hash));
    if check_route_indexes {
        assert!(queue.routing_decisions.get(&hash).is_none());
        assert!(queue.routing_plans.get(&hash).is_none());
    }
    assert_eq!(queue.active_len(), 0);
    assert_eq!(queue.queued_len(), 0);
    assert!(queue.tx_gossip.pop().is_none(), "{gossip_context}");
}

fn native_amx_participant_drift_fixture(
    time_source: &TimeSource,
    register_authority: bool,
) -> NativeAmxParticipantDriftFixture {
    let mut state = test_state();
    let first_dataspace = DataSpaceId::new(7);
    let second_dataspace = DataSpaceId::new(8);
    let policy = LaneRoutingPolicy {
        default_lane: LaneId::SINGLE,
        default_dataspace: DataSpaceId::UNIVERSAL,
        rules: vec![],
    };
    let dataspace_catalog = DataSpaceCatalog::new(vec![
        DataSpaceMetadata {
            id: DataSpaceId::UNIVERSAL,
            alias: "universal".to_owned(),
            description: None,
            fault_tolerance: 1,
        },
        DataSpaceMetadata {
            id: first_dataspace,
            alias: "acme".to_owned(),
            description: None,
            fault_tolerance: 1,
        },
        DataSpaceMetadata {
            id: second_dataspace,
            alias: "bank".to_owned(),
            description: None,
            fault_tolerance: 1,
        },
    ])
    .expect("dataspace catalog");
    let stale_lane_catalog = LaneCatalog::new(
        nonzero!(4_u32),
        vec![
            LaneConfig::default(),
            LaneConfig {
                id: LaneId::new(1),
                dataspace_id: first_dataspace,
                alias: "acme-primary".to_owned(),
                ..LaneConfig::default()
            },
            LaneConfig {
                id: LaneId::new(2),
                dataspace_id: second_dataspace,
                alias: "bank-primary".to_owned(),
                ..LaneConfig::default()
            },
            LaneConfig {
                id: LaneId::new(3),
                dataspace_id: second_dataspace,
                alias: "bank-secondary".to_owned(),
                ..LaneConfig::default()
            },
        ],
    )
    .expect("stale lane catalog");
    let mut current_lanes = stale_lane_catalog.lanes().to_vec();
    let stale_participant_lane = current_lanes
        .iter_mut()
        .find(|lane| lane.id == LaneId::new(2))
        .expect("stale participant lane");
    stale_participant_lane.alias = "elastic-lane-2".to_owned();
    stale_participant_lane
        .metadata
        .insert(AUTOSCALE_META_MANAGED.to_string(), "true".to_string());
    stale_participant_lane
        .metadata
        .insert(AUTOSCALE_META_CREATED_HEIGHT.to_string(), "10".to_string());
    crate::state::attach_synthetic_autoscale_committee_for_test(stale_participant_lane);
    let current_lane_catalog = LaneCatalog::new(stale_lane_catalog.lane_count(), current_lanes)
        .expect("current lane catalog");

    {
        let nexus = state.nexus.get_mut();
        nexus.enabled = true;
        nexus.routing_policy = policy.clone();
        nexus.lane_catalog = current_lane_catalog.clone();
        nexus.lane_config =
            iroha_config::parameters::actual::LaneConfig::from_catalog(&nexus.lane_catalog);
        nexus.dataspace_catalog = dataspace_catalog.clone();
    }

    let (authority_id, authority_keypair) = gen_account_in("wonderland");
    if register_authority {
        register_test_authority(&mut state, &authority_id);
    }
    let tx = accepted_tx_with(
        authority_id,
        &authority_keypair,
        time_source,
        vec![
            InstructionBox::from(Register::domain(Domain::new(
                DomainId::try_new("merchant", "acme").expect("domain id"),
            ))),
            InstructionBox::from(Register::domain(Domain::new(
                DomainId::try_new("treasury", "bank").expect("domain id"),
            ))),
        ],
        Metadata::default(),
    );
    let stale_plan = ConfigLaneRouter::new(
        policy.clone(),
        dataspace_catalog.clone(),
        stale_lane_catalog,
    )
    .try_route_plan(&tx)
    .expect("stale Native AMX plan should resolve");
    let current_plan = ConfigLaneRouter::new(policy, dataspace_catalog, current_lane_catalog)
        .try_route_plan(&tx)
        .expect("current Native AMX plan should resolve");

    NativeAmxParticipantDriftFixture {
        state,
        tx,
        stale_plan,
        current_plan,
    }
}

struct CorruptNativeAmxQueueFixture {
    participant: NativeAmxParticipantDriftFixture,
    queue: Queue,
    hash: SignedTxHash,
}

fn corrupt_native_amx_queue_fixture(time_source: &TimeSource) -> CorruptNativeAmxQueueFixture {
    let mut participant = native_amx_participant_drift_fixture(time_source, true);
    {
        let nexus = participant.state.nexus.get_mut();
        zero_nexus_fees(nexus);
    }
    assert_eq!(
        participant.stale_plan.coordinator_route(),
        participant.current_plan.coordinator_route()
    );
    assert_ne!(participant.stale_plan, participant.current_plan);

    let queue = Queue::test(config_factory(), time_source);
    let hash = participant.tx.hash();
    queue
        .push_with_gossip_payload_with_state_and_routing_plan(
            participant.tx.clone(),
            &participant.state,
            participant.current_plan.clone(),
            None,
        )
        .expect("current Native AMX plan should enqueue");
    queue
        .routing_plans
        .insert(hash, participant.stale_plan.clone());
    queue
        .routing_decisions
        .insert(hash, participant.stale_plan.coordinator_route());
    crate::queue::routing_ledger::record_plan_bounded(
        hash,
        participant.stale_plan.clone(),
        queue.capacity.get(),
    );

    CorruptNativeAmxQueueFixture {
        participant,
        queue,
        hash,
    }
}

fn assert_corrupt_native_amx_plan_retained(
    queue: &Queue,
    fixture: &NativeAmxParticipantDriftFixture,
    hash: SignedTxHash,
) {
    assert_eq!(queue.active_len(), 1);
    assert_eq!(queue.queued_len(), 1);
    assert_eq!(
        queue
            .routing_decisions
            .get(&hash)
            .map(|entry| *entry.value()),
        Some(fixture.stale_plan.coordinator_route())
    );
    assert_eq!(
        queue
            .routing_plans
            .get(&hash)
            .map(|entry| entry.value().clone()),
        Some(fixture.stale_plan.clone())
    );
    assert_eq!(
        crate::queue::routing_ledger::get_plan(&hash),
        Some(fixture.stale_plan.clone())
    );
    assert!(queue.accepted_work_validation_faulted());
    let _ = crate::queue::routing_ledger::take_plan(&hash);
    let _ = crate::queue::routing_ledger::take(&hash);
}
