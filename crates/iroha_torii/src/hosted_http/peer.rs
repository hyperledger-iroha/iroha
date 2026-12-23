//! The peer transport of hosted HTTP: one bounded, buffered exchange with the hosting node.
//!
//! A peer message carries a whole response, so a stream cannot pass. The hosting node reads the
//! tenant's body within the byte limit and `proxy_body_timeout`, and otherwise answers with the
//! specific reason instead of a truncated body.

use std::sync::Arc;

use iroha_core::torii_proxy::{
    ToriiHostedHttpProxyRequestV1, ToriiProxyHeaderV1, ToriiProxyHttpResponseV1,
    ToriiProxyRequestKindV1, ToriiProxyRequestV1,
};
use iroha_model_base::peer::PeerId;

use super::*;
use crate::{
    ToriiProxyAttemptError, execute_torii_proxy_request_via_peer,
    hosted_http_ingress_is_registered, hosted_http_peer_obstacle,
    mark_torii_proxy_request_completed, new_torii_proxy_request,
    panic_recovery::{join_recoverable, spawn_joined_recoverable},
    require_hosted_http_proxy_commitment, resolve_exact_hosted_http_runtime_target,
    soracloud_public_runtime_headers_to_torii_proxy_headers,
    tenant_lane::PeerLanePermit,
    torii_proxy_headers_to_header_map, torii_proxy_now_unix_ms, torii_proxy_snapshot_to_response,
    validate_soracloud_served_revision_headers,
};

/// Send one request to the node that hosts the selected replica.
///
/// One exact assignment has one node, so there is nothing to retry: a second attempt could only
/// execute the request twice.
pub(super) async fn dispatch_through_peer(
    app: &SharedAppState,
    request: TenantRequest,
    target: &ResolvedHostedHttpTarget,
) -> Result<Response, HostedHttpFailure> {
    let route = &target.route_match;
    let method = request.method.clone();
    let refused = |reason: &str| {
        HostedHttpFailure::NotDispatched(format!(
            "the node that hosts replica {} of `{}` {reason}",
            target.replica_slot, route.service_name
        ))
    };
    let is_registered = hosted_http_ingress_is_registered(app, &app.state.view());
    if let Some(obstacle) = hosted_http_peer_obstacle(app, is_registered, &target.assigned_peer_id)
    {
        return Err(refused(&format!("cannot be used: {obstacle}")));
    }
    let permit = app
        .soracloud_forward_lane
        .try_acquire(
            &target.assigned_peer_id,
            request.client_ip,
            &route.service_name,
        )
        .ok_or_else(|| {
            refused(
                "cannot be used: this node has the most open requests there that it allows one client, one service, one peer or all of them",
            )
        })?;
    let mut headers = soracloud_public_runtime_headers_to_torii_proxy_headers(&request.headers)?;
    headers.push(ToriiProxyHeaderV1 {
        name: HOSTED_HTTP_TARGET_HEADER.to_owned(),
        value: target.commitment.as_bytes().to_vec(),
    });
    let mut proxied = new_torii_proxy_request(
        app,
        ToriiProxyRequestKindV1::HostedHttp(ToriiHostedHttpProxyRequestV1 {
            service_name: route.service_name.clone(),
            service_version: route.service_version.clone(),
            replica_slot: target.replica_slot,
            request_path: route.request_path.clone(),
            method: request.method.as_str().to_owned(),
            query_string: request.query,
            headers,
            body: request.body.to_vec(),
            remote_ip: request.client_ip.map(|ip| ip.to_string()),
        }),
    )
    .map_err(|_| refused("cannot be reached, because this node has no peer identity"))?;
    // The hosting node must stop before this one does, or its answer has no reader.
    let remaining = request.deadline.saturating_duration_since(Instant::now());
    proxied.deadline_unix_ms = torii_proxy_now_unix_ms()
        .ok()
        .and_then(|now| now.checked_add(u64::try_from(remaining.as_millis()).ok()?))
        .ok_or_else(|| refused("cannot be given a deadline"))?;
    revalidate_hosted_http_target(app, target)?;
    let exchange = spawn_joined_recoverable(exchange_with_peer(
        Arc::clone(app),
        target.assigned_peer_id.clone(),
        proxied,
        permit,
    ));
    let outcome = join_recoverable(exchange).await.map_err(|error| {
        HostedHttpFailure::MayHaveExecuted(format!(
            "the exchange with the hosting node failed: {error}"
        ))
    })?;
    let snapshot = outcome.map_err(|error| {
        if error.may_have_reached_authority() {
            return HostedHttpFailure::MayHaveExecuted(error.to_string());
        }
        iroha_logger::warn!(
            peer_id = %target.assigned_peer_id,
            service_name = %route.service_name,
            replica_slot = target.replica_slot,
            %error,
            "hosted Soracloud request was not sent to its hosting node"
        );
        refused("could not accept the request")
    })?;
    read_peer_answer(snapshot, target, &method)
}

/// Own one exchange with the hosting node until it has an outcome.
///
/// The handler of a client that goes away is dropped, but the tenant keeps running and keeps its
/// place at the hosting node. This task therefore owns the permit. Otherwise a client could open
/// and drop requests without end, and take every place that the hosting node has for this node.
///
/// The request's deadline ends the exchange. So does shutdown, after which no worker delivers the
/// answer. The lane bounds how many of these tasks exist.
///
/// TODO: tell the hosting node when the client goes away, so that both places are free sooner.
async fn exchange_with_peer(
    app: SharedAppState,
    peer_id: PeerId,
    request: ToriiProxyRequestV1,
    _permit: PeerLanePermit,
) -> Result<ToriiProxyHttpResponseV1, ToriiProxyAttemptError> {
    let request_id = request.request_id;
    let outcome = tokio::select! {
        biased;
        () = app.shutdown_signal.receive() => Err(ToriiProxyAttemptError::after_dispatch(
            "this node is shutting down",
        )),
        outcome = execute_torii_proxy_request_via_peer(&app, peer_id, Arc::new(request)) => outcome,
    };
    mark_torii_proxy_request_completed(&app, request_id).await;
    outcome
}

/// Decide what the hosting node's answer means.
///
/// A target commitment marks a tenant response. Without one, the answer is the hosting node's own
/// refusal, and only a known reject code proves that the tenant never saw the request. Tenants
/// cannot imitate either, because the hosting node removes `x-iroha-*` from what they send.
pub(super) fn read_peer_answer(
    snapshot: ToriiProxyHttpResponseV1,
    target: &ResolvedHostedHttpTarget,
    method: &Method,
) -> Result<Response, HostedHttpFailure> {
    if snapshot
        .headers
        .iter()
        .any(|header| header.name.eq_ignore_ascii_case(HOSTED_HTTP_TARGET_HEADER))
    {
        let unproven = |error: SoracloudRuntimeExecutionError| {
            HostedHttpFailure::MayHaveExecuted(error.message)
        };
        require_hosted_http_proxy_commitment(&snapshot.headers, target).map_err(unproven)?;
        let mut response = torii_proxy_snapshot_to_response(snapshot);
        validate_soracloud_served_revision_headers(&response, target).map_err(unproven)?;
        if response.status().is_informational() {
            return Err(HostedHttpFailure::Undeliverable(
                UndeliverableResponse::Invalid,
            ));
        }
        // Apply the tenant boundary here too, so that a faulty hosting node cannot add
        // connection-scoped or Torii-owned fields, or a length that its body contradicts.
        *response.headers_mut() = sanitize_soracloud_public_runtime_headers(response.headers())
            .map_err(|_| HostedHttpFailure::Undeliverable(UndeliverableResponse::Invalid))?;
        let length = if method == Method::HEAD {
            declared_length(response.headers())
        } else {
            response.body().size_hint().exact()
        };
        frame_tenant_response(&mut response, method, length);
        overwrite_soracloud_served_revision_headers(&mut response, target)
            .map_err(|_| HostedHttpFailure::Undeliverable(UndeliverableResponse::Invalid))?;
        return Ok(response);
    }
    let mut codes = snapshot
        .headers
        .iter()
        .filter(|header| header.name.eq_ignore_ascii_case("x-iroha-reject-code"))
        .map(|header| header.value.as_slice());
    let code = codes
        .next()
        .filter(|_| codes.next().is_none())
        .and_then(|code| std::str::from_utf8(code).ok())
        .unwrap_or_default();
    Err(match code {
        NOT_DISPATCHED | "proxy_capacity_exceeded" | "untrusted_proxy_ingress" => {
            HostedHttpFailure::NotDispatched(format!(
                "the node that hosts replica {} of `{}` refused the request: {code}",
                target.replica_slot, target.route_match.service_name
            ))
        }
        // The same request would be refused again, so do not advise the client to repeat it.
        REQUEST_INVALID | "invalid_proxy_request" => HostedHttpFailure::Rejected(
            StatusCode::BAD_REQUEST,
            REQUEST_INVALID,
            format!(
                "the node that hosts replica {} of `{}` found the request invalid: {code}",
                target.replica_slot, target.route_match.service_name
            ),
        ),
        REQUEST_TOO_LARGE => HostedHttpFailure::Rejected(
            StatusCode::PAYLOAD_TOO_LARGE,
            REQUEST_TOO_LARGE,
            "the request body exceeds the hosting node's limit".to_owned(),
        ),
        RESPONSE_TOO_LARGE => HostedHttpFailure::Undeliverable(UndeliverableResponse::TooLarge),
        STREAMING_UNSUPPORTED => {
            HostedHttpFailure::Undeliverable(UndeliverableResponse::StreamThroughPeer)
        }
        RESPONSE_INVALID => HostedHttpFailure::Undeliverable(UndeliverableResponse::Invalid),
        _ => HostedHttpFailure::MayHaveExecuted(format!(
            "the hosting node answered with status {} and no tenant commitment",
            snapshot.status_code
        )),
    })
}

/// Execute one request that another node's gateway admitted for a replica on this node.
///
/// The caller has authenticated the sender. The response is either a committed tenant response
/// with a complete body, or a typed failure.
pub(crate) async fn execute_for_peer(
    app: &SharedAppState,
    request: ToriiHostedHttpProxyRequestV1,
    deadline: Instant,
) -> Response {
    crate::panic_recovery::catch_async_recoverable(execute(app, request, deadline))
        .await
        .unwrap_or_else(|_| {
            Err(HostedHttpFailure::MayHaveExecuted(
                "the hosting node failed while it executed the request".to_owned(),
            ))
        })
        .unwrap_or_else(HostedHttpFailure::into_response)
}

async fn execute(
    app: &SharedAppState,
    request: ToriiHostedHttpProxyRequestV1,
    deadline: Instant,
) -> Result<Response, HostedHttpFailure> {
    let invalid = |reason: String| {
        HostedHttpFailure::Rejected(StatusCode::BAD_REQUEST, REQUEST_INVALID, reason)
    };
    let limits = HostedHttpLimits::of(app);
    if request.body.len() > limits.request_bytes {
        return Err(HostedHttpFailure::Rejected(
            StatusCode::PAYLOAD_TOO_LARGE,
            REQUEST_TOO_LARGE,
            format!("the request body exceeds {} bytes", limits.request_bytes),
        ));
    }
    let method = Method::from_bytes(request.method.as_bytes())
        .map_err(|error| invalid(format!("the request method is invalid: {error}")))?;
    let path_and_query = match request.query_string.as_deref() {
        Some(query) => format!("{}?{query}", request.request_path),
        None => request.request_path.clone(),
    };
    if !request.request_path.starts_with('/') || path_and_query.parse::<Uri>().is_err() {
        return Err(invalid("the request path or query is invalid".to_owned()));
    }
    let client_ip = request
        .remote_ip
        .as_deref()
        .map(str::parse::<IpAddr>)
        .transpose()
        .map_err(|error| invalid(format!("the client address is invalid: {error}")))?;
    let mut target = resolve_exact_hosted_http_runtime_target(
        app,
        &request.service_name,
        &request.service_version,
        request.replica_slot,
    )?;
    require_hosted_http_proxy_commitment(&request.headers, &target)?;
    target.route_match.request_path = request.request_path;
    let response = dispatch_to_local_tenant(
        app,
        TenantRequest {
            method: method.clone(),
            query: request.query_string,
            headers: torii_proxy_headers_to_header_map(&request.headers),
            body: Bytes::from(request.body),
            client_ip,
            deadline,
        },
        &target,
    )
    .await?;
    if method == Method::HEAD {
        return Ok(response);
    }
    let (parts, body) = response.into_parts();
    let is_event_stream = parts
        .headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .is_some_and(|media_type| media_type.trim().eq_ignore_ascii_case("text/event-stream"));
    if is_event_stream {
        return Err(HostedHttpFailure::Undeliverable(
            UndeliverableResponse::StreamThroughPeer,
        ));
    }
    let body_deadline = deadline.min(Instant::now() + app.soracloud_hosted_http.proxy_body_timeout);
    let body = read_bounded_body(body, limits.response_bytes, body_deadline)
        .await
        .map_err(|error| match error {
            BoundedBodyReadError::TooLarge => {
                HostedHttpFailure::Undeliverable(UndeliverableResponse::TooLarge)
            }
            BoundedBodyReadError::TimedOut => {
                HostedHttpFailure::Undeliverable(UndeliverableResponse::StreamThroughPeer)
            }
            BoundedBodyReadError::Interrupted(error) => HostedHttpFailure::MayHaveExecuted(
                format!("the tenant closed its connection within its response body: {error}"),
            ),
        })?;
    let length = u64::try_from(body.len()).ok();
    let mut response = Response::from_parts(parts, Body::from(body));
    frame_tenant_response(&mut response, &method, length);
    Ok(response)
}
