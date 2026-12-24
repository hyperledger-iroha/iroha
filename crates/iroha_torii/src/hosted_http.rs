//! Hosted Soracloud HTTP, from the public gateway to one tenant replica.
//!
//! The replica runs on this node or on the peer that hosts it. Both paths share the admission
//! lane, the size limits and the outcome type below, so a client sees the same contract wherever
//! the replica runs. `docs/hosted_http.md` describes that contract.

use std::net::IpAddr;

use axum::{
    body::{Body, Bytes, HttpBody as _},
    extract::State,
    http::{HeaderMap, HeaderName, HeaderValue, Method, Request, StatusCode, Uri, header},
    response::{IntoResponse as _, Response},
};
use http_body_util::BodyExt as _;
use iroha_core::soracloud_runtime::{
    SoracloudLocalReadRequest, SoracloudRuntimeExecutionError, SoracloudRuntimeExecutionErrorKind,
};
use iroha_crypto::Hash;
use iroha_torii_shared::{SORACLOUD_AFFINITY_HEADER, is_valid_soracloud_affinity};
use tokio::time::{Duration, Instant};

use super::{
    AppState, DEFAULT_ROUTE_TIMEOUT, HOSTED_HTTP_TARGET_HEADER, HyperTokioIo,
    ResolvedHostedHttpTarget, SharedAppState, canonicalize_soracloud_local_read_headers,
    execute_soracloud_local_read_off_reactor, limits, overwrite_soracloud_served_revision_headers,
    read_bounded_body, resolve_hosted_http_runtime_target, revalidate_hosted_http_target,
    rewrite_taira_mon_public_runtime_headers, sanitize_soracloud_public_runtime_headers, soracloud,
    soracloud_local_read_error_response, soracloud_local_read_request_commitment,
    soracloud_local_read_response, spawn_soracloud_hosted_connection_driver,
    tenant_gateway::{CommittedTenantResponse, PreflightWithoutTenant},
    tenant_lane::{ResponseBodyBounds, hold_in_response_body},
    torii_proxy_error_response,
};
use crate::BoundedBodyReadError;

/// Longest time from admission to the tenant's response headers, body upload included.
///
/// It is shorter than the outer route timer, so a slow tenant yields a typed outcome instead of
/// that timer's generic 408.
const HOSTED_HTTP_EXECUTION_TIMEOUT: Duration = DEFAULT_ROUTE_TIMEOUT;
/// Longest wait for the replica's loopback listener to accept a connection.
const HOSTED_HTTP_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

const REQUEST_INVALID: &str = "hosted_http_request_invalid";
const REQUEST_TOO_LARGE: &str = "hosted_http_request_too_large";
const REQUEST_TIMEOUT: &str = "hosted_http_request_timeout";
const NOT_DISPATCHED: &str = "hosted_http_not_dispatched";
const OUTCOME_UNKNOWN: &str = "hosted_http_outcome_unknown";
const RESPONSE_TOO_LARGE: &str = "hosted_http_response_too_large";
const STREAMING_UNSUPPORTED: &str = "hosted_http_streaming_unsupported";
const RESPONSE_INVALID: &str = "hosted_http_response_invalid";

/// Why Torii has no tenant response to return.
///
/// The variants answer the question a client has to decide on: may it send the request again?
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum HostedHttpFailure {
    /// The request itself is unacceptable. It was not dispatched, and repeating it will not help.
    Rejected(StatusCode, &'static str, String),
    /// No byte of the request reached a tenant. The client may send it again.
    NotDispatched(String),
    /// Torii handed the request to a tenant and has no complete answer. The tenant may have
    /// executed it, so Torii never repeats it and never advises the client to.
    MayHaveExecuted(String),
    /// The tenant executed the request, but its answer cannot be delivered.
    Undeliverable(UndeliverableResponse),
}

/// Why a complete tenant exchange cannot be passed on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UndeliverableResponse {
    /// The body is larger than every node passes on.
    TooLarge,
    /// The response is a stream, and the replica runs on another node.
    StreamThroughPeer,
    /// The response headers are malformed or too large, or the tenant switched protocols.
    Invalid,
}

impl From<SoracloudRuntimeExecutionError> for HostedHttpFailure {
    /// Convert an error that precedes dispatch.
    fn from(error: SoracloudRuntimeExecutionError) -> Self {
        match error.kind {
            SoracloudRuntimeExecutionErrorKind::InvalidRequest => {
                Self::Rejected(StatusCode::BAD_REQUEST, REQUEST_INVALID, error.message)
            }
            SoracloudRuntimeExecutionErrorKind::Unavailable
            | SoracloudRuntimeExecutionErrorKind::Conflict
            | SoracloudRuntimeExecutionErrorKind::Internal => Self::NotDispatched(error.message),
        }
    }
}

impl HostedHttpFailure {
    /// Build the one response each failure has, on every path.
    pub(crate) fn into_response(self) -> Response {
        let (status, code, message) = match self {
            Self::Rejected(status, code, message) => (status, code, message),
            Self::NotDispatched(message) => {
                (StatusCode::SERVICE_UNAVAILABLE, NOT_DISPATCHED, message)
            }
            Self::MayHaveExecuted(reason) => {
                iroha_logger::warn!(%reason, "hosted Soracloud request has an unknown outcome");
                (
                    StatusCode::GATEWAY_TIMEOUT,
                    OUTCOME_UNKNOWN,
                    "The application may have executed the request. Torii did not repeat it."
                        .to_owned(),
                )
            }
            Self::Undeliverable(reason) => {
                let (code, message) = match reason {
                    UndeliverableResponse::TooLarge => (
                        RESPONSE_TOO_LARGE,
                        "The application answered with a body larger than Torii delivers.",
                    ),
                    UndeliverableResponse::StreamThroughPeer => (
                        STREAMING_UNSUPPORTED,
                        "The application answered with a stream, and its replica runs on another node.",
                    ),
                    UndeliverableResponse::Invalid => (
                        RESPONSE_INVALID,
                        "The application answered with headers that Torii cannot deliver.",
                    ),
                };
                (StatusCode::BAD_GATEWAY, code, message.to_owned())
            }
        };
        torii_proxy_error_response(status, code, message)
    }
}

/// What decides which replica serves a client.
///
/// Replicas keep private disks, so one client's requests must keep meeting the same replica for
/// its reads to follow its writes. The method, path and query therefore take no part.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum HostedHttpAffinity {
    /// The key a client declared in [`SORACLOUD_AFFINITY_HEADER`].
    Declared(String),
    /// The effective client address, if there is one.
    Client(Option<IpAddr>),
}

impl HostedHttpAffinity {
    /// Read the declared key, or fall back to the effective client address.
    ///
    /// # Errors
    ///
    /// Refuses a duplicate or malformed key. Falling back would silently move the client to a
    /// different replica than the one it asked to keep.
    pub(crate) fn from_request(
        headers: &HeaderMap,
        client_ip: Option<IpAddr>,
    ) -> Result<Self, HostedHttpFailure> {
        let mut declared = headers.get_all(SORACLOUD_AFFINITY_HEADER).iter();
        let Some(value) = declared.next() else {
            return Ok(Self::Client(client_ip));
        };
        value
            .to_str()
            .ok()
            .filter(|value| is_valid_soracloud_affinity(value.as_bytes()))
            .filter(|_| declared.next().is_none())
            .map(|value| Self::Declared(value.to_owned()))
            .ok_or_else(|| {
                HostedHttpFailure::Rejected(
                    StatusCode::BAD_REQUEST,
                    REQUEST_INVALID,
                    format!(
                        "`{SORACLOUD_AFFINITY_HEADER}` must appear once with 1 to {} visible ASCII characters",
                        iroha_torii_shared::SORACLOUD_AFFINITY_MAX_BYTES
                    ),
                )
            })
    }

    /// Choose the one-based slot of `replicas` for this client of `service_name`.
    ///
    /// The choice covers every admitted slot, healthy or not. Leaving out an unhealthy replica
    /// would move the clients of the others to different disks.
    pub(crate) fn slot(&self, service_name: &str, replicas: u16) -> u16 {
        let digest = self.digest(service_name);
        u16::from_le_bytes([digest[0], digest[1]]) % replicas.max(1) + 1
    }

    /// Hash the key for `service_name`, independent of any enclosing decoder's layout.
    pub(crate) fn digest(&self, service_name: &str) -> [u8; 32] {
        let (kind, key) = match self {
            Self::Declared(key) => ("declared", key.clone()),
            Self::Client(address) => (
                "client",
                address.map(|ip| ip.to_string()).unwrap_or_default(),
            ),
        };
        let payload = norito::encode_canonical(&(
            "iroha.soracloud.hosted-http.affinity.v1",
            service_name,
            kind,
            key,
        ))
        .expect("a tuple of strings has a canonical encoding");
        *blake3::hash(&payload).as_bytes()
    }
}

/// The body limits that every node applies, wherever the replica runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct HostedHttpLimits {
    /// Largest request body.
    pub(crate) request_bytes: usize,
    /// Largest response body.
    pub(crate) response_bytes: usize,
}

impl HostedHttpLimits {
    /// Combine the configured limits with what one peer message can carry.
    ///
    /// A client cannot tell which node hosts its replica, so a local replica gets no larger
    /// limit than a remote one.
    pub(crate) fn of(app: &AppState) -> Self {
        let carried = carrier_body_limit(app)
            .min(app.torii_proxy_max_response_bytes)
            .max(1);
        Self {
            request_bytes: usize::try_from(app.soracloud_hosted_http.max_request_bytes.get())
                .unwrap_or(usize::MAX)
                .clamp(1, carried),
            response_bytes: app.soracloud_public_max_response_bytes.clamp(1, carried),
        }
    }
}

#[cfg(feature = "connect")]
fn carrier_body_limit(app: &AppState) -> usize {
    app.p2p
        .as_ref()
        .map_or(usize::MAX, super::torii_proxy_p2p_carrier_body_limit)
}
#[cfg(not(feature = "connect"))]
fn carrier_body_limit(_app: &AppState) -> usize {
    usize::MAX
}

/// One request as the tenant boundary receives it, from this node's gateway or from a peer's.
pub(crate) struct TenantRequest {
    pub(crate) method: Method,
    pub(crate) query: Option<String>,
    /// End-to-end headers. The tenant boundary sanitizes them again.
    pub(crate) headers: HeaderMap,
    pub(crate) body: Bytes,
    /// Effective client address that the gateway determined.
    pub(crate) client_ip: Option<IpAddr>,
    /// When the request has to have an outcome.
    pub(crate) deadline: Instant,
}

impl TenantRequest {
    /// Project the headers that the tenant receives.
    ///
    /// The tenant's listener is a loopback socket, so without Torii's forwarding headers an
    /// application could not tell its public origin or its client. Values sent by the client
    /// are removed first.
    fn tenant_headers(
        &self,
        target: &ResolvedHostedHttpTarget,
    ) -> Result<HeaderMap, HostedHttpFailure> {
        let mut headers = sanitize_soracloud_public_runtime_headers(&self.headers)?;
        let host = headers.remove(header::HOST);
        // The listener's authority and the body's length are set for the tenant connection.
        headers.remove(header::CONTENT_LENGTH);
        if let Some(host) = host {
            headers.insert(HeaderName::from_static("x-forwarded-host"), host);
        }
        headers.insert(
            HeaderName::from_static("x-forwarded-proto"),
            HeaderValue::from_static(target.public_scheme),
        );
        if let Some(address) = self
            .client_ip
            .and_then(|address| HeaderValue::from_str(&address.to_string()).ok())
        {
            headers.insert(
                HeaderName::from_static(limits::FORWARDED_FOR_HEADER),
                address,
            );
        }
        Ok(headers)
    }
}

/// Send one request to the replica on this node and return its response as Torii delivers it.
///
/// The returned response carries the served-revision headers and the target commitment. Its body
/// still streams from the tenant.
///
/// # Errors
///
/// Every failure states whether the tenant may have executed the request.
pub(crate) async fn dispatch_to_local_tenant(
    app: &SharedAppState,
    request: TenantRequest,
    target: &ResolvedHostedHttpTarget,
) -> Result<Response, HostedHttpFailure> {
    struct AbortConnectionOnDrop(tokio::task::JoinHandle<std::thread::Result<()>>);
    impl Drop for AbortConnectionOnDrop {
        fn drop(&mut self) {
            self.0.abort();
        }
    }

    let service = format!(
        "hosted Soracloud service `{}` revision `{}` replica {}",
        target.route_match.service_name, target.route_match.service_version, target.replica_slot
    );
    let refused = |reason: &str| HostedHttpFailure::NotDispatched(format!("{service} {reason}"));
    let listener = target
        .local_listen_base_url
        .as_deref()
        .and_then(|url| reqwest::Url::parse(url).ok())
        .filter(|url| url.scheme() == "http")
        .ok_or_else(|| refused("has no usable local listener"))?;
    let (Some(host), Some(port)) = (listener.host_str(), listener.port_or_known_default()) else {
        return Err(refused("has no usable local listener"));
    };
    // The application gets the exact bytes its client sent, since it may check a signature over
    // them. Both parts were parsed as a request target before.
    let path = &target.route_match.request_path;
    let path_and_query = match request.query.as_deref() {
        Some(query) => format!("{path}?{query}"),
        None => path.clone(),
    };
    let authority = match listener.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    };
    let headers = request.tenant_headers(target)?;
    let mut builder = Request::builder()
        .method(request.method.clone())
        .uri(path_and_query)
        .header(header::HOST, authority);
    for (name, value) in &headers {
        builder = builder.header(name, value);
    }
    let tenant_request = builder
        .body(http_body_util::Full::new(request.body))
        .map_err(|error| {
            HostedHttpFailure::Rejected(
                StatusCode::BAD_REQUEST,
                REQUEST_INVALID,
                format!("the request cannot be sent to the application: {error}"),
            )
        })?;

    let connect_deadline = request
        .deadline
        .min(Instant::now() + HOSTED_HTTP_CONNECT_TIMEOUT);
    let address = (host.trim_start_matches('[').trim_end_matches(']'), port);
    let (mut sender, connection) = tokio::time::timeout_at(connect_deadline, async {
        let stream = tokio::net::TcpStream::connect(address)
            .await
            .map_err(|error| error.to_string())?;
        hyper::client::conn::http1::handshake(HyperTokioIo(stream))
            .await
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|_| refused("did not accept a connection in time"))?
    .map_err(|error| refused(&format!("refused a connection: {error}")))?;
    // Cancellation must also close a connection that awaits response headers.
    let connection_guard =
        AbortConnectionOnDrop(spawn_soracloud_hosted_connection_driver(connection));
    // No state lock spans I/O, so check the target again just before the connection receives any
    // application bytes. After this point the tenant's answer stands, whatever the ledger does.
    revalidate_hosted_http_target(app, target)?;
    let response =
        tokio::time::timeout_at(request.deadline, sender.try_send_request(tenant_request))
            .await
            .map_err(|_| {
                HostedHttpFailure::MayHaveExecuted(format!("{service} did not answer in time"))
            })?
            .map_err(|mut error| {
                // Hyper returns the request only if no part of it was written.
                if error.take_message().is_some() {
                    refused(&format!("closed its connection: {}", error.error()))
                } else {
                    HostedHttpFailure::MayHaveExecuted(format!(
                        "{service} closed its connection before answering: {}",
                        error.error()
                    ))
                }
            })?;

    let (parts, body) = response.into_parts();
    if parts.status.is_informational() {
        return Err(HostedHttpFailure::Undeliverable(
            UndeliverableResponse::Invalid,
        ));
    }
    let mut length = body.size_hint().exact();
    if length.is_some_and(|length| length > HostedHttpLimits::of(app).response_bytes as u64) {
        return Err(HostedHttpFailure::Undeliverable(
            UndeliverableResponse::TooLarge,
        ));
    }
    if request.method == Method::HEAD {
        // The length of the body that a `GET` would return, unless other framing contradicts it.
        length = declared_length(&parts.headers)
            .filter(|_| !parts.headers.contains_key(header::TRANSFER_ENCODING));
    }
    // Start from an empty response. The version and extensions of the tenant's connection do not
    // apply to the client's: an HTTP/1.0 response, for example, would present a cut body as complete.
    let mut response = Response::new(Body::new(body.map_frame(move |frame| {
        let _connection_guard = &connection_guard;
        frame
    })));
    *response.status_mut() = parts.status;
    *response.headers_mut() = sanitize_soracloud_public_runtime_headers(&parts.headers)
        .map_err(|_| HostedHttpFailure::Undeliverable(UndeliverableResponse::Invalid))?;
    frame_tenant_response(&mut response, &request.method, length);
    overwrite_soracloud_served_revision_headers(&mut response, target)
        .map_err(|_| HostedHttpFailure::Undeliverable(UndeliverableResponse::Invalid))?;
    // A peer envelope bounds the header section. Apply that bound here so that it does not
    // depend on where the replica runs. A peer that has read the whole body also adds its length,
    // so count that field even where it is still unknown.
    #[cfg(feature = "connect")]
    {
        let mut headers = response.headers().clone();
        headers
            .entry(header::CONTENT_LENGTH)
            .or_insert_with(|| HeaderValue::from(HostedHttpLimits::of(app).response_bytes));
        super::bounded_torii_proxy_headers(&headers)
            .map_err(|_| HostedHttpFailure::Undeliverable(UndeliverableResponse::Invalid))?;
    }
    Ok(response)
}

fn declared_length(headers: &HeaderMap) -> Option<u64> {
    let mut lengths = headers.get_all(header::CONTENT_LENGTH).iter();
    let length = lengths.next()?.to_str().ok()?.parse().ok()?;
    lengths.next().is_none().then_some(length)
}

/// Replace the tenant's framing with Torii's own.
///
/// `length` is the length of the body, or for `HEAD` of the body that a `GET` would return. A
/// tenant can send a chunked body and a length that contradicts it. Passed on, that length would
/// make the client read the rest of the body as the next response on its connection, and that
/// response could imitate any route of this node.
fn frame_tenant_response(response: &mut Response, method: &Method, length: Option<u64>) {
    // These statuses never have a body, and a length would describe something else.
    let is_bodiless = matches!(
        response.status(),
        StatusCode::NO_CONTENT | StatusCode::NOT_MODIFIED
    );
    let length = length.filter(|_| !is_bodiless);
    let headers = response.headers_mut();
    headers.remove(header::CONTENT_LENGTH);
    if let Some(length) = length {
        headers.insert(header::CONTENT_LENGTH, HeaderValue::from(length));
    }
    if is_bodiless || method == Method::HEAD {
        *response.body_mut() = if length.is_some() {
            Body::empty()
        } else {
            // The router gives a response without a length the exact length of its body. That
            // would be zero, which is not what a `GET` returns. A stream has no exact length.
            Body::from_stream(futures::stream::empty::<
                Result<Bytes, std::convert::Infallible>,
            >())
        };
    }
}

/// The host that the client named, exactly as Torii may repeat it to an application.
///
/// Applications build links from the forwarded host, so user information, a port that is not a
/// number or a second `Host` must not pass as part of it.
fn public_authority(headers: &HeaderMap) -> Result<Option<HeaderValue>, HostedHttpFailure> {
    let mut hosts = headers.get_all(header::HOST).iter();
    let Some(host) = hosts.next() else {
        return Ok(None);
    };
    let is_authority = host
        .to_str()
        .ok()
        .and_then(|value| value.parse::<axum::http::uri::Authority>().ok())
        .is_some_and(|authority| {
            // Only a port may surround the host. User information would precede it.
            match authority.as_str().strip_prefix(authority.host()) {
                Some("") => true,
                Some(port) => port.strip_prefix(':').is_some_and(|port| {
                    port.bytes().all(|byte| byte.is_ascii_digit()) && port.parse::<u16>().is_ok()
                }),
                None => false,
            }
        });
    if !is_authority || hosts.next().is_some() {
        return Err(HostedHttpFailure::Rejected(
            StatusCode::BAD_REQUEST,
            REQUEST_INVALID,
            "`Host` must appear once and name a host with an optional port".to_owned(),
        ));
    }
    Ok(Some(host.clone()))
}

/// Finish the gateway's side of a tenant response.
fn commit_tenant_response(mut response: Response) -> Response {
    response.headers_mut().remove(HOSTED_HTTP_TARGET_HEADER);
    response.extensions_mut().insert(CommittedTenantResponse);
    response
}

/// Serve one admitted public request from the replica chosen for its client.
pub(crate) async fn serve_hosted_http(
    app: &SharedAppState,
    route_match: &soracloud::HostedHttpRouteMatch,
    affinity: &HostedHttpAffinity,
    request: TenantRequest,
) -> Response {
    // Like the response bound, this one must not depend on where the replica runs.
    #[cfg(feature = "connect")]
    if super::bounded_torii_proxy_headers(&request.headers).is_err() {
        return HostedHttpFailure::Rejected(
            StatusCode::REQUEST_HEADER_FIELDS_TOO_LARGE,
            REQUEST_TOO_LARGE,
            "the request headers are too many or too large".to_owned(),
        )
        .into_response();
    }
    let target = match resolve_hosted_http_runtime_target(
        app,
        route_match,
        affinity,
        &request.method,
        &request.body,
    ) {
        Ok(target) => target,
        Err(error) => return HostedHttpFailure::from(error).into_response(),
    };
    let outcome = if target.local_listen_base_url.is_some() {
        dispatch_to_local_tenant(app, request, &target).await
    } else {
        dispatch_through_peer(app, request, &target).await
    };
    match outcome {
        Ok(response) => commit_tenant_response(response),
        Err(failure) => failure.into_response(),
    }
}

#[cfg(not(feature = "connect"))]
async fn dispatch_through_peer(
    _app: &SharedAppState,
    _request: TenantRequest,
    _target: &ResolvedHostedHttpTarget,
) -> Result<Response, HostedHttpFailure> {
    Err(HostedHttpFailure::NotDispatched(
        "the replica runs on another node, and this build has no peer transport".to_owned(),
    ))
}

/// Execute one request at the gateway: admission first, then the body, then the application.
pub(crate) async fn execute_soracloud_public_runtime_request(
    app: SharedAppState,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    remote_ip: IpAddr,
    body: Body,
) -> Response {
    let deadline = Instant::now() + HOSTED_HTTP_EXECUTION_TIMEOUT;
    let client_ip = limits::effective_remote_ip(&headers, Some(remote_ip));
    let affinity = match HostedHttpAffinity::from_request(&headers, client_ip) {
        Ok(affinity) => affinity,
        Err(failure) => return failure.into_response(),
    };
    let public_host = match public_authority(&headers) {
        Ok(host) => host,
        Err(failure) => return failure.into_response(),
    };
    let headers = match rewrite_taira_mon_public_runtime_headers(&app, &headers) {
        Ok(headers) => headers,
        Err(response) => return response,
    };
    let rate_key = limits::key_from_headers(
        &headers,
        Some(remote_ip),
        Some("v1/soracloud/public-runtime"),
        None,
    );
    if !app.soracloud_public_rate_limiter.allow(&rate_key).await {
        let mut response = torii_proxy_error_response(
            StatusCode::TOO_MANY_REQUESTS,
            "soracloud_public_rate_limited",
            "Soracloud public runtime rate limit exceeded",
        );
        response
            .headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
        return response;
    }
    // Hold a permit before reading any body, so waiting uploads are bounded too.
    let Some(slot) = app.soracloud_public_lane.try_enter(client_ip) else {
        return public_lane_busy("Soracloud public runtime is busy");
    };
    let host = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    let route_match = match soracloud::resolve_public_route(&app, host, method.as_str(), uri.path())
    {
        // An upgrade can restore this service, so it has to judge its preflights itself. Torii's
        // approval would stay in the browser and permit what the application then refuses.
        Some(soracloud::PublicRouteMatch::Inactive(service)) => {
            return HostedHttpFailure::NotDispatched(format!(
                "Soracloud service `{service}` owns this path but cannot serve it now"
            ))
            .into_response();
        }
        Some(soracloud::PublicRouteMatch::OrderedMailbox(_)) => {
            // Preserve the route reservation even when a less specific HTTP route exists.
            // TODO: submit a ledger transaction once Core can verify its effect certificate.
            return torii_proxy_error_response(
                StatusCode::NOT_IMPLEMENTED,
                "ordered_mailbox_disabled",
                "Ordered service updates cannot be committed. No message was enqueued.",
            );
        }
        Some(soracloud::PublicRouteMatch::Unserved(_)) | None => {
            let mut refusal = StatusCode::NOT_FOUND.into_response();
            if method == Method::OPTIONS {
                refusal.extensions_mut().insert(PreflightWithoutTenant);
            }
            return refusal;
        }
        Some(route_match) => route_match,
    };
    let service_name = match &route_match {
        soracloud::PublicRouteMatch::HostedHttp(route) => &route.service_name,
        soracloud::PublicRouteMatch::LocalRead(route) => &route.service_name,
        soracloud::PublicRouteMatch::OrderedMailbox(route) => &route.service_name,
        soracloud::PublicRouteMatch::Inactive(service)
        | soracloud::PublicRouteMatch::Unserved(service) => service,
    };
    let Some(permit) = app.soracloud_public_lane.try_claim(slot, service_name) else {
        return public_lane_busy("this Soracloud service has too many open requests");
    };
    // Authentication, rate identity, and routing consume platform headers before
    // this projection. Tenant runtimes receive only end-to-end application data.
    let mut headers = match sanitize_soracloud_public_runtime_headers(&headers) {
        Ok(headers) => headers,
        Err(error) => return HostedHttpFailure::from(error).into_response(),
    };
    let body = match read_public_body(&app, &headers, body, deadline).await {
        Ok(body) => body,
        Err(failure) => return failure.into_response(),
    };
    match route_match {
        soracloud::PublicRouteMatch::HostedHttp(route) => {
            // An alias selects the route. The application sees the host its client used.
            if let Some(host) = public_host {
                headers.insert(header::HOST, host);
            }
            let request = TenantRequest {
                method,
                query: uri.query().map(ToOwned::to_owned),
                headers,
                body,
                client_ip,
                deadline,
            };
            let response = serve_hosted_http(&app, &route, &affinity, request).await;
            hold_in_response_body(
                response,
                permit,
                ResponseBodyBounds {
                    max_bytes: HostedHttpLimits::of(&app).response_bytes,
                    hold: app.soracloud_hosted_http.body_hold_timeout,
                },
            )
        }
        soracloud::PublicRouteMatch::LocalRead(route) => {
            execute_local_read(&app, route, &method, &uri, &headers, &body).await
        }
        soracloud::PublicRouteMatch::OrderedMailbox(_)
        | soracloud::PublicRouteMatch::Inactive(_)
        | soracloud::PublicRouteMatch::Unserved(_) => {
            unreachable!("these matches returned before the body was read")
        }
    }
}

fn public_lane_busy(message: &'static str) -> Response {
    torii_proxy_error_response(
        StatusCode::SERVICE_UNAVAILABLE,
        "soracloud_public_busy",
        message,
    )
}

async fn read_public_body(
    app: &AppState,
    headers: &HeaderMap,
    body: Body,
    deadline: Instant,
) -> Result<Bytes, HostedHttpFailure> {
    let limit = HostedHttpLimits::of(app).request_bytes;
    let too_large = || {
        HostedHttpFailure::Rejected(
            StatusCode::PAYLOAD_TOO_LARGE,
            REQUEST_TOO_LARGE,
            format!("the request body exceeds {limit} bytes"),
        )
    };
    if declared_length(headers).is_some_and(|length| length > limit as u64) {
        return Err(too_large());
    }
    let read_deadline = deadline.min(Instant::now() + app.soracloud_hosted_http.body_read_timeout);
    read_bounded_body(body, limit, read_deadline)
        .await
        .map_err(|error| match error {
            BoundedBodyReadError::TooLarge => too_large(),
            BoundedBodyReadError::TimedOut => HostedHttpFailure::Rejected(
                StatusCode::REQUEST_TIMEOUT,
                REQUEST_TIMEOUT,
                "the request body did not arrive in time".to_owned(),
            ),
            BoundedBodyReadError::Interrupted(error) => HostedHttpFailure::Rejected(
                StatusCode::BAD_REQUEST,
                REQUEST_INVALID,
                format!("the request body ended early or was malformed: {error}"),
            ),
        })
}

async fn execute_local_read(
    app: &SharedAppState,
    route: soracloud::LocalReadRouteMatch,
    method: &Method,
    uri: &Uri,
    headers: &HeaderMap,
    body: &Bytes,
) -> Response {
    let (observed_height, observed_block_hash) = {
        let state_view = app.state.view();
        (
            u64::try_from(state_view.height()).unwrap_or(u64::MAX),
            state_view.latest_block_hash().map(Hash::from),
        )
    };
    let mut request = SoracloudLocalReadRequest {
        observed_height,
        observed_block_hash,
        service_name: route.service_name,
        service_version: route.service_version,
        handler_name: route.handler_name,
        handler_class: route.handler_class,
        request_method: method.as_str().to_owned(),
        request_path: uri.path().to_owned(),
        handler_path: route.handler_path,
        request_query: uri.query().map(ToOwned::to_owned),
        request_headers: canonicalize_soracloud_local_read_headers(headers),
        request_body: body.to_vec(),
        request_commitment: Hash::new(b""),
    };
    request.request_commitment = soracloud_local_read_request_commitment(&request);
    let execution = match app.soracloud_runtime.as_ref() {
        Some(runtime) => {
            execute_soracloud_local_read_off_reactor(std::sync::Arc::clone(runtime), request).await
        }
        None => Err(SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Unavailable,
            "Soracloud runtime is unavailable on this ingress node",
        )),
    };
    match execution {
        Ok(response) => soracloud_local_read_response(response),
        Err(error) => soracloud_local_read_error_response(error),
    }
}

/// Axum entry point of the public gateway. The body stays unread until admission succeeds.
pub(crate) async fn handler_soracloud_public_local_read(
    State(app): State<SharedAppState>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    body: Body,
) -> Response {
    execute_soracloud_public_runtime_request(app, method, uri, headers, remote.ip(), body).await
}

#[cfg(feature = "connect")]
mod peer;
#[cfg(feature = "connect")]
use peer::dispatch_through_peer;
#[cfg(feature = "connect")]
pub(crate) use peer::execute_for_peer;

#[cfg(test)]
mod tests;
