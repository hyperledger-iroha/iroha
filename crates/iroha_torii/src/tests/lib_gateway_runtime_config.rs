use ed25519_dalek::SigningKey;

use super::*;

#[derive(Debug)]
struct TestAcmeClient;

impl sorafs::gateway::AcmeClient for TestAcmeClient {
    fn qualification(
        &self,
    ) -> Result<sorafs::gateway::AcmeClientIdentityV1, sorafs::gateway::AcmeClientProbeError> {
        Ok(sorafs::gateway::AcmeClientIdentityV1 {
            provider_handle: "hsm://gateway/acme/primary".into(),
            revision: 17,
            policy_digest: [0x51; 32],
            test_marked: false,
        })
    }

    fn order_certificate(
        &self,
        _order: &sorafs::gateway::CertificateOrder,
    ) -> Result<sorafs::gateway::CertificateBundle, sorafs::gateway::AcmeClientError> {
        Err(sorafs::gateway::AcmeClientError::Rejected)
    }
}

#[derive(Debug)]
struct TestComplianceFeedTransport;

impl sorafs::gateway::GatewayComplianceFeedTransport for TestComplianceFeedTransport {
    fn qualification(
        &self,
    ) -> Result<
        sorafs::gateway::GatewayComplianceFeedTransportIdentityV1,
        sorafs::gateway::GatewayComplianceFeedTransportProbeError,
    > {
        let pins_by_hostname = BTreeMap::from([(
            "feed.example.test".to_owned(),
            BTreeSet::from([[0x71; 32], [0x72; 32]]),
        )]);
        Ok(sorafs::gateway::GatewayComplianceFeedTransportIdentityV1 {
            provider_handle: sorafs::gateway::GATEWAY_COMPLIANCE_FEED_TRANSPORT_HANDLE_V1
                .to_owned(),
            revision: sorafs::gateway::GATEWAY_COMPLIANCE_FEED_TRANSPORT_REVISION_V1,
            policy_digest: sorafs::gateway::gateway_compliance_feed_transport_policy_digest(
                &pins_by_hostname,
            )
            .expect("test feed policy digest"),
            test_marked: false,
        })
    }

    fn resolve(
        &self,
        _hostname: &str,
        _timeout: Duration,
    ) -> Result<Vec<IpAddr>, sorafs::gateway::GatewayComplianceError> {
        Err(sorafs::gateway::GatewayComplianceError::InvalidFeed(
            "test transport must not be invoked".into(),
        ))
    }

    fn fetch(
        &self,
        _request: &sorafs::gateway::GatewayComplianceFetchRequest,
    ) -> Result<
        sorafs::gateway::GatewayComplianceFetchResponse,
        sorafs::gateway::GatewayComplianceError,
    > {
        Err(sorafs::gateway::GatewayComplianceError::InvalidFeed(
            "test transport must not be invoked".into(),
        ))
    }
}

#[derive(Debug)]
struct TestStreamTokenRuntimeSigner {
    public_key: [u8; 32],
}

impl sorafs::StreamTokenRuntimeSigner for TestStreamTokenRuntimeSigner {
    fn handle(&self) -> &str {
        "pkcs11:prod/stream-token/v1"
    }

    fn public_key(&self) -> [u8; 32] {
        self.public_key
    }

    fn qualification(
        &self,
    ) -> Result<
        sorafs::StreamTokenRuntimeSignerQualificationV1,
        sorafs::StreamTokenRuntimeSignerProbeErrorV1,
    > {
        Ok(sorafs::StreamTokenRuntimeSignerQualificationV1::new(
            4, [0xb4; 32],
        ))
    }

    fn sign(
        &self,
        _signing_payload: &[u8],
    ) -> Result<[u8; ed25519_dalek::SIGNATURE_LENGTH], sorafs::StreamTokenSigningError> {
        Err(sorafs::StreamTokenSigningError::Refused)
    }
}

fn compliance_signer(
    signer_id: &str,
    signing_key_byte: u8,
) -> iroha_config::parameters::actual::SorafsGatewayComplianceSigner {
    let signing_key = SigningKey::from_bytes(&[signing_key_byte; 32]);
    iroha_config::parameters::actual::SorafsGatewayComplianceSigner {
        signer_id: signer_id.into(),
        public_key: signing_key.verifying_key().to_bytes(),
    }
}

fn acme_provider_binding() -> iroha_config::parameters::actual::SorafsGatewayRuntimeProviderBinding
{
    iroha_config::parameters::actual::SorafsGatewayRuntimeProviderBinding {
        provider_handle: "hsm://gateway/acme/primary".into(),
        revision: 17,
        policy_digest: [0x51; 32],
    }
}

fn compliance_feed_provider_binding()
-> iroha_config::parameters::actual::SorafsGatewayRuntimeProviderBinding {
    let pins_by_hostname = BTreeMap::from([(
        "feed.example.test".to_owned(),
        BTreeSet::from([[0x71; 32], [0x72; 32]]),
    )]);
    iroha_config::parameters::actual::SorafsGatewayRuntimeProviderBinding {
        provider_handle: sorafs::gateway::GATEWAY_COMPLIANCE_FEED_TRANSPORT_HANDLE_V1.into(),
        revision: sorafs::gateway::GATEWAY_COMPLIANCE_FEED_TRANSPORT_REVISION_V1,
        policy_digest: sorafs::gateway::gateway_compliance_feed_transport_policy_digest(
            &pins_by_hostname,
        )
        .expect("test feed transport policy digest"),
    }
}

fn compliance_config(
    checkpoint_path: PathBuf,
) -> iroha_config::parameters::actual::SorafsGatewayCompliance {
    iroha_config::parameters::actual::SorafsGatewayCompliance {
        checkpoint_path,
        feed_transport_provider: compliance_feed_provider_binding(),
        policy_id: [0xA5; 32],
        region_id: "apac".into(),
        gateway_id: "gateway-apac".into(),
        catalog_threshold: 2,
        catalog_signers: vec![
            compliance_signer("catalog-a", 0x11),
            compliance_signer("catalog-b", 0x22),
            compliance_signer("catalog-c", 0x33),
        ],
        revoked_catalog_signer_ids: vec!["catalog-c".into()],
        gateway_ack_threshold: 2,
        gateway_signers: vec![
            compliance_signer("gateway-apac", 0x44),
            compliance_signer("gateway-emea", 0x55),
            compliance_signer("gateway-na", 0x66),
        ],
        revoked_gateway_signer_ids: vec!["gateway-na".into()],
        feeds: vec![
            iroha_config::parameters::actual::SorafsGatewayComplianceFeed {
                feed_id: "governed-baseline".into(),
                url: "https://feed.example.test/catalog".into(),
                required: true,
                hosts: vec![
                    iroha_config::parameters::actual::SorafsGatewayComplianceFeedHost {
                        hostname: "feed.example.test".into(),
                        accepted_spki_sha256: vec![[0x71; 32], [0x72; 32]],
                    },
                ],
            },
        ],
        max_encoded_bytes: iroha_config::base::util::Bytes(4_096),
        max_decoded_bytes: iroha_config::base::util::Bytes(8_192),
        max_redirects: 4,
        max_dns_addresses: 6,
        connect_timeout: Duration::from_secs(7),
        total_timeout: Duration::from_secs(23),
        max_clock_skew: Duration::from_secs(301),
        max_feed_age: Duration::from_secs(3_601),
        max_catalog_validity: Duration::from_secs(7_201),
        max_history_entries: 37,
    }
}

#[test]
fn acme_runtime_mapping_preserves_every_resolved_field() {
    let source = iroha_config::parameters::actual::SorafsGatewayAcme {
        enabled: true,
        provider: Some(acme_provider_binding()),
        account_email: Some("gateway-ops@example.test".into()),
        directory_url: "https://acme.example.test/directory".into(),
        hostnames: vec![
            "gateway-a.example.test".into(),
            "gateway-b.example.test".into(),
        ],
        dns_provider_id: Some("runtime-dns-provider".into()),
        renewal_window: Duration::from_secs(91),
        retry_backoff: Duration::from_secs(92),
        retry_jitter: Duration::from_secs(93),
        challenges: iroha_config::parameters::actual::SorafsGatewayAcmeChallenges {
            dns01: true,
            tls_alpn_01: false,
        },
        ech_enabled: true,
    };

    let mapped = gateway_acme_config(&source);

    assert_eq!(mapped.enabled, source.enabled);
    assert_eq!(mapped.account_email, source.account_email);
    assert_eq!(mapped.directory_url, source.directory_url);
    assert_eq!(mapped.hostnames, source.hostnames);
    assert_eq!(mapped.dns_provider_id, source.dns_provider_id);
    assert_eq!(mapped.renewal_window, source.renewal_window);
    assert_eq!(mapped.retry_backoff, source.retry_backoff);
    assert_eq!(mapped.retry_jitter, source.retry_jitter);
    assert_eq!(mapped.challenge.dns01, source.challenges.dns01);
    assert_eq!(mapped.challenge.tls_alpn_01, source.challenges.tls_alpn_01);
    let source_provider = source
        .provider
        .as_ref()
        .expect("test ACME provider binding");
    let mapped_provider = gateway_runtime_provider_binding(source_provider);
    assert_eq!(
        mapped_provider.provider_handle(),
        source_provider.provider_handle.as_str()
    );
    assert_eq!(mapped_provider.revision(), source_provider.revision);
    assert_eq!(
        mapped_provider.policy_digest(),
        source_provider.policy_digest
    );
}

#[test]
fn compliance_runtime_mapping_preserves_every_resolved_field() {
    let source = compliance_config(PathBuf::from(
        "/var/lib/iroha/sorafs/compliance-checkpoint.norito",
    ));

    let mapped = gateway_compliance_controller_config(&source);

    assert_eq!(mapped.trust_policy.policy_id, source.policy_id);
    assert_eq!(mapped.region_scope, format!("region:{}", source.region_id));
    assert_eq!(
        mapped.gateway_scope,
        format!("gateway:{}", source.gateway_id)
    );
    assert_eq!(
        mapped.trust_policy.catalog_threshold,
        source.catalog_threshold
    );
    assert_eq!(
        mapped
            .trust_policy
            .catalog_signers
            .iter()
            .map(|signer| (&signer.signer_id, signer.public_key))
            .collect::<Vec<_>>(),
        source
            .catalog_signers
            .iter()
            .map(|signer| (&signer.signer_id, signer.public_key))
            .collect::<Vec<_>>()
    );
    assert_eq!(
        mapped.trust_policy.revoked_catalog_signer_ids,
        source.revoked_catalog_signer_ids
    );
    assert_eq!(
        mapped.trust_policy.gateway_ack_threshold,
        source.gateway_ack_threshold
    );
    assert_eq!(
        mapped
            .trust_policy
            .gateway_signers
            .iter()
            .map(|signer| (&signer.signer_id, signer.public_key))
            .collect::<Vec<_>>(),
        source
            .gateway_signers
            .iter()
            .map(|signer| (&signer.signer_id, signer.public_key))
            .collect::<Vec<_>>()
    );
    assert_eq!(
        mapped.trust_policy.revoked_gateway_signer_ids,
        source.revoked_gateway_signer_ids
    );
    assert_eq!(mapped.feeds.len(), 1);
    assert_eq!(mapped.feeds[0].feed_id, source.feeds[0].feed_id);
    assert_eq!(mapped.feeds[0].url, source.feeds[0].url);
    assert_eq!(mapped.feeds[0].required, source.feeds[0].required);
    assert_eq!(mapped.feeds[0].hosts.len(), 1);
    assert_eq!(
        mapped.feeds[0].hosts[0].hostname,
        source.feeds[0].hosts[0].hostname
    );
    assert_eq!(
        mapped.feeds[0].hosts[0].accepted_spki_sha256,
        source.feeds[0].hosts[0]
            .accepted_spki_sha256
            .iter()
            .copied()
            .collect::<BTreeSet<_>>()
    );
    assert_eq!(
        mapped.fetch_limits.max_encoded_bytes,
        usize::try_from(source.max_encoded_bytes.0).expect("test value fits usize")
    );
    assert_eq!(
        mapped.fetch_limits.max_decoded_bytes,
        usize::try_from(source.max_decoded_bytes.0).expect("test value fits usize")
    );
    assert_eq!(mapped.fetch_limits.max_redirects, source.max_redirects);
    assert_eq!(
        mapped.fetch_limits.max_dns_addresses,
        source.max_dns_addresses
    );
    assert_eq!(mapped.fetch_limits.connect_timeout, source.connect_timeout);
    assert_eq!(mapped.fetch_limits.total_timeout, source.total_timeout);
    assert_eq!(mapped.max_clock_skew_secs, source.max_clock_skew.as_secs());
    assert_eq!(mapped.max_feed_age_secs, source.max_feed_age.as_secs());
    assert_eq!(
        mapped.max_catalog_validity_secs,
        source.max_catalog_validity.as_secs()
    );
    assert_eq!(mapped.max_history_entries, source.max_history_entries);
    let mapped_provider = mapped
        .feed_transport_provider
        .as_ref()
        .expect("mapped feed transport provider");
    assert_eq!(
        mapped_provider.provider_handle(),
        source.feed_transport_provider.provider_handle.as_str()
    );
    assert_eq!(
        mapped_provider.revision(),
        source.feed_transport_provider.revision
    );
    assert_eq!(
        mapped_provider.policy_digest(),
        source.feed_transport_provider.policy_digest
    );
    mapped.validate().expect("mapped policy must remain valid");
}

#[test]
fn runtime_dependency_builders_retain_injected_instances() {
    let acme_client: Arc<dyn sorafs::gateway::AcmeClient> = Arc::new(TestAcmeClient);
    let compliance_transport: Arc<dyn sorafs::gateway::GatewayComplianceFeedTransport> =
        Arc::new(TestComplianceFeedTransport);
    let stream_token_signer: Arc<dyn sorafs::StreamTokenRuntimeSigner> =
        Arc::new(TestStreamTokenRuntimeSigner {
            public_key: SigningKey::from_bytes(&[0x54; 32])
                .verifying_key()
                .to_bytes(),
        });

    let dependencies = ToriiRuntimeDeps::new(routing::MaybeTelemetry::disabled())
        .with_sorafs_stream_token_signer(Arc::clone(&stream_token_signer))
        .with_sorafs_gateway_acme_client(Arc::clone(&acme_client))
        .with_sorafs_gateway_compliance_feed_transport(Arc::clone(&compliance_transport));

    assert!(Arc::ptr_eq(
        dependencies
            .sorafs_stream_token_signer
            .as_ref()
            .expect("stream-token signer retained"),
        &stream_token_signer
    ));
    assert!(Arc::ptr_eq(
        dependencies
            .sorafs_gateway_acme_client
            .as_ref()
            .expect("ACME client retained"),
        &acme_client
    ));
    assert!(Arc::ptr_eq(
        dependencies
            .sorafs_gateway_compliance_feed_transport
            .as_ref()
            .expect("compliance transport retained"),
        &compliance_transport
    ));
}

#[test]
fn gateway_security_builds_only_from_resolved_config_and_runtime_dependencies() {
    let checkpoint_dir = tempfile::tempdir().expect("temporary checkpoint directory");
    let checkpoint_dir = checkpoint_dir
        .path()
        .canonicalize()
        .expect("canonical temporary checkpoint directory");
    let acme_client: Arc<dyn sorafs::gateway::AcmeClient> = Arc::new(TestAcmeClient);
    let compliance_transport: Arc<dyn sorafs::gateway::GatewayComplianceFeedTransport> =
        Arc::new(TestComplianceFeedTransport);
    let mut config = iroha_config::parameters::actual::SorafsGateway::default();
    config.acme.enabled = true;
    config.acme.provider = Some(acme_provider_binding());
    config.acme.ech_enabled = true;
    config.compliance = Some(compliance_config(checkpoint_dir.join("checkpoint.norito")));

    let components = build_sorafs_gateway_security(
        &config,
        None,
        Some(acme_client),
        Some(Arc::clone(&compliance_transport)),
    );

    assert!(components.tls_automation.is_some());
    assert!(
        components
            .tls_state
            .try_read()
            .expect("TLS state lock")
            .header_value()
            .starts_with("ech-enabled")
    );
    assert!(components.compliance_controller.is_some());
    assert!(Arc::ptr_eq(
        components
            .compliance_feed_transport
            .as_ref()
            .expect("compliance transport retained"),
        &compliance_transport
    ));
}

#[test]
#[should_panic(
    expected = "torii.sorafs.gateway.acme is enabled but no runtime ACME client was injected"
)]
fn acme_enabled_without_runtime_client_fails_closed() {
    let mut config = iroha_config::parameters::actual::SorafsGateway::default();
    config.acme.enabled = true;
    config.acme.provider = Some(acme_provider_binding());

    let _ = build_sorafs_gateway_security(&config, None, None, None);
}

#[test]
#[should_panic(
    expected = "torii.sorafs.gateway.acme provider binding must be present exactly when ACME is enabled"
)]
fn acme_enabled_without_configured_provider_binding_fails_closed() {
    let mut config = iroha_config::parameters::actual::SorafsGateway::default();
    config.acme.enabled = true;

    let _ = build_sorafs_gateway_security(&config, None, Some(Arc::new(TestAcmeClient)), None);
}

#[test]
#[should_panic(expected = "injected SoraFS gateway ACME client failed exact startup qualification")]
fn stale_acme_runtime_provider_fails_closed_without_provider_details() {
    let mut config = iroha_config::parameters::actual::SorafsGateway::default();
    config.acme.enabled = true;
    let mut provider = acme_provider_binding();
    provider.revision += 1;
    config.acme.provider = Some(provider);

    let _ = build_sorafs_gateway_security(&config, None, Some(Arc::new(TestAcmeClient)), None);
}

#[test]
#[should_panic(
    expected = "torii.sorafs.gateway.compliance is enabled but no runtime authenticated feed transport was injected"
)]
fn compliance_enabled_without_runtime_transport_fails_closed() {
    let mut config = iroha_config::parameters::actual::SorafsGateway::default();
    config.compliance = Some(compliance_config(
        std::env::temp_dir().join("unused-compliance-checkpoint.norito"),
    ));

    let _ = build_sorafs_gateway_security(&config, None, None, None);
}
