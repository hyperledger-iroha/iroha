use super::*;

#[test]
fn torii_recipient_lookup_parse_accepts_canonical_fi_routes() {
    let parsed = ToriiRecipientLookup {
        policy_id: "cbuae_aed_sbp_pkr".to_owned(),
        requests_per_minute: 30,
        request_timeout_ms: DurationMs(Duration::from_millis(750)),
        routes: vec![ToriiRecipientLookupRoute {
            fi_id: " HBL.SBP ".to_owned(),
            base_url: Url::parse("https://core-api.example/hbl.sbp").expect("valid URL"),
            bearer_token: " service-token ".to_owned(),
        }],
    }
    .parse();

    assert_eq!(parsed.request_timeout, Duration::from_millis(750));
    assert_eq!(parsed.policy_id.as_ref(), "cbuae_aed_sbp_pkr");
    assert_eq!(parsed.requests_per_minute, 30);
    assert_eq!(parsed.routes[0].fi_id, "hbl.sbp");
    assert_eq!(parsed.routes[0].bearer_token, "service-token");
}

#[test]
fn torii_recipient_lookup_parse_rejects_short_fi_routes() {
    let route = ToriiRecipientLookupRoute {
        fi_id: "hbl".to_owned(),
        base_url: Url::parse("https://core-api.example/hbl").expect("valid URL"),
        bearer_token: "service-token".to_owned(),
    };

    let panic = std::panic::catch_unwind(|| route.parse(0));
    assert!(panic.is_err(), "expected short FI id to panic");
}
