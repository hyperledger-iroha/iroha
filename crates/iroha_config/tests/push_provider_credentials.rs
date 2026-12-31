//! Enforce first-release Torii provider and optional-runtime schemas.

use std::path::PathBuf;

use iroha_config::parameters::user::{Root as UserConfig, ToriiPush};
use iroha_config_base::{read::ConfigReader, toml::TomlSource};
use toml::{Table, Value};

fn base_reader() -> ConfigReader {
    let base_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/base.toml");
    ConfigReader::new()
        .read_toml_with_extends(base_path)
        .expect("base config should load")
}

fn ram_lfe_overlay() -> Table {
    let mut table = include_str!("fixtures/torii_ram_lfe.toml")
        .parse::<Table>()
        .expect("RAM-LFE fixture should be valid TOML");
    table.remove("extends");
    table
}

fn ram_lfe_programs_mut(table: &mut Table) -> &mut Vec<Value> {
    table
        .get_mut("torii")
        .and_then(Value::as_table_mut)
        .and_then(|torii| torii.get_mut("ram_lfe"))
        .and_then(Value::as_table_mut)
        .and_then(|ram_lfe| ram_lfe.get_mut("programs"))
        .and_then(Value::as_array_mut)
        .expect("RAM-LFE fixture programs")
}

fn decode_ram_lfe_overlay(table: Table) -> UserConfig {
    base_reader()
        .with_toml_source(TomlSource::inline(table))
        .read_and_complete::<UserConfig>()
        .expect("mutated RAM-LFE fixture should decode")
}

fn canonical_push_json(extra_field: &str) -> String {
    format!(
        r#"{{
            "enabled": true,
            "rate_limit_enabled": true,
            "rate_per_minute": 60,
            "burst": 30,
            "connect_timeout_ms": 5000,
            "request_timeout_ms": 10000,
            "max_topics_per_device": 32,
            "max_devices_per_account": 8,
            "fcm_project_id": "taira-mobile",
            "fcm_service_account_path": "/run/secrets/fcm.json",
            "apns_environment": "production",
            "apns_topic": "org.sora.wallet",
            "apns_team_id": "TEAMID",
            "apns_key_id": "KEYID",
            "apns_private_key_path": "/run/secrets/AuthKey_KEYID.p8",
            "apns_endpoint": null
            {extra_field}
        }}"#
    )
}

#[test]
fn zero_valued_push_limits_are_rejected_by_the_schema() {
    for field in [
        "rate_per_minute",
        "burst",
        "max_topics_per_device",
        "max_devices_per_account",
    ] {
        let table = format!("[torii.push]\n{field} = 0\n")
            .parse()
            .expect("push TOML should be syntactically valid");
        let error = base_reader()
            .with_toml_source(TomlSource::inline(table))
            .read_and_complete::<UserConfig>()
            .expect_err("zero-valued push limits must not be normalized");
        let report = format!("{error:?}");
        assert!(report.contains(field), "{report}");
    }
    let canonical = canonical_push_json("");
    norito::json::from_json::<ToriiPush>(&canonical)
        .expect("nonzero JSON push limits must validate");
    let json = canonical.replacen(
        "\"max_topics_per_device\": 32",
        "\"max_topics_per_device\": 0",
        1,
    );
    let error = norito::json::from_json::<ToriiPush>(&json)
        .expect_err("zero JSON topic limit must not be normalized");
    assert_eq!(error.to_string(), "expected non-zero usize");
}

#[test]
fn excessive_push_topic_limit_is_rejected_during_actual_parse() {
    let table = format!(
        "[torii.push]\nmax_topics_per_device = {}\n",
        iroha_config::parameters::defaults::torii::PUSH_MAX_TOPICS_PER_DEVICE_V1 + 1
    )
    .parse()
    .expect("push TOML should be syntactically valid");
    let user = base_reader()
        .with_toml_source(TomlSource::inline(table))
        .read_and_complete::<UserConfig>()
        .expect("positive topic limit should pass schema decoding");
    let error = user
        .parse()
        .expect_err("excessive push topic limit must fail actual parsing");
    assert!(
        format!("{error:?}").contains("max_topics_per_device must not exceed"),
        "{error:?}"
    );
}

#[test]
fn canonical_push_provider_bindings_are_accepted() {
    let json = canonical_push_json("");
    let parsed =
        norito::json::from_json::<ToriiPush>(&json).expect("canonical provider bindings parse");
    assert_eq!(parsed.fcm_project_id.as_deref(), Some("taira-mobile"));
    assert_eq!(parsed.apns_key_id.as_deref(), Some("KEYID"));
}

#[test]
fn retired_push_provider_toml_credentials_are_rejected() {
    for retired_field in ["fcm_api_key", "apns_auth_token"] {
        let table = format!("[torii.push]\n{retired_field} = \"must-not-be-accepted\"\n")
            .parse()
            .expect("retired push-provider TOML should be syntactically valid");
        let error = base_reader()
            .with_toml_source(TomlSource::inline(table))
            .read_and_complete::<UserConfig>()
            .expect_err("retired push-provider credentials must be unknown");
        let report = format!("{error:?}");
        assert!(report.contains("unknown parameter"), "{report}");
        assert!(report.contains(retired_field), "{report}");
        assert!(
            !report.contains("must-not-be-accepted"),
            "unknown-field diagnostics leaked a retired credential value: {report}"
        );
    }
}

#[test]
fn retired_push_provider_json_credentials_are_rejected() {
    for retired_field in ["fcm_api_key", "apns_auth_token"] {
        let extra_field = format!(",\n\"{retired_field}\": \"must-not-be-accepted\"");
        let json = canonical_push_json(&extra_field);
        let error = norito::json::from_json::<ToriiPush>(&json)
            .expect_err("retired push-provider JSON credentials must be unknown");
        let report = error.to_string();
        assert!(report.contains(retired_field), "{report}");
        assert!(
            !report.contains("must-not-be-accepted"),
            "unknown-field diagnostics leaked a retired credential value: {report}"
        );
    }
}

#[test]
fn ram_lfe_fixture_decodes_directly_to_the_validated_private_owner() {
    let actual = decode_ram_lfe_overlay(ram_lfe_overlay())
        .parse()
        .expect("validated RAM-LFE fixture should parse");
    let configured = &actual
        .torii
        .ram_lfe
        .as_ref()
        .expect("configured RAM-LFE")
        .programs[0];
    assert_eq!(
        configured.hidden_program,
        iroha_crypto::default_bfv_programmed_hidden_program()
    );
    let private_frame = configured.hidden_program.to_bytes().unwrap();
    assert_eq!(
        private_frame.len(),
        iroha_crypto::RAM_LFE_HIDDEN_PROGRAM_MAX_BYTES
    );
    assert!(!format!("{configured:?}").contains(&hex::encode(&*private_frame)));
}

#[test]
fn ram_lfe_optional_table_rejects_redundant_enable_switch() {
    let table = "[torii.ram_lfe]\nenabled = true\n"
        .parse()
        .expect("RAM-LFE TOML should be syntactically valid");
    let error = base_reader()
        .with_toml_source(TomlSource::inline(table))
        .read_and_complete::<UserConfig>()
        .expect_err("presence of the optional RAM-LFE table is the only enable switch");
    let report = format!("{error:?}");
    assert!(report.contains("unknown field `enabled`"), "{report}");
    assert!(report.contains("enabled"), "{report}");
}

#[test]
fn ram_lfe_hidden_program_material_is_required_by_the_schema() {
    let mut table = ram_lfe_overlay();
    ram_lfe_programs_mut(&mut table)[0]
        .as_table_mut()
        .unwrap()
        .remove("hidden_program_hex");
    let error = base_reader()
        .with_toml_source(TomlSource::inline(table))
        .read_and_complete::<UserConfig>()
        .expect_err("hidden program material must never be fabricated from a default");
    let report = format!("{error:?}");
    assert!(report.contains("torii.ram_lfe"), "{report}");
    assert!(
        report.contains("missing field `hidden_program_hex`"),
        "{report}"
    );
}

#[test]
fn ram_lfe_requires_mldsa87_for_signing_and_rejects_short_prf_secrets() {
    use iroha_crypto::{Algorithm, ExposedPrivateKey, KeyPair};

    for algorithm in [Algorithm::Ed25519, Algorithm::MlDsa] {
        let signer = KeyPair::try_from_seed(vec![0x5a; 32], algorithm).unwrap();
        let literal = ExposedPrivateKey(signer.private_key().clone()).to_string();
        let mut table = ram_lfe_overlay();
        ram_lfe_programs_mut(&mut table)[0]["signer_private_key"] = Value::String(literal.clone());
        let error = decode_ram_lfe_overlay(table)
            .parse()
            .expect_err("RAM-LFE only admits ML-DSA-87 signing");
        let report = format!("{error:?}");
        assert!(report.contains("signer_private_key must use ML-DSA-87"));
        assert!(!report.contains(&literal), "private signing key leaked");
    }
    let mut table = ram_lfe_overlay();
    let secret = "5a".repeat(31);
    ram_lfe_programs_mut(&mut table)[0]["secret_hex"] = Value::String(secret.clone());
    let error = base_reader()
        .with_toml_source(TomlSource::inline(table))
        .read_and_complete::<UserConfig>()
        .expect_err("a 31-byte PRF secret is too short");
    let report = format!("{error:?}");
    assert!(report.contains("torii.ram_lfe"));
    assert!(!report.contains(&secret), "private PRF secret leaked");
}

#[test]
fn ram_lfe_rejects_empty_duplicate_and_malformed_program_lists() {
    let mut empty = ram_lfe_overlay();
    ram_lfe_programs_mut(&mut empty).clear();
    let error = decode_ram_lfe_overlay(empty)
        .parse()
        .expect_err("configured RAM-LFE runtime must not silently disable itself");
    assert!(format!("{error:?}").contains("must contain at least one program"));

    let mut duplicate = ram_lfe_overlay();
    let programs = ram_lfe_programs_mut(&mut duplicate);
    programs.push(programs[0].clone());
    let error = decode_ram_lfe_overlay(duplicate)
        .parse()
        .expect_err("duplicate program ids must not overwrite runtime material");
    assert!(format!("{error:?}").contains("program_id duplicates"));

    let mut malformed = ram_lfe_overlay();
    ram_lfe_programs_mut(&mut malformed)[0]
        .as_table_mut()
        .expect("RAM-LFE program table")
        .insert(
            "hidden_program_hex".to_owned(),
            Value::String("0xnot-hex".to_owned()),
        );
    let error = base_reader()
        .with_toml_source(TomlSource::inline(malformed))
        .read_and_complete::<UserConfig>()
        .expect_err("malformed hidden-program material must fail typed configuration decoding");
    let report = format!("{error:?}");
    assert!(report.contains("torii.ram_lfe"), "{report}");
    assert!(
        report.contains("hidden program requires bounded non-empty lowercase hex"),
        "{report}"
    );
    assert!(
        !report.contains("0xnot-hex"),
        "private input leaked: {report}"
    );
}

#[test]
fn ram_lfe_rejects_a_hidden_program_outside_the_runtime_class_at_parse() {
    use iroha_crypto::{HiddenRamFheInstruction as Op, HiddenRamFheProgram};

    // A chain of ciphertext squarings: rank equals the number of squarings.
    let literal = |squarings: usize| {
        let mut builder = HiddenRamFheProgram::builder().unwrap();
        builder.push(Op::LoadInput(0, 1)).unwrap();
        for _ in 0..squarings {
            builder.push(Op::Mul(0, 0, 0)).unwrap();
        }
        builder.push(Op::Output(0)).unwrap();
        let frame = builder.finish().unwrap().to_bytes().unwrap();
        format!("0x{}", hex::encode(&*frame))
    };
    let overlay = |squarings: usize| {
        let mut table = ram_lfe_overlay();
        ram_lfe_programs_mut(&mut table)[0]
            .as_table_mut()
            .expect("RAM-LFE program table")
            .insert(
                "hidden_program_hex".to_owned(),
                Value::String(literal(squarings)),
            );
        // Both tapes are structurally valid, so typed decoding accepts both.
        decode_ram_lfe_overlay(table)
    };

    // Rank 16 is the deepest tape the configured runtime executes.
    let admitted = overlay(16)
        .parse()
        .expect("a bounded tape configures the runtime");
    assert_eq!(
        admitted
            .torii
            .ram_lfe
            .as_ref()
            .expect("configured RAM-LFE")
            .programs[0]
            .hidden_program
            .instruction_count(),
        18
    );

    // Rank 17 is refused when the configuration is parsed, not at a request.
    let error = overlay(17)
        .parse()
        .expect_err("a tape outside the runtime class must not configure it");
    let report = format!("{error:?}");
    assert!(
        report.contains(
            "torii.ram_lfe.programs[0].hidden_program_hex is outside the program class the configured runtime executes"
        ),
        "{report}"
    );
    // The refusal names no position inside the hidden tape.
    assert!(!report.contains("instruction 17"), "{report}");
    assert!(!report.contains("multiplicative-depth"), "{report}");
}
