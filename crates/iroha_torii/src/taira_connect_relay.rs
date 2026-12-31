//! A local-only, separate ML-KEM-768 transport for Taira. The public edge
//! must forward exactly this versioned path to one instance and overwrite
//! X-Real-IP. No ledger, key custody, P2P attachment or legacy route.

use crate::{
    JsonBody, NoritoJson,
    connect::{self, Bus, RegisterSessionError, SessionTokens},
    routing,
};
use axum::{
    Router,
    body::{Body, to_bytes},
    extract::{Path, RawQuery, State, WebSocketUpgrade},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use iroha_config::parameters::{
    actual::{Connect, ConnectRelayStrategy},
    defaults::connect as defaults,
};
use iroha_data_model::NetworkId;
use iroha_futures::supervisor::ShutdownSignal;
use iroha_torii_shared::connect::Role;
use std::{
    io,
    net::{IpAddr, Ipv4Addr},
    time::Duration,
};

const NETWORK: &str = "hash:4978D0BD15FC32B834672B27BBD8A03653B1DF060A1EEE7E9374D29AF3886D91#6774";
const NODE: &str = "https://taira.sora.org";
const PREFIX: &str = "/v1/connect/ml-kem-768/v1";

#[derive(Clone)]
struct Relay {
    network: NetworkId,
    bus: Bus,
}

fn policy() -> Connect {
    Connect {
        enabled: true,
        relay_enabled: false,
        relay_strategy: ConnectRelayStrategy::LocalOnly,
        p2p_ttl_hops: 0,
        ws_max_sessions: 128,
        ws_per_ip_max_sessions: defaults::WS_PER_IP_MAX_SESSIONS,
        ws_rate_per_ip_per_min: defaults::WS_RATE_PER_IP_PER_MIN,
        session_ttl: defaults::SESSION_TTL,
        frame_max_bytes: defaults::FRAME_MAX_BYTES,
        session_buffer_max_bytes: defaults::SESSION_BUFFER_MAX_BYTES,
        ping_interval: defaults::PING_INTERVAL,
        ping_min_interval: defaults::PING_MIN_INTERVAL,
        ping_miss_tolerance: defaults::PING_MISS_TOLERANCE,
        dedupe_ttl: defaults::DEDUPE_TTL,
        dedupe_cap: defaults::DEDUPE_CAP,
    }
}

/// The client that the session caps and the handshake rate count for the edge's address.
fn client_ip(headers: &HeaderMap) -> Option<IpAddr> {
    let mut values = headers.get_all("x-real-ip").iter();
    let value: IpAddr = values.next()?.to_str().ok()?.parse().ok()?;
    values
        .next()
        .is_none()
        .then(|| crate::limits::policy_ip(value))
}

fn decode<const N: usize>(s: &str) -> Option<[u8; N]> {
    B64.decode(s).ok()?.try_into().ok()
}

async fn register(State(relay): State<Relay>, headers: HeaderMap, body: Body) -> Response {
    let Some(ip) = client_ip(&headers) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    if let Err((status, _)) = relay.bus.pre_session_create(ip).await {
        return status.into_response();
    }
    if !headers
        .get(header::CONTENT_TYPE)
        .is_some_and(|v| v == "application/json")
    {
        return StatusCode::UNSUPPORTED_MEDIA_TYPE.into_response();
    }
    let bytes = match tokio::time::timeout(Duration::from_secs(5), to_bytes(body, 4096)).await {
        Ok(Ok(bytes)) => bytes,
        Ok(Err(_)) => return StatusCode::PAYLOAD_TOO_LARGE.into_response(),
        Err(_) => return StatusCode::REQUEST_TIMEOUT.into_response(),
    };
    let Ok(req) = norito::json::from_slice::<routing::ConnectSessionRequest>(&bytes) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    if req.node.as_deref() != Some(NODE) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let Ok(JsonBody(reply)) = routing::handle_connect_session(relay.network, NoritoJson(req)).await
    else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let (Some(sid), Some(pk), Some(nonce)) = (
        decode(&reply.sid),
        decode(&reply.app_pk),
        decode(&reply.nonce),
    ) else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let tokens = SessionTokens {
        app: reply.token_app.clone(),
        wallet: reply.token_wallet.clone(),
        management: reply.token_management.clone(),
        relay: reply.token_relay.clone(),
    };
    match relay.bus.register_tokens(ip, sid, pk, nonce, tokens).await {
        Ok(()) => JsonBody(reply).into_response(),
        Err(RegisterSessionError::Exists) => StatusCode::CONFLICT.into_response(),
        Err(RegisterSessionError::Capacity) => StatusCode::TOO_MANY_REQUESTS.into_response(),
        Err(RegisterSessionError::InvalidIdentity) => StatusCode::BAD_REQUEST.into_response(),
    }
}

async fn websocket(
    State(relay): State<Relay>,
    headers: HeaderMap,
    RawQuery(raw): RawQuery,
    ws: WebSocketUpgrade,
) -> Response {
    let Some(ip) = client_ip(&headers) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let query = match crate::parse_connect_ws_query(raw.as_deref()) {
        Ok(value) => value,
        Err(response) => return response,
    };
    let Ok(sid) = connect::decode_sid(&query.sid) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let role = match query.role.as_str() {
        "app" => Role::App,
        "wallet" => Role::Wallet,
        _ => return StatusCode::BAD_REQUEST.into_response(),
    };
    let token = match crate::resolve_connect_ws_token(&headers) {
        Ok(value) => value,
        Err(response) => return response,
    };
    let mut permit = match relay.bus.pre_ws_handshake(ip).await {
        Ok(value) => value,
        Err((status, _)) => return status.into_response(),
    };
    let reservation = match relay.bus.reserve_token(sid, role, &token.token).await {
        Ok(value) => value,
        Err((status, _)) => {
            permit.release().await;
            return status.into_response();
        }
    };
    let mut ws = relay.bus.configure_websocket(ws);
    if let Some(protocol) = token.protocol {
        ws = ws.protocols([protocol]);
    }
    ws.on_upgrade(move |ws| async move {
        let _ = connect::handle_ws(relay.bus, reservation, ws, Duration::from_secs(10)).await;
        permit.release().await;
    })
}

async fn manage(
    State(relay): State<Relay>,
    headers: HeaderMap,
    Path(id): Path<String>,
    method: axum::http::Method,
) -> Response {
    let Ok(sid) = connect::decode_sid(&id) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let token = match crate::parse_authorization_token(&headers) {
        Ok(Some(token)) => token,
        Ok(None) => return StatusCode::UNAUTHORIZED.into_response(),
        Err(response) => return response,
    };
    if method == axum::http::Method::DELETE {
        return if relay
            .bus
            .terminate_session_authorized(sid, &token, connect::CLOSE_REASON_PURGED)
            .await
        {
            StatusCode::NO_CONTENT
        } else {
            StatusCode::NOT_FOUND
        }
        .into_response();
    }
    relay.bus.session_status(sid, &token).await.map_or_else(
        || StatusCode::NOT_FOUND.into_response(),
        |status| JsonBody(status).into_response(),
    )
}

#[derive(crate::json_macros::JsonSerialize)]
struct Description {
    version: u8,
    network_id: &'static str,
    transport: &'static str,
    frame_max_bytes: usize,
    session_buffer_max_bytes: usize,
}

async fn describe(State(relay): State<Relay>) -> Response {
    let (frame_max_bytes, session_buffer_max_bytes) = relay.bus.frame_limits();
    JsonBody(Description {
        version: 1,
        network_id: NETWORK,
        transport: "ML-KEM-768",
        frame_max_bytes,
        session_buffer_max_bytes,
    })
    .into_response()
}

fn router(relay: Relay) -> Router {
    Router::new().nest(
        PREFIX,
        Router::new()
            .route("/session", post(register))
            .route("/session/{sid}", get(manage).delete(manage))
            .route("/ws", get(websocket))
            .route("/status", get(describe))
            .layer(axum::middleware::map_response(
                |mut response: Response| async move {
                    response
                        .headers_mut()
                        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
                    response
                },
            ))
            .with_state(relay),
    )
}

/// Serve the exact Taira transport on IPv4 loopback only. A zero port
/// requests an ephemeral local listener for release qualification.
///
/// # Errors
/// Returns an error if the local listener or session expiry service fails.
pub async fn serve(port: u16) -> io::Result<()> {
    let network = NETWORK
        .parse()
        .map_err(|_| io::Error::other("invalid Taira release pin"))?;
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await?;
    let relay = Relay {
        network,
        bus: Bus::from_config(&policy(), network),
    };
    let shutdown = ShutdownSignal::new();
    let cleaner = relay.bus.start_cleaner(shutdown.clone());
    println!("Taira Connect listening on {}", listener.local_addr()?);
    tokio::select! {
        result = axum::serve(listener, router(relay)).into_future() => { shutdown.send(); result },
        _ = cleaner => Err(io::Error::other("Connect expiry service stopped")),
    }
}

#[cfg(test)]
mod tests;
