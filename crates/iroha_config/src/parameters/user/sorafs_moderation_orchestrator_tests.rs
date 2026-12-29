use super::*;

fn maintenance_authority() -> String {
    let keypair = KeyPair::try_from_seed(vec![0x6D; 32], Algorithm::Ed25519).expect("test keypair");
    AccountId::new(keypair.public_key().clone()).to_string()
}

fn valid_config() -> SorafsModerationOrchestrator {
    SorafsModerationOrchestrator {
        enabled: true,
        checkpoint_path: PathBuf::from("/var/lib/iroha/sorafs/moderation/orchestrator.norito"),
        checkpoint_store_handle: Some("sealed-cas.sorafs.moderation-checkpoint.primary".to_owned()),
        checkpoint_store_revision: Some(10),
        checkpoint_store_policy_digest_hex: Some("a0".repeat(32)),
        maintenance_authority: Some(maintenance_authority()),
        transaction_signer_handle: Some("hsm.sorafs.moderation-transaction.primary".to_owned()),
        transaction_signer_revision: Some(11),
        transaction_signer_policy_digest_hex: Some("a1".repeat(32)),
        strict_ingress_handle: Some("torii.sorafs.moderation-strict-ingress.primary".to_owned()),
        strict_ingress_revision: Some(12),
        strict_ingress_policy_digest_hex: Some("a2".repeat(32)),
        settlement_handoff_handle: Some("settlement.sorafs.moderation.primary".to_owned()),
        settlement_handoff_revision: Some(13),
        settlement_handoff_policy_digest_hex: Some("a3".repeat(32)),
        publication_handoff_handle: Some(
            "governance-dag.sorafs.moderation-publication.primary".to_owned(),
        ),
        publication_handoff_revision: Some(14),
        publication_handoff_policy_digest_hex: Some("a4".repeat(32)),
        panel_notification_handle: Some(
            "messaging.sorafs.moderation-notification.primary".to_owned(),
        ),
        panel_notification_revision: Some(15),
        panel_notification_policy_digest_hex: Some("a5".repeat(32)),
        ..SorafsModerationOrchestrator::default()
    }
}

#[test]
fn disabled_default_is_inert() {
    let mut emitter = Emitter::new();
    assert!(
        SorafsModerationOrchestrator::default()
            .parse(false, &mut emitter)
            .is_none()
    );
    assert!(emitter.into_result().is_ok());
}

#[test]
fn enabled_policy_parses_without_runtime_secrets() {
    let mut emitter = Emitter::new();
    let parsed = valid_config()
        .parse(true, &mut emitter)
        .expect("enabled policy");
    assert!(emitter.into_result().is_ok());
    assert!(parsed.checkpoint_path.is_absolute());
    assert_eq!(parsed.checkpoint_store_revision, 10);
    assert_eq!(parsed.checkpoint_store_policy_digest, [0xa0; 32]);
    assert_eq!(
        parsed.maintenance_authority.to_string(),
        maintenance_authority()
    );
    assert_eq!(
        parsed.transaction_signer_handle,
        "hsm.sorafs.moderation-transaction.primary"
    );
    assert_eq!(parsed.transaction_signer_revision, 11);
    assert_eq!(parsed.transaction_signer_policy_digest, [0xa1; 32]);
    assert_eq!(parsed.strict_ingress_revision, 12);
    assert_eq!(parsed.strict_ingress_policy_digest, [0xa2; 32]);
    assert_eq!(parsed.settlement_handoff_revision, 13);
    assert_eq!(parsed.settlement_handoff_policy_digest, [0xa3; 32]);
    assert_eq!(parsed.publication_handoff_revision, 14);
    assert_eq!(parsed.publication_handoff_policy_digest, [0xa4; 32]);
    assert_eq!(parsed.panel_notification_revision, 15);
    assert_eq!(parsed.panel_notification_policy_digest, [0xa5; 32]);
    assert_eq!(
        parsed.max_cases,
        usize::try_from(defaults::sorafs::storage::moderation_orchestrator::MAX_CASES)
            .expect("default fits usize")
    );
    assert_eq!(
        parsed.checkpoint_max_bytes.0,
        defaults::sorafs::storage::moderation_orchestrator::CHECKPOINT_MAX_BYTES.0
    );
    assert_eq!(parsed.worker_interval, Duration::from_secs(1));
}

#[test]
fn enabled_policy_fails_closed_on_storage_path_and_bound_violations() {
    let mut config = valid_config();
    config.checkpoint_path = PathBuf::from("relative/orchestrator.norito");
    config.max_cases = 0;
    config.max_events = 1_000_001;
    config.max_outbox_entries = 0;
    config.max_idempotency_records = 0;
    config.max_handoffs = 0;
    config.max_submit_attempts = 0;
    config.checkpoint_max_bytes = Bytes(32 * 1024 * 1024 + 1);
    config.worker_interval_ms = 0;
    config.maintenance_batch_limit = 0;

    let mut emitter = Emitter::new();
    let _ = config.parse(false, &mut emitter);
    assert!(emitter.into_result().is_err());
}

#[test]
fn disabled_policy_rejects_stale_authority_claims() {
    let mut config = SorafsModerationOrchestrator::default();
    config.maintenance_authority = Some(maintenance_authority());
    let mut emitter = Emitter::new();
    assert!(config.parse(false, &mut emitter).is_none());
    assert!(emitter.into_result().is_err());
}

#[test]
fn enabled_policy_rejects_invalid_runtime_qualifications() {
    let mut config = valid_config();
    config.checkpoint_store_revision = Some(0);
    config.transaction_signer_handle = Some("mock.moderation-signer".to_owned());
    config.strict_ingress_revision = Some(0);
    config.settlement_handoff_policy_digest_hex = Some("00".repeat(32));
    config.publication_handoff_policy_digest_hex = Some("A4".repeat(32));
    config.panel_notification_revision = None;
    let mut emitter = Emitter::new();
    assert!(config.parse(true, &mut emitter).is_none());
    assert!(emitter.into_result().is_err());
}

#[test]
fn enabled_policy_requires_canonical_authority() {
    let mut config = valid_config();
    config.maintenance_authority = Some("not-an-account".to_owned());
    let mut emitter = Emitter::new();
    assert!(config.parse(true, &mut emitter).is_none());
    assert!(emitter.into_result().is_err());
}
