#[cfg(feature = "app_api")]
#[tokio::test]
async fn proof_and_compiler_slots_are_taken_only_by_authenticated_complete_requests() {
    // A handler holds the slot through the lease that admission put into its request.
    fn accept<Lease: Clone + Send + Sync + 'static>(
        slots: Arc<tokio::sync::Semaphore>,
    ) -> impl Fn(Extension<Lease>, Bytes) -> futures::future::BoxFuture<'static, StatusCode>
    + Clone
    + Send
    + Sync
    + 'static {
        move |Extension(lease), received| {
            let slots = Arc::clone(&slots);
            Box::pin(async move {
                assert_eq!(slots.available_permits(), 0, "the handler owns the slot");
                assert_eq!(received.len(), 2 * 1024 * 1024 + 1);
                drop(lease);
                StatusCode::NO_CONTENT
            })
        }
    }
    let _auth_guard = crate::tests_runtime_handlers::app_auth_test_guard(
        crate::app_auth::CanonicalRequestAuthConfig::default(),
    );
    let key_pair = checked_torii_test_ed25519_keypair(0x47, "slow body admission fixture key");
    let account_id = AccountId::new(key_pair.public_key().clone());
    let mut app = mk_app_state_for_tests_with_world(
        crate::tests_runtime_handlers::world_with_account(&account_id),
    );
    let state = Arc::get_mut(&mut app).expect("unique app state");
    state.proof_body_inflight = Arc::new(tokio::sync::Semaphore::new(1));
    state.verified_source_compile_inflight = Arc::new(tokio::sync::Semaphore::new(1));
    state.proof_limits.body_read_timeout = Duration::from_millis(300);
    state.verified_source_body_read_timeout = Duration::from_millis(300);
    // Larger than Axum's default extractor limit.
    let body = vec![7_u8; 2 * 1024 * 1024 + 1];
    let router = Router::<SharedAppState>::new()
        .route(
            "/proof",
            catalog_post(accept::<ProofBodyAdmissionLease>(Arc::clone(
                &app.proof_body_inflight,
            )))
            .authenticated_canonical_account_proof_body(app.clone(), body.len())
            .into_method_router(),
        )
        .route(
            "/source",
            catalog_post(accept::<VerifiedSourceCompileAdmission>(Arc::clone(
                &app.verified_source_compile_inflight,
            )))
            .authenticated_canonical_account_verified_source_body(app.clone(), body.len())
            .into_method_router(),
        )
        .with_state::<()>(app.clone());
    for (path, slots, busy) in [
        (
            "/proof",
            &app.proof_body_inflight,
            StatusCode::TOO_MANY_REQUESTS,
        ),
        (
            "/source",
            &app.verified_source_compile_inflight,
            StatusCode::SERVICE_UNAVAILABLE,
        ),
    ] {
        let send = |signed: bool, sent: Body| {
            let uri: axum::http::Uri = path.parse().expect("path");
            let method = axum::http::Method::POST;
            let mut request = axum::http::Request::new(sent);
            if signed {
                request
                    .headers_mut()
                    .extend(crate::tests_runtime_handlers::signed_app_headers(
                        &account_id,
                        &key_pair,
                        &method,
                        &uri,
                        &body,
                    ));
            }
            *request.method_mut() = method;
            *request.uri_mut() = uri;
            router.clone().oneshot(request)
        };
        let unread = Body::from_stream(futures::stream::poll_fn(
            |_| -> std::task::Poll<Option<Result<Bytes, std::convert::Infallible>>> {
                panic!("an unsigned request must not cost a body read")
            },
        ));
        let unsigned = send(false, unread).await.expect("response");
        assert_eq!(unsigned.status(), StatusCode::UNAUTHORIZED, "{path}");
        // Bytes that keep arriving do not extend the deadline.
        let trickle = futures::stream::unfold((), |()| async {
            tokio::time::sleep(Duration::from_millis(5)).await;
            Some((
                Ok::<_, std::convert::Infallible>(Bytes::from_static(b"x")),
                (),
            ))
        });
        let mut slow = Box::pin(send(true, Body::from_stream(trickle)));
        assert!(futures::poll!(slow.as_mut()).is_pending());
        assert_eq!(slots.available_permits(), 1, "{path}: a slow body");
        let complete = send(true, Body::from(body.clone()))
            .await
            .expect("response");
        assert_eq!(complete.status(), StatusCode::NO_CONTENT, "{path}");
        let slow = slow.await.expect("response");
        assert_eq!(slow.status(), StatusCode::REQUEST_TIMEOUT, "{path}");
        let oversized = send(true, Body::from(vec![7_u8; body.len() + 1]))
            .await
            .expect("response");
        assert_eq!(oversized.status(), StatusCode::PAYLOAD_TOO_LARGE, "{path}");
        let held = slots.try_acquire().expect("the slot is free again");
        let refused = send(true, Body::from(body.clone()))
            .await
            .expect("response");
        assert_eq!(refused.status(), busy, "{path}");
        drop(held);
    }
}
#[tokio::test]
async fn proof_json_egress_charges_the_exact_serialized_response_bytes() {
    let payload = norito::json!({"status": "exact-json-egress"});
    let expected = norito::json::to_vec(&payload).expect("encode expected response");
    assert!(expected.len() > 1);
    let mut limited_app = mk_native_app_state_for_tests();
    {
        let state = Arc::get_mut(&mut limited_app).expect("unique app state");
        state.proof_limits.retry_after = std::time::Duration::from_secs(7);
        state.proof_egress_limiter =
            limits::RateLimiter::new_u64(Some(1), Some(expected.len() as u64 - 1));
    }
    let err = proof_json_response_with_egress(
        &limited_app,
        &HeaderMap::new(),
        Some(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)),
        "v1/zk/verify-batch",
        payload.clone(),
        true,
    )
    .await
    .expect_err("one byte below the encoded response must be throttled");
    let limited_response = err.into_response();
    assert_eq!(limited_response.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(
        limited_response
            .headers()
            .get(axum::http::header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok()),
        Some("7")
    );
    let mut exact_app = mk_native_app_state_for_tests();
    Arc::get_mut(&mut exact_app)
        .expect("unique app state")
        .proof_egress_limiter = limits::RateLimiter::new_u64(Some(1), Some(expected.len() as u64));
    let response = proof_json_response_with_egress(
        &exact_app,
        &HeaderMap::new(),
        Some(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)),
        "v1/zk/verify-batch",
        payload,
        true,
    )
    .await
    .expect("an exact-byte budget should pass");
    let actual = http_body_util::BodyExt::collect(response.into_body())
        .await
        .expect("response body")
        .to_bytes();
    assert_eq!(actual.as_ref(), expected.as_slice());
}
#[tokio::test]
async fn buffered_proof_response_egress_charges_exact_bytes_and_preserves_body() {
    let expected = Bytes::from_static(b"exact-finality-proof-response");
    let response = || {
        let mut response = AxResponse::new(Body::from(expected.clone()));
        response.headers_mut().insert(
            axum::http::header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        response
    };
    let remote = Some(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST));
    let mut limited_app = mk_native_app_state_for_tests();
    Arc::get_mut(&mut limited_app)
        .expect("unique limited app state")
        .proof_egress_limiter = limits::RateLimiter::new_u64(
        Some(1),
        Some(u64::try_from(expected.len()).expect("small body") - 1),
    );
    let error = proof_response_with_exact_egress(
        limited_app.as_ref(),
        &HeaderMap::new(),
        remote,
        "v1/bridge/finality",
        response(),
        true,
    )
    .await
    .expect_err("one byte below the buffered proof response must reject");
    assert!(matches!(
        error,
        Error::ProofRateLimited {
            endpoint: "v1/bridge/finality",
            ..
        }
    ));
    let mut exact_app = mk_native_app_state_for_tests();
    Arc::get_mut(&mut exact_app)
        .expect("unique exact app state")
        .proof_egress_limiter = limits::RateLimiter::new_u64(
        Some(1),
        Some(u64::try_from(expected.len()).expect("small body")),
    );
    let admitted = proof_response_with_exact_egress(
        exact_app.as_ref(),
        &HeaderMap::new(),
        remote,
        "v1/bridge/finality",
        response(),
        true,
    )
    .await
    .expect("exact buffered proof response budget must pass");
    assert_eq!(
        admitted
            .headers()
            .get(axum::http::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok()),
        Some("application/json")
    );
    let actual = axum::body::to_bytes(admitted.into_body(), usize::MAX)
        .await
        .expect("collect admitted response");
    assert_eq!(actual, expected);
}

#[test]
fn query_validation_message_preserves_conversion_source() {
    let err = iroha_data_model::ValidationFail::QueryFailed(
        iroha_data_model::query::error::QueryExecutionFail::Conversion(
            "AccountId must use a canonical I105 literal".to_owned(),
        ),
    );
    assert_eq!(
        validation_fail_message(&err),
        "AccountId must use a canonical I105 literal"
    );
}
include!("part_4b_alias_multisig_auth.rs");
