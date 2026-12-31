pub(super) fn restricted_gossip_fixture() -> (TransactionGossiper, GossipRoute) {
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
    let mut nexus = iroha_config::parameters::actual::Nexus::default();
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
    let state = Arc::new(State::new_with_nexus_for_testing(
        world_with_alice(),
        nexus,
        LiveQueryStore::start_test(),
    ));
    let native = super::restricted::tests::install_members(&state.world, 11, true);
    super::restricted::tests::install_lane(&state.world, restricted_lane.as_u32(), native.clone());
    let mut world = state.world.block();
    let record = world
        .sumeragi_lanes
        .get_mut()
        .lane_mut(restricted_lane)
        .unwrap();
    record.dataspace = restricted_dataspace;
    record.active_from = 0;
    world.commit();
    assert!(state.is_lane_active_for_authority(restricted_lane));
    let queue = Arc::new(Queue::test(
        QueueConfig::default(),
        &TimeSource::new_system(),
    ));
    let now = Instant::now();
    let gossiper = TransactionGossiper {
        gossip_period: Duration::from_millis(50),
        gossip_size: NonZeroU32::new(2).expect("nonzero size"),
        gossip_resend_ticks: defaults::network::TRANSACTION_GOSSIP_RESEND_TICKS,
        gossip_tick: 0,
        gossip_deferred: vec![
            Vec::new();
            defaults::network::TRANSACTION_GOSSIP_RESEND_TICKS.get() as usize
        ],
        forwarded: Vec::new(),
        peer_recently_sent: BTreeMap::new(),
        peer_recent_ring: vec![Vec::new(); GOSSIP_PEER_RECENT_SUPPRESSION_TTL_TICKS],
        last_drop_count: iroha_p2p::network::subscriber_queue_full_count(),
        last_drop_at: None,
        network: IrohaNetwork::closed_for_tests(),
        self_peer_id: native[0].peer.clone(),
        queue,
        state,
        tx_frame_cap: 1024,
        dataspace_cfg: DataspaceGossip::default(),
        public_seed: GossipTargetSeed::new(0xBEEF_0001, Duration::from_secs(1), now),
        restricted_seed: GossipTargetSeed::new(0xBEEF_0002, Duration::from_secs(1), now),
        inbound_nexus: InboundNexusCache::default(),
    };
    let route = GossipRoute {
        lane_id: restricted_lane,
        dataspace_id: restricted_dataspace,
    };
    (gossiper, route)
}

#[tokio::test(flavor = "current_thread")]
async fn restricted_recipient_is_checked_before_frame_accounting() {
    let (mut gossiper, route) = restricted_gossip_fixture();
    let member = gossiper.self_peer_id.clone();
    let outsiders = super::restricted::tests::install_members(&gossiper.state.world, 31, false);
    let (signed, _) = build_transaction(&"x".repeat(GOSSIP_RESEND_PACING_QUANTUM_BYTES + 1));
    let mut message = decode_gossip_message(&TransactionGossip {
        txs: vec![signed.into()],
        routes: vec![route],
        plans: vec![plan_for_route(route)],
        plane: GossipPlane::Restricted,
    });
    let frame = message.txs[0].payload();
    let mut observed = Vec::new();
    // Accounting sees the actual frame immediately before duplicate checks
    // and lazy decoding, even when the semantic cache stays empty.
    gossiper.self_peer_id = outsiders[0].peer.clone();
    gossiper
        .admit_transaction_gossip(&message, SubmissionOrigin::Unattributed, &mut observed)
        .unwrap();
    assert!(observed.is_empty());
    gossiper.self_peer_id = member;
    message.plane = GossipPlane::Public;
    gossiper
        .admit_transaction_gossip(&message, SubmissionOrigin::Unattributed, &mut observed)
        .unwrap();
    assert!(observed.is_empty());
    assert_eq!(gossiper.queue.queued_len(), 0);
    message.plane = GossipPlane::Restricted;
    gossiper
        .admit_transaction_gossip(&message, SubmissionOrigin::Unattributed, &mut observed)
        .unwrap();
    assert_eq!(observed, [(Hash::new(frame.as_slice()), frame.len())]);
    assert_eq!(gossiper.queue.queued_len(), 1);
}

#[tokio::test(flavor = "current_thread")]
#[allow(clippy::too_many_lines)]
async fn gossip_accepts_restricted_route_match() {
    let (mut gossiper, route) = restricted_gossip_fixture();
    let queue = Arc::clone(&gossiper.queue);
    let state = Arc::clone(&gossiper.state);
    let member = gossiper.self_peer_id.clone();
    let (signed, _) = build_transaction("restricted-route");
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
    for shared in [false, true] {
        let (signed, _) = build_transaction(&format!("restricted-route-{shared}"));
        let message = Arc::new(TransactionGossip {
            txs: vec![signed.into()],
            routes: vec![route],
            plans: vec![plan_for_route(route)],
            plane: GossipPlane::Restricted,
        });
        if shared {
            gossiper.handle_transaction_gossip(Arc::clone(&message));
        } else {
            gossiper.handle_transaction_gossip(message);
        }
    }
    assert_eq!(
        queue.queued_len(),
        2,
        "owned and shared native deliveries are admitted"
    );
    // One valid first transaction would enter Queue under per-entry validation.
    // Keep it identical across the refusals and the final complete delivery.
    let sibling = GossipRoute {
        lane_id: LaneId::new(2),
        ..route
    };
    let foreign = GossipRoute {
        dataspace_id: DataSpaceId::new(8),
        ..route
    };
    let (first, _) = build_transaction("restricted-batch-first");
    let (second, _) = build_transaction("restricted-batch-second");
    let pair = |routes, plans| {
        Arc::new(decode_gossip_message(&TransactionGossip {
            txs: vec![first.clone().into(), second.clone().into()],
            routes,
            plans,
            plane: GossipPlane::Restricted,
        }))
    };
    let plan = plan_for_route(route);
    // Checking only the coordinator would let a second plan name a foreign
    // participant while every outer route still names this committee.
    let multi = RoutingPlan::native_amx(
        plan.coordinator_route(),
        vec![crate::queue::RouteLeg::new(
            plan_for_route(foreign).coordinator_route(),
            crate::queue::RouteLegRole::Participant,
        )],
    );
    for (routes, plans) in [
        (
            vec![route, sibling],
            vec![plan.clone(), plan_for_route(sibling)],
        ),
        (
            vec![route, foreign],
            vec![plan.clone(), plan_for_route(foreign)],
        ),
        (
            vec![route, route],
            vec![plan.clone(), plan_for_route(sibling)],
        ),
        (vec![route; 2], vec![plan.clone(), multi]),
        (vec![route], vec![plan.clone(); 2]),
        (vec![route; 2], vec![plan.clone()]),
    ] {
        gossiper.handle_transaction_gossip(pair(routes, plans));
        assert_eq!(
            queue.queued_len(),
            2,
            "restricted batches must reject a foreign or incomplete route before admitting any prefix"
        );
    }
    // A restricted route cannot bypass recipient admission by declaring itself public.
    let (signed, _) = build_transaction("restricted-body-public-plane");
    gossiper.handle_transaction_gossip(Arc::new(TransactionGossip {
        txs: vec![signed.into()],
        routes: vec![route],
        plans: vec![plan_for_route(route)],
        plane: GossipPlane::Public,
    }));
    assert_eq!(queue.queued_len(), 2);
    // A global-only peer is not a recipient even when the private route is valid.
    let global = publish_state_fixture(&state, || {
        super::restricted::tests::install_members(&state.world, 31, false)
    });
    gossiper.self_peer_id = global[0].peer.clone();
    for shared in [false, true] {
        let (signed, _) = build_transaction(&format!("unrelated-recipient-{shared}"));
        let message = Arc::new(TransactionGossip {
            txs: vec![signed.into()],
            routes: vec![route],
            plans: vec![plan_for_route(route)],
            plane: GossipPlane::Restricted,
        });
        if shared {
            gossiper.handle_transaction_gossip(Arc::clone(&message));
        } else {
            gossiper.handle_transaction_gossip(message);
        }
    }
    assert_eq!(
        queue.queued_len(),
        2,
        "unrelated identities cannot ingest restricted gossip"
    );
    gossiper.self_peer_id = member;
    let original = pair(vec![route; 2], vec![plan; 2]);
    // The committee changes between two admissions, published as a block commit publishes it.
    let successors = publish_state_fixture(&state, || {
        let successors = super::restricted::tests::install_members(&state.world, 41, true);
        let mut world = state.world.block();
        let record = world
            .sumeragi_lanes
            .get_mut()
            .lane_mut(route.lane_id)
            .unwrap();
        record.incarnation = [42; 32];
        record.committee = successors.clone();
        world.commit();
        successors
    });
    gossiper.handle_transaction_gossip(Arc::clone(&original));
    assert_eq!(queue.queued_len(), 2, "retired membership grants no access");
    gossiper.self_peer_id = successors[0].peer.clone();
    gossiper.handle_transaction_gossip(original);
    assert_eq!(queue.queued_len(), 4);
    for tx in [first, second] {
        assert!(queue.contains_entrypoint_hash(tx.hash_as_entrypoint()));
    }
    // Disconnected recipients leave both sampled originals on the retry ring.
    // No readmission or replacement of the Queue frames is necessary.
    let queued = queue.gossip_batch_with_state(4, &state);
    assert_eq!(queued.len(), 4);
    queue.requeue_gossip_hashes(queued.iter().take(2).map(|entry| entry.hash));
    gossiper.last_drop_count = u64::MAX; // Ignore process-wide drops from parallel tests.
    let slot = gossiper.deferred_index();
    gossiper.gossip_transactions();
    assert_eq!(gossiper.gossip_deferred[slot].len(), 2);
    assert!(gossiper.peer_recently_sent.is_empty());
    gossiper.gossip_tick = u64::from(gossiper.gossip_resend_ticks.get());
    gossiper.release_deferred_gossip();
    let retry = queue.gossip_batch_with_state(2, &state);
    assert_eq!(retry.len(), 2);
    for entry in retry {
        assert!(queued[..2].iter().any(|original| {
            original.hash == entry.hash && Arc::ptr_eq(&original.payload, &entry.payload)
        }));
    }
    assert_eq!(queue.queued_len(), 4);
}
