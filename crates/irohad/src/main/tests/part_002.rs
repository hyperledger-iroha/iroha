mod relay_fairness {
    use super::*;
    use crate::network_relay_tests::{
        sample_peer, sample_v2_round, sample_v2_subject, sumeragi_msg, v2_vote_msg,
    };
    use iroha_core::sumeragi::message::BlockMessage;
    use iroha_data_model::block::consensus_v2;
    use iroha_p2p::network::{NetworkReplyRoute, NetworkReplyRouteTestFixture};
    use tokio::sync::mpsc;

    fn relay_source(class: SumeragiRelayClass) -> SumeragiRelaySource {
        SumeragiRelaySource {
            class,
            via: PeerId::new(KeyPair::random().public_key().clone()),
        }
    }

    fn relay_geometry(
        subscriber_base: usize,
        network_per_lane: usize,
        authenticated_source_count: usize,
    ) -> SumeragiRelayCapacityGeometry {
        SumeragiRelayCapacityGeometry::checked(
            subscriber_base,
            network_per_lane,
            authenticated_source_count,
        )
        .expect("test relay geometry must be exactly representable")
    }

    fn relay_with_upstream_source_credit(
        authenticated_peer: Peer,
        semantic_peer: Option<Peer>,
        payload_bytes: usize,
        upstream: &Arc<Semaphore>,
    ) -> RelayWorkItem {
        let mut relay = RelayWorkItem::new(authenticated_peer, v2_vote_msg(), payload_bytes);
        if let Some(semantic_peer) = semantic_peer {
            relay.peer = semantic_peer;
        }
        relay.retain_authenticated_source_credit(
            Arc::clone(upstream)
                .try_acquire_owned()
                .expect("upstream source credit remains"),
        );
        relay
    }

    struct DaemonCreditSourceFixture {
        authenticated_via: PeerId,
        responsive_via: PeerId,
        upstream: Arc<Semaphore>,
        responsive_upstream: Arc<Semaphore>,
    }

    fn enqueue_daemon_credit_source_fixture(
        high: &mpsc::Sender<RelayWorkItem>,
        network_per_lane: usize,
    ) -> DaemonCreditSourceFixture {
        let via = sample_peer();
        let authenticated_via = via.id().clone();
        let upstream = Arc::new(Semaphore::new(network_per_lane));
        for seed in 0..8_u64 {
            let key = KeyPair::from_seed((seed + 1).to_le_bytes().repeat(4), Algorithm::Ed25519);
            let semantic_peer = Peer::new(
                "127.0.0.1:1".parse().expect("semantic origin address"),
                key.public_key().clone(),
            );
            high.try_send(relay_with_upstream_source_credit(
                via.clone(),
                Some(semantic_peer),
                1,
                &upstream,
            ))
            .expect("the same high-priority lane retains A1 through A8");
        }
        high.try_send(relay_with_upstream_source_credit(via, None, 9, &upstream))
            .expect("A9 remains behind A1..A8 on the same high-priority lane");

        let responsive = sample_peer();
        let responsive_via = responsive.id().clone();
        let responsive_upstream = Arc::new(Semaphore::new(1));
        high.try_send(relay_with_upstream_source_credit(
            responsive,
            None,
            10,
            &responsive_upstream,
        ))
        .expect("B sits behind blocked A9 on the exact same priority lane");
        DaemonCreditSourceFixture {
            authenticated_via,
            responsive_via,
            upstream,
            responsive_upstream,
        }
    }

    async fn observe_daemon_credit_delivery_ranks(
        receiver: &mut mpsc::Receiver<CreditedSumeragiRelayWorkItem>,
        authenticated_via: &PeerId,
        responsive_via: &PeerId,
        expected_count: usize,
    ) -> (Option<usize>, Option<usize>) {
        let mut responsive_rank = None;
        let mut ninth_rank = None;
        for rank in 1..=expected_count {
            let credited = receiver
                .recv()
                .await
                .expect("exact credited work remains queued");
            if credited.work.work.authenticated_via() == responsive_via {
                responsive_rank = Some(rank);
            }
            if credited.work.work.authenticated_via() == authenticated_via
                && credited.work.work.payload_bytes == 9
            {
                ninth_rank = Some(rank);
            }
            drop(credited);
        }
        (responsive_rank, ninth_rank)
    }

    fn indexed_v2_vote_block_message(height: u64, marker: u8) -> BlockMessage {
        BlockMessage::V2(consensus_v2::ConsensusMessageV2::new(
            consensus_v2::ConsensusMessageV2Payload::Vote(consensus_v2::Vote {
                round: sample_v2_round(height, 7),
                proposal_round: sample_v2_round(height, 7),
                phase: consensus_v2::GlobalPhase::Prepare,
                subject: sample_v2_subject(),
                execution_commitment:
                    consensus_v2::ExecutionCommitment::without_topups_or_merge_carrier(
                        Hash::prehashed([marker; 32]),
                        Hash::prehashed([marker.wrapping_add(1); 32]),
                        Hash::prehashed([marker.wrapping_add(2); 32]),
                        1,
                        Hash::prehashed([marker.wrapping_add(3); 32]),
                    ),
                signer: 0,
                signature: vec![marker],
            }),
        ))
    }

    async fn prepared_v2_relay_work(
        peer: Peer,
        message: BlockMessage,
        fixture: &mut NetworkReplyRouteTestFixture,
        source_credits: &SumeragiRelaySourceCredits,
        payload_bytes: usize,
    ) -> (
        PreparedSumeragiRelayWork,
        oneshot::Receiver<SumeragiRelayTerminalOutcome>,
        NetworkReplyRoute,
    ) {
        let route = fixture.mint(peer.id().clone());
        let mut relay = RelayWorkItem::new(peer, sumeragi_msg(message), payload_bytes);
        relay
            .reattach_reply_route(route.clone())
            .expect("fixture route must match the exact relay occurrence");
        let upstream = Arc::new(Semaphore::new(1));
        relay.retain_authenticated_source_credit(
            upstream
                .try_acquire_owned()
                .expect("upstream fixture source credit remains"),
        );
        let (peer, authenticated_via, payload, _, reply_route, p2p_guard) =
            relay.into_parts_with_reply_route();
        let iroha_core::NetworkMessage::SumeragiBlock(message) = payload else {
            panic!("v2 relay fixture must preserve a Sumeragi block");
        };
        let reply_route = reply_route.expect("v2 relay fixture retains its exact route");
        let inbound = InboundBlockMessage::try_from_transport_with_reply_route(
            Arc::unwrap_or_clone(message).into_message(),
            peer.id().clone(),
            authenticated_via.clone(),
            reply_route.clone(),
        )
        .expect("fixture route must pass real ingress capability validation");
        let source = SumeragiRelaySource {
            class: SumeragiRelayClass::V2,
            via: authenticated_via,
        };
        let daemon_source_credit = source_credits.acquire(&source).await;
        let (completion, outcome) = oneshot::channel();
        (
            PreparedSumeragiRelayWork {
                source: source.clone(),
                item: PreparedSumeragiRelayItem::Block(Box::new(inbound)),
                reply_route,
                retention_guard: SumeragiRelayRetention {
                    source,
                    geometry: source_credits.geometry(),
                    _p2p: p2p_guard,
                    _daemon_source_credit: daemon_source_credit,
                },
                completion: Some(completion),
                retry_eligible_at: Instant::now(),
            },
            outcome,
            route,
        )
    }

    fn exact_retry(attempt: SumeragiRelayAttempt) -> PreparedSumeragiRelayWork {
        match attempt {
            SumeragiRelayAttempt::Retry(work) => work,
            SumeragiRelayAttempt::Terminal { .. } | SumeragiRelayAttempt::Fatal { .. } => {
                panic!("full real ingress must return the exact retry owner")
            }
        }
    }

    fn finish_delivered_attempt(attempt: SumeragiRelayAttempt) {
        match attempt {
            SumeragiRelayAttempt::Terminal {
                outcome,
                retention_guard,
                completion,
            } => {
                assert_eq!(outcome, SumeragiRelayTerminalOutcome::Delivered);
                finish_sumeragi_relay_terminal(outcome, retention_guard, completion);
            }
            SumeragiRelayAttempt::Retry(_) => {
                panic!("open real ingress unexpectedly retained the selected owner for retry")
            }
            SumeragiRelayAttempt::Fatal { reason, .. } => {
                panic!(
                    "open real ingress failed the selected owner: {}",
                    reason.label()
                )
            }
        }
    }

    fn retry_next_exact_relay(
        retained: &mut FairRetainedQueue<SumeragiRelaySource, PreparedSumeragiRelayWork>,
        expected_source: &SumeragiRelaySource,
        handle: &SumeragiHandle,
        expected_route: &NetworkReplyRoute,
    ) {
        let selection = retained
            .pop_if_with_trace(|_| true)
            .expect("expected source owns the next outer service rank");
        assert_eq!(&selection.trace.source, expected_source);
        let FairRetainedSelection { trace, item } = selection;
        let retry = exact_retry(attempt_sumeragi_block_relay_work_for_test(handle, item));
        assert!(
            sumeragi_relay_retain_retry(retained, &trace, retry).is_ok(),
            "the exact retry must remain independently owned"
        );
        assert!(
            retained
                .lanes
                .get(expected_source)
                .expect("source lane remains retained")
                .iter()
                .any(|work| work.reply_route.same_delivery(expected_route))
        );
    }

    fn finish_next_delivered_relay(
        retained: &mut FairRetainedQueue<SumeragiRelaySource, PreparedSumeragiRelayWork>,
        expected_source: &SumeragiRelaySource,
        handle: &SumeragiHandle,
        expected_route: Option<&NetworkReplyRoute>,
    ) {
        let selection = retained
            .pop_if_with_trace(|_| true)
            .expect("expected exact relay remains queued");
        assert_eq!(&selection.trace.source, expected_source);
        if let Some(expected_route) = expected_route {
            assert!(selection.item.reply_route.same_delivery(expected_route));
        }
        finish_delivered_attempt(attempt_sumeragi_block_relay_work_for_test(
            handle,
            selection.item,
        ));
    }

    fn fill_real_inner_ingress(handle: &SumeragiHandle, capacity: usize) {
        for offset in 0..capacity {
            let offset = u8::try_from(offset).expect("fixture offset fits u8");
            assert!(matches!(
                handle.try_incoming_block_message_owned(InboundBlockMessage::new(
                    indexed_v2_vote_block_message(
                        40 + u64::from(offset),
                        0x40_u8.checked_add(offset).expect("fixture marker fits u8"),
                    ),
                    None,
                )),
                SumeragiIngressDisposition::Accepted
            ));
        }
    }

    fn drain_real_inner_ingress(
        harness: &iroha_core::sumeragi::SumeragiIngressTestHarness,
        count: usize,
    ) {
        for _ in 0..count {
            drop(
                harness
                    .pop_block()
                    .expect("release one exact inner prefill owner"),
            );
        }
    }

    #[test]
    fn retained_sumeragi_geometry_is_checked() {
        let zero_geometry = SumeragiRelayCapacityGeometry {
            network_per_lane: 0,
            authenticated_source_count: 0,
            daemon_per_source: 0,
            class_capacity: 0,
            retained_capacity: 0,
        };
        assert!(!zero_geometry.daemon_source_capacity_matches_two_upstream_lanes());
        assert!(!zero_geometry.class_corridor_covers_authenticated_sources());
        assert_eq!(SumeragiRelayCapacityGeometry::checked(0, 1, 1), None);
        assert_eq!(SumeragiRelayCapacityGeometry::checked(1, 0, 1), None);
        assert_eq!(SumeragiRelayCapacityGeometry::checked(1, 1, 0), None);
        assert_eq!(
            SumeragiRelayCapacityGeometry::checked(1, 1, 4),
            Some(SumeragiRelayCapacityGeometry {
                network_per_lane: 1,
                authenticated_source_count: 4,
                daemon_per_source: 2,
                class_capacity: 8,
                retained_capacity: 16,
            })
        );
        assert_eq!(
            SumeragiRelayCapacityGeometry::checked(usize::MAX, 1, 1),
            None
        );
        assert_eq!(
            SumeragiRelayCapacityGeometry::checked(1, usize::MAX, 1),
            None
        );
        assert_eq!(
            SumeragiRelayCapacityGeometry::checked(1, 1, usize::MAX),
            None
        );
        assert_eq!(sumeragi_relay_class_capacity(0), None);
        assert_eq!(sumeragi_relay_class_capacity(1), Some(1));
        assert_eq!(sumeragi_relay_dispatcher_capacity(1), Some(2));
        assert_eq!(sumeragi_relay_dispatcher_capacity(usize::MAX), None);

        let geometry = relay_geometry(1, 1, 4);
        let source = relay_source(SumeragiRelayClass::V2);
        assert!(sumeragi_rehydrated_ownership_matches(
            &source, geometry, &source, geometry
        ));
        let mut substituted_geometry = geometry;
        substituted_geometry.class_capacity += 1;
        assert!(!sumeragi_rehydrated_ownership_matches(
            &source,
            geometry,
            &source,
            substituted_geometry,
        ));
        assert!(!sumeragi_rehydrated_ownership_matches(
            &source,
            geometry,
            &relay_source(SumeragiRelayClass::V2),
            geometry,
        ));
    }

    #[test]
    fn retained_sumeragi_dispatcher_only_exits_after_drained_shutdown() {
        assert_eq!(
            sumeragi_relay_dispatcher_lifecycle(false, false, false, true),
            SumeragiRelayDispatcherLifecycle::UnexpectedClosure
        );
        assert_eq!(
            sumeragi_relay_dispatcher_lifecycle(true, false, false, true),
            SumeragiRelayDispatcherLifecycle::GracefulShutdown
        );
        assert_eq!(
            sumeragi_relay_dispatcher_lifecycle(true, true, false, true),
            SumeragiRelayDispatcherLifecycle::Running
        );
        assert_eq!(
            sumeragi_relay_dispatcher_lifecycle(true, false, false, false),
            SumeragiRelayDispatcherLifecycle::Running
        );
        assert_eq!(
            sumeragi_relay_failure_disposition(SumeragiRelayFatalReason::IngressClosed, false),
            SumeragiRelayFailureDisposition::FailStop
        );
        assert_eq!(
            sumeragi_relay_failure_disposition(SumeragiRelayFatalReason::IngressClosed, true),
            SumeragiRelayFailureDisposition::RetireForShutdown
        );
        assert_eq!(
            sumeragi_relay_failure_disposition(
                SumeragiRelayFatalReason::BlockingTaskCancelled,
                true
            ),
            SumeragiRelayFailureDisposition::RetireForShutdown
        );
        for reason in [
            SumeragiRelayFatalReason::FailStop,
            SumeragiRelayFatalReason::BlockingTaskPanicked,
            SumeragiRelayFatalReason::BlockingTaskFailed,
        ] {
            assert_eq!(
                sumeragi_relay_failure_disposition(reason, true),
                SumeragiRelayFailureDisposition::FailStop
            );
        }
    }

    #[test]
    fn retained_sumeragi_queue_rotates_across_sources_and_classes() {
        let v2_a = relay_source(SumeragiRelayClass::V2);
        let v2_b = relay_source(SumeragiRelayClass::V2);
        let lane_a = SumeragiRelaySource {
            class: SumeragiRelayClass::Lane,
            via: v2_a.via.clone(),
        };
        let lane_b = SumeragiRelaySource {
            class: SumeragiRelayClass::Lane,
            via: v2_b.via.clone(),
        };
        let mut queue = FairRetainedQueue::new(8, 4);

        assert!(queue.push(v2_a.clone(), 1).is_ok());
        assert!(queue.push(v2_a, 2).is_ok());
        assert!(queue.push(lane_a, 3).is_ok());
        assert!(queue.push(v2_b, 4).is_ok());
        assert!(queue.push(lane_b, 5).is_ok());

        assert_eq!(
            [
                queue.pop(),
                queue.pop(),
                queue.pop(),
                queue.pop(),
                queue.pop(),
            ],
            [Some(1), Some(3), Some(4), Some(5), Some(2)]
        );
    }

    #[test]
    fn source_saturation_returns_exact_copy_and_preserves_responsive_reserve() {
        let saturated = relay_source(SumeragiRelayClass::V2);
        let responsive = relay_source(SumeragiRelayClass::V2);
        let mut queue = FairRetainedQueue::new(8, 4);

        for item in 0..4 {
            assert!(queue.push(saturated.clone(), item).is_ok());
        }
        let exact = queue
            .push(saturated.clone(), 4)
            .expect_err("primary source capacity is isolated")
            .into_item();
        assert_eq!(exact, 4, "source pressure must return the exact copy");
        assert!(
            queue.push(responsive, 99).is_ok(),
            "a saturated source must leave isolated admission for a responsive source"
        );

        let retrying = queue
            .pop()
            .expect("saturated source owns first service rank");
        assert_eq!(retrying, 0);
        assert!(queue.push(saturated, retrying).is_ok());
        assert_eq!(
            queue.pop(),
            Some(99),
            "responsive work must be serviced after one retrying source turn"
        );
    }

    #[test]
    fn retry_ineligible_source_cannot_block_responsive_service() {
        let stalled = relay_source(SumeragiRelayClass::V2);
        let responsive = relay_source(SumeragiRelayClass::V2);
        let now = Instant::now();
        let mut queue = FairRetainedQueue::new(8, 4);
        assert!(
            queue
                .push(stalled, (1_u8, now + Duration::from_secs(60)))
                .is_ok(),
            "enqueue retry-ineligible source"
        );
        assert!(
            queue.push(responsive, (2_u8, now)).is_ok(),
            "enqueue responsive source"
        );

        assert_eq!(
            queue.pop_if(|(_, eligible_at)| *eligible_at <= now),
            Some((2, now)),
            "one complete fair scan must bypass a retry-ineligible source"
        );
    }

    #[tokio::test]
    async fn daemon_source_credit_layers_over_upstream_and_preserves_the_ninth_exact_owner() {
        // Each authenticated source owns 16 credits in each of the safety
        // and shared-high upstream lanes. The daemon therefore reserves
        // 32, while its 128-slot class corridor covers all four sources.
        // The historical daemon-local cap of eight made A9 wait and
        // blocked B behind it on this same lane.
        let network_per_lane = 64_usize.div_ceil(4);
        let geometry = relay_geometry(64, network_per_lane, 4);
        assert_eq!(geometry.daemon_per_source, 32);
        assert_eq!(
            sumeragi_relay_source_capacity(geometry.class_capacity, geometry.daemon_per_source),
            Some(geometry.daemon_per_source)
        );
        let (v2, mut v2_rx) = mpsc::channel(network_per_lane + 2);
        let (lane, _lane_rx) = mpsc::channel(1);
        let ingress = SumeragiRelayIngress {
            v2,
            lane,
            source_credits: SumeragiRelaySourceCredits::new(geometry),
        };
        let (high_tx, high_rx) = mpsc::channel(network_per_lane + 2);
        let (work_high_tx, _work_high_rx) = mpsc::channel(1);
        let (payload_tx, payload_rx) = mpsc::channel(1);
        let (chunk_tx, chunk_rx) = mpsc::channel(1);
        let (low_tx, low_rx) = mpsc::channel(1);
        let (work_payload_tx, _work_payload_rx) = mpsc::channel(1);
        let (work_chunk_tx, _work_chunk_rx) = mpsc::channel(1);
        let (work_low_tx, _work_low_rx) = mpsc::channel(1);

        let sources = enqueue_daemon_credit_source_fixture(&high_tx, network_per_lane);
        drop(high_tx);

        let forward_ingress = ingress.clone();
        let forwarder = tokio::spawn(async move {
            drive_network_relay_ingress_inner(
                high_rx,
                payload_rx,
                chunk_rx,
                low_rx,
                &work_high_tx,
                &work_payload_tx,
                &work_chunk_tx,
                &work_low_tx,
                Some(&forward_ingress),
                false,
            )
            .await
        });
        let _open_sibling_inputs = (payload_tx, chunk_tx, low_tx);

        tokio::time::timeout(Duration::from_millis(250), async {
            while v2_rx.len() != 10 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("matched daemon geometry must pass same-lane A1 through A9 and then B");

        assert_eq!(ingress.source_credits.live_sources(), 2);
        let (responsive_rank, ninth_rank) = observe_daemon_credit_delivery_ranks(
            &mut v2_rx,
            &sources.authenticated_via,
            &sources.responsive_via,
            10,
        )
        .await;
        assert_eq!(
            responsive_rank,
            Some(10),
            "B must progress immediately after the preceding same-lane A9"
        );
        assert_eq!(
            ninth_rank,
            Some(9),
            "the exact A9 owner must not be reordered"
        );
        assert!(matches!(
            forwarder.await.expect("same-lane forwarder must not panic"),
            RelayIngressLoopExit::ReceiverClosed(RelayReceiverKind::High)
        ));
        assert_eq!(sources.upstream.available_permits(), network_per_lane);
        assert_eq!(sources.responsive_upstream.available_permits(), 1);
    }

    #[tokio::test]
    async fn same_source_safety_and_shared_high_credits_cross_daemon_without_head_of_line_wait() {
        let geometry = relay_geometry(1, 1, 1);
        assert_eq!(geometry.daemon_per_source, 2);
        assert_eq!(geometry.class_capacity, 2);
        let (v2, mut v2_rx) = mpsc::channel(geometry.class_capacity);
        let (lane, _lane_rx) = mpsc::channel(1);
        let ingress = SumeragiRelayIngress {
            v2,
            lane,
            source_credits: SumeragiRelaySourceCredits::new(geometry),
        };
        let peer = sample_peer();
        let safety_upstream = Arc::new(Semaphore::new(1));
        let shared_high_upstream = Arc::new(Semaphore::new(1));
        let mut safety = RelayWorkItem::new(peer.clone(), v2_vote_msg(), 1);
        safety.retain_authenticated_source_credit(
            Arc::clone(&safety_upstream)
                .try_acquire_owned()
                .expect("safety source credit remains"),
        );
        let mut shared_high = RelayWorkItem::new(peer, v2_vote_msg(), 2);
        shared_high.retain_authenticated_source_credit(
            Arc::clone(&shared_high_upstream)
                .try_acquire_owned()
                .expect("shared-high source credit remains"),
        );

        let (high_tx, high_rx) = mpsc::channel(2);
        high_tx
            .try_send(safety)
            .expect("safety occurrence enters the shared daemon input");
        high_tx
            .try_send(shared_high)
            .expect("shared-high occurrence enters behind safety");
        drop(high_tx);
        let (work_tx, _work_rx) = mpsc::channel(1);
        let forward_ingress = ingress.clone();
        let forwarder = tokio::spawn(async move {
            forward_relay_lane(
                high_rx,
                &work_tx,
                Some(&forward_ingress),
                RelayReceiverKind::High,
                false,
            )
            .await
        });

        tokio::time::timeout(Duration::from_millis(250), async {
            while v2_rx.len() != 2 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("both independent upstream lane owners must cross the daemon corridor");
        assert_eq!(safety_upstream.available_permits(), 0);
        assert_eq!(shared_high_upstream.available_permits(), 0);
        let first = v2_rx.recv().await.expect("safety owner remains exact");
        let second = v2_rx.recv().await.expect("shared-high owner remains exact");
        assert_eq!(
            (
                first.work.work.payload_bytes,
                second.work.work.payload_bytes
            ),
            (1, 2)
        );
        drop((first, second));
        assert_eq!(safety_upstream.available_permits(), 1);
        assert_eq!(shared_high_upstream.available_permits(), 1);
        assert!(matches!(
            forwarder
                .await
                .expect("same-source forwarder must not panic"),
            RelayIngressLoopExit::ReceiverClosed(RelayReceiverKind::High)
        ));
    }

    #[tokio::test]
    async fn base_one_four_sources_reserve_both_upstream_lanes_without_head_of_line_wait() {
        let geometry = relay_geometry(1, 1, 4);
        assert_eq!(geometry.daemon_per_source, 2);
        assert_eq!(geometry.class_capacity, 8);
        assert_eq!(geometry.retained_capacity, 16);
        let (v2, mut v2_rx) = mpsc::channel(geometry.class_capacity);
        let (lane, _lane_rx) = mpsc::channel(1);
        let ingress = SumeragiRelayIngress {
            v2,
            lane,
            source_credits: SumeragiRelaySourceCredits::new(geometry),
        };
        let (high_tx, high_rx) = mpsc::channel(geometry.class_capacity);
        let mut sources = Vec::new();
        for source_index in 0..4_usize {
            let peer = sample_peer();
            let via = peer.id().clone();
            let safety_upstream = Arc::new(Semaphore::new(1));
            let shared_high_upstream = Arc::new(Semaphore::new(1));
            for (lane_index, upstream) in [
                Arc::clone(&safety_upstream),
                Arc::clone(&shared_high_upstream),
            ]
            .into_iter()
            .enumerate()
            {
                let payload_bytes = source_index * 2 + lane_index + 1;
                let mut work = RelayWorkItem::new(peer.clone(), v2_vote_msg(), payload_bytes);
                work.retain_authenticated_source_credit(
                    upstream
                        .try_acquire_owned()
                        .expect("independent upstream source credit remains"),
                );
                high_tx
                    .try_send(work)
                    .expect("all eight exact owners fit the same high lane");
            }
            sources.push((via, safety_upstream, shared_high_upstream));
        }
        drop(high_tx);
        let (work_tx, _work_rx) = mpsc::channel(1);
        let forward_ingress = ingress.clone();
        let forwarder = tokio::spawn(async move {
            forward_relay_lane(
                high_rx,
                &work_tx,
                Some(&forward_ingress),
                RelayReceiverKind::High,
                false,
            )
            .await
        });

        tokio::time::timeout(Duration::from_millis(250), async {
            while v2_rx.len() != geometry.class_capacity {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("aggregate class geometry must admit both lanes for all four sources");
        assert_eq!(ingress.source_credits.live_sources(), 4);
        for (_, safety, shared_high) in &sources {
            assert_eq!(safety.available_permits(), 0);
            assert_eq!(shared_high.available_permits(), 0);
        }

        let mut delivered_by_source = BTreeMap::<PeerId, usize>::new();
        while let Some(credited) = v2_rx.recv().await {
            *delivered_by_source
                .entry(credited.work.work.authenticated_via().clone())
                .or_default() += 1;
            drop(credited);
            if delivered_by_source.values().sum::<usize>() == geometry.class_capacity {
                break;
            }
        }
        assert_eq!(delivered_by_source.len(), 4);
        assert!(delivered_by_source.values().all(|count| *count == 2));
        for (_, safety, shared_high) in &sources {
            assert_eq!(safety.available_permits(), 1);
            assert_eq!(shared_high.available_permits(), 1);
        }
        assert!(matches!(
            forwarder
                .await
                .expect("four-source forwarder must not panic"),
            RelayIngressLoopExit::ReceiverClosed(RelayReceiverKind::High)
        ));
    }

    #[cfg(feature = "test-network-message-control")]
    #[tokio::test]
    async fn hold_release_same_source_reconnect_retires_old_delivery_without_rebinding_new_route() {
        let (_control_dir, controller) = crate::consensus_message_control::Controller::<
            NetworkReplyRoute,
            HeldSumeragiRelayOwnership,
        >::for_tests();
        let source_credits = SumeragiRelaySourceCredits::new(relay_geometry(1, 1, 1));

        controller.drain_subsequent_messages_for_tests();
        let peer = sample_peer();
        let mut fixture = NetworkReplyRouteTestFixture::with_source_capacity(peer.id().clone(), 4);
        let upstream = Arc::new(Semaphore::new(2));

        let old_route = fixture.mint(peer.id().clone());
        let mut old_relay = RelayWorkItem::new(peer.clone(), v2_vote_msg(), 101);
        old_relay
            .reattach_reply_route(old_route.clone())
            .expect("old fixture route reattaches to its exact occurrence");
        old_relay.retain_authenticated_source_credit(
            Arc::clone(&upstream)
                .try_acquire_owned()
                .expect("old upstream source credit remains"),
        );
        let (
            old_peer,
            old_authenticated_via,
            old_message,
            old_size_bytes,
            old_reply_route,
            old_p2p_guard,
        ) = old_relay.into_parts_with_reply_route();
        let source = SumeragiRelaySource {
            class: SumeragiRelayClass::V2,
            via: old_authenticated_via.clone(),
        };
        let old_daemon_credit = source_credits
            .try_acquire(&source)
            .expect("old daemon source credit remains");
        let (old_completion, old_outcome) = oneshot::channel();
        assert!(matches!(
            prepare_sumeragi_relay_work_boundary(
                Some(&controller),
                false,
                SumeragiRelayPreparationParts {
                    peer: old_peer,
                    authenticated_via: old_authenticated_via,
                    message: old_message,
                    size_bytes: old_size_bytes,
                    reply_route: old_reply_route,
                    ownership: HeldSumeragiRelayOwnership {
                        retention_guard: SumeragiRelayRetention {
                            source: source.clone(),
                            geometry: source_credits.geometry(),
                            _p2p: old_p2p_guard,
                            _daemon_source_credit: old_daemon_credit,
                        },
                        completion: Some(old_completion),
                    },
                },
            ),
            SumeragiRelayPreparationBoundary::Held
        ));

        let reconnect_route = fixture.mint(peer.id().clone());
        assert!(old_route.same_source(&reconnect_route));
        assert!(!old_route.same_tenure(&reconnect_route));
        assert_eq!(
            reconnect_route.source_update_from(&old_route),
            Ok(iroha_p2p::network::NetworkReplyRouteSourceUpdate::Reconnected)
        );
        let mut reconnect_relay = RelayWorkItem::new(peer, v2_vote_msg(), 102);
        reconnect_relay
            .reattach_reply_route(reconnect_route.clone())
            .expect("reconnect fixture route reattaches to its exact occurrence");
        reconnect_relay.retain_authenticated_source_credit(
            Arc::clone(&upstream)
                .try_acquire_owned()
                .expect("reconnect upstream source credit remains"),
        );
        let (
            reconnect_peer,
            reconnect_authenticated_via,
            reconnect_message,
            reconnect_size_bytes,
            reconnect_reply_route,
            reconnect_p2p_guard,
        ) = reconnect_relay.into_parts_with_reply_route();
        let reconnect_source = SumeragiRelaySource {
            class: SumeragiRelayClass::V2,
            via: reconnect_authenticated_via.clone(),
        };
        assert_eq!(reconnect_source, source);
        let reconnect_daemon_credit = source_credits
            .try_acquire(&reconnect_source)
            .expect("reconnect daemon source credit remains");
        let (reconnect_completion, reconnect_outcome) = oneshot::channel();
        assert!(matches!(
            prepare_sumeragi_relay_work_boundary(
                Some(&controller),
                false,
                SumeragiRelayPreparationParts {
                    peer: reconnect_peer,
                    authenticated_via: reconnect_authenticated_via,
                    message: reconnect_message,
                    size_bytes: reconnect_size_bytes,
                    reply_route: reconnect_reply_route,
                    ownership: HeldSumeragiRelayOwnership {
                        retention_guard: SumeragiRelayRetention {
                            source: reconnect_source.clone(),
                            geometry: source_credits.geometry(),
                            _p2p: reconnect_p2p_guard,
                            _daemon_source_credit: reconnect_daemon_credit,
                        },
                        completion: Some(reconnect_completion),
                    },
                },
            ),
            SumeragiRelayPreparationBoundary::Held
        ));
        assert_eq!(upstream.available_permits(), 0);
        assert_eq!(source_credits.available_permits(&source), 0);

        assert!(fixture.retire(&old_route));
        assert!(!old_route.is_active());
        assert!(reconnect_route.is_active());

        let held_old = controller
            .next_release()
            .expect("take old held release")
            .expect("old held occurrence is releasable");
        assert!(
            held_old
                .reply_route
                .as_ref()
                .is_some_and(|route| route.same_delivery(&old_route))
        );
        assert!(
            !held_old
                .reply_route
                .as_ref()
                .is_some_and(|route| route.same_tenure(&reconnect_route))
        );
        let mut old_reattach_called = false;
        let (old_sequence, old_ownership) = match rehydrate_held_sumeragi_relay_work(
            held_old,
            |peer, message, size_bytes, route| {
                old_reattach_called = true;
                let mut released = RelayWorkItem::new(peer, message, size_bytes);
                released.reattach_reply_route(route)?;
                Ok(released)
            },
        ) {
            HeldSumeragiReentry::RetireStale {
                sequence,
                ownership,
            } => (sequence, ownership),
            HeldSumeragiReentry::Ready { .. } | HeldSumeragiReentry::Reject { .. } => {
                panic!("the held old tenure must retire instead of using the reconnect route")
            }
        };
        assert!(
            !old_reattach_called,
            "stale held work must retire before any route reattachment"
        );
        controller
            .complete_release(
                old_sequence,
                consensus_message_control::ReleaseOutcome::Retired,
            )
            .expect("record old-tenure retirement before releasing its exact token");
        finish_sumeragi_relay_terminal(
            SumeragiRelayTerminalOutcome::Retired,
            old_ownership.retention_guard,
            old_ownership.completion,
        );
        assert_eq!(
            old_outcome.await.expect("old completion remains live"),
            SumeragiRelayTerminalOutcome::Retired
        );
        assert_eq!(upstream.available_permits(), 1);
        assert_eq!(source_credits.available_permits(&source), 1);

        let held_reconnect = controller
            .next_release()
            .expect("take reconnect held release")
            .expect("reconnect held occurrence is releasable");
        assert!(
            held_reconnect
                .reply_route
                .as_ref()
                .is_some_and(|route| route.same_delivery(&reconnect_route))
        );
        assert!(
            !held_reconnect
                .reply_route
                .as_ref()
                .is_some_and(|route| route.same_tenure(&old_route))
        );
        let (reconnect_sequence, released, reconnect_ownership) =
            match rehydrate_held_sumeragi_relay_work(
                held_reconnect,
                |peer, message, size_bytes, route| {
                    let mut released = RelayWorkItem::new(peer, message, size_bytes);
                    released.reattach_reply_route(route)?;
                    Ok(released)
                },
            ) {
                HeldSumeragiReentry::Ready {
                    sequence,
                    class: SumeragiRelayClass::V2,
                    work,
                    ownership,
                } => (sequence, work, ownership),
                HeldSumeragiReentry::Ready { .. }
                | HeldSumeragiReentry::RetireStale { .. }
                | HeldSumeragiReentry::Reject { .. } => {
                    panic!("the live reconnect must rehydrate with its own exact route")
                }
            };
        assert!(
            released
                .reply_route()
                .is_some_and(|route| route.same_delivery(&reconnect_route))
        );
        assert_eq!(released.authenticated_via(), &source.via);
        drop(released);
        controller
            .complete_release(
                reconnect_sequence,
                consensus_message_control::ReleaseOutcome::Delivered,
            )
            .expect("record reconnect delivery before releasing its exact token");
        finish_sumeragi_relay_terminal(
            SumeragiRelayTerminalOutcome::Delivered,
            reconnect_ownership.retention_guard,
            reconnect_ownership.completion,
        );
        assert_eq!(
            reconnect_outcome
                .await
                .expect("reconnect completion remains live"),
            SumeragiRelayTerminalOutcome::Delivered
        );
        assert_eq!(upstream.available_permits(), 2);
        assert_eq!(source_credits.available_permits(&source), 2);
        assert!(
            controller
                .next_release()
                .expect("completed drain remains healthy")
                .is_none()
        );
    }

    #[cfg(feature = "test-network-message-control")]
    #[tokio::test]
    async fn hold_release_preserves_exact_layered_ownership_until_recorded_terminal() {
        let (_control_dir, controller) = crate::consensus_message_control::Controller::<
            NetworkReplyRoute,
            HeldSumeragiRelayOwnership,
        >::for_tests();
        let source_credits = SumeragiRelaySourceCredits::new(relay_geometry(1, 1, 1));

        controller.drain_subsequent_messages_for_tests();
        let peer = sample_peer();
        let mut fixture = NetworkReplyRouteTestFixture::with_source_capacity(peer.id().clone(), 4);
        let route = fixture.mint(peer.id().clone());
        let upstream = Arc::new(Semaphore::new(1));
        let mut relay = RelayWorkItem::new(peer, v2_vote_msg(), 101);
        relay
            .reattach_reply_route(route)
            .expect("fixture route reattaches to its exact occurrence");
        relay.retain_authenticated_source_credit(
            Arc::clone(&upstream)
                .try_acquire_owned()
                .expect("one upstream credit remains"),
        );
        let (peer, authenticated_via, message, size_bytes, reply_route, p2p_guard) =
            relay.into_parts_with_reply_route();
        let source = SumeragiRelaySource {
            class: SumeragiRelayClass::V2,
            via: authenticated_via.clone(),
        };
        let daemon_credit = source_credits
            .try_acquire(&source)
            .expect("one matched daemon credit remains");
        let (completion, mut outcome) = oneshot::channel();
        assert!(matches!(
            prepare_sumeragi_relay_work_boundary(
                Some(&controller),
                false,
                SumeragiRelayPreparationParts {
                    peer,
                    authenticated_via,
                    message,
                    size_bytes,
                    reply_route,
                    ownership: HeldSumeragiRelayOwnership {
                        retention_guard: SumeragiRelayRetention {
                            source: source.clone(),
                            geometry: source_credits.geometry(),
                            _p2p: p2p_guard,
                            _daemon_source_credit: daemon_credit,
                        },
                        completion: Some(completion),
                    },
                },
            ),
            SumeragiRelayPreparationBoundary::Held
        ));
        assert_eq!(upstream.available_permits(), 0);
        assert_eq!(source_credits.available_permits(&source), 1);
        assert!(matches!(
            outcome.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Empty)
        ));

        let held = controller
            .next_release()
            .expect("take held release")
            .expect("held occurrence is releasable");
        let (sequence, released, ownership) =
            match rehydrate_held_sumeragi_relay_work(held, |peer, message, size_bytes, route| {
                let mut released = RelayWorkItem::new(peer, message, size_bytes);
                released.reattach_reply_route(route)?;
                Ok(released)
            }) {
                HeldSumeragiReentry::Ready {
                    sequence,
                    class: SumeragiRelayClass::V2,
                    work,
                    ownership,
                } => (sequence, work, ownership),
                HeldSumeragiReentry::Ready { .. }
                | HeldSumeragiReentry::RetireStale { .. }
                | HeldSumeragiReentry::Reject { .. } => {
                    panic!("live held occurrence must rehydrate with exact ownership")
                }
            };
        assert_eq!(upstream.available_permits(), 0);
        assert_eq!(source_credits.available_permits(&source), 1);

        let (v2, mut v2_rx) = mpsc::channel(2);
        let (lane, _lane_rx) = mpsc::channel(2);
        let ingress = SumeragiRelayIngress {
            v2,
            lane,
            source_credits: source_credits.clone(),
        };
        let HeldSumeragiRelayOwnership {
            retention_guard,
            completion,
        } = ownership;
        assert!(
            ingress
                .send_rehydrated(
                    SumeragiRelayClass::V2,
                    SumeragiRelayWorkItem::live(released),
                    retention_guard,
                )
                .await
                .is_ok(),
            "rehydration reuses the held daemon owner without reacquiring"
        );
        let credited = v2_rx.recv().await.expect("rehydrated item remains exact");
        let SumeragiRelayIngressOwnership::Rehydrated(retention_guard) = credited.ownership else {
            panic!("held work must retain its original layered token");
        };
        assert_eq!(upstream.available_permits(), 0);
        assert_eq!(source_credits.available_permits(&source), 1);
        controller
            .complete_release(
                sequence,
                consensus_message_control::ReleaseOutcome::Delivered,
            )
            .expect("record delivery before releasing the exact token");
        finish_sumeragi_relay_terminal(
            SumeragiRelayTerminalOutcome::Delivered,
            retention_guard,
            completion,
        );
        assert_eq!(
            outcome.await.expect("original completion remains live"),
            SumeragiRelayTerminalOutcome::Delivered
        );
        assert_eq!(upstream.available_permits(), 1);
        assert_eq!(source_credits.available_permits(&source), 2);

        controller.drain_subsequent_messages_for_tests();
        let peer = sample_peer();
        let mut fixture = NetworkReplyRouteTestFixture::with_source_capacity(peer.id().clone(), 4);
        let route = fixture.mint(peer.id().clone());
        let cancel_while_held = route.clone();
        let upstream = Arc::new(Semaphore::new(1));
        let mut relay = RelayWorkItem::new(peer, v2_vote_msg(), 102);
        relay
            .reattach_reply_route(route)
            .expect("second fixture route reattaches");
        relay.retain_authenticated_source_credit(
            Arc::clone(&upstream)
                .try_acquire_owned()
                .expect("second upstream credit remains"),
        );
        let (peer, authenticated_via, message, size_bytes, reply_route, p2p_guard) =
            relay.into_parts_with_reply_route();
        let source = SumeragiRelaySource {
            class: SumeragiRelayClass::V2,
            via: authenticated_via.clone(),
        };
        let daemon_credit = source_credits
            .try_acquire(&source)
            .expect("second daemon credit remains");
        let (completion, outcome) = oneshot::channel();
        assert!(matches!(
            prepare_sumeragi_relay_work_boundary(
                Some(&controller),
                false,
                SumeragiRelayPreparationParts {
                    peer,
                    authenticated_via,
                    message,
                    size_bytes,
                    reply_route,
                    ownership: HeldSumeragiRelayOwnership {
                        retention_guard: SumeragiRelayRetention {
                            source: source.clone(),
                            geometry: source_credits.geometry(),
                            _p2p: p2p_guard,
                            _daemon_source_credit: daemon_credit,
                        },
                        completion: Some(completion),
                    },
                },
            ),
            SumeragiRelayPreparationBoundary::Held
        ));
        assert!(fixture.retire(&cancel_while_held));
        let held = controller
            .next_release()
            .expect("take canceled release")
            .expect("canceled occurrence remains explicitly releasable");
        let (sequence, ownership) =
            match rehydrate_held_sumeragi_relay_work(held, |peer, message, size_bytes, route| {
                let mut released = RelayWorkItem::new(peer, message, size_bytes);
                released.reattach_reply_route(route)?;
                Ok(released)
            }) {
                HeldSumeragiReentry::RetireStale {
                    sequence,
                    ownership,
                } => (sequence, ownership),
                HeldSumeragiReentry::Ready { .. } | HeldSumeragiReentry::Reject { .. } => {
                    panic!("canceled held route must retire with its exact token")
                }
            };
        assert_eq!(upstream.available_permits(), 0);
        assert_eq!(source_credits.available_permits(&source), 1);
        controller
            .complete_release(sequence, consensus_message_control::ReleaseOutcome::Retired)
            .expect("record retirement before releasing the exact token");
        finish_sumeragi_relay_terminal(
            SumeragiRelayTerminalOutcome::Retired,
            ownership.retention_guard,
            ownership.completion,
        );
        assert_eq!(
            outcome.await.expect("retired completion remains live"),
            SumeragiRelayTerminalOutcome::Retired
        );
        assert_eq!(upstream.available_permits(), 1);
        assert_eq!(source_credits.available_permits(&source), 2);
    }

    #[tokio::test]
    async fn saturated_sumeragi_dispatch_does_not_hold_normal_worker_permits() {
        let (v2_tx, mut v2_rx) = mpsc::channel(1);
        let (lane_tx, _lane_rx) = mpsc::channel(1);
        let sumeragi_ingress = SumeragiRelayIngress {
            v2: v2_tx,
            lane: lane_tx,
            source_credits: SumeragiRelaySourceCredits::new(relay_geometry(1, 1, 1)),
        };
        let peer = sample_peer();
        assert!(
            sumeragi_ingress
                .send(
                    SumeragiRelayClass::V2,
                    SumeragiRelayWorkItem::live(RelayWorkItem::new(
                        peer.clone(),
                        v2_vote_msg(),
                        11,
                    )),
                )
                .await
                .is_ok(),
            "prefill retained v2 ingress"
        );

        let (high_tx, high_rx) = mpsc::channel(1);
        let (low_tx, low_rx) = mpsc::channel(1);
        let (work_high_tx, _work_high_rx) = mpsc::channel(1);
        let (work_low_tx, mut work_low_rx) = mpsc::channel(1);
        high_tx
            .try_send(RelayWorkItem::new(peer.clone(), v2_vote_msg(), 22))
            .expect("enqueue v2 item behind retained saturation");
        low_tx
            .try_send(RelayWorkItem::new(
                peer,
                iroha_core::NetworkMessage::Health,
                33,
            ))
            .expect("enqueue ordinary relay work");

        let high_ingress = sumeragi_ingress.clone();
        let high_forwarder = tokio::spawn(async move {
            forward_relay_lane(
                high_rx,
                &work_high_tx,
                Some(&high_ingress),
                RelayReceiverKind::High,
                false,
            )
            .await
        });
        let low_ingress = sumeragi_ingress.clone();
        let low_forwarder = tokio::spawn(async move {
            forward_relay_lane(
                low_rx,
                &work_low_tx,
                Some(&low_ingress),
                RelayReceiverKind::Low,
                false,
            )
            .await
        });

        let ordinary = tokio::time::timeout(Duration::from_millis(100), work_low_rx.recv())
            .await
            .expect("ordinary relay lane must remain schedulable")
            .expect("ordinary worker queue remains open");
        assert_eq!(ordinary.payload_bytes, 33);
        let worker_permits = Arc::new(tokio::sync::Semaphore::new(2));
        let _all_permits = worker_permits
            .try_acquire_many_owned(2)
            .expect("retained Sumeragi send must not consume normal worker permits");

        let first = v2_rx.recv().await.expect("prefilled retained item");
        assert_eq!(first.work.work.payload_bytes, 11);
        drop(first);
        let second = tokio::time::timeout(Duration::from_millis(100), v2_rx.recv())
            .await
            .expect("released daemon credit must unblock the exact high-lane owner")
            .expect("retained ingress remains open");
        assert_eq!(second.work.work.payload_bytes, 22);
        drop(second);

        drop((high_tx, low_tx));
        assert!(matches!(
            high_forwarder.await.expect("high forwarder must not panic"),
            RelayIngressLoopExit::ReceiverClosed(RelayReceiverKind::High)
        ));
        assert!(matches!(
            low_forwarder.await.expect("low forwarder must not panic"),
            RelayIngressLoopExit::ReceiverClosed(RelayReceiverKind::Low)
        ));
    }

    #[tokio::test]
    async fn real_inner_ingress_retry_preserves_a_copies_and_bounds_b_service_rank() {
        const INNER_CAPACITY: usize = 3;
        let harness = iroha_core::sumeragi::SumeragiIngressTestHarness::new(INNER_CAPACITY);
        let handle = harness.handle();
        fill_real_inner_ingress(&handle, INNER_CAPACITY);

        let peer_a = sample_peer();
        let peer_b = sample_peer();
        let source_a = SumeragiRelaySource {
            class: SumeragiRelayClass::V2,
            via: peer_a.id().clone(),
        };
        let source_b = SumeragiRelaySource {
            class: SumeragiRelayClass::V2,
            via: peer_b.id().clone(),
        };
        let source_credits = SumeragiRelaySourceCredits::new(relay_geometry(2, 2, 1));
        let mut fixture_a = NetworkReplyRouteTestFixture::new(peer_a.id().clone());
        let mut fixture_b = NetworkReplyRouteTestFixture::new(peer_b.id().clone());
        let (a1, mut a1_outcome, a1_route) = prepared_v2_relay_work(
            peer_a.clone(),
            indexed_v2_vote_block_message(41, 0x41),
            &mut fixture_a,
            &source_credits,
            41,
        )
        .await;
        let (a2, a2_outcome, a2_route) = prepared_v2_relay_work(
            peer_a,
            indexed_v2_vote_block_message(42, 0x42),
            &mut fixture_a,
            &source_credits,
            42,
        )
        .await;
        let (b, b_outcome, b_route) = prepared_v2_relay_work(
            peer_b,
            indexed_v2_vote_block_message(43, 0x43),
            &mut fixture_b,
            &source_credits,
            43,
        )
        .await;

        let mut retained = FairRetainedQueue::new(8, 4);
        assert!(retained.push(source_a.clone(), a1).is_ok(), "retain A1");
        assert!(retained.push(source_a.clone(), a2).is_ok(), "retain A2");
        assert!(retained.push(source_b.clone(), b).is_ok(), "retain B");

        retry_next_exact_relay(&mut retained, &source_a, &handle, &a1_route);
        retry_next_exact_relay(&mut retained, &source_b, &handle, &b_route);
        assert!(matches!(
            a1_outcome.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));

        drain_real_inner_ingress(&harness, INNER_CAPACITY);

        finish_next_delivered_relay(&mut retained, &source_a, &handle, Some(&a2_route));
        drop(harness.pop_block().expect("release accepted A2"));

        finish_next_delivered_relay(&mut retained, &source_b, &handle, Some(&b_route));
        drop(harness.pop_block().expect("release accepted B"));

        finish_next_delivered_relay(&mut retained, &source_a, &handle, Some(&a1_route));
        drop(harness.pop_block().expect("release accepted A1"));

        assert_eq!(
            a2_outcome.await.expect("A2 completion remains connected"),
            SumeragiRelayTerminalOutcome::Delivered
        );
        assert_eq!(
            b_outcome.await.expect("B completion remains connected"),
            SumeragiRelayTerminalOutcome::Delivered
        );
        assert_eq!(
            a1_outcome.await.expect("A1 completion remains connected"),
            SumeragiRelayTerminalOutcome::Delivered
        );
        assert!(retained.is_empty());
    }

    #[tokio::test]
    async fn worker_scheduler_bounds_every_ordinary_lane_under_continuous_high_backlog() {
        let ordinary_lane_count = RELAY_ORDINARY_RECEIVERS.len();
        let high_messages = RELAY_HIGH_BURST * ordinary_lane_count;
        let service_bound = (RELAY_HIGH_BURST + 1) * ordinary_lane_count;
        let (high_tx, high_rx) = mpsc::channel(high_messages);
        let (payload_tx, payload_rx) = mpsc::channel(1);
        let (chunk_tx, chunk_rx) = mpsc::channel(1);
        let (low_tx, low_rx) = mpsc::channel(1);

        for id in 0..high_messages {
            high_tx
                .try_send(u16::try_from(id).expect("test message id fits in u16"))
                .expect("high-priority backlog fits its queue");
        }
        payload_tx.try_send(10_001).expect("enqueue payload work");
        chunk_tx.try_send(10_002).expect("enqueue chunk work");
        low_tx.try_send(10_003).expect("enqueue low work");

        let mut receivers =
            FairRelayReceivers::new(high_rx, payload_rx, chunk_rx, low_rx, RELAY_HIGH_BURST);
        let mut payload_rank = None;
        let mut chunk_rank = None;
        let mut low_rank = None;
        let mut high_served = 0;

        for rank in 1..=service_bound {
            let (kind, _message) = receivers.recv().await.expect("queued relay work");
            match kind {
                RelayReceiverKind::High => high_served += 1,
                RelayReceiverKind::Payload => {
                    payload_rank.get_or_insert(rank);
                }
                RelayReceiverKind::Chunk => {
                    chunk_rank.get_or_insert(rank);
                }
                RelayReceiverKind::Low => {
                    low_rank.get_or_insert(rank);
                }
            }
        }

        assert_eq!(payload_rank, Some(RELAY_HIGH_BURST + 1));
        assert_eq!(chunk_rank, Some(2 * (RELAY_HIGH_BURST + 1)));
        assert_eq!(low_rank, Some(service_bound));
        assert_eq!(high_served, high_messages);

        // Keep all senders alive through the assertions: the bound above is caused by the
        // scheduler, not by high-lane closure or exhaustion detection.
        drop((high_tx, payload_tx, chunk_tx, low_tx));
    }

    #[tokio::test]
    async fn shared_scheduler_bounds_chunk_and_low_under_continuous_payload_backlog() {
        let (_high_tx, high_rx) = mpsc::channel(1);
        let (payload_tx, payload_rx) = mpsc::channel(64);
        let (chunk_tx, chunk_rx) = mpsc::channel(1);
        let (low_tx, low_rx) = mpsc::channel(1);
        for id in 0..64 {
            payload_tx.try_send(id).expect("enqueue payload work");
        }
        chunk_tx.try_send(64).expect("enqueue chunk work");
        low_tx.try_send(65).expect("enqueue low work");
        let mut receivers =
            FairRelayReceivers::new(high_rx, payload_rx, chunk_rx, low_rx, RELAY_HIGH_BURST);

        let mut order = Vec::new();
        for _ in 0..4 {
            let (kind, _message) = receivers.recv().await.expect("queued relay work");
            order.push(kind);
        }

        assert_eq!(
            order,
            [
                RelayReceiverKind::Payload,
                RelayReceiverKind::Chunk,
                RelayReceiverKind::Low,
                RelayReceiverKind::Payload,
            ]
        );
    }

    #[tokio::test]
    async fn worker_scheduler_drains_closed_lanes_and_stops_only_when_all_are_closed() {
        let (high_tx, high_rx) = mpsc::channel(1);
        let (payload_tx, payload_rx) = mpsc::channel(1);
        let (chunk_tx, chunk_rx) = mpsc::channel(1);
        let (low_tx, low_rx) = mpsc::channel(1);
        high_tx.try_send(1).expect("enqueue high work");
        chunk_tx.try_send(2).expect("enqueue chunk work");
        drop((high_tx, payload_tx, chunk_tx, low_tx));
        let mut receivers = FairRelayReceivers::new(high_rx, payload_rx, chunk_rx, low_rx, 1);

        assert_eq!(receivers.recv().await, Some((RelayReceiverKind::High, 1)));
        assert_eq!(receivers.recv().await, Some((RelayReceiverKind::Chunk, 2)));
        assert_eq!(receivers.recv().await, None);
    }

    #[tokio::test]
    async fn relay_ingress_forwards_chunk_and_low_with_continuous_payload_backlog() {
        let (high_tx, high_rx) = mpsc::channel(1);
        let (payload_tx, payload_rx) = mpsc::channel(64);
        let (chunk_tx, chunk_rx) = mpsc::channel(1);
        let (low_tx, low_rx) = mpsc::channel(1);
        let (work_high_tx, _work_high_rx) = mpsc::channel(1);
        let (work_payload_tx, _work_payload_rx) = mpsc::channel(1);
        let (work_chunk_tx, mut work_chunk_rx) = mpsc::channel(1);
        let (work_low_tx, mut work_low_rx) = mpsc::channel(1);
        let keypair = KeyPair::random();
        let peer = Peer::new(
            "127.0.0.1:0".parse().expect("socket address"),
            keypair.public_key().clone(),
        );
        let work = || RelayWorkItem::new(peer.clone(), iroha_core::NetworkMessage::Health, 0);
        for _ in 0..64 {
            payload_tx
                .try_send(work())
                .expect("payload backlog fits its ingress queue");
        }
        chunk_tx.try_send(work()).expect("enqueue chunk work");
        low_tx.try_send(work()).expect("enqueue low work");

        let ingress = tokio::spawn(async move {
            drive_network_relay_ingress(
                high_rx,
                payload_rx,
                chunk_rx,
                low_rx,
                &work_high_tx,
                &work_payload_tx,
                &work_chunk_tx,
                &work_low_tx,
            )
            .await
        });

        tokio::time::timeout(Duration::from_millis(100), work_chunk_rx.recv())
            .await
            .expect("chunk lane must reach its worker queue within the service bound")
            .expect("chunk worker queue remains open");
        tokio::time::timeout(Duration::from_millis(100), work_low_rx.recv())
            .await
            .expect("low lane must reach its worker queue within the service bound")
            .expect("low worker queue remains open");

        drop(high_tx);
        let exit = tokio::time::timeout(Duration::from_millis(100), ingress)
            .await
            .expect("closing one ingress lane must stop the ingress loop")
            .expect("ingress task must not panic");
        assert_eq!(
            exit,
            RelayIngressLoopExit::ReceiverClosed(RelayReceiverKind::High)
        );

        drop((payload_tx, chunk_tx, low_tx));
    }

    #[tokio::test]
    async fn relay_ingress_retains_exact_item_while_worker_lane_is_full() {
        let (high_tx, high_rx) = mpsc::channel(1);
        let (payload_tx, payload_rx) = mpsc::channel(1);
        let (chunk_tx, chunk_rx) = mpsc::channel(1);
        let (low_tx, low_rx) = mpsc::channel(1);
        let (work_high_tx, _work_high_rx) = mpsc::channel(1);
        let (work_payload_tx, mut work_payload_rx) = mpsc::channel(1);
        let (work_chunk_tx, _work_chunk_rx) = mpsc::channel(1);
        let (work_low_tx, _work_low_rx) = mpsc::channel(1);
        let keypair = KeyPair::random();
        let peer = Peer::new(
            "127.0.0.1:0".parse().expect("socket address"),
            keypair.public_key().clone(),
        );

        work_payload_tx
            .try_send(RelayWorkItem::new(
                peer.clone(),
                iroha_core::NetworkMessage::Health,
                1,
            ))
            .expect("prefill payload worker queue");
        payload_tx
            .try_send(RelayWorkItem::new(
                peer,
                iroha_core::NetworkMessage::Health,
                99,
            ))
            .expect("enqueue retained payload item");

        let ingress = tokio::spawn(async move {
            drive_network_relay_ingress(
                high_rx,
                payload_rx,
                chunk_rx,
                low_rx,
                &work_high_tx,
                &work_payload_tx,
                &work_chunk_tx,
                &work_low_tx,
            )
            .await
        });

        let first = work_payload_rx
            .recv()
            .await
            .expect("prefilled item remains");
        assert_eq!(first.payload_bytes, 1);
        let retained = tokio::time::timeout(Duration::from_millis(100), work_payload_rx.recv())
            .await
            .expect("retained item must be admitted after capacity opens")
            .expect("payload worker queue remains open");
        assert_eq!(retained.payload_bytes, 99);

        drop(high_tx);
        let exit = tokio::time::timeout(Duration::from_millis(100), ingress)
            .await
            .expect("closing one ingress lane must stop the ingress loop")
            .expect("ingress task must not panic");
        assert_eq!(
            exit,
            RelayIngressLoopExit::ReceiverClosed(RelayReceiverKind::High)
        );
        drop((payload_tx, chunk_tx, low_tx));
    }

    #[tokio::test]
    async fn relay_ingress_requests_restart_when_receiver_closes() {
        let (_high_tx, high_rx) = mpsc::channel(1);
        let (payload_tx, payload_rx) = mpsc::channel(1);
        let (chunk_tx, chunk_rx) = mpsc::channel(1);
        let (low_tx, low_rx) = mpsc::channel(1);
        let (work_high_tx, _work_high_rx) = mpsc::channel(1);
        let (work_payload_tx, _work_payload_rx) = mpsc::channel(1);
        let (work_chunk_tx, _work_chunk_rx) = mpsc::channel(1);
        let (work_low_tx, _work_low_rx) = mpsc::channel(1);

        drop(payload_tx);
        let exit = tokio::time::timeout(
            Duration::from_millis(100),
            drive_network_relay_ingress(
                high_rx,
                payload_rx,
                chunk_rx,
                low_rx,
                &work_high_tx,
                &work_payload_tx,
                &work_chunk_tx,
                &work_low_tx,
            ),
        )
        .await
        .expect("relay ingress should notice closed receiver");

        assert_eq!(
            exit,
            RelayIngressLoopExit::ReceiverClosed(RelayReceiverKind::Payload)
        );

        drop(chunk_tx);
        drop(low_tx);
    }

    #[tokio::test]
    async fn relay_ingress_requests_restart_when_worker_queue_closes() {
        let (_high_tx, high_rx) = mpsc::channel(1);
        let (payload_tx, payload_rx) = mpsc::channel(1);
        let (chunk_tx, chunk_rx) = mpsc::channel(1);
        let (low_tx, low_rx) = mpsc::channel(1);
        let (work_high_tx, _work_high_rx) = mpsc::channel(1);
        let (work_payload_tx, work_payload_rx) = mpsc::channel(1);
        let (work_chunk_tx, _work_chunk_rx) = mpsc::channel(1);
        let (work_low_tx, _work_low_rx) = mpsc::channel(1);

        drop(work_payload_rx);
        let keypair = KeyPair::random();
        payload_tx
            .try_send(RelayWorkItem::new(
                Peer::new(
                    "127.0.0.1:0".parse().expect("socket address"),
                    keypair.public_key().clone(),
                ),
                iroha_core::NetworkMessage::Health,
                0,
            ))
            .expect("enqueue payload message");

        let exit = tokio::time::timeout(
            Duration::from_millis(100),
            drive_network_relay_ingress(
                high_rx,
                payload_rx,
                chunk_rx,
                low_rx,
                &work_high_tx,
                &work_payload_tx,
                &work_chunk_tx,
                &work_low_tx,
            ),
        )
        .await
        .expect("relay ingress should notice closed worker queue");

        assert_eq!(
            exit,
            RelayIngressLoopExit::WorkerClosed(RelayReceiverKind::Payload)
        );

        drop(chunk_tx);
        drop(low_tx);
    }
}

#[cfg(feature = "telemetry")]
mod metrics_bootstrap {
    #[allow(unused_imports)]
    use super::*;
    use serial_test::serial;
    use std::sync::Arc;

    #[test]
    #[serial]
    fn init_global_metrics_handle_is_idempotent() {
        let first = super::init_global_metrics_handle(false);
        let second = super::init_global_metrics_handle(false);
        assert!(Arc::ptr_eq(&first, &second));
    }
}

mod cli_args {
    #[allow(unused_imports)]
    use super::*;

    #[test]
    fn whitespace_only_arguments_are_ignored() {
        let parsed = parse_args_from(vec![
            OsString::from("irohad"),
            OsString::from(" "),
            OsString::from("--trace-config"),
        ]);

        assert!(parsed.startup.trace_config);
    }

    #[test]
    fn surrounding_whitespace_is_trimmed() {
        let parsed = parse_args_from(vec![
            OsString::from("irohad"),
            OsString::from("   --trace-config  "),
        ]);

        assert!(parsed.startup.trace_config);
    }

    #[test]
    fn meaningful_arguments_are_preserved() {
        let parsed = parse_args_from(vec![
            OsString::from("irohad"),
            OsString::from("--config"),
            OsString::from("config.toml"),
        ]);

        assert_eq!(
            parsed.config,
            Some(PathBuf::from("config.toml")),
            "config argument should remain untouched"
        );
    }
}
