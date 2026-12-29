use super::*;

#[test]
fn explicit_trust_cidrs_reject_network_ranges() {
    for entry in ["0.0.0.0/0", "10.0.0.0/8", "2001:db8::/64", "bad"] {
        assert!(!is_explicit_trust_cidr(entry, false), "{entry}");
    }
}

#[test]
fn explicit_trust_cidrs_accept_hosts_and_local_preauth_range() {
    assert!(is_explicit_trust_cidr("192.0.2.10/32", false));
    assert!(is_explicit_trust_cidr("2001:db8::10/128", false));
    assert!(!is_explicit_trust_cidr("127.0.0.0/8", false));
    assert!(is_explicit_trust_cidr("127.0.0.0/8", true));
    assert!(!is_explicit_trust_cidr("127.1.0.0/8", true));
}

#[test]
fn explicit_trust_cidr_validation_fails_configuration_closed() {
    let mut emitter = Emitter::<ParseError>::new();
    validate_explicit_trust_cidrs(
        &mut emitter,
        "torii.transport.trusted_proxy_cidrs",
        &["0.0.0.0/0".to_owned()],
        false,
    );
    assert!(emitter.into_result().is_err());
}
