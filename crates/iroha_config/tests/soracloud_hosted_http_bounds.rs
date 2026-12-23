//! Validate the bounds of the hosted Soracloud HTTP lane (`[torii.soracloud_hosted_http]`).

use iroha_config::parameters::{
    actual::{Root as ActualConfig, SoracloudHostedHttp},
    user::Root as UserConfig,
};
use iroha_config_base::{read::ConfigReader, toml::TomlSource};
use std::{path::PathBuf, time::Duration};
fn parse_actual_config(inline_toml: &str) -> Result<ActualConfig, String> {
    let base_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/base.toml");
    let table: toml::Table = inline_toml.parse().expect("inline TOML should parse");
    let user = ConfigReader::new()
        .read_toml_with_extends(base_path)
        .expect("base config should load")
        .with_toml_source(TomlSource::inline(table))
        .read_and_complete::<UserConfig>()
        .map_err(|error| format!("{error:?}"))?;
    user.parse().map_err(|error| format!("{error:?}"))
}
#[test]
fn hosted_http_defaults_leave_room_for_other_services_and_clients() {
    let torii = parse_actual_config("")
        .expect("the default configuration parses")
        .torii;
    let lane = torii.soracloud_hosted_http;
    // The debug form names every field.
    assert_eq!(
        format!("{lane:?}"),
        format!("{:?}", SoracloudHostedHttp::default())
    );
    assert_eq!(
        lane.max_request_bytes.get(),
        torii.soracloud_public_max_response_bytes.get(),
        "requests and responses cross the same peer frame"
    );
    // It takes eight busy services, or clients at sixteen addresses, to fill the gateway.
    let public = torii.soracloud_public_max_inflight.get();
    assert_eq!(public / lane.max_inflight_per_service.get(), 8);
    assert_eq!(public / lane.max_inflight_per_client.get(), 16);
    // The other three nodes of the smallest network cannot fill a node's hosting lane together.
    let proxied = lane.proxy_max_inflight.get();
    assert!(3 * lane.proxy_max_inflight_per_peer.get() < proxied);
    assert_eq!(proxied / lane.proxy_max_inflight_per_service.get(), 8);
}
#[test]
fn hosted_http_overrides_reach_actual_config() {
    let lane = parse_actual_config(
        r"
[torii.soracloud_hosted_http]
max_request_bytes = 1000
max_inflight_per_service = 2
max_inflight_per_client = 8
body_read_timeout_ms = 3000
body_hold_timeout_ms = 4000
proxy_max_inflight = 5
proxy_max_inflight_per_service = 6
proxy_max_inflight_per_peer = 9
proxy_body_timeout_ms = 7000
",
    )
    .expect("nonzero bounds parse")
    .torii
    .soracloud_hosted_http;
    assert_eq!(lane.max_request_bytes.get(), 1_000);
    assert_eq!(lane.max_inflight_per_service.get(), 2);
    assert_eq!(lane.max_inflight_per_client.get(), 8);
    assert_eq!(lane.body_read_timeout, Duration::from_secs(3));
    assert_eq!(lane.body_hold_timeout, Duration::from_secs(4));
    assert_eq!(lane.proxy_max_inflight.get(), 5);
    assert_eq!(lane.proxy_max_inflight_per_service.get(), 6);
    assert_eq!(lane.proxy_max_inflight_per_peer.get(), 9);
    assert_eq!(lane.proxy_body_timeout, Duration::from_secs(7));
}
#[test]
fn hosted_http_bounds_reject_zero() {
    for key in [
        "max_request_bytes",
        "max_inflight_per_service",
        "max_inflight_per_client",
        "body_read_timeout_ms",
        "body_hold_timeout_ms",
        "proxy_max_inflight",
        "proxy_max_inflight_per_service",
        "proxy_max_inflight_per_peer",
        "proxy_body_timeout_ms",
    ] {
        let error = parse_actual_config(&format!("[torii.soracloud_hosted_http]\n{key} = 0\n"))
            .expect_err("a zero bound is refused");
        assert!(error.contains(key), "{key}: {error}");
    }
}
