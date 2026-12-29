use super::*;

#[test]
fn torii_peer_geo_parse_copies_enabled_and_endpoint() {
    let endpoint = Url::parse("https://geo.example").expect("valid endpoint");
    let parsed = ToriiPeerGeo {
        enabled: true,
        endpoint: Some(endpoint.clone()),
    }
    .parse();
    assert!(parsed.enabled);
    assert_eq!(
        parsed.endpoint.as_ref().map(Url::as_str),
        Some(endpoint.as_str())
    );
}

#[test]
fn torii_peer_geo_parse_preserves_missing_endpoint() {
    let parsed = ToriiPeerGeo {
        enabled: true,
        endpoint: None,
    }
    .parse();
    assert_eq!(parsed.endpoint, None);
}
