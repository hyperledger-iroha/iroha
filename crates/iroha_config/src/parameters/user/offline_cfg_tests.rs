use core::str::FromStr;

use super::*;
use iroha_data_model::DomainId;

fn bundled_tables_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../codec/rans/tables/rans_seed0.toml")
        .canonicalize()
        .expect("deterministic bundled rANS tables must exist")
}

fn streaming_codec(entropy_mode: impl Into<String>) -> StreamingCodec {
    StreamingCodec {
        cabac_mode: WithOrigin::inline(CabacMode::Disabled),
        trellis_blocks: WithOrigin::inline(Vec::new()),
        rans_tables_path: WithOrigin::inline(bundled_tables_path()),
        entropy_mode: WithOrigin::inline(entropy_mode.into()),
        bundle_width: WithOrigin::inline(2),
        bundle_accel: WithOrigin::inline(defaults::streaming::codec::bundle_accel()),
    }
}

#[test]
fn resolve_logger_filters() {
    let mut cfg = Logger {
        level: Level::INFO,
        filter: None,
        format: <_>::default(),
        terminal_colors: false,
    };
    assert_eq!(format!("{}", cfg.resolve_filter()), "info");

    cfg.filter = Some("iroha_core=debug".parse().unwrap());
    assert_eq!(format!("{}", cfg.resolve_filter()), "info,iroha_core=debug");

    cfg.level = Level::WARN;
    cfg.filter = Some("info".parse().unwrap());
    assert_eq!(format!("{}", cfg.resolve_filter()), "warn,info");
}
#[test]
fn codec_parse_requires_cabac_build_flag() {
    if norito::streaming::CABAC_BUILD_AVAILABLE {
        // Nothing to assert when CABAC was compiled in for this test binary.
        return;
    }
    let mut codec = streaming_codec(defaults::streaming::codec::entropy_mode());
    codec.cabac_mode = WithOrigin::inline(CabacMode::Forced);
    let mut emitter = Emitter::new();
    assert!(codec.parse(&mut emitter).is_none());
    assert!(emitter.into_result().is_err());
}

#[test]
fn codec_parse_rejects_missing_rans_tables() {
    let mut codec = streaming_codec(defaults::streaming::codec::entropy_mode());
    codec.rans_tables_path = WithOrigin::inline("codec/rans/tables/does_not_exist.toml".into());
    let mut emitter = Emitter::new();
    assert!(codec.parse(&mut emitter).is_none());
    assert!(emitter.into_result().is_err());
}

#[test]
fn codec_parse_rejects_unknown_entropy_mode() {
    let codec = streaming_codec("invalid");
    let mut emitter = Emitter::new();
    assert!(codec.parse(&mut emitter).is_none());
    assert!(emitter.into_result().is_err());
}

#[test]
fn codec_parse_enforces_bundled_build_support() {
    assert!(
        norito::streaming::BUNDLED_RANS_BUILD_AVAILABLE,
        "Bundled rANS must be compiled in for the first release; rebuild with ENABLE_RANS_BUNDLES=1"
    );
    let codec = streaming_codec(EntropyMode::RansBundled.to_string());
    let mut emitter = Emitter::new();
    let parsed = codec
        .parse(&mut emitter)
        .expect("bundled builds should allow rans_bundled");
    assert_eq!(parsed.entropy_mode, EntropyMode::RansBundled);
    assert_eq!(parsed.bundle_width, 2);
    assert!(emitter.into_result().is_ok());
}

#[test]
fn codec_parse_allows_bundle_accel_when_bundled_mode_is_available() {
    assert!(
        norito::streaming::BUNDLED_RANS_BUILD_AVAILABLE,
        "Bundled rANS must be compiled in for the first release; rebuild with ENABLE_RANS_BUNDLES=1"
    );
    let mut codec = streaming_codec(EntropyMode::RansBundled.to_string());
    codec.bundle_accel = WithOrigin::inline("cpu_simd".to_owned());
    let mut emitter = Emitter::new();
    let parsed = codec
        .parse(&mut emitter)
        .expect("bundled mode should parse");
    assert_eq!(parsed.entropy_mode, EntropyMode::RansBundled);
    assert_eq!(parsed.bundle_accel, actual::BundleAcceleration::CpuSimd);
    assert!(emitter.into_result().is_ok());
}

#[test]
fn codec_parse_rejects_gpu_acceleration_on_cpu_only_builds() {
    if norito::streaming::BUNDLED_RANS_GPU_BUILD_AVAILABLE {
        // Acceptance is covered by runtime gating when GPU support is compiled in.
        return;
    }
    let mut codec = streaming_codec(EntropyMode::RansBundled.to_string());
    codec.bundle_accel = WithOrigin::inline("gpu".to_owned());
    let mut emitter = Emitter::new();
    assert!(
        codec.parse(&mut emitter).is_none(),
        "CPU-only builds must reject bundle_accel = \"gpu\" during parsing"
    );
    assert!(
        emitter.into_result().is_err(),
        "emitter should record the GPU gating failure"
    );
}

#[test]
fn iso_bridge_json_deserializes() {
    let asset_definition = AssetDefinitionId::new(
        DomainId::try_new("fin", "universal").expect("domain"),
        "usd".parse().expect("name"),
    )
    .to_string();
    let json = include_str!(
        "../../../tests/fixtures/user_parameters/iso_bridge_json_deserializes_01.conf"
    )
    .replace("__ASSET_DEFINITION__", &asset_definition);

    let parsed: IsoBridge = norito::json::from_json(&json).expect("valid iso bridge JSON");

    assert!(parsed.enabled);
    assert_eq!(
        parsed.max_body_bytes.get(),
        defaults::torii::ISO_BRIDGE_MAX_BODY_BYTES.get()
    );
    assert_eq!(parsed.dedupe_ttl_secs, 120);
    assert_eq!(parsed.default_profile, "swift-cbpr-plus");
    assert_eq!(parsed.store_retention_secs, 86_400);
    assert_eq!(parsed.store_max_records, 1_000);
    assert!(parsed.audit_export_dir.is_none());
    assert_eq!(parsed.profiles[0].id, "swift-cbpr-plus");
    assert_eq!(
        parsed.profiles[0].revoked_certificate_sha256,
        vec!["3333333333333333333333333333333333333333333333333333333333333333"]
    );
    assert_eq!(
        parsed.profiles[0].message_profiles[0].amount_minor_units[0].currency,
        "USD"
    );
    let signer = parsed.signer.expect("signer present");
    assert_eq!(
        signer.account_id,
        "sorauﾛ1PﾉｳﾇmEｴWｵebHﾑ6ﾔﾙｲヰiwuCWErJ7uｽoPGｱﾔnjﾑKﾋTCW2PV"
    );
    assert_eq!(parsed.account_aliases[0].iban, "DE137017");
    assert_eq!(parsed.currency_assets[0].currency, "USD");
    assert_eq!(parsed.currency_assets[0].asset_definition, asset_definition);
    assert_eq!(
        parsed.currency_assets[0].max_amount,
        Quantity::from(1_000_000_u64)
    );
    assert_eq!(parsed.reference_data.refresh_interval_secs, 3600);
    assert!(parsed.reference_data.isin_crosswalk_path.is_none());
    assert!(parsed.reference_data.csd_venue_path.is_none());
    assert!(parsed.reference_data.securities_account_path.is_none());
    assert!(parsed.reference_data.cash_leg_path.is_none());
}

#[test]
fn iso_bridge_json_rejects_legacy_xml_signature_pin_aliases() {
    for legacy_field in ["trusted_public_key_sha256", "trusted_certificate_sha256"] {
        let json = format!(
            r#"{{
                    "enabled": false,
                    "dedupe_ttl_secs": 120,
                    "default_profile": "generic-iso20022",
                    "profiles": [
                        {{
                            "id": "legacy-pins",
                            "rail": "generic-iso20022",
                            "revoked_certificate_sha256": [],
                            "required_reference_datasets": [],
                            "message_profiles": [
                                {{
                                    "message_type": "pacs.008",
                                    "direction": "inbound",
                                    "versions": ["pacs.008.001.08"],
                                    "business_services": [],
                                    "require_app_header": false,
                                    "require_business_service": false,
                                    "require_uetr": false,
                                    "structured_address_mode": "permissive",
                                    "supplementary_data_max_bytes": 4096,
                                    "amount_minor_units": []
                                }}
                            ],
                            "{legacy_field}": [
                                "1111111111111111111111111111111111111111111111111111111111111111"
                            ]
                        }}
                    ],
                    "store_dir": null,
                    "store_retention_secs": 86400,
                    "store_max_records": 1000,
                    "audit_export_dir": null,
                    "embedded_signature_policy": null,
                    "signer": null,
                    "account_aliases": [],
                    "currency_assets": [],
                    "reference_data": {{
                        "refresh_interval_secs": 3600,
                        "isin_crosswalk_path": null,
                        "bic_lei_path": null,
                        "mic_directory_path": null,
                        "csd_venue_path": null,
                        "securities_account_path": null,
                        "cash_leg_path": null
                    }}
                }}"#
        );

        let err = norito::json::from_json::<IsoBridge>(&json)
            .expect_err("legacy XML signature pin aliases must be rejected");
        assert!(
            err.to_string().contains(legacy_field),
            "unexpected legacy alias error for {legacy_field}: {err}"
        );
    }
}

fn iso_bridge_with_asset(asset_definition: &str) -> IsoBridge {
    IsoBridge {
        enabled: true,
        max_body_bytes: defaults::torii::ISO_BRIDGE_MAX_BODY_BYTES,
        dedupe_ttl_secs: 120,
        default_profile: "generic-iso20022".to_owned(),
        profiles: Vec::new(),
        store_dir: None,
        store_retention_secs: defaults::torii::ISO_BRIDGE_STORE_RETENTION_SECS,
        store_max_records: defaults::torii::ISO_BRIDGE_STORE_MAX_RECORDS,
        audit_export_dir: None,
        embedded_signature_policy: None,
        signer: None,
        account_aliases: Vec::new(),
        currency_assets: vec![IsoCurrencyAsset {
            currency: "USD".to_owned(),
            asset_definition: asset_definition.to_owned(),
            max_amount: Quantity::from(1_000_000_u64),
        }],
        reference_data: IsoReferenceData::default(),
    }
}

#[test]
fn iso_bridge_parse_accepts_asset_alias_selector() {
    let cfg = iso_bridge_with_asset("usd#fin");

    let parsed = cfg.parse();
    assert_eq!(parsed.currency_assets[0].asset_definition, "usd#fin");
}

#[test]
fn iso_bridge_parse_rejects_invalid_asset_selector() {
    let cfg = iso_bridge_with_asset("invalid selector");

    let panic = std::panic::catch_unwind(|| cfg.parse());
    assert!(panic.is_err(), "expected invalid asset definition to panic");
}

fn pin_approval_signer(
    signer_id: &str,
    keypair: &KeyPair,
    valid_from_block_height: u64,
    revoked_at_block_height: Option<u64>,
) -> SorafsPinApprovalSigner {
    let (_, public_key_bytes) = keypair
        .public_key()
        .try_to_bytes()
        .expect("test Ed25519 key encodes");
    SorafsPinApprovalSigner {
        signer_id: signer_id.to_owned(),
        public_key_hex: hex::encode(public_key_bytes),
        valid_from_block_height,
        revoked_at_block_height,
    }
}

#[test]
fn sorafs_pin_approval_roster_defaults_fail_closed_when_enabled() {
    let defaults = SorafsPinPolicyConstraints::default();
    assert!(!defaults.require_council_signatures);
    assert_eq!(
        defaults.approval_quorum,
        crate::parameters::defaults::governance::sorafs_pin_policy::APPROVAL_QUORUM
    );
    assert!(defaults.approval_signers.is_empty());

    let enabled_without_roster = SorafsPinPolicyConstraints {
        require_council_signatures: true,
        ..SorafsPinPolicyConstraints::default()
    };
    assert!(
        std::panic::catch_unwind(|| enabled_without_roster.parse()).is_err(),
        "council approval must not accept an empty trusted roster"
    );
}

#[test]
fn sorafs_pin_approval_roster_parses_canonical_rotation_windows() {
    let key_a = KeyPair::try_random_with_algorithm(Algorithm::Ed25519)
        .expect("test Ed25519 key generation");
    let key_b = KeyPair::try_random_with_algorithm(Algorithm::Ed25519)
        .expect("test Ed25519 key generation");
    let config = SorafsPinPolicyConstraints {
        require_council_signatures: true,
        approval_quorum: 2,
        approval_signers: vec![
            pin_approval_signer("council-a-v1", &key_a, 1, Some(10)),
            pin_approval_signer("council-b-v2", &key_b, 8, None),
        ],
        ..SorafsPinPolicyConstraints::default()
    };

    let parsed = config.parse();
    assert_eq!(parsed.approval_quorum, 2);
    assert_eq!(parsed.approval_signers.len(), 2);
    assert!(parsed.approval_signers[0].is_active_at(1));
    assert!(!parsed.approval_signers[0].is_active_at(10));
    assert!(!parsed.approval_signers[1].is_active_at(7));
    assert!(parsed.approval_signers[1].is_active_at(8));
}

#[test]
fn sorafs_pin_approval_roster_rejects_quorum_duplicate_and_invalid_window() {
    let key_a = KeyPair::try_random_with_algorithm(Algorithm::Ed25519)
        .expect("test Ed25519 key generation");
    let key_b = KeyPair::try_random_with_algorithm(Algorithm::Ed25519)
        .expect("test Ed25519 key generation");

    let excessive_quorum = SorafsPinPolicyConstraints {
        require_council_signatures: true,
        approval_quorum: 2,
        approval_signers: vec![pin_approval_signer("council-a", &key_a, 0, None)],
        ..SorafsPinPolicyConstraints::default()
    };
    assert!(
        std::panic::catch_unwind(|| excessive_quorum.parse()).is_err(),
        "approval quorum must not exceed the trusted roster"
    );

    let duplicate_key = SorafsPinPolicyConstraints {
        require_council_signatures: true,
        approval_signers: vec![
            pin_approval_signer("council-a", &key_a, 0, None),
            pin_approval_signer("council-b", &key_a, 0, None),
        ],
        ..SorafsPinPolicyConstraints::default()
    };
    assert!(
        std::panic::catch_unwind(|| duplicate_key.parse()).is_err(),
        "approval roster must reject duplicate public keys"
    );

    let invalid_window = SorafsPinPolicyConstraints {
        require_council_signatures: true,
        approval_signers: vec![
            pin_approval_signer("council-a", &key_a, 5, Some(5)),
            pin_approval_signer("council-b", &key_b, 0, None),
        ],
        ..SorafsPinPolicyConstraints::default()
    };
    assert!(
        std::panic::catch_unwind(|| invalid_window.parse()).is_err(),
        "revocation must be strictly later than activation"
    );
}

#[test]
fn governance_parliament_fields_roundtrip() {
    let cfg = Governance {
        vk_ballot: None,
        vk_tally: None,
        voting_asset_id: defaults::governance::voting_asset_id(),
        citizenship_asset_id: defaults::governance::citizenship_asset_id(),
        citizenship_bond_amount: Quantity::from(99_u64),
        citizenship_escrow_account: defaults::governance::citizenship_escrow_account(),
        min_bond_amount: Quantity::from(42_u64),
        bond_escrow_account: defaults::governance::bond_escrow_account(),
        sorafs_pin_policy: SorafsPinPolicyConstraints::default(),
        sorafs_penalty: SorafsPenaltyPolicy::default(),
        conviction_step_blocks: 42,
        max_conviction: 7,
        min_enactment_delay: 10,
        window_span: 99,
        plain_voting_enabled: true,
        approval_threshold_q_num: 2,
        approval_threshold_q_den: 3,
        min_turnout: 123,
        parliament_committee_size: 11,
        parliament_term_blocks: 12_345,
        parliament_min_stake: 456_u64.into(),
        parliament_eligibility_asset_id: defaults::governance::parliament_eligibility_asset_id(),
        parliament_alternate_size: Some(13),
        ..Governance::default()
    };

    let parsed = cfg.parse();

    assert_eq!(parsed.conviction_step_blocks, 42);
    assert_eq!(parsed.max_conviction, 7);
    assert_eq!(parsed.min_enactment_delay, 10);
    assert_eq!(parsed.window_span, 99);
    assert!(parsed.plain_voting_enabled);
    assert_eq!(
        parsed.voting_asset_id,
        iroha_data_model::asset::prelude::AssetDefinitionId::new(
            DomainId::try_new("sora", "universal").unwrap(),
            "xor".parse().unwrap()
        )
    );
    assert_eq!(
        parsed.citizenship_asset_id,
        iroha_data_model::asset::prelude::AssetDefinitionId::new(
            DomainId::try_new("sora", "universal").unwrap(),
            "xor".parse().unwrap()
        )
    );
    assert_eq!(parsed.citizenship_bond_amount, Quantity::from(99_u64));
    assert_eq!(
        parsed.citizenship_escrow_account,
        iroha_data_model::account::AccountId::parse_encoded(
            &defaults::governance::citizenship_escrow_account()
        )
        .map(iroha_data_model::account::ParsedAccountId::into_account_id)
        .unwrap()
    );
    assert_eq!(parsed.min_bond_amount, Quantity::from(42_u64));
    assert_eq!(
        parsed.bond_escrow_account,
        iroha_data_model::account::AccountId::parse_encoded(
            &defaults::governance::bond_escrow_account()
        )
        .map(iroha_data_model::account::ParsedAccountId::into_account_id)
        .unwrap()
    );
    assert_eq!(parsed.approval_threshold_q_num, 2);
    assert_eq!(parsed.approval_threshold_q_den, 3);
    assert_eq!(parsed.min_turnout, 123);
    assert_eq!(parsed.parliament_committee_size, 11);
    assert_eq!(parsed.parliament_term_blocks, 12_345);
    assert_eq!(parsed.parliament_min_stake, Quantity::from(456_u64));
    assert_eq!(
        parsed.parliament_eligibility_asset_id,
        iroha_data_model::asset::prelude::AssetDefinitionId::new(
            DomainId::try_new("stake", "universal").unwrap(),
            "SORA".parse().unwrap()
        )
    );
    assert_eq!(parsed.parliament_alternate_size, Some(13));
}

#[test]
fn governance_default_account_literals_ignore_chain_override() {
    let expected_bond = defaults::governance::bond_escrow_account();
    let expected_citizenship = defaults::governance::citizenship_escrow_account();
    let expected_slash = defaults::governance::slash_receiver_account();
    let expected_viral_incentive = defaults::governance::viral_incentive_pool_account();
    let expected_viral_escrow = defaults::governance::viral_escrow_account();

    let _chain = iroha_data_model::account::address::ChainDiscriminantGuard::enter(777);

    assert_eq!(defaults::governance::bond_escrow_account(), expected_bond);
    assert_eq!(
        defaults::governance::citizenship_escrow_account(),
        expected_citizenship
    );
    assert_eq!(
        defaults::governance::slash_receiver_account(),
        expected_slash
    );
    assert_eq!(
        defaults::governance::viral_incentive_pool_account(),
        expected_viral_incentive
    );
    assert_eq!(
        defaults::governance::viral_escrow_account(),
        expected_viral_escrow
    );
}

#[test]
fn governance_default_account_literals_parse_under_chain_override() {
    let _chain = iroha_data_model::account::address::ChainDiscriminantGuard::enter(777);

    let parsed = Governance::default().parse();

    assert_eq!(
        parsed.citizenship_escrow_account,
        defaults::governance::citizenship_escrow_account_id()
    );
    assert_eq!(
        parsed.bond_escrow_account,
        defaults::governance::bond_escrow_account_id()
    );
    assert_eq!(
        parsed.slash_receiver_account,
        defaults::governance::slash_receiver_account_id()
    );
    assert_eq!(
        parsed.viral_incentives.incentive_pool_account,
        defaults::governance::slash_receiver_account_id()
    );
    assert_eq!(
        parsed.viral_incentives.escrow_account,
        defaults::governance::slash_receiver_account_id()
    );
}

#[test]
fn halo2_defaults_parse() {
    let backend = ZkHalo2Backend::from_str(defaults::zk::halo2::BACKEND)
        .expect("default backend string should parse");
    assert_eq!(backend, ZkHalo2Backend::Ipa);

    let curve =
        ZkCurve::from_str(defaults::zk::halo2::CURVE).expect("default curve string should parse");
    assert_eq!(curve, ZkCurve::Pallas);
    assert_eq!(curve.to_string(), defaults::zk::halo2::CURVE);
    assert_eq!(curve.into_actual(), actual::Halo2::default().curve);
    assert!(
        ZkCurve::from_str("toy_p61_additive").is_err(),
        "the retired toy-curve compatibility label must not be accepted"
    );
}

#[test]
fn telemetry_profile_round_trips_via_strings() {
    for variant in [
        TelemetryProfile::Disabled,
        TelemetryProfile::Operator,
        TelemetryProfile::Extended,
        TelemetryProfile::Developer,
        TelemetryProfile::Full,
    ] {
        let text = variant.to_string();
        let parsed = TelemetryProfile::from_str(&text).expect("profile string should parse");
        assert_eq!(parsed, variant);
    }
}
