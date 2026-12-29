type CapturedLocalReadProxyFailures = Arc<
    std::sync::Mutex<
        Vec<(
            SoracloudLocalReadRequest,
            String,
            iroha_core::soracloud_runtime::SoracloudRuntimeExecutionError,
        )>,
    >,
>;
type CapturedLocalReadReconcileRequests = Arc<
    std::sync::Mutex<
        Vec<(
            SoracloudLocalReadRequest,
            iroha_core::soracloud_runtime::SoracloudRuntimeExecutionError,
        )>,
    >,
>;

struct LocalReadRuntimeCaptures {
    proxy_failures: CapturedLocalReadProxyFailures,
    reconcile_requests: CapturedLocalReadReconcileRequests,
}

fn install_unavailable_local_read_runtime(
    app: &mut SharedAppState,
    local_peer_id: Option<String>,
    message: &'static str,
) -> LocalReadRuntimeCaptures {
    let captures = LocalReadRuntimeCaptures {
        proxy_failures: Arc::new(std::sync::Mutex::new(Vec::new())),
        reconcile_requests: Arc::new(std::sync::Mutex::new(Vec::new())),
    };
    Arc::get_mut(app)
        .expect("unique app state")
        .soracloud_runtime = Some(Arc::new(TestLocalReadRuntime {
        snapshot: iroha_core::soracloud_runtime::SoracloudRuntimeSnapshot::default(),
        state_dir: PathBuf::from("/tmp/test-soracloud-runtime"),
        local_peer_id,
        result: Err(
            iroha_core::soracloud_runtime::SoracloudRuntimeExecutionError::new(
                SoracloudRuntimeExecutionErrorKind::Unavailable,
                message,
            ),
        ),
        captured_requests: Arc::new(std::sync::Mutex::new(Vec::new())),
        captured_proxy_failures: Arc::clone(&captures.proxy_failures),
        captured_reconcile_requests: Arc::clone(&captures.reconcile_requests),
    }));
    captures
}

fn assert_captured_proxy_failure(
    captured: &CapturedLocalReadProxyFailures,
    request: &SoracloudLocalReadRequest,
    primary_peer_id: &String,
    message_fragment: &str,
) {
    let failures = captured.lock().expect("proxy failure capture lock");
    assert_eq!(failures.len(), 1);
    assert_eq!(failures[0].0.service_name, request.service_name);
    assert_eq!(failures[0].1, *primary_peer_id);
    assert_eq!(
        failures[0].2.kind,
        SoracloudRuntimeExecutionErrorKind::Unavailable
    );
    assert!(failures[0].2.message.contains(message_fragment));
}

fn assert_captured_reconcile_request(
    captured: &CapturedLocalReadReconcileRequests,
    request: &SoracloudLocalReadRequest,
    message_fragment: &str,
) {
    let requests = captured.lock().expect("reconcile capture lock");
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].0.service_name, request.service_name);
    assert_eq!(
        requests[0].1.kind,
        SoracloudRuntimeExecutionErrorKind::Unavailable
    );
    assert!(requests[0].1.message.contains(message_fragment));
}

fn assert_captured_versioned_reconcile_request(
    captured: &CapturedLocalReadReconcileRequests,
    request: &SoracloudLocalReadRequest,
    message_fragment: &str,
) {
    let requests = captured.lock().expect("reconcile capture lock");
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].0.service_name, request.service_name);
    assert_eq!(requests[0].0.service_version, request.service_version);
    assert_eq!(
        requests[0].1.kind,
        SoracloudRuntimeExecutionErrorKind::Unavailable
    );
    assert!(requests[0].1.message.contains(message_fragment));
}

fn generated_hf_incoming_primary_peer_id() -> String {
    PeerId::from(
        checked_torii_test_ed25519_keypair(
            0x70,
            "derive generated-HF incoming proxy primary fixture key",
        )
        .public_key()
        .clone(),
    )
    .to_string()
}

fn generated_hf_proxy_primary_peer_id() -> String {
    PeerId::from(
        checked_torii_test_ed25519_keypair(0x7a, "derive generated-HF proxy primary fixture key")
            .public_key()
            .clone(),
    )
    .to_string()
}

fn generated_hf_proxy_local_peer_id() -> String {
    PeerId::from(
        checked_torii_test_ed25519_keypair(0x7b, "derive generated-HF proxy local fixture key")
            .public_key()
            .clone(),
    )
    .to_string()
}

#[cfg(any(feature = "p2p_ws", feature = "connect"))]
struct OfflineManifestAuthorityFixture {
    app: SharedAppState,
    local_peer_id: PeerId,
    authoritative_validator: AccountId,
    authoritative_peer_id: PeerId,
}

#[cfg(any(feature = "p2p_ws", feature = "connect"))]
impl OfflineManifestAuthorityFixture {
    fn new() -> Self {
        let local_keypair =
            checked_torii_test_ed25519_keypair(0x58, "derive authoritative-lane local fixture key");
        let authoritative_validator_keypair = checked_torii_test_ed25519_keypair(
            0x5e,
            "derive authoritative-lane manifest validator fixture key",
        );
        let authoritative_keypair = checked_torii_test_keypair_from_seed_byte(
            0x5f,
            Algorithm::BlsNormal,
            "derive authoritative-lane manifest peer fixture key",
        );
        let local_peer_id = PeerId::from(local_keypair.public_key().clone());
        let authoritative_validator =
            AccountId::new(authoritative_validator_keypair.public_key().clone());
        let authoritative_peer_id = PeerId::from(authoritative_keypair.public_key().clone());

        let mut app = mk_app_state_for_tests();
        {
            let app_mut = Arc::get_mut(&mut app).expect("unique app state");
            let (online_tx, online_rx) =
                tokio::sync::watch::channel(std::collections::HashSet::new());
            online_tx
                .send(std::collections::HashSet::from([test_peer(
                    "127.0.0.1:10001",
                    &local_keypair,
                )]))
                .expect("online peers update should succeed");
            app_mut.online_peers = OnlinePeersProvider::new(online_rx);
            app_mut.local_peer_id = Some(local_peer_id.clone());
        }

        {
            let mut topology = app.state.commit_topology.block();
            topology.clear();
            topology.push(local_peer_id.clone());
            topology.push(authoritative_peer_id.clone());
            topology.commit();
        }
        {
            let app_mut = Arc::get_mut(&mut app).expect("unique app state");
            let state = Arc::get_mut(&mut app_mut.state).expect("unique state");
            ensure_runtime_peer_binding_for_test(
                state,
                &authoritative_validator,
                &authoritative_keypair,
                "authoritative",
            );
        }

        Self {
            app,
            local_peer_id,
            authoritative_validator,
            authoritative_peer_id,
        }
    }

    fn install_direct_manifest(&mut self) {
        let app = Arc::get_mut(&mut self.app).expect("unique app state");
        let state = Arc::get_mut(&mut app.state).expect("unique state");
        install_lane_manifest_registry_for_test(
            state,
            &[(
                LaneId::SINGLE,
                vec![(
                    self.authoritative_validator.clone(),
                    self.authoritative_peer_id.clone(),
                )],
            )],
        );
    }

    fn install_http_bridge_manifest(&mut self) {
        let app = Arc::get_mut(&mut self.app).expect("unique app state");
        let state = Arc::get_mut(&mut app.state).expect("unique state");
        install_lane_manifest_registry_with_torii_urls_for_test(
            state,
            &[(
                LaneId::SINGLE,
                vec![(
                    self.authoritative_validator.clone(),
                    self.authoritative_peer_id.clone(),
                    Some("http://127.0.0.1:19080"),
                )],
            )],
        );
    }
}

torii_logical_case!(#[cfg(all(feature = "app_api", any(feature = "p2p_ws", feature = "connect")))] #[tokio::test] async torii_case_0356, "incoming_read_proxy_rejects_inactive_autoscale_range_lane_hint", "4b4388a6f4256727c02721e0311ba2d8fe5462debde5b19db7fde59186f306cd", "9aa83f1b6f2eb01a936b8b187df774a782b24100cd1436f0f5f80f6e572312fa", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let mut app = mk_app_state_for_tests(); let (inactive_lane, inactive_dataspace) = torii_routed_read_tests::configure_corrupt_inactive_autoscale_range_route_for_test( &mut app, ); let route = RoutingDecision::new(inactive_lane, inactive_dataspace); let response = incoming_read_proxy_response_for_route(app, route).await; assert_incoming_proxy_stale_route_rejection(&response, route); });

torii_logical_case!(#[cfg(all(feature = "app_api", any(feature = "p2p_ws", feature = "connect")))] #[tokio::test] async torii_case_0357, "incoming_read_proxy_rejects_future_created_autoscale_lane_hint", "4b4388a6f4256727c02721e0311ba2d8fe5462debde5b19db7fde59186f306cd", "3060109c0be02b79a926889d3509e496ed257d9ced0443dc5f950c8db6839c6f", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let mut app = mk_app_state_for_tests(); let (future_lane, future_dataspace) = torii_routed_read_tests::configure_future_created_autoscale_route_for_test(&mut app); let route = RoutingDecision::new(future_lane, future_dataspace); let response = incoming_read_proxy_response_for_route(app, route).await; assert_incoming_proxy_stale_route_rejection(&response, route); });

torii_logical_case!(#[cfg(all(feature = "app_api", any(feature = "p2p_ws", feature = "connect")))] #[tokio::test] async torii_case_0358, "incoming_verified_query_proxy_rejects_retired_lane_hint", "4b4388a6f4256727c02721e0311ba2d8fe5462debde5b19db7fde59186f306cd", "7cee9633b188c87a739e78ea1594f9857c810d7afdd68e94e220fba752d27971", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let app = mk_app_state_for_tests(); let route = RoutingDecision::new(LaneId::new(43), DataSpaceId::UNIVERSAL); let response = incoming_verified_query_proxy_response_for_route(app, route).await; assert_incoming_proxy_stale_route_rejection(&response, route); });

torii_logical_case!(#[cfg(all(feature = "app_api", any(feature = "p2p_ws", feature = "connect")))] #[tokio::test] async torii_case_0359, "incoming_verified_query_proxy_rejects_lane_dataspace_mismatch_hint", "4b4388a6f4256727c02721e0311ba2d8fe5462debde5b19db7fde59186f306cd", "9a955b0f3a4f42f7dd9f04456d9f9689992426f94c02d1b7f93480c503ef3eda", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let mut app = mk_app_state_for_tests(); configure_multiple_dataspace_routes_for_test(&mut app); let route = RoutingDecision::new(LaneId::new(1), DataSpaceId::UNIVERSAL); let response = incoming_verified_query_proxy_response_for_route(app, route).await; assert_incoming_proxy_stale_route_rejection(&response, route); });

torii_logical_case!(#[cfg(all(feature = "app_api", any(feature = "p2p_ws", feature = "connect")))] #[tokio::test] async torii_case_0360, "incoming_verified_query_proxy_rejects_inactive_autoscale_range_lane_hint", "4b4388a6f4256727c02721e0311ba2d8fe5462debde5b19db7fde59186f306cd", "af1b2376d1d580204331d2523fd174a71d2fcdc7ee5ee38837b88a5234d7b818", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let mut app = mk_app_state_for_tests(); let (inactive_lane, inactive_dataspace) = torii_routed_read_tests::configure_corrupt_inactive_autoscale_range_route_for_test( &mut app, ); let route = RoutingDecision::new(inactive_lane, inactive_dataspace); let response = incoming_verified_query_proxy_response_for_route(app, route).await; assert_incoming_proxy_stale_route_rejection(&response, route); });

torii_logical_case!(#[cfg(all(feature = "app_api", any(feature = "p2p_ws", feature = "connect")))] #[tokio::test] async torii_case_0361, "incoming_verified_query_proxy_rejects_future_created_autoscale_lane_hint", "4b4388a6f4256727c02721e0311ba2d8fe5462debde5b19db7fde59186f306cd", "a104a17d3e357ffebb42cb554fe529af8ad4fd63f780c10ddafa10fe46fdcfbb", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let mut app = mk_app_state_for_tests(); let (future_lane, future_dataspace) = torii_routed_read_tests::configure_future_created_autoscale_route_for_test(&mut app); let route = RoutingDecision::new(future_lane, future_dataspace); let response = incoming_verified_query_proxy_response_for_route(app, route).await; assert_incoming_proxy_stale_route_rejection(&response, route); });

torii_logical_case!(#[cfg(any(feature = "p2p_ws", feature = "connect"))] #[tokio::test] async torii_case_0362, "torii_proxy_candidate_peers_only_use_authoritative_peers", "42e816194f7ee842733bdff303cc95270ed276cc0830a2319136970b490ee7b5", "8b951a7838524c75037bd18930d1ec8a29cda092bb43ba2c855140d884e7b737", "012801149c386d09cf9cba429710b2c7e8c348b46a8e3840fbc8bda6276b0f83", 7 => { let local_keypair = checked_torii_test_ed25519_keypair(0x58, "derive authoritative-lane local fixture key"); let authoritative_validator_keypair = checked_torii_test_ed25519_keypair( 0x5e, "derive authoritative-lane manifest validator fixture key", ); let authoritative_keypair = checked_torii_test_keypair_from_seed_byte( 0x5f, Algorithm::BlsNormal, "derive authoritative-lane manifest peer fixture key", ); let fallback_keypair = checked_torii_test_ed25519_keypair( 0x60, "derive authoritative-lane fallback peer fixture key", ); let local_peer_id = PeerId::from(local_keypair.public_key().clone()); let authoritative_validator = AccountId::new(authoritative_validator_keypair.public_key().clone()); let authoritative_peer_id = PeerId::from(authoritative_keypair.public_key().clone()); let fallback_peer_id = PeerId::from(fallback_keypair.public_key().clone()); let mut app = mk_app_state_for_tests(); { let app_mut = Arc::get_mut(&mut app).expect("unique app state"); let (online_tx, online_rx) = tokio::sync::watch::channel(std::collections::HashSet::new()); let local_peer = test_peer("127.0.0.1:10001", &local_keypair); let authoritative_peer = Peer::new( "127.0.0.1:10002" .parse() .expect("valid authoritative address"), authoritative_keypair.public_key().clone(), ); let fallback_peer = test_peer("127.0.0.1:10003", &fallback_keypair); online_tx .send(std::collections::HashSet::from([ local_peer, authoritative_peer, fallback_peer, ])) .expect("online peers update should succeed"); app_mut.online_peers = OnlinePeersProvider::new(online_rx); app_mut.local_peer_id = Some(local_peer_id.clone()); } { let mut topology = app.state.commit_topology.block(); topology.clear(); topology.push(local_peer_id.clone()); topology.push(authoritative_peer_id.clone()); topology.commit(); } { let app_mut = Arc::get_mut(&mut app).expect("unique app state"); let state = Arc::get_mut(&mut app_mut.state).expect("unique state"); ensure_runtime_peer_binding_for_test( state, &authoritative_validator, &authoritative_keypair, "authoritative", ); install_lane_manifest_registry_for_test( state, &[( LaneId::SINGLE, vec![(authoritative_validator, authoritative_peer_id.clone())], )], ); } let route = RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL); let authoritative_without_local: Vec<_> = super::authoritative_lane_peers(app.as_ref(), route) .authoritative .into_iter() .filter(|peer_id| peer_id != &local_peer_id) .map(ToriiProxyCandidate::P2p) .collect(); let candidates = super::torii_proxy_candidate_peer_ids(app.as_ref(), &local_peer_id, route, None, &[]); assert_eq!( candidates.authoritative_count, authoritative_without_local.len() ); assert_eq!(candidates.peers, authoritative_without_local); assert_eq!(candidates.authoritative_total_count, 1); assert_eq!(candidates.offline_authoritative_count, 0); assert_eq!(candidates.bridge_authoritative_count, 0); assert!(candidates.unavailable_reason.is_none()); assert!( !candidates .peers .iter() .any(|candidate| candidate.peer_id() == &fallback_peer_id) ); });

torii_logical_case!(#[cfg(any(feature = "p2p_ws", feature = "connect"))] #[tokio::test] async torii_case_0363, "torii_proxy_candidate_peers_reject_future_created_autoscale_manifest_authority", "42e816194f7ee842733bdff303cc95270ed276cc0830a2319136970b490ee7b5", "2272fb694ec59bb4aff1b28086c57cfe903b041b33d33380e2766804c80be916", "751c6da05aca472c96cbe801f00ddec4e6a55f7541d275e33557f884b55a7fd0", 8 => { let local_keypair = checked_torii_test_ed25519_keypair( 0x61, "derive future-created candidate local fixture key", ); let authoritative_validator_keypair = checked_torii_test_ed25519_keypair( 0x62, "derive future-created candidate manifest validator fixture key", ); let authoritative_keypair = checked_torii_test_keypair_from_seed_byte( 0x63, Algorithm::BlsNormal, "derive future-created candidate manifest peer fixture key", ); let local_peer_id = PeerId::from(local_keypair.public_key().clone()); let authoritative_validator = AccountId::new(authoritative_validator_keypair.public_key().clone()); let authoritative_peer_id = PeerId::from(authoritative_keypair.public_key().clone()); let mut app = mk_app_state_for_tests(); let (future_lane, future_dataspace) = torii_routed_read_tests::configure_future_created_autoscale_route_for_test(&mut app); { let app_mut = Arc::get_mut(&mut app).expect("unique app state"); let (online_tx, online_rx) = tokio::sync::watch::channel(std::collections::HashSet::new()); online_tx .send(std::collections::HashSet::from([ test_peer("127.0.0.1:10001", &local_keypair), Peer::new( "127.0.0.1:10002" .parse() .expect("valid authoritative address"), authoritative_keypair.public_key().clone(), ), ])) .expect("online peers update should succeed"); app_mut.online_peers = OnlinePeersProvider::new(online_rx); app_mut.local_peer_id = Some(local_peer_id.clone()); let state = Arc::get_mut(&mut app_mut.state).expect("unique state"); ensure_runtime_peer_binding_for_test( state, &authoritative_validator, &authoritative_keypair, "authoritative", ); { let mut topology = state.commit_topology.block(); topology.clear(); topology.push(local_peer_id.clone()); topology.push(authoritative_peer_id.clone()); topology.commit(); } install_lane_manifest_registry_for_test( state, &[( future_lane, vec![(authoritative_validator, authoritative_peer_id.clone())], )], ); assert!( !state.is_lane_active_for_authority(future_lane), "fixture lane should remain inactive after manifest binding setup" ); } let route = RoutingDecision::new(future_lane, future_dataspace); assert!( super::authoritative_lane_peers(app.as_ref(), route) .authoritative .is_empty(), "future-created autoscale manifest bindings must not become proxy authority early" ); let candidates = super::torii_proxy_candidate_peer_ids(app.as_ref(), &local_peer_id, route, None, &[]); assert_eq!(candidates.authoritative_count, 0); assert_eq!(candidates.authoritative_total_count, 0); assert_eq!(candidates.offline_authoritative_count, 0); assert_eq!(candidates.bridge_authoritative_count, 0); assert!(candidates.peers.is_empty()); assert_eq!( candidates.unavailable_reason, Some(ToriiProxyUnavailableReason::MissingAuthoritativeBinding) ); });

torii_logical_case!(#[cfg(any(feature = "p2p_ws", feature = "connect"))] #[tokio::test] async torii_case_0364, "torii_proxy_candidate_peers_fail_closed_when_manifest_authoritative_peers_are_offline", "42e816194f7ee842733bdff303cc95270ed276cc0830a2319136970b490ee7b5", "ac2f6dfd5ce006310ff526e4206ee84785aff3dd14a475034d192d95d09ea75a", "b297eb40755636231d15f640623c98699614aeaf2a4beb8cb04dca0a89c9f49a", 6 => { let mut fixture = OfflineManifestAuthorityFixture::new(); fixture.install_direct_manifest(); let OfflineManifestAuthorityFixture { app, local_peer_id, authoritative_peer_id: _, authoritative_validator: _, } = fixture; let route = RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL); let candidates = super::torii_proxy_candidate_peer_ids(app.as_ref(), &local_peer_id, route, None, &[]); assert_eq!(candidates.authoritative_count, 0); assert_eq!(candidates.authoritative_total_count, 1); assert_eq!(candidates.offline_authoritative_count, 1); assert_eq!(candidates.bridge_authoritative_count, 0); assert!(candidates.peers.is_empty()); assert_eq!( candidates.unavailable_reason, Some(ToriiProxyUnavailableReason::AuthoritativePeersOffline) ); });

torii_logical_case!(#[cfg(any(feature = "p2p_ws", feature = "connect"))] #[tokio::test] async torii_case_0365, "torii_proxy_candidate_peers_bridge_to_offline_manifest_authority_when_torii_url_is_present", "42e816194f7ee842733bdff303cc95270ed276cc0830a2319136970b490ee7b5", "3d15a0e38b8bd93d884ff223188e97a5311af828d9efc23cfe1186afa4cb2128", "54c081c353fab445c32c684591b510be9dd186b56a31f0d030aa0e923ee7a971", 7 => { let mut fixture = OfflineManifestAuthorityFixture::new(); fixture.install_http_bridge_manifest(); let OfflineManifestAuthorityFixture { app, local_peer_id, authoritative_peer_id, authoritative_validator: _, } = fixture; let route = RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL); let candidates = super::torii_proxy_candidate_peer_ids(app.as_ref(), &local_peer_id, route, None, &[]); assert_eq!(candidates.authoritative_count, 1); assert_eq!(candidates.authoritative_total_count, 1); assert_eq!(candidates.offline_authoritative_count, 1); assert_eq!(candidates.bridge_authoritative_count, 1); assert_eq!( candidates.peers, vec![ToriiProxyCandidate::HttpBridge { peer_id: authoritative_peer_id.clone(), torii_url: "http://127.0.0.1:19080".to_owned(), }] ); assert!(candidates.unavailable_reason.is_none()); let proposal_height = app .state .latest_block_header_fast() .map_or(1, |header| header.height().get().saturating_add(1)); let exact_candidates = super::queue_plan_synced_proxy_candidate_peer_ids( app.as_ref(), &local_peer_id, route, std::slice::from_ref(&authoritative_peer_id), proposal_height, None, &[], false, ); assert_eq!( exact_candidates.peers, vec![ToriiProxyCandidate::HttpBridge { peer_id: authoritative_peer_id, torii_url: "http://127.0.0.1:19080".to_owned(), }], "proposal-bound exact authorities must retain their manifest HTTP bridge" ); });

torii_logical_case!(#[cfg(any(feature = "p2p_ws", feature = "connect"))] #[tokio::test] async torii_case_0366, "execute_torii_proxy_request_with_fallback_returns_route_unavailable_when_manifest_authoritative_peers_are_offline", "42e816194f7ee842733bdff303cc95270ed276cc0830a2319136970b490ee7b5", "e867456d02cc4d396af749a6ea12fc6995bbbeab471e87f1da079b24d1702f45", "fa77619d1f3e5441f9a2d8bee90e7b2714ef04021a252a8ba186a3458d4ad47b", 4 => { let mut fixture = OfflineManifestAuthorityFixture::new(); fixture.install_direct_manifest(); let OfflineManifestAuthorityFixture { app, local_peer_id: _, authoritative_peer_id: _, authoritative_validator: _, } = fixture; let route = RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL); let response = super::execute_torii_proxy_request_with_fallback( &app, route, ToriiProxyRequestKindV4::SignedQueryRouteScan { query_bytes: Vec::new(), expected_route: ToriiRouteHintV1::from(route), response_format: ToriiProxyResponseFormatV1::Norito, }, ) .await; assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE); assert_eq!( header_text(response.headers(), "x-iroha-reject-code"), Some("route_unavailable") ); let body = response_bytes(response, "collect error body").await; let envelope = norito::decode_from_bytes::<super::ErrorEnvelope>(&body).expect("decode error envelope"); assert_eq!(envelope.code(), "route_unavailable"); assert_eq!( envelope.message(), ToriiProxyUnavailableReason::AuthoritativePeersOffline.ingress_message(route) ); });

torii_logical_case!(#[cfg(any(feature = "p2p_ws", feature = "connect"))] #[tokio::test] async torii_case_0367, "torii_proxy_candidate_peers_fail_closed_when_bindings_are_missing", "42e816194f7ee842733bdff303cc95270ed276cc0830a2319136970b490ee7b5", "ddcc4080fa67bb305713bf37b26bd34e925ed465521ea893305b2adabf4144eb", "0cfb7304129fb1fadf29994330ee0e2365b889a4af9b039aaae486da5cc494d5", 7 => { let local_keypair = checked_torii_test_ed25519_keypair(0x58, "derive authoritative-lane local fixture key"); let fallback_keypair = checked_torii_test_ed25519_keypair( 0x60, "derive authoritative-lane fallback peer fixture key", ); let local_peer_id = PeerId::from(local_keypair.public_key().clone()); let fallback_peer_id = PeerId::from(fallback_keypair.public_key().clone()); let mut app = mk_app_state_for_tests(); { let app_mut = Arc::get_mut(&mut app).expect("unique app state"); let (online_tx, online_rx) = tokio::sync::watch::channel(std::collections::HashSet::new()); let local_peer = test_peer("127.0.0.1:10001", &local_keypair); let fallback_peer = test_peer("127.0.0.1:10002", &fallback_keypair); online_tx .send(std::collections::HashSet::from([local_peer, fallback_peer])) .expect("online peers update should succeed"); app_mut.online_peers = OnlinePeersProvider::new(online_rx); app_mut.local_peer_id = Some(local_peer_id.clone()); } let header = BlockHeader::new( NonZeroU64::new(1).expect("non-zero height"), None, None, None, 0, 0, ); let mut block = app.state.block(header); block .world .parameters .get_mut() .set_parameter(Parameter::Custom( SumeragiNposParameters::default().into_custom_parameter(), )); let mut peers = block.world.peers_mut_for_testing().transaction(); peers.clear(); peers.push(local_peer_id.clone()); peers.push(fallback_peer_id.clone()); peers.apply(); block.commit().expect("commit npos peer roster"); let route = RoutingDecision::new(LaneId::new(1), DataSpaceId::new(1)); let candidates = super::torii_proxy_candidate_peer_ids(app.as_ref(), &local_peer_id, route, None, &[]); assert!( super::authoritative_lane_peers(app.as_ref(), route) .authoritative .is_empty(), "non-core route should still have no local authoritative view" ); assert_eq!(candidates.authoritative_count, 0); assert_eq!(candidates.authoritative_total_count, 0); assert_eq!(candidates.offline_authoritative_count, 0); assert_eq!(candidates.bridge_authoritative_count, 0); assert!(candidates.peers.is_empty()); assert_eq!( candidates.unavailable_reason, Some(ToriiProxyUnavailableReason::MissingAuthoritativeBinding) ); });

torii_logical_case!(#[cfg(any(feature = "p2p_ws", feature = "connect"))] #[tokio::test] async torii_case_0368, "torii_proxy_candidates_exclude_self_sender_visited_and_fail_closed_when_exhausted", "42e816194f7ee842733bdff303cc95270ed276cc0830a2319136970b490ee7b5", "89f02bb877979b8d13f1738fe22f8e0c255e4578d45a033e477dd728b5655aaf", "3f2e6121be1553919d8ae70fbf611a4d2071041943fb709ff46c0f518aba3732", 10 => { let local_keypair = checked_torii_test_ed25519_keypair(0x58, "derive authoritative-lane local fixture key"); let authoritative_validator_keypair = checked_torii_test_ed25519_keypair( 0x5e, "derive authoritative-lane manifest validator fixture key", ); let sender_validator_keypair = checked_torii_test_ed25519_keypair( 0x63, "derive authoritative-lane sender validator fixture key", ); let visited_validator_keypair = checked_torii_test_ed25519_keypair( 0x65, "derive authoritative-lane visited validator fixture key", ); let authoritative_keypair = checked_torii_test_keypair_from_seed_byte( 0x5f, Algorithm::BlsNormal, "derive authoritative-lane manifest peer fixture key", ); let sender_keypair = checked_torii_test_keypair_from_seed_byte( 0x64, Algorithm::BlsNormal, "derive authoritative-lane sender peer fixture key", ); let visited_keypair = checked_torii_test_keypair_from_seed_byte( 0x66, Algorithm::BlsNormal, "derive authoritative-lane visited peer fixture key", ); let local_peer_id = PeerId::from(local_keypair.public_key().clone()); let authoritative_validator = AccountId::new(authoritative_validator_keypair.public_key().clone()); let sender_validator = AccountId::new(sender_validator_keypair.public_key().clone()); let visited_validator = AccountId::new(visited_validator_keypair.public_key().clone()); let authoritative_peer_id = PeerId::from(authoritative_keypair.public_key().clone()); let sender_peer_id = PeerId::from(sender_keypair.public_key().clone()); let visited_peer_id = PeerId::from(visited_keypair.public_key().clone()); let mut app = mk_app_state_for_tests(); { let app_mut = Arc::get_mut(&mut app).expect("unique app state"); let (online_tx, online_rx) = tokio::sync::watch::channel(std::collections::HashSet::new()); online_tx .send(std::collections::HashSet::from([ test_peer("127.0.0.1:10001", &local_keypair), Peer::new( "127.0.0.1:10002" .parse() .expect("valid authoritative address"), authoritative_keypair.public_key().clone(), ), test_peer("127.0.0.1:10003", &sender_keypair), test_peer("127.0.0.1:10004", &visited_keypair), ])) .expect("online peers update should succeed"); app_mut.online_peers = OnlinePeersProvider::new(online_rx); app_mut.local_peer_id = Some(local_peer_id.clone()); } { let mut topology = app.state.commit_topology.block(); topology.clear(); topology.push(authoritative_peer_id.clone()); topology.commit(); } { let app_mut = Arc::get_mut(&mut app).expect("unique app state"); let state = Arc::get_mut(&mut app_mut.state).expect("unique state"); ensure_runtime_peer_binding_for_test( state, &authoritative_validator, &authoritative_keypair, "authoritative", ); ensure_runtime_peer_binding_for_test(state, &sender_validator, &sender_keypair, "sender"); ensure_runtime_peer_binding_for_test( state, &visited_validator, &visited_keypair, "visited", ); install_lane_manifest_registry_for_test( state, &[( LaneId::SINGLE, vec![ (authoritative_validator, authoritative_peer_id.clone()), (sender_validator, sender_peer_id.clone()), (visited_validator, visited_peer_id.clone()), ], )], ); } let route = RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL); let candidates = super::torii_proxy_candidate_peer_ids( app.as_ref(), &local_peer_id, route, Some(&sender_peer_id), std::slice::from_ref(&visited_peer_id), ); assert_eq!(candidates.authoritative_count, 1); assert_eq!( candidates.peers, vec![ToriiProxyCandidate::P2p(authoritative_peer_id.clone())] ); assert!( !candidates .peers .iter() .any(|candidate| candidate.peer_id() == &sender_peer_id) ); assert!( !candidates .peers .iter() .any(|candidate| candidate.peer_id() == &visited_peer_id) ); assert_eq!(candidates.loop_prevention_drops, 2); let local_fanout_request = ToriiProxyRequestV5 { schema_version: TORII_PROXY_REQUEST_VERSION_V5, request_id: Hash::new(b"local-nexus-fanout-cannot-target-self"), hop_count: 1, max_hops: TORII_PROXY_DEFAULT_MAX_HOPS, visited_peer_ids: vec![local_peer_id.clone()], request: ToriiProxyRequestKindV4::ReadFanout(super::torii_read_fanout_request( ToriiReadEndpointV1::AccountGet, ToriiFanoutRouteScopeV1::AllDataspaces, ToriiReadFanoutMergeV1::Account, vec![ALICE_ID.to_string()], None, Vec::new(), ToriiProxyResponseFormatV1::Json, )), }; let fanout_candidates = super::torii_proxy_candidate_peer_ids_for_request( app.as_ref(), &local_peer_id, route, None, &local_fanout_request.visited_peer_ids, &local_fanout_request, true, ) .expect("ordinary read fanout candidate selection"); assert!( fanout_candidates.peers.iter().all(|candidate| { !matches!(candidate, ToriiProxyCandidate::Local(_)) && candidate.peer_id() != &local_peer_id }), "an outbound local Nexus fanout leg must never re-enter local proxy delivery" ); let exhausted = super::torii_proxy_candidate_peer_ids( app.as_ref(), &local_peer_id, route, None, &[ authoritative_peer_id.clone(), sender_peer_id.clone(), visited_peer_id.clone(), ], ); assert!(exhausted.peers.is_empty()); assert_eq!(exhausted.authoritative_total_count, 3); assert_eq!(exhausted.loop_prevention_drops, 3); assert_eq!( exhausted.unavailable_reason, Some(ToriiProxyUnavailableReason::LoopPreventionExhausted) ); });

torii_logical_case!(#[cfg(all(feature = "app_api", any(feature = "p2p_ws", feature = "connect")))] #[tokio::test] async torii_case_0369, "local_nexus_read_fanout_completes_without_recursive_self_proxying", "4b4388a6f4256727c02721e0311ba2d8fe5462debde5b19db7fde59186f306cd", "f75fd77f2378c1c7494eecb20704e544468c9c2ac4e8ad1faec895f5572a63fa", "fd9c4d5e56d718bafe8166afe6b8c24f713e25aa375d7bdb8e65a1cbfc80914f", 1 => { let mut app = mk_app_state_for_tests_with_world(world_with_account(&ALICE_ID)); let local_peer_id = PeerId::from( checked_torii_test_ed25519_keypair(0x67, "derive local Nexus fanout peer fixture key") .public_key() .clone(), ); Arc::get_mut(&mut app) .expect("unique local Nexus fanout app") .local_peer_id = Some(local_peer_id.clone()); let request = ToriiProxyRequestV5 { schema_version: TORII_PROXY_REQUEST_VERSION_V5, request_id: Hash::new(b"local-nexus-fanout-terminates"), hop_count: 1, max_hops: TORII_PROXY_DEFAULT_MAX_HOPS, visited_peer_ids: vec![local_peer_id.clone()], request: ToriiProxyRequestKindV4::ReadFanout(super::torii_read_fanout_request( ToriiReadEndpointV1::AccountGet, ToriiFanoutRouteScopeV1::TargetAccount { account_id: ALICE_ID.to_string(), }, ToriiReadFanoutMergeV1::Account, vec![ALICE_ID.to_string()], None, Vec::new(), ToriiProxyResponseFormatV1::Json, )), }; let snapshot = tokio::time::timeout( Duration::from_secs(2), super::execute_torii_proxy_request_locally(&app, local_peer_id, request), ) .await .expect("local fanout must not recurse until timeout") .expect("local fanout snapshot"); assert_eq!(snapshot.status_code, StatusCode::OK.as_u16()); });

#[cfg(all(feature = "app_api", any(feature = "p2p_ws", feature = "connect")))]
#[tokio::test]
async fn incoming_torii_proxy_rejects_every_non_v5_schema_before_dispatch() {
    let app = mk_app_state_for_tests_with_world(world_with_account(&ALICE_ID));
    let route = RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL);
    for schema_version in [0, 1, 2, 3, 4, u16::MAX] {
        let request = ToriiProxyRequestV5 {
            schema_version,
            request_id: Hash::new(
                norito::to_bytes(&("reject-non-v5-torii-proxy-request", schema_version))
                    .expect("encode non-V5 request id"),
            ),
            hop_count: 1,
            max_hops: 3,
            visited_peer_ids: Vec::new(),
            request: ToriiProxyRequestKindV4::Read(super::torii_read_request(
                ToriiReadEndpointV1::AccountGet,
                route,
                vec![ALICE_ID.to_string()],
                None,
                Vec::new(),
            )),
        };

        let response = super::execute_incoming_torii_proxy_request(&app, request, None).await;
        assert_eq!(
            response.status(),
            StatusCode::BAD_REQUEST,
            "schema version {schema_version} must fail before dispatch"
        );
    }
}

torii_logical_case!(#[cfg(all(feature = "app_api", any(feature = "p2p_ws", feature = "connect")))] #[tokio::test] async torii_case_0370, "internal_torii_proxy_route_accepts_node_signed_requests", "4b4388a6f4256727c02721e0311ba2d8fe5462debde5b19db7fde59186f306cd", "6b4d904e43c90d3680d8cd2cb4060b4660caed24e173f9bb533a672897eff75b", "f7d449d5072c2c4b61b3ea8a089a6720e3d97687ec9cddd5a299c13c98adbabb", 4 => { use tower::ServiceExt as _; let mut app = mk_app_state_for_tests_with_world(world_with_account(&ALICE_ID)); let bridge_signer = checked_torii_test_ed25519_keypair( 0x67, "derive internal Torii HTTP bridge sender fixture key", ); let receiver_signer = checked_torii_test_ed25519_keypair( 0x68, "derive internal Torii HTTP bridge receiver fixture key", ); let sender_peer_id = PeerId::from(bridge_signer.public_key().clone()); let local_peer_id = PeerId::from(receiver_signer.public_key().clone()); Arc::get_mut(&mut app) .expect("unique app state") .torii_proxy_bridge_signer = bridge_signer.clone(); Arc::get_mut(&mut app) .expect("unique app state") .local_peer_id = Some(local_peer_id.clone()); { let mut topology = app.state.commit_topology.block(); topology.clear(); topology.push(local_peer_id.clone()); topology.push(sender_peer_id.clone()); topology.commit(); } let route = RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL); let proxy_request = ToriiProxyRequestV5 { schema_version: TORII_PROXY_REQUEST_VERSION_V5, request_id: Hash::new(b"internal-torii-proxy-read"), hop_count: 1, max_hops: 3, visited_peer_ids: vec![sender_peer_id], request: ToriiProxyRequestKindV4::Read(super::torii_read_request( ToriiReadEndpointV1::AccountGet, route, vec![ALICE_ID.to_string()], None, Vec::new(), )), }; let body = norito::to_bytes(&proxy_request).expect("encode proxied read"); let uri = TORII_INTERNAL_PROXY_HTTP_PATH .parse::<crate::Uri>() .expect("internal proxy URI"); let signed_headers = operator_signatures::signed_torii_proxy_request_headers( &bridge_signer, app.state.network_id_ref(), &local_peer_id, &crate::Method::POST, &uri, &body, ) .expect("target-bound Torii proxy signature headers"); let peer_layer = axum::middleware::from_fn_with_state::< _, _, (axum::extract::State<SharedAppState>, axum::extract::Request), >( app.clone(), operator_signatures::enforce_torii_proxy_peer_signature, ); let router = axum::Router::new() .route( TORII_INTERNAL_PROXY_HTTP_PATH, axum::routing::post(handler_internal_torii_proxy_request).layer(peer_layer), ) .with_state(app.clone()); let mut request = axum::http::Request::builder() .uri(TORII_INTERNAL_PROXY_HTTP_PATH) .method(axum::http::Method::POST) .body(axum::body::Body::from(body)) .expect("request"); request.headers_mut().insert( axum::http::header::CONTENT_TYPE, HeaderValue::from_static("application/x-norito"), ); request.headers_mut().insert( axum::http::header::ACCEPT, HeaderValue::from_static("application/x-norito"), ); request.headers_mut().extend(signed_headers); let response = router .clone() .oneshot(request) .await .expect("router response"); assert_eq!(response.status(), StatusCode::OK); assert_eq!( header_text(response.headers(), "x-iroha-routed-by"), Some("proxy") ); let body = response_bytes(response, "response body should be readable").await; let payload = std::str::from_utf8(&body).expect("JSON response body"); assert!(payload.contains(&ALICE_ID.to_string())); let untrusted_signer = checked_torii_test_ed25519_keypair( 0x6b, "derive untrusted internal Torii HTTP bridge sender fixture key", ); let untrusted_peer_id = PeerId::from(untrusted_signer.public_key().clone()); let untrusted_body = norito::to_bytes(&ToriiProxyRequestV5 { schema_version: TORII_PROXY_REQUEST_VERSION_V5, request_id: Hash::new(b"internal-torii-proxy-untrusted-peer"), hop_count: 1, max_hops: 3, visited_peer_ids: vec![untrusted_peer_id], request: ToriiProxyRequestKindV4::Read(super::torii_read_request( ToriiReadEndpointV1::AccountGet, route, vec![ALICE_ID.to_string()], None, Vec::new(), )), }) .expect("encode untrusted proxied read"); let untrusted_headers = operator_signatures::signed_torii_proxy_request_headers( &untrusted_signer, app.state.network_id_ref(), &local_peer_id, &crate::Method::POST, &uri, &untrusted_body, ) .expect("sign target-bound request from untrusted peer"); let mut untrusted_request = axum::http::Request::builder() .uri(TORII_INTERNAL_PROXY_HTTP_PATH) .method(axum::http::Method::POST) .body(axum::body::Body::from(untrusted_body)) .expect("untrusted request"); untrusted_request.headers_mut().insert( axum::http::header::CONTENT_TYPE, HeaderValue::from_static("application/x-norito"), ); untrusted_request.headers_mut().extend(untrusted_headers); let untrusted_response = router .oneshot(untrusted_request) .await .expect("untrusted peer response"); assert_eq!(untrusted_response.status(), StatusCode::FORBIDDEN); });

torii_logical_case!(#[cfg(all(feature = "app_api", any(feature = "p2p_ws", feature = "connect")))] #[tokio::test] async torii_case_0371, "internal_torii_proxy_route_rejects_unsigned_requests", "4b4388a6f4256727c02721e0311ba2d8fe5462debde5b19db7fde59186f306cd", "6be6e24538a07071af39010ec70647ffcea4ec5df0b63b0f1ac05bd95fdd6108", "be976c4414c695dccf02a90d57320619ed702078ff19ca6e003d44980d2a3403", 1 => { use tower::ServiceExt as _; let mut app = mk_app_state_for_tests_with_world(world_with_account(&ALICE_ID)); let local_peer_id = PeerId::from( checked_torii_test_ed25519_keypair( 0x69, "derive unsigned internal Torii proxy receiver fixture key", ) .public_key() .clone(), ); Arc::get_mut(&mut app) .expect("unsigned internal proxy fixture app must be uniquely owned") .local_peer_id = Some(local_peer_id); let peer_layer = axum::middleware::from_fn_with_state::< _, _, (axum::extract::State<SharedAppState>, axum::extract::Request), >( app.clone(), operator_signatures::enforce_torii_proxy_peer_signature, ); let router = axum::Router::new() .route( TORII_INTERNAL_PROXY_HTTP_PATH, axum::routing::post(handler_internal_torii_proxy_request).layer(peer_layer), ) .with_state(app.clone()); let body = norito::to_bytes(&ToriiProxyRequestV5 { schema_version: TORII_PROXY_REQUEST_VERSION_V5, request_id: Hash::new(b"internal-torii-proxy-read-unsigned"), hop_count: 1, max_hops: 3, visited_peer_ids: vec![PeerId::from( checked_torii_test_ed25519_keypair( 0x6a, "derive unsigned internal Torii proxy visited peer fixture key", ) .public_key() .clone(), )], request: ToriiProxyRequestKindV4::Read(super::torii_read_request( ToriiReadEndpointV1::AccountGet, RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL), vec![ALICE_ID.to_string()], None, Vec::new(), )), }) .expect("encode proxied read"); let response = router .oneshot( axum::http::Request::builder() .uri(TORII_INTERNAL_PROXY_HTTP_PATH) .method(axum::http::Method::POST) .header(axum::http::header::CONTENT_TYPE, "application/x-norito") .header(axum::http::header::ACCEPT, "application/x-norito") .body(axum::body::Body::from(body)) .expect("request"), ) .await .expect("router response"); assert_eq!(response.status(), StatusCode::UNAUTHORIZED); });

torii_logical_case!(#[cfg(feature = "app_api")] #[tokio::test] async torii_case_0372, "sorafs_por_proof_route_requires_fresh_path_bound_operator_signature", "d3373e39ce0c58f807b372caa20e479adf6252f9588d6cca4a1a12b63365a1ec", "970b8d5e57158ba76cf5bf407672f2e72e6675a2fd731ec9431da2d9383a612a", "35b56aadc89bef16111ab46d5edac6ca32e9195ebdfb085430176d0a78f0772a", 4 => { use std::net::{IpAddr, Ipv4Addr, SocketAddr}; use tower::ServiceExt as _; let app = mk_app_state_for_tests(); let signer = app.da_receipt_signer.clone(); let operator_layer = axum::middleware::from_fn_with_state::< _, _, (axum::extract::State<SharedAppState>, axum::extract::Request), >(app.clone(), operator_signatures::enforce_operator_access); let router = axum::Router::new() .route( "/v1/sorafs/capacity/por-proof", axum::routing::post(handler_post_sorafs_capacity_por_proof) .layer(operator_layer.clone()), ) .route( "/v1/sorafs/capacity/por-verdict", axum::routing::post(handler_post_sorafs_capacity_por_verdict).layer(operator_layer), ) .with_state(app); let body = br#"{"proof_b64":"not-base64%%"}"#.to_vec(); let remote = axum::extract::ConnectInfo(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 19_999)); let unsigned = axum::http::Request::builder() .uri("/v1/sorafs/capacity/por-proof") .method(axum::http::Method::POST) .header(axum::http::header::CONTENT_TYPE, "application/json") .extension(remote) .body(axum::body::Body::from(body.clone())) .expect("unsigned PoR request"); let unsigned_response = router .clone() .oneshot(unsigned) .await .expect("unsigned response"); assert_eq!(unsigned_response.status(), StatusCode::UNAUTHORIZED); let uri = "/v1/sorafs/capacity/por-proof" .parse::<crate::Uri>() .expect("PoR proof URI"); let signed_headers = operator_signatures::signed_request_headers( &signer, app.state.network_id_ref(), &crate::Method::POST, &uri, &body, ) .expect("signed PoR headers"); let signed_request = || { let mut request = axum::http::Request::builder() .uri(uri.clone()) .method(axum::http::Method::POST) .header(axum::http::header::CONTENT_TYPE, "application/json") .extension(remote) .body(axum::body::Body::from(body.clone())) .expect("signed PoR request"); request.headers_mut().extend(signed_headers.clone()); request }; let accepted_auth = router .clone() .oneshot(signed_request()) .await .expect("authenticated response"); assert_eq!(accepted_auth.status(), StatusCode::BAD_REQUEST); let replay = router .clone() .oneshot(signed_request()) .await .expect("replay response"); assert_eq!(replay.status(), StatusCode::UNAUTHORIZED); let mut cross_path = axum::http::Request::builder() .uri("/v1/sorafs/capacity/por-verdict") .method(axum::http::Method::POST) .header(axum::http::header::CONTENT_TYPE, "application/json") .extension(remote) .body(axum::body::Body::from(body)) .expect("cross-path PoR request"); cross_path.headers_mut().extend(signed_headers); let cross_path_response = router .oneshot(cross_path) .await .expect("cross-path response"); assert_eq!(cross_path_response.status(), StatusCode::UNAUTHORIZED); });

torii_logical_case!(#[cfg(any(feature = "p2p_ws", feature = "connect"))] #[tokio::test] async torii_case_0373, "forward_incoming_torii_proxy_request_returns_route_unavailable_when_hops_exhausted", "42e816194f7ee842733bdff303cc95270ed276cc0830a2319136970b490ee7b5", "301eb8e8a0f00d6dcf15bb35bbeb58825b55a586b0bb48b873a281eeca4fafaf", "9dea743dfdd4cb57536a29cf039501639038a8242d027a4e2aba444946667022", 2 => { let local_peer_id = PeerId::from( checked_torii_test_ed25519_keypair( 0x68, "derive internal Torii proxy local peer fixture key", ) .public_key() .clone(), ); let sender_peer_id = PeerId::from( checked_torii_test_ed25519_keypair( 0x6a, "derive internal Torii proxy sender peer fixture key", ) .public_key() .clone(), ); let mut app = mk_app_state_for_tests(); Arc::get_mut(&mut app) .expect("unique app state") .local_peer_id = Some(local_peer_id.clone()); let route = RoutingDecision::new(LaneId::new(1), DataSpaceId::new(1)); let response = super::forward_incoming_torii_proxy_request( &app, &sender_peer_id, route, &ToriiProxyRequestV5 { schema_version: TORII_PROXY_REQUEST_VERSION_V5, request_id: Hash::new(b"torii-proxy-hop-exhausted"), hop_count: 1, max_hops: 1, visited_peer_ids: vec![sender_peer_id.clone()], request: ToriiProxyRequestKindV4::SignedQueryRouteScan { query_bytes: Vec::new(), expected_route: ToriiRouteHintV1::from(route), response_format: ToriiProxyResponseFormatV1::Norito, }, }, ) .await; assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE); assert_eq!( header_text(response.headers(), "x-iroha-reject-code"), Some("route_unavailable") ); });

torii_logical_case!(#[cfg(any(feature = "p2p_ws", feature = "connect"))] #[tokio::test] async torii_case_0374, "forward_incoming_torii_proxy_request_reaches_authoritative_peer", "42e816194f7ee842733bdff303cc95270ed276cc0830a2319136970b490ee7b5", "17902a3981c7f0aae0053c2e8260afce7691be7528bb7d931ac18654de0a8617", "41e0ddf29527ef1e240f6091eae588f9202f8ae69f26568418051c2382c93b30", 2 => { let local_keypair = checked_torii_test_keypair_from_seed_byte( 0x6b, Algorithm::BlsNormal, "derive internal Torii forward local peer fixture key", ); let authoritative_keypair = checked_torii_test_keypair_from_seed_byte( 0x6c, Algorithm::BlsNormal, "derive internal Torii forward authoritative peer fixture key", ); let sender_keypair = checked_torii_test_keypair_from_seed_byte( 0x6d, Algorithm::BlsNormal, "derive internal Torii forward sender peer fixture key", ); let local_peer_id = PeerId::from(local_keypair.public_key().clone()); let authoritative_peer_id = PeerId::from(authoritative_keypair.public_key().clone()); let sender_peer_id = PeerId::from(sender_keypair.public_key().clone()); let authoritative_validator = checked_torii_test_account_id( 0x6e, "derive internal Torii forward authoritative validator fixture key", ); let sender_validator = checked_torii_test_account_id( 0x6f, "derive internal Torii forward sender validator fixture key", ); let mut app = mk_app_state_for_tests(); { let app_mut = Arc::get_mut(&mut app).expect("unique app state"); let (online_tx, online_rx) = tokio::sync::watch::channel(std::collections::HashSet::new()); online_tx .send(std::collections::HashSet::from([ test_peer("127.0.0.1:10001", &local_keypair), Peer::new( "127.0.0.1:10002" .parse() .expect("valid authoritative address"), authoritative_keypair.public_key().clone(), ), ])) .expect("online peers update should succeed"); app_mut.online_peers = OnlinePeersProvider::new(online_rx); app_mut.local_peer_id = Some(local_peer_id.clone()); app_mut.p2p = Some(iroha_core::IrohaNetwork::closed_for_tests()); } { let mut topology = app.state.commit_topology.block(); topology.clear(); topology.push(authoritative_peer_id.clone()); topology.commit(); } { let app_mut = Arc::get_mut(&mut app).expect("unique app state"); let state = Arc::get_mut(&mut app_mut.state).expect("unique state"); ensure_runtime_peer_binding_for_test( state, &authoritative_validator, &authoritative_keypair, "authoritative", ); ensure_runtime_peer_binding_for_test(state, &sender_validator, &sender_keypair, "sender"); install_lane_manifest_registry_for_test( state, &[( LaneId::SINGLE, vec![ (authoritative_validator, authoritative_peer_id.clone()), (sender_validator, sender_peer_id.clone()), ], )], ); } let route = RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL); let request_id = Hash::new(b"torii-proxy-forward-success"); let app_for_response = app.clone(); let authoritative_peer_for_response = authoritative_peer_id.clone(); let request_id_for_response = request_id.clone(); let response_task = tokio::spawn(async move { tokio::time::timeout(Duration::from_secs(1), async { loop { let pending = app_for_response.torii_proxy_pending.lock().await; if pending.contains_key(&( request_id_for_response, authoritative_peer_for_response.clone(), )) { break; } drop(pending); tokio::time::sleep(Duration::from_millis(10)).await; } }) .await .expect("forwarded Torii proxy request should become pending"); super::process_incoming_torii_proxy_response( &app_for_response, authoritative_peer_for_response, ToriiProxyResponseV1 { schema_version: TORII_PROXY_RESPONSE_VERSION_V1, request_id: request_id_for_response, response: ToriiProxyHttpResponseV1 { status_code: StatusCode::OK.as_u16(), headers: Vec::new(), body: b"forwarded-ok".to_vec(), }, }, ) .await; }); let response = super::forward_incoming_torii_proxy_request( &app, &sender_peer_id, route, &ToriiProxyRequestV5 { schema_version: TORII_PROXY_REQUEST_VERSION_V5, request_id, hop_count: 1, max_hops: 3, visited_peer_ids: vec![sender_peer_id.clone()], request: ToriiProxyRequestKindV4::SignedQueryRouteScan { query_bytes: Vec::new(), expected_route: ToriiRouteHintV1::from(route), response_format: ToriiProxyResponseFormatV1::Norito, }, }, ) .await; response_task .await .expect("proxy response task should complete"); assert_eq!(response.status(), StatusCode::OK); let body = response_bytes(response, "forwarded response body should be readable").await; assert_eq!(body.as_ref(), b"forwarded-ok"); });

torii_logical_case!(#[tokio::test] async torii_case_0375, "validate_incoming_soracloud_proxy_request_authority_accepts_generated_hf_primary", "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "6dc37c865912398b72262f95ad3f94cecd0c38627ae3e95b6b0ce045271c1d19", "66ddc27faaa2b034b4affd44550e65bc3c3da5c4b5da9839ff80bfc22fa7ec54", 1 => { let primary_peer_id = generated_hf_incoming_primary_peer_id(); let (world, service_name, service_version) = seed_generated_hf_public_world(&primary_peer_id); let mut app = mk_app_state_for_tests_with_world(world); install_unavailable_local_read_runtime( &mut app, Some(primary_peer_id), "authority validation test should not execute the runtime locally", ); let result = super::validate_incoming_soracloud_proxy_request_authority( &app, &sample_generated_hf_infer_request(service_name, service_version), ); assert!( result.is_ok(), "generated HF primary proxy request must validate" ); });

torii_logical_case!(#[tokio::test] async torii_case_0376, "validate_incoming_soracloud_proxy_request_authority_rejects_commitment_mismatch", "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "8092b8d995edca1624792c062d478f04e62daf41f0f52009c25b8763a98d467e", "06fd9701d63f674e78ee85e92c31449e8f889db2a2a111a3a253f5bbee0953a8", 2 => { let primary_peer_id = generated_hf_incoming_primary_peer_id(); let (world, service_name, service_version) = seed_generated_hf_public_world(&primary_peer_id); let mut app = mk_app_state_for_tests_with_world(world); install_unavailable_local_read_runtime( &mut app, Some(primary_peer_id), "commitment validation test should not execute the runtime locally", ); let mut request = sample_generated_hf_infer_request(service_name, service_version); request.request_commitment = Hash::new(b"forged-generated-hf-proxy-request"); let error = super::validate_incoming_soracloud_proxy_request_authority(&app, &request) .expect_err("mismatched proxy request commitment must fail closed"); assert_eq!( error.kind, SoracloudRuntimeExecutionErrorKind::InvalidRequest ); assert!(error.message.contains("request commitment")); });

torii_logical_case!(#[tokio::test] async torii_case_0377, "validate_incoming_soracloud_proxy_request_authority_rejects_non_generated_hf", "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "8154931c2831390849bbffa7cf27a48b2b3506c2072704bc5deac8bef588655d", "23b779340c9982df16202bc9787ee3b9b33d5f485a3da5643b988dd2f16c4628", 2 => { let mut app = mk_app_state_for_tests_with_world(seed_public_soracloud_world()); install_unavailable_local_read_runtime( &mut app, Some( PeerId::from( checked_torii_test_ed25519_keypair( 0x72, "derive non-generated incoming proxy local fixture key", ) .public_key() .clone(), ) .to_string(), ), "authority validation test should not execute the runtime locally", ); let error = super::validate_incoming_soracloud_proxy_request_authority( &app, &sample_public_query_request("web_portal".to_owned(), "2026.02.0".to_owned()), ) .expect_err("non-generated public routes must be rejected over proxy"); assert_eq!( error.kind, SoracloudRuntimeExecutionErrorKind::InvalidRequest ); assert!( error .message .contains("generated HF `infer` query handlers") ); });

torii_logical_case!(#[tokio::test] async torii_case_0378, "validate_incoming_soracloud_proxy_request_authority_rejects_non_primary_peer", "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "9c7827f0c5cf2452a4c0a494794f424c80110c67e599deb593ab4815e643032a", "68721c3a736b2905c8097d1a02ca7d73b1ba12882801e68db65432d404ff4a1f", 2 => { let primary_peer_id = generated_hf_incoming_primary_peer_id(); let local_peer_id = PeerId::from( checked_torii_test_ed25519_keypair( 0x71, "derive generated-HF incoming proxy local fixture key", ) .public_key() .clone(), ) .to_string(); let (world, service_name, service_version) = seed_generated_hf_public_world(&primary_peer_id); let mut app = mk_app_state_for_tests_with_world(world); install_unavailable_local_read_runtime( &mut app, Some(local_peer_id), "authority validation test should not execute the runtime locally", ); let error = super::validate_incoming_soracloud_proxy_request_authority( &app, &sample_generated_hf_infer_request(service_name, service_version), ) .expect_err("non-primary peer must reject proxy execution"); assert_eq!(error.kind, SoracloudRuntimeExecutionErrorKind::Unavailable); assert!(error.message.contains("not the authoritative warm primary")); });

torii_logical_case!(#[tokio::test] async torii_case_0379, "incoming_proxy_authority_failure_requests_generated_hf_reconcile", "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "b9fffa3b3966b0c41f9cfd25da3fa206458d83b762494daf2a928230c78a33d7", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let primary_peer_id = generated_hf_incoming_primary_peer_id(); let (world, service_name, service_version) = seed_generated_hf_public_world(&primary_peer_id); let local_peer_id = active_generated_hf_replica_peer_id(&world, &service_name, &service_version); let mut app = mk_app_state_for_tests_with_world(world); let LocalReadRuntimeCaptures { reconcile_requests: captured_reconcile_requests, .. } = install_unavailable_local_read_runtime( &mut app, Some(local_peer_id), "incoming authority failure test should not execute the runtime locally", ); let request = sample_generated_hf_infer_request(service_name, service_version); let error = super::validate_incoming_soracloud_proxy_request_authority(&app, &request) .expect_err("non-primary peer must reject proxy execution"); super::handle_incoming_soracloud_generated_hf_proxy_authority_failure(&app, &request, &error); assert_captured_versioned_reconcile_request( &captured_reconcile_requests, &request, "not the authoritative warm primary", ); });

torii_logical_case!(#[tokio::test] async torii_case_0380, "incoming_proxy_forward_failure_reports_remote_primary_health_and_requests_reconcile_once", "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "728f43a81addba00c6a211341f9e47d708ab6ecf07fff7a81121c36e9d07672a", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let primary_peer_id = generated_hf_incoming_primary_peer_id(); let (world, service_name, service_version) = seed_generated_hf_public_world(&primary_peer_id); let local_peer_id = active_generated_hf_replica_peer_id(&world, &service_name, &service_version); let mut app = mk_app_state_for_tests_with_world(world); let LocalReadRuntimeCaptures { proxy_failures: captured_proxy_failures, reconcile_requests: captured_reconcile_requests, } = install_unavailable_local_read_runtime( &mut app, Some(local_peer_id), "incoming forward failure test should not execute the runtime locally", ); Arc::get_mut(&mut app).expect("unique app state").p2p = Some(iroha_core::IrohaNetwork::closed_for_tests()); let request = sample_generated_hf_infer_request(service_name, service_version); let incoming_request = SoracloudLocalReadProxyRequestV1 { schema_version: SORACLOUD_LOCAL_READ_PROXY_REQUEST_VERSION_V1, request_id: Hash::new(b"incoming-generated-hf-forward-failure"), request: request.clone(), }; let response_error = SoracloudRuntimeExecutionError::new( SoracloudRuntimeExecutionErrorKind::Unavailable, "replica forwarding to primary timed out", ); let app_for_response = app.clone(); let primary_peer_id_for_response: PeerId = primary_peer_id.parse().expect("valid primary peer id"); let response_task = tokio::spawn(async move { let request_id = tokio::time::timeout(Duration::from_secs(1), async { loop { if let Some(request_id) = app_for_response .soracloud_proxy_pending .lock() .await .keys() .next() .copied() { break request_id; } tokio::time::sleep(Duration::from_millis(10)).await; } }) .await .expect("forwarded proxy request should be pending before timeout"); super::process_incoming_soracloud_proxy_response( &app_for_response, primary_peer_id_for_response, SoracloudLocalReadProxyResponseV1 { schema_version: SORACLOUD_LOCAL_READ_PROXY_RESPONSE_VERSION_V1, request_id, outcome: SoracloudLocalReadProxyOutcomeV1::Err(response_error), }, ) .await; }); super::process_incoming_soracloud_proxy_request( app.clone(), iroha_core::IrohaNetwork::closed_for_tests(), Peer::new( "127.0.0.1:1337".parse().expect("valid peer address"), checked_torii_test_ed25519_keypair( 0x73, "derive generated-HF incoming proxy sender fixture key", ) .public_key() .clone(), ), incoming_request, ) .await; response_task .await .expect("proxy response task should succeed"); assert_captured_proxy_failure( &captured_proxy_failures, &request, &primary_peer_id, "timed out", ); assert_captured_versioned_reconcile_request( &captured_reconcile_requests, &request, "timed out", ); });

torii_logical_case!(#[tokio::test] async torii_case_0381, "resolve_incoming_soracloud_proxy_forward_target_returns_primary", "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "45b344453c7c946ea39105cbc02eda56416c5d42c18af996c2a76f8d4239cc4e", "5cd3823a3f95dd1e39d9c63d024d419b8465102c9dbbb33e19b80cbb17e6b914", 1 => { let primary_peer_id = generated_hf_incoming_primary_peer_id(); let (world, service_name, service_version) = seed_generated_hf_public_world(&primary_peer_id); let local_peer_id = active_generated_hf_replica_peer_id(&world, &service_name, &service_version); let mut app = mk_app_state_for_tests_with_world(world); install_unavailable_local_read_runtime( &mut app, Some(local_peer_id), "forward target resolution test should not execute the runtime locally", ); let request = sample_generated_hf_infer_request(service_name, service_version); let error = SoracloudRuntimeExecutionError::new( SoracloudRuntimeExecutionErrorKind::Unavailable, "local peer is no longer the authoritative warm primary", ); let forward_target = super::resolve_incoming_soracloud_proxy_forward_target(&app, &request, &error) .expect("non-primary generated-HF receiver should forward to primary"); assert_eq!(forward_target.to_string(), primary_peer_id); });

torii_logical_case!(#[tokio::test] async torii_case_0382, "resolve_incoming_soracloud_proxy_forward_target_rejects_unassigned_receiver", "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "dd60b333072f5604e43422b2b1f4832602c2c694b3b65c2215594bcdfd0e2e83", "c420a28c1e615b0088d83952e6f710b5975e09598b6644955fe53a98c583dc64", 1 => { let primary_peer_id = generated_hf_incoming_primary_peer_id(); let local_peer_id = PeerId::from( checked_torii_test_ed25519_keypair( 0x71, "derive generated-HF incoming proxy local fixture key", ) .public_key() .clone(), ) .to_string(); let (world, service_name, service_version) = seed_generated_hf_public_world(&primary_peer_id); let mut app = mk_app_state_for_tests_with_world(world); install_unavailable_local_read_runtime( &mut app, Some(local_peer_id), "unassigned receiver test should not execute the runtime locally", ); let request = sample_generated_hf_infer_request(service_name, service_version); let error = SoracloudRuntimeExecutionError::new( SoracloudRuntimeExecutionErrorKind::Unavailable, "local peer is no longer the authoritative warm primary", ); let forward_target = super::resolve_incoming_soracloud_proxy_forward_target(&app, &request, &error); assert!( forward_target.is_none(), "unassigned receivers must not act as generated-HF proxy intermediaries" ); });

torii_logical_case!(#[tokio::test] async torii_case_0383, "resolve_incoming_soracloud_proxy_forward_target_rejects_invalid_request", "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "533e0d4d490c372999d88435fd513f15f7f463b0ec0430fc43c94496632b447c", "b4971124e5d70d1e039f4fd84fb42080471814829120b62df88786ce572b56bd", 1 => { let primary_peer_id = generated_hf_incoming_primary_peer_id(); let (world, service_name, service_version) = seed_generated_hf_public_world(&primary_peer_id); let mut app = mk_app_state_for_tests_with_world(world); install_unavailable_local_read_runtime( &mut app, Some(primary_peer_id), "forward target resolution test should not execute the runtime locally", ); let request = sample_generated_hf_infer_request(service_name, service_version); let error = SoracloudRuntimeExecutionError::new( SoracloudRuntimeExecutionErrorKind::InvalidRequest, "proxy request commitment is invalid", ); let forward_target = super::resolve_incoming_soracloud_proxy_forward_target(&app, &request, &error); assert!(forward_target.is_none()); });

torii_logical_case!(#[tokio::test] async torii_case_0384, "soracloud_proxy_response_ignores_unexpected_responder_and_keeps_pending_request", "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "9b252efca9b74ad92e92537a43cb6193e5ca3b7bb7e82fe89f2f3f47443a1281", "3bbe5a45aea9bd6c6873b6c23d8edfff453af7f3c52f6d7d05643efc65815183", 5 => { let app = mk_app_state_for_tests(); let request_id = Hash::new(b"soracloud-proxy-unexpected-peer"); let expected_peer_id = PeerId::from( checked_torii_test_ed25519_keypair( 0x74, "derive Soracloud proxy expected responder fixture key", ) .public_key() .clone(), ); let responder_peer_id = PeerId::from( checked_torii_test_ed25519_keypair( 0x75, "derive Soracloud proxy unexpected responder fixture key", ) .public_key() .clone(), ); let (tx, rx) = tokio::sync::oneshot::channel(); let mut rx = Box::pin(rx); app.soracloud_proxy_pending.lock().await.insert( request_id, PendingSoracloudProxyRequest { sender: tx, expected_peer_id: expected_peer_id.clone(), request: sample_public_query_request("web_portal".to_owned(), "2026.02.0".to_owned()), }, ); super::process_incoming_soracloud_proxy_response( &app, responder_peer_id.clone(), SoracloudLocalReadProxyResponseV1 { schema_version: SORACLOUD_LOCAL_READ_PROXY_RESPONSE_VERSION_V1, request_id, outcome: SoracloudLocalReadProxyOutcomeV1::Ok( iroha_core::soracloud_runtime::SoracloudLocalReadResponse { response_bytes: b"unexpected".to_vec(), content_type: None, content_encoding: None, cache_control: None, bindings: Vec::new(), result_commitment: Hash::new(b"unexpected"), certified_by: iroha_data_model::soracloud::SoraCertifiedResponsePolicyV1::None, runtime_receipt: None, }, ), }, ) .await; assert!( tokio::time::timeout(Duration::from_millis(50), &mut rx) .await .is_err(), "unexpected responder must not complete the pending proxy request" ); assert!( app.soracloud_proxy_pending .lock() .await .contains_key(&request_id), "unexpected responder must not poison the pending proxy request" ); let replacement_response = iroha_core::soracloud_runtime::SoracloudLocalReadResponse { response_bytes: b"authoritative".to_vec(), content_type: None, content_encoding: None, cache_control: None, bindings: Vec::new(), result_commitment: Hash::new(b"authoritative"), certified_by: iroha_data_model::soracloud::SoraCertifiedResponsePolicyV1::None, runtime_receipt: None, }; super::process_incoming_soracloud_proxy_response( &app, expected_peer_id.clone(), SoracloudLocalReadProxyResponseV1 { schema_version: SORACLOUD_LOCAL_READ_PROXY_RESPONSE_VERSION_V1, request_id, outcome: SoracloudLocalReadProxyOutcomeV1::Ok(replacement_response.clone()), }, ) .await; let pending_result = app .soracloud_proxy_pending .lock() .await .contains_key(&request_id); assert!( !pending_result, "expected responder must resolve and clear the pending proxy request" ); match rx.await.expect("pending proxy request should resolve") { SoracloudLocalReadProxyOutcomeV1::Ok(delivered) => { assert_eq!( delivered.response_bytes, replacement_response.response_bytes ); assert_eq!( delivered.result_commitment, replacement_response.result_commitment ); } SoracloudLocalReadProxyOutcomeV1::Err(error) => { panic!("expected authoritative response, got error: {error:?}") } } });

torii_logical_case!(#[tokio::test] async torii_case_0385, "unexpected_assigned_proxy_responder_requests_generated_hf_reconcile", "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "e1900af9ec6b67238d4bd5b5b7b2b0b115248fa30d6d2585a9819c03b6c88cf0", "173e8a5dc30320c1e0127b487d38282f5eb41e524788b6f054bcfff824a1cf08", 1 => { let primary_peer_id = generated_hf_incoming_primary_peer_id(); let (world, service_name, service_version) = seed_generated_hf_public_world(&primary_peer_id); let unexpected_peer_id = active_generated_hf_replica_peer_id(&world, &service_name, &service_version); let mut app = mk_app_state_for_tests_with_world(world); let LocalReadRuntimeCaptures { reconcile_requests: captured_reconcile_requests, .. } = install_unavailable_local_read_runtime( &mut app, Some( PeerId::from( checked_torii_test_ed25519_keypair( 0x76, "derive generated-HF unexpected responder local fixture key", ) .public_key() .clone(), ) .to_string(), ), "unexpected responder reconcile test should not execute the runtime locally", ); let request = sample_generated_hf_infer_request(service_name, service_version); let request_id = Hash::new(b"generated-hf-unexpected-assigned-responder"); let (tx, _rx) = tokio::sync::oneshot::channel(); app.soracloud_proxy_pending.lock().await.insert( request_id, PendingSoracloudProxyRequest { sender: tx, expected_peer_id: primary_peer_id.parse().expect("valid primary peer id"), request: request.clone(), }, ); super::process_incoming_soracloud_proxy_response( &app, unexpected_peer_id .parse() .expect("valid assigned replica peer id"), SoracloudLocalReadProxyResponseV1 { schema_version: SORACLOUD_LOCAL_READ_PROXY_RESPONSE_VERSION_V1, request_id, outcome: SoracloudLocalReadProxyOutcomeV1::Ok( iroha_core::soracloud_runtime::SoracloudLocalReadResponse { response_bytes: b"unexpected-assigned-responder".to_vec(), content_type: None, content_encoding: None, cache_control: None, bindings: Vec::new(), result_commitment: Hash::new(b"unexpected-assigned-responder"), certified_by: iroha_data_model::soracloud::SoraCertifiedResponsePolicyV1::None, runtime_receipt: None, }, ), }, ) .await; assert!( app.soracloud_proxy_pending .lock() .await .contains_key(&request_id), "unexpected assigned responder must not poison the pending proxy request" ); assert_captured_reconcile_request( &captured_reconcile_requests, &request, "unexpected proxy responder", ); });

torii_logical_case!(#[tokio::test] async torii_case_0386, "soracloud_proxy_response_rejects_unsupported_schema", "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "04789a31667e3f3582857b60ee4f559541000fe73c879c9c716268a9252a39b7", "c35b223d8444dfdf110f6459b8a4e391cbb4c2c653361eca6655e95845b7547e", 2 => { let app = mk_app_state_for_tests(); let request_id = Hash::new(b"soracloud-proxy-unsupported-schema"); let responder_peer_id = PeerId::from( checked_torii_test_ed25519_keypair( 0x77, "derive Soracloud proxy unsupported schema responder fixture key", ) .public_key() .clone(), ); let (tx, rx) = tokio::sync::oneshot::channel(); app.soracloud_proxy_pending.lock().await.insert( request_id, PendingSoracloudProxyRequest { sender: tx, expected_peer_id: responder_peer_id.clone(), request: sample_public_query_request("web_portal".to_owned(), "2026.02.0".to_owned()), }, ); super::process_incoming_soracloud_proxy_response( &app, responder_peer_id, SoracloudLocalReadProxyResponseV1 { schema_version: SORACLOUD_LOCAL_READ_PROXY_RESPONSE_VERSION_V1 + 1, request_id, outcome: SoracloudLocalReadProxyOutcomeV1::Ok( iroha_core::soracloud_runtime::SoracloudLocalReadResponse { response_bytes: b"unexpected".to_vec(), content_type: None, content_encoding: None, cache_control: None, bindings: Vec::new(), result_commitment: Hash::new(b"unexpected"), certified_by: iroha_data_model::soracloud::SoraCertifiedResponsePolicyV1::None, runtime_receipt: None, }, ), }, ) .await; match rx.await.expect("pending proxy request should resolve") { SoracloudLocalReadProxyOutcomeV1::Err(error) => { assert_eq!(error.kind, SoracloudRuntimeExecutionErrorKind::Unavailable); assert!(error.message.contains("unsupported schema_version")); } SoracloudLocalReadProxyOutcomeV1::Ok(_) => { panic!("unsupported proxy schema must fail closed") } } });

torii_logical_case!(#[cfg(any(feature = "p2p_ws", feature = "connect"))] #[tokio::test] async torii_case_0387, "torii_proxy_network_message_dispatch_resolves_pending_response", "42e816194f7ee842733bdff303cc95270ed276cc0830a2319136970b490ee7b5", "5afcde6a730a39a3528ce751c4da3d431162acc0d2a8c2e77b11cad7206e2069", "5dd7e790445591337e7963621757196bfc3df8c5efc3e512e0ff598fdaa75644", 2 => { let app = mk_app_state_for_tests(); let request_id = Hash::new(b"torii-proxy-dispatch"); let responder_keypair = checked_torii_test_ed25519_keypair( 0x78, "derive Torii proxy response dispatcher responder fixture key", ); let responder_peer_id = PeerId::from(responder_keypair.public_key().clone()); let responder_peer = test_peer("127.0.0.1:1337", &responder_keypair); let expected_response = ToriiProxyHttpResponseV1 { status_code: StatusCode::ACCEPTED.as_u16(), headers: Vec::new(), body: b"torii-proxy-response".to_vec(), }; let (tx, rx) = tokio::sync::oneshot::channel(); app.torii_proxy_pending.lock().await.insert( (request_id, responder_peer_id), PendingToriiProxyRequest { sender: tx, max_body_bytes: usize::MAX, strict_queue_plan_synced: false, }, ); super::handle_torii_proxy_network_message( app.clone(), iroha_core::IrohaNetwork::closed_for_tests(), responder_peer, iroha_core::NetworkMessage::ToriiProxyResponse(Box::new(ToriiProxyResponseV1 { schema_version: TORII_PROXY_RESPONSE_VERSION_V1, request_id, response: expected_response.clone(), })), ) .await; assert_eq!( rx.await .expect("pending Torii proxy request should resolve"), expected_response ); assert!( !app.torii_proxy_pending .lock() .await .keys() .any(|(pending_request_id, _)| *pending_request_id == request_id), "Torii proxy response dispatcher must clear the pending request" ); });

torii_logical_case!(#[cfg(any(feature = "p2p_ws", feature = "connect"))] #[tokio::test] async torii_case_0388, "process_incoming_torii_proxy_response_marks_late_responses_once", "42e816194f7ee842733bdff303cc95270ed276cc0830a2319136970b490ee7b5", "ee38b23efc877942dd67d1321ebbc85be60b8fc55da2149b9cd311cf03f62bb7", "beec497d72e05b0a56dac039ac421cb6356a0d5466c19f80a8711945575b74c6", 2 => { let app = mk_app_state_for_tests(); let request_id = Hash::new(b"torii-proxy-late-response"); let responder_peer_id = PeerId::from( checked_torii_test_ed25519_keypair( 0x79, "derive Torii proxy late-response responder fixture key", ) .public_key() .clone(), ); super::mark_torii_proxy_request_completed(&app, request_id).await; let response = ToriiProxyResponseV1 { schema_version: TORII_PROXY_RESPONSE_VERSION_V1, request_id, response: ToriiProxyHttpResponseV1 { status_code: StatusCode::OK.as_u16(), headers: Vec::new(), body: b"late".to_vec(), }, }; super::process_incoming_torii_proxy_response(&app, responder_peer_id.clone(), response).await; { let completed = app.torii_proxy_completed.lock().await; assert!( completed .entries .get(&request_id) .is_some_and(|entry| entry.late_response_logged), "first late response should latch the one-time ignore marker" ); } super::process_incoming_torii_proxy_response( &app, responder_peer_id, ToriiProxyResponseV1 { schema_version: TORII_PROXY_RESPONSE_VERSION_V1, request_id, response: ToriiProxyHttpResponseV1 { status_code: StatusCode::OK.as_u16(), headers: Vec::new(), body: b"late-again".to_vec(), }, }, ) .await; assert!( app.torii_proxy_pending.lock().await.is_empty(), "late responses must not recreate pending state after completion" ); });

#[cfg(any(feature = "p2p_ws", feature = "connect"))]
#[test]
fn completed_torii_proxy_requests_are_fifo_bounded_and_ttl_pruned() {
    let request_id = |index: usize| {
        let mut bytes = [0_u8; Hash::LENGTH];
        bytes[..8].copy_from_slice(
            &u64::try_from(index)
                .expect("bounded completion-cache test index")
                .to_le_bytes(),
        );
        Hash::prehashed(bytes)
    };
    let now = Instant::now();
    let mut completed = CompletedToriiProxyRequests::default();
    for index in 0..=TORII_PROXY_COMPLETED_CAP {
        completed.record(request_id(index), now);
    }
    assert_eq!(completed.entries.len(), TORII_PROXY_COMPLETED_CAP);
    assert!(
        !completed.entries.contains_key(&request_id(0)),
        "capacity overflow must evict the oldest completed request"
    );
    assert!(
        completed
            .entries
            .contains_key(&request_id(TORII_PROXY_COMPLETED_CAP)),
        "capacity overflow must retain the newest completed request"
    );

    completed.prune(now + TORII_PROXY_COMPLETED_TTL);
    assert!(completed.entries.is_empty());
    assert!(completed.insertion_order.is_empty());
}

torii_logical_case!(#[tokio::test] async torii_case_0389, "soracloud_proxy_failure_reports_remote_primary_health", "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "63ed49d8f54ab93777930a03cd8fdcead1bfb60366a1fdbf916761de6069e63d", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let primary_peer_id = generated_hf_proxy_primary_peer_id(); let local_peer_id = generated_hf_proxy_local_peer_id(); let (world, service_name, service_version) = seed_generated_hf_public_world(&primary_peer_id); let mut app = mk_app_state_for_tests_with_world(world); let LocalReadRuntimeCaptures { proxy_failures: captured_proxy_failures, .. } = install_unavailable_local_read_runtime( &mut app, Some(local_peer_id), "proxy test should not execute the runtime locally", ); let request = sample_generated_hf_infer_request(service_name, service_version); let error = SoracloudRuntimeExecutionError::new( SoracloudRuntimeExecutionErrorKind::Unavailable, "proxy request timed out", ); super::report_soracloud_local_read_proxy_failure( &app, &request, &primary_peer_id.parse().expect("valid peer id"), &error, ); assert_captured_proxy_failure( &captured_proxy_failures, &request, &primary_peer_id, "timed out", ); });

torii_logical_case!(#[tokio::test] async torii_case_0390, "validate_generated_hf_proxy_response_authority_accepts_matching_receipt", "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "8f8d2b81f2996e35bfa094c42918ddc964bdf2b8c47de12590ac431e722482f8", "ad32831a74637e634af32ed36894e2e8b3155efa3ba432f4100359366b4a1d3f", 1 => { let primary_peer_id = generated_hf_proxy_primary_peer_id(); let (world, service_name, service_version) = seed_generated_hf_public_world(&primary_peer_id); let request = sample_generated_hf_infer_request(service_name, service_version); let app = mk_app_state_for_tests_with_world(world); let response = sample_generated_hf_proxy_response(&app, &request); let result = super::validate_generated_hf_proxy_response_authority( &app, &request, &primary_peer_id.parse().expect("valid peer id"), &response, ); assert!(result.is_ok(), "matching proxy receipt must validate"); });

torii_logical_case!(#[tokio::test] async torii_case_0391, "validate_generated_hf_proxy_response_authority_rejects_mismatched_receipt", "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "56898b98315951947b47479e0b4cfb1832bd5bc82786643d6266b53f649afbdc", "0c451082b8c49271b99d94f58df945ca9a65234c7ce36ee20d034ecf87704445", 2 => { let primary_peer_id = generated_hf_proxy_primary_peer_id(); let (world, service_name, service_version) = seed_generated_hf_public_world(&primary_peer_id); let request = sample_generated_hf_infer_request(service_name, service_version); let app = mk_app_state_for_tests_with_world(world); let mut response = sample_generated_hf_proxy_response(&app, &request); response .runtime_receipt .as_mut() .expect("generated HF proxy receipt") .selected_peer_id = Some( PeerId::from( checked_torii_test_ed25519_keypair( 0x7c, "derive generated-HF proxy mismatched receipt fixture key", ) .public_key() .clone(), ) .to_string(), ); let error = super::validate_generated_hf_proxy_response_authority( &app, &request, &primary_peer_id.parse().expect("valid peer id"), &response, ) .expect_err("mismatched proxy receipt must fail closed"); assert_eq!(error.kind, SoracloudRuntimeExecutionErrorKind::Unavailable); assert!(error.message.contains("receipt attribution")); });

torii_logical_case!(#[tokio::test] async torii_case_0392, "validate_generated_hf_proxy_response_authority_rejects_result_commitment_mismatch", "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "5ef89f6f8935bf3eae16dda74f6b525dc83b5fd8a881d8696fbaf04e39d53b1f", "8aa3ae72970daf647dea84b2ec13f999c7ca787afb591ed6e2590ea5ddc3fbf8", 2 => { let primary_peer_id = generated_hf_proxy_primary_peer_id(); let (world, service_name, service_version) = seed_generated_hf_public_world(&primary_peer_id); let request = sample_generated_hf_infer_request(service_name, service_version); let app = mk_app_state_for_tests_with_world(world); let mut response = sample_generated_hf_proxy_response(&app, &request); response .runtime_receipt .as_mut() .expect("generated HF proxy receipt") .result_commitment = Hash::new(b"mismatched-generated-hf-proxy-result"); let error = super::validate_generated_hf_proxy_response_authority( &app, &request, &primary_peer_id.parse().expect("valid peer id"), &response, ) .expect_err("receipt and response commitments must agree"); assert_eq!(error.kind, SoracloudRuntimeExecutionErrorKind::Unavailable); assert!(error.message.contains("response commitments")); });

torii_logical_case!(#[tokio::test] async torii_case_0393, "proxy_validation_failure_reports_remote_primary_health_and_requests_reconcile", "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "505eb9e71182ba849dd37f01d125d39b59b65176b7b49cc5f346c78956cadf18", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let primary_peer_id = generated_hf_proxy_primary_peer_id(); let local_peer_id = generated_hf_proxy_local_peer_id(); let (world, service_name, service_version) = seed_generated_hf_public_world(&primary_peer_id); let mut app = mk_app_state_for_tests_with_world(world); let LocalReadRuntimeCaptures { proxy_failures: captured_proxy_failures, reconcile_requests: captured_reconcile_requests, } = install_unavailable_local_read_runtime( &mut app, Some(local_peer_id), "validation failure test should not execute the runtime locally", ); let request = sample_generated_hf_infer_request(service_name, service_version); let mut response = sample_generated_hf_proxy_response(&app, &request); response .runtime_receipt .as_mut() .expect("generated HF proxy receipt") .selected_peer_id = Some( PeerId::from( checked_torii_test_ed25519_keypair( 0x7c, "derive generated-HF proxy mismatched receipt fixture key", ) .public_key() .clone(), ) .to_string(), ); let error = super::validate_generated_hf_proxy_response_authority( &app, &request, &primary_peer_id.parse().expect("valid peer id"), &response, ) .expect_err("mismatched proxy receipt must fail closed"); super::handle_soracloud_generated_hf_proxy_validation_failure( &app, &request, &primary_peer_id.parse().expect("valid peer id"), &error, ); assert_captured_proxy_failure( &captured_proxy_failures, &request, &primary_peer_id, "receipt attribution", ); assert_captured_reconcile_request( &captured_reconcile_requests, &request, "receipt attribution", ); });

torii_logical_case!(#[tokio::test] async torii_case_0394, "proxy_execution_failure_reports_remote_primary_health_and_requests_reconcile", "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "726a6e3677580cb60babb906223243d8a9cfaad74500ff250546965569a50afb", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let primary_peer_id = generated_hf_proxy_primary_peer_id(); let local_peer_id = generated_hf_proxy_local_peer_id(); let (world, service_name, service_version) = seed_generated_hf_public_world(&primary_peer_id); let mut app = mk_app_state_for_tests_with_world(world); let LocalReadRuntimeCaptures { proxy_failures: captured_proxy_failures, reconcile_requests: captured_reconcile_requests, } = install_unavailable_local_read_runtime( &mut app, Some(local_peer_id), "execution failure test should not execute the runtime locally", ); let request = sample_generated_hf_infer_request(service_name, service_version); let error = SoracloudRuntimeExecutionError::new( SoracloudRuntimeExecutionErrorKind::Unavailable, "primary proxy request timed out", ); super::handle_soracloud_generated_hf_proxy_execution_failure( &app, &request, &primary_peer_id.parse().expect("valid peer id"), &error, ); assert_captured_proxy_failure( &captured_proxy_failures, &request, &primary_peer_id, "timed out", ); assert_captured_reconcile_request(&captured_reconcile_requests, &request, "timed out"); });

torii_logical_case!(#[tokio::test] async torii_case_0395, "execute_soracloud_local_read_via_proxy_missing_p2p_does_not_blame_primary", "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "4e721be66866f17705bffd08bb51d73e8f9d5659da9252b6f4537eb20b0ded92", "d635d436aa73f8c02ae8e3e38754fe120afd3746b4fa9b662998522d596981a4", 3 => { let primary_peer_id = generated_hf_proxy_primary_peer_id(); let (world, service_name, service_version) = seed_generated_hf_public_world(&primary_peer_id); let local_peer_id = active_generated_hf_replica_peer_id(&world, &service_name, &service_version); let mut app = mk_app_state_for_tests_with_world(world); let LocalReadRuntimeCaptures { proxy_failures: captured_proxy_failures, reconcile_requests: captured_reconcile_requests, } = install_unavailable_local_read_runtime( &mut app, Some(local_peer_id), "missing-p2p proxy test should not execute the runtime locally", ); let request = sample_generated_hf_infer_request(service_name, service_version); let error = super::execute_soracloud_local_read_via_proxy( &app, primary_peer_id.parse().expect("valid peer id"), request.clone(), ) .await .expect_err("missing P2P network must fail closed"); assert_eq!(error.kind, SoracloudRuntimeExecutionErrorKind::Unavailable); assert!(error.message.contains("attached P2P network")); let proxy_failures = captured_proxy_failures .lock() .expect("proxy failure capture lock"); assert!( proxy_failures.is_empty(), "local proxy transport failure must not blame the authoritative primary" ); assert_captured_reconcile_request( &captured_reconcile_requests, &request, "attached P2P network", ); });

torii_logical_case!(#[tokio::test] async torii_case_0396, "soracloud_routing_failure_requests_generated_hf_reconcile", "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "e7123f805ae1207a3f2eaaec7a011905bb48402d76b2dc898e2ac8aa64a1c4d9", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let primary_peer_id = generated_hf_proxy_primary_peer_id(); let (world, service_name, service_version) = seed_generated_hf_public_world(&primary_peer_id); let mut app = mk_app_state_for_tests_with_world(world); let LocalReadRuntimeCaptures { reconcile_requests: captured_reconcile_requests, .. } = install_unavailable_local_read_runtime( &mut app, None, "routing failure test should not execute the runtime locally", ); let request = sample_generated_hf_infer_request(service_name, service_version); let error = SoracloudRuntimeExecutionError::new( SoracloudRuntimeExecutionErrorKind::Unavailable, "generated HF service has no warm authoritative primary host", ); super::maybe_request_soracloud_generated_hf_reconcile(&app, &request, &error); assert_captured_versioned_reconcile_request( &captured_reconcile_requests, &request, "warm authoritative primary", ); });

fn sccp_ingress_test_router_with_limit(
    app: SharedAppState,
    operator_max_body_bytes: usize,
) -> axum::Router {
    use axum::{Router, routing::post};

    seed_sccp_ingress_auth_account(&app);

    Router::new()
        .route(
            "/v1/bridge/proofs/submit",
            post(
                |axum::Extension(admission): axum::Extension<Arc<super::SccpSubmitAdmission>>,
                 _: axum::body::Bytes| async move {
                    admission.take().expect("take SCCP test admission");
                    StatusCode::NO_CONTENT
                },
            ),
        )
        .route(
            "/v1/bridge/messages",
            post(
                |axum::Extension(admission): axum::Extension<Arc<super::SccpSubmitAdmission>>,
                 _: axum::body::Bytes| async move {
                    admission.take().expect("take SCCP test admission");
                    StatusCode::NO_CONTENT
                },
            ),
        )
        .layer(axum::extract::DefaultBodyLimit::disable())
        .layer(axum::middleware::from_fn_with_state(
            super::SccpSubmitIngressState {
                app,
                operator_max_body_bytes,
            },
            super::enforce_sccp_submit_ingress,
        ))
}

fn sccp_ingress_test_router(app: SharedAppState) -> axum::Router {
    sccp_ingress_test_router_with_limit(app, usize::MAX)
}

fn sccp_ingress_echo_router_with_limit(
    app: SharedAppState,
    operator_max_body_bytes: usize,
) -> axum::Router {
    use axum::{Router, routing::post};

    seed_sccp_ingress_auth_account(&app);

    Router::new()
        .route(
            "/v1/bridge/proofs/submit",
            post(
                |axum::Extension(admission): axum::Extension<Arc<super::SccpSubmitAdmission>>,
                 body: axum::body::Bytes| async move {
                    admission.take().expect("take SCCP test admission");
                    body
                },
            ),
        )
        .route(
            "/v1/bridge/messages",
            post(
                |axum::Extension(admission): axum::Extension<Arc<super::SccpSubmitAdmission>>,
                 body: axum::body::Bytes| async move {
                    admission.take().expect("take SCCP test admission");
                    body
                },
            ),
        )
        .layer(axum::extract::DefaultBodyLimit::disable())
        .layer(axum::middleware::from_fn_with_state(
            super::SccpSubmitIngressState {
                app,
                operator_max_body_bytes,
            },
            super::enforce_sccp_submit_ingress,
        ))
}

fn sccp_body_that_must_not_be_polled() -> axum::body::Body {
    use std::task::Poll;

    let stream = futures::stream::poll_fn(
        |_context| -> Poll<Option<Result<axum::body::Bytes, std::io::Error>>> {
            panic!("rejected SCCP ingress polled the request body")
        },
    );
    axum::body::Body::from_stream(stream)
}

fn sccp_ingress_request(
    path: &str,
    body: axum::body::Body,
) -> axum::http::Request<axum::body::Body> {
    let mut request = axum::http::Request::builder()
        .method(axum::http::Method::POST)
        .uri(path)
        .header(axum::http::header::CONTENT_TYPE, "application/json")
        .body(body)
        .expect("valid SCCP ingress request");
    request
        .extensions_mut()
        .insert(crate::loopback_connect_info());
    request
}
