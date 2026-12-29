#[test]
fn route_invalid_gossip_drop_does_not_materialize_entrypoint() {
    let gossiper = closed_test_gossiper(NonZeroU32::new(1).expect("nonzero resend ticks"));
    let (signed, _) = build_transaction("lazy-invalid-route");
    let decoded = decode_gossip_message(&TransactionGossip {
        txs: vec![lazy_gossip_transaction(&signed)],
        routes: vec![GossipRoute {
            lane_id: LaneId::new(9),
            dataspace_id: DataSpaceId::new(9),
        }],
        plans: vec![RoutingPlan::single(RoutingDecision::new(
            LaneId::new(9),
            DataSpaceId::new(9),
        ))],
        plane: GossipPlane::Public,
    });
    assert!(
        !decoded.txs[0].is_entrypoint_materialized(),
        "decoded gossip should start without semantic entrypoint materialization"
    );

    let retained = handle_shared_gossip(&gossiper, decoded);

    assert!(
        !retained.txs[0].is_entrypoint_materialized(),
        "route rejection should not force entrypoint decode"
    );
    assert_eq!(gossiper.queue.queued_len(), 0);
}

#[test]
fn inactive_autoscale_route_gossip_drop_does_not_materialize_entrypoint() {
    let gossiper = closed_test_gossiper(NonZeroU32::new(1).expect("nonzero resend ticks"));
    let inactive_lane = LaneId::new(1);
    let mut autoscale_lane = iroha_data_model::nexus::LaneConfig {
        id: inactive_lane,
        alias: "elastic-lane-1".to_string(),
        dataspace_id: DataSpaceId::UNIVERSAL,
        visibility: iroha_data_model::nexus::LaneVisibility::Public,
        ..iroha_data_model::nexus::LaneConfig::default()
    };
    autoscale_lane.metadata.insert(
        iroha_data_model::nexus::AUTOSCALE_META_MANAGED.to_string(),
        "true".to_string(),
    );
    autoscale_lane.metadata.insert(
        iroha_data_model::nexus::AUTOSCALE_META_CREATED_HEIGHT.to_string(),
        "7".to_string(),
    );
    crate::state::attach_synthetic_autoscale_committee_for_test(&mut autoscale_lane);
    let lane_catalog = LaneCatalog::new(
        core::num::NonZeroU32::new(2).expect("nonzero lanes"),
        vec![
            iroha_data_model::nexus::LaneConfig::default(),
            autoscale_lane,
        ],
    )
    .expect("future-created autoscale lane catalog");
    let mut nexus = iroha_config::parameters::actual::Nexus {
        enabled: true,
        lane_config: LaneGeometry::from_catalog(&lane_catalog),
        lane_catalog,
        ..iroha_config::parameters::actual::Nexus::default()
    };
    nexus.autoscale.enabled = true;
    nexus.autoscale.min_lanes = NonZeroU32::new(1).expect("nonzero min lanes");
    nexus.autoscale.max_lanes = NonZeroU32::new(2).expect("nonzero max lanes");
    {
        let mut current = gossiper.state.nexus.write();
        *current = nexus;
    }
    assert_eq!(
        crate::state::nexus_active_lane_dataspace_at_height(
            inactive_lane,
            &gossiper.state.nexus_snapshot(),
            7,
        ),
        Some(DataSpaceId::UNIVERSAL),
        "future-created autoscale gossip fixture must be a valid elastic lane at its creation height"
    );
    assert!(
        !gossiper.state.is_lane_active_for_authority(inactive_lane),
        "future-created autoscale gossip fixture must be inactive at the committed lane-authority height"
    );

    let route = GossipRoute {
        lane_id: inactive_lane,
        dataspace_id: DataSpaceId::UNIVERSAL,
    };
    let (signed, _) = build_transaction("lazy-inactive-autoscale-route");
    let decoded = decode_gossip_message(&TransactionGossip {
        txs: vec![lazy_gossip_transaction(&signed)],
        routes: vec![route],
        plans: vec![plan_for_route(route)],
        plane: GossipPlane::Public,
    });
    assert!(
        !decoded.txs[0].is_entrypoint_materialized(),
        "decoded gossip should start without semantic entrypoint materialization"
    );

    let retained = handle_shared_gossip(&gossiper, decoded);

    assert!(
        !retained.txs[0].is_entrypoint_materialized(),
        "inactive route rejection should not force entrypoint decode"
    );
    assert_eq!(gossiper.queue.queued_len(), 0);
}

#[test]
fn known_duplicate_gossip_drop_does_not_materialize_entrypoint() {
    let gossiper = closed_test_gossiper(NonZeroU32::new(1).expect("nonzero resend ticks"));
    let (signed, accepted) = build_transaction("lazy-known-duplicate");
    gossiper
        .queue
        .push(accepted, gossiper.state.view())
        .expect("seed queue with known transaction");

    let decoded = decode_gossip_message(&TransactionGossip {
        txs: vec![lazy_gossip_transaction(&signed)],
        routes: vec![default_route()],
        plans: vec![default_plan()],
        plane: GossipPlane::Public,
    });
    assert!(!decoded.txs[0].is_entrypoint_materialized());

    let retained = handle_shared_gossip(&gossiper, decoded);

    assert!(
        !retained.txs[0].is_entrypoint_materialized(),
        "known duplicate rejection should not force entrypoint decode"
    );
    assert_eq!(gossiper.queue.queued_len(), 1);
}

#[test]
fn gossip_ed25519_batch_precheck_accepts_all_valid_single_key_transactions() {
    let gossiper = closed_test_gossiper(NonZeroU32::new(1).expect("nonzero resend ticks"));
    let (first, _) = build_transaction("batch-valid-a");
    let (second, _) = build_transaction("batch-valid-b");

    gossiper.handle_transaction_gossip(Arc::new(TransactionGossip {
        txs: vec![first.into(), second.into()],
        routes: vec![default_route(), default_route()],
        plans: vec![default_plan(), default_plan()],
        plane: GossipPlane::Public,
    }));

    assert_eq!(gossiper.queue.queued_len(), 2);
}

#[test]
fn gossip_ed25519_batch_precheck_drops_invalid_single_key_signature() {
    let gossiper = closed_test_gossiper(NonZeroU32::new(1).expect("nonzero resend ticks"));
    let (valid, _) = build_transaction("batch-valid-before-invalid");
    let (mut invalid, _) = build_transaction("batch-invalid-signature");
    corrupt_signature(&mut invalid);

    gossiper.handle_transaction_gossip(Arc::new(TransactionGossip {
        txs: vec![valid.into(), invalid.into()],
        routes: vec![default_route(), default_route()],
        plans: vec![default_plan(), default_plan()],
        plane: GossipPlane::Public,
    }));

    assert_eq!(gossiper.queue.queued_len(), 1);
}

#[tokio::test(flavor = "current_thread")]
async fn gossip_skips_already_known_transaction_hashes() {
    let (_temp_dir, state) = test_state(World::new());
    install_active_single_lane_nexus(state.as_ref());
    let queue = test_queue();

    let (known_signed, _) = build_transaction("known");
    queue
        .push(
            AcceptedTransaction::new_unchecked(Cow::Owned(known_signed.clone())),
            state.view(),
        )
        .expect("seed queue with known tx");
    assert_eq!(queue.queued_len(), 1, "queue should contain the seeded tx");

    let gossiper = test_gossiper(
        state,
        Arc::clone(&queue),
        NonZeroU32::new(1).expect("nonzero size"),
        defaults::network::TRANSACTION_GOSSIP_RESEND_TICKS,
        Instant::now(),
    );

    gossiper.handle_transaction_gossip(Arc::new(TransactionGossip {
        txs: vec![known_signed.into()],
        routes: vec![default_route()],
        plans: vec![default_plan()],
        plane: GossipPlane::Public,
    }));

    assert_eq!(
        queue.queued_len(),
        1,
        "already-known gossip should be ignored without queue churn"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn gossip_drops_route_mismatch() {
    struct FixedRouter {
        lane: LaneId,
        dataspace: DataSpaceId,
    }

    impl LaneRouter for FixedRouter {
        fn route(&self, _tx: &dyn crate::queue::TransactionRoutingView) -> RoutingDecision {
            RoutingDecision::new(self.lane, self.dataspace)
        }
    }

    let (_temp_dir, state) = test_state(World::new());
    let mismatched_lane = LaneId::new(1);
    let mismatched_dataspace = DataSpaceId::new(7);
    let lane_catalog = LaneCatalog::new(
        NonZeroU32::new(2).expect("nonzero lanes"),
        vec![
            iroha_data_model::nexus::LaneConfig::default(),
            iroha_data_model::nexus::LaneConfig {
                id: mismatched_lane,
                dataspace_id: mismatched_dataspace,
                alias: "mismatched".to_string(),
                ..iroha_data_model::nexus::LaneConfig::default()
            },
        ],
    )
    .expect("lane catalog");
    let dataspace_catalog = DataSpaceCatalog::new(vec![
        DataSpaceMetadata::default(),
        DataSpaceMetadata {
            id: mismatched_dataspace,
            alias: "mismatched".to_string(),
            description: None,
            fault_tolerance: 1,
        },
    ])
    .expect("dataspace catalog");
    {
        let mut nexus = state.nexus.write();
        nexus.enabled = false;
        nexus.lane_catalog = lane_catalog.clone();
        nexus.lane_config = LaneGeometry::from_catalog(&lane_catalog);
        nexus.dataspace_catalog = dataspace_catalog.clone();
    }
    let lane_catalog = Arc::new(lane_catalog);
    let dataspace_catalog = Arc::new(dataspace_catalog);
    let queue = Arc::new(Queue::from_config_with_router_limits_and_catalogs(
        QueueConfig::default(),
        tokio::sync::broadcast::Sender::new(1),
        Arc::new(FixedRouter {
            lane: mismatched_lane,
            dataspace: mismatched_dataspace,
        }),
        crate::queue::QueueLimits::default(),
        &lane_catalog,
        &dataspace_catalog,
        None,
    ));
    queue.install_test_router_metadata_for_nexus(&state.nexus_snapshot());

    let gossiper = test_gossiper(
        state,
        Arc::clone(&queue),
        NonZeroU32::new(1).expect("nonzero size"),
        defaults::network::TRANSACTION_GOSSIP_RESEND_TICKS,
        Instant::now(),
    );

    let (signed, _) = build_transaction("route-mismatch");
    let route = default_route();
    gossiper.handle_transaction_gossip(Arc::new(TransactionGossip {
        txs: vec![signed.into()],
        routes: vec![route],
        plans: vec![plan_for_route(route)],
        plane: GossipPlane::Public,
    }));

    assert_eq!(queue.queued_len(), 0);
}

#[tokio::test(flavor = "current_thread")]
async fn gossip_drops_stale_native_amx_participant_plan_but_keeps_valid_entry() {
    let (_temp_dir, state) = test_state(world_with_alice());

    let first_dataspace = DataSpaceId::new(7);
    let second_dataspace = DataSpaceId::new(8);
    let first_lane = LaneId::new(2);
    let second_lane = LaneId::new(3);
    let stale_participant = RoutingDecision::new(LaneId::new(4), DataSpaceId::new(9));

    let lane_catalog = LaneCatalog::new(
        NonZeroU32::new(4).expect("nonzero lanes"),
        vec![
            iroha_data_model::nexus::LaneConfig::default(),
            iroha_data_model::nexus::LaneConfig {
                id: first_lane,
                dataspace_id: first_dataspace,
                alias: "acme".to_owned(),
                visibility: LaneVisibility::Public,
                ..iroha_data_model::nexus::LaneConfig::default()
            },
            iroha_data_model::nexus::LaneConfig {
                id: second_lane,
                dataspace_id: second_dataspace,
                alias: "bank".to_owned(),
                visibility: LaneVisibility::Public,
                ..iroha_data_model::nexus::LaneConfig::default()
            },
        ],
    )
    .expect("lane catalog");
    let dataspace_catalog = DataSpaceCatalog::new(vec![
        DataSpaceMetadata::default(),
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
    {
        let mut nexus = state.nexus.write();
        nexus.enabled = true;
        nexus.autoscale.enabled = false;
        nexus.fees.base_fee = Quantity::zero();
        nexus.fees.per_byte_fee = Quantity::zero();
        nexus.fees.per_instruction_fee = Quantity::zero();
        nexus.fees.per_gas_unit_fee = Quantity::zero();
        nexus.lane_catalog = lane_catalog.clone();
        nexus.lane_config = LaneGeometry::from_catalog(&lane_catalog);
        nexus.dataspace_catalog = dataspace_catalog.clone();
    }
    assert!(state.is_lane_active_for_authority(first_lane));
    assert!(state.is_lane_active_for_authority(second_lane));
    assert!(!state.is_lane_active_for_authority(stale_participant.lane_id));

    let queue = Arc::new(Queue::test(
        QueueConfig::default(),
        &TimeSource::new_system(),
    ));
    let mixed_domain_signed = |primary: &str, secondary: &str| {
        let chain_id: ChainId = "test-chain".parse().expect("chain id");
        TransactionBuilder::new(
            chain_id,
            (*ALICE_ID).clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([
            InstructionBox::from(Register::domain(Domain::new(
                DomainId::try_new(primary, "acme").expect("first dataspace domain id"),
            ))),
            InstructionBox::from(Register::domain(Domain::new(
                DomainId::try_new(secondary, "bank").expect("second dataspace domain id"),
            ))),
        ])
        .sign(ALICE_KEYPAIR.private_key())
    };
    let stale_signed = mixed_domain_signed("stalenativeamx", "stalenativepeer");
    let valid_signed = mixed_domain_signed("validnativeamx", "validnativepeer");
    let valid_accepted = AcceptedTransaction::new_unchecked(Cow::Owned(valid_signed.clone()));
    let current_plan = queue
        .route_plan_for_gossip_with_state(&valid_accepted, state.as_ref())
        .expect("current Native AMX plan should resolve through config router");
    let RoutingPlan::NativeAmx(native_plan) = &current_plan else {
        panic!("mixed dataspace writes should build a Native AMX plan");
    };
    assert_eq!(
        native_plan.coordinator.route,
        RoutingDecision::new(first_lane, first_dataspace)
    );
    assert!(
        native_plan
            .participants
            .iter()
            .any(|leg| { leg.route == RoutingDecision::new(second_lane, second_dataspace) }),
        "current Native AMX plan should include the second dataspace participant"
    );
    let stale_plan = RoutingPlan::native_amx(
        native_plan.coordinator.route,
        vec![crate::queue::RouteLeg::new(
            stale_participant,
            crate::queue::RouteLegRole::Participant,
        )],
    );
    assert_eq!(
        stale_plan.coordinator_route(),
        current_plan.coordinator_route()
    );
    assert_ne!(stale_plan, current_plan);
    queue.install_test_router_metadata_for_nexus(&state.nexus_snapshot());
    let gossiper = test_gossiper(
        state,
        Arc::clone(&queue),
        NonZeroU32::new(2).expect("nonzero size"),
        defaults::network::TRANSACTION_GOSSIP_RESEND_TICKS,
        Instant::now(),
    );

    let route = GossipRoute {
        lane_id: current_plan.coordinator_route().lane_id,
        dataspace_id: current_plan.coordinator_route().dataspace_id,
    };
    gossiper.handle_transaction_gossip(Arc::new(TransactionGossip {
        txs: vec![stale_signed.into(), valid_signed.into()],
        routes: vec![route, route],
        plans: vec![stale_plan, current_plan],
        plane: GossipPlane::Public,
    }));

    assert_eq!(
        queue.queued_len(),
        1,
        "stale Native AMX participant plan must drop without suppressing valid gossip entries"
    );
}

#[tokio::test(flavor = "current_thread")]
#[allow(clippy::too_many_lines)]
async fn gossip_accepts_restricted_route_match() {
    let (_temp_dir, state) = test_state(World::new());

    let restricted_dataspace = DataSpaceId::new(7);
    let restricted_lane = LaneId::new(1);
    let lane_catalog = LaneCatalog::new(
        NonZeroU32::new(2).expect("nonzero lanes"),
        vec![
            iroha_data_model::nexus::LaneConfig {
                id: LaneId::SINGLE,
                alias: "public".to_string(),
                ..iroha_data_model::nexus::LaneConfig::default()
            },
            iroha_data_model::nexus::LaneConfig {
                id: restricted_lane,
                dataspace_id: restricted_dataspace,
                alias: "restricted".to_string(),
                visibility: LaneVisibility::Restricted,
                ..iroha_data_model::nexus::LaneConfig::default()
            },
        ],
    )
    .expect("lane catalog");
    let dataspace_catalog = DataSpaceCatalog::new(vec![
        DataSpaceMetadata::default(),
        DataSpaceMetadata {
            id: restricted_dataspace,
            alias: "restricted".to_string(),
            description: None,
            fault_tolerance: 1,
        },
    ])
    .expect("dataspace catalog");
    {
        let mut nexus = state.nexus.write();
        nexus.enabled = true;
        nexus.autoscale.enabled = false;
        nexus.fees.base_fee = Quantity::zero();
        nexus.fees.per_byte_fee = Quantity::zero();
        nexus.fees.per_instruction_fee = Quantity::zero();
        nexus.fees.per_gas_unit_fee = Quantity::zero();
        nexus.lane_catalog = lane_catalog.clone();
        nexus.lane_config = LaneGeometry::from_catalog(&lane_catalog);
        nexus.dataspace_catalog = dataspace_catalog;
        nexus.routing_policy.default_lane = restricted_lane;
        nexus.routing_policy.default_dataspace = restricted_dataspace;
    }
    assert!(state.is_lane_active_for_authority(restricted_lane));

    let queue = test_queue();
    let gossiper = test_gossiper(
        Arc::clone(&state),
        Arc::clone(&queue),
        NonZeroU32::new(1).expect("nonzero size"),
        defaults::network::TRANSACTION_GOSSIP_RESEND_TICKS,
        Instant::now(),
    );

    let (signed, _) = build_transaction("restricted-route");
    let route = GossipRoute {
        lane_id: restricted_lane,
        dataspace_id: restricted_dataspace,
    };
    assert_eq!(
        dataspace_plane(&state.nexus.read().lane_config, route.dataspace_id),
        Some(GossipPlane::Restricted)
    );
    assert_eq!(
        queue
            .route_plan_for_gossip_with_state(
                &AcceptedTransaction::new_unchecked(Cow::Owned(signed.clone())),
                state.as_ref(),
            )
            .expect("restricted route should resolve locally"),
        plan_for_route(route)
    );
    gossiper.handle_transaction_gossip(Arc::new(TransactionGossip {
        txs: vec![signed.into()],
        routes: vec![route],
        plans: vec![plan_for_route(route)],
        plane: GossipPlane::Restricted,
    }));

    assert_eq!(queue.queued_len(), 1);
}
