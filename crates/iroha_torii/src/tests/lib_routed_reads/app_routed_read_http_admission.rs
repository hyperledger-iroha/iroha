// Exact public-HTTP admission regressions for all application routed reads.
mod app_routed_read_http_admission_tests {
    use super::*;
    use axum::{
        Router,
        body::{Body, Bytes},
        http::{HeaderMap, HeaderValue, Request, StatusCode, header},
        middleware::{Next, from_fn, from_fn_with_state},
        response::Response,
        routing::any,
    };
    use std::{
        convert::Infallible,
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
        task::Poll,
    };
    async fn collect_test_body(
        body: Body,
        limit: usize,
        declared: Option<usize>,
    ) -> Result<AdmittedAppRoutedReadBody, Response> {
        let app = mk_app_state_for_tests();
        let memory = acquire_app_routed_read_body_memory(&app, declared.unwrap_or(limit))
            .await
            .expect("test body retention credit");
        collect_app_routed_read_body(body, limit, declared, memory).await
    }

    fn pending_body(polls: &Arc<AtomicUsize>) -> Body {
        let polls = Arc::clone(polls);
        Body::from_stream(futures::stream::poll_fn(move |_| {
            polls.fetch_add(1, Ordering::SeqCst);
            Poll::<Option<Result<Bytes, Infallible>>>::Pending
        }))
    }
    fn occupy_fanout_pool(app: &SharedAppState) -> tokio::sync::OwnedSemaphorePermit {
        app.query_fanout_inflight
            .try_acquire_parts([app.query_fanout_inflight.capacity_bytes()])
            .expect("fixture occupies the whole query pool")
    }
    async fn insert_test_route_metadata(
        descriptor: iroha_torii_shared::route_catalog::RouteDescriptor,
        mut request: Request<Body>,
        next: Next,
    ) -> Response {
        request
            .extensions_mut()
            .insert(MatchedRouteMetadata::from_descriptor(descriptor));
        next.run(request).await
    }
    async fn test_auth_gate(request: Request<Body>, next: Next) -> Response {
        if request.headers().get("x-test-auth").is_none() {
            return StatusCode::UNAUTHORIZED.into_response();
        }
        next.run(request).await
    }
    fn admission_router(
        app: SharedAppState,
        descriptor: iroha_torii_shared::route_catalog::RouteDescriptor,
        authenticate_first: bool,
    ) -> Router {
        let path = descriptor.path();
        let mut router = Router::new()
            .route(path, any(|| async { StatusCode::NO_CONTENT }))
            .layer(from_fn_with_state(
                app,
                enforce_app_routed_read_http_admission,
            ))
            .layer(from_fn(move |request, next| {
                insert_test_route_metadata(descriptor, request, next)
            }));
        if authenticate_first {
            router = router.layer(from_fn(test_auth_gate));
        }
        router
    }
    fn json_request(path: &str, body: Body) -> Request<Body> {
        Request::builder()
            .method("POST")
            .uri(path)
            .header(header::CONTENT_TYPE, "application/json")
            .body(body)
            .expect("valid test request")
    }
    macro_rules! define_endpoint_inventory {
        ($($endpoint:ident),+ $(,)?) => {
            const ENDPOINT_INVENTORY: &[ToriiReadEndpointV1] = &[
                $(ToriiReadEndpointV1::$endpoint),+
            ];
            fn endpoint_inventory_is_exhaustive(endpoint: ToriiReadEndpointV1) -> bool {
                match endpoint {
                    $(ToriiReadEndpointV1::$endpoint => true),+
                }
            }
        };
    }
    define_endpoint_inventory!(
        AccountGet,
        ExplorerAccountDetail,
        AccountAssetsGet,
        AccountAssetsQuery,
        AccountPermissionsGet,
        AccountTransactionsGet,
        AccountTransactionsQuery,
        TransactionsQuery,
        PipelineTransactionStatusGet,
        ProofRecordGet,
        AccountsList,
        AccountsQuery,
        AccountsPortfolio,
        AssetDefinitionsList,
        AssetDefinitionGet,
        AssetDefinitionsQuery,
        AssetHoldersGet,
        AssetHoldersQuery,
        DomainsList,
        DomainsQuery,
        NftsList,
        NftsQuery,
        NexusPublicLaneValidators,
        NexusPublicLaneStake,
        NexusPublicLaneRewards,
        NexusDataspacesAccountSummary,
        SpaceDirectoryBindingsGet,
        SpaceDirectoryManifestsGet,
        RwasList,
        RwasQuery,
        AliasResolve,
        AliasResolveIndex,
        AliasLookupByAccount,
        ExplorerAssetDefinitionDetail,
        ExplorerAssetDefinitionEconometrics,
        ExplorerAssetDefinitionSnapshot,
        ContractAliasResolve,
        ContractStateGet,
        ContractViewPost,
        ContractViewBatchPost,
        AccountHistoryGet,
        InternalAccountGet,
        InternalAccountTransactionGet,
        InternalAccountAssetGet,
        ContractDeploymentState,
        AccountOnboardingCurrentState,
        AccountPermissionsQuery,
        UaidManifestsQuery,
        AccountHistoryQuery,
        RolesList,
        RolesQuery,
        AccountRolesGet,
        AccountRolesQuery,
    );
    #[test]
    fn all_53_endpoint_and_stable_route_id_mappings_are_exact_and_unique() {
        let expected = ENDPOINT_INVENTORY;
        assert_eq!(APP_ROUTED_READ_HTTP_ENDPOINTS_V1.len(), expected.len());
        for &endpoint in expected {
            assert!(endpoint_inventory_is_exhaustive(endpoint));
            assert_eq!(
                APP_ROUTED_READ_HTTP_ENDPOINTS_V1
                    .iter()
                    .filter(|entry| entry.endpoint == endpoint)
                    .count(),
                1,
                "endpoint {endpoint:?} must have exactly one public HTTP admission entry"
            );
        }
        let mut route_ids = std::collections::BTreeSet::new();
        for entry in APP_ROUTED_READ_HTTP_ENDPOINTS_V1 {
            assert!(route_ids.insert(entry.route.stable_route_id()));
            assert_eq!(
                app_routed_read_http_endpoint(entry.route.stable_route_id())
                    .expect("catalog route must resolve")
                    .endpoint,
                AppReadHttpIdentity::Routed(entry.endpoint)
            );
            match entry.decoder {
                AppRoutedReadHttpDecoder::None
                | AppRoutedReadHttpDecoder::ExactInternalAssetScope => {
                    assert!(entry.decoder.typed_request_name().is_none());
                }
                AppRoutedReadHttpDecoder::Query(name)
                | AppRoutedReadHttpDecoder::StringQuery(name)
                | AppRoutedReadHttpDecoder::JsonOrNorito(name)
                | AppRoutedReadHttpDecoder::Json(name) => {
                    assert!(!name.is_empty());
                    assert_eq!(entry.decoder.typed_request_name(), Some(name));
                }
            }
        }
        assert_eq!(route_ids.len(), expected.len());
    }
    #[test]
    fn every_direct_collection_get_and_post_has_the_same_closed_owner_path() {
        let mut ids = std::collections::BTreeSet::new();
        for entry in APP_LOCAL_COLLECTION_HTTP_ROUTES_V1 {
            assert!(ids.insert(entry.route.stable_route_id()));
            let resolved = app_routed_read_http_endpoint(entry.route.stable_route_id()).unwrap();
            assert_eq!(resolved.endpoint, entry.endpoint);
            assert_eq!(resolved.decoder, entry.decoder);
            assert!(matches!(
                entry.decoder,
                AppRoutedReadHttpDecoder::None
                    | AppRoutedReadHttpDecoder::Query(
                        "ListQuery"
                            | "ContractRollupSwapsFillsParams"
                            | "ContractRollupSwapsCandlesParams"
                            | "ContractEventGetParams"
                            | "TraderRollupAccountParams"
                            | "UranaiMarketHistoryParams"
                    )
                    | AppRoutedReadHttpDecoder::Json("ListQuery" | "AccountInspectionRequest")
            ));
            assert!(
                APP_ROUTED_READ_HTTP_ENDPOINTS_V1
                    .iter()
                    .all(|routed| routed.route.stable_route_id() != entry.route.stable_route_id())
            );
        }
        let collections: Vec<_> = APP_LOCAL_COLLECTION_HTTP_ROUTES_V1
            .iter()
            .filter(|entry| {
                matches!(
                    entry.decoder,
                    AppRoutedReadHttpDecoder::Query("ListQuery")
                        | AppRoutedReadHttpDecoder::Json("ListQuery")
                )
            })
            .collect();
        assert_eq!(collections.len(), 34);
        for pair in collections.as_chunks::<2>().0 {
            assert_eq!(pair[0].endpoint, pair[1].endpoint);
            assert_eq!(
                pair[0].decoder,
                AppRoutedReadHttpDecoder::Query("ListQuery")
            );
            assert_eq!(pair[1].decoder, AppRoutedReadHttpDecoder::Json("ListQuery"));
        }
        let details: Vec<_> = APP_LOCAL_COLLECTION_HTTP_ROUTES_V1
            .iter()
            .filter(|entry| entry.decoder == AppRoutedReadHttpDecoder::None)
            .map(|entry| entry.route.stable_route_id())
            .collect();
        assert_eq!(details, [
            route_catalog::application_api::EXPLORER_BLOCKS_BY_IDENTIFIER_GET.stable_route_id(),
            route_catalog::application_api::EXPLORER_TRANSACTIONS_BY_HASH_GET.stable_route_id(),
            route_catalog::application_api::EXPLORER_TRANSACTIONS_BY_HASH_PROOF_GET.stable_route_id(),
            route_catalog::application_api::EXPLORER_INSTRUCTIONS_BY_HASH_BY_INDEX_GET.stable_route_id(),
            route_catalog::application_api::EXPLORER_INSTRUCTIONS_BY_HASH_BY_INDEX_CONTRACT_VIEW_GET.stable_route_id(),
            route_catalog::application_api::EXPLORER_HEALTH_GET.stable_route_id(),
            route_catalog::application_api::EXPLORER_DOMAINS_BY_DOMAIN_ID_GET.stable_route_id(),
            route_catalog::application_api::EXPLORER_ASSETS_BY_ASSET_ID_GET.stable_route_id(),
            route_catalog::application_api::EXPLORER_NFTS_BY_NFT_ID_GET.stable_route_id(),
            route_catalog::application_api::EXPLORER_RWAS_BY_RWA_ID_GET.stable_route_id(),
        ]);
        let inspection = app_routed_read_http_endpoint(
            route_catalog::application_api::ACCOUNTS_INSPECT_POST.stable_route_id(),
        )
        .unwrap();
        assert_eq!(
            inspection.endpoint,
            AppReadHttpIdentity::LocalCollection(AppLocalCollectionRead::AccountInspection,)
        );
        assert_eq!(
            inspection.decoder,
            AppRoutedReadHttpDecoder::Json("AccountInspectionRequest")
        );
        assert_eq!(ids.len(), 50);
    }

    #[tokio::test]
    async fn swap_and_trader_rollups_inherit_the_http_history_owner() {
        use route_catalog::application_api as api;

        let app = mk_app_state_for_tests();
        let before = app.query_fanout_inflight.available_bytes();
        for (descriptor, identity, decoder) in [
            (
                api::CONTRACTS_ROLLUPS_SWAPS_FILLS_GET,
                AppLocalCollectionRead::SwapFills,
                "ContractRollupSwapsFillsParams",
            ),
            (
                api::CONTRACTS_ROLLUPS_SWAPS_CANDLES_GET,
                AppLocalCollectionRead::SwapCandles,
                "ContractRollupSwapsCandlesParams",
            ),
            (
                api::CONTRACTS_ROLLUPS_TRADER_ACTIVITY_GET,
                AppLocalCollectionRead::TraderActivity,
                "ContractEventGetParams",
            ),
            (
                api::CONTRACTS_ROLLUPS_TRADER_ACCOUNT_GET,
                AppLocalCollectionRead::TraderAccount,
                "TraderRollupAccountParams",
            ),
            (
                api::CONTRACTS_ROLLUPS_URANAI_MARKETS_HISTORY_GET,
                AppLocalCollectionRead::UranaiMarketHistory,
                "UranaiMarketHistoryParams",
            ),
        ] {
            let entry = app_routed_read_http_endpoint(descriptor.stable_route_id()).unwrap();
            assert_eq!(
                entry.endpoint,
                AppReadHttpIdentity::LocalCollection(identity)
            );
            assert_eq!(entry.decoder, AppRoutedReadHttpDecoder::Query(decoder));
            let router = Router::new()
                .route(
                    descriptor.path(),
                    any(|| async {
                        // Same lookup as HistoryReadBudget::read on a cold index.
                        crate::history_producer::HistoryProducerOwner::current()
                            .expect("rollup must inherit the request reservation");
                        StatusCode::NO_CONTENT
                    }),
                )
                .layer(from_fn_with_state(
                    app.clone(),
                    enforce_app_routed_read_http_admission,
                ))
                .layer(from_fn(move |request, next| {
                    insert_test_route_metadata(descriptor, request, next)
                }));
            let response = router
                .oneshot(
                    Request::builder()
                        .uri(descriptor.path())
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::NO_CONTENT);
            drop(response);
            assert_eq!(app.query_fanout_inflight.available_bytes(), before);
        }
        // Contract writes must not inherit the read-only rollup admission.
        let call = route_catalog::contracts_and_verification_keys::CONTRACTS_CALL_POST;
        assert!(app_routed_read_http_endpoint(call.stable_route_id()).is_none());
    }

    async fn native_read_owner_probe(
        State(app): State<SharedAppState>,
        headers: HeaderMap,
    ) -> Response {
        let limit = if headers.contains_key("x-test-overflow") {
            1
        } else {
            128
        };
        let admission = acquire_query_admission(&app, true).await.unwrap();
        match routing::run_admitted_blocking(admission, "native read owner probe", move || {
            let owner = crate::history_producer::HistoryProducerOwner::current()?;
            owner.json_with_limit("native-owner", limit)
        })
        .await
        {
            Ok(response) => response,
            Err(error) => error.into_response(),
        }
    }

    fn native_read_owner_router(
        app: SharedAppState,
        descriptor: iroha_torii_shared::route_catalog::RouteDescriptor,
    ) -> Router {
        Router::new()
            .route(descriptor.path(), any(native_read_owner_probe))
            .with_state(app.clone())
            .layer(from_fn_with_state(
                app,
                enforce_app_routed_read_http_admission,
            ))
            .layer(from_fn(move |request, next| {
                insert_test_route_metadata(descriptor, request, next)
            }))
    }

    #[tokio::test]
    async fn native_read_admission_preserves_worker_owner_and_response_cap() {
        for descriptor in [
            route_catalog::application_api::ACCOUNTS_INSPECT_POST,
            route_catalog::application_api::EXPLORER_TRANSACTIONS_BY_HASH_PROOF_GET,
        ] {
            let app = mk_app_state_for_tests();
            let before = app.query_fanout_inflight.available_bytes();
            for overflow in [false, true] {
                let path = descriptor.path().replace("{hash}", &"ab".repeat(32));
                let mut request =
                    if descriptor == route_catalog::application_api::ACCOUNTS_INSPECT_POST {
                        json_request(&path, Body::from("{}"))
                    } else {
                        Request::builder().uri(path).body(Body::empty()).unwrap()
                    };
                if overflow {
                    request
                        .headers_mut()
                        .insert("x-test-overflow", HeaderValue::from_static("1"));
                }
                let response = native_read_owner_router(app.clone(), descriptor)
                    .oneshot(request)
                    .await
                    .unwrap();
                assert_eq!(
                    response.status(),
                    if overflow {
                        StatusCode::TOO_MANY_REQUESTS
                    } else {
                        StatusCode::OK
                    },
                    "{}",
                    descriptor.stable_route_id()
                );
                assert!(app.query_fanout_inflight.available_bytes() < before);
                let bytes = axum::body::to_bytes(response.into_body(), 4096)
                    .await
                    .unwrap();
                if !overflow {
                    assert_eq!(bytes.as_ref(), br#""native-owner""#);
                }
                assert!(app.query_fanout_inflight.available_bytes() < before);
                drop(bytes);
                assert_eq!(app.query_fanout_inflight.available_bytes(), before);
            }
        }
    }

    #[tokio::test]
    async fn account_inspection_real_handler_inherits_outer_http_owner() {
        let app = crate::tests_runtime_handlers::mk_native_app_state_for_tests();
        let before = app.query_fanout_inflight.available_bytes();
        let descriptor = route_catalog::application_api::ACCOUNTS_INSPECT_POST;
        let account = AccountId::new(
            iroha_crypto::KeyPair::try_from_seed(vec![0xc6; 32], iroha_crypto::Algorithm::Ed25519)
                .unwrap()
                .public_key()
                .clone(),
        );
        let body = norito::json::to_vec(&norito::json!({
            "version": 1,
            "network_id": (app.state.network_id_ref().to_string()),
            "request_id": "8a70f738-e08d-4d2c-bb07-f3eec382f441",
            "nonce": ("a1".repeat(32)),
            "account_id": (account.to_string()),
        }))
        .unwrap();
        let router = Router::new()
            .route(
                descriptor.path(),
                axum::routing::post(account_inspection::handler),
            )
            .with_state(app.clone())
            .layer(axum::Extension(crate::loopback_connect_info()))
            .layer(from_fn_with_state(
                app.clone(),
                enforce_app_routed_read_http_admission,
            ))
            .layer(from_fn(move |request, next| {
                insert_test_route_metadata(descriptor, request, next)
            }));
        let response = router
            .oneshot(json_request(descriptor.path(), Body::from(body)))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers()[header::CACHE_CONTROL],
            "private, no-store"
        );
        assert!(app.query_fanout_inflight.available_bytes() < before);
        let bytes = axum::body::to_bytes(response.into_body(), 8192)
            .await
            .unwrap();
        let value: norito::json::Value = norito::json::from_slice(&bytes).unwrap();
        assert_eq!(
            value["account_id"].as_str(),
            Some(account.to_string().as_str())
        );
        // The handler reads the committed State: this account has no record.
        assert_eq!(value["controller"], norito::json!({ "status": "absent" }));
        assert!(app.query_fanout_inflight.available_bytes() < before);
        drop(bytes);
        assert_eq!(app.query_fanout_inflight.available_bytes(), before);
    }

    #[tokio::test]
    async fn account_inspection_outer_body_cap_rejects_before_excess_retention() {
        let app = mk_app_state_for_tests();
        let descriptor = route_catalog::application_api::ACCOUNTS_INSPECT_POST;
        let before = app.query_fanout_inflight.available_bytes();
        let polls = Arc::new(AtomicUsize::new(0));
        let mut declared = json_request(descriptor.path(), pending_body(&polls));
        declared.headers_mut().insert(
            header::CONTENT_LENGTH,
            HeaderValue::from(account_inspection::MAX_REQUEST_BYTES + 1),
        );
        let response = native_read_owner_router(app.clone(), descriptor)
            .oneshot(declared)
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
        assert_eq!(polls.load(Ordering::SeqCst), 0);
        assert_eq!(app.query_fanout_inflight.available_bytes(), before);
        drop(response);

        let stream_polls = Arc::clone(&polls);
        let body = Body::from_stream(futures::stream::poll_fn(move |_| {
            let poll = stream_polls.fetch_add(1, Ordering::SeqCst);
            match poll {
                0 => Poll::Ready(Some(Ok::<Bytes, Infallible>(Bytes::from(
                    vec![b' '; account_inspection::MAX_REQUEST_BYTES],
                )))),
                1 => Poll::Ready(Some(Ok(Bytes::from_static(b"x")))),
                _ => Poll::Pending,
            }
        }));
        let response = native_read_owner_router(app.clone(), descriptor)
            .oneshot(json_request(descriptor.path(), body))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
        assert_eq!(polls.load(Ordering::SeqCst), 2);
        assert_eq!(app.query_fanout_inflight.available_bytes(), before);
        drop(response);

        // The other new endpoint remains bodyless at the same outer boundary.
        let proof = route_catalog::application_api::EXPLORER_TRANSACTIONS_BY_HASH_PROOF_GET;
        let path = proof.path().replace("{hash}", &"ab".repeat(32));
        let proof_polls = Arc::new(AtomicUsize::new(0));
        let request = Request::builder()
            .uri(path)
            .header(header::CONTENT_LENGTH, "1")
            .body(pending_body(&proof_polls))
            .unwrap();
        let response = native_read_owner_router(app.clone(), proof)
            .oneshot(request)
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
        assert_eq!(proof_polls.load(Ordering::SeqCst), 0);
        assert_eq!(app.query_fanout_inflight.available_bytes(), before);
    }

    #[tokio::test(start_paused = true)]
    async fn account_inspection_outer_deadline_uses_stricter_native_or_configured_bound() {
        for (configured, expected) in [(60, 5), (1, 1)] {
            let mut app = mk_app_state_for_tests();
            Arc::get_mut(&mut app)
                .unwrap()
                .app_api_routed_read_body_read_timeout = Duration::from_secs(configured);
            let descriptor = route_catalog::application_api::ACCOUNTS_INSPECT_POST;
            let before = app.query_fanout_inflight.available_bytes();
            let polls = Arc::new(AtomicUsize::new(0));
            let started = tokio::time::Instant::now();
            let response = native_read_owner_router(app.clone(), descriptor)
                .oneshot(json_request(descriptor.path(), pending_body(&polls)))
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::REQUEST_TIMEOUT);
            assert_eq!(started.elapsed(), Duration::from_secs(expected));
            assert!(polls.load(Ordering::SeqCst) > 0);
            assert_eq!(app.query_fanout_inflight.available_bytes(), before);
            drop(response);
        }
    }

    #[tokio::test]
    async fn collection_execution_refuses_configuration_without_an_owner() {
        let app = mk_app_state_for_tests();
        assert!(current_routed_read_memory_envelope(&app).is_err());
        assert!(torii_routed_read_request_decode_plan(&app).is_err());
        assert!(routing::collection_sources::collection_execution_limits(Some(&app)).is_err());
        assert!(torii_routed_read_request_preflight_plan(&app).is_ok());
    }

    #[tokio::test]
    async fn every_direct_collection_rejects_busy_execution_memory() {
        let mut app = mk_app_state_for_tests();
        Arc::get_mut(&mut app).unwrap().query_queue_timeout = Duration::ZERO;
        let _occupied = occupy_fanout_pool(&app);
        for entry in APP_LOCAL_COLLECTION_HTTP_ROUTES_V1 {
            let request = if entry.decoder.body_type_name().is_some() {
                json_request(entry.route.path(), Body::from("{}"))
            } else {
                Request::builder()
                    .uri(entry.route.path())
                    .body(Body::empty())
                    .unwrap()
            };
            let response = admission_router(Arc::clone(&app), entry.route, false)
                .oneshot(request)
                .await
                .unwrap();
            assert_eq!(
                response.status(),
                StatusCode::TOO_MANY_REQUESTS,
                "{}",
                entry.route.stable_route_id()
            );
            assert_eq!(
                app.app_routed_read_body_inflight.available_bytes(),
                app.app_routed_read_body_inflight.capacity_bytes(),
                "a refused body returns its retention credit"
            );
        }
    }

    #[tokio::test]
    async fn detached_collection_worker_keeps_its_actual_memory_owner() {
        let app = mk_app_state_for_tests();
        let before = app.query_fanout_inflight.available_bytes();
        let owner = try_acquire_new_query_fanout_memory(&app).unwrap();
        let admission = COLLECTION_READ_MEMORY_RESERVATION
            .scope(owner.clone(), acquire_query_admission(app.as_ref(), true))
            .await
            .unwrap();
        drop(owner);
        assert_eq!(
            app.query_fanout_inflight.available_bytes(),
            before - 48_000_000
        );
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (finish_tx, finish_rx) = std::sync::mpsc::channel();
        let work = tokio::spawn(routing::run_admitted_blocking(
            admission,
            "test worker",
            move || {
                let _ = started_tx.send(());
                finish_rx.recv().unwrap();
                Ok(())
            },
        ));
        started_rx.await.unwrap();
        work.abort();
        let _ = work.await;
        assert_eq!(
            app.query_fanout_inflight.available_bytes(),
            before - 48_000_000
        );
        finish_tx.send(()).unwrap();
        tokio::time::timeout(crate::test_utils::HANG_LIMIT, async {
            while app.query_fanout_inflight.available_bytes() != before {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("completed worker returns its owner");
    }

    #[tokio::test]
    async fn producer_body_budget_requires_the_actual_query_owner() {
        let app = mk_app_state_for_tests();
        let owner = try_acquire_new_query_fanout_memory(&app).unwrap();
        let expected = owner.admitted_envelope(&app).unwrap().route_body_bytes;
        let mut admission = COLLECTION_READ_MEMORY_RESERVATION
            .scope(owner, acquire_query_admission(app.as_ref(), false))
            .await
            .unwrap();
        assert_eq!(admission.response_body_budget().unwrap(), expected);

        let response_only = tokio::sync::Semaphore::new(1);
        let response_only = Arc::new(response_only).acquire_owned().await.unwrap();
        admission.fanout_memory = Some(QueryFanoutMemoryReservation::new(response_only));
        assert!(matches!(
            admission.response_body_budget(),
            Err(Error::Query(
                iroha_data_model::ValidationFail::InternalError(_)
            ))
        ));
        admission.fanout_memory = None;
        assert!(admission.response_body_budget().is_err());
    }

    #[test]
    fn catalog_bounds_axum_url_parameter_topology() {
        let mut maximum = 0;
        for entry in APP_ROUTED_READ_HTTP_ENDPOINTS_V1 {
            let names: Vec<_> = entry
                .route
                .path()
                .split('/')
                .filter_map(|component| component.strip_prefix('{')?.strip_suffix('}'))
                .collect();
            maximum = maximum.max(names.len());
            assert!(names.len() <= APP_ROUTED_READ_MAX_URL_PARAMETERS_V1);
            assert!(
                names.iter().map(|name| name.len()).sum::<usize>()
                    <= APP_ROUTED_READ_URL_PARAMETER_KEY_BYTES_V1
            );
        }
        assert_eq!(maximum, APP_ROUTED_READ_MAX_URL_PARAMETERS_V1);
        assert_eq!(APP_ROUTED_READ_URL_PARAMETER_VEC_CAPACITY_V1, 4);
    }
    #[test]
    fn content_length_grammar_is_canonical_and_exact() {
        for invalid in ["", "00", "01", "+1", " 1", "1 ", "1,1", "-1"] {
            let mut headers = HeaderMap::new();
            headers.insert(
                header::CONTENT_LENGTH,
                HeaderValue::from_str(invalid).expect("test header value"),
            );
            assert!(preflight_app_routed_read_content_length(&headers, 8).is_err());
        }
        let mut exact = HeaderMap::new();
        exact.insert(header::CONTENT_LENGTH, HeaderValue::from_static("8"));
        assert_eq!(
            preflight_app_routed_read_content_length(&exact, 8).expect("exact length"),
            Some(8)
        );
        assert!(preflight_app_routed_read_content_length(&exact, 7).is_err());
        let mut duplicate = HeaderMap::new();
        duplicate.append(header::CONTENT_LENGTH, HeaderValue::from_static("1"));
        duplicate.append(header::CONTENT_LENGTH, HeaderValue::from_static("1"));
        assert!(preflight_app_routed_read_content_length(&duplicate, 8).is_err());
        let mut ambiguous = exact;
        ambiguous.insert(
            header::TRANSFER_ENCODING,
            HeaderValue::from_static("chunked"),
        );
        assert!(preflight_app_routed_read_content_length(&ambiguous, 8).is_err());
        assert_eq!(
            preflight_app_routed_read_content_length(&HeaderMap::new(), 8)
                .expect("missing length is admitted as unknown"),
            None
        );
    }
    #[test]
    fn bodyless_routes_allow_only_missing_or_canonical_zero_framing() {
        assert_eq!(
            preflight_bodyless_app_routed_read(&HeaderMap::new()).expect("missing framing"),
            None
        );
        let mut zero = HeaderMap::new();
        zero.insert(header::CONTENT_LENGTH, HeaderValue::from_static("0"));
        assert_eq!(
            preflight_bodyless_app_routed_read(&zero).expect("canonical zero length"),
            Some(0)
        );
        zero.insert(header::CONTENT_LENGTH, HeaderValue::from_static("1"));
        assert!(preflight_bodyless_app_routed_read(&zero).is_err());
        let mut chunked = HeaderMap::new();
        chunked.insert(
            header::TRANSFER_ENCODING,
            HeaderValue::from_static("chunked"),
        );
        assert!(preflight_bodyless_app_routed_read(&chunked).is_err());
    }
    #[tokio::test]
    async fn missing_content_length_keeps_exact_owner_and_body_extraction_is_zero_copy() {
        let admitted = collect_test_body(Body::from("abc"), 8, None)
            .await
            .expect("small unknown-length body");
        assert_eq!(admitted.bytes.as_ref(), b"abc");
        assert_eq!(admitted.destination_bytes, 8);
        let pointer = admitted.bytes.as_ptr();
        let mut request = Request::new(Body::from(admitted.bytes.clone()));
        request.extensions_mut().insert(admitted.clone());
        assert!(
            admitted_app_routed_read_body(&request).is_none(),
            "a typed extension alone is not trusted without task-local admission provenance"
        );
        let app = mk_app_state_for_tests();
        let reservation = try_acquire_new_query_fanout_memory(&app).expect("test reservation");
        let admission = AppRoutedReadHttpAdmission {
            reservation: reservation.clone(),
            decode_plan: torii_routed_read_request_preflight_plan(&app).expect("test request plan"),
            canonical_auth: std::sync::Arc::new(std::sync::OnceLock::new()),
        };
        let extension = APP_ROUTED_READ_HTTP_ADMISSION
            .scope(admission, async {
                admitted_app_routed_read_body(&request).expect("stored admitted body")
            })
            .await;
        assert_eq!(extension.as_ptr(), pointer);
        let extracted = axum::body::to_bytes(request.into_body(), 8)
            .await
            .expect("one Full<Bytes> frame collects");
        assert_eq!(extracted.as_ptr(), pointer);
    }
    #[tokio::test]
    async fn zero_body_is_drained_before_returning_canonical_empty_bytes() {
        let polls = Arc::new(AtomicUsize::new(0));
        let body_polls = Arc::clone(&polls);
        let body = Body::from_stream(futures::stream::poll_fn(move |_| {
            let poll = body_polls.fetch_add(1, Ordering::SeqCst);
            Poll::Ready(match poll {
                0 => Some(Ok::<Bytes, Infallible>(Bytes::new())),
                _ => None,
            })
        }));
        let admitted = collect_test_body(body, 8, None)
            .await
            .expect("zero-byte body should drain successfully");
        assert_eq!(polls.load(Ordering::SeqCst), 2);
        assert_eq!(admitted.destination_bytes, 8);
        assert_eq!(admitted.bytes, Bytes::new());
        assert_eq!(admitted.bytes.as_ptr(), Bytes::new().as_ptr());
    }
    #[tokio::test]
    async fn unknown_and_lying_lengths_reject_exact_plus_one() {
        let unknown = collect_test_body(Body::from("123456789"), 8, None)
            .await
            .expect_err("unknown body over cap must fail");
        assert_eq!(unknown.status(), StatusCode::PAYLOAD_TOO_LARGE);
        let short = collect_test_body(Body::from("123"), 8, Some(4))
            .await
            .expect_err("short declared body must fail");
        assert_eq!(short.status(), StatusCode::BAD_REQUEST);
        let long = collect_test_body(Body::from("12345"), 8, Some(4))
            .await
            .expect_err("long declared body must fail");
        assert_eq!(long.status(), StatusCode::PAYLOAD_TOO_LARGE);
    }
    #[tokio::test]
    async fn bodyless_routes_probe_missing_and_zero_length_bodies() {
        let mut app = mk_app_state_for_tests();
        Arc::get_mut(&mut app)
            .expect("unique test state")
            .app_api_routed_read_body_read_timeout = std::time::Duration::from_millis(1);
        let descriptor = route_catalog::pipeline::TRANSACTION_STATUS;
        let before = app.query_fanout_inflight.available_permits();
        for declared_zero in [false, true] {
            let mut request = Request::builder()
                .uri(descriptor.path())
                .body(Body::from("x"))
                .expect("bodyless request with data");
            if declared_zero {
                request
                    .headers_mut()
                    .insert(header::CONTENT_LENGTH, HeaderValue::from_static("0"));
            }
            let response = admission_router(Arc::clone(&app), descriptor, false)
                .oneshot(request)
                .await
                .expect("bodyless data rejection");
            assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
            drop(response);
            assert_eq!(app.query_fanout_inflight.available_permits(), before);
        }
        let polls = Arc::new(AtomicUsize::new(0));
        let response = admission_router(Arc::clone(&app), descriptor, false)
            .oneshot(
                Request::builder()
                    .uri(descriptor.path())
                    .body(pending_body(&polls))
                    .expect("stalled bodyless request"),
            )
            .await
            .expect("bodyless deadline response");
        assert_eq!(response.status(), StatusCode::REQUEST_TIMEOUT);
        assert!(polls.load(Ordering::SeqCst) > 0);
        assert_eq!(app.query_fanout_inflight.available_permits(), before);
    }
    #[tokio::test]
    async fn bodyless_zero_length_success_holds_admission_until_response_drop() {
        let app = mk_app_state_for_tests();
        let descriptor = route_catalog::pipeline::TRANSACTION_STATUS;
        let before = app.query_fanout_inflight.available_permits();
        let request = Request::builder()
            .uri(descriptor.path())
            .header(header::CONTENT_LENGTH, "0")
            .body(Body::empty())
            .expect("empty bodyless request");
        let response = admission_router(Arc::clone(&app), descriptor, false)
            .oneshot(request)
            .await
            .expect("bodyless success response");
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        assert!(app.query_fanout_inflight.available_permits() < before);
        drop(response);
        assert_eq!(app.query_fanout_inflight.available_permits(), before);
    }
    #[tokio::test]
    async fn one_byte_and_empty_frames_are_bounded_only_by_admitted_bytes() {
        const BYTES: usize = 5_000;
        let frames = futures::stream::iter((0..BYTES * 2).map(|index| {
            let data = if index % 2 == 0 {
                Bytes::from_static(b"x")
            } else {
                Bytes::new()
            };
            Ok::<_, Infallible>(hyper::body::Frame::data(data))
        }));
        let body = Body::new(http_body_util::StreamBody::new(frames));
        let admitted = collect_test_body(body, BYTES, Some(BYTES))
            .await
            .expect("more than 4096 one-byte frames remain compatible");
        assert_eq!(admitted.bytes.len(), BYTES);
    }
    #[tokio::test]
    async fn malformed_and_duplicate_media_reject_without_poll_or_permit() {
        let app = mk_app_state_for_tests();
        let before = app.query_fanout_inflight.available_permits();
        let descriptor = route_catalog::application_api::ACCOUNTS_QUERY_POST;
        for duplicate in [false, true] {
            let polls = Arc::new(AtomicUsize::new(0));
            let mut request = Request::builder()
                .method("POST")
                .uri(descriptor.path())
                .body(pending_body(&polls))
                .expect("pending request");
            request
                .headers_mut()
                .append(header::CONTENT_TYPE, HeaderValue::from_static("text/plain"));
            if duplicate {
                request.headers_mut().append(
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("application/json"),
                );
            }
            let response = admission_router(Arc::clone(&app), descriptor, false)
                .oneshot(request)
                .await
                .expect("media rejection response");
            assert!(matches!(
                response.status(),
                StatusCode::BAD_REQUEST | StatusCode::UNSUPPORTED_MEDIA_TYPE
            ));
            assert_eq!(polls.load(Ordering::SeqCst), 0);
            assert_eq!(app.query_fanout_inflight.available_permits(), before);
        }
    }
    #[tokio::test]
    async fn listener_authentication_precedes_admission_and_body_reaches_deadline() {
        let mut app = mk_app_state_for_tests();
        Arc::get_mut(&mut app)
            .expect("unique test state")
            .app_api_routed_read_body_read_timeout = std::time::Duration::from_millis(1);
        let descriptor = route_catalog::application_api::ACCOUNTS_QUERY_POST;
        let before = app.query_fanout_inflight.available_permits();
        let unauthenticated_polls = Arc::new(AtomicUsize::new(0));
        let response = admission_router(Arc::clone(&app), descriptor, true)
            .oneshot(json_request(
                descriptor.path(),
                pending_body(&unauthenticated_polls),
            ))
            .await
            .expect("auth rejection");
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(unauthenticated_polls.load(Ordering::SeqCst), 0);
        assert_eq!(app.query_fanout_inflight.available_permits(), before);
        let authenticated_polls = Arc::new(AtomicUsize::new(0));
        let mut request = json_request(descriptor.path(), pending_body(&authenticated_polls));
        request
            .headers_mut()
            .insert("x-test-auth", HeaderValue::from_static("yes"));
        let response = admission_router(Arc::clone(&app), descriptor, true)
            .oneshot(request)
            .await
            .expect("deadline response");
        assert_eq!(response.status(), StatusCode::REQUEST_TIMEOUT);
        assert!(authenticated_polls.load(Ordering::SeqCst) > 0);
        assert_eq!(app.query_fanout_inflight.available_permits(), before);
    }
    #[tokio::test]
    async fn busy_execution_admission_waits_and_task_local_clone_does_not_reacquire() {
        let mut app = mk_app_state_for_tests();
        Arc::get_mut(&mut app).unwrap().query_queue_timeout = Duration::from_millis(20);
        let reservation = try_acquire_new_query_fanout_memory(&app)
            .expect("fixture occupies complete fanout working set");
        let _other_memory = app
            .query_fanout_inflight
            .try_acquire_parts([app.query_fanout_inflight.available_bytes()])
            .expect("fixture occupies every other complete working set");
        let occupied = app.query_fanout_inflight.available_permits();
        let waiters = app.app_routed_read_waiters.available_permits();
        let descriptor = route_catalog::application_api::ACCOUNTS_QUERY_POST;
        let mut response = Box::pin(
            admission_router(Arc::clone(&app), descriptor, false)
                .oneshot(json_request(descriptor.path(), Body::from("{}"))),
        );
        assert!(futures::poll!(response.as_mut()).is_pending());
        assert_eq!(app.app_routed_read_waiters.available_permits(), waiters - 1);
        let response = response.await.expect("busy response");
        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(app.app_routed_read_waiters.available_permits(), waiters);
        assert_eq!(app.query_fanout_inflight.available_permits(), occupied);
        let plan = torii_routed_read_request_preflight_plan(&app).expect("test request plan");
        let admission = AppRoutedReadHttpAdmission {
            reservation: reservation.clone(),
            decode_plan: plan,
            canonical_auth: std::sync::Arc::new(std::sync::OnceLock::new()),
        };
        APP_ROUTED_READ_HTTP_ADMISSION
            .scope(admission, async {
                let cloned = try_acquire_query_fanout_memory(&app)
                    .expect("downstream borrows outer reservation");
                assert_eq!(app.query_fanout_inflight.available_permits(), occupied);
                drop(cloned);
            })
            .await;
        drop(reservation);
    }

    #[tokio::test]
    async fn default_pool_admits_eight_complete_owners_with_independent_ingress_and_body_custody() {
        let app = mk_app_state_for_tests();
        let before = app.query_fanout_inflight.available_bytes();
        let ingress_before = app.query_ingress_inflight.available_permits();
        assert_eq!(before, 384_000_000);
        assert_eq!(app.query_fanout_working_set_bytes, 48_000_000);
        let mut owners = (0..8)
            .map(|_| try_acquire_new_query_fanout_memory(&app).unwrap())
            .collect::<Vec<_>>();
        for owner in &owners {
            let envelope = owner.admitted_envelope(&app).unwrap();
            assert_eq!(envelope.working_set_bytes, 48_000_000);
            assert!(envelope.phases_fit());
            let request = ToriiRoutedReadMemoryBudget::from_envelope(
                envelope,
                app.torii_proxy_max_response_bytes,
            )
            .request_decode_plan()
            .unwrap();
            assert!(request.raw_input_limit_bytes >= 8 * 1024);
        }
        assert_eq!(app.query_fanout_inflight.available_bytes(), 0);
        assert_eq!(
            app.query_ingress_inflight.available_permits(),
            ingress_before
        );
        let ingress = acquire_query_ingress_memory(&app).await.unwrap();
        assert_eq!(
            app.query_ingress_inflight.available_permits(),
            ingress_before - 1
        );
        assert!(try_acquire_new_query_fanout_memory(&app).is_err());
        drop(ingress);
        let response = hold_query_fanout_memory_in_response_body(
            Response::new(Body::from("retained")),
            owners.pop().unwrap(),
        );
        drop(owners);
        assert_eq!(
            app.query_fanout_inflight.available_bytes(),
            before - 48_000_000
        );
        assert_eq!(
            axum::body::to_bytes(response.into_body(), 8).await.unwrap(),
            Bytes::from_static(b"retained")
        );
        assert_eq!(app.query_fanout_inflight.available_bytes(), before);
        assert_eq!(
            app.query_ingress_inflight.available_permits(),
            ingress_before
        );
    }

    #[tokio::test]
    async fn admitted_geometry_reaches_decoder_coordinator_and_collection_source() {
        let mut app = mk_app_state_for_tests();
        Arc::get_mut(&mut app)
            .unwrap()
            .query_fanout_working_set_bytes = 36_000_000;
        let owner = try_acquire_new_query_fanout_memory(&app).unwrap();
        let envelope = owner.admitted_envelope(&app).unwrap();
        Arc::get_mut(&mut app)
            .unwrap()
            .query_fanout_working_set_bytes = 48_000_000;
        let expected = ToriiRoutedReadMemoryBudget::from_envelope(
            envelope,
            app.torii_proxy_max_response_bytes,
        )
        .request_decode_plan()
        .unwrap();
        let admission = AppRoutedReadHttpAdmission {
            reservation: owner.clone(),
            decode_plan: expected,
            canonical_auth: std::sync::Arc::new(std::sync::OnceLock::new()),
        };
        APP_ROUTED_READ_HTTP_ADMISSION
            .scope(admission, async {
                assert_eq!(current_routed_read_memory_envelope(&app).unwrap(), envelope);
                let decoder = torii_routed_read_request_decode_plan(&app).unwrap();
                assert_eq!(
                    decoder.raw_input_limit_bytes,
                    expected.raw_input_limit_bytes
                );
                assert_eq!(decoder.typed_limits, expected.typed_limits);
                let source = routing::collection_sources::collection_execution_limits(Some(&app))
                    .unwrap()
                    .bytes;
                assert_eq!(source.row_bytes, envelope.decode_allocated_bytes);
                assert_eq!(source.source_frame_bytes, envelope.route_body_bytes);
                COLLECTION_READ_MEMORY_RESERVATION
                    .scope(owner.clone(), async {
                        assert_eq!(current_routed_read_memory_envelope(&app).unwrap(), envelope);
                    })
                    .await;
            })
            .await;
        let other = mk_app_state_for_tests();
        assert!(!owner.belongs_to(&other));
        assert!(owner.admitted_envelope(&other).is_err());
        let custody = QueryFanoutMemoryReservation::new(
            other.query_fanout_inflight.try_acquire_parts([1]).unwrap(),
        );
        assert!(!custody.belongs_to(&other));
        assert!(custody.admitted_envelope(&other).is_err());
    }
    #[tokio::test]
    async fn bodyless_read_waits_for_execution_and_releases_capacity_on_cancellation() {
        let mut app = mk_app_state_for_tests();
        Arc::get_mut(&mut app).unwrap().query_queue_timeout = Duration::from_secs(1);
        let before = app.query_fanout_inflight.available_permits();
        let waiters = app.app_routed_read_waiters.available_permits();
        let occupied = occupy_fanout_pool(&app);
        let descriptor = route_catalog::application_api::ACCOUNTS_GET;
        let router = admission_router(Arc::clone(&app), descriptor, false);
        let request = Request::builder()
            .uri(descriptor.path())
            .body(Body::empty())
            .unwrap();
        let mut response = Box::pin(router.oneshot(request));
        assert!(futures::poll!(response.as_mut()).is_pending());
        assert_eq!(app.app_routed_read_waiters.available_permits(), waiters - 1);
        drop(response);
        assert_eq!(app.app_routed_read_waiters.available_permits(), waiters);
        drop(occupied);
        assert_eq!(app.query_fanout_inflight.available_permits(), before);
        let permit = acquire_app_routed_read_http_memory(&app, app.query_fanout_working_set_bytes)
            .await
            .unwrap();
        assert!(app.query_fanout_inflight.available_permits() < before);
        drop(permit);
        assert_eq!(app.query_fanout_inflight.available_permits(), before);
    }

    #[tokio::test]
    async fn body_read_waits_for_execution_and_proceeds_when_capacity_frees() {
        let mut app = mk_app_state_for_tests();
        Arc::get_mut(&mut app).unwrap().query_queue_timeout = Duration::from_secs(5);
        let before = app.query_fanout_inflight.available_permits();
        let waiters = app.app_routed_read_waiters.available_permits();
        let body_before = app.app_routed_read_body_inflight.available_bytes();
        let occupied = occupy_fanout_pool(&app);
        let descriptor = route_catalog::application_api::ACCOUNTS_QUERY_POST;
        let waiting = admission_router(Arc::clone(&app), descriptor, false)
            .oneshot(json_request(descriptor.path(), Body::from("{}")));
        let mut waiting = Box::pin(waiting);
        assert!(futures::poll!(waiting.as_mut()).is_pending());
        assert_eq!(app.app_routed_read_waiters.available_permits(), waiters - 1);
        assert!(app.app_routed_read_body_inflight.available_bytes() < body_before);
        drop(waiting);
        assert_eq!(app.app_routed_read_waiters.available_permits(), waiters);
        assert_eq!(
            app.app_routed_read_body_inflight.available_bytes(),
            body_before
        );
        let read = admission_router(Arc::clone(&app), descriptor, false)
            .oneshot(json_request(descriptor.path(), Body::from("{}")));
        let mut read = Box::pin(read);
        assert!(futures::poll!(read.as_mut()).is_pending());
        drop(occupied);
        let response = read.await.expect("admitted after capacity frees");
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        drop(response);
        assert_eq!(app.query_fanout_inflight.available_permits(), before);
        assert_eq!(app.app_routed_read_waiters.available_permits(), waiters);
    }

    #[tokio::test]
    async fn stalled_bodies_own_neither_execution_nor_unsent_retention_memory() {
        let app = mk_app_state_for_tests();
        let execution = app.query_fanout_inflight.available_bytes();
        let retention = app.app_routed_read_body_inflight.available_bytes();
        let descriptor = route_catalog::application_api::ACCOUNTS_QUERY_POST;
        let polls = Arc::new(AtomicUsize::new(0));
        // More stalled uploads than the pool has execution owners; half announce a length.
        let mut stalled = (0..16)
            .map(|index| {
                let mut request = json_request(descriptor.path(), pending_body(&polls));
                if index % 2 == 0 {
                    request
                        .headers_mut()
                        .insert(header::CONTENT_LENGTH, HeaderValue::from_static("65536"));
                }
                Box::pin(admission_router(Arc::clone(&app), descriptor, false).oneshot(request))
            })
            .collect::<Vec<_>>();
        for request in &mut stalled {
            assert!(futures::poll!(request.as_mut()).is_pending());
        }
        assert!(polls.load(Ordering::SeqCst) >= stalled.len());
        assert_eq!(app.query_fanout_inflight.available_bytes(), execution);
        assert_eq!(
            retention - app.app_routed_read_body_inflight.available_bytes(),
            16 * APP_ROUTED_READ_BODY_INITIAL_CREDIT_BYTES as u64
        );
        let served = admission_router(Arc::clone(&app), descriptor, false)
            .oneshot(json_request(descriptor.path(), Body::from("{}")))
            .await
            .expect("complete request beside stalled uploads");
        assert_eq!(served.status(), StatusCode::NO_CONTENT);
        drop(served);
        drop(stalled);
        assert_eq!(
            app.app_routed_read_body_inflight.available_bytes(),
            retention
        );
    }

    #[tokio::test]
    async fn body_credit_grows_with_received_bytes_and_never_past_the_destination() {
        const BYTES: usize = 40_000;
        let app = mk_app_state_for_tests();
        let before = app.app_routed_read_body_inflight.available_bytes();
        let mut memory = acquire_app_routed_read_body_memory(&app, BYTES)
            .await
            .unwrap();
        for (needed, charged) in [
            (1, 8_192),
            (8_192, 8_192),
            (8_193, 16_384),
            (33_000, 33_000),
            (33_001, BYTES),
            (BYTES, BYTES),
        ] {
            assert!(memory.cover(needed));
            assert_eq!(memory.charged_bytes, charged);
            assert_eq!(
                before - app.app_routed_read_body_inflight.available_bytes(),
                charged as u64
            );
        }
        assert!(!memory.cover(BYTES + 1));
        drop(memory);
        assert_eq!(app.app_routed_read_body_inflight.available_bytes(), before);

        let exact = Bytes::from(vec![7_u8; BYTES]);
        let frames = exact
            .chunks(1_000)
            .map(|chunk| Ok::<_, Infallible>(Bytes::copy_from_slice(chunk)))
            .collect::<Vec<_>>();
        let body = Body::from_stream(futures::stream::iter(frames));
        let admitted = collect_test_body(body, BYTES, Some(BYTES)).await.unwrap();
        assert_eq!(admitted.bytes, exact);

        // Other owners in the pool shorten the step instead of refusing a body that still fits.
        let mut memory = acquire_app_routed_read_body_memory(&app, BYTES)
            .await
            .unwrap();
        assert!(memory.cover(16_384));
        let rest = app.app_routed_read_body_inflight.available_bytes();
        let others = app
            .app_routed_read_body_inflight
            .try_acquire_parts([rest - 12_000])
            .unwrap();
        assert!(memory.cover(16_385));
        assert_eq!(memory.charged_bytes, 16_384 + 16_384 / 2);
        assert!(memory.cover(25_000), "one eighth more still fits");
        assert!(!memory.cover(30_000), "the pool cannot hold these bytes");
        drop((memory, others));
        assert_eq!(app.app_routed_read_body_inflight.available_bytes(), before);

        // A body that cannot own what it sends is refused; it does not wait with a partial body.
        let memory = acquire_app_routed_read_body_memory(&app, BYTES)
            .await
            .unwrap();
        let rest = app.app_routed_read_body_inflight.available_bytes();
        let _occupied = app
            .app_routed_read_body_inflight
            .try_acquire_parts([rest])
            .unwrap();
        let refused = collect_app_routed_read_body(Body::from(exact), BYTES, Some(BYTES), memory)
            .await
            .expect_err("an exhausted pool refuses body growth");
        assert_eq!(refused.status(), StatusCode::TOO_MANY_REQUESTS);
    }

    #[tokio::test]
    async fn retained_body_credit_follows_the_last_exact_byte_clone() {
        let app = mk_app_state_for_tests();
        let before = app.app_routed_read_body_inflight.available_bytes();
        let memory = acquire_app_routed_read_body_memory(&app, 8).await.unwrap();
        let body = collect_app_routed_read_body(Body::from("abc"), 8, None, memory)
            .await
            .unwrap();
        let last = body.bytes.clone();
        drop(body);
        assert_eq!(last.as_ref(), b"abc");
        assert_eq!(
            app.app_routed_read_body_inflight.available_bytes(),
            before - 8
        );
        drop(last);
        assert_eq!(app.app_routed_read_body_inflight.available_bytes(), before);
    }

    #[tokio::test]
    async fn pending_owner_upgrade_keeps_body_credit_and_cancellation_releases_it() {
        let mut app = mk_app_state_for_tests();
        Arc::get_mut(&mut app).unwrap().query_queue_timeout = Duration::from_secs(5);
        let tiers = routed_read_owner_working_sets(&app).collect::<Vec<_>>();
        let first_weight = routed_read_owner_weight(&app, tiers[0]).unwrap().0 as u64;
        let capacity = app.query_fanout_inflight.capacity_bytes();
        let blocker = app
            .query_fanout_inflight
            .try_acquire_parts([capacity - first_weight])
            .unwrap();
        let body_before = app.app_routed_read_body_inflight.available_bytes();
        let owners = Arc::new(std::sync::Mutex::new(Vec::new()));
        let descriptor = route_catalog::application_api::TRANSACTIONS_QUERY_POST;
        let router = admission_router_with(
            Arc::clone(&app),
            descriptor,
            owner_recording_route(&app, &owners, tiers[1]),
        );
        let body = "{\"limit\":200}";
        let mut response =
            Box::pin(router.oneshot(json_request_with_length(descriptor.path(), body)));
        assert!(futures::poll!(response.as_mut()).is_pending());
        assert_eq!(*owners.lock().unwrap(), vec![tiers[0]]);
        assert_eq!(
            app.query_fanout_inflight.available_bytes(),
            0,
            "the semaphore earmarks returned credit for the pending larger acquisition"
        );
        assert_eq!(
            app.app_routed_read_body_inflight.available_bytes(),
            body_before - body.len() as u64,
            "the retained exact POST body remains charged independently"
        );
        drop(response);
        assert_eq!(
            app.query_fanout_inflight.available_bytes(),
            first_weight,
            "cancelling the wait returns all execution credit without retaining an old owner"
        );
        assert_eq!(
            app.app_routed_read_body_inflight.available_bytes(),
            body_before
        );
        drop(blocker);
        assert_eq!(app.query_fanout_inflight.available_bytes(), capacity);
    }

    #[tokio::test]
    async fn three_concurrent_owner_upgrades_make_progress_without_holding_execution_credit() {
        let mut app = mk_app_state_for_tests();
        Arc::get_mut(&mut app).unwrap().query_queue_timeout = Duration::from_secs(5);
        let tiers = routed_read_owner_working_sets(&app).collect::<Vec<_>>();
        let first_weight = routed_read_owner_weight(&app, tiers[0]).unwrap().0 as u64;
        let capacity = app.query_fanout_inflight.capacity_bytes();
        let blocker = app
            .query_fanout_inflight
            .try_acquire_parts([capacity - 3 * first_weight])
            .unwrap();
        let body_before = app.app_routed_read_body_inflight.available_bytes();
        let descriptor = route_catalog::application_api::TRANSACTIONS_QUERY_POST;
        let barrier = Arc::new(tokio::sync::Barrier::new(3));
        let owners = Arc::new(std::sync::Mutex::new([Vec::new(), Vec::new(), Vec::new()]));
        let requests = (0..3).map(|index| {
            let handler_app = Arc::clone(&app);
            let owners = Arc::clone(&owners);
            let barrier = Arc::clone(&barrier);
            let refuse_below = tiers[1];
            let route = any(move || {
                let app = Arc::clone(&handler_app);
                let owners = Arc::clone(&owners);
                let barrier = Arc::clone(&barrier);
                async move {
                    let bytes = current_routed_read_memory_envelope(&app)
                        .unwrap()
                        .working_set_bytes;
                    owners.lock().unwrap()[index].push(bytes);
                    if bytes < refuse_below {
                        // All three handlers must own their initial reservation before
                        // any asks for a larger one; semaphore FIFO cannot serialize this setup.
                        barrier.wait().await;
                        torii_proxy_error_response(
                            StatusCode::PAYLOAD_TOO_LARGE,
                            "query_capacity_exceeded",
                            "test read exceeds its owner",
                        )
                    } else {
                        StatusCode::NO_CONTENT.into_response()
                    }
                }
            });
            let router = admission_router_with(Arc::clone(&app), descriptor, route);
            router.oneshot(json_request_with_length(descriptor.path(), "{}"))
        });
        let mut responses = Box::pin(futures::future::join_all(requests));
        assert!(futures::poll!(responses.as_mut()).is_pending());
        assert!(futures::poll!(responses.as_mut()).is_pending());
        assert!(
            owners
                .lock()
                .unwrap()
                .iter()
                .all(|attempts| attempts == &[tiers[0]])
        );
        assert_eq!(
            app.app_routed_read_body_inflight.available_bytes(),
            body_before - 6
        );
        drop(blocker);
        for response in responses.await {
            let response = response.unwrap();
            assert_eq!(response.status(), StatusCode::NO_CONTENT);
            drop(response);
        }
        assert_eq!(
            app.app_routed_read_body_inflight.available_bytes(),
            body_before
        );
        assert_eq!(app.query_fanout_inflight.available_bytes(), capacity);
        assert!(
            owners
                .lock()
                .unwrap()
                .iter()
                .all(|attempts| attempts == &[tiers[0], tiers[1]])
        );
    }

    #[tokio::test(start_paused = true)]
    async fn owner_escalation_does_not_restart_the_http_deadline() {
        let mut app = mk_app_state_for_tests();
        Arc::get_mut(&mut app).unwrap().query_queue_timeout = Duration::from_millis(100);
        let attempts = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&attempts);
        let route = any(move || {
            let counted = Arc::clone(&counted);
            async move {
                let attempt = counted.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(60)).await;
                if attempt == 0 {
                    torii_proxy_error_response(
                        StatusCode::TOO_MANY_REQUESTS,
                        "query_capacity_exceeded",
                        "first owner is too small",
                    )
                } else {
                    StatusCode::OK.into_response()
                }
            }
        });
        let descriptor = route_catalog::application_api::TRANSACTIONS_QUERY_POST;
        let body_before = app.app_routed_read_body_inflight.available_bytes();
        let started = tokio::time::Instant::now();
        let response = admission_router_with(Arc::clone(&app), descriptor, route)
            .oneshot(json_request_with_length(descriptor.path(), "{}"))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(attempts.load(Ordering::SeqCst), 2);
        assert_eq!(started.elapsed(), Duration::from_millis(100));
        drop(response);
        assert_eq!(
            app.app_routed_read_body_inflight.available_bytes(),
            body_before
        );
    }

    #[tokio::test(start_paused = true)]
    async fn queued_read_then_owner_growth_succeeds_within_one_deadline() {
        let mut app = mk_app_state_for_tests();
        Arc::get_mut(&mut app).unwrap().query_queue_timeout = Duration::from_millis(100);
        let occupied = occupy_fanout_pool(&app);
        let attempts = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&attempts);
        let route = any(move || {
            let counted = Arc::clone(&counted);
            async move {
                let attempt = counted.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(20)).await;
                if attempt == 0 {
                    torii_proxy_error_response(
                        StatusCode::TOO_MANY_REQUESTS,
                        "query_capacity_exceeded",
                        "first owner is too small",
                    )
                } else {
                    Response::new(Body::from("completed"))
                }
            }
        });
        let descriptor = route_catalog::application_api::TRANSACTIONS_QUERY_POST;
        let started = tokio::time::Instant::now();
        let mut response = Box::pin(
            admission_router_with(Arc::clone(&app), descriptor, route)
                .oneshot(json_request_with_length(descriptor.path(), "{}")),
        );
        assert!(futures::poll!(response.as_mut()).is_pending());
        tokio::time::advance(Duration::from_millis(30)).await;
        drop(occupied);
        let response = response.await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            axum::body::to_bytes(response.into_body(), 64)
                .await
                .unwrap()
                .as_ref(),
            b"completed"
        );
        assert_eq!(attempts.load(Ordering::SeqCst), 2);
        assert_eq!(started.elapsed(), Duration::from_millis(70));
    }

    fn admission_router_with(
        app: SharedAppState,
        descriptor: iroha_torii_shared::route_catalog::RouteDescriptor,
        route: axum::routing::MethodRouter,
    ) -> Router {
        Router::new()
            .route(descriptor.path(), route)
            .layer(from_fn_with_state(
                app,
                enforce_app_routed_read_http_admission,
            ))
            .layer(from_fn(move |request, next| {
                insert_test_route_metadata(descriptor, request, next)
            }))
    }

    /// Record each attempt's owner and refuse with an owner-limit error below `refuse_below`.
    fn owner_recording_route(
        app: &SharedAppState,
        owners: &Arc<std::sync::Mutex<Vec<usize>>>,
        refuse_below: usize,
    ) -> axum::routing::MethodRouter {
        let app = Arc::clone(app);
        let owners = Arc::clone(owners);
        any(move || {
            let app = Arc::clone(&app);
            let owners = Arc::clone(&owners);
            async move {
                let working_set = current_routed_read_memory_envelope(&app)
                    .expect("handler runs under its routed-read owner")
                    .working_set_bytes;
                owners.lock().unwrap().push(working_set);
                if working_set < refuse_below {
                    torii_proxy_error_response(
                        StatusCode::PAYLOAD_TOO_LARGE,
                        "query_capacity_exceeded",
                        "test read exceeds its owner",
                    )
                } else {
                    axum::response::IntoResponse::into_response(StatusCode::NO_CONTENT)
                }
            }
        })
    }

    fn json_request_with_length(path: &str, body: &'static str) -> Request<Body> {
        let mut request = json_request(path, Body::from(body));
        request
            .headers_mut()
            .insert(header::CONTENT_LENGTH, HeaderValue::from(body.len()));
        request
    }

    #[tokio::test]
    async fn routed_read_starts_with_the_smallest_owner_that_admits_its_body() {
        let app = mk_app_state_for_tests();
        let tiers = routed_read_owner_working_sets(&app).collect::<Vec<_>>();
        assert!(tiers.len() > 1);
        assert_eq!(
            tiers.last().copied(),
            Some(app.query_fanout_working_set_bytes)
        );
        assert!(tiers.windows(2).all(|pair| pair[0] < pair[1]));
        let descriptor = route_catalog::application_api::ACCOUNTS_QUERY_POST;
        let owners = Arc::new(std::sync::Mutex::new(Vec::new()));
        let before = app.query_fanout_inflight.available_permits();
        for (request, expected) in [
            (json_request_with_length(descriptor.path(), "{}"), tiers[0]),
            // An undeclared body length may need the whole configured body limit.
            (
                json_request(descriptor.path(), Body::from("{}")),
                app.query_fanout_working_set_bytes,
            ),
        ] {
            let response = admission_router_with(
                Arc::clone(&app),
                descriptor,
                owner_recording_route(&app, &owners, 0),
            )
            .oneshot(request)
            .await
            .unwrap();
            assert_eq!(response.status(), StatusCode::NO_CONTENT);
            drop(response);
            assert_eq!(owners.lock().unwrap().pop(), Some(expected));
        }
        assert_eq!(app.query_fanout_inflight.available_permits(), before);
    }

    #[tokio::test]
    async fn routed_read_retries_with_a_larger_owner_only_when_its_own_limit_refuses() {
        let app = mk_app_state_for_tests();
        let tiers = routed_read_owner_working_sets(&app).collect::<Vec<_>>();
        let ceiling = app.query_fanout_working_set_bytes;
        let descriptor = route_catalog::application_api::ACCOUNTS_QUERY_POST;
        let before = app.query_fanout_inflight.available_permits();
        for (refuse_below, status) in [
            // Refused below the ceiling: each smaller owner once, then the ceiling serves it.
            (ceiling, StatusCode::NO_CONTENT),
            // Refused by every owner: the ceiling's refusal is returned unchanged.
            (usize::MAX, StatusCode::PAYLOAD_TOO_LARGE),
        ] {
            let owners = Arc::new(std::sync::Mutex::new(Vec::new()));
            let response = admission_router_with(
                Arc::clone(&app),
                descriptor,
                owner_recording_route(&app, &owners, refuse_below),
            )
            .oneshot(json_request_with_length(descriptor.path(), "{}"))
            .await
            .unwrap();
            assert_eq!(response.status(), status);
            drop(response);
            assert_eq!(*owners.lock().unwrap(), tiers);
            assert_eq!(app.query_fanout_inflight.available_permits(), before);
        }
        // Any other refusal is final with the first owner.
        let attempts = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&attempts);
        let route = any(move || {
            counted.fetch_add(1, Ordering::SeqCst);
            async { StatusCode::NOT_FOUND }
        });
        let response = admission_router_with(Arc::clone(&app), descriptor, route)
            .oneshot(json_request_with_length(descriptor.path(), "{}"))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        drop(response);
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
        assert_eq!(app.query_fanout_inflight.available_permits(), before);
    }

    #[tokio::test]
    async fn producer_refusal_marks_its_owner_for_a_larger_retry() {
        let app = mk_app_state_for_tests();
        let tiers = routed_read_owner_working_sets(&app).count();
        let descriptor = route_catalog::application_api::ACCOUNTS_QUERY_POST;
        let attempts = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&attempts);
        let route = any(move || {
            counted.fetch_add(1, Ordering::SeqCst);
            async {
                let owner = crate::history_producer::HistoryProducerOwner::current()
                    .expect("handler runs under its routed-read owner");
                match owner.selected::<u8>(1 << 40) {
                    Ok(_) => axum::response::IntoResponse::into_response(StatusCode::NO_CONTENT),
                    Err(error) => axum::response::IntoResponse::into_response(error),
                }
            }
        });
        let response = admission_router_with(Arc::clone(&app), descriptor, route)
            .oneshot(json_request_with_length(descriptor.path(), "{}"))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(attempts.load(Ordering::SeqCst), tiers);
    }

    /// Model a bounded producer that keeps a valid row and continuation after its
    /// actual admitted owner refuses the remaining selected-row backing.
    fn successful_partial_owner_route(
        owners: &Arc<std::sync::Mutex<Vec<usize>>>,
        required: usize,
    ) -> axum::routing::MethodRouter {
        let owners = Arc::clone(owners);
        any(move || {
            let owners = Arc::clone(&owners);
            async move {
                let owner = crate::history_producer::HistoryProducerOwner::current()
                    .expect("producer retains its routed-read owner");
                owners.lock().unwrap().push(owner.working_set_bytes());
                let complete = owner.selected::<u8>(required).is_ok();
                Response::new(Body::from(if complete {
                    r#"{"items":[1,2],"next_cursor":null}"#
                } else {
                    r#"{"items":[1],"next_cursor":"unread-row"}"#
                }))
            }
        })
    }

    #[tokio::test]
    async fn routed_read_retries_successful_partial_page_after_owner_refusal() {
        let app = mk_app_state_for_tests();
        let tiers = routed_read_owner_working_sets(&app).collect::<Vec<_>>();
        assert!(tiers.len() > 1);
        let required = QueryFanoutMemoryEnvelope::for_body_admission(tiers[0])
            .unwrap()
            .accumulator_retained_bytes
            + 1;
        let owners = Arc::new(std::sync::Mutex::new(Vec::new()));
        let before = app.query_fanout_inflight.available_permits();
        let descriptor = route_catalog::application_api::EXPLORER_BLOCKS_QUERY_POST;
        let response = admission_router_with(
            Arc::clone(&app),
            descriptor,
            successful_partial_owner_route(&owners, required),
        )
        .oneshot(json_request_with_length(descriptor.path(), "{}"))
        .await
        .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            axum::body::to_bytes(response.into_body(), 1024)
                .await
                .unwrap(),
            r#"{"items":[1,2],"next_cursor":null}"#
        );
        assert_eq!(*owners.lock().unwrap(), tiers[..2]);
        assert_eq!(app.query_fanout_inflight.available_permits(), before);
    }

    #[tokio::test]
    async fn routed_read_keeps_successful_partial_page_at_largest_owner() {
        let app = mk_app_state_for_tests();
        let tiers = routed_read_owner_working_sets(&app).collect::<Vec<_>>();
        let owners = Arc::new(std::sync::Mutex::new(Vec::new()));
        let before = app.query_fanout_inflight.available_permits();
        let descriptor = route_catalog::application_api::EXPLORER_BLOCKS_QUERY_POST;
        let response = admission_router_with(
            Arc::clone(&app),
            descriptor,
            successful_partial_owner_route(&owners, usize::MAX),
        )
        .oneshot(json_request_with_length(descriptor.path(), "{}"))
        .await
        .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            axum::body::to_bytes(response.into_body(), 1024)
                .await
                .unwrap(),
            r#"{"items":[1],"next_cursor":"unread-row"}"#
        );
        assert_eq!(*owners.lock().unwrap(), tiers);
        assert_eq!(app.query_fanout_inflight.available_permits(), before);
    }

    #[tokio::test]
    async fn routed_read_does_not_retry_success_without_owner_refusal() {
        let app = mk_app_state_for_tests();
        let attempts = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&attempts);
        let descriptor = route_catalog::application_api::EXPLORER_BLOCKS_QUERY_POST;
        let route = any(move || {
            counted.fetch_add(1, Ordering::SeqCst);
            async {
                let mut response = Response::new(Body::from("valid partial page"));
                // A success header alone must not invent an owner refusal.
                response.headers_mut().insert(
                    "x-iroha-reject-code",
                    HeaderValue::from_static("query_capacity_exceeded"),
                );
                response
            }
        });
        let before = app.query_fanout_inflight.available_permits();
        let response = admission_router_with(Arc::clone(&app), descriptor, route)
            .oneshot(json_request_with_length(descriptor.path(), "{}"))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        drop(response);
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
        assert_eq!(app.query_fanout_inflight.available_permits(), before);
    }

    #[tokio::test]
    async fn local_routed_read_owner_books_without_the_proxy_candidate_allowance() {
        let app = mk_app_state_for_tests();
        let tiers = routed_read_owner_working_sets(&app).collect::<Vec<_>>();
        let candidates = query_fanout_candidate_snapshot_overhead_bytes().unwrap();
        let pool = &app.query_fanout_inflight;
        let credit = |bytes: usize| {
            u64::from(pool.permits_for_parts([bytes as u64]).unwrap().get())
                * pool.bytes_per_permit.get()
        };
        let before = pool.available_bytes();
        for (working_set, weight, local_only) in [
            (tiers[0], tiers[0] - candidates, true),
            (
                app.query_fanout_working_set_bytes,
                app.query_fanout_working_set_bytes,
                false,
            ),
        ] {
            let owner = acquire_app_routed_read_http_memory(&app, working_set)
                .await
                .unwrap();
            assert_eq!(owner.is_local_only(), local_only);
            assert_eq!(
                owner.admitted_envelope(&app).unwrap().working_set_bytes,
                working_set
            );
            assert_eq!(before - pool.available_bytes(), credit(weight));
            drop(owner);
            assert_eq!(pool.available_bytes(), before);
        }
    }

    #[tokio::test]
    async fn local_only_owner_refuses_to_send_its_read_to_another_validator() {
        let app = mk_app_state_for_tests();
        let smallest = routed_read_owner_working_sets(&app).next().unwrap();
        let local = acquire_app_routed_read_http_memory(&app, smallest)
            .await
            .unwrap();
        let complete = try_acquire_new_query_fanout_memory(&app).unwrap();
        assert!(local_only_owner_refusal(&app).is_none());
        COLLECTION_READ_MEMORY_RESERVATION
            .scope(complete.clone(), async {
                assert!(local_only_owner_refusal(&app).is_none());
            })
            .await;
        COLLECTION_READ_MEMORY_RESERVATION
            .scope(local.clone(), async {
                let refusal = local_only_owner_refusal(&app).expect("local-only owner refuses");
                assert!(!refusal.status().is_success());
                assert!(app_routed_read_owner_refused(&refusal, &local));
            })
            .await;
    }

    #[tokio::test]
    async fn history_capacity_refusal_marks_the_routed_owner_for_a_larger_retry() {
        use iroha_core::execution_attempt::ExecutionAttemptError;
        use iroha_data_model::query::error::QueryExecutionFail;
        let app = mk_app_state_for_tests();
        let smallest = routed_read_owner_working_sets(&app).next().unwrap();
        for (error, marks) in [
            (
                ExecutionAttemptError::Rejected(QueryExecutionFail::GasBudgetExceeded),
                true,
            ),
            (
                ExecutionAttemptError::Rejected(QueryExecutionFail::CapacityLimit),
                true,
            ),
            (
                ExecutionAttemptError::Rejected(QueryExecutionFail::NotFound),
                false,
            ),
        ] {
            let owner = acquire_app_routed_read_http_memory(&app, smallest)
                .await
                .unwrap();
            COLLECTION_READ_MEMORY_RESERVATION
                .scope(owner.clone(), async {
                    drop(crate::canonical_history::query_attempt_error(error));
                })
                .await;
            assert_eq!(owner.owner_limit_refused(), marks);
        }
    }

    #[tokio::test]
    async fn proof_read_credit_waits_for_the_pool_within_its_deadline() {
        let mut app = mk_app_state_for_tests();
        Arc::get_mut(&mut app).unwrap().query_queue_timeout = Duration::from_secs(5);
        let bytes = app.query_fanout_working_set_bytes;
        let before = app.query_fanout_inflight.available_permits();
        let occupied = occupy_fanout_pool(&app);
        let mut waiting = Box::pin(acquire_query_pool_credit(&app, bytes));
        assert!(futures::poll!(waiting.as_mut()).is_pending());
        drop(occupied);
        let credit = waiting.await.expect("credit once the pool frees");
        assert!(app.query_fanout_inflight.available_permits() < before);
        drop(credit);
        assert_eq!(app.query_fanout_inflight.available_permits(), before);
        for timeout in [Duration::from_millis(20), Duration::ZERO] {
            Arc::get_mut(&mut app).unwrap().query_queue_timeout = timeout;
            let occupied = occupy_fanout_pool(&app);
            let started = tokio::time::Instant::now();
            assert!(acquire_query_pool_credit(&app, bytes).await.is_none());
            assert!(started.elapsed() >= timeout);
            drop(occupied);
        }
        assert_eq!(app.query_fanout_inflight.available_permits(), before);
    }

    #[test]
    fn canonical_authentication_sizes_its_owner_from_the_request() {
        let app = mk_app_state_for_tests();
        let tiers = routed_read_owner_working_sets(&app).collect::<Vec<_>>();
        let mut headers = HeaderMap::new();
        let unit = canonical_authentication_unit_bytes(&headers);
        assert_eq!(unit, Some(CANONICAL_AUTHENTICATION_MIN_UNIT_BYTES));
        assert_eq!(authentication_owner_working_set(&app, unit), tiers[0]);
        headers.insert(header::CONTENT_LENGTH, HeaderValue::from(1024 * 1024));
        let unit = canonical_authentication_unit_bytes(&headers);
        assert_eq!(unit, Some(1024 * 1024));
        let owner = authentication_owner_working_set(&app, unit);
        assert!(owner > tiers[0]);
        let envelope = QueryFanoutMemoryEnvelope::for_body_admission(owner).unwrap();
        assert!(envelope.route_body_bytes >= 1024 * 1024);
        assert!(envelope.decode_allocated_bytes >= 1024 * 1024);
        headers.remove(header::CONTENT_LENGTH);
        headers.insert(
            header::TRANSFER_ENCODING,
            HeaderValue::from_static("chunked"),
        );
        assert_eq!(canonical_authentication_unit_bytes(&headers), None);
        assert_eq!(
            authentication_owner_working_set(&app, None),
            app.query_fanout_working_set_bytes
        );
        headers.remove(header::TRANSFER_ENCODING);
        headers.insert(
            crate::app_auth::HEADER_WITNESS,
            HeaderValue::from_str(&"w".repeat(300_000)).unwrap(),
        );
        assert_eq!(canonical_authentication_unit_bytes(&headers), Some(300_000));
    }

    #[tokio::test]
    async fn authentication_owner_waits_for_a_small_owner_or_borrows_the_admitted_one() {
        let mut app = mk_app_state_for_tests();
        Arc::get_mut(&mut app).unwrap().query_queue_timeout = Duration::from_secs(5);
        let tiers = routed_read_owner_working_sets(&app).collect::<Vec<_>>();
        let before = app.query_fanout_inflight.available_permits();
        let occupied = occupy_fanout_pool(&app);
        let mut waiting = Box::pin(
            crate::history_producer::HistoryProducerOwner::authentication_read_waiting(
                &app,
                Some(CANONICAL_AUTHENTICATION_MIN_UNIT_BYTES),
            ),
        );
        assert!(futures::poll!(waiting.as_mut()).is_pending());
        drop(occupied);
        let Ok((owner, borrowed)) = waiting.await else {
            panic!("authentication owner admitted after capacity frees");
        };
        assert!(!borrowed);
        assert_eq!(owner.working_set_bytes(), tiers[0]);
        drop(owner);
        assert_eq!(app.query_fanout_inflight.available_permits(), before);
        let routed = acquire_app_routed_read_http_memory(&app, tiers[1])
            .await
            .unwrap();
        COLLECTION_READ_MEMORY_RESERVATION
            .scope(routed.clone(), async {
                let Ok((owner, borrowed)) =
                    crate::history_producer::HistoryProducerOwner::authentication_read_waiting(
                        &app, None,
                    )
                    .await
                else {
                    panic!("routed owner is borrowed");
                };
                assert!(borrowed);
                assert_eq!(owner.working_set_bytes(), tiers[1]);
            })
            .await;
    }

    #[tokio::test]
    async fn routed_read_retry_reuses_its_first_verified_authentication() {
        let app = mk_app_state_for_tests();
        let ceiling = app.query_fanout_working_set_bytes;
        let descriptor = route_catalog::application_api::ACCOUNTS_QUERY_POST;
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let recorded = Arc::clone(&seen);
        let route_app = Arc::clone(&app);
        let route = any(move || {
            let recorded = Arc::clone(&recorded);
            let app = Arc::clone(&route_app);
            async move {
                let cached = routed_read_canonical_auth();
                recorded.lock().unwrap().push(cached.is_some());
                if cached.is_none() {
                    remember_routed_read_canonical_auth(None);
                }
                let working_set = current_routed_read_memory_envelope(&app)
                    .expect("handler runs under its routed-read owner")
                    .working_set_bytes;
                if working_set < ceiling {
                    torii_proxy_error_response(
                        StatusCode::PAYLOAD_TOO_LARGE,
                        "query_capacity_exceeded",
                        "test read exceeds its owner",
                    )
                } else {
                    axum::response::IntoResponse::into_response(StatusCode::NO_CONTENT)
                }
            }
        });
        let response = admission_router_with(Arc::clone(&app), descriptor, route)
            .oneshot(json_request_with_length(descriptor.path(), "{}"))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        let seen = seen.lock().unwrap();
        assert!(seen.len() > 1);
        assert_eq!(seen.first(), Some(&false));
        assert!(seen[1..].iter().all(|cached| *cached));
        assert!(routed_read_canonical_auth().is_none());
    }

    #[tokio::test]
    async fn signed_accounts_get_owner_retry_preserves_auth_and_rejects_external_replay() {
        use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR};

        let app = crate::tests_runtime_handlers::native_ingress_app_with_world_for_test(
            crate::tests_runtime_handlers::world_with_account(&ALICE_ID),
        );
        let visible_routes = torii_visible_account_read_routes(app.as_ref(), Some(&ALICE_ID));
        let route = collection_execution_route(app.as_ref(), &visible_routes)
            .expect("signed accounts fixture has an execution route");
        assert!(should_execute_route_locally(app.as_ref(), route));
        let ceiling = app.query_fanout_working_set_bytes;
        let descriptor = route_catalog::application_api::ACCOUNTS_GET;
        let owners = Arc::new(std::sync::Mutex::new(Vec::new()));
        let route_app = Arc::clone(&app);
        let route_owners = Arc::clone(&owners);
        let route = any(move |method: Method, uri: Uri, headers: HeaderMap| {
            let app = Arc::clone(&route_app);
            let owners = Arc::clone(&route_owners);
            async move {
                let working_set = current_routed_read_memory_envelope(&app)
                    .expect("accounts handler has an admitted owner")
                    .working_set_bytes;
                owners.lock().unwrap().push(working_set);
                let response = match handler_accounts_list(
                    State(app),
                    method,
                    uri,
                    headers,
                    crate::loopback_connect_info(),
                )
                .await
                {
                    Ok(response) => response.into_response(),
                    Err(error) => return error.into_response(),
                };
                // Exercise the real authenticated GET handler before making its owner
                // insufficient. This deterministic capacity boundary reproduces a page
                // whose retained rows fit only a larger owner, without a huge fixture.
                if response.status().is_success() && working_set < ceiling {
                    drop(response);
                    torii_proxy_error_response(
                        StatusCode::PAYLOAD_TOO_LARGE,
                        "query_capacity_exceeded",
                        "accounts page exceeds this test owner",
                    )
                } else {
                    response
                }
            }
        });
        let router = admission_router_with(Arc::clone(&app), descriptor, route).layer(from_fn(
            |request, next: Next| async move {
                utils::with_current_response_format(ResponseFormat::Json, next.run(request)).await
            },
        ));
        let uri: Uri = "/v1/accounts?limit=500".parse().expect("accounts URI");
        let headers = crate::tests_runtime_handlers::signed_network_app_headers(
            app.state.network_id_ref(),
            &ALICE_ID,
            &ALICE_KEYPAIR,
            &Method::GET,
            &uri,
            &[],
        );
        let request = |headers: HeaderMap| {
            let mut request = Request::builder()
                .method(Method::GET)
                .uri(uri.clone())
                .body(Body::empty())
                .expect("signed accounts request");
            *request.headers_mut() = headers;
            request
        };
        let response = router
            .clone()
            .oneshot(request(headers.clone()))
            .await
            .expect("accounts response");
        let status = response.status();
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("accounts response body");
        assert_eq!(
            status,
            StatusCode::OK,
            "an internal owner retry must not consume its own canonical nonce twice; owners={:?}; body={}",
            *owners.lock().unwrap(),
            String::from_utf8_lossy(&body),
        );
        drop(body);
        let first_owners = owners.lock().unwrap().clone();
        assert!(
            first_owners.len() >= 2,
            "the signed GET must actually retry"
        );
        assert!(first_owners.windows(2).all(|pair| pair[0] < pair[1]));
        assert_eq!(first_owners.last(), Some(&ceiling));
        assert!(
            routed_read_canonical_auth().is_none(),
            "authentication stays request-local"
        );

        let replay = router
            .clone()
            .oneshot(request(headers))
            .await
            .expect("replay response");
        assert_eq!(
            replay.status(),
            StatusCode::UNAUTHORIZED,
            "another HTTP request with the consumed nonce must remain forbidden"
        );
        let body = axum::body::to_bytes(replay.into_body(), usize::MAX)
            .await
            .expect("replay error body");
        let body = String::from_utf8(body.to_vec()).expect("JSON error text");
        assert!(body.contains("canonical_authentication_invalid"), "{body}");
        assert!(body.contains("request nonce already used"), "{body}");
        assert_eq!(
            owners.lock().unwrap().len(),
            first_owners.len() + 1,
            "an external replay must fail before owner escalation"
        );

        let fresh_headers = crate::tests_runtime_handlers::signed_network_app_headers(
            app.state.network_id_ref(),
            &ALICE_ID,
            &ALICE_KEYPAIR,
            &Method::GET,
            &uri,
            &[],
        );
        let fresh = router
            .oneshot(request(fresh_headers))
            .await
            .expect("fresh request response");
        assert_eq!(
            fresh.status(),
            StatusCode::OK,
            "a fresh nonce still authenticates"
        );
    }

    #[tokio::test]
    async fn required_header_auth_owner_retry_preserves_auth_and_rejects_unsigned_and_replay() {
        use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR};

        let app = crate::tests_runtime_handlers::mk_app_state_for_tests_with_world(
            crate::tests_runtime_handlers::world_with_account(&ALICE_ID),
        );
        let ceiling = app.query_fanout_working_set_bytes;
        let descriptor = route_catalog::aliases::RESOLVE_INDEX;
        let owners = Arc::new(std::sync::Mutex::new(Vec::new()));
        let route_app = Arc::clone(&app);
        let route_owners = Arc::clone(&owners);
        let route = any(
            move |method: Method, uri: Uri, headers: HeaderMap, body: Bytes| {
                let app = Arc::clone(&route_app);
                let owners = Arc::clone(&route_owners);
                async move {
                    let caller = match require_signed_account_request(
                        &app,
                        &headers,
                        &method,
                        &uri,
                        body.as_ref(),
                        "test_auth_required",
                        "signed account headers are required",
                    )
                    .await
                    {
                        Ok(caller) => caller,
                        Err(error) => return error.into_response(),
                    };
                    assert_eq!(caller, *ALICE_ID);
                    let working_set = current_routed_read_memory_envelope(&app)
                        .expect("required-auth read has an admitted owner")
                        .working_set_bytes;
                    owners.lock().unwrap().push(working_set);
                    if working_set < ceiling {
                        torii_proxy_error_response(
                            StatusCode::PAYLOAD_TOO_LARGE,
                            "query_capacity_exceeded",
                            "alias index exceeds this test owner",
                        )
                    } else {
                        StatusCode::OK.into_response()
                    }
                }
            },
        );
        let router = admission_router_with(Arc::clone(&app), descriptor, route).layer(from_fn(
            |request, next: Next| async move {
                utils::with_current_response_format(ResponseFormat::Json, next.run(request)).await
            },
        ));
        let uri: Uri = descriptor.path().parse().expect("alias index URI");
        let body = b"{}";
        let request = |mut headers: HeaderMap| {
            headers.insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json"),
            );
            headers.insert(header::CONTENT_LENGTH, HeaderValue::from_static("2"));
            let mut request = Request::builder()
                .method(Method::POST)
                .uri(uri.clone())
                .body(Body::from(body.as_slice()))
                .expect("alias index request");
            *request.headers_mut() = headers;
            request
        };
        let unsigned = router
            .clone()
            .oneshot(request(HeaderMap::new()))
            .await
            .expect("unsigned response");
        assert_eq!(unsigned.status(), StatusCode::UNAUTHORIZED);
        drop(unsigned);
        assert!(
            owners.lock().unwrap().is_empty(),
            "unsigned reads never execute"
        );

        let headers = crate::tests_runtime_handlers::signed_app_headers(
            &ALICE_ID,
            &ALICE_KEYPAIR,
            &Method::POST,
            &uri,
            body,
        );
        let response = router
            .clone()
            .oneshot(request(headers.clone()))
            .await
            .expect("signed response");
        assert_eq!(response.status(), StatusCode::OK);
        drop(response);
        let successful_owners = owners.lock().unwrap().clone();
        assert!(
            successful_owners.len() >= 2,
            "required authentication must survive a real retry"
        );
        assert!(successful_owners.windows(2).all(|pair| pair[0] < pair[1]));
        assert_eq!(successful_owners.last(), Some(&ceiling));

        let replay = router
            .clone()
            .oneshot(request(headers))
            .await
            .expect("replay response");
        assert_eq!(
            replay.status(),
            StatusCode::FORBIDDEN,
            "required header auth preserves its existing credential-refusal status"
        );
        let replay_body = axum::body::to_bytes(replay.into_body(), usize::MAX)
            .await
            .expect("replay body");
        assert!(String::from_utf8_lossy(&replay_body).contains("request nonce already used"));
        let unsigned = router
            .oneshot(request(HeaderMap::new()))
            .await
            .expect("unsigned response");
        assert_eq!(
            unsigned.status(),
            StatusCode::UNAUTHORIZED,
            "a separate unsigned request cannot inherit the earlier signed caller"
        );
        assert_eq!(
            *owners.lock().unwrap(),
            successful_owners,
            "refused requests never reach the owner-bound read"
        );
    }

    #[tokio::test]
    async fn solo_bodyless_burst_queues_under_one_unchanged_memory_working_set() {
        let mut app = mk_app_state_for_tests();
        Arc::get_mut(&mut app).unwrap().query_queue_timeout = Duration::from_secs(5);
        let before = app.query_fanout_inflight.available_permits();
        let occupied = occupy_fanout_pool(&app);
        let descriptor = route_catalog::application_api::ACCOUNTS_GET;
        let mut reads = Vec::new();
        for _ in 0..12 {
            let router = admission_router(Arc::clone(&app), descriptor, false);
            let request = Request::builder()
                .uri(format!("{}?limit=100", descriptor.path()))
                .body(Body::empty())
                .unwrap();
            let mut read = Box::pin(async move {
                let response = router.oneshot(request).await.unwrap();
                assert_eq!(response.status(), StatusCode::NO_CONTENT);
                drop(response);
            });
            assert!(futures::poll!(read.as_mut()).is_pending());
            reads.push(read);
        }
        assert_eq!(app.query_fanout_inflight.available_permits(), 0);
        drop(occupied);
        futures::future::join_all(reads).await;
        assert_eq!(app.query_fanout_inflight.available_permits(), before);
        assert_eq!(
            app.app_routed_read_waiters.available_permits(),
            defaults::torii::QUERY_MAX_INFLIGHT.get()
        );
    }

    #[tokio::test]
    async fn bodyless_read_queue_keeps_finite_count_and_deadline() {
        let mut app = mk_app_state_for_tests();
        let state = Arc::get_mut(&mut app).unwrap();
        state.query_queue_timeout = Duration::from_millis(10);
        state.app_routed_read_waiters = Arc::new(tokio::sync::Semaphore::new(1));
        let before = app.query_fanout_inflight.available_permits();
        let occupied = occupy_fanout_pool(&app);
        let mut waiting = Box::pin(acquire_app_routed_read_http_memory(
            &app,
            app.query_fanout_working_set_bytes,
        ));
        assert!(futures::poll!(waiting.as_mut()).is_pending());
        let full = acquire_app_routed_read_http_memory(&app, app.query_fanout_working_set_bytes)
            .await
            .err()
            .unwrap();
        assert_eq!(full.status(), StatusCode::TOO_MANY_REQUESTS);
        let elapsed = waiting.await.err().unwrap();
        assert_eq!(elapsed.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(app.app_routed_read_waiters.available_permits(), 1);
        drop(occupied);
        assert_eq!(app.query_fanout_inflight.available_permits(), before);
    }

    #[test]
    fn dynamic_raw_target_exact_and_plus_one_precede_permit_acquisition() {
        let app = mk_app_state_for_tests();
        let before = app.query_fanout_inflight.available_permits();
        let mut plan = torii_routed_read_request_preflight_plan(&app).expect("test request plan");
        // `http::Uri` itself has a u16-sized textual ceiling. A small synthetic
        // admission cap exercises exact/+1 accounting without hitting that
        // independent parser boundary first.
        plan.raw_input_limit_bytes = 4_096;
        let exact = format!("/{}", "x".repeat(plan.raw_input_limit_bytes - 1));
        let exact_uri: axum::http::Uri = exact.parse().expect("exact URI");
        assert_eq!(
            app_routed_read_raw_target_bytes(&exact_uri),
            plan.raw_input_limit_bytes
        );
        plan.admit_raw_input(app_routed_read_raw_target_bytes(&exact_uri))
            .expect("exact raw target fits");
        let over_uri: axum::http::Uri = format!("{exact}x").parse().expect("over-limit URI");
        assert!(
            plan.admit_raw_input(app_routed_read_raw_target_bytes(&over_uri))
                .is_err()
        );
        let absolute_prefix = "http://torii.example/";
        let suffix_bytes = plan
            .raw_input_limit_bytes
            .checked_sub(absolute_prefix.len())
            .expect("request limit exceeds absolute-form prefix");
        let absolute = format!("{absolute_prefix}{}", "x".repeat(suffix_bytes));
        let absolute_uri: axum::http::Uri = absolute.parse().expect("absolute-form URI");
        assert_eq!(
            app_routed_read_raw_target_bytes(&absolute_uri),
            absolute.len()
        );
        plan.admit_raw_input(app_routed_read_raw_target_bytes(&absolute_uri))
            .expect("exact absolute-form target fits");
        let absolute_over_uri: axum::http::Uri = format!("{absolute}x")
            .parse()
            .expect("over-limit absolute-form URI");
        assert!(
            plan.admit_raw_input(app_routed_read_raw_target_bytes(&absolute_over_uri))
                .is_err()
        );
        let asterisk_uri: axum::http::Uri = "*".parse().expect("asterisk-form URI");
        assert_eq!(app_routed_read_raw_target_bytes(&asterisk_uri), 1);
        let authority_uri: axum::http::Uri =
            "torii.example:8080".parse().expect("authority-form URI");
        assert_eq!(
            app_routed_read_raw_target_bytes(&authority_uri),
            "torii.example:8080".len()
        );
        assert_eq!(app.query_fanout_inflight.available_permits(), before);
        let source = include_str!("../../torii_app_routed_read_http.rs");
        let target = source
            .find("let target_bytes = app_routed_read_raw_target_bytes")
            .expect("target preflight source");
        let permit = source
            .find("let reservation = match acquire_app_routed_read_http_memory")
            .expect("permit source");
        assert!(target < permit);
    }
}
