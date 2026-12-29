use super::*;

#[test]
fn enabled_acme_parses_one_exact_provider_binding() {
    let mut emitter = Emitter::new();
    let parsed = SorafsGatewayAcme {
        enabled: true,
        provider_handle: Some("hsm://gateway/acme/primary".to_owned()),
        provider_revision: Some(11),
        provider_policy_digest_hex: Some("71".repeat(32)),
        ..SorafsGatewayAcme::default()
    }
    .parse(&mut emitter);

    assert!(emitter.into_result().is_ok());
    let provider = parsed.provider.expect("enabled ACME provider binding");
    assert_eq!(provider.provider_handle, "hsm://gateway/acme/primary");
    assert_eq!(provider.revision, 11);
    assert_eq!(provider.policy_digest, [0x71; 32]);
}

#[test]
fn enabled_acme_rejects_partial_provider_binding() {
    let mut emitter = Emitter::new();
    let parsed = SorafsGatewayAcme {
        enabled: true,
        provider_handle: Some("hsm://gateway/acme/primary".to_owned()),
        ..SorafsGatewayAcme::default()
    }
    .parse(&mut emitter);

    assert!(parsed.provider.is_none());
    assert!(emitter.into_result().is_err());
}

#[test]
fn disabled_acme_and_compliance_reject_dormant_provider_bindings() {
    let mut acme_emitter = Emitter::new();
    let parsed = SorafsGatewayAcme {
        provider_handle: Some("hsm://gateway/acme/primary".to_owned()),
        provider_revision: Some(1),
        provider_policy_digest_hex: Some("71".repeat(32)),
        ..SorafsGatewayAcme::default()
    }
    .parse(&mut acme_emitter);
    assert!(parsed.provider.is_none());
    assert!(acme_emitter.into_result().is_err());

    let mut compliance_emitter = Emitter::new();
    let parsed = SorafsGatewayCompliance {
        feed_transport_provider_handle: Some("sorafs.gateway.compliance.feed-https.v1".to_owned()),
        feed_transport_provider_revision: Some(1),
        feed_transport_provider_policy_digest_hex: Some("72".repeat(32)),
        ..SorafsGatewayCompliance::default()
    }
    .parse(&mut compliance_emitter);
    assert!(parsed.is_none());
    assert!(compliance_emitter.into_result().is_err());
}
