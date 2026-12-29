use super::*;

#[test]
fn torii_cors_parse_requires_explicit_lists_when_enabled() {
    let mut emitter = Emitter::<ParseError>::new();
    let parsed = ToriiCors {
        enabled: true,
        ..ToriiCors::default()
    }
    .parse(&mut emitter);

    assert!(parsed.allowed_origins.is_empty());
    assert!(emitter.into_result().is_err());
}

#[test]
fn torii_cors_parse_rejects_wildcards_and_invalid_headers() {
    let mut emitter = Emitter::<ParseError>::new();
    let _parsed = ToriiCors {
        enabled: true,
        allowed_origins: vec!["*".to_owned()],
        allowed_methods: vec!["POST".to_owned()],
        allowed_headers: vec!["not a header".to_owned()],
        exposed_headers: Vec::new(),
        max_age_secs: 60,
    }
    .parse(&mut emitter);

    assert!(emitter.into_result().is_err());
}

#[test]
fn torii_cors_parse_normalizes_valid_explicit_config() {
    let mut emitter = Emitter::<ParseError>::new();
    let parsed = ToriiCors {
        enabled: true,
        allowed_origins: vec![" https://wallet.example ".to_owned()],
        allowed_methods: vec!["post".to_owned(), "GET".to_owned()],
        allowed_headers: vec!["Content-Type".to_owned(), "X-Iroha-Account".to_owned()],
        exposed_headers: vec!["X-Iroha-Tx-Hash".to_owned()],
        max_age_secs: 60,
    }
    .parse(&mut emitter);

    assert!(emitter.into_result().is_ok());
    assert_eq!(
        parsed.allowed_origins,
        vec!["https://wallet.example".to_owned()]
    );
    assert_eq!(
        parsed.allowed_methods,
        vec!["POST".to_owned(), "GET".to_owned()]
    );
    assert_eq!(
        parsed.allowed_headers,
        vec!["content-type".to_owned(), "x-iroha-account".to_owned()]
    );
    assert_eq!(parsed.exposed_headers, vec!["x-iroha-tx-hash".to_owned()]);
}
