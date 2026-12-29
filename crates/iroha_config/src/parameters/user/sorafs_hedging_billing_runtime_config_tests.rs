use super::*;

fn absolute_state_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        PathBuf::from(r"C:\iroha\sorafs\hedging-billing")
    }
    #[cfg(not(target_os = "windows"))]
    {
        PathBuf::from("/var/lib/iroha/sorafs/hedging-billing")
    }
}

fn absolute_service_policy_path() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        PathBuf::from(r"C:\iroha\hedging-billing-policy.to")
    }
    #[cfg(not(target_os = "windows"))]
    {
        PathBuf::from("/etc/iroha/hedging-billing-policy.to")
    }
}

fn absolute_feed_policy_path() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        PathBuf::from(r"C:\iroha\hedging-feed-policy.to")
    }
    #[cfg(not(target_os = "windows"))]
    {
        PathBuf::from("/etc/iroha/hedging-feed-policy.to")
    }
}

fn valid_config() -> SorafsHedgingBillingRuntimeConfig {
    SorafsHedgingBillingRuntimeConfig {
        enabled: true,
        state_dir: absolute_state_dir(),
        service_policy_path: Some(absolute_service_policy_path()),
        service_policy_digest_hex: Some("41".repeat(32)),
        finalized_query_handle: Some("ledger.billing.finalized".to_owned()),
        finalized_query_revision: Some(11),
        finalized_query_policy_digest_hex: Some("51".repeat(32)),
        journal_verifier_handle: Some("consensus.billing.verifier".to_owned()),
        journal_verifier_revision: Some(12),
        journal_verifier_policy_digest_hex: Some("52".repeat(32)),
        statement_signer_handle: Some("hsm.billing.statement".to_owned()),
        statement_signer_revision: Some(13),
        statement_signer_policy_digest_hex: Some("53".repeat(32)),
        statement_publisher_handle: Some("publisher.billing.immutable".to_owned()),
        statement_publisher_revision: Some(14),
        statement_publisher_policy_digest_hex: Some("54".repeat(32)),
        acknowledgement_authority_handle: Some("authority.billing.ack".to_owned()),
        acknowledgement_authority_revision: Some(15),
        acknowledgement_authority_policy_digest_hex: Some("55".repeat(32)),
        epoch_witness_store_handle: Some("sealed.billing.epoch".to_owned()),
        epoch_witness_store_revision: Some(16),
        epoch_witness_store_policy_digest_hex: Some("56".repeat(32)),
        ..SorafsHedgingBillingRuntimeConfig::default()
    }
}

#[test]
fn disabled_default_is_inert() {
    let mut emitter = Emitter::new();
    assert!(
        SorafsHedgingBillingRuntimeConfig::default()
            .parse(false, None, &mut emitter)
            .is_none()
    );
    assert!(emitter.into_result().is_ok());
}

#[test]
fn disabled_policy_rejects_stale_provider_qualification_fields() {
    let mut config = SorafsHedgingBillingRuntimeConfig::default();
    config.finalized_query_revision = Some(1);
    config.finalized_query_policy_digest_hex = Some("51".repeat(32));

    let mut emitter = Emitter::new();
    assert!(config.parse(false, None, &mut emitter).is_none());
    assert!(emitter.into_result().is_err());
}

#[test]
fn enabled_policy_parses_without_credentials_or_execution_adapter() {
    let mut emitter = Emitter::new();
    let feed_path = absolute_feed_policy_path();
    let parsed = valid_config()
        .parse(true, Some(feed_path.as_path()), &mut emitter)
        .expect("enabled runtime policy");
    assert!(emitter.into_result().is_ok());
    assert_eq!(parsed.service_policy_digest, [0x41; 32]);
    assert_eq!(parsed.poll_interval, Duration::from_secs(1));
    assert_eq!(parsed.max_pages_per_tick, 256);
    assert_eq!(parsed.max_period_closes_per_tick, 32);
    assert_eq!(parsed.max_delivery_operations_per_tick, 256);
    assert_eq!(parsed.max_finalized_lag_blocks, 2);
    assert_eq!(parsed.finalized_query_revision, 11);
    assert_eq!(parsed.finalized_query_policy_digest, [0x51; 32]);
    assert_eq!(parsed.journal_verifier_revision, 12);
    assert_eq!(parsed.journal_verifier_policy_digest, [0x52; 32]);
    assert_eq!(parsed.statement_signer_revision, 13);
    assert_eq!(parsed.statement_signer_policy_digest, [0x53; 32]);
    assert_eq!(parsed.statement_publisher_revision, 14);
    assert_eq!(parsed.statement_publisher_policy_digest, [0x54; 32]);
    assert_eq!(parsed.acknowledgement_authority_revision, 15);
    assert_eq!(parsed.acknowledgement_authority_policy_digest, [0x55; 32]);
    assert_eq!(parsed.epoch_witness_store_revision, 16);
    assert_eq!(parsed.epoch_witness_store_policy_digest, [0x56; 32]);
}

#[test]
fn enabled_policy_rejects_missing_and_nonproduction_bindings() {
    let mut config = valid_config();
    config.state_dir = PathBuf::from("relative/state");
    config.service_policy_digest_hex = Some("AA".repeat(32));
    config.finalized_query_handle = Some("mock-query.test".to_owned());
    config.finalized_query_revision = Some(0);
    config.finalized_query_policy_digest_hex = Some("00".repeat(32));
    config.journal_verifier_handle = None;
    config.journal_verifier_policy_digest_hex = Some("AA".repeat(32));
    config.poll_interval_ms = 0;
    config.max_period_closes_per_tick = 0;
    config.max_finalized_lag_blocks = 0;

    let mut emitter = Emitter::new();
    assert!(config.parse(false, None, &mut emitter).is_none());
    assert!(emitter.into_result().is_err());
}
