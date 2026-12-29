use super::*;

#[test]
fn torii_push_parse_defaults_push_bridge_fields() {
    let parsed = ToriiPush::default().parse();

    assert!(!parsed.enabled);
    assert_eq!(
        parsed.rate_per_minute.map(NonZeroU32::get),
        defaults::torii::PUSH_RATE_PER_MINUTE
    );
    assert_eq!(
        parsed.burst.map(NonZeroU32::get),
        defaults::torii::PUSH_BURST
    );
    assert_eq!(
        parsed.connect_timeout,
        Duration::from_millis(defaults::torii::PUSH_CONNECT_TIMEOUT_MS)
    );
    assert_eq!(
        parsed.request_timeout,
        Duration::from_millis(defaults::torii::PUSH_REQUEST_TIMEOUT_MS)
    );
    assert_eq!(
        parsed.max_topics_per_device.get(),
        defaults::torii::PUSH_MAX_TOPICS_PER_DEVICE
    );
    assert_eq!(
        parsed.apns_environment,
        defaults::torii::PUSH_APNS_ENVIRONMENT
    );
    assert!(parsed.fcm_project_id.is_none());
    assert!(parsed.fcm_service_account_path.is_none());
    assert!(parsed.apns_topic.is_none());
    assert!(parsed.apns_team_id.is_none());
    assert!(parsed.apns_key_id.is_none());
    assert!(parsed.apns_private_key_path.is_none());
}

#[test]
fn torii_push_parse_http_v1_apns_and_deprecated_fields() {
    let parsed = ToriiPush {
        enabled: true,
        rate_per_minute: Some(0),
        burst: Some(0),
        connect_timeout_ms: DurationMs(Duration::from_millis(250)),
        request_timeout_ms: DurationMs(Duration::from_millis(750)),
        max_topics_per_device: 0,
        fcm_project_id: Some("  taira-mobile  ".to_owned()),
        fcm_service_account_path: Some(PathBuf::from("/run/secrets/fcm.json")),
        fcm_api_key: Some("legacy-key".to_owned()),
        apns_environment: "  PRODUCTION  ".to_owned(),
        apns_topic: Some("  org.sora.wallet  ".to_owned()),
        apns_team_id: Some("  TEAMID  ".to_owned()),
        apns_key_id: Some("  KEYID  ".to_owned()),
        apns_private_key_path: Some(PathBuf::from("/run/secrets/AuthKey_KEYID.p8")),
        apns_endpoint: Some("https://apns.internal.example".to_owned()),
        apns_auth_token: Some("legacy-apns-token".to_owned()),
    }
    .parse();

    assert!(parsed.enabled);
    assert!(parsed.rate_per_minute.is_none());
    assert!(parsed.burst.is_none());
    assert_eq!(parsed.connect_timeout, Duration::from_millis(250));
    assert_eq!(parsed.request_timeout, Duration::from_millis(750));
    assert_eq!(parsed.max_topics_per_device.get(), 1);
    assert_eq!(parsed.fcm_project_id.as_deref(), Some("taira-mobile"));
    assert_eq!(
        parsed.fcm_service_account_path.as_deref(),
        Some(Path::new("/run/secrets/fcm.json"))
    );
    assert_eq!(parsed.fcm_api_key.as_deref(), Some("legacy-key"));
    assert_eq!(parsed.apns_environment, "production");
    assert_eq!(parsed.apns_topic.as_deref(), Some("org.sora.wallet"));
    assert_eq!(parsed.apns_team_id.as_deref(), Some("TEAMID"));
    assert_eq!(parsed.apns_key_id.as_deref(), Some("KEYID"));
    assert_eq!(
        parsed.apns_private_key_path.as_deref(),
        Some(Path::new("/run/secrets/AuthKey_KEYID.p8"))
    );
    assert_eq!(
        parsed.apns_endpoint.as_deref(),
        Some("https://apns.internal.example")
    );
    assert_eq!(parsed.apns_auth_token.as_deref(), Some("legacy-apns-token"));
}
