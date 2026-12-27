//! Bounded HTTP helpers for integration tests.
use crate::timeouts::read_env_duration;
use eyre::{Result, WrapErr as _};
use iroha_test_network::NetworkPeer;
use std::time::Duration;
/// Environment override for default integration-test HTTP request timeout.
pub const HTTP_REQUEST_TIMEOUT_ENV: &str = "IROHA_TEST_HTTP_REQUEST_TIMEOUT_MS";
const HTTP_REQUEST_TIMEOUT_DEFAULT: Duration = Duration::from_secs(30);
/// Default timeout applied to ad hoc reqwest clients in integration tests.
#[must_use]
pub fn request_timeout() -> Duration {
    read_env_duration(HTTP_REQUEST_TIMEOUT_ENV, HTTP_REQUEST_TIMEOUT_DEFAULT)
}
/// Build a reqwest client with the default integration-test timeout.
#[must_use]
pub fn client() -> reqwest::Client {
    client_with_timeout(request_timeout())
}
/// Build a reqwest client with an explicit timeout.
#[must_use]
pub fn client_with_timeout(timeout: Duration) -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(timeout)
        .build()
        .expect("build bounded integration-test HTTP client")
}

/// Read the number of remote peers currently connected by authenticated P2P transport.
///
/// # Errors
/// Returns an error for unsuccessful HTTP responses or malformed, oversized counts.
pub async fn online_peer_count(http: &reqwest::Client, peer: &NetworkPeer) -> Result<u64> {
    let url = peer
        .client()
        .client()
        .endpoint()
        .join(iroha_torii_shared::route_catalog::diagnostic::STATUS_PEERS.path())?;
    let mut response = http
        .get(url)
        .header("Accept", "application/json")
        .send()
        .await?;
    eyre::ensure!(
        response.status() == reqwest::StatusCode::OK,
        "online peer count returned {} for {}",
        response.status(),
        peer.id()
    );
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        eyre::ensure!(
            chunk.len() <= 64 - body.len(),
            "online peer count response exceeds 64 bytes"
        );
        body.extend_from_slice(&chunk);
    }
    decode_online_peer_count(&body)
}

fn decode_online_peer_count(body: &[u8]) -> Result<u64> {
    eyre::ensure!(
        body.len() <= 64,
        "online peer count response exceeds 64 bytes"
    );
    norito::json::from_slice(body).wrap_err("invalid online peer count")
}

#[test]
fn online_peer_count_requires_a_complete_bounded_unsigned_scalar() {
    for (body, count) in [
        ("0", 0),
        ("4", 4),
        (" 7\n", 7),
        ("18446744073709551615", u64::MAX),
    ] {
        assert_eq!(decode_online_peer_count(body.as_bytes()).unwrap(), count);
    }
    for body in [
        "",
        "-1",
        "4.5",
        "null",
        "true",
        "\"4\"",
        "{\"peers\":4}",
        "[4]",
        "4 5",
        "18446744073709551616",
    ] {
        assert!(
            decode_online_peer_count(body.as_bytes()).is_err(),
            "accepted {body:?}"
        );
    }
    assert!(decode_online_peer_count(&[b' '; 65]).is_err());
}
