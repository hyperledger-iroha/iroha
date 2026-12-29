use super::*;

fn checked_scion_route_ed25519_peer_key_fixture() -> KeyPair {
    KeyPair::try_random_with_algorithm(Algorithm::Ed25519)
        .expect("generate checked SCION route Ed25519 peer key fixture")
}

#[test]
fn scion_route_fixture_uses_checked_ed25519_key_generation() {
    let key_pair = checked_scion_route_ed25519_peer_key_fixture();
    let algorithm = key_pair
        .public_key()
        .try_algorithm()
        .expect("SCION route fixture peer key advertises a valid algorithm");

    assert_eq!(algorithm, Algorithm::Ed25519);
}

#[test]
fn parse_scion_routes_accepts_peer_key_map() {
    let peer_key = checked_scion_route_ed25519_peer_key_fixture()
        .public_key()
        .to_string();
    let mut routes = BTreeMap::new();
    routes.insert(
        peer_key.clone(),
        "scion-gateway.example.com:30257".to_owned(),
    );

    let parsed = Network::parse_scion_routes(routes);
    let peer_id = peer_key.parse::<PeerId>().expect("peer id should parse");
    let route = parsed.get(&peer_id).expect("route should exist");
    assert_eq!("scion-gateway.example.com:30257", route.to_string());
}

#[test]
#[should_panic(expected = "network.scion_routes key")]
fn parse_scion_routes_rejects_invalid_peer_key() {
    let mut routes = BTreeMap::new();
    routes.insert("not-a-peer-key".to_owned(), "127.0.0.1:30257".to_owned());
    let _ = Network::parse_scion_routes(routes);
}

#[test]
#[should_panic(expected = "network.scion_routes[")]
fn parse_scion_routes_rejects_invalid_route() {
    let peer_key = checked_scion_route_ed25519_peer_key_fixture()
        .public_key()
        .to_string();
    let mut routes = BTreeMap::new();
    routes.insert(peer_key, "not-a-socket-address".to_owned());
    let _ = Network::parse_scion_routes(routes);
}
