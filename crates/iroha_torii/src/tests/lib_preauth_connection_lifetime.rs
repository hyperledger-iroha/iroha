use std::{collections::HashSet, convert::Infallible, sync::Arc};

use axum::{
    Router,
    body::{Body, Bytes},
    extract::Extension,
    http::{Request, StatusCode, header},
    response::Response,
    routing::{get, post},
};
use futures::StreamExt as _;
use http_body_util::BodyExt as _;
use iroha_crypto::Algorithm;
use tokio::sync::{Semaphore, mpsc};
use tower::ServiceExt as _;

use super::*;

fn app_with_scheme_cap(scheme: &str) -> SharedAppState {
    let mut app = crate::mk_app_state_for_tests();
    Arc::get_mut(&mut app)
        .expect("test app state must be uniquely owned")
        .preauth_gate = Arc::new(limits::PreAuthGate::new(limits::PreAuthConfig {
        max_total: None,
        max_per_ip: None,
        rate_per_ip: None,
        burst_per_ip: None,
        ban_duration: None,
        allow_nets: Vec::new(),
        scheme_limits: vec![limits::SchemeLimit {
            name: scheme.to_owned(),
            max_connections: 1,
        }],
    }));
    app
}

fn app_with_per_ip_cap() -> SharedAppState {
    let mut app = crate::mk_app_state_for_tests();
    let state = Arc::get_mut(&mut app).expect("test app state must be uniquely owned");
    state.trusted_proxy_nets = Arc::new(limits::parse_cidrs(&["127.0.0.0/8".to_owned()]));
    state.preauth_gate = Arc::new(limits::PreAuthGate::new(limits::PreAuthConfig {
        max_total: None,
        max_per_ip: Some(1),
        rate_per_ip: None,
        burst_per_ip: None,
        ban_duration: None,
        allow_nets: Vec::new(),
        scheme_limits: Vec::new(),
    }));
    app
}

fn per_ip_preauth_router(app: SharedAppState) -> Router {
    Router::new()
        .route("/hold", get(|| async { StatusCode::OK }))
        .layer(axum::middleware::from_fn_with_state(
            Arc::clone(&app),
            enforce_preauth,
        ))
        .layer(axum::middleware::from_fn_with_state(
            app,
            inject_remote_addr_header,
        ))
}

fn request_with_remote(transport_ip: &str, forwarded_ip: &str) -> Request<Body> {
    use axum::extract::ConnectInfo;

    let mut request = Request::builder()
        .uri("/hold")
        .header(limits::FORWARDED_FOR_HEADER, forwarded_ip)
        .body(Body::empty())
        .expect("request");
    request
        .extensions_mut()
        .insert(ConnectInfo(std::net::SocketAddr::new(
            transport_ip.parse().expect("transport IP"),
            12_345,
        )));
    request
}

#[tokio::test]
async fn preauth_uses_distinct_client_buckets_behind_trusted_proxy() {
    let router = per_ip_preauth_router(app_with_per_ip_cap());

    let first = router
        .clone()
        .oneshot(request_with_remote("127.0.0.1", "203.0.113.10"))
        .await
        .expect("first proxied response");
    assert_eq!(first.status(), StatusCode::OK);

    let second = router
        .clone()
        .oneshot(request_with_remote("127.0.0.1", "203.0.113.11"))
        .await
        .expect("second proxied response");
    assert_eq!(
        second.status(),
        StatusCode::OK,
        "distinct trusted-proxy clients must not share the loopback bucket"
    );

    let same_client = router
        .oneshot(request_with_remote("127.0.0.1", "203.0.113.10"))
        .await
        .expect("same-client response");
    assert_eq!(same_client.status(), StatusCode::TOO_MANY_REQUESTS);

    drop((first, second, same_client));
}

#[tokio::test]
async fn preauth_rejects_untrusted_forwarded_ip_spoofing() {
    let router = per_ip_preauth_router(app_with_per_ip_cap());

    let first = router
        .clone()
        .oneshot(request_with_remote("198.51.100.10", "203.0.113.10"))
        .await
        .expect("first untrusted response");
    assert_eq!(first.status(), StatusCode::OK);

    let spoofed = router
        .oneshot(request_with_remote("198.51.100.10", "203.0.113.11"))
        .await
        .expect("spoofed response");
    assert_eq!(
        spoofed.status(),
        StatusCode::TOO_MANY_REQUESTS,
        "an untrusted peer must not evade its bucket by changing the forwarded IP"
    );

    drop((first, spoofed));
}

const TEST_ONBOARDING_TOKEN: &str = "torii-hbl-onboarding-test-token-32-bytes";
const TEST_SECOND_HBL_ONBOARDING_TOKEN: &str = "torii-second-hbl-onboarding-token-32-bytes";
const TEST_UBL_ONBOARDING_TOKEN: &str = "torii-ubl-onboarding-test-token-32-bytes";

fn app_with_onboarding_auth(require_global_token: bool) -> SharedAppState {
    let mut app = crate::mk_app_state_for_tests();
    let state = Arc::get_mut(&mut app).expect("test app state must be uniquely owned");
    state.require_api_token = require_global_token;
    state.api_tokens_set = if require_global_token {
        Arc::new(HashSet::from(["valid-global-token".to_owned()]))
    } else {
        Arc::new(HashSet::new())
    };
    let key_pair = KeyPair::try_from_seed(vec![0xA5; 32], Algorithm::Ed25519)
        .expect("deterministic onboarding test key");
    state.account_onboarding = Some(AccountOnboardingSigner {
        authority: AccountId::new(key_pair.public_key().clone()),
        private_key: ExposedPrivateKey(key_pair.private_key().clone()),
        api_token_hashes_by_domain: BTreeMap::from([
            (
                DomainId::try_new("hbl", "sbp").expect("HBL domain"),
                vec![
                    *blake3::hash(TEST_ONBOARDING_TOKEN.as_bytes()).as_bytes(),
                    *blake3::hash(TEST_SECOND_HBL_ONBOARDING_TOKEN.as_bytes()).as_bytes(),
                ],
            ),
            (
                DomainId::try_new("ubl", "sbp").expect("UBL domain"),
                vec![*blake3::hash(TEST_UBL_ONBOARDING_TOKEN.as_bytes()).as_bytes()],
            ),
        ]),
        api_token_hashes_by_dataspace: BTreeMap::new(),
        allowed_permissions: BTreeSet::new(),
        fee_sponsor_program_id: None,
        alias_lease_term_years: 1,
        owner_auto_renew: None,
    });
    app
}

#[derive(Clone, Debug, crate::json_macros::JsonDeserialize)]
struct OnboardingAuthBoundaryBody {
    value: u32,
}

async fn onboarding_auth_boundary_handler(
    axum::extract::Extension(_authenticated_domain): axum::extract::Extension<
        AuthenticatedOnboardingDomain,
    >,
    headers: HeaderMap,
    CanonicalJsonOnly(body): CanonicalJsonOnly<OnboardingAuthBoundaryBody>,
) -> StatusCode {
    if headers.contains_key(HEADER_ONBOARDING_API_TOKEN) || body.value != 7 {
        StatusCode::INTERNAL_SERVER_ERROR
    } else {
        StatusCode::OK
    }
}

fn onboarding_auth_boundary_router(app: SharedAppState) -> Router {
    Router::new()
        .route(
            route_catalog::application_api::ACCOUNTS_ONBOARD_PLAN_POST.path(),
            post(onboarding_auth_boundary_handler),
        )
        .route(
            route_catalog::application_api::ACCOUNTS_ONBOARD_POST.path(),
            post(onboarding_auth_boundary_handler),
        )
        .layer(axum::middleware::from_fn(capture_response_format))
        .layer(axum::middleware::from_fn(coalesce_accept_headers))
        .layer(axum::middleware::from_fn_with_state(
            Arc::clone(&app),
            enforce_onboarding_api_token,
        ))
        .layer(axum::middleware::from_fn_with_state(
            Arc::clone(&app),
            enforce_api_token,
        ))
        .layer(axum::middleware::from_fn_with_state(app, enforce_preauth))
        .layer(axum::middleware::from_fn(enforce_typed_error_contract))
}

fn onboarding_auth_boundary_request(
    descriptor: iroha_torii_shared::route_catalog::RouteDescriptor,
    global_tokens: &[&str],
    onboarding_tokens: &[&str],
    accept: &str,
    content_types: &[&str],
    body: &'static str,
) -> Request<Body> {
    let mut builder = Request::builder()
        .method(axum::http::Method::POST)
        .uri(descriptor.path())
        .header(header::ACCEPT, accept);
    for value in global_tokens {
        builder = builder.header(HEADER_API_TOKEN, *value);
    }
    for value in onboarding_tokens {
        builder = builder.header(HEADER_ONBOARDING_API_TOKEN, *value);
    }
    for value in content_types {
        builder = builder.header(header::CONTENT_TYPE, *value);
    }
    let mut request = builder.body(Body::from(body)).expect("onboarding request");
    request
        .extensions_mut()
        .insert(MatchedRouteMetadata::from_descriptor(descriptor));
    request
}

async fn typed_error_code(response: Response) -> String {
    let body = response
        .into_body()
        .collect()
        .await
        .expect("collect typed error response")
        .to_bytes();
    let envelope: ErrorEnvelope =
        norito::json::from_slice(&body).expect("decode typed error response");
    envelope.code().to_owned()
}

async fn assert_typed_response(
    router: &Router,
    request: Request<Body>,
    status: StatusCode,
    code: Option<&str>,
    context: &str,
) -> HeaderMap {
    let response = router.clone().oneshot(request).await.expect(context);
    assert_eq!(response.status(), status);
    let headers = response.headers().clone();
    if let Some(code) = code {
        assert_eq!(typed_error_code(response).await, code);
    }
    headers
}

#[derive(Clone, Copy)]
enum OnboardingAuthCase {
    MissingGlobal,
    MissingOnboarding,
    Unknown,
    Duplicate,
    InvalidAccept,
    Norito,
    DuplicateContentType,
    AcceptedHbl,
    AcceptedUbl,
}

impl OnboardingAuthCase {
    fn label(self) -> &'static str {
        match self {
            Self::MissingGlobal => "missing global token response",
            Self::MissingOnboarding => "missing onboarding token response",
            Self::Unknown => "unknown onboarding token response",
            Self::Duplicate => "duplicate onboarding token response",
            Self::InvalidAccept => "invalid Accept response",
            Self::Norito => "Norito media response",
            Self::DuplicateContentType => "duplicate Content-Type response",
            Self::AcceptedHbl => "accepted onboarding boundary response",
            Self::AcceptedUbl => "accepted UBL onboarding boundary response",
        }
    }
}

async fn assert_onboarding_auth_case(
    router: &Router,
    descriptor: iroha_torii_shared::route_catalog::RouteDescriptor,
    case: OnboardingAuthCase,
) {
    let (global, onboarding) = match case {
        OnboardingAuthCase::MissingGlobal => (&[][..], &[][..]),
        OnboardingAuthCase::MissingOnboarding => (&["valid-global-token"][..], &[][..]),
        OnboardingAuthCase::Unknown => (
            &["valid-global-token"][..],
            &["unknown-onboarding-token-that-is-long-enough"][..],
        ),
        OnboardingAuthCase::Duplicate => (
            &["valid-global-token"][..],
            &[TEST_ONBOARDING_TOKEN, TEST_ONBOARDING_TOKEN][..],
        ),
        OnboardingAuthCase::AcceptedUbl => (
            &["valid-global-token"][..],
            &[TEST_UBL_ONBOARDING_TOKEN][..],
        ),
        _ => (&["valid-global-token"][..], &[TEST_ONBOARDING_TOKEN][..]),
    };
    let (accept, content_types, body) = match case {
        OnboardingAuthCase::MissingGlobal
        | OnboardingAuthCase::MissingOnboarding
        | OnboardingAuthCase::Duplicate
        | OnboardingAuthCase::InvalidAccept => (
            "application/json;q=2",
            &["application/json; charset==utf-8"][..],
            "not-json",
        ),
        OnboardingAuthCase::Unknown
        | OnboardingAuthCase::AcceptedHbl
        | OnboardingAuthCase::AcceptedUbl => (
            "application/json",
            &["application/json"][..],
            r#"{"value":7}"#,
        ),
        OnboardingAuthCase::Norito => (
            "application/json",
            &["application/x-norito"][..],
            "not-json",
        ),
        OnboardingAuthCase::DuplicateContentType => (
            "application/json",
            &["application/json", "application/json"][..],
            "not-json",
        ),
    };
    let (status, code, challenge) = match case {
        OnboardingAuthCase::MissingGlobal => (
            StatusCode::UNAUTHORIZED,
            Some("api_token_required"),
            Some("IrohaApiToken realm=\"torii\""),
        ),
        OnboardingAuthCase::MissingOnboarding => (
            StatusCode::UNAUTHORIZED,
            Some("onboarding_auth_required"),
            Some("IrohaOnboardingToken"),
        ),
        OnboardingAuthCase::Unknown | OnboardingAuthCase::Duplicate => (
            StatusCode::UNAUTHORIZED,
            Some("onboarding_auth_required"),
            None,
        ),
        OnboardingAuthCase::InvalidAccept => (
            StatusCode::NOT_ACCEPTABLE,
            Some("response_not_acceptable"),
            None,
        ),
        OnboardingAuthCase::Norito => (
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            Some("request_content_type_unsupported"),
            None,
        ),
        OnboardingAuthCase::DuplicateContentType => (
            StatusCode::BAD_REQUEST,
            Some("request_content_type_invalid"),
            None,
        ),
        OnboardingAuthCase::AcceptedHbl | OnboardingAuthCase::AcceptedUbl => {
            (StatusCode::OK, None, None)
        }
    };
    let headers = assert_typed_response(
        router,
        onboarding_auth_boundary_request(
            descriptor,
            global,
            onboarding,
            accept,
            content_types,
            body,
        ),
        status,
        code,
        case.label(),
    )
    .await;
    if let Some(challenge) = challenge {
        assert_eq!(
            headers.get(header::WWW_AUTHENTICATE),
            Some(&HeaderValue::from_static(challenge))
        );
    }
}

#[tokio::test]
async fn onboarding_authentication_precedes_media_and_body() {
    let router = onboarding_auth_boundary_router(app_with_onboarding_auth(true));
    for descriptor in [
        route_catalog::application_api::ACCOUNTS_ONBOARD_PLAN_POST,
        route_catalog::application_api::ACCOUNTS_ONBOARD_POST,
    ] {
        for case in [
            OnboardingAuthCase::MissingGlobal,
            OnboardingAuthCase::MissingOnboarding,
            OnboardingAuthCase::Unknown,
            OnboardingAuthCase::Duplicate,
            OnboardingAuthCase::InvalidAccept,
            OnboardingAuthCase::Norito,
            OnboardingAuthCase::DuplicateContentType,
            OnboardingAuthCase::AcceptedHbl,
            OnboardingAuthCase::AcceptedUbl,
        ] {
            assert_onboarding_auth_case(&router, descriptor, case).await;
        }
    }
}

#[test]
fn onboarding_alias_token_maps_each_credential_to_its_exact_domain() {
    let app = app_with_onboarding_auth(false);
    for (token, expected_domain) in [
        (
            TEST_ONBOARDING_TOKEN,
            DomainId::try_new("hbl", "sbp").expect("HBL domain"),
        ),
        (
            TEST_SECOND_HBL_ONBOARDING_TOKEN,
            DomainId::try_new("hbl", "sbp").expect("HBL domain"),
        ),
        (
            TEST_UBL_ONBOARDING_TOKEN,
            DomainId::try_new("ubl", "sbp").expect("UBL domain"),
        ),
    ] {
        let mut headers = HeaderMap::new();
        headers.insert(
            HEADER_ONBOARDING_API_TOKEN,
            HeaderValue::from_str(token).expect("test onboarding token header"),
        );

        let authenticated = authenticate_onboarding_api_token(&app, &headers)
            .expect("configured onboarding credential must authenticate");
        assert_eq!(
            authenticated,
            AuthenticatedOnboardingScope::Domain(expected_domain)
        );
    }
}

fn request(path: &str, websocket: bool) -> Request<Body> {
    let mut builder = Request::builder().uri(path);
    if websocket {
        builder = builder.header(header::UPGRADE, "websocket");
    }
    builder.body(Body::empty()).expect("request")
}

#[tokio::test]
async fn partially_consumed_sse_body_holds_http_capacity_until_drop() {
    let app = app_with_scheme_cap("http");
    let router = Router::new()
        .route(
            "/stream",
            get(|| async {
                let stream = futures::stream::once(async {
                    Ok::<Bytes, Infallible>(Bytes::from_static(b": heartbeat\n\n"))
                })
                .chain(futures::stream::pending());
                Response::builder()
                    .header(header::CONTENT_TYPE, "text/event-stream")
                    .body(Body::from_stream(stream))
                    .expect("SSE response")
            }),
        )
        .layer(axum::middleware::from_fn_with_state(
            Arc::clone(&app),
            enforce_preauth,
        ));

    let first = router
        .clone()
        .oneshot(request("/stream", false))
        .await
        .expect("first response");
    assert_eq!(first.status(), StatusCode::OK);
    let mut first_body = first.into_body();
    let first_frame = first_body
        .frame()
        .await
        .expect("heartbeat frame")
        .expect("valid heartbeat frame");
    assert_eq!(
        first_frame.into_data().expect("data frame"),
        Bytes::from_static(b": heartbeat\n\n")
    );

    let rejected = router
        .clone()
        .oneshot(request("/stream", false))
        .await
        .expect("capacity response");
    assert_eq!(rejected.status(), StatusCode::TOO_MANY_REQUESTS);

    drop(first_body);
    let admitted_again = router
        .oneshot(request("/stream", false))
        .await
        .expect("response after stream drop");
    assert_eq!(admitted_again.status(), StatusCode::OK);
}

#[tokio::test]
async fn websocket_handoff_holds_ws_capacity_for_task_lifetime() {
    let app = app_with_scheme_cap("ws");
    let release = Arc::new(Semaphore::new(0));
    let (started_tx, mut started_rx) = mpsc::unbounded_channel();
    let (released_tx, mut released_rx) = mpsc::unbounded_channel();
    let router = Router::new()
        .route(
            "/ws",
            get({
                let release = Arc::clone(&release);
                move |handoff: Option<Extension<PreAuthGuardHandoff>>| {
                    let release = Arc::clone(&release);
                    let started_tx = started_tx.clone();
                    let released_tx = released_tx.clone();
                    async move {
                        let guard = take_preauth_upgrade_guard(handoff)
                            .expect("production middleware supplies upgrade guard");
                        tokio::spawn(async move {
                            {
                                let _guard = guard;
                                started_tx.send(()).expect("test receiver remains alive");
                                let permit = release.acquire().await.expect("semaphore open");
                                permit.forget();
                            }
                            released_tx.send(()).expect("test receiver remains alive");
                        });
                        StatusCode::SWITCHING_PROTOCOLS
                    }
                }
            }),
        )
        .layer(axum::middleware::from_fn_with_state(
            Arc::clone(&app),
            enforce_preauth,
        ));

    let first = router
        .clone()
        .oneshot(request("/ws", true))
        .await
        .expect("first upgrade response");
    assert_eq!(first.status(), StatusCode::SWITCHING_PROTOCOLS);
    started_rx.recv().await.expect("upgrade task started");

    let rejected = router
        .clone()
        .oneshot(request("/ws", true))
        .await
        .expect("capacity response");
    assert_eq!(rejected.status(), StatusCode::TOO_MANY_REQUESTS);

    release.add_permits(1);
    released_rx.recv().await.expect("first guard released");
    let admitted_again = router
        .oneshot(request("/ws", true))
        .await
        .expect("upgrade after task exit");
    assert_eq!(admitted_again.status(), StatusCode::SWITCHING_PROTOCOLS);
    started_rx
        .recv()
        .await
        .expect("second upgrade task started");
    release.add_permits(1);
    released_rx.recv().await.expect("second guard released");
}

#[tokio::test]
async fn aborted_upgrade_task_releases_handoff_capacity() {
    let app = app_with_scheme_cap("ws");
    let guard = app
        .acquire_preauth(None, ConnScheme::Ws)
        .await
        .expect("upgrade guard");
    let handoff = PreAuthGuardHandoff::new(guard);
    let upgrade_guard = handoff.take().expect("first handoff owner");
    assert!(handoff.take().is_none(), "handoff must be single-owner");
    let task = tokio::spawn(async move {
        let _upgrade_guard = upgrade_guard;
        futures::future::pending::<()>().await;
    });

    assert_eq!(
        app.preauth_gate
            .acquire(None, Some("ws"))
            .await
            .unwrap_err(),
        limits::RejectReason::SchemeCap
    );
    task.abort();
    assert!(
        task.await
            .expect_err("task must be cancelled")
            .is_cancelled(),
        "aborting an upgrade task must run guard destructors"
    );
    app.preauth_gate
        .acquire(None, Some("ws"))
        .await
        .expect("cancelled upgrade released capacity");
}

#[tokio::test]
async fn guarded_response_preserves_data_and_trailer_frames() {
    let app = app_with_scheme_cap("http");
    let guard = app
        .acquire_preauth(None, ConnScheme::Http)
        .await
        .expect("guard");
    let mut trailers = HeaderMap::new();
    trailers.insert("x-test-trailer", HeaderValue::from_static("present"));
    let frames = futures::stream::iter([
        Ok::<_, Infallible>(hyper::body::Frame::data(Bytes::from_static(b"payload"))),
        Ok(hyper::body::Frame::trailers(trailers)),
    ]);
    let response = Response::new(Body::new(http_body_util::StreamBody::new(frames)));
    let response = hold_preauth_guard_in_response_body(response, guard);

    assert_eq!(
        app.preauth_gate
            .acquire(None, Some("http"))
            .await
            .unwrap_err(),
        limits::RejectReason::SchemeCap
    );
    let collected = response
        .into_body()
        .collect()
        .await
        .expect("guarded body remains valid");
    assert_eq!(
        collected
            .trailers()
            .and_then(|headers| headers.get("x-test-trailer"))
            .and_then(|value| value.to_str().ok()),
        Some("present")
    );
    assert_eq!(collected.to_bytes(), Bytes::from_static(b"payload"));
    app.preauth_gate
        .acquire(None, Some("http"))
        .await
        .expect("guard released at body EOF");
}

#[tokio::test]
async fn preauth_capacity_is_enforced_before_api_token_authentication() {
    let mut app = app_with_scheme_cap("http");
    let state = Arc::get_mut(&mut app).expect("test app state must be uniquely owned");
    state.require_api_token = true;
    state.api_tokens_set = Arc::new(HashSet::from(["valid-token".to_owned()]));
    let occupying_guard = app
        .acquire_preauth(None, ConnScheme::Http)
        .await
        .expect("occupying guard");
    let router = Router::new()
        .route("/protected", get(|| async { StatusCode::OK }))
        .layer(axum::middleware::from_fn_with_state(
            Arc::clone(&app),
            enforce_api_token,
        ))
        .layer(axum::middleware::from_fn_with_state(
            Arc::clone(&app),
            enforce_preauth,
        ));

    let capacity_response = router
        .clone()
        .oneshot(request("/protected", false))
        .await
        .expect("capacity response");
    assert_eq!(capacity_response.status(), StatusCode::TOO_MANY_REQUESTS);

    drop(occupying_guard);
    let authentication_response = router
        .oneshot(request("/protected", false))
        .await
        .expect("authentication response");
    assert_eq!(authentication_response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn missing_required_api_token_configuration_fails_closed_across_router() {
    let mut app = app_with_scheme_cap("http");
    let state = Arc::get_mut(&mut app).expect("test app state must be uniquely owned");
    state.require_api_token = true;
    state.api_tokens_set = Arc::new(HashSet::new());
    let router = Router::new()
        .route("/protected", get(|| async { StatusCode::OK }))
        .route("/also-protected", post(|| async { StatusCode::OK }))
        .layer(axum::middleware::from_fn_with_state(
            Arc::clone(&app),
            enforce_api_token,
        ))
        .layer(axum::middleware::from_fn(enforce_typed_error_contract));

    for (method, path) in [
        (axum::http::Method::GET, "/protected"),
        (axum::http::Method::POST, "/also-protected"),
        (axum::http::Method::GET, "/not-mounted"),
    ] {
        let response = router
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(path)
                    .header(header::ACCEPT, "application/json")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("authentication response");

        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(
            response.headers().get(header::RETRY_AFTER),
            Some(&HeaderValue::from_static("1"))
        );
        let body = response
            .into_body()
            .collect()
            .await
            .expect("collect authentication response")
            .to_bytes();
        let envelope: ErrorEnvelope =
            norito::json::from_slice(&body).expect("decode authentication response");
        assert_eq!(envelope.code(), "api_token_unavailable");
        assert_eq!(
            envelope
                .details
                .as_ref()
                .and_then(|details| details.retry_after_seconds),
            Some(1)
        );
    }
}

#[tokio::test]
async fn duplicate_api_token_headers_fail_closed() {
    let mut app = app_with_scheme_cap("http");
    let state = Arc::get_mut(&mut app).expect("test app state must be uniquely owned");
    state.require_api_token = true;
    state.api_tokens_set = Arc::new(HashSet::from(["valid-token".to_owned()]));
    let router = Router::new()
        .route("/protected", get(|| async { StatusCode::OK }))
        .layer(axum::middleware::from_fn_with_state(
            Arc::clone(&app),
            enforce_api_token,
        ));

    let mut duplicate = request("/protected", false);
    duplicate
        .headers_mut()
        .append(HEADER_API_TOKEN, HeaderValue::from_static("valid-token"));
    duplicate
        .headers_mut()
        .append(HEADER_API_TOKEN, HeaderValue::from_static("valid-token"));
    let response = router
        .clone()
        .oneshot(duplicate)
        .await
        .expect("duplicate-token response");
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert!(response.headers().contains_key(header::WWW_AUTHENTICATE));

    let mut single = request("/protected", false);
    single
        .headers_mut()
        .insert(HEADER_API_TOKEN, HeaderValue::from_static("valid-token"));
    let response = router.oneshot(single).await.expect("single-token response");
    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn offline_command_authentication_precedes_media_and_idempotency_validation() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let mut app = app_with_scheme_cap("http");
    let state = Arc::get_mut(&mut app).expect("test app state must be uniquely owned");
    state.require_api_token = true;
    state.api_tokens_set = Arc::new(HashSet::from(["valid-token".to_owned()]));

    let handler_calls = Arc::new(AtomicUsize::new(0));
    let router = Router::new()
        .route(
            route_catalog::offline::TOP_UP.path(),
            axum::routing::post({
                let handler_calls = Arc::clone(&handler_calls);
                move || {
                    let handler_calls = Arc::clone(&handler_calls);
                    async move {
                        handler_calls.fetch_add(1, Ordering::SeqCst);
                        StatusCode::OK
                    }
                }
            }),
        )
        .layer(axum::middleware::from_fn_with_state(
            Arc::clone(&app),
            enforce_offline_command_prebody_admission,
        ))
        .layer(axum::middleware::from_fn(capture_response_format))
        .layer(axum::middleware::from_fn(coalesce_accept_headers))
        .layer(axum::middleware::from_fn_with_state(
            Arc::clone(&app),
            enforce_api_token,
        ))
        .layer(axum::middleware::from_fn_with_state(
            Arc::clone(&app),
            enforce_preauth,
        ))
        .layer(axum::middleware::from_fn(enforce_typed_error_contract));

    let offline_request = |token_count: usize, content_type: &'static str, accept: &'static str| {
        let mut request = Request::builder()
            .method(axum::http::Method::POST)
            .uri(route_catalog::offline::TOP_UP.path())
            .header(header::ACCEPT, accept)
            .header(header::CONTENT_TYPE, content_type)
            .body(Body::from("{malformed-json"))
            .expect("offline command request");
        request
            .extensions_mut()
            .insert(MatchedRouteMetadata::from_descriptor(
                route_catalog::offline::TOP_UP,
            ));
        for _ in 0..token_count {
            request
                .headers_mut()
                .append(HEADER_API_TOKEN, HeaderValue::from_static("valid-token"));
        }
        request
    };

    let occupying_guard = app
        .acquire_preauth(None, ConnScheme::Http)
        .await
        .expect("occupy the HTTP pre-auth slot");
    assert_typed_response(
        &router,
        offline_request(
            0,
            "application/json; charset==utf-8",
            "application/json;q=2",
        ),
        StatusCode::TOO_MANY_REQUESTS,
        Some("preauth_scheme_capacity"),
        "pre-auth capacity response",
    )
    .await;
    drop(occupying_guard);

    let headers = assert_typed_response(
        &router,
        offline_request(
            0,
            "application/json; charset==utf-8",
            "application/json;q=2",
        ),
        StatusCode::UNAUTHORIZED,
        Some("api_token_required"),
        "missing-token response",
    )
    .await;
    assert!(headers.contains_key(header::WWW_AUTHENTICATE));

    let mut missing_with_duplicate_content_type =
        offline_request(0, "application/json", "application/json");
    missing_with_duplicate_content_type.headers_mut().append(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/x-norito"),
    );
    assert_typed_response(
        &router,
        missing_with_duplicate_content_type,
        StatusCode::UNAUTHORIZED,
        Some("api_token_required"),
        "missing-token duplicate-Content-Type response",
    )
    .await;

    let headers = assert_typed_response(
        &router,
        offline_request(
            2,
            "application/json; charset==utf-8",
            "application/json;q=2",
        ),
        StatusCode::UNAUTHORIZED,
        Some("api_token_required"),
        "duplicate-token response",
    )
    .await;
    assert!(headers.contains_key(header::WWW_AUTHENTICATE));

    assert_typed_response(
        &router,
        offline_request(1, "application/x-norito", "application/json;q=2"),
        StatusCode::NOT_ACCEPTABLE,
        Some("response_not_acceptable"),
        "invalid-Accept response",
    )
    .await;

    let mut non_ascii_accept = offline_request(1, "application/x-norito", "application/json");
    non_ascii_accept.headers_mut().append(
        header::ACCEPT,
        HeaderValue::from_bytes(&[0xff]).expect("opaque Accept fixture"),
    );
    assert_typed_response(
        &router,
        non_ascii_accept,
        StatusCode::NOT_ACCEPTABLE,
        Some("response_not_acceptable"),
        "non-ASCII Accept response",
    )
    .await;

    let mut duplicate_content_type = offline_request(1, "application/x-norito", "application/json");
    duplicate_content_type.headers_mut().append(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/x-norito"),
    );
    assert_typed_response(
        &router,
        duplicate_content_type,
        StatusCode::BAD_REQUEST,
        Some("request_content_type_invalid"),
        "duplicate-Content-Type response",
    )
    .await;

    let mut non_ascii_content_type = offline_request(1, "application/x-norito", "application/json");
    non_ascii_content_type.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_bytes(&[0xff]).expect("opaque Content-Type fixture"),
    );
    assert_typed_response(
        &router,
        non_ascii_content_type,
        StatusCode::BAD_REQUEST,
        Some("request_content_type_invalid"),
        "non-ASCII Content-Type response",
    )
    .await;

    assert_typed_response(
        &router,
        offline_request(1, "application/json", "application/json"),
        StatusCode::UNSUPPORTED_MEDIA_TYPE,
        Some("request_content_type_unsupported"),
        "JSON content-type response",
    )
    .await;

    assert_typed_response(
        &router,
        offline_request(1, "application/x-norito", "application/json"),
        StatusCode::BAD_REQUEST,
        Some("idempotency_key_missing"),
        "missing-idempotency-key response",
    )
    .await;
    assert_eq!(
        handler_calls.load(Ordering::SeqCst),
        0,
        "admission failures must not invoke a handler or consume its body extractor"
    );
}
