// Hosted HTTP between a client and a scripted application.
//
// The application listens on loopback behind replica slot 1 of the two-host fixture. Requests go
// through the complete middleware stack unless a test needs the peer entry point.

use super::*;

/// How the scripted application answers one request.
#[cfg(feature = "app_api")]
enum GuestReply {
    /// Write these bytes and close the connection.
    Respond(Vec<u8>),
    /// Write these bytes and keep the connection open.
    Hold(Vec<u8>),
}
#[cfg(feature = "app_api")]
impl GuestReply {
    fn ok(body: &str) -> Self {
        Self::with_headers("200 OK", "content-type: text/plain\r\n", body)
    }
    fn with_headers(status: &str, headers: &str, body: &str) -> Self {
        Self::Respond(
            format!(
                "HTTP/1.1 {status}\r\n{headers}content-length: {}\r\n\r\n{body}",
                body.len()
            )
            .into_bytes(),
        )
    }
}
#[cfg(feature = "app_api")]
struct ScriptedGuest {
    address: SocketAddr,
    requests: Arc<Mutex<Vec<String>>>,
    task: tokio::task::JoinHandle<()>,
}
#[cfg(feature = "app_api")]
impl ScriptedGuest {
    /// Answer each request with `reply`, which receives the request as text.
    async fn start(reply: impl Fn(&str) -> GuestReply + Send + Sync + 'static) -> Self {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind guest");
        let address = listener.local_addr().expect("guest address");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let (captured, reply) = (Arc::clone(&requests), Arc::new(reply));
        let task = tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let (captured, reply) = (Arc::clone(&captured), Arc::clone(&reply));
                tokio::spawn(async move {
                    let mut request = Vec::new();
                    let mut buffer = [0_u8; 4_096];
                    while !guest_request_is_complete(&request) {
                        match socket.read(&mut buffer).await {
                            Ok(0) | Err(_) => return,
                            Ok(read) => request.extend_from_slice(&buffer[..read]),
                        }
                    }
                    let request = String::from_utf8(request).expect("text request");
                    captured.lock().expect("captures").push(request.clone());
                    match reply(&request) {
                        GuestReply::Respond(bytes) => {
                            let _ = socket.write_all(&bytes).await;
                            let _ = socket.shutdown().await;
                        }
                        GuestReply::Hold(bytes) => {
                            let _ = socket.write_all(&bytes).await;
                            // Torii closes the connection when it gives up on the response.
                            while socket.read(&mut buffer).await.is_ok_and(|read| read > 0) {}
                        }
                    }
                });
            }
        });
        Self {
            address,
            requests,
            task,
        }
    }
    /// Requests received so far, with lowercase headers and the body unchanged.
    fn requests(&self) -> Vec<String> {
        self.requests
            .lock()
            .expect("captures")
            .iter()
            .map(|request| {
                let (head, body) = request.split_once("\r\n\r\n").expect("complete request");
                let (line, headers) = head.split_once("\r\n").expect("request line");
                format!("{line}\r\n{}\r\n\r\n{body}", headers.to_ascii_lowercase())
            })
            .collect()
    }
}
#[cfg(feature = "app_api")]
impl Drop for ScriptedGuest {
    fn drop(&mut self) {
        self.task.abort();
    }
}
#[cfg(feature = "app_api")]
fn guest_request_is_complete(request: &[u8]) -> bool {
    let Some(head) = request.windows(4).position(|window| window == b"\r\n\r\n") else {
        return false;
    };
    let length = String::from_utf8_lossy(&request[..head])
        .to_ascii_lowercase()
        .lines()
        .find_map(|line| line.strip_prefix("content-length: ")?.parse::<usize>().ok())
        .unwrap_or(0);
    request.len() >= head + 4 + length
}
/// Local runtime whose replicas disappear from the snapshot when `withdrawn` is set.
#[cfg(feature = "app_api")]
struct WithdrawableRuntime {
    serving: TestLocalReadRuntime,
    withdrawn: Arc<std::sync::atomic::AtomicBool>,
}
#[cfg(feature = "app_api")]
impl iroha_core::soracloud_runtime::SoracloudRuntimeReadHandle for WithdrawableRuntime {
    fn snapshot(&self) -> Arc<iroha_core::soracloud_runtime::SoracloudRuntimeSnapshot> {
        let mut snapshot = Arc::unwrap_or_clone(self.serving.snapshot());
        if self.withdrawn.load(Ordering::SeqCst) {
            snapshot.services.clear();
        }
        Arc::new(snapshot)
    }
    fn state_dir(&self) -> PathBuf {
        self.serving.state_dir()
    }
    fn local_peer_id(&self) -> Option<String> {
        self.serving.local_peer_id()
    }
}
#[cfg(feature = "app_api")]
impl iroha_core::soracloud_runtime::SoracloudRuntime for WithdrawableRuntime {
    fn execute_local_read(
        &self,
        request: SoracloudLocalReadRequest,
    ) -> Result<
        iroha_core::soracloud_runtime::SoracloudLocalReadResponse,
        iroha_core::soracloud_runtime::SoracloudRuntimeExecutionError,
    > {
        self.serving.execute_local_read(request)
    }
    fn execute_ordered_mailbox(
        &self,
        request: iroha_core::soracloud_runtime::SoracloudOrderedMailboxExecutionRequest,
    ) -> Result<
        iroha_core::soracloud_runtime::SoracloudOrderedMailboxExecutionResult,
        iroha_core::soracloud_runtime::SoracloudRuntimeExecutionError,
    > {
        self.serving.execute_ordered_mailbox(request)
    }
    fn execute_apartment(
        &self,
        request: iroha_core::soracloud_runtime::SoracloudApartmentExecutionRequest,
    ) -> Result<
        iroha_core::soracloud_runtime::SoracloudApartmentExecutionResult,
        iroha_core::soracloud_runtime::SoracloudRuntimeExecutionError,
    > {
        self.serving.execute_apartment(request)
    }
}
/// The two-host fixture with a scripted application behind its local replica, slot 1.
#[cfg(feature = "app_api")]
struct HostedApplication {
    app: SharedAppState,
    guest: ScriptedGuest,
    withdrawn: Arc<std::sync::atomic::AtomicBool>,
    _temp: tempfile::TempDir,
}
#[cfg(feature = "app_api")]
impl HostedApplication {
    async fn start(reply: impl Fn(&str) -> GuestReply + Send + Sync + 'static) -> Self {
        Self::start_withdrawing(false, reply).await
    }
    /// Start the application. With `withdraw_on_request`, its replica leaves the local runtime
    /// at the moment the application has the request.
    async fn start_withdrawing(
        withdraw_on_request: bool,
        reply: impl Fn(&str) -> GuestReply + Send + Sync + 'static,
    ) -> Self {
        let withdrawn = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let withdraw = Arc::clone(&withdrawn);
        let guest = ScriptedGuest::start(move |request| {
            if withdraw_on_request {
                withdraw.store(true, Ordering::SeqCst);
            }
            reply(request)
        })
        .await;
        let temp = tempfile::tempdir().expect("runtime directory");
        let mut app = hosted_http_two_healthy_hosts(&temp);
        let mut snapshot =
            Arc::unwrap_or_clone(app.soracloud_runtime.as_ref().expect("runtime").snapshot());
        snapshot
            .services
            .get_mut("web_portal")
            .and_then(|versions| versions.get_mut("2026.02.0"))
            .expect("current plan")
            .local_replicas[0]
            .listen_base_url = Some(format!("http://{}", guest.address));
        Arc::get_mut(&mut app)
            .expect("unique app")
            .soracloud_runtime = Some(Arc::new(WithdrawableRuntime {
            serving: TestLocalReadRuntime::snapshot_only(snapshot),
            withdrawn: Arc::clone(&withdrawn),
        }));
        Self {
            app,
            guest,
            withdrawn,
            _temp: temp,
        }
    }
    fn configure(&mut self, change: impl FnOnce(&mut AppState)) {
        change(Arc::get_mut(&mut self.app).expect("unique app"));
    }
    /// Mount the application behind every layer that a client's request crosses.
    fn router(&self) -> HostedGateway {
        self.router_with(|_| {})
    }
    fn router_with(
        &self,
        configure: impl FnOnce(&mut iroha_config::parameters::actual::Root),
    ) -> HostedGateway {
        HostedGateway::new(&self.app, configure)
    }
}
#[cfg(feature = "app_api")]
struct HostedGateway {
    router: axum::Router,
    _kiso: iroha_futures::supervisor::Child,
    _data_dir: tempfile::TempDir,
}
#[cfg(feature = "app_api")]
impl HostedGateway {
    fn new(
        app: &SharedAppState,
        configure: impl FnOnce(&mut iroha_config::parameters::actual::Root),
    ) -> Self {
        let (mut config, data_dir) = isolated_router_config();
        configure(&mut config);
        let (kiso, child) = KisoHandle::start(config.clone());
        let queue = Arc::new(Queue::from_config(
            iroha_config::parameters::actual::Queue::default(),
            tokio::sync::broadcast::channel(1).0,
        ));
        let (_, peers) = tokio::sync::watch::channel(HashSet::new());
        let signer = crate::test_utils::private_settlement_test_node_key();
        let torii = Torii::new_with_handle(
            ChainId::from("hosted-http-gateway-test"),
            *app.state.network_id_ref(),
            kiso,
            config.torii.clone(),
            queue,
            tokio::sync::broadcast::channel(1).0,
            LiveQueryStore::start_test(),
            Arc::clone(&app.kura),
            Arc::clone(&app.state),
            config.common.key_pair.clone(),
            OnlinePeersProvider::new(peers),
            None,
            crate::test_utils::with_private_settlement_test_signers(
                crate::ToriiRuntimeDeps::new(
                    crate::build_identity_test_fixture::build_identity(),
                    routing::MaybeTelemetry::disabled(),
                ),
                &signer,
            ),
        )
        .expect("Torii fixture");
        let cors = torii.build_cors_layer().expect("CORS policy");
        Self {
            router: torii.compose_api_router(app, cors).expect("Torii router"),
            _kiso: child,
            _data_dir: data_dir,
        }
    }
    async fn send(&self, request: axum::http::Request<Body>) -> Response {
        use tower::ServiceExt as _;
        tokio::time::timeout(
            crate::test_utils::HANG_LIMIT,
            self.router.clone().oneshot(request),
        )
        .await
        .expect("the gateway answers in time")
        .expect("infallible router")
    }
}
/// Return an affinity key that selects `slot` of the two-replica service.
#[cfg(feature = "app_api")]
fn hosted_affinity_for_slot(slot: u16) -> String {
    (0..1_000)
        .map(|index| format!("session-{index}"))
        .find(|key| super::HostedHttpAffinity::Declared(key.clone()).slot("web_portal", 2) == slot)
        .expect("a key for each slot")
}
/// Start a client request for the replica in slot 1.
#[cfg(feature = "app_api")]
fn hosted_client_request(method: &str, uri: &str) -> axum::http::request::Builder {
    axum::http::Request::builder()
        .method(method)
        .uri(uri)
        .header(axum::http::header::HOST, "portal.sora")
        .header(
            iroha_torii_shared::SORACLOUD_AFFINITY_HEADER,
            hosted_affinity_for_slot(1),
        )
        .extension(axum::extract::ConnectInfo(SocketAddr::from((
            [203, 0, 113, 5],
            4_321,
        ))))
}
#[cfg(feature = "app_api")]
fn assert_served_by_slot(response: &Response, slot: &str) {
    assert_eq!(
        torii_response_header(
            response,
            iroha_torii_shared::SORACLOUD_SERVED_REPLICA_SLOT_HEADER
        ),
        Some(slot),
        "status {}, code {:?}",
        response.status(),
        torii_response_header(response, "x-iroha-reject-code"),
    );
}

#[cfg(feature = "app_api")]
#[tokio::test]
async fn hosted_error_responses_cross_every_layer_unchanged() {
    const ANSWERS: [(&str, &str, &str); 6] = [
        (
            "400 Bad Request",
            "application/problem+json",
            "{\"title\":\"bad\"}",
        ),
        ("404 Not Found", "text/html", "<h1>no page</h1>"),
        ("406 Not Acceptable", "application/json", "{\"e\":1}"),
        (
            "422 Unprocessable Content",
            "application/json; charset=latin1",
            "{}",
        ),
        ("500 Internal Server Error", "text/plain", "guest panic"),
        ("503 Service Unavailable", "application/vnd.guest", "busy"),
    ];
    let hosted = HostedApplication::start(|request| {
        let index = request
            .split_once("/answer/")
            .and_then(|(_, rest)| rest[..1].parse::<usize>().ok())
            .expect("answer index");
        let (status, content_type, body) = ANSWERS[index];
        GuestReply::with_headers(
            status,
            &format!(
                "content-type: {content_type}\r\nretry-after: 9\r\nx-iroha-reject-code: route_unavailable\r\nconnection: x-hop\r\nx-hop: secret\r\n"
            ),
            body,
        )
    })
    .await;
    let gateway = hosted.router();
    for (index, (status, content_type, body)) in ANSWERS.into_iter().enumerate() {
        // Torii refuses this media type, and more than one Accept field, on its own routes.
        let response = gateway
            .send(
                hosted_client_request("GET", &format!("/api/v1/answer/{index}"))
                    .header("accept", "text/x-guest-only")
                    .header("accept", "image/webp")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await;
        assert_served_by_slot(&response, "1");
        assert_eq!(status[..3], *response.status().as_str());
        assert_eq!(
            torii_response_header(&response, "content-type"),
            Some(content_type)
        );
        assert_eq!(torii_response_header(&response, "retry-after"), Some("9"));
        for removed in [
            "x-iroha-reject-code",
            "x-hop",
            "connection",
            super::HOSTED_HTTP_TARGET_HEADER,
        ] {
            assert!(!response.headers().contains_key(removed), "{removed}");
        }
        assert_eq!(
            torii_body_bytes(response, "guest body").await.as_ref(),
            body.as_bytes()
        );
    }
    let requests = hosted.guest.requests();
    assert_eq!(requests.len(), ANSWERS.len());
    assert!(requests[0].contains("accept: text/x-guest-only\r\naccept: image/webp\r\n"));
}

#[cfg(feature = "app_api")]
#[tokio::test]
async fn hosted_preflights_and_trailing_slashes_belong_to_the_application() {
    let hosted = HostedApplication::start(|_| {
        GuestReply::with_headers(
            "204 No Content",
            "access-control-allow-origin: https://guest.example\r\naccess-control-allow-methods: PATCH\r\n",
            "",
        )
    })
    .await;
    let gateway = hosted.router_with(|config| {
        config.torii.cors.enabled = true;
        config.torii.cors.allowed_origins = vec!["https://operator.example".to_owned()];
        config.torii.cors.allowed_methods = vec!["GET".to_owned()];
    });
    let preflight = |uri: &str, origin: &str, method: &str| {
        hosted_client_request("OPTIONS", uri)
            .header("origin", origin)
            .header("access-control-request-method", method)
            .body(Body::empty())
            .expect("preflight")
    };
    let response = gateway
        .send(preflight(
            "/api/v1/items/",
            "https://guest.example",
            "PATCH",
        ))
        .await;
    assert_served_by_slot(&response, "1");
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    let allowed = response
        .headers()
        .get_all("access-control-allow-origin")
        .iter()
        .collect::<Vec<_>>();
    assert_eq!(allowed, ["https://guest.example"]);
    assert_eq!(
        torii_response_header(&response, "access-control-allow-methods"),
        Some("PATCH")
    );
    let requests = hosted.guest.requests();
    assert_eq!(requests.len(), 1);
    assert!(
        requests[0].starts_with("OPTIONS /v1/items/ HTTP/1.1\r\n"),
        "{}",
        requests[0]
    );
    // The operator's policy answers only for routes that opt into preflight.
    let response = gateway
        .send(preflight("/health", "https://operator.example", "GET"))
        .await;
    assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(
        torii_response_header(&response, "access-control-allow-origin"),
        None
    );
    let response = gateway
        .send(preflight(
            route_catalog::core::API_VERSION.path(),
            "https://operator.example",
            "GET",
        ))
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        torii_response_header(&response, "access-control-allow-methods"),
        Some("GET")
    );
    assert_eq!(
        torii_response_header(&response, "access-control-allow-origin"),
        Some("https://operator.example")
    );
    assert_eq!(hosted.guest.requests().len(), 1);
}

#[cfg(feature = "app_api")]
#[tokio::test]
async fn hosted_application_sees_its_client_through_headers_that_only_torii_writes() {
    let hosted = HostedApplication::start(|_| GuestReply::ok("seen")).await;
    let gateway = hosted.router();
    let response = gateway
        .send(
            hosted_client_request("GET", "/api/v1/who?x=1&name=O'Brien")
                .header("x-forwarded-for", "192.0.2.66")
                .header("x-forwarded-host", "forged.example")
                .header("x-forwarded-proto", "gopher")
                .header("forwarded", "for=192.0.2.66")
                .header("x-real-header", "kept")
                .body(Body::empty())
                .expect("request"),
        )
        .await;
    assert_served_by_slot(&response, "1");
    let requests = hosted.guest.requests();
    let request = &requests[0];
    assert!(
        request.starts_with("GET /v1/who?x=1&name=O'Brien HTTP/1.1\r\n"),
        "{request}"
    );
    for expected in [
        "x-forwarded-for: 203.0.113.5\r\n",
        "x-forwarded-host: portal.sora\r\n",
        "x-forwarded-proto: http",
        "x-real-header: kept\r\n",
    ] {
        assert_eq!(
            request.matches(expected).count(),
            1,
            "{expected}: {request}"
        );
    }
    for removed in [
        "192.0.2.66",
        "forged.example",
        "gopher",
        "\r\nforwarded:",
        iroha_torii_shared::SORACLOUD_AFFINITY_HEADER,
        limits::REMOTE_ADDR_HEADER,
    ] {
        assert!(!request.contains(removed), "{removed}: {request}");
    }
}

#[cfg(feature = "app_api")]
#[tokio::test]
async fn hosted_reads_follow_the_same_clients_writes() {
    let mut hosted = HostedApplication::start(|_| GuestReply::ok("slot 1")).await;
    let peers = hosted_http_assigned_peers(&hosted.app);
    connect_hosted_http_peers(&mut hosted.app, &peers);
    for path in ["/api/v1/cart", "/api/v1/orders/7", "/api/v1/cart?page=2"] {
        for (method, body) in [
            ("POST", "write"),
            ("GET", ""),
            ("PUT", "write"),
            ("GET", ""),
        ] {
            let route = match soracloud::resolve_public_route(
                &hosted.app,
                "portal.sora",
                method,
                path.split('?').next().expect("path"),
            ) {
                Some(soracloud::PublicRouteMatch::HostedHttp(route)) => route,
                other => panic!("expected a hosted route, got {other:?}"),
            };
            for slot in [1, 2] {
                let affinity = super::HostedHttpAffinity::Declared(hosted_affinity_for_slot(slot));
                let target = super::resolve_hosted_http_runtime_target(
                    &hosted.app,
                    &route,
                    &affinity,
                    &method.parse().expect("method"),
                    body.as_bytes(),
                )
                .expect("both replicas serve");
                assert_eq!(target.replica_slot, slot, "{method} {path}");
            }
        }
    }
    // An invalid key is refused, because ignoring it would move the client to other data.
    let gateway = hosted.router();
    let mut request = hosted_client_request("GET", "/api/v1/cart")
        .body(Body::empty())
        .expect("request");
    request.headers_mut().insert(
        iroha_torii_shared::SORACLOUD_AFFINITY_HEADER,
        HeaderValue::from_static("not one token"),
    );
    let response = gateway.send(request).await;
    assert_hosted_http_failure(
        &response,
        StatusCode::BAD_REQUEST,
        "hosted_http_request_invalid",
    );
    assert!(hosted.guest.requests().is_empty());
}

#[cfg(feature = "app_api")]
#[tokio::test]
async fn an_inactive_service_keeps_its_route_and_answers_503() {
    let mut hosted = HostedApplication::start(|_| GuestReply::ok("active")).await;
    mutate_hosted_http_deployment(&mut hosted.app, |deployment| {
        deployment.service_lease.as_mut().expect("lease").status =
            iroha_data_model::soracloud::SoraServiceLeaseStatusV1::Exhausted;
    });
    // One gateway owns the sidecar store for this Kura directory.
    let gateway = hosted.router_with(|config| {
        config.torii.cors.enabled = true;
        config.torii.cors.allowed_origins = vec!["https://operator.example".to_owned()];
        config.torii.cors.allowed_methods = vec!["GET".to_owned()];
    });
    let send = async |host: &'static str| {
        let mut request = hosted_client_request("GET", "/api/v1/health")
            .body(Body::empty())
            .expect("request");
        request
            .headers_mut()
            .insert(axum::http::header::HOST, HeaderValue::from_static(host));
        gateway.send(request).await
    };
    let response = send("portal.sora").await;
    assert_hosted_http_failure(
        &response,
        StatusCode::SERVICE_UNAVAILABLE,
        "hosted_http_not_dispatched",
    );
    assert_eq!(send("other.sora").await.status(), StatusCode::NOT_FOUND);
    // Torii approves no preflight for it. The browser would keep the approval after an upgrade
    // has restored the application, which may refuse what Torii allowed.
    let preflight = gateway
        .send(
            hosted_client_request("OPTIONS", "/api/v1/health")
                .header("origin", "https://operator.example")
                .header("access-control-request-method", "GET")
                .body(Body::empty())
                .expect("request"),
        )
        .await;
    assert_hosted_http_failure(
        &preflight,
        StatusCode::SERVICE_UNAVAILABLE,
        "hosted_http_not_dispatched",
    );
    assert_eq!(
        torii_response_header(&preflight, "access-control-allow-methods"),
        None
    );
    assert!(hosted.guest.requests().is_empty());
}

#[cfg(feature = "app_api")]
#[tokio::test]
async fn a_lapsed_lease_gives_its_route_back_and_an_exhausted_one_keeps_it() {
    use iroha_data_model::soracloud::SoraServiceLeaseStatusV1;
    let temp = tempfile::tempdir().expect("runtime directory");
    let mut app = hosted_http_two_healthy_hosts(&temp);
    let version = "2026.02.0".to_owned();
    let nested: iroha_model_base::name::Name = "nested_portal".parse().expect("service name");
    let (mut bundle, mut deployment) = {
        let view = app.state.view();
        let bundle = view
            .world()
            .soracloud_service_revisions()
            .get(&("web_portal".to_owned(), version.clone()))
            .cloned()
            .expect("bundle");
        let deployment = view
            .world()
            .soracloud_service_deployments()
            .get(&bundle.service.service_name)
            .cloned()
            .expect("deployment");
        (bundle, deployment)
    };
    // A second service holds a longer route below the first one's.
    bundle.service.service_name = nested.clone();
    bundle.service.route.as_mut().expect("route").path_prefix = "/api/v1".to_owned();
    deployment.service_name = nested.clone();
    let mut resolve = |change: fn(&mut iroha_data_model::soracloud::SoraServiceLeaseStateV1)| {
        let mut deployment = deployment.clone();
        change(deployment.service_lease.as_mut().expect("lease"));
        let inner = Arc::get_mut(&mut app).expect("unique app");
        let world = &mut Arc::get_mut(&mut inner.state).expect("unique state").world;
        world
            .soracloud_service_revisions_mut_for_testing()
            .insert((nested.to_string(), version.clone()), bundle.clone());
        world
            .soracloud_service_deployments_mut_for_testing()
            .insert(nested.clone(), deployment);
        soracloud::resolve_public_route(&app, "portal.sora", "GET", "/api/v1/health")
    };
    assert_eq!(
        resolve(|lease| lease.status = SoraServiceLeaseStatusV1::Exhausted),
        Some(soracloud::PublicRouteMatch::Inactive(
            "nested_portal".to_owned()
        ))
    );
    // The committed height is 1, so this lease can never serve again.
    let served = resolve(|lease| lease.lease_expires_height = 1);
    assert!(
        matches!(
            &served,
            Some(soracloud::PublicRouteMatch::HostedHttp(route))
                if route.service_name == "web_portal" && route.request_path == "/v1/health"
        ),
        "{served:?}"
    );
}

#[cfg(feature = "app_api")]
#[tokio::test]
async fn the_mount_path_belongs_to_the_application_with_and_without_a_slash() {
    let hosted = HostedApplication::start(|_| GuestReply::ok("root")).await;
    let gateway = hosted.router();
    for path in ["/api", "/api/"] {
        let response = gateway
            .send(
                hosted_client_request("GET", path)
                    .body(Body::empty())
                    .expect("request"),
            )
            .await;
        assert_served_by_slot(&response, "1");
        assert_eq!(response.status(), StatusCode::OK, "{path}");
    }
    let requests = hosted.guest.requests();
    assert_eq!(requests.len(), 2);
    for request in requests {
        assert!(request.starts_with("GET / HTTP/1.1\r\n"), "{request}");
    }
}

#[cfg(feature = "app_api")]
#[tokio::test]
async fn browsers_can_read_what_torii_itself_answers_on_the_gateway() {
    let hosted = HostedApplication::start(|_| GuestReply::ok("tenant")).await;
    let gateway = hosted.router_with(|config| {
        config.torii.cors.enabled = true;
        config.torii.cors.allowed_origins = vec!["https://operator.example".to_owned()];
        config.torii.cors.allowed_methods = vec!["GET".to_owned()];
    });
    let send = async |method: &str, host: &'static str| {
        let mut request = hosted_client_request(method, "/api/v1/items")
            .header("origin", "https://operator.example")
            .header("access-control-request-method", "GET")
            .body(Body::empty())
            .expect("request");
        request
            .headers_mut()
            .insert(axum::http::header::HOST, HeaderValue::from_static(host));
        gateway.send(request).await
    };
    let operator = Some("https://operator.example");

    // No service has this host, so Torii's own policy answers the preflight and the request.
    let preflight = send("OPTIONS", "other.sora").await;
    assert_eq!(preflight.status(), StatusCode::OK);
    assert_eq!(
        torii_response_header(&preflight, "access-control-allow-origin"),
        operator
    );
    assert_eq!(
        torii_response_header(&preflight, "access-control-allow-methods"),
        Some("GET")
    );
    let refused = send("GET", "other.sora").await;
    assert_eq!(refused.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        torii_response_header(&refused, "access-control-allow-origin"),
        operator
    );

    // The application did not allow this origin, and Torii does not allow it in its place.
    let tenant = send("GET", "portal.sora").await;
    assert_served_by_slot(&tenant, "1");
    assert_eq!(
        torii_response_header(&tenant, "access-control-allow-origin"),
        None
    );

    // Torii's refusal for an application is readable. A preflight that the application should
    // have judged stays refused.
    hosted.withdrawn.store(true, Ordering::SeqCst);
    for method in ["GET", "OPTIONS"] {
        let failure = send(method, "portal.sora").await;
        assert_hosted_http_failure(
            &failure,
            StatusCode::SERVICE_UNAVAILABLE,
            "hosted_http_not_dispatched",
        );
        assert_eq!(
            torii_response_header(&failure, "access-control-allow-origin"),
            operator,
            "{method}"
        );
        assert_eq!(
            torii_response_header(&failure, "access-control-expose-headers"),
            Some("x-iroha-reject-code"),
            "{method}"
        );
    }
    assert_eq!(hosted.guest.requests().len(), 1);
}

#[cfg(feature = "app_api")]
#[tokio::test]
async fn a_write_without_an_answer_has_an_unknown_outcome_and_runs_once() {
    let hosted = HostedApplication::start(|_| GuestReply::Respond(Vec::new())).await;
    let response = hosted
        .router()
        .send(
            hosted_client_request("POST", "/api/v1/orders")
                .body(Body::from("order"))
                .expect("request"),
        )
        .await;
    assert_hosted_http_failure(
        &response,
        StatusCode::GATEWAY_TIMEOUT,
        "hosted_http_outcome_unknown",
    );
    let requests = hosted.guest.requests();
    assert_eq!(requests.len(), 1, "Torii must not repeat the write");
    assert!(requests[0].ends_with("\r\n\r\norder"));
}

#[cfg(feature = "app_api")]
#[tokio::test]
async fn a_replica_that_refuses_connections_was_not_dispatched_to() {
    let hosted = HostedApplication::start(|_| GuestReply::ok("unused")).await;
    hosted.guest.task.abort();
    // The listener closes when the aborted task has dropped it.
    while tokio::net::TcpStream::connect(hosted.guest.address)
        .await
        .is_ok()
    {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let response = hosted
        .router()
        .send(
            hosted_client_request("POST", "/api/v1/orders")
                .body(Body::from("order"))
                .expect("request"),
        )
        .await;
    assert_hosted_http_failure(
        &response,
        StatusCode::SERVICE_UNAVAILABLE,
        "hosted_http_not_dispatched",
    );
}

#[cfg(feature = "app_api")]
#[tokio::test]
async fn an_answer_stands_when_the_target_changes_after_dispatch() {
    let hosted =
        HostedApplication::start_withdrawing(true, |_| GuestReply::ok("order accepted")).await;
    let gateway = hosted.router();
    let order = || {
        hosted_client_request("POST", "/api/v1/orders")
            .body(Body::from("order"))
            .expect("request")
    };
    let response = gateway.send(order()).await;
    assert!(hosted.withdrawn.load(Ordering::SeqCst));
    assert_served_by_slot(&response, "1");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        torii_body_bytes(response, "guest body").await.as_ref(),
        b"order accepted"
    );
    // The same change before dispatch refuses the request without reaching the application.
    assert_hosted_http_failure(
        &gateway.send(order()).await,
        StatusCode::SERVICE_UNAVAILABLE,
        "hosted_http_not_dispatched",
    );
    assert_eq!(hosted.guest.requests().len(), 1);
}

#[cfg(feature = "app_api")]
#[tokio::test]
async fn request_bodies_are_bounded_in_size_and_time_before_dispatch() {
    let mut hosted = HostedApplication::start(|_| GuestReply::ok("stored")).await;
    hosted.configure(|app| {
        app.soracloud_hosted_http.max_request_bytes = iroha_config::base::util::Bytes(8);
        app.soracloud_hosted_http.body_read_timeout = Duration::from_millis(100);
        app.soracloud_public_lane =
            super::tenant_lane::TenantLane::new(super::tenant_lane::LaneLimits {
                total: 1,
                per_service: 1,
                per_client: 1,
            });
    });
    let gateway = hosted.router();
    let post = |body: Body| {
        hosted_client_request("POST", "/api/v1/upload")
            .body(body)
            .expect("request")
    };
    let chunks = |chunks: Vec<Result<&'static str, std::io::Error>>, endless: bool| {
        use futures::StreamExt as _;
        let chunks = futures::stream::iter(chunks);
        if endless {
            Body::from_stream(chunks.chain(futures::stream::pending()))
        } else {
            Body::from_stream(chunks)
        }
    };
    let mut declared = post(chunks(Vec::new(), true));
    declared.headers_mut().insert(
        axum::http::header::CONTENT_LENGTH,
        HeaderValue::from_static("9"),
    );
    // Each case would leak the only permit if a refused body kept it.
    for (request, status, code) in [
        (
            declared,
            StatusCode::PAYLOAD_TOO_LARGE,
            "hosted_http_request_too_large",
        ),
        (
            post(chunks(vec![Ok("12345"), Ok("6789")], false)),
            StatusCode::PAYLOAD_TOO_LARGE,
            "hosted_http_request_too_large",
        ),
        (
            post(chunks(vec![Ok("1")], true)),
            StatusCode::REQUEST_TIMEOUT,
            "hosted_http_request_timeout",
        ),
        (
            post(chunks(
                vec![
                    Ok("1"),
                    Err(std::io::Error::other("the client disconnected")),
                ],
                false,
            )),
            StatusCode::BAD_REQUEST,
            "hosted_http_request_invalid",
        ),
    ] {
        assert_hosted_http_failure(&gateway.send(request).await, status, code);
    }
    assert!(hosted.guest.requests().is_empty());
    let response = gateway.send(post(Body::from("12345678"))).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(hosted.guest.requests()[0].ends_with("\r\n\r\n12345678"));
}

#[cfg(feature = "app_api")]
#[tokio::test]
async fn an_open_stream_holds_only_its_own_services_share() {
    const FRAME: &str = "data: 1\n\n";
    let mut hosted = HostedApplication::start(|_| {
        GuestReply::Hold(
            format!(
                "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n{:x}\r\n{FRAME}\r\n",
                FRAME.len()
            )
            .into_bytes(),
        )
    })
    .await;
    hosted.configure(|app| {
        app.soracloud_public_lane =
            super::tenant_lane::TenantLane::new(super::tenant_lane::LaneLimits {
                total: 2,
                per_service: 1,
                per_client: 2,
            });
        app.soracloud_hosted_http.body_hold_timeout = Duration::from_millis(400);
    });
    let gateway = hosted.router();
    let stream = || {
        hosted_client_request("GET", "/api/v1/events")
            .body(Body::empty())
            .expect("request")
    };
    let first = gateway.send(stream()).await;
    assert_eq!(first.status(), StatusCode::OK);
    let refused = gateway.send(stream()).await;
    assert_hosted_http_failure(
        &refused,
        StatusCode::SERVICE_UNAVAILABLE,
        "soracloud_public_busy",
    );
    assert!(
        hosted
            .app
            .soracloud_public_lane
            .try_acquire(None, "other")
            .is_some(),
        "another service still has room"
    );
    // The hold deadline ends the stream, even though neither side closed it.
    let error = axum::body::to_bytes(first.into_body(), usize::MAX)
        .await
        .expect_err("a cut stream must not look complete");
    assert!(format!("{error:?}").contains("hold deadline"), "{error:?}");
    assert_eq!(gateway.send(stream()).await.status(), StatusCode::OK);
}

/// A complete response that a tenant hides after the end of the body it declares.
#[cfg(feature = "app_api")]
const FORGED_RESPONSE: &str = "HTTP/1.1 200 OK\r\ncontent-length: 6\r\n\r\nforged";
/// A chunked response whose `Content-Length` covers only the start of its body.
#[cfg(feature = "app_api")]
fn contradictory_framing() -> (GuestReply, String) {
    let body = format!("hello{FORGED_RESPONSE}");
    let reply = format!(
        "HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\ncontent-length: 5\r\n\r\n{:x}\r\n{body}\r\n0\r\n\r\n",
        body.len()
    );
    (GuestReply::Respond(reply.into_bytes()), body)
}

#[cfg(feature = "app_api")]
#[tokio::test]
async fn a_tenant_cannot_choose_the_framing_of_its_response() {
    let hosted = HostedApplication::start(|request| {
        if request.contains("/v1/contradictory") {
            return contradictory_framing().0;
        }
        GuestReply::Respond(
            if request.starts_with("HEAD /v1/chunked") {
                "HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\ncontent-length: 5\r\n\r\n"
            } else if request.starts_with("HEAD /v1/unstated") {
                "HTTP/1.1 200 OK\r\n\r\n"
            } else if request.contains("/v1/deleted") {
                "HTTP/1.1 204 No Content\r\n\r\n"
            } else if request.starts_with("HEAD") {
                "HTTP/1.1 200 OK\r\ncontent-length: 17\r\n\r\n"
            } else if request.contains("/v1/unchanged") {
                "HTTP/1.1 304 Not Modified\r\ncontent-length: 17\r\n\r\n"
            } else {
                "HTTP/1.0 200 OK\r\n\r\nold application"
            }
            .as_bytes()
            .to_vec(),
        )
    })
    .await;
    let gateway = hosted.router();
    let (_, whole) = contradictory_framing();
    for (method, path, length, body) in [
        ("GET", "contradictory", None, whole.as_str()),
        ("GET", "old", None, "old application"),
        ("GET", "unchanged", None, ""),
        ("GET", "deleted", None, ""),
        ("HEAD", "chunked", None, ""),
        ("HEAD", "unstated", None, ""),
        ("HEAD", "plain", Some("17"), ""),
    ] {
        let response = gateway
            .send(
                hosted_client_request(method, &format!("/api/v1/{path}"))
                    .body(Body::empty())
                    .expect("request"),
            )
            .await;
        assert_served_by_slot(&response, "1");
        assert_eq!(response.version(), axum::http::Version::HTTP_11, "{path}");
        assert_eq!(
            torii_response_header(&response, "content-length"),
            length,
            "{method} {path}"
        );
        assert_eq!(
            torii_body_bytes(response, "tenant body").await.as_ref(),
            body.as_bytes(),
            "{method} {path}"
        );
    }
}

#[cfg(feature = "app_api")]
#[tokio::test]
async fn one_client_address_cannot_occupy_the_gateway() {
    let mut hosted = HostedApplication::start(|_| {
        GuestReply::Hold(b"HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n".to_vec())
    })
    .await;
    hosted.configure(|app| {
        app.soracloud_public_lane =
            super::tenant_lane::TenantLane::new(super::tenant_lane::LaneLimits {
                total: 3,
                per_service: 3,
                per_client: 1,
            });
    });
    let gateway = hosted.router();
    let stream = |address: [u8; 4]| {
        let mut request = hosted_client_request("GET", "/api/v1/events")
            .body(Body::empty())
            .expect("request");
        request
            .extensions_mut()
            .insert(axum::extract::ConnectInfo(SocketAddr::from((
                address, 4_321,
            ))));
        gateway.send(request)
    };
    let slow = stream([203, 0, 113, 5]).await;
    assert_eq!(slow.status(), StatusCode::OK);
    assert_hosted_http_failure(
        &stream([203, 0, 113, 5]).await,
        StatusCode::SERVICE_UNAVAILABLE,
        "soracloud_public_busy",
    );
    assert_eq!(stream([203, 0, 113, 6]).await.status(), StatusCode::OK);
    drop(slow);
    assert_eq!(stream([203, 0, 113, 5]).await.status(), StatusCode::OK);
}

/// Connect this node to the peer that hosts slot 2 of the two-host fixture.
///
/// The closure takes the requests that were sent there and returns their ids.
#[cfg(all(feature = "app_api", feature = "connect"))]
fn hosted_http_remote_replica(
    temp: &tempfile::TempDir,
) -> (SharedAppState, PeerId, impl FnMut() -> Vec<Hash>) {
    let mut app = hosted_http_two_healthy_hosts(temp);
    let peers = hosted_http_assigned_peers(&app);
    connect_hosted_http_peers(&mut app, &peers);
    let remote = peers[1].clone();
    let (network, mut actor) = iroha_core::IrohaNetwork::actor_admission_for_tests(
        app.local_peer_id.clone().expect("local peer"),
        BTreeSet::from([remote.clone()]),
        std::num::NonZeroUsize::new(4).expect("queue capacity"),
    );
    Arc::get_mut(&mut app).expect("unique app").p2p = Some(network);
    let hosting_node = remote.clone();
    let take_requests = move || {
        let mut requests = Vec::new();
        actor.drain_posts(|post| {
            assert_eq!(post.peer_id, hosting_node);
            let iroha_core::NetworkMessage::ToriiProxyRequest(request) = &post.data else {
                panic!("expected a proxied request");
            };
            requests.push(request.request_id);
        });
        requests
    };
    (app, remote, take_requests)
}
/// Start a client's write to the replica in slot 2.
#[cfg(all(feature = "app_api", feature = "connect"))]
fn write_to_remote_replica(app: &SharedAppState) -> tokio::task::JoinHandle<Response> {
    let app = Arc::clone(app);
    tokio::spawn(async move {
        let route = hosted_http_health_route(&app);
        super::hosted_http::serve_hosted_http(
            &app,
            &route,
            &super::HostedHttpAffinity::Declared(hosted_affinity_for_slot(2)),
            hosted_tenant_request(HttpMethod::POST, HeaderMap::new(), b"order"),
        )
        .await
    })
}
/// Wait until `ready` has a value.
#[cfg(all(feature = "app_api", feature = "connect"))]
async fn hosted_http_eventually<T>(what: &str, mut ready: impl FnMut() -> Option<T>) -> T {
    tokio::time::timeout(crate::test_utils::HANG_LIMIT, async {
        loop {
            if let Some(value) = ready() {
                return value;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{what}"))
}

#[cfg(all(feature = "app_api", feature = "connect"))]
#[tokio::test]
async fn a_client_that_leaves_keeps_its_place_at_the_hosting_node() {
    let temp = tempfile::tempdir().expect("runtime directory");
    let (mut app, remote, mut take_requests) = hosted_http_remote_replica(&temp);
    Arc::get_mut(&mut app)
        .expect("unique app")
        .soracloud_forward_lane = super::tenant_lane::PeerLane::new(
        super::tenant_lane::LaneLimits {
            total: 2,
            per_service: 2,
            per_client: 1,
        },
        2,
    );
    let client = write_to_remote_replica(&app);
    let request_id =
        hosted_http_eventually("the request leaves this node", || take_requests().pop()).await;
    client.abort();
    assert!(client.await.expect_err("the client left").is_cancelled());
    // The application still runs the first write, so the same client cannot start another.
    assert_eq!(app.soracloud_forward_lane.available_permits(), 1);
    let response = write_to_remote_replica(&app).await.expect("second write");
    let response = hosted_http_public_refusal(response).await;
    assert_hosted_http_failure(
        &response,
        StatusCode::SERVICE_UNAVAILABLE,
        "hosted_http_not_dispatched",
    );
    assert!(take_requests().is_empty());

    // The answer frees the place, although nobody waits for it any more.
    super::process_incoming_torii_proxy_response(
        &app,
        remote,
        ToriiProxyResponseV1 {
            schema_version: TORII_PROXY_RESPONSE_VERSION_V1,
            request_id,
            response: ToriiProxyHttpResponseV1 {
                status_code: StatusCode::OK.as_u16(),
                headers: Vec::new(),
                body: Vec::new(),
            },
        },
    )
    .await;
    hosted_http_eventually("the answer frees the place", || {
        (app.soracloud_forward_lane.available_permits() == 2).then_some(())
    })
    .await;
    assert!(app.torii_proxy_pending.lock().is_empty());
}

#[cfg(all(feature = "app_api", feature = "connect"))]
#[tokio::test]
async fn shutdown_ends_an_exchange_with_the_hosting_node() {
    let temp = tempfile::tempdir().expect("runtime directory");
    let (app, _remote, mut take_requests) = hosted_http_remote_replica(&temp);
    let client = write_to_remote_replica(&app);
    hosted_http_eventually("the request leaves this node", || take_requests().pop()).await;
    app.shutdown_signal.send();
    let response = tokio::time::timeout(crate::test_utils::HANG_LIMIT, client)
        .await
        .expect("shutdown does not wait for the hosting node")
        .expect("client task");
    assert_hosted_http_failure(
        &response,
        StatusCode::GATEWAY_TIMEOUT,
        "hosted_http_outcome_unknown",
    );
    assert_eq!(
        app.soracloud_forward_lane.available_permits(),
        app.soracloud_forward_lane.capacity()
    );
}

#[cfg(all(feature = "app_api", feature = "connect"))]
#[tokio::test]
async fn a_node_that_the_ledger_does_not_list_uses_only_its_own_replica() {
    let temp = tempfile::tempdir().expect("runtime directory");
    let (app, remote, mut take_requests) = hosted_http_remote_replica(&temp);
    assert!(hosted_http_test_readiness(&app).ready);
    let local = app.local_peer_id.clone().expect("local peer");
    let mut topology = app.state.commit_topology.block();
    topology.retain(|peer| peer != &local);
    topology.commit();

    // The connection alone does not help: the hosting node would refuse this node's requests.
    let readiness = hosted_http_test_readiness(&app);
    assert_eq!(
        hosted_http_slot_states(&readiness),
        [InrouSlotState::Ready, InrouSlotState::Unreachable]
    );
    let reason = readiness.slots[1].reason.as_deref().expect("a reason");
    assert!(
        reason.contains("does not list this node as a peer"),
        "{reason}"
    );
    let target = |method: &HttpMethod| {
        super::resolve_hosted_http_runtime_target(
            &app,
            &hosted_http_health_route(&app),
            &super::HostedHttpAffinity::Declared(hosted_affinity_for_slot(2)),
            method,
            b"",
        )
        .expect("a healthy replica")
    };
    assert_eq!(target(&HttpMethod::GET).replica_slot, 1);
    assert_eq!(target(&HttpMethod::POST).assigned_peer_id, remote);
    let response = write_to_remote_replica(&app).await.expect("client task");
    let response = hosted_http_public_refusal(response).await;
    assert_hosted_http_failure(
        &response,
        StatusCode::SERVICE_UNAVAILABLE,
        "hosted_http_not_dispatched",
    );
    assert!(take_requests().is_empty());
}

/// Send one request through the peer entry point of the hosting node.
#[cfg(all(feature = "app_api", feature = "connect"))]
async fn hosted_response_for_peer(
    hosted: &HostedApplication,
    method: &str,
    body: &[u8],
) -> Response {
    let target =
        super::resolve_exact_hosted_http_runtime_target(&hosted.app, "web_portal", "2026.02.0", 1)
            .expect("local target");
    let ingress = checked_torii_test_peer_id(0x4b, "derive hosted ingress fixture key");
    trust_hosted_http_ingress(&hosted.app, &ingress);
    super::execute_incoming_torii_proxy_request(
        &hosted.app,
        ToriiProxyRequestV1 {
            schema_version: TORII_PROXY_REQUEST_VERSION_V1,
            request_id: Hash::new(b"hosted-request-from-peer"),
            deadline_unix_ms: super::torii_proxy_test_deadline_unix_ms(),
            hop_count: 1,
            max_hops: 3,
            visited_peer_ids: vec![ingress.clone()],
            request: ToriiProxyRequestKindV1::HostedHttp(ToriiHostedHttpProxyRequestV1 {
                service_name: "web_portal".to_owned(),
                service_version: "2026.02.0".to_owned(),
                replica_slot: 1,
                request_path: "/v1/items".to_owned(),
                method: method.to_owned(),
                query_string: None,
                headers: vec![iroha_core::torii_proxy::ToriiProxyHeaderV1 {
                    name: super::HOSTED_HTTP_TARGET_HEADER.to_owned(),
                    value: target.commitment.into_bytes(),
                }],
                body: body.to_vec(),
                remote_ip: Some("203.0.113.5".to_owned()),
            }),
        },
        Some(ingress),
    )
    .await
}

#[cfg(all(feature = "app_api", feature = "connect"))]
#[tokio::test]
async fn a_peer_gets_the_true_length_of_a_tenant_body() {
    let hosted = HostedApplication::start(|_| contradictory_framing().0).await;
    let (_, whole) = contradictory_framing();
    let response = hosted_response_for_peer(&hosted, "GET", b"").await;
    assert_served_by_slot(&response, "1");
    assert_eq!(
        torii_response_header(&response, "content-length"),
        Some(whole.len().to_string().as_str())
    );
    assert_eq!(
        torii_body_bytes(response, "tenant body").await.as_ref(),
        whole.as_bytes()
    );
}

#[cfg(all(feature = "app_api", feature = "connect"))]
#[tokio::test]
async fn a_peer_learns_the_length_of_a_head_answer_only_if_the_tenant_states_it() {
    for (headers, length) in [("content-length: 17\r\n", Some("17")), ("", None)] {
        let hosted = HostedApplication::start(move |_| {
            GuestReply::Respond(format!("HTTP/1.1 200 OK\r\n{headers}\r\n").into_bytes())
        })
        .await;
        let response = hosted_response_for_peer(&hosted, "HEAD", b"").await;
        assert_served_by_slot(&response, "1");
        assert_eq!(torii_response_header(&response, "content-length"), length);
        assert!(torii_body_bytes(response, "tenant body").await.is_empty());
    }
}

#[cfg(all(feature = "app_api", feature = "connect"))]
#[tokio::test]
async fn the_header_bound_does_not_depend_on_which_node_hosts_the_replica() {
    // The application streams its body, so only a peer that has read it knows its length.
    let filler = Arc::new(AtomicUsize::new(0));
    let requested = Arc::clone(&filler);
    let hosted = HostedApplication::start(move |_| {
        let mut left = requested.load(Ordering::SeqCst);
        let mut head = "HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n".to_owned();
        while left > 0 {
            // The last field takes the rest, so no field is too short for its own name.
            let size = if left > 16 * 1024 { 8 * 1024 } else { left };
            head.push_str(&format!(
                "x-fill: {}\r\n",
                "f".repeat(size - "x-fill".len())
            ));
            left -= size;
        }
        GuestReply::Respond(format!("{head}\r\n2\r\nok\r\n0\r\n\r\n").into_bytes())
    })
    .await;
    let own_bytes: usize = hosted_response_for_peer(&hosted, "GET", b"")
        .await
        .headers()
        .iter()
        .filter(|(name, _)| *name != axum::http::header::CONTENT_LENGTH)
        .map(|(name, value)| name.as_str().len() + value.len())
        .sum();
    // The first answer has room for everything but the length field, and the second for that too.
    for (spare, fits) in [(0, false), (64, true)] {
        filler.store(
            super::TORII_PROXY_MAX_HEADER_BYTES_V1 - own_bytes - spare,
            Ordering::SeqCst,
        );
        let request = hosted_client_request("GET", "/api/v1/items")
            .body(Body::empty())
            .expect("request");
        for response in [
            hosted_response_for_peer(&hosted, "GET", b"").await,
            hosted.router().send(request).await,
        ] {
            if fits {
                assert_eq!(response.status(), StatusCode::OK);
                assert_served_by_slot(&response, "1");
            } else {
                assert_hosted_http_failure(
                    &response,
                    StatusCode::BAD_GATEWAY,
                    "hosted_http_response_invalid",
                );
            }
        }
    }
}

#[cfg(all(feature = "app_api", feature = "connect"))]
#[tokio::test]
async fn a_peer_receives_the_complete_committed_tenant_response() {
    let hosted = HostedApplication::start(|_| {
        GuestReply::with_headers(
            "409 Conflict",
            "content-type: text/plain\r\nx-iroha-soracloud-served-replica-slot: 9\r\n",
            "taken",
        )
    })
    .await;
    let response = hosted_response_for_peer(&hosted, "PUT", b"item").await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_served_by_slot(&response, "1");
    assert_eq!(
        response
            .headers()
            .get_all(super::HOSTED_HTTP_TARGET_HEADER)
            .iter()
            .count(),
        1
    );
    assert_eq!(
        torii_body_bytes(response, "guest body").await.as_ref(),
        b"taken"
    );
    let requests = hosted.guest.requests();
    assert!(requests[0].contains("x-forwarded-for: 203.0.113.5\r\n"));
    assert!(requests[0].ends_with("\r\n\r\nitem"));
}

#[cfg(all(feature = "app_api", feature = "connect"))]
#[tokio::test]
async fn body_limits_do_not_depend_on_which_node_hosts_the_replica() {
    for (declared, body) in [
        (true, "123456789"),
        (false, "123456789"),
        (true, "12345678"),
    ] {
        let mut hosted = HostedApplication::start(move |_| {
            GuestReply::Respond(
                if declared {
                    format!(
                        "HTTP/1.1 200 OK\r\ncontent-length: {}\r\n\r\n{body}",
                        body.len()
                    )
                } else {
                    format!("HTTP/1.1 200 OK\r\nconnection: close\r\n\r\n{body}")
                }
                .into_bytes(),
            )
        })
        .await;
        hosted.configure(|app| {
            app.soracloud_public_max_response_bytes = 8;
            app.soracloud_hosted_http.max_request_bytes = iroha_config::base::util::Bytes(4);
        });
        let from_peer = hosted_response_for_peer(&hosted, "POST", b"1234").await;
        let from_client = hosted
            .router()
            .send(
                hosted_client_request("POST", "/api/v1/items")
                    .body(Body::from("1234"))
                    .expect("request"),
            )
            .await;
        if body.len() == 8 {
            for response in [from_peer, from_client] {
                assert_eq!(response.status(), StatusCode::OK);
                assert_eq!(
                    torii_body_bytes(response, "guest body").await.as_ref(),
                    body.as_bytes()
                );
            }
        } else {
            assert_hosted_http_failure(
                &from_peer,
                StatusCode::BAD_GATEWAY,
                "hosted_http_response_too_large",
            );
            if declared {
                assert_hosted_http_failure(
                    &from_client,
                    StatusCode::BAD_GATEWAY,
                    "hosted_http_response_too_large",
                );
            } else {
                // The headers are already with the client, so the connection ends instead.
                axum::body::to_bytes(from_client.into_body(), usize::MAX)
                    .await
                    .expect_err("an oversized body must not look complete");
            }
        }
        let calls = hosted.guest.requests().len();
        for response in [
            hosted_response_for_peer(&hosted, "POST", b"12345").await,
            hosted
                .router()
                .send(
                    hosted_client_request("POST", "/api/v1/items")
                        .body(Body::from("12345"))
                        .expect("request"),
                )
                .await,
        ] {
            assert_hosted_http_failure(
                &response,
                StatusCode::PAYLOAD_TOO_LARGE,
                "hosted_http_request_too_large",
            );
        }
        assert_eq!(hosted.guest.requests().len(), calls);
    }
}

#[cfg(all(feature = "app_api", feature = "connect"))]
#[tokio::test]
async fn a_peer_answers_a_slow_body_within_its_own_deadline() {
    let mut hosted = HostedApplication::start(|_| {
        GuestReply::Hold(b"HTTP/1.1 200 OK\r\ncontent-length: 9\r\n\r\npart".to_vec())
    })
    .await;
    hosted.configure(|app| {
        app.soracloud_hosted_http.proxy_body_timeout = Duration::from_millis(50);
    });
    assert_hosted_http_failure(
        &hosted_response_for_peer(&hosted, "GET", b"").await,
        StatusCode::BAD_GATEWAY,
        "hosted_http_streaming_unsupported",
    );
}

#[cfg(all(feature = "app_api", feature = "connect"))]
#[tokio::test]
async fn a_peer_cannot_reach_a_service_without_a_public_route() {
    let mut hosted = HostedApplication::start(|_| GuestReply::ok("internal")).await;
    // Prepare the request while the route is public, then change the admitted route.
    let target =
        super::resolve_exact_hosted_http_runtime_target(&hosted.app, "web_portal", "2026.02.0", 1)
            .expect("public target");
    hosted.configure(|app| {
        let world = &mut Arc::get_mut(&mut app.state).expect("unique state").world;
        let key = ("web_portal".to_owned(), "2026.02.0".to_owned());
        let revisions = world.soracloud_service_revisions_mut_for_testing();
        let mut bundle = revisions.view().get(&key).cloned().expect("bundle");
        bundle.service.route.as_mut().expect("route").visibility =
            iroha_data_model::soracloud::SoraRouteVisibilityV1::Internal;
        revisions.insert(key, bundle);
    });
    let error =
        super::resolve_exact_hosted_http_runtime_target(&hosted.app, "web_portal", "2026.02.0", 1)
            .expect_err("an internal service has no public target");
    assert!(error.message.contains("no public route"), "{error}");
    super::revalidate_hosted_http_target(&hosted.app, &target)
        .expect_err("an earlier target must not outlive the public route");
}
