//! The Taira Connect transport, driven through its own router without a listener.

use super::*;
use axum::http::{Method, Request};
use iroha_crypto::{Hash, HashOf};
use iroha_torii_shared::connect_sdk;
use tower::ServiceExt as _;

const SESSION: &str = "/v1/connect/ml-kem-768/v1/session";
const JSON: &str = "application/json";
const IP: &str = "192.0.2.7";

fn network() -> NetworkId {
    NETWORK.parse().expect("the Taira release pin")
}

fn relay() -> Router {
    let network = network();
    router(Relay {
        network,
        bus: Bus::from_config(&policy(), network),
    })
}

/// One session identity: the identifier is derived from the network, key and nonce.
fn sid(network: &NetworkId, nonce: u8) -> String {
    B64.encode(connect_sdk::derive_session_id(
        network,
        &[0x33; 1184],
        &[nonce; 16],
    ))
}

fn body(sid: &str, network: &NetworkId, nonce: u8, node: Option<&str>) -> String {
    let network = norito::json::to_json(network).expect("network literal");
    let node = node.map_or_else(String::new, |node| format!(r#","node":"{node}""#));
    format!(
        r#"{{"sid":"{sid}","network_id":{network},"app_pk":"{}","nonce":"{}"{node}}}"#,
        B64.encode([0x33; 1184]),
        B64.encode([nonce; 16]),
    )
}

fn registration(nonce: u8) -> String {
    let network = network();
    body(&sid(&network, nonce), &network, nonce, Some(NODE))
}

async fn send(relay: &Router, request: Request<Body>) -> (StatusCode, Vec<u8>) {
    let response = relay.clone().oneshot(request).await.expect("infallible");
    let status = response.status();
    assert_eq!(
        response.headers().get(header::CACHE_CONTROL),
        Some(&HeaderValue::from_static("no-store")),
        "a session answer must never be cached"
    );
    let bytes = to_bytes(response.into_body(), 64 << 10)
        .await
        .expect("bounded answer");
    (status, bytes.to_vec())
}

async fn register(relay: &Router, body: String) -> (StatusCode, Vec<u8>) {
    let request = Request::post(SESSION)
        .header("x-real-ip", IP)
        .header(header::CONTENT_TYPE, JSON)
        .body(Body::from(body))
        .expect("request");
    send(relay, request).await
}

async fn manage(relay: &Router, method: Method, sid: &str, token: Option<&str>) -> StatusCode {
    let mut request = Request::builder()
        .method(method)
        .uri(format!("{SESSION}/{sid}"));
    if let Some(token) = token {
        request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    send(relay, request.body(Body::empty()).expect("request"))
        .await
        .0
}

#[test]
fn the_addresses_of_one_ipv6_prefix_are_one_client() {
    let client = |address: &'static str| {
        let mut headers = HeaderMap::new();
        headers.insert("x-real-ip", HeaderValue::from_static(address));
        client_ip(&headers).expect("one address")
    };
    assert_eq!(client("2001:db8:1:2::1"), client("2001:db8:1:2:ffff::9"));
    assert_ne!(client("2001:db8:1:2::1"), client("2001:db8:1:3::1"));
    assert_eq!(client("::ffff:192.0.2.7"), client(IP));
    assert_eq!(client(IP), IP.parse::<IpAddr>().expect("address"));
}

#[tokio::test]
async fn registration_requires_the_edge_address_and_one_bounded_json_body() {
    let relay = relay();
    for addresses in [&[][..], &["not-an-address"], &[IP, IP]] {
        let mut request = Request::post(SESSION).header(header::CONTENT_TYPE, JSON);
        for address in addresses {
            request = request.header("x-real-ip", *address);
        }
        let request = request.body(Body::from(registration(1))).expect("request");
        assert_eq!(
            send(&relay, request).await.0,
            StatusCode::BAD_REQUEST,
            "{addresses:?}"
        );
    }
    let request = Request::post(SESSION)
        .header("x-real-ip", IP)
        .header(header::CONTENT_TYPE, "text/plain")
        .body(Body::from(registration(1)))
        .expect("request");
    assert_eq!(
        send(&relay, request).await.0,
        StatusCode::UNSUPPORTED_MEDIA_TYPE
    );
    // The same valid request, padded to one byte over the limit and then to the limit itself.
    let padded = |length: usize| format!("{:<length$}", registration(1));
    assert_eq!(padded(4096).len(), 4096);
    assert_eq!(
        register(&relay, padded(4097)).await.0,
        StatusCode::PAYLOAD_TOO_LARGE
    );
    assert_eq!(register(&relay, padded(4096)).await.0, StatusCode::OK);
}

#[tokio::test]
async fn registration_binds_the_node_network_and_derived_session() {
    let relay = relay();
    let own = network();
    let foreign = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
        b"foreign Connect network",
    )));
    for (case, refused) in [
        ("malformed", "{".to_owned()),
        ("no node", body(&sid(&own, 1), &own, 1, None)),
        (
            "foreign node",
            body(&sid(&own, 1), &own, 1, Some("https://example.org")),
        ),
        (
            "foreign network",
            body(&sid(&foreign, 1), &foreign, 1, Some(NODE)),
        ),
        (
            "another session's identifier",
            body(&sid(&own, 2), &own, 1, Some(NODE)),
        ),
    ] {
        assert_eq!(
            register(&relay, refused).await.0,
            StatusCode::BAD_REQUEST,
            "{case}"
        );
    }
    // No refusal reserved the identifier; the first exact request takes it once.
    assert_eq!(register(&relay, registration(1)).await.0, StatusCode::OK);
    assert_eq!(
        register(&relay, registration(1)).await.0,
        StatusCode::CONFLICT
    );
    assert_eq!(register(&relay, registration(2)).await.0, StatusCode::OK);
}

#[tokio::test]
async fn only_the_management_token_reads_or_ends_a_session() {
    let relay = relay();
    let (status, reply) = register(&relay, registration(1)).await;
    assert_eq!(status, StatusCode::OK);
    let reply: norito::json::Value = norito::json::from_slice(&reply).expect("session reply");
    let field = |name: &str| reply[name].as_str().expect(name).to_owned();
    let id = field("sid");
    assert_eq!(id, sid(&network(), 1));
    let management = field("token_management");

    assert_eq!(
        manage(&relay, Method::GET, &id, None).await,
        StatusCode::UNAUTHORIZED
    );
    for name in ["token_app", "token_wallet", "token_relay"] {
        let token = field(name);
        assert_ne!(token, management);
        for method in [Method::GET, Method::DELETE] {
            assert_eq!(
                manage(&relay, method, &id, Some(&token)).await,
                StatusCode::NOT_FOUND,
                "{name}"
            );
        }
    }
    assert_eq!(
        manage(&relay, Method::GET, "not-a-session", Some(&management)).await,
        StatusCode::BAD_REQUEST
    );
    let absent = sid(&network(), 2);
    assert_eq!(
        manage(&relay, Method::GET, &absent, Some(&management)).await,
        StatusCode::NOT_FOUND
    );
    // Every refused request above left the session in place for its owner.
    assert_eq!(
        manage(&relay, Method::GET, &id, Some(&management)).await,
        StatusCode::OK
    );
    assert_eq!(
        manage(&relay, Method::DELETE, &id, Some(&management)).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        manage(&relay, Method::GET, &id, Some(&management)).await,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn only_the_versioned_paths_exist_and_name_this_network() {
    let relay = relay();
    for path in [
        "/v1/connect/session",
        "/v1/connect/ws",
        "/v1/connect/status",
    ] {
        let request = Request::get(path).body(Body::empty()).expect("request");
        let response = relay.clone().oneshot(request).await.expect("infallible");
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
    }
    let request = Request::get(format!("{PREFIX}/status"))
        .body(Body::empty())
        .expect("request");
    let (status, description) = send(&relay, request).await;
    assert_eq!(status, StatusCode::OK);
    let description: norito::json::Value =
        norito::json::from_slice(&description).expect("description");
    assert_eq!(description["network_id"].as_str(), Some(NETWORK));
    assert_eq!(description["transport"].as_str(), Some("ML-KEM-768"));
}
