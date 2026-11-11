// Private-root listener admission without the deployment API token: browser bootstrap routes
// and requests signed by the root's own registered accounts.

const PRIVATE_ROOT_TEST_TOKEN: &str = "owner-private-listener-token";

/// A router whose only route behaves like Torii's handlers: it applies the handler-level
/// listener check (`validate_api_token`, as `check_access` does), then authenticates a signed
/// request again, the way an account-authenticated handler does, against the route's own replay
/// evidence.
fn private_root_gate_router(app: &SharedAppState) -> axum::Router {
    let route_app = app.clone();
    axum::Router::new()
        .fallback(any(move |req: axum::http::Request<Body>| {
            let app = route_app.clone();
            async move {
                let (parts, body) = req.into_parts();
                if let Err(error) = validate_api_token(&app, &parts.headers) {
                    return error.into_response();
                }
                let body = axum::body::to_bytes(body, usize::MAX)
                    .await
                    .expect("buffered route body");
                if !canonical_account_auth_headers_present(&parts.headers) {
                    return (StatusCode::OK, "anonymous route").into_response();
                }
                match crate::app_auth::verify_canonical_network_request(
                    &app.state,
                    app.state.network_id_ref(),
                    &parts.headers,
                    crate::app_auth::CanonicalRequestParts {
                        method: &parts.method,
                        uri: &parts.uri,
                        body: body.as_ref(),
                    },
                    None,
                    crate::history_producer::HistoryProducerOwner::for_test().allocation_context(),
                ) {
                    Ok(Some(_)) => (StatusCode::OK, "route reverified").into_response(),
                    Ok(None) => StatusCode::BAD_REQUEST.into_response(),
                    Err(error) => error.into_response(),
                }
            }
        }))
        .layer(axum::middleware::from_fn_with_state(
            app.clone(),
            enforce_api_token,
        ))
}

async fn private_root_gate_call(
    router: &axum::Router,
    descriptor: route_catalog::RouteDescriptor,
    method: Method,
    body: &[u8],
    headers: HeaderMap,
) -> axum::response::Response {
    use tower::ServiceExt as _;
    let mut request = axum::http::Request::builder()
        .method(method)
        .uri(descriptor.path())
        .extension(MatchedRouteMetadata::from_descriptor(descriptor))
        .body(Body::from(body.to_vec()))
        .unwrap();
    *request.headers_mut() = headers;
    router.clone().oneshot(request).await.unwrap()
}

fn private_root_gate_app(world: World, private: bool) -> SharedAppState {
    let mut app = app_with_root_scope_for_handler_test(world, private);
    let app_mut = Arc::get_mut(&mut app).unwrap();
    app_mut.require_api_token = !private;
    app_mut.api_token_digests = Arc::new(limits::ApiTokenDigestSet::from_tokens([
        PRIVATE_ROOT_TEST_TOKEN,
    ]));
    assert_eq!(app.is_private_root(), private);
    assert!(app.requires_api_token());
    app
}

#[tokio::test]
async fn private_root_opens_only_the_browser_bootstrap_routes_anonymously() {
    for private in [false, true] {
        let app = private_root_gate_app(World::new(), private);
        let router = private_root_gate_router(&app);
        for (descriptor, method, open_on_private_root) in [
            (
                route_catalog::application_api::ACCOUNTS_CAPABILITIES_GET,
                Method::GET,
                true,
            ),
            (
                route_catalog::application_api::ACCOUNTS_INSPECT_POST,
                Method::POST,
                true,
            ),
            // Status reports the root's transaction activity; it stays closed.
            (route_catalog::diagnostic::STATUS, Method::GET, false),
            (
                route_catalog::contracts_and_verification_keys::CONTRACTS_STATE_GET,
                Method::GET,
                false,
            ),
            (route_catalog::aliases::RESOLVE, Method::POST, false),
        ] {
            let response =
                private_root_gate_call(&router, descriptor, method, &[], HeaderMap::new()).await;
            let expected = if private && open_on_private_root {
                StatusCode::OK
            } else {
                StatusCode::UNAUTHORIZED
            };
            assert_eq!(
                response.status(),
                expected,
                "{} on a {} root",
                descriptor.stable_route_id(),
                if private { "private" } else { "global" }
            );
            if private {
                assert_eq!(
                    response.headers()[axum::http::header::CACHE_CONTROL],
                    "private, no-store"
                );
            }
        }
    }
}

#[tokio::test]
async fn private_root_admits_requests_signed_by_its_granted_participants_only() {
    let key_pair = checked_torii_test_ed25519_keypair(0x51, "private-root participant key");
    let participant = AccountId::new(key_pair.public_key().clone());
    let stranger_key = checked_torii_test_ed25519_keypair(0x52, "unregistered private-root key");
    let stranger = AccountId::new(stranger_key.public_key().clone());
    let app = private_root_gate_app(world_with_account(&participant), true);
    let network = *app.state.network_id_ref();
    let router = private_root_gate_router(&app);
    let signed = |account: &AccountId, keys: &KeyPair, method: &Method, path: &str, body: &[u8]| {
        let uri: axum::http::Uri = path.parse().unwrap();
        signed_network_app_headers(&network, account, keys, method, &uri, body)
    };

    // Registration alone does not make an account a participant of the root.
    let state_read = route_catalog::contracts_and_verification_keys::CONTRACTS_STATE_GET;
    let headers = signed(&participant, &key_pair, &Method::GET, state_read.path(), b"");
    let response = private_root_gate_call(&router, state_read, Method::GET, b"", headers).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "registered without the read grant");
    grant_account_permission_for_test(
        &app,
        &participant,
        CanReadRestrictedDataspace {
            dataspace: DataSpaceId::new(u64::MAX - 1),
        }
        .into(),
    );
    for (descriptor, method, body) in [
        // Account-authenticated route: the handler verifies again.
        (
            route_catalog::contracts_and_verification_keys::MULTISIG_SPEC_POST,
            Method::POST,
            br#"{"multisig_account_id":"participant"}"#.as_slice(),
        ),
        // Listener-default public read: the gate is the only participant check.
        (
            route_catalog::contracts_and_verification_keys::CONTRACTS_STATE_GET,
            Method::GET,
            b"".as_slice(),
        ),
        // Dataspace-visible read: the signature selects the caller's visibility.
        (
            route_catalog::aliases::RESOLVE,
            Method::POST,
            br#"{"alias":"banking@cbsi"}"#.as_slice(),
        ),
    ] {
        let id = descriptor.stable_route_id();
        let headers = signed(&participant, &key_pair, &method, descriptor.path(), body);
        let response =
            private_root_gate_call(&router, descriptor, method.clone(), body, headers.clone())
                .await;
        assert_eq!(response.status(), StatusCode::OK, "{id}: participant admitted");
        assert_eq!(
            response.headers()[axum::http::header::CACHE_CONTROL],
            "private, no-store"
        );
        let replay =
            private_root_gate_call(&router, descriptor, method.clone(), body, headers).await;
        assert_eq!(replay.status(), StatusCode::UNAUTHORIZED, "{id}: replay refused");

        // An account the root never registered is refused like a missing token.
        let foreign = signed(&stranger, &stranger_key, &method, descriptor.path(), body);
        let response =
            private_root_gate_call(&router, descriptor, method.clone(), body, foreign).await;
        assert_eq!(
            response.status(),
            StatusCode::UNAUTHORIZED,
            "{id}: unregistered signer refused like a missing token"
        );
        assert_eq!(
            response.headers()[axum::http::header::CACHE_CONTROL],
            "private, no-store"
        );

        // A signature over another body does not cover the request.
        let other_body = signed(&participant, &key_pair, &method, descriptor.path(), b"{}");
        let response =
            private_root_gate_call(&router, descriptor, method.clone(), body, other_body).await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{id}: body binding");

        let mut wrong_token = signed(&participant, &key_pair, &method, descriptor.path(), body);
        wrong_token.insert(HEADER_API_TOKEN, HeaderValue::from_static("wrong-token"));
        let response =
            private_root_gate_call(&router, descriptor, method.clone(), body, wrong_token).await;
        assert_eq!(
            response.status(),
            StatusCode::UNAUTHORIZED,
            "{id}: a presented token is never bypassed"
        );
    }

    // Routes with their own credential or a privileged surface keep the listener token.
    for descriptor in [
        route_catalog::sumeragi::PRIVATE_ROOT_REGISTRATION,
        route_catalog::runtime_governance::RUNTIME_UPGRADES,
        route_catalog::diagnostic::STATUS,
    ] {
        let headers = signed(&participant, &key_pair, &Method::GET, descriptor.path(), b"");
        let response =
            private_root_gate_call(&router, descriptor, Method::GET, b"", headers).await;
        assert_eq!(
            response.status(),
            StatusCode::UNAUTHORIZED,
            "{} keeps the listener token",
            descriptor.stable_route_id()
        );
    }

    // A body beyond the gate's bound needs the listener token.
    let large = vec![b' '; PRIVATE_ROOT_PARTICIPANT_MAX_BODY_BYTES + 1];
    let descriptor = route_catalog::contracts_and_verification_keys::MULTISIG_SPEC_POST;
    let headers = signed(&participant, &key_pair, &Method::POST, descriptor.path(), &large);
    let response =
        private_root_gate_call(&router, descriptor, Method::POST, &large, headers).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    // The owner's token keeps working unchanged.
    let mut owner = HeaderMap::new();
    owner.insert(HEADER_API_TOKEN, HeaderValue::from_static(PRIVATE_ROOT_TEST_TOKEN));
    let response = private_root_gate_call(
        &router,
        route_catalog::diagnostic::STATUS,
        Method::GET,
        b"",
        owner,
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn private_root_admission_marker_cannot_be_forged_by_a_client() {
    let key_pair = checked_torii_test_ed25519_keypair(0x54, "private-root marker participant key");
    let participant = AccountId::new(key_pair.public_key().clone());
    let app = private_root_gate_app(world_with_account(&participant), true);
    grant_account_permission_for_test(
        &app,
        &participant,
        CanReadRestrictedDataspace {
            dataspace: DataSpaceId::new(u64::MAX - 1),
        }
        .into(),
    );
    let router = private_root_gate_router(&app);
    let forged = HeaderValue::from_static("forged-private-root-admission");

    // A route that the gate does not open stays closed whatever marker the client sends.
    let mut headers = HeaderMap::new();
    headers.insert(HEADER_PRIVATE_ROOT_ADMISSION, forged.clone());
    let response = private_root_gate_call(
        &router,
        route_catalog::contracts_and_verification_keys::CONTRACTS_STATE_GET,
        Method::GET,
        b"",
        headers.clone(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    // Handlers never trust a marker the gate did not set.
    assert!(validate_api_token(&app, &headers).is_err());

    // An admitted participant's forged marker is replaced by the gate's own.
    let descriptor = route_catalog::contracts_and_verification_keys::CONTRACTS_STATE_GET;
    let uri: axum::http::Uri = descriptor.path().parse().unwrap();
    let mut headers = signed_network_app_headers(
        app.state.network_id_ref(),
        &participant,
        &key_pair,
        &Method::GET,
        &uri,
        b"",
    );
    headers.insert(HEADER_PRIVATE_ROOT_ADMISSION, forged);
    let response = private_root_gate_call(&router, descriptor, Method::GET, b"", headers).await;
    assert_eq!(response.status(), StatusCode::OK);

    // The gate's admission never becomes a token principal.
    let mut admitted = HeaderMap::new();
    admitted.insert(
        HEADER_PRIVATE_ROOT_ADMISSION,
        private_root_admission_marker().expect("test randomness").clone(),
    );
    assert_eq!(
        validate_api_token(&app, &admitted).unwrap(),
        ApiTokenEvaluation::PrivateRootAdmitted
    );
    assert!(app.authenticated_api_token_principal(&admitted).is_none());
}

#[tokio::test]
async fn global_root_keeps_its_listener_token_for_signed_requests() {
    let key_pair = checked_torii_test_ed25519_keypair(0x53, "global-root signer key");
    let account = AccountId::new(key_pair.public_key().clone());
    let app = private_root_gate_app(world_with_account(&account), false);
    let network = *app.state.network_id_ref();
    let router = private_root_gate_router(&app);
    let descriptor = route_catalog::contracts_and_verification_keys::CONTRACTS_STATE_GET;
    let uri: axum::http::Uri = descriptor.path().parse().unwrap();
    let headers = signed_network_app_headers(&network, &account, &key_pair, &Method::GET, &uri, b"");
    let response = private_root_gate_call(&router, descriptor, Method::GET, b"", headers).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}
