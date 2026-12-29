use iroha_data_model::sorafs::moderation_ledger::REPAIR_LEDGER_MAX_LEASE_MS_V1;

use super::*;

fn valid_appeal_finance(
    signer_seed: u8,
    checkpoint_seed: u8,
) -> (SorafsAppealFinanceSettlement, KeyPair, KeyPair) {
    let signer = KeyPair::try_from_seed(vec![signer_seed; 32], Algorithm::Ed25519)
        .expect("derive settlement signer keypair");
    let checkpoint = KeyPair::try_from_seed(vec![checkpoint_seed; 32], Algorithm::Ed25519)
        .expect("derive checkpoint provider keypair");
    let config = SorafsAppealFinanceSettlement {
        submitter_signers: vec![SorafsAppealFinanceSignerBinding {
            handle: "pkcs11:appeal-finance-primary".to_owned(),
            authority: AccountId::new(signer.public_key().clone()),
            public_key_hex: hex::encode(signer.public_key().to_bytes().1),
            revision: 1,
            policy_digest_hex: hex::encode([signer_seed; 32]),
            valid_from_block_height: 1,
            revoked_at_block_height: None,
        }],
        checkpoint_provider: Some(SorafsAppealFinanceCheckpointBinding {
            handle: "kms:appeal-finance-checkpoint-primary".to_owned(),
            public_key_hex: hex::encode(checkpoint.public_key().to_bytes().1),
            revision: 1,
            policy_digest_hex: hex::encode([checkpoint_seed; 32]),
        }),
        ..SorafsAppealFinanceSettlement::default()
    };
    (config, signer, checkpoint)
}

#[test]
fn sorafs_repair_parse_rejects_unsafe_values_without_clamping() {
    let invalid = SorafsRepair {
        enabled: true,
        claim_ttl_secs: 0,
        heartbeat_interval_secs: 0,
        max_attempts: 0,
        worker_concurrency: 0,
    };
    let mut emitter = Emitter::new();
    let actual = invalid.parse(&mut emitter);
    assert!(emitter.into_result().is_err());
    assert_eq!(actual.claim_ttl_secs, 0);
    assert_eq!(actual.heartbeat_interval_secs, 0);
    assert_eq!(actual.max_attempts, 0);
    assert_eq!(actual.worker_concurrency, 0);

    for invalid in [
        SorafsRepair {
            claim_ttl_secs: u64::MAX,
            ..SorafsRepair::default()
        },
        SorafsRepair {
            claim_ttl_secs: REPAIR_LEDGER_MAX_LEASE_MS_V1 / 1_000 + 1,
            ..SorafsRepair::default()
        },
        SorafsRepair {
            heartbeat_interval_secs: defaults::sorafs::repair::CLAIM_TTL_SECS,
            ..SorafsRepair::default()
        },
        SorafsRepair {
            max_attempts: defaults::sorafs::repair::MAX_ATTEMPTS_LIMIT + 1,
            ..SorafsRepair::default()
        },
        SorafsRepair {
            worker_concurrency: defaults::sorafs::repair::WORKER_CONCURRENCY_LIMIT + 1,
            ..SorafsRepair::default()
        },
    ] {
        let mut emitter = Emitter::new();
        invalid.parse(&mut emitter);
        assert!(emitter.into_result().is_err());
    }

    let mut emitter = Emitter::new();
    let valid = SorafsRepair::default().parse(&mut emitter);
    assert!(emitter.into_result().is_ok());
    assert_eq!(
        valid.claim_ttl_secs,
        defaults::sorafs::repair::CLAIM_TTL_SECS
    );
}

#[test]
fn sorafs_gc_parse_clamps_legacy_zero_worker_values() {
    let gc = SorafsGc {
        enabled: true,
        state_dir: None,
        interval_secs: 0,
        max_deletions_per_run: 0,
        retention_grace_secs: 42,
    };
    let actual_gc = gc.parse();
    assert_eq!(actual_gc.interval_secs, 1);
    assert_eq!(actual_gc.max_deletions_per_run, 1);
    assert_eq!(actual_gc.retention_grace_secs, 42);
}

#[test]
fn sorafs_appeal_finance_settlement_parse_binds_only_public_runtime_identity() {
    let (mut config, key_pair, _) = valid_appeal_finance(0xA7, 0xA6);
    let authority = config.submitter_signers[0].authority.clone();
    config.submitter_signers[0].handle = "pkcs11:appeal-finance-a".to_owned();
    config.submitter_signers[0].revision = 7;
    config.submitter_signers[0].valid_from_block_height = 7;
    config.submitter_signers[0].revoked_at_block_height = Some(11);
    let checkpoint = config
        .checkpoint_provider
        .as_mut()
        .expect("checkpoint binding");
    checkpoint.handle = "kms:appeal-finance-checkpoint-a".to_owned();
    checkpoint.revision = 3;
    config.worker_scan_interval_ms = DurationMs(std::time::Duration::from_millis(30_000));
    config.worker_max_retry_attempts = 3;
    config.worker_max_pending = 128;
    config.worker_max_completed = 256;
    config.worker_max_dead_letters = 32;
    config.worker_checkpoint_max_bytes = 8 * 1024 * 1024;

    let mut emitter = Emitter::new();
    let actual = config.parse(&mut emitter);
    assert!(emitter.into_result().is_ok());

    assert_eq!(actual.submitter_signers.len(), 1);
    assert_eq!(actual.submitter_signers[0].authority, authority);
    assert_eq!(
        actual.submitter_signers[0].public_key,
        key_pair.public_key().clone()
    );
    assert_eq!(
        actual.submitter_signers[0].handle,
        "pkcs11:appeal-finance-a"
    );
    assert_eq!(actual.submitter_signers[0].valid_from_block_height, 7);
    assert_eq!(actual.submitter_signers[0].revision, 7);
    assert_eq!(actual.submitter_signers[0].policy_digest, [0xA7; 32]);
    assert_eq!(
        actual.submitter_signers[0].revoked_at_block_height,
        Some(11)
    );
    let checkpoint = actual
        .checkpoint_provider
        .expect("checkpoint provider binding");
    assert_eq!(checkpoint.handle, "kms:appeal-finance-checkpoint-a");
    assert_eq!(checkpoint.revision, 3);
    assert_eq!(checkpoint.policy_digest, [0xA6; 32]);
    assert_eq!(
        actual.worker_scan_interval,
        std::time::Duration::from_millis(30_000)
    );
    assert_eq!(actual.worker_max_retry_attempts, 3);
}

#[test]
fn sorafs_appeal_finance_settlement_rejects_test_marked_runtime_handles() {
    let (valid, _, _) = valid_appeal_finance(0xA8, 0xA9);
    for marker in [
        "null",
        "mock",
        "test",
        "dev",
        "fake",
        "dummy",
        "placeholder",
    ] {
        let mut config = valid.clone();
        config.submitter_signers[0].handle = format!("pkcs11:{marker}:appeal-finance");
        let mut emitter = Emitter::new();
        let _ = config.parse(&mut emitter);
        assert!(
            emitter.into_result().is_err(),
            "test-marked runtime handle component `{marker}` must fail closed"
        );
    }
}

#[test]
fn sorafs_appeal_finance_requires_distinct_qualified_checkpoint_provider() {
    let (mut valid, signer_key, _) = valid_appeal_finance(0xAB, 0xAC);
    let assert_invalid = |config: SorafsAppealFinanceSettlement| {
        let mut emitter = Emitter::new();
        let _ = config.parse(&mut emitter);
        assert!(emitter.into_result().is_err());
    };

    let mut missing_checkpoint = valid.clone();
    missing_checkpoint.checkpoint_provider = None;
    assert_invalid(missing_checkpoint);

    let mut shared_handle = valid.clone();
    let signer_handle = valid.submitter_signers[0].handle.clone();
    shared_handle
        .checkpoint_provider
        .as_mut()
        .expect("checkpoint binding")
        .handle = signer_handle;
    assert_invalid(shared_handle);

    let mut shared_key = valid.clone();
    shared_key
        .checkpoint_provider
        .as_mut()
        .expect("checkpoint binding")
        .public_key_hex = hex::encode(signer_key.public_key().to_bytes().1);
    assert_invalid(shared_key);

    valid.submitter_signers[0].revision = 0;
    valid.submitter_signers[0].policy_digest_hex = "00".repeat(32);
    let checkpoint = valid
        .checkpoint_provider
        .as_mut()
        .expect("checkpoint binding");
    checkpoint.revision = 0;
    checkpoint.policy_digest_hex = "00".repeat(32);
    assert_invalid(valid);
}

#[test]
fn sorafs_appeal_finance_defaults_bind_exact_baseline_asset_and_policies() {
    let mut emitter = Emitter::new();
    let actual = SorafsAppealFinanceSettlement::default().parse(&mut emitter);
    assert!(emitter.into_result().is_ok());

    assert_eq!(
        actual.asset_definition_id.to_string(),
        "5PgFjEiWr1iqE2a7Wp1R2gB4eVEB"
    );
    assert_eq!(actual.asset_scale, 9);
    assert_eq!(actual.pricing.version, "baseline-v1");
    assert_eq!(actual.pricing.quote_ttl_secs, 900);
    assert_eq!(actual.pricing.default_panel_size, 7);
    assert_eq!(actual.pricing.urgency_multipliers.normal.to_string(), "1");
    assert_eq!(actual.pricing.urgency_multipliers.high.to_string(), "1.2");

    let classes = &actual.pricing.classes;
    for (class, expected) in [
        (
            &classes.content,
            ("150", 50, "1", "100", "2", "100", "2500"),
        ),
        (&classes.access, ("200", 30, "1", "50", "2", "100", "2500")),
        (&classes.fraud, ("500", 20, "1", "50", "2", "100", "5000")),
        (&classes.other, ("120", 40, "1", "100", "2", "100", "2500")),
    ] {
        assert_eq!(class.base_rate_xor.to_string(), expected.0);
        assert_eq!(class.backlog_target, expected.1);
        assert_eq!(class.backlog_cap.to_string(), expected.2);
        assert_eq!(class.size_divisor_mb.to_string(), expected.3);
        assert_eq!(class.size_cap.to_string(), expected.4);
        assert_eq!(class.min_deposit_xor.to_string(), expected.5);
        assert_eq!(class.max_deposit_xor.to_string(), expected.6);
        assert_eq!(class.surge_multiplier.to_string(), "1");
    }

    assert_eq!(actual.settlement.version, "baseline-v1");
    assert_eq!(actual.settlement.default_panel_size, 7);
    assert_eq!(
        actual
            .settlement
            .panel_rewards
            .stipend_per_juror_xor
            .to_string(),
        "25"
    );
    assert_eq!(
        actual.settlement.panel_rewards.case_bonus_xor.to_string(),
        "10"
    );
    let rules = &actual.settlement.rules;
    for (rule, expected) in [
        (&rules.decisions.uphold, ("0", "1")),
        (&rules.decisions.overturn, ("1", "0")),
        (&rules.decisions.modify, ("1", "0")),
        (&rules.withdrawn_before_panel, ("0.9", "0")),
        (&rules.withdrawn_after_panel, ("0", "1")),
        (&rules.frivolous, ("0.5", "0.5")),
        (&rules.escalated, ("0", "0")),
    ] {
        assert_eq!(rule.refund_rate.to_string(), expected.0);
        assert_eq!(rule.treasury_rate.to_string(), expected.1);
    }
}

#[test]
fn sorafs_appeal_finance_policy_overrides_reach_actual_config() {
    let mut config = SorafsAppealFinanceSettlement::default();
    config.pricing.version = "pricing-v2".to_owned();
    config.pricing.quote_ttl_secs = 1_200;
    config.pricing.classes.content.base_rate_xor =
        "175.25".parse().expect("canonical XOR quantity");
    config.settlement.version = "settlement-v2".to_owned();
    config.settlement.rules.decisions.overturn.refund_rate =
        "0.75".parse().expect("canonical rate");
    config.settlement.rules.decisions.overturn.treasury_rate =
        "0.25".parse().expect("canonical rate");

    let mut emitter = Emitter::new();
    let actual = config.parse(&mut emitter);
    assert!(emitter.into_result().is_ok());
    assert_eq!(actual.pricing.version, "pricing-v2");
    assert_eq!(actual.pricing.quote_ttl_secs, 1_200);
    assert_eq!(
        actual.pricing.classes.content.base_rate_xor.to_string(),
        "175.25"
    );
    assert_eq!(actual.settlement.version, "settlement-v2");
    assert_eq!(
        actual
            .settlement
            .rules
            .decisions
            .overturn
            .refund_rate
            .to_string(),
        "0.75"
    );
}

#[test]
fn sorafs_appeal_finance_rejects_invalid_asset_and_policy_bounds() {
    let mut config = SorafsAppealFinanceSettlement::default();
    config.asset_definition_id = AssetDefinitionId::new(
        DomainId::try_new("xor", "universal").expect("domain id"),
        "other".parse().expect("asset definition name"),
    );
    config.asset_scale = 8;
    config.pricing.quote_ttl_secs = 0;
    config.pricing.classes.content.base_rate_xor = XorQuantity::zero();
    config.settlement.rules.decisions.uphold.refund_rate = Numeric::one();

    let mut emitter = Emitter::new();
    let _ = config.parse(&mut emitter);
    assert!(
        emitter.into_result().is_err(),
        "wrong XOR asset/scale, unbounded pricing, and over-allocated settlement must fail closed"
    );
}

#[test]
fn sorafs_appeal_finance_rejects_mismatched_default_panel_sizes() {
    let mut config = SorafsAppealFinanceSettlement::default();
    config.settlement.default_panel_size = config.pricing.default_panel_size + 1;

    let mut emitter = Emitter::new();
    let _ = config.parse(&mut emitter);
    assert!(
        emitter.into_result().is_err(),
        "pricing and settlement must not derive different default panel sizes"
    );
}

#[test]
fn sorafs_appeal_finance_rejects_noncanonical_policy_versions() {
    for version in [
        "Baseline-v1",
        "baseline_v1",
        "baseline-v0",
        "baseline-v01",
        "baseline-v1-revision-2",
    ] {
        let mut config = SorafsAppealFinanceSettlement::default();
        config.pricing.version = version.to_owned();

        let mut emitter = Emitter::new();
        let _ = config.parse(&mut emitter);
        assert!(
            emitter.into_result().is_err(),
            "noncanonical policy version `{version}` must fail closed"
        );
    }
}

#[test]
fn sorafs_appeal_finance_settlement_rejects_wrong_key_and_overlapping_rotation() {
    let wrong = KeyPair::try_from_seed(vec![0xA9; 32], Algorithm::Ed25519)
        .expect("derive wrong settlement submitter keypair");
    let (mut config, _, _) = valid_appeal_finance(0xA8, 0xAA);
    config.submitter_signers[0].handle = "pkcs11:appeal-finance-old".to_owned();
    config.submitter_signers[0].public_key_hex = hex::encode(wrong.public_key().to_bytes().1);
    config.submitter_signers[0].revoked_at_block_height = Some(10);
    let mut overlapping = config.submitter_signers[0].clone();
    overlapping.handle = "pkcs11:appeal-finance-new".to_owned();
    overlapping.valid_from_block_height = 9;
    overlapping.revoked_at_block_height = None;
    config.submitter_signers.push(overlapping);

    let mut emitter = Emitter::new();
    let _ = config.parse(&mut emitter);
    assert!(
        emitter.into_result().is_err(),
        "wrong key identity and overlapping rotation must fail closed"
    );
}

#[test]
fn sorafs_appeal_finance_settlement_rejects_retired_private_key_field() {
    use iroha_config_base::toml::TomlSource;

    let outer: toml::Table =
        toml::from_str("submitter_private_keys = []").expect("parse retired outer field");
    let outer_error = ConfigReader::new()
        .with_toml_source(TomlSource::inline(outer))
        .read_and_complete::<SorafsAppealFinanceSettlement>()
        .expect_err("retired configured private keys must be unknown");
    assert!(
        format!("{outer_error:?}").contains("submitter_private_keys"),
        "unexpected outer-field error: {outer_error:?}"
    );

    let key_pair =
        KeyPair::try_from_seed(vec![0xAA; 32], Algorithm::Ed25519).expect("derive signer fixture");
    let authority = AccountId::new(key_pair.public_key().clone());
    let public_key_hex = hex::encode(key_pair.public_key().to_bytes().1);
    let valid_without_height: toml::Table = toml::from_str(&format!(
        r#"
submitter_signers = [{{
    handle = "pkcs11://appeal-settlement"
    authority = "{authority}"
    public_key_hex = "{public_key_hex}"
    revision = 1
    policy_digest_hex = "{}"
}}]
"#,
        "aa".repeat(32),
    ))
    .expect("parse signer with default activation height");
    let decoded = ConfigReader::new()
        .with_toml_source(TomlSource::inline(valid_without_height))
        .read_and_complete::<SorafsAppealFinanceSettlement>()
        .expect("signer activation height defaults inside vector decoding");
    assert_eq!(decoded.submitter_signers[0].valid_from_block_height, 1);

    let nested: toml::Table = toml::from_str(&format!(
        r#"
submitter_signers = [{{
    handle = "pkcs11://appeal-settlement"
    authority = "{authority}"
    public_key_hex = "{}"
    revision = 1
    policy_digest_hex = "{}"
    valid_from_block_height = 1
    retired_private_key_hex = "{}"
}}]
"#,
        public_key_hex,
        "aa".repeat(32),
        "11".repeat(32),
    ))
    .expect("parse retired signer field");
    let nested_error = ConfigReader::new()
        .with_toml_source(TomlSource::inline(nested))
        .read_and_complete::<SorafsAppealFinanceSettlement>()
        .expect_err("retired signer private key must be unknown");
    assert!(
        format!("{nested_error:?}").contains("retired_private_key_hex"),
        "unexpected signer-field error: {nested_error:?}"
    );
}

#[test]
fn sorafs_appeal_finance_settlement_rejects_unbounded_worker_policy() {
    let config = SorafsAppealFinanceSettlement {
        worker_scan_interval_ms: DurationMs(std::time::Duration::ZERO),
        worker_max_retry_attempts: 1_025,
        worker_checkpoint_max_bytes: 4 * 1024 - 1,
        ..SorafsAppealFinanceSettlement::default()
    };

    let mut emitter = Emitter::new();
    let _ = config.parse(&mut emitter);
    assert!(
        emitter.into_result().is_err(),
        "zero scan cadence, excessive retries, and undersized checkpoints must fail closed"
    );
}
