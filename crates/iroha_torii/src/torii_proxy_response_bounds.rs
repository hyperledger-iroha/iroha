#[cfg(feature = "connect")]
const TORII_PROXY_MAX_HEADERS_V1: usize = 128;
#[cfg(feature = "connect")]
const TORII_PROXY_MAX_HEADER_BYTES_V1: usize = 64 * 1024;
#[cfg(feature = "connect")]
const TORII_PROXY_MAX_HEADER_NAME_BYTES_V1: usize = 256;
#[cfg(feature = "connect")]
const TORII_PROXY_MAX_HEADER_VALUE_BYTES_V1: usize = 16 * 1024;
/// Maximum retryable diagnostic body retained while the next authority runs.
const TORII_PROXY_RETRYABLE_RETAINED_BODY_BYTES_V1: usize = 64 * 1024;
/// Drop an oversized retryable body before another full response is admitted.
///
/// The original snapshot has already passed the route body limit, but keeping that entire
/// allocation beside the next transport chunk and accumulated response would multiply the one-slot
/// proxy envelope. Ordinary diagnostics are preserved byte-for-byte; an oversized retryable
/// diagnostic is replaced by fixed local text while retaining its status code.
#[cfg(feature = "connect")]
fn bound_retained_retryable_torii_proxy_snapshot(
    snapshot: ToriiProxyHttpResponseV1,
) -> ToriiProxyHttpResponseV1 {
    const MESSAGE: &[u8] =
        b"proxied retryable response body exceeded the retained diagnostic limit";

    if snapshot.body.len() <= TORII_PROXY_RETRYABLE_RETAINED_BODY_BYTES_V1 {
        return snapshot;
    }

    let mut body = Vec::new();
    if body.try_reserve_exact(MESSAGE.len()).is_ok() {
        body.extend_from_slice(MESSAGE);
    }
    ToriiProxyHttpResponseV1 {
        status_code: snapshot.status_code,
        headers: Vec::new(),
        body,
    }
}
#[cfg(any(feature = "app_api", feature = "connect"))]
#[derive(Debug)]
enum BoundedHttpBodyError {
    Limit(String),
    Transport(String),
    Allocation(String),
}
#[cfg(any(feature = "app_api", feature = "connect"))]
impl BoundedHttpBodyError {
    #[cfg(feature = "app_api")]
    const fn is_limit(&self) -> bool {
        matches!(self, Self::Limit(_))
    }
    fn transport(label: &str, error: reqwest::Error) -> Self {
        Self::Transport(format!(
            "failed to read {label} response body: {}",
            error.without_url()
        ))
    }
}
#[cfg(any(feature = "app_api", feature = "connect"))]
impl core::fmt::Display for BoundedHttpBodyError {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Limit(message) | Self::Transport(message) | Self::Allocation(message) => {
                formatter.write_str(message)
            }
        }
    }
}
#[cfg(any(feature = "app_api", feature = "connect"))]
impl std::error::Error for BoundedHttpBodyError {}
#[cfg(any(feature = "app_api", feature = "connect"))]
fn validate_reqwest_response_content_length(
    declared: Option<u64>,
    max_body_bytes: usize,
    label: &str,
) -> Result<(), BoundedHttpBodyError> {
    let max_body_bytes_u64 = u64::try_from(max_body_bytes).unwrap_or(u64::MAX);
    if declared.is_some_and(|declared| declared > max_body_bytes_u64) {
        return Err(BoundedHttpBodyError::Limit(format!(
            "{label} response Content-Length exceeds the {max_body_bytes}-byte limit"
        )));
    }
    Ok(())
}
#[cfg(any(feature = "app_api", feature = "connect"))]
fn extend_bounded_http_body(
    body: &mut Vec<u8>,
    chunk: Bytes,
    max_body_bytes: usize,
    label: &str,
) -> Result<(), BoundedHttpBodyError> {
    let next_len = body.len().checked_add(chunk.len()).ok_or_else(|| {
        BoundedHttpBodyError::Limit(format!("{label} response body length overflowed"))
    })?;
    if next_len > max_body_bytes {
        return Err(BoundedHttpBodyError::Limit(format!(
            "{label} response body exceeds the {max_body_bytes}-byte limit"
        )));
    }
    // Move a full, uniquely owned first frame directly into the snapshot.
    // A short slice can own a much larger allocation, so check the recovered
    // Vec's capacity before keeping it. Shared frames use the fallible copy.
    let owned;
    let chunk = if body.capacity() == 0 && chunk.is_unique() {
        owned = Vec::from(chunk);
        if owned.capacity() == next_len {
            *body = owned;
            return Ok(());
        }
        owned.as_slice()
    } else {
        chunk.as_ref()
    };
    if next_len > body.capacity() {
        // A retry can retain a small diagnostic beside the next response.
        // Keep its allocation inside the same limit as its visible bytes.
        let ceiling = if next_len <= TORII_PROXY_RETRYABLE_RETAINED_BODY_BYTES_V1 {
            max_body_bytes.min(TORII_PROXY_RETRYABLE_RETAINED_BODY_BYTES_V1)
        } else {
            max_body_bytes
        };
        let target = body.capacity().saturating_mul(2).clamp(next_len, ceiling);
        body.try_reserve_exact(target - body.len())
            .map_err(|error| {
                BoundedHttpBodyError::Allocation(format!(
                    "failed to reserve bounded {label} response body: {error}"
                ))
            })?;
    }
    body.extend_from_slice(chunk);
    Ok(())
}
/// Consume local frames as they arrive so fragmented bodies do not retain
/// a separate list of buffers while the final allocation is assembled.
#[cfg(feature = "connect")]
async fn collect_torii_proxy_body_bounded(body: Body, max_body_bytes: usize) -> Option<Vec<u8>> {
    let mut frames = body.into_data_stream();
    let mut collected = Vec::new();
    while let Some(frame) = frames.next().await {
        extend_bounded_http_body(&mut collected, frame.ok()?, max_body_bytes, "proxied").ok()?;
    }
    Some(collected)
}
/// Read one decoded HTTP response body without trusting `Content-Length`.
///
/// The declared length is only a fail-fast check; the streaming counter is the
/// authority because transfer/content decoding may expand the body.
#[cfg(any(feature = "app_api", feature = "connect"))]
async fn read_reqwest_response_body_bounded(
    response: &mut reqwest::Response,
    max_body_bytes: usize,
    label: &str,
) -> Result<Vec<u8>, BoundedHttpBodyError> {
    let declared = response.content_length();
    validate_reqwest_response_content_length(declared, max_body_bytes, label)?;
    let initial_capacity = declared
        .and_then(|declared| usize::try_from(declared).ok())
        .unwrap_or(0)
        .min(max_body_bytes)
        .min(16 * 1024);
    let mut body = Vec::new();
    body.try_reserve_exact(initial_capacity).map_err(|error| {
        BoundedHttpBodyError::Allocation(format!(
            "failed to reserve bounded {label} response body: {error}"
        ))
    })?;
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| BoundedHttpBodyError::transport(label, error))?
    {
        extend_bounded_http_body(&mut body, chunk, max_body_bytes, label)?;
    }
    Ok(body)
}
#[cfg(feature = "app_api")]
fn public_dataspace_upstream_response_body_limit(
    endpoint: ToriiReadEndpointV1,
    configured_max_bytes: usize,
) -> usize {
    if matches!(
        endpoint,
        ToriiReadEndpointV1::ContractViewPost | ToriiReadEndpointV1::ContractViewBatchPost
    ) {
        configured_max_bytes.min(routing::CONTRACT_CALL_SIMULATION_JSON_MAX_BYTES)
    } else {
        configured_max_bytes
    }
    .max(1)
}
#[cfg(feature = "connect")]
fn bounded_torii_proxy_headers(
    headers: &HeaderMap,
) -> Result<Vec<iroha_core::torii_proxy::ToriiProxyHeaderV1>, String> {
    if headers.len() > TORII_PROXY_MAX_HEADERS_V1 {
        return Err(format!(
            "proxied response contains more than {TORII_PROXY_MAX_HEADERS_V1} headers"
        ));
    }
    let mut bounded = Vec::new();
    bounded
        .try_reserve_exact(headers.len())
        .map_err(|_| "failed to reserve bounded proxied response headers".to_owned())?;
    let mut total_bytes = 0_usize;
    for (name, value) in headers {
        let name_len = name.as_str().len();
        let value_len = value.as_bytes().len();
        if name_len > TORII_PROXY_MAX_HEADER_NAME_BYTES_V1
            || value_len > TORII_PROXY_MAX_HEADER_VALUE_BYTES_V1
        {
            return Err("proxied response header exceeds its field limit".to_owned());
        }
        total_bytes = total_bytes
            .checked_add(name_len)
            .and_then(|bytes| bytes.checked_add(value_len))
            .filter(|bytes| *bytes <= TORII_PROXY_MAX_HEADER_BYTES_V1)
            .ok_or_else(|| "proxied response headers exceed their aggregate limit".to_owned())?;
        bounded.push(iroha_core::torii_proxy::ToriiProxyHeaderV1 {
            name: name.as_str().to_owned(),
            value: value.as_bytes().to_vec(),
        });
    }
    Ok(bounded)
}
#[cfg(feature = "connect")]
fn validate_torii_proxy_snapshot_bounds(
    snapshot: &ToriiProxyHttpResponseV1,
    max_body_bytes: usize,
) -> Result<(), String> {
    if snapshot.body.len() > max_body_bytes {
        return Err(format!(
            "proxied response body exceeds configured limit of {max_body_bytes} bytes"
        ));
    }
    if snapshot.headers.len() > TORII_PROXY_MAX_HEADERS_V1 {
        return Err(format!(
            "proxied response contains more than {TORII_PROXY_MAX_HEADERS_V1} headers"
        ));
    }
    let mut total_bytes = 0_usize;
    for header in &snapshot.headers {
        if header.name.len() > TORII_PROXY_MAX_HEADER_NAME_BYTES_V1
            || header.value.len() > TORII_PROXY_MAX_HEADER_VALUE_BYTES_V1
        {
            return Err("proxied response header exceeds its field limit".to_owned());
        }
        total_bytes = total_bytes
            .checked_add(header.name.len())
            .and_then(|bytes| bytes.checked_add(header.value.len()))
            .filter(|bytes| *bytes <= TORII_PROXY_MAX_HEADER_BYTES_V1)
            .ok_or_else(|| "proxied response headers exceed their aggregate limit".to_owned())?;
    }
    Ok(())
}
#[cfg(feature = "connect")]
fn torii_proxy_response_body_limit(app: &AppState, request: &ToriiProxyRequestKindV1) -> usize {
    match request {
        ToriiProxyRequestKindV1::HostedHttp(_) => app
            .soracloud_public_max_response_bytes
            .min(app.torii_proxy_max_response_bytes)
            .max(1),
        ToriiProxyRequestKindV1::SubmitTransaction { .. } => {
            TORII_PROXY_RETRYABLE_RETAINED_BODY_BYTES_V1
        }
        ToriiProxyRequestKindV1::SignedQuery { .. }
        | ToriiProxyRequestKindV1::SignedQueryRouteScan { .. } => {
            QueryFanoutMemoryEnvelope::for_body_admission(app.query_fanout_working_set_bytes)
                .map_or(1, |envelope| envelope.route_body_bytes.max(1))
        }
        ToriiProxyRequestKindV1::SignedQueryFanout { .. } => {
            QueryFanoutMemoryEnvelope::for_body_admission(app.query_fanout_working_set_bytes)
                .map_or(1, |envelope| envelope.final_body_bytes.max(1))
        }
        _ => app.torii_proxy_max_response_bytes.max(1),
    }
}
#[cfg(all(test, feature = "connect"))]
mod retained_retryable_snapshot_tests {
    use super::*;
    #[tokio::test]
    async fn torii_proxy_snapshot_reuses_owned_body_and_preserves_repeated_headers() {
        let bytes = vec![42_u8; 4096];
        let original = bytes.as_ptr();
        let mut response = Response::new(Body::from(bytes));
        *response.status_mut() = StatusCode::ACCEPTED;
        for value in ["first", "second"] {
            response
                .headers_mut()
                .append("x-test", HeaderValue::from_static(value));
        }
        let snapshot = response_to_torii_proxy_snapshot(response, 4096).await;
        assert_eq!(snapshot.status_code, StatusCode::ACCEPTED.as_u16());
        assert_eq!(snapshot.body.as_ptr(), original);
        assert_eq!(snapshot.body.len(), 4096);
        assert_eq!(snapshot.headers.len(), 2);
        assert_eq!(snapshot.headers[0].value, b"first");
        assert_eq!(snapshot.headers[1].value, b"second");
    }
    #[tokio::test]
    async fn torii_proxy_snapshot_drops_excess_backing_storage_and_checks_each_frame() {
        let mut slice = Bytes::from(vec![7_u8; 4096]);
        slice.truncate(3);
        let shared = Bytes::from(vec![8_u8; 2]);
        let frames = futures::stream::iter([Ok::<_, std::io::Error>(slice), Ok(shared.clone())]);
        let body = collect_torii_proxy_body_bounded(Body::from_stream(frames), 5)
            .await
            .expect("exact limit");
        assert_eq!(body, [7, 7, 7, 8, 8]);
        assert_eq!(body.capacity(), 5);
        assert_eq!(shared.as_ref(), &[8, 8]);

        let frames = futures::stream::iter([
            Ok::<_, std::io::Error>(Bytes::from_static(b"123")),
            Ok(Bytes::from_static(b"456")),
        ]);
        let response = Response::new(Body::from_stream(frames));
        let rejected = response_to_torii_proxy_snapshot(response, 5).await;
        assert_eq!(rejected.status_code, StatusCode::BAD_GATEWAY.as_u16());
        assert_eq!(rejected.body, b"proxi");
    }
    #[test]
    fn exact_diagnostic_is_preserved_and_overflow_is_replaced() {
        let exact = ToriiProxyHttpResponseV1 {
            status_code: StatusCode::SERVICE_UNAVAILABLE.as_u16(),
            headers: Vec::new(),
            body: vec![0x5a; TORII_PROXY_RETRYABLE_RETAINED_BODY_BYTES_V1],
        };
        assert_eq!(
            bound_retained_retryable_torii_proxy_snapshot(exact.clone()),
            exact
        );
        let overflow = ToriiProxyHttpResponseV1 {
            status_code: StatusCode::SERVICE_UNAVAILABLE.as_u16(),
            headers: vec![iroha_core::torii_proxy::ToriiProxyHeaderV1 {
                name: "content-length".to_owned(),
                value: b"65537".to_vec(),
            }],
            body: vec![0x5a; TORII_PROXY_RETRYABLE_RETAINED_BODY_BYTES_V1 + 1],
        };
        let bounded = bound_retained_retryable_torii_proxy_snapshot(overflow);
        assert_eq!(
            bounded.status_code,
            StatusCode::SERVICE_UNAVAILABLE.as_u16()
        );
        assert!(bounded.headers.is_empty());
        assert!(bounded.body.len() < TORII_PROXY_RETRYABLE_RETAINED_BODY_BYTES_V1);
    }
}
#[cfg(all(test, feature = "app_api"))]
mod bounded_reqwest_body_tests {
    use super::*;
    #[test]
    fn chunk_admission_accepts_exact_limit_and_rejects_max_plus_one() {
        let mut body = Vec::new();
        extend_bounded_http_body(&mut body, Bytes::from_static(b"abcd"), 8, "test")
            .expect("first bounded chunk");
        extend_bounded_http_body(&mut body, Bytes::from_static(b"efgh"), 8, "test")
            .expect("exact response limit");
        assert_eq!(body, b"abcdefgh");
        let error = extend_bounded_http_body(&mut body, Bytes::from_static(b"i"), 8, "test")
            .expect_err("response limit plus one must fail");
        assert!(error.is_limit());
        assert!(error.to_string().contains("8-byte limit"));
        assert_eq!(body, b"abcdefgh", "overflow must not mutate the body");
        validate_reqwest_response_content_length(Some(8), 8, "test")
            .expect("exact declared response limit");
        let declared_error = validate_reqwest_response_content_length(Some(9), 8, "test")
            .expect_err("declared response limit plus one must fail");
        assert!(declared_error.is_limit());
    }
    #[test]
    fn tiny_chunks_grow_geometrically_inside_the_route_and_retry_limits() {
        let mut body = Vec::new();
        let mut growths = 0;
        let limit = TORII_PROXY_RETRYABLE_RETAINED_BODY_BYTES_V1 + 3;
        for _ in 0..limit {
            let before = body.capacity();
            extend_bounded_http_body(&mut body, Bytes::from_static(b"x"), limit, "test")
                .expect("admitted byte");
            growths += usize::from(body.capacity() != before);
            assert!(body.capacity() <= limit);
            if body.len() <= TORII_PROXY_RETRYABLE_RETAINED_BODY_BYTES_V1 {
                assert!(body.capacity() <= TORII_PROXY_RETRYABLE_RETAINED_BODY_BYTES_V1);
            }
        }
        assert!(growths <= 18, "unexpected capacity changes: {growths}");
        assert_eq!(body.len(), limit);
    }
    #[tokio::test]
    async fn streaming_response_checks_the_actual_length_without_a_declared_size() {
        for limit in [4, 5] {
            let stream = futures::stream::iter([
                Ok::<_, std::io::Error>(Bytes::from_static(b"abc")),
                Ok(Bytes::from_static(b"de")),
            ]);
            let mut response = reqwest::Response::from(axum::http::Response::new(
                reqwest::Body::wrap_stream(stream),
            ));
            assert_eq!(response.content_length(), None);
            let result = read_reqwest_response_body_bounded(&mut response, limit, "test").await;
            if limit == 4 {
                assert!(result.expect_err("oversized stream").is_limit());
            } else {
                assert_eq!(result.expect("exact limit"), b"abcde");
            }
        }
    }
    #[test]
    fn transport_diagnostics_omit_the_upstream_url() {
        let response = axum::http::Response::builder()
            .status(StatusCode::BAD_GATEWAY)
            .body(Vec::new())
            .expect("test response");
        let error = reqwest::Response::from(response)
            .error_for_status()
            .expect_err("error status")
            .with_url(reqwest::Url::parse("https://example.invalid/lookup?q=private").unwrap());
        let message = BoundedHttpBodyError::transport("test", error).to_string();
        assert!(message.contains("failed to read test response body"));
        assert!(!message.contains("example.invalid"));
        assert!(!message.contains("private"));
    }
    #[tokio::test]
    async fn public_upstream_builder_error_omits_the_request_target() {
        let route = RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL);
        let request = torii_read_request(
            ToriiReadEndpointV1::DomainsList,
            ToriiFanoutRouteScopeV1::AllDataspaces,
            route,
            Vec::new(),
            Some("filter=private-query".to_owned()),
            Vec::new(),
        );
        // A relative URL fails in the request builder, before any network I/O.
        let response = execute_torii_read_via_public_dataspace_upstream(
            &tokio::sync::OnceCell::new(),
            "private-target",
            route,
            request,
            1024,
        )
        .await;
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let body = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        let error: ErrorEnvelope = norito::decode_from_bytes(&body).unwrap();
        assert_eq!(error.code, "route_unavailable");
        assert!(error.message.contains("public upstream for data space"));
        assert!(!error.message.contains("private-target"));
        assert!(!error.message.contains("private-query"));
    }
    #[tokio::test]
    async fn public_dataspace_upstream_reuses_connections_without_following_redirects() {
        use axum::extract::ConnectInfo;
        use std::net::SocketAddr;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let upstream = Router::new().route(
            "/v1/domains",
            axum::routing::get(|ConnectInfo(peer): ConnectInfo<SocketAddr>| async move {
                (
                    StatusCode::TEMPORARY_REDIRECT,
                    [("location", "/other")],
                    peer.to_string(),
                )
            }),
        );
        let server = axum::serve(
            listener,
            upstream.into_make_service_with_connect_info::<SocketAddr>(),
        );
        let reads = async {
            let client = tokio::sync::OnceCell::new();
            let route = RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL);
            let mut peers = Vec::new();
            for _ in 0..2 {
                let request = torii_read_request(
                    ToriiReadEndpointV1::DomainsList,
                    ToriiFanoutRouteScopeV1::AllDataspaces,
                    route,
                    Vec::new(),
                    None,
                    Vec::new(),
                );
                let response = execute_torii_read_via_public_dataspace_upstream(
                    &client, &url, route, request, 1024,
                )
                .await;
                assert_eq!(response.status(), StatusCode::TEMPORARY_REDIRECT);
                peers.push(
                    axum::body::to_bytes(response.into_body(), 1024)
                        .await
                        .unwrap(),
                );
            }
            assert!(!peers[0].is_empty());
            assert_eq!(peers[0], peers[1], "reuse the same TCP connection");
        };
        tokio::select! {
            result = server.into_future() => panic!("upstream stopped early: {result:?}"),
            () = reads => {}
        }
    }
    #[test]
    fn public_dataspace_contract_views_use_the_stricter_response_limit() {
        let configured = routing::CONTRACT_CALL_SIMULATION_JSON_MAX_BYTES * 2;
        assert_eq!(
            public_dataspace_upstream_response_body_limit(
                ToriiReadEndpointV1::ContractViewPost,
                configured,
            ),
            routing::CONTRACT_CALL_SIMULATION_JSON_MAX_BYTES
        );
        assert_eq!(
            public_dataspace_upstream_response_body_limit(
                ToriiReadEndpointV1::DomainsList,
                configured,
            ),
            configured
        );
        assert_eq!(
            public_dataspace_upstream_response_body_limit(ToriiReadEndpointV1::DomainsList, 0),
            1
        );
    }
}
