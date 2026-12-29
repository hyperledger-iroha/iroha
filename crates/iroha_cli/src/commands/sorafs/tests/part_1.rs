use super::*;
use crate::CliOutputFormat;
use blake3::Hasher as Blake3Hasher;
use ed25519_dalek::{SigningKey, VerifyingKey as Ed25519VerifyingKey};
use iroha::{
    config::{self, Config},
    crypto::KeyPair,
    data_model::{
        Metadata,
        prelude::{AccountId, ChainId},
    },
};
use iroha_config::{
    base::{read::ConfigReader, toml::TomlSource},
    parameters::user::Sorafs as UserSorafsConfig,
};
use iroha_crypto::{
    Algorithm, PublicKey,
    soranet::{
        certificate::{
            CapabilityToggle, KemRotationModeV1, KemRotationPolicyV1, RelayCapabilityFlagsV1,
            RelayCertificateV2, RelayEndpointV2, RelayRolesV2,
        },
        directory::{
            GuardDirectoryIssuerV1, GuardDirectoryRelayEntryV2, GuardDirectorySnapshotV2,
            compute_issuer_fingerprint,
        },
        handshake::HandshakeSuite,
        token::{self, AdmissionTokenVerifier},
    },
};
use iroha_data_model::{
    asset::{AssetDefinitionId, AssetId},
    isi::{InstructionBox, TransferBox},
    soranet::incentives::{
        RelayBondLedgerEntryV1, RelayBondPolicyV1, RelayComplianceStatusV1, RelayEpochMetricsV1,
        RelayRewardDisputeV1, RelayRewardInstructionV1,
    },
};

use iroha_i18n::{Bundle, Language, Localizer};
use iroha_primitives::numeric::Quantity;
use norito::json::{Map, Value};
use norito::{decode_from_bytes, json::JsonSerialize, to_bytes};
use rand::{
    RngCore, SeedableRng,
    rand_core::{TryCryptoRng, TryRngCore},
    rngs::StdRng,
};
use sorafs_manifest::{
    BLAKE3_256_MULTIHASH_CODE, ChunkingProfileV1, DagCodecId, ManifestBuilder, PinPolicy,
    ProfileId, StorageClass as ManifestStorageClass,
};
use sorafs_orchestrator::soranet::EndpointTag;
use sorafs_orchestrator::{incentives::RewardConfig, treasury::ExpectedLedgerTransfer};
use soranet_pq::{
    MlDsaSuite, MlKemSuite, generate_mldsa_keypair_from_os as generate_mldsa_keypair,
};
use std::{
    fmt::{self, Display},
    fs,
    io::Write,
    path::Path,
    str::FromStr,
    time::{Duration, SystemTime},
};
use tempfile::{NamedTempFile, TempDir};
use url::Url;

fn json_response(status: StatusCode, value: &Value) -> Result<Response<Vec<u8>>> {
    Ok(Response::builder()
        .status(status)
        .header("Content-Type", "application/json")
        .body(norito::json::to_vec(value)?)
        .unwrap())
}

#[test]
fn quantity_to_nanos_checked_rejects_sub_nano_precision() {
    let exact = "1.000000001"
        .parse::<Quantity>()
        .expect("canonical nano quantity");
    assert_eq!(quantity_to_nanos_checked(&exact), Ok(1_000_000_001));

    let inexact = "0.0000000001"
        .parse::<Quantity>()
        .expect("canonical sub-nano quantity");
    assert_eq!(
        quantity_to_nanos_checked(&inexact),
        Err(QuantityToNanosError::InexactNanos)
    );
}

struct FailingSorafsCliNonceRng;

#[derive(Debug)]
struct FailingSorafsCliNonceRngError;

impl fmt::Display for FailingSorafsCliNonceRngError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("failing SoraFS CLI nonce RNG")
    }
}

impl TryRngCore for FailingSorafsCliNonceRng {
    type Error = FailingSorafsCliNonceRngError;

    fn try_next_u32(&mut self) -> std::result::Result<u32, Self::Error> {
        Err(FailingSorafsCliNonceRngError)
    }

    fn try_next_u64(&mut self) -> std::result::Result<u64, Self::Error> {
        Err(FailingSorafsCliNonceRngError)
    }

    fn try_fill_bytes(&mut self, _dst: &mut [u8]) -> std::result::Result<(), Self::Error> {
        Err(FailingSorafsCliNonceRngError)
    }
}

impl TryCryptoRng for FailingSorafsCliNonceRng {}

#[test]
fn parse_receipt_id_reports_rng_failure() {
    let mut rng = FailingSorafsCliNonceRng;

    let error = parse_receipt_id_with_rng(None, &mut rng)
        .expect_err("receipt-id generation should fail when entropy fails");
    let message = format!("{error:?}");

    assert!(message.contains("SoraFS receipt-id OS RNG failed"));
    assert!(message.contains("failing SoraFS CLI nonce RNG"));
}

#[test]
fn generate_nonce_hex_reports_rng_failure() {
    let mut rng = FailingSorafsCliNonceRng;

    let error = generate_nonce_hex_with_rng(12, &mut rng)
        .expect_err("nonce generation should fail when entropy fails");
    let message = format!("{error:?}");

    assert!(message.contains("SoraFS CLI nonce OS RNG failed"));
    assert!(message.contains("failing SoraFS CLI nonce RNG"));
}

#[test]
fn hedging_billing_subcommands_parse_all_read_and_ack_routes() {
    use clap::Parser as _;

    #[derive(clap::Parser)]
    struct Parser {
        #[command(subcommand)]
        command: Command,
    }

    let checkpoint = "11".repeat(32);
    let statement_id = "22".repeat(32);
    let request_nonce = "33".repeat(32);
    let commands = [
        vec![
            "sorafs-test".to_owned(),
            "billing".to_owned(),
            "status".to_owned(),
        ],
        vec![
            "sorafs-test".to_owned(),
            "billing".to_owned(),
            "statements".to_owned(),
            "--expected-checkpoint-fingerprint".to_owned(),
            checkpoint.clone(),
            "--limit".to_owned(),
            "10".to_owned(),
        ],
        vec![
            "sorafs-test".to_owned(),
            "billing".to_owned(),
            "statement".to_owned(),
            "--statement-id".to_owned(),
            statement_id.clone(),
            "--expected-checkpoint-fingerprint".to_owned(),
            checkpoint.clone(),
            "--output".to_owned(),
            "statement.norito".to_owned(),
        ],
        vec![
            "sorafs-test".to_owned(),
            "billing".to_owned(),
            "acknowledge".to_owned(),
            "--statement-id".to_owned(),
            statement_id,
            "--expected-checkpoint-fingerprint".to_owned(),
            checkpoint.clone(),
            "--request-nonce".to_owned(),
            request_nonce,
            "--authentication-proof".to_owned(),
            "proof.bin".to_owned(),
        ],
        vec![
            "sorafs-test".to_owned(),
            "billing".to_owned(),
            "reconciliation".to_owned(),
        ],
        vec![
            "sorafs-test".to_owned(),
            "hedging".to_owned(),
            "exposure".to_owned(),
            "--expected-checkpoint-fingerprint".to_owned(),
            checkpoint.clone(),
            "--limit".to_owned(),
            "10".to_owned(),
        ],
        vec![
            "sorafs-test".to_owned(),
            "hedging".to_owned(),
            "intents".to_owned(),
            "--expected-checkpoint-fingerprint".to_owned(),
            checkpoint,
            "--limit".to_owned(),
            "10".to_owned(),
        ],
    ];

    for command in commands {
        let parsed = Parser::try_parse_from(command).expect("hedging/billing command parses");
        let _ = parsed.command;
    }
}

#[test]
fn billing_statements_cli_builds_exact_checkpoint_filter() {
    let checkpoint = "11".repeat(32);
    let after_statement_id = "22".repeat(32);
    let args = BillingStatementsArgs {
        expected_checkpoint_fingerprint: checkpoint.clone(),
        after_statement_id: Some(after_statement_id.clone()),
        limit: 25,
    };
    let mut context = TestContext::new();

    args.run_with(&mut context, |_client, filter| {
        assert_eq!(
            filter.expected_checkpoint_fingerprint_hex,
            checkpoint.as_str()
        );
        assert_eq!(
            filter.after_statement_id_hex,
            Some(after_statement_id.as_str())
        );
        assert_eq!(filter.limit, 25);
        json_response(
            StatusCode::OK,
            &norito::json!({
                "items": [],
                "next_after_statement_id": null
            }),
        )
    })
    .expect("billing statement list succeeds");

    context.assert_single_output_contains("\"items\"");
}

#[test]
fn hedging_projection_cli_builds_read_only_exact_checkpoint_filter() {
    let checkpoint = "33".repeat(32);
    let after = "44".repeat(32);
    let args = HedgingProjectionArgs {
        expected_checkpoint_fingerprint: checkpoint.clone(),
        after: Some(after.clone()),
        limit: 100,
    };
    let mut context = TestContext::new();

    args.run_with(&mut context, |_client, filter| {
        assert_eq!(
            filter.expected_checkpoint_fingerprint_hex,
            checkpoint.as_str()
        );
        assert_eq!(filter.after_hex, Some(after.as_str()));
        assert_eq!(filter.limit, 100);
        json_response(
            StatusCode::OK,
            &norito::json!({
                "items": [],
                "automatic_execution_enabled": false
            }),
        )
    })
    .expect("hedging projection read succeeds");

    assert_eq!(context.printed.len(), 1);
    let output: Value =
        norito::json::from_str(&context.printed[0]).expect("projection output JSON");
    assert_eq!(
        output
            .get("automatic_execution_enabled")
            .and_then(Value::as_bool),
        Some(false),
        "projection output must preserve the disabled execution claim",
    );
}

#[test]
fn billing_acknowledgement_cli_reads_bounded_binary_proof() {
    let checkpoint = "55".repeat(32);
    let statement_id = "66".repeat(32);
    let request_nonce = "77".repeat(32);
    let mut proof_file = NamedTempFile::new().expect("proof file");
    proof_file
        .write_all(&[0xA5; 48])
        .expect("write authentication proof");
    let args = BillingAcknowledgeArgs {
        statement_id: statement_id.clone(),
        expected_checkpoint_fingerprint: checkpoint.clone(),
        request_nonce: request_nonce.clone(),
        authentication_proof: proof_file.path().to_path_buf(),
    };
    let expected = SorafsBillingAcknowledgementProof::try_from_hex(&request_nonce, vec![0xA5; 48])
        .expect("expected proof");
    let mut context = TestContext::new();

    args.run_with(
        &mut context,
        |_client, actual_statement_id, actual_checkpoint, proof| {
            assert_eq!(actual_statement_id, statement_id);
            assert_eq!(actual_checkpoint, checkpoint);
            assert_eq!(proof, &expected);
            assert!(
                format!("{proof:?}").contains("[REDACTED]"),
                "proof debug output must not expose authentication bytes"
            );
            json_response(
                StatusCode::OK,
                &norito::json!({
                    "acknowledged": true
                }),
            )
        },
    )
    .expect("billing acknowledgement succeeds");

    assert_eq!(context.printed.len(), 1);
    let output: Value =
        norito::json::from_str(&context.printed[0]).expect("acknowledgement output JSON");
    assert_eq!(
        output.get("acknowledged").and_then(Value::as_bool),
        Some(true)
    );
}

#[test]
fn hedging_billing_cli_rejects_non_regular_and_oversized_proofs() {
    let proof_dir = TempDir::new().expect("proof directory");
    let error = read_billing_acknowledgement_proof(proof_dir.path())
        .expect_err("directory proof must fail closed");
    assert!(error.to_string().contains("regular non-symlink file"));

    let oversized = proof_dir.path().join("oversized-proof.bin");
    fs::write(
        &oversized,
        vec![0xA5; SORAFS_BILLING_ACKNOWLEDGEMENT_PROOF_MAX_BYTES_V1 + 1],
    )
    .expect("write oversized proof");
    let error = read_billing_acknowledgement_proof(&oversized)
        .expect_err("oversized proof must fail closed");
    assert!(error.to_string().contains("must contain between 1 and"));
}

#[cfg(any(unix, windows))]
#[test]
fn hedging_billing_cli_rejects_multiply_linked_proof() {
    let proof_dir = TempDir::new().expect("proof directory");
    let target = proof_dir.path().join("proof-target.bin");
    let alias = proof_dir.path().join("proof-alias.bin");
    fs::write(&target, [0xA5; 32]).expect("write proof target");
    fs::hard_link(&target, &alias).expect("create proof hard link");

    let error = read_billing_acknowledgement_proof(&target)
        .expect_err("multiply linked proof must fail closed");
    assert!(error.to_string().contains("stable single-link identity"));
}

#[cfg(unix)]
#[test]
fn hedging_billing_cli_rejects_symlink_proof() {
    use std::os::unix::fs::symlink;

    let proof_dir = TempDir::new().expect("proof directory");
    let target = proof_dir.path().join("proof-target.bin");
    let link = proof_dir.path().join("proof-link.bin");
    fs::write(&target, [0xA5; 32]).expect("write proof target");
    symlink(&target, &link).expect("create proof symlink");

    let error =
        read_billing_acknowledgement_proof(&link).expect_err("symlink proof must fail closed");
    assert!(error.to_string().contains("regular non-symlink file"));
}

#[test]
fn billing_proof_reader_retains_windows_direct_identity_guards() {
    let source = include_str!("../../sorafs.rs");

    for required_guard in [
        "FILE_FLAG_OPEN_REPARSE_POINT",
        "metadata.volume_serial_number()",
        "metadata.file_index()",
        "left.file_size() == right.file_size()",
        "left.last_write_time() == right.last_write_time()",
        "left.creation_time() == right.creation_time()",
        "billing_proof_metadata_unchanged(&path_metadata, &opened_metadata)",
        "billing_proof_metadata_unchanged(&opened_metadata, &after_file_metadata)",
        "billing_proof_metadata_unchanged(&opened_metadata, &after_path_metadata)",
        "this platform does not expose a stable direct-file identity",
    ] {
        assert!(
            source.contains(required_guard),
            "billing proof reader lost required direct-file guard `{required_guard}`"
        );
    }
}

#[test]
fn hedging_billing_proof_exact_read_detects_length_drift() {
    let path = Path::new("drifting-proof.bin");
    let mut truncated = std::io::Cursor::new(vec![0xA5; 3]);
    let error = read_billing_acknowledgement_proof_exact(path, &mut truncated, 4)
        .expect_err("truncated proof must fail closed");
    assert!(error.to_string().contains("changed length"));

    let mut extended = std::io::Cursor::new(vec![0xA5; 5]);
    let error = read_billing_acknowledgement_proof_exact(path, &mut extended, 4)
        .expect_err("extended proof must fail closed");
    assert!(error.to_string().contains("changed length"));
}

#[test]
fn billing_statement_cli_writes_exact_norito_response() {
    let checkpoint = "88".repeat(32);
    let statement_id = "99".repeat(32);
    let output_dir = TempDir::new().expect("statement output directory");
    let output = output_dir.path().join("statement.norito");
    let args = BillingStatementArgs {
        statement_id: statement_id.clone(),
        expected_checkpoint_fingerprint: checkpoint.clone(),
        output: output.clone(),
    };
    let expected_bytes = vec![0x4E, 0x52, 0x54, 0x31];
    let mut context = TestContext::new();

    args.run_with(&mut context, |_client, actual_id, actual_checkpoint| {
        assert_eq!(actual_id, statement_id);
        assert_eq!(actual_checkpoint, checkpoint);
        Ok(Response::builder()
            .status(StatusCode::OK)
            .header("Content-Type", "application/x-norito")
            .body(expected_bytes.clone())
            .expect("published statement response"))
    })
    .expect("published statement write succeeds");

    assert_eq!(
        fs::read(output).expect("read written statement"),
        expected_bytes
    );
    assert_eq!(context.printed.len(), 1);
    let summary: Value =
        norito::json::from_str(&context.printed[0]).expect("statement summary JSON");
    assert_eq!(
        summary.get("bytes_written").and_then(Value::as_u64),
        Some(4)
    );
}

#[test]
fn billing_statement_cli_refuses_to_clobber_existing_file() {
    let output_dir = TempDir::new().expect("statement output directory");
    let output = output_dir.path().join("statement.norito");
    let original = b"existing-statement".to_vec();
    fs::write(&output, &original).expect("write existing statement");
    let args = BillingStatementArgs {
        statement_id: "99".repeat(32),
        expected_checkpoint_fingerprint: "88".repeat(32),
        output: output.clone(),
    };
    let mut context = TestContext::new();

    let error = args
        .run_with(&mut context, |_client, _statement_id, _checkpoint| {
            Ok(Response::builder()
                .status(StatusCode::OK)
                .header("Content-Type", "application/x-norito")
                .body(vec![0x4E, 0x52, 0x54, 0x31])
                .expect("published statement response"))
        })
        .expect_err("existing output must fail closed");

    assert!(error.to_string().contains("without replacing"));
    assert_eq!(
        fs::read(&output).expect("read preserved statement"),
        original
    );
    assert!(context.printed.is_empty());
}

#[cfg(unix)]
#[test]
fn billing_statement_cli_refuses_to_follow_output_symlink() {
    use std::os::unix::fs::symlink;

    let output_dir = TempDir::new().expect("statement output directory");
    let target = output_dir.path().join("target.norito");
    let output = output_dir.path().join("statement.norito");
    let original = b"target-statement".to_vec();
    fs::write(&target, &original).expect("write statement target");
    symlink(&target, &output).expect("create output symlink");
    let args = BillingStatementArgs {
        statement_id: "99".repeat(32),
        expected_checkpoint_fingerprint: "88".repeat(32),
        output: output.clone(),
    };
    let mut context = TestContext::new();

    let error = args
        .run_with(&mut context, |_client, _statement_id, _checkpoint| {
            Ok(Response::builder()
                .status(StatusCode::OK)
                .header("Content-Type", "application/x-norito")
                .body(vec![0x4E, 0x52, 0x54, 0x31])
                .expect("published statement response"))
        })
        .expect_err("symlink output must fail closed");

    assert!(error.to_string().contains("without replacing"));
    assert_eq!(
        fs::read(&target).expect("read preserved target statement"),
        original
    );
    assert!(
        fs::symlink_metadata(&output)
            .expect("inspect preserved output symlink")
            .file_type()
            .is_symlink()
    );
    assert!(context.printed.is_empty());
}

#[test]
fn billing_statement_cli_rejects_substituted_media_type() {
    let output_dir = TempDir::new().expect("statement output directory");
    let output = output_dir.path().join("statement.norito");
    let args = BillingStatementArgs {
        statement_id: "99".repeat(32),
        expected_checkpoint_fingerprint: "88".repeat(32),
        output: output.clone(),
    };
    let mut context = TestContext::new();

    let error = args
        .run_with(&mut context, |_client, _statement_id, _checkpoint| {
            Ok(Response::builder()
                .status(StatusCode::OK)
                .header("Content-Type", "application/json")
                .body(br#"{"substituted":true}"#.to_vec())
                .expect("substituted statement response"))
        })
        .expect_err("non-Norito response must fail closed");

    assert!(error.to_string().contains("application/x-norito"));
    assert!(
        !output.exists(),
        "substituted response must not be persisted"
    );
    assert!(context.printed.is_empty());
}

#[test]
fn hedging_billing_cli_rejects_aliases_and_invalid_bounds_before_http() {
    let mut context = TestContext::new();
    let uppercase = "AA".repeat(32);
    let list = BillingStatementsArgs {
        expected_checkpoint_fingerprint: uppercase,
        after_statement_id: None,
        limit: 1,
    };
    let error = list
        .run_with(&mut context, |_client, _filter| {
            unreachable!("invalid checkpoint must fail before HTTP")
        })
        .expect_err("uppercase checkpoint rejected");
    assert!(error.to_string().contains("lowercase hexadecimal"));

    let projection = HedgingProjectionArgs {
        expected_checkpoint_fingerprint: "11".repeat(32),
        after: None,
        limit: SORAFS_HEDGING_BILLING_MAX_PAGE_ITEMS_V1 + 1,
    };
    let error = projection
        .run_with(&mut context, |_client, _filter| {
            unreachable!("invalid limit must fail before HTTP")
        })
        .expect_err("out-of-range limit rejected");
    assert!(error.to_string().contains("--limit"));

    let zero_nonce = SorafsBillingAcknowledgementProof::try_from_hex(&"00".repeat(32), vec![1])
        .expect_err("zero nonce rejected");
    assert!(zero_nonce.to_string().contains("request nonce"));
    assert!(context.printed.is_empty());
}

#[test]
fn token_issue_rng_reports_os_seed_failure() {
    let mut rng = FailingSorafsCliNonceRng;

    let error = token_issue_rng_from_rng(&mut rng)
        .expect_err("token RNG seeding should fail when entropy fails");
    let message = format!("{error:?}");

    assert!(message.contains("failed to seed SoraNet admission-token RNG"));
    assert!(message.contains("failing SoraFS CLI nonce RNG"));
}

#[test]
fn parse_xor_quantity_accepts_canonical_sub_micro_and_wide_inputs() {
    for canonical in [
        "12.3456",
        "0.000000001",
        "340282366920938463463374607431768211456.000000001",
    ] {
        let amount = parse_xor_quantity(canonical).expect("canonical quantity parses");
        assert_eq!(amount.to_string(), canonical);
    }
}

#[test]
fn parse_xor_quantity_rejects_noncanonical_negative_and_over_scale_inputs() {
    for invalid in [
        "",
        " 1",
        "1 ",
        "+1",
        "01",
        "1.0",
        ".5",
        "1.",
        "-1",
        "0.0000000001",
    ] {
        assert!(
            parse_xor_quantity(invalid).is_err(),
            "invalid XOR quantity must be rejected: {invalid:?}"
        );
    }
}

#[test]
fn reserve_quote_builder_renders_inputs() {
    let policy = ReservePolicyV1::default();
    let quote = policy
        .quote(
            super::StorageClass::Hot,
            4,
            ReserveDuration::Monthly,
            ReserveTier::TierA,
            XorQuantity::zero(),
        )
        .expect("quote");
    let value = build_reserve_quote_value(
        &policy,
        super::StorageClass::Hot,
        ReserveTier::TierA,
        ReserveDuration::Monthly,
        4,
        &XorQuantity::zero(),
        &quote,
        "test policy",
    )
    .expect("build");
    let root = value
        .as_object()
        .expect("quote payload should be a JSON object");
    assert_eq!(
        root.get("policy_source").and_then(Value::as_str),
        Some("test policy")
    );
    let inputs = root
        .get("inputs")
        .and_then(Value::as_object)
        .expect("inputs object");
    assert_eq!(
        inputs.get("storage_class").and_then(Value::as_str),
        Some("hot")
    );
    assert_eq!(inputs.get("capacity_gib").and_then(Value::as_u64), Some(4));
    let quote_value = root.get("quote").expect("quote field exists");
    assert!(
        quote_value.get("monthly_rent").is_some(),
        "quote field should carry rent breakdown: {quote_value:?}"
    );
    let ledger_projection = root
        .get("ledger_projection")
        .and_then(Value::as_object)
        .expect("ledger projection should be serialized");
    assert!(
        ledger_projection.contains_key("rent_due"),
        "ledger projection exposes rent_due amount: {ledger_projection:?}"
    );
}

#[test]
fn reserve_ledger_projection_rejects_non_string_and_noncanonical_quantities() {
    let policy = ReservePolicyV1::default();
    let reserve_balance = XorQuantity::zero();
    let quote = policy
        .quote(
            super::StorageClass::Hot,
            4,
            ReserveDuration::Monthly,
            ReserveTier::TierA,
            reserve_balance.clone(),
        )
        .expect("quote");
    let valid = build_reserve_quote_value(
        &policy,
        super::StorageClass::Hot,
        ReserveTier::TierA,
        ReserveDuration::Monthly,
        4,
        &reserve_balance,
        &quote,
        "test policy",
    )
    .expect("quote artifact");

    for invalid in [
        Value::Number(Number::from(1_u64)),
        Value::String("+1".into()),
        Value::String("01".into()),
        Value::String("1.0".into()),
        Value::String("-1".into()),
        Value::String("0.0000000001".into()),
    ] {
        let mut artifact = valid.clone();
        artifact
            .as_object_mut()
            .expect("quote object")
            .get_mut("ledger_projection")
            .expect("ledger projection")
            .as_object_mut()
            .expect("ledger object")
            .insert("rent_due".into(), invalid.clone());
        assert!(
            extract_ledger_projection(&artifact).is_err(),
            "invalid exact quantity must be rejected: {invalid:?}"
        );
    }
}

#[test]
fn reserve_ledger_plan_preserves_sub_micro_and_wide_quantities() {
    let sub_micro: XorQuantity = "0.000000001".parse().expect("sub-micro quantity");
    let wide: XorQuantity = "340282366920938463463374607431768211456.000000001"
        .parse()
        .expect("wide quantity");
    let projection = LedgerProjectionAmounts {
        rent_due: sub_micro.clone(),
        reserve_shortfall: wide.clone(),
        top_up_shortfall: XorQuantity::zero(),
    };
    let provider = sample_account_id("reserve-ledger-provider");
    let treasury = sample_account_id("reserve-ledger-treasury");
    let reserve = sample_account_id("reserve-ledger-escrow");
    let plan = build_reserve_ledger_plan(
        Path::new("quote.json"),
        projection,
        &provider,
        &treasury,
        &reserve,
        &xor_asset_id(),
    )
    .expect("exact reserve ledger plan");
    let root = plan.as_object().expect("ledger plan object");
    assert_eq!(
        root.get("rent_due").and_then(Value::as_str),
        Some(sub_micro.to_string().as_str())
    );
    assert_eq!(
        root.get("reserve_shortfall").and_then(Value::as_str),
        Some(wide.to_string().as_str())
    );
    assert!(!root.contains_key("rent_due_micro_xor"));
    assert_eq!(
        root.get("instructions")
            .and_then(Value::as_array)
            .map(Vec::len),
        Some(2)
    );
    let rendered = norito::json::to_json(&plan).expect("ledger plan JSON");
    assert!(rendered.contains(&sub_micro.to_string()));
    assert!(rendered.contains(&wide.to_string()));
}

#[test]
fn reserve_lifecycle_builder_renders_stage_and_credit_fields() {
    let policy = ReservePolicyV1::default();
    let quote = policy
        .quote(
            super::StorageClass::Hot,
            10,
            ReserveDuration::Monthly,
            ReserveTier::TierA,
            XorQuantity::zero(),
        )
        .expect("quote");
    let lifecycle = quote
        .lifecycle_projection(3, 7, 30)
        .expect("lifecycle projection");
    let value = build_reserve_lifecycle_value(Path::new("quote.json"), &lifecycle)
        .expect("build lifecycle JSON");
    let root = value
        .as_object()
        .expect("lifecycle payload should be a JSON object");

    assert_eq!(root.get("stage").and_then(Value::as_str), Some("grace"));
    assert_eq!(root.get("credit_draw").and_then(Value::as_str), Some("120"));
    assert_eq!(
        root.get("disable_adverts").and_then(Value::as_bool),
        Some(false)
    );
    assert!(
        root.get("lifecycle_projection").is_some(),
        "full projection should be embedded"
    );
}

fn sample_guard_directory_snapshot_bytes() -> Vec<u8> {
    let mut rng = StdRng::seed_from_u64(0x5EED);
    let mut ed_seed = [0u8; 32];
    rng.fill_bytes(&mut ed_seed);
    let signing_key = SigningKey::from_bytes(&ed_seed);
    let ed_public = Ed25519VerifyingKey::from(&signing_key).to_bytes();

    let mldsa_keys = generate_mldsa_keypair(MlDsaSuite::MlDsa65)
        .expect("ML-DSA keypair generation should succeed");
    let mldsa_public = mldsa_keys.public_key().to_vec();
    let fingerprint = compute_issuer_fingerprint(&ed_public, &mldsa_public)
        .expect("sample issuer fingerprint should compute");

    let directory_hash = [0xAB; 32];
    let preferred_kem_suite = MlKemSuite::MlKem1024;
    let certificate = RelayCertificateV2 {
        relay_id: [0x11; 32],
        identity_ed25519: ed_public,
        identity_mldsa65: vec![0x44; 1952],
        descriptor_commit: [0x22; 32],
        roles: RelayRolesV2 {
            entry: true,
            middle: false,
            exit: false,
        },
        guard_weight: 12,
        bandwidth_bytes_per_sec: 1_500_000,
        reputation_weight: 80,
        endpoints: vec![RelayEndpointV2 {
            url: "soranet://pq.guard".to_string(),
            priority: 0,
            tags: vec![EndpointTag::NoritoStream.as_label().to_string()],
        }],
        capability_flags: RelayCapabilityFlagsV1::new(
            CapabilityToggle::Enabled,
            CapabilityToggle::Disabled,
            CapabilityToggle::Enabled,
            CapabilityToggle::Disabled,
        ),
        kem_policy: KemRotationPolicyV1 {
            mode: KemRotationModeV1::Static,
            preferred_suite: preferred_kem_suite.kem_id(),
            fallback_suite: None,
            rotation_interval_hours: 0,
            grace_period_hours: 0,
        },
        handshake_suites: vec![
            HandshakeSuite::Nk3PqForwardSecure,
            HandshakeSuite::Nk2Hybrid,
        ],
        published_at: 1_734_000_000,
        valid_after: 1_734_000_000,
        valid_until: 1_734_086_400,
        directory_hash,
        issuer_fingerprint: fingerprint,
        pq_kem_public: vec![0x55; preferred_kem_suite.public_key_len()],
    };

    let published_at = certificate.published_at;
    let valid_after = certificate.valid_after;
    let valid_until = certificate.valid_until;

    let bundle = certificate
        .issue(&signing_key, mldsa_keys.secret_key())
        .expect("issue certificate");

    let snapshot = GuardDirectorySnapshotV2 {
        version: 2,
        directory_hash,
        published_at_unix: published_at,
        valid_after_unix: valid_after,
        valid_until_unix: valid_until,
        validation_phase: 3,
        issuers: vec![GuardDirectoryIssuerV1 {
            fingerprint,
            ed25519_public: ed_public,
            mldsa65_public: mldsa_public,
        }],
        relays: vec![GuardDirectoryRelayEntryV2 {
            certificate: bundle.to_cbor(),
        }],
    };

    to_bytes(&snapshot).expect("encode snapshot")
}

pub(super) struct TestContext {
    cfg: Config,
    printed: Vec<String>,
    printed_as_json: Vec<bool>,
    i18n: Localizer,
    output_format: CliOutputFormat,
}

impl TestContext {
    pub(super) fn new() -> Self {
        Self::with_output_format(CliOutputFormat::Json)
    }

    pub(super) fn with_output_format(output_format: CliOutputFormat) -> Self {
        let kp = checked_sorafs_ed25519_key_fixture();
        let account = AccountId::new(kp.public_key().clone());
        let cfg = Config {
            chain: ChainId::from("test-chain"),
            account,
            account_chain_discriminant:
                iroha_config::parameters::defaults::common::chain_discriminant(),
            key_pair: kp,
            basic_auth: None,
            torii_api_url: Url::parse("http://localhost/").unwrap(),
            torii_request_timeout: config::DEFAULT_TORII_REQUEST_TIMEOUT,
            transaction_ttl: config::DEFAULT_TRANSACTION_TIME_TO_LIVE,
            transaction_status_timeout: config::DEFAULT_TRANSACTION_STATUS_TIMEOUT,
            transaction_add_nonce: config::DEFAULT_TRANSACTION_NONCE,
            connect_queue_root: config::default_connect_queue_root(),
            soracloud_http_witness_file: None,
            sorafs_alias_cache: crate::config_utils::default_alias_cache_policy(),
            sorafs_anonymity_policy: crate::config_utils::default_anonymity_policy(),
            sorafs_rollout_phase: crate::config_utils::default_rollout_phase(),
        };
        Self {
            cfg,
            printed: Vec::new(),
            printed_as_json: Vec::new(),
            i18n: Localizer::new(Bundle::Cli, Language::English),
            output_format,
        }
    }

    pub(super) fn outputs(&self) -> &[String] {
        &self.printed
    }

    fn output_modes(&self) -> &[bool] {
        &self.printed_as_json
    }

    fn assert_single_output_contains(&self, expected: &str) {
        assert_eq!(self.printed.len(), 1);
        assert!(self.printed[0].contains(expected));
    }
}

fn checked_sorafs_ed25519_key_fixture() -> KeyPair {
    KeyPair::try_random_with_algorithm(Algorithm::Ed25519)
        .expect("generate checked SoraFS fixture key")
}

#[test]
fn sorafs_fixture_uses_checked_ed25519_key_generation() {
    let key_pair = checked_sorafs_ed25519_key_fixture();
    let actual = key_pair
        .public_key()
        .try_algorithm()
        .expect("SoraFS fixture key advertises a valid algorithm");

    assert_eq!(actual, Algorithm::Ed25519);
}

#[test]
fn output_summary_prefers_json_in_json_mode() {
    let mut ctx = TestContext::with_output_format(CliOutputFormat::Json);
    let summary = DaemonIterationSummary::default();
    output_summary(&mut ctx, &summary, false).expect("summary output");
    assert_eq!(ctx.output_modes(), [true]);
}

#[test]
fn output_summary_uses_text_in_text_mode() {
    let mut ctx = TestContext::with_output_format(CliOutputFormat::Text);
    let summary = DaemonIterationSummary::default();
    output_summary(&mut ctx, &summary, false).expect("summary output");
    assert_eq!(ctx.output_modes(), [false]);
}

#[test]
fn log_daemon_summary_emits_json_in_json_mode() {
    let mut ctx = TestContext::with_output_format(CliOutputFormat::Json);
    let summary = DaemonIterationSummary::default();
    log_daemon_summary(&mut ctx, &summary, false).expect("daemon summary");
    assert_eq!(ctx.output_modes(), [true]);
}

#[test]
fn handshake_update_requires_flags() {
    let result = HandshakeUpdateArgs::default().into_update();
    assert!(result.is_err(), "expected at least one override");
}

#[test]
fn handshake_update_accepts_pow_overrides() {
    let args = HandshakeUpdateArgs {
        descriptor_commit: Some("aa".into()),
        pow_required: true,
        pow_difficulty: Some(7),
        pow_max_future_skew: Some(120),
        ..Default::default()
    };
    let update = args.into_update().expect("update should succeed");
    assert_eq!(update.descriptor_commit_hex.as_deref(), Some("aa"));
    let pow = update.pow.expect("pow overrides present");
    assert_eq!(pow.required, Some(true));
    assert_eq!(pow.difficulty, Some(7));
    assert_eq!(pow.max_future_skew_secs, Some(120));
    assert!(pow.min_ticket_ttl_secs.is_none());
    assert!(pow.ticket_ttl_secs.is_none());
}

#[test]
fn handshake_update_validates_resume_hash_length() {
    let args = HandshakeUpdateArgs {
        descriptor_commit: Some("aa".into()),
        resume_hash: Some("deadbeef".into()),
        ..Default::default()
    };
    assert!(args.into_update().is_err(), "resume hash must be 32 bytes");

    let ok_args = HandshakeUpdateArgs {
        descriptor_commit: Some("aa".into()),
        resume_hash: Some("ab".repeat(32)),
        ..Default::default()
    };
    let update = ok_args.into_update().expect("valid resume hash");
    match update
        .resume_hash_hex
        .expect("resume hash directive present")
    {
        ResumeHashDirective::Set(hex) => assert_eq!(hex.len(), 64),
        ResumeHashDirective::Clear => panic!("expected Set directive"),
    }
}

fn sample_reward_config_json() -> norito::json::Value {
    norito::json!({
        "policy": {
            "minimum_exit_bond": "1000",
            "bond_asset_id": (xor_asset_id().to_string()),
            "uptime_floor_per_mille": 900_u64,
            "slash_penalty_basis_points": 250_u64,
            "activation_grace_epochs": 0_u64,
        },
        "base_reward": "100",
        "uptime_weight_per_mille": 500_u64,
        "bandwidth_weight_per_mille": 500_u64,
        "compliance_penalty_basis_points": 0_u64,
        "bandwidth_target_bytes": 1_000_u64,
        "budget_approval_id": (sample_budget_id_hex()),
        "metrics_log_path": null,
    })
}

fn sample_bond_entry(amount: u32) -> RelayBondLedgerEntryV1 {
    RelayBondLedgerEntryV1 {
        relay_id: [0xAB; 32],
        bonded_amount: Quantity::from(amount),
        bond_asset_id: xor_asset_id(),
        bonded_since_unix: 1,
        exit_capable: true,
    }
}

fn sample_metrics() -> RelayEpochMetricsV1 {
    RelayEpochMetricsV1 {
        relay_id: [0xAB; 32],
        epoch: 7,
        uptime_seconds: 3_600,
        scheduled_uptime_seconds: 3_600,
        verified_bandwidth_bytes: 1_000,
        compliance: RelayComplianceStatusV1::Clean,
        reward_score: 0,
        confidence_floor_per_mille: 1_000,
        measurement_ids: Vec::new(),
        metadata: Metadata::default(),
    }
}

fn sample_reward_instruction() -> RelayRewardInstructionV1 {
    RelayRewardInstructionV1 {
        relay_id: [0xCD; 32],
        epoch: 9,
        beneficiary: sample_account_id("relay-beneficiary"),
        payout_asset_id: xor_asset_id(),
        payout_amount: Quantity::from(42_u32),
        reward_score: 750,
        budget_approval_id: Some(sample_budget_id()),
        metadata: Metadata::default(),
    }
}

fn sample_transfer_record(kind: TransferKind, amount: u32) -> LedgerTransferRecord {
    LedgerTransferRecord {
        relay_id: [0xAA; 32],
        epoch: 3,
        kind,
        dispute_id: None,
        amount: Quantity::from(amount),
        source_asset: AssetId::new(xor_asset_id(), sample_account_id("treasury")),
        destination: sample_account_id("relay"),
    }
}

#[test]
fn incentive_quantity_parser_rejects_negative_amounts() {
    let error = parse_quantity_str("-1", "--requested-amount")
        .expect_err("negative reward quantities must be rejected");
    assert!(error.to_string().contains("non-negative quantity"));
}

#[test]
fn ledger_export_schema_mismatch_reports_expected_and_actual() {
    const SCHEMA_OFFSET: usize = 4 + 1 + 1;

    let export = LedgerExportFile {
        version: LedgerExportFile::VERSION,
        transfers: vec![sample_transfer_record(TransferKind::Payout, 5)],
    };
    let mut bytes = to_bytes(&export).expect("encode ledger export");
    bytes[SCHEMA_OFFSET] ^= 0xFF;
    let file = NamedTempFile::new().expect("temp file");
    fs::write(file.path(), bytes).expect("write ledger export");
    let err = read_ledger_export(file.path()).expect_err("schema mismatch should fail");
    let messages = err.chain().map(ToString::to_string).collect::<Vec<_>>();
    let combined = messages.join("\n");
    assert!(
        combined.contains("schema mismatch"),
        "expected schema mismatch in error chain: {combined}"
    );
    assert!(
        combined.contains("expected"),
        "expected schema hash detail in error chain: {combined}"
    );
    assert!(
        combined.contains("got"),
        "expected actual schema hash detail in error chain: {combined}"
    );
}

#[test]
fn reconciliation_summary_builds_expected_counts() {
    let missing_record = sample_transfer_record(TransferKind::Payout, 100);
    let unexpected_record = sample_transfer_record(TransferKind::Credit, 25);
    let mismatch_expected = sample_transfer_record(TransferKind::Debit, 40);
    let mut mismatch_actual = sample_transfer_record(TransferKind::Debit, 35);
    mismatch_actual.destination = sample_account_id("alt-treasury");
    let mut invalid_amount_record = sample_transfer_record(TransferKind::Payout, 5);
    invalid_amount_record.amount = "340282366920938463463374607431768211456"
        .parse::<Quantity>()
        .expect("2^128 quantity");

    let report = LedgerReconciliationReport {
        total_expected_transfers: 3,
        matched_transfers: 1,
        expected_amount: 150_u64.into(),
        exported_amount: 70_u64.into(),
        missing_transfers: vec![ExpectedLedgerTransfer {
            record: missing_record.clone(),
        }],
        unexpected_transfers: vec![unexpected_record.clone()],
        mismatched_transfers: vec![LedgerTransferMismatch {
            expected: mismatch_expected.clone(),
            actual: mismatch_actual.clone(),
            reasons: vec![MismatchReason::Amount, MismatchReason::Destination],
        }],
        amount_arithmetic_errors: vec![LedgerAmountArithmeticError {
            source: LedgerAmountSource::Exported,
            record: invalid_amount_record.clone(),
        }],
    };

    let summary = ReconciliationReportSummary::from_report(&report);
    assert!(!summary.clean);
    assert_eq!(summary.matched_transfers, 1);
    assert_eq!(summary.total_expected_transfers, 3);
    assert_eq!(summary.missing_transfers.len(), 1);
    assert_eq!(summary.unexpected_transfers.len(), 1);
    assert_eq!(summary.mismatched_transfers.len(), 1);
    assert_eq!(
        summary.missing_transfers[0].relay_id,
        relay_id_to_hex(missing_record.relay_id)
    );
    assert_eq!(
        summary.unexpected_transfers[0].kind,
        transfer_kind_label(unexpected_record.kind)
    );
    assert!(
        summary.mismatched_transfers[0]
            .reasons
            .iter()
            .any(|reason| reason == "amount")
    );
    assert_eq!(summary.amount_arithmetic_errors.len(), 1);
    assert_eq!(summary.amount_arithmetic_errors[0].source, "exported");
    assert_eq!(
        summary.amount_arithmetic_errors[0].record.amount,
        invalid_amount_record.amount.to_string()
    );
    assert_eq!(
        summary.amount_arithmetic_errors[0].record.amount_nanos,
        None
    );
    assert!(
        summary.amount_arithmetic_errors[0]
            .record
            .amount_conversion_error
            .is_some()
    );
}

fn sample_account_id(name: &str) -> AccountId {
    let mut hasher = Blake3Hasher::new();
    hasher.update(b"sorafs-sample-account");
    hasher.update(name.as_bytes());
    let digest = hasher.finalize();
    let mut seed = [0u8; 32];
    seed.copy_from_slice(digest.as_bytes());
    let signing = SigningKey::from_bytes(&seed);
    let verifying = signing.verifying_key();
    let public_key =
        PublicKey::from_bytes(Algorithm::Ed25519, verifying.as_bytes()).expect("public key");
    AccountId::new(public_key)
}

fn sample_account_literal(name: &str) -> String {
    let account = sample_account_id(name);
    account.to_string()
}

fn xor_asset_id() -> AssetDefinitionId {
    AssetDefinitionId::new(
        iroha_data_model::domain::DomainId::try_new("sora", "universal").unwrap(),
        "xor".parse().unwrap(),
    )
}

fn sample_budget_id_hex() -> String {
    hex::encode(sample_budget_id())
}

fn sample_budget_id() -> [u8; 32] {
    [0x11_u8; 32]
}

fn write_reward_config_with_budget(budget_hex: Option<&str>) -> NamedTempFile {
    let mut config = sample_reward_config_json();
    let budget_value = budget_hex.map_or(Value::Null, |hex| Value::String(hex.to_string()));
    config
        .as_object_mut()
        .expect("sample reward config should be an object")
        .insert("budget_approval_id".to_string(), budget_value);
    let mut file = NamedTempFile::new().expect("config file");
    let bytes = norito::json::to_vec(&config).expect("encode config");
    file.write_all(&bytes).expect("write config");
    file
}

fn write_sample_reward_config_file() -> NamedTempFile {
    let mut file = NamedTempFile::new().expect("config file");
    let bytes = norito::json::to_vec(&sample_reward_config_json()).expect("encode config");
    file.write_all(&bytes).expect("write config");
    file
}

fn write_metrics_file(metrics: &RelayEpochMetricsV1) -> NamedTempFile {
    let mut file = NamedTempFile::new().expect("metrics file");
    let bytes = to_bytes(metrics).expect("encode metrics");
    file.write_all(&bytes).expect("write metrics");
    file
}

fn write_bond_file(bond: &RelayBondLedgerEntryV1) -> NamedTempFile {
    let mut file = NamedTempFile::new().expect("bond file");
    let bytes = to_bytes(bond).expect("encode bond");
    file.write_all(&bytes).expect("write bond");
    file
}

fn write_gc_manifest(
    root: &Path,
    manifest_id: &str,
    retention_epoch: u64,
    storage_class: ManifestStorageClass,
    payload_bytes: u64,
    car_bytes: u64,
) {
    let manifest = ManifestBuilder::new()
        .root_cid(vec![0x01, 0x02, 0x03])
        .dag_codec(DagCodecId(0x71))
        .chunking_profile(ChunkingProfileV1 {
            profile_id: ProfileId(7),
            namespace: "sorafs".into(),
            name: "sf1".into(),
            semver: "1.0.0".into(),
            min_size: 4096,
            target_size: 262_144,
            max_size: 524_288,
            break_mask: 0,
            multihash_code: BLAKE3_256_MULTIHASH_CODE,
            aliases: vec!["sf1".into()],
        })
        .chunk_digest_sha3_256([0xCD; 32])
        .por_root(if payload_bytes == 0 {
            sorafs_manifest::EMPTY_POR_ROOT_V1
        } else {
            [0xCE; 32]
        })
        .content_length(payload_bytes)
        .car_digest([0xAB; 32])
        .car_size(car_bytes)
        .pin_policy(PinPolicy {
            min_replicas: 1,
            storage_class,
            retention_epoch,
        })
        .build()
        .expect("build manifest");
    let bytes = to_bytes(&manifest).expect("encode manifest");
    let manifest_dir = root.join(SORAFS_MANIFEST_DIR).join(manifest_id);
    fs::create_dir_all(&manifest_dir).expect("create manifest dir");
    fs::write(manifest_dir.join(SORAFS_MANIFEST_FILE), bytes).expect("write manifest file");
}

fn read_state(path: &Path) -> IncentivesState {
    load_incentives_state(path).expect("decode incentives state")
}

fn write_state_without_budget(path: &Path) {
    let config_file = write_reward_config_with_budget(None);
    let reward_config = read_reward_config(config_file.path()).expect("reward config");
    let state = IncentivesState::new(&reward_config, sample_account_id("treasury"));
    save_incentives_state(path, &state).expect("write incentives state");
}

#[test]
fn handshake_token_issue_generates_verifiable_token() {
    let mut ctx = TestContext::new();
    let keypair = generate_mldsa_keypair(MlDsaSuite::MlDsa44).expect("keypair");
    let secret_hex = hex::encode(keypair.secret_key());
    let public_hex = hex::encode(keypair.public_key());

    let args = HandshakeTokenIssueArgs {
        suite: MlDsaSuiteArg::MlDsa44,
        issuer_secret_key: None,
        issuer_secret_hex: Some(secret_hex),
        issuer_public_key: None,
        issuer_public_hex: Some(public_hex.clone()),
        relay_id: "11".repeat(32),
        transcript_hash: "22".repeat(32),
        issued_at: Some("2026-01-01T00:00:00Z".to_string()),
        expires_at: None,
        ttl_secs: Some(900),
        flags: Some(0),
        output: None,
        token_encoding: TokenOutputFormat::Base64,
    };

    let mut rng = StdRng::seed_from_u64(0x5eed);
    let default_now = SystemTime::UNIX_EPOCH + Duration::from_secs(1);
    let artifacts = args
        .issue_with_rng(&mut ctx, &mut rng, default_now)
        .expect("issue token");

    let verifier = AdmissionTokenVerifier::new(
        MlDsaSuite::MlDsa44,
        keypair.public_key().to_vec(),
        Duration::from_secs(900),
        Duration::from_secs(5),
    );
    let verify_now =
        SystemTime::UNIX_EPOCH + Duration::from_secs(artifacts.token.issued_at().saturating_add(1));
    verifier
        .verify(
            &artifacts.token,
            &artifacts.relay_id,
            &artifacts.transcript_hash,
            verify_now,
        )
        .expect("token should verify");

    HandshakeTokenIssueArgs::emit(&mut ctx, &artifacts, None, TokenOutputFormat::Base64)
        .expect("emit output");
    let output = ctx.outputs().last().expect("json output present");
    let json: Value = norito::json::from_str(output).expect("valid json");
    assert_eq!(json["flags"], Value::from(0u64));
    assert_eq!(
        json["token_id_hex"],
        Value::from(hex::encode(artifacts.token.token_id()))
    );
}

#[test]
fn handshake_token_id_reports_expected_digest() {
    let mut ctx = TestContext::new();
    let keypair = generate_mldsa_keypair(MlDsaSuite::MlDsa44).expect("keypair");
    let secret_hex = hex::encode(keypair.secret_key());
    let public_hex = hex::encode(keypair.public_key());

    let args = HandshakeTokenIssueArgs {
        suite: MlDsaSuiteArg::MlDsa44,
        issuer_secret_key: None,
        issuer_secret_hex: Some(secret_hex),
        issuer_public_key: None,
        issuer_public_hex: Some(public_hex),
        relay_id: "33".repeat(32),
        transcript_hash: "44".repeat(32),
        issued_at: Some("2026-02-01T00:00:00Z".to_string()),
        expires_at: None,
        ttl_secs: Some(600),
        flags: None,
        output: None,
        token_encoding: TokenOutputFormat::Base64,
    };

    let mut rng = StdRng::seed_from_u64(0xabad_1dea);
    let artifacts = args
        .issue_with_rng(
            &mut ctx,
            &mut rng,
            SystemTime::UNIX_EPOCH + Duration::from_secs(10),
        )
        .expect("issue token");
    let token_hex = hex::encode(&artifacts.token_bytes);

    let id_args = HandshakeTokenIdArgs {
        path: None,
        hex_input: Some(token_hex),
        base64_input: None,
    };
    id_args.run(&mut ctx).expect("compute id");

    let output = ctx.outputs().last().expect("json output");
    let json: Value = norito::json::from_str(output).expect("valid json");
    assert_eq!(
        json["token_id_hex"],
        Value::from(hex::encode(artifacts.token.token_id()))
    );
}

#[test]
fn handshake_token_fingerprint_matches_helper() {
    let mut ctx = TestContext::new();
    let keypair = generate_mldsa_keypair(MlDsaSuite::MlDsa65).expect("keypair");
    let public_hex = hex::encode(keypair.public_key());
    let expected = token::compute_issuer_fingerprint(keypair.public_key());

    let args = HandshakeTokenFingerprintArgs {
        public_key: None,
        public_key_hex: Some(public_hex),
    };
    args.run(&mut ctx).expect("fingerprint");

    let output = ctx.outputs().last().expect("json output");
    let json: Value = norito::json::from_str(output).expect("valid json");
    assert_eq!(
        json["issuer_fingerprint_hex"],
        Value::from(hex::encode(expected))
    );
}

impl RunContext for TestContext {
    fn config(&self) -> &Config {
        &self.cfg
    }

    fn transaction_metadata(&self) -> Option<&Metadata> {
        None
    }

    fn input_instructions(&self) -> bool {
        false
    }

    fn output_instructions(&self) -> bool {
        false
    }

    fn i18n(&self) -> &Localizer {
        &self.i18n
    }

    fn output_format(&self) -> CliOutputFormat {
        self.output_format
    }

    fn print_data<T>(&mut self, data: &T) -> Result<()>
    where
        T: JsonSerialize + ?Sized,
    {
        let bytes = norito::json::to_vec(data)?;
        let out = String::from_utf8(bytes).map_err(|err| eyre!(err.to_string()))?;
        self.printed.push(out);
        self.printed_as_json.push(true);
        Ok(())
    }

    fn println(&mut self, data: impl Display) -> Result<()> {
        self.printed.push(data.to_string());
        self.printed_as_json.push(false);
        Ok(())
    }
}

#[test]
fn gateway_provider_spec_parses_expected_keys() {
    let id_hex = "11".repeat(32);
    let key_hex = "22".repeat(32);
    let spec = format!(
        "name=alpha, provider-id={id_hex}, gateway-key={key_hex}, base-url=https://example.com, stream-token=YWJj"
    );
    let parsed = parse_gateway_provider_spec(&spec).expect("parse spec");
    assert_eq!(parsed.name, "alpha");
    assert_eq!(parsed.provider_id_hex, id_hex);
    assert_eq!(parsed.gateway_public_key_hex, key_hex);
    assert_eq!(parsed.base_url, "https://example.com");
    assert_eq!(parsed.stream_token_b64, "YWJj");
}

#[test]
fn gateway_provider_spec_rejects_missing_fields() {
    let err = parse_gateway_provider_spec("name=alpha, base-url=https://example.com")
        .expect_err("missing provider-id should fail");
    assert!(
        err.to_string().contains("provider-id"),
        "unexpected error: {err}"
    );
}

#[test]
fn validate_hex_digest_enforces_format() {
    let valid = validate_hex_digest(&"ab".repeat(32), "--flag").expect("valid digest");
    assert_eq!(valid, "ab".repeat(32));

    let err = validate_hex_digest("zz", "--flag").expect_err("invalid digest");
    assert!(err.to_string().contains("--flag"));
}

#[test]
fn parse_transport_policy_flag_accepts_valid_value() {
    let value = "soranet-strict".to_string();
    let parsed = parse_transport_policy_flag(Some(&value), "--transport-policy-override")
        .expect("parse transport policy");
    assert_eq!(parsed, Some(TransportPolicy::SoranetStrict));
}

#[test]
fn parse_transport_policy_flag_rejects_noncanonical_inputs() {
    for rejected in [
        "",
        " ",
        " soranet-first",
        "soranet-first ",
        "SORANET-FIRST",
        "soranet_first",
        "soranet_strict",
        "direct_only",
        "soranet-only",
        "soranet_only",
    ] {
        let rejected_value = rejected.to_owned();
        assert!(
            parse_transport_policy_flag(Some(&rejected_value), "--transport-policy").is_err(),
            "noncanonical transport label `{rejected}` must fail"
        );
    }
}

#[test]
fn parse_anonymity_policy_flag_accepts_canonical_value() {
    let value = "anon-majority-pq".to_string();
    let parsed = parse_anonymity_policy_flag(Some(&value), "--anonymity-policy-override")
        .expect("parse anonymity policy");
    assert_eq!(parsed, Some(AnonymityPolicy::MajorityPq));
}

#[test]
fn parse_anonymity_policy_flag_rejects_noncanonical_inputs() {
    for rejected in [
        "",
        " ",
        " anon-guard-pq",
        "anon-guard-pq ",
        "ANON-GUARD-PQ",
        "anon_guard_pq",
        "anon_majority_pq",
        "anon_strict_pq",
        "stage-a",
        "stage_a",
        "stagea",
        "stage-b",
        "stage_b",
        "stageb",
        "stage-c",
        "stage_c",
        "stagec",
        "anon-unknown",
    ] {
        let rejected_value = rejected.to_owned();
        assert!(
            parse_anonymity_policy_flag(Some(&rejected_value), "--anonymity-policy").is_err(),
            "noncanonical anonymity label `{rejected}` must fail"
        );
    }
}

#[test]
fn parse_write_mode_flag_accepts_only_exact_v1_labels() {
    for (label, expected) in [
        ("read-only", WriteModeHint::ReadOnly),
        ("upload-pq-only", WriteModeHint::UploadPqOnly),
    ] {
        let label_value = label.to_owned();
        assert_eq!(
            parse_write_mode_flag(Some(&label_value), "--write-mode")
                .expect("canonical write mode"),
            Some(expected)
        );
    }
    for rejected in [
        "",
        " ",
        " read-only",
        "read-only ",
        "READ-ONLY",
        "read_only",
        "upload_pq_only",
    ] {
        let rejected_value = rejected.to_owned();
        assert!(
            parse_write_mode_flag(Some(&rejected_value), "--write-mode").is_err(),
            "noncanonical write-mode label `{rejected}` must fail"
        );
    }
}

#[test]
fn anonymity_policy_label_matches_expected_values() {
    assert_eq!(
        anonymity_policy_label(AnonymityPolicy::GuardPq),
        "anon-guard-pq"
    );
    assert_eq!(
        anonymity_policy_label(AnonymityPolicy::MajorityPq),
        "anon-majority-pq"
    );
    assert_eq!(
        anonymity_policy_label(AnonymityPolicy::StrictPq),
        "anon-strict-pq"
    );
}

#[test]
fn load_guard_directory_json_rejected() {
    let mut file = NamedTempFile::new().expect("temp file");
    let id_primary = "01".repeat(32);
    let id_secondary = "02".repeat(32);
    let pq_hex = "aa".repeat(ML_KEM_768_PUBLIC_LEN);
    let json = format!(
        r#"{{
  "relays": [
    {{
      "relay_id_hex": "{id_primary}",
      "guard_weight": 10,
      "roles": {{ "entry": true, "middle": false, "exit": false }},
      "endpoints": [{{ "url": "soranet://pq.guard", "priority": 0 }}],
      "ml_kem_public_hex": "{pq_hex}"
    }},
    {{
      "relay_id_hex": "{id_secondary}",
      "guard_weight": 5,
      "roles": {{ "entry": true, "middle": false, "exit": false }},
      "endpoints": [{{ "url": "soranet://classical.guard", "priority": 0 }}]
    }}
  ]
}}
"#
    );
    write!(file, "{json}").expect("write guard directory");
    let json_bytes = fs::read(file.path()).expect("read fixture");
    let digest = hex::encode(compute_snapshot_digest(&json_bytes));
    let err = load_guard_directory(file.path(), &digest, 1_734_000_000)
        .expect_err("json format must be rejected");
    let msg = err.to_string();
    assert!(
        msg.contains("failed to authenticate guard directory"),
        "unexpected error message: {msg}"
    );
    assert!(
        msg.contains("SRCv2"),
        "error should mention the canonical SRCv2 Norito format: {msg}"
    );
}

#[test]
fn load_guard_directory_decodes_srcv2_bundle() {
    let bytes = sample_guard_directory_snapshot_bytes();
    let mut file = NamedTempFile::new().expect("temp file");
    file.write_all(&bytes).expect("write snapshot");

    let digest = hex::encode(compute_snapshot_digest(&bytes));
    let directory =
        load_guard_directory(file.path(), &digest, 1_734_000_000).expect("load directory");
    let entries = directory.entries();
    assert_eq!(entries.len(), 1);
    let descriptor = &entries[0];
    assert_eq!(descriptor.relay_id, [0x11; 32]);
    assert!(descriptor.is_pq_capable());
    assert!(descriptor.certificate().is_some());
    assert_eq!(
        descriptor.certificate_validity(),
        directory.valid_after().zip(directory.valid_until())
    );
    assert_eq!(directory.valid_after(), Some(1_734_000_000));
    assert_eq!(directory.valid_until(), Some(1_734_086_400));
}

#[test]
fn guard_directory_summary_reports_expected_counts() {
    let bytes = sample_guard_directory_snapshot_bytes();
    let summary = inspect_guard_directory_bytes(&bytes).expect("inspect directory");
    assert_eq!(summary.version, 2);
    assert_eq!(summary.authentication, "structural_inspection_only");
    assert_eq!(
        summary.snapshot_digest_hex,
        hex::encode(compute_snapshot_digest(&bytes))
    );
    assert_eq!(summary.issuer_count, 1);
    assert_eq!(summary.relay_count, 1);
    assert_eq!(summary.entry_guards, 1);
    assert_eq!(summary.entry_guards_pq, 1);
    assert_eq!(summary.exit_relays, 0);
    assert_eq!(summary.dual_signed_relays, 1);
    let expected_hash = "ab".repeat(32);
    assert_eq!(
        summary.directory_hash_hex.as_deref(),
        Some(expected_hash.as_str())
    );
    assert!(summary.entry_guard_pq_ratio > 0.99);
}

#[test]
fn authenticated_directory_accepts_matching_snapshot_digest() {
    let bytes = sample_guard_directory_snapshot_bytes();
    let expected = hex::encode(compute_snapshot_digest(&bytes));
    let summary = authenticate_guard_directory_bytes(&bytes, &expected, 1_734_000_000)
        .expect("digest and time should authenticate");
    assert_eq!(summary.authentication, "authenticated");
}

#[test]
fn authenticated_directory_rejects_mismatch_and_expiry() {
    let bytes = sample_guard_directory_snapshot_bytes();
    let mismatch = authenticate_guard_directory_bytes(&bytes, &"00".repeat(32), 1_734_000_000);
    assert!(mismatch.is_err(), "snapshot digest mismatch should fail");

    let expected = hex::encode(compute_snapshot_digest(&bytes));
    let expired = authenticate_guard_directory_bytes(&bytes, &expected, 1_734_086_400);
    assert!(expired.is_err(), "expired snapshot should fail");
}

#[test]
fn write_guard_directory_snapshot_honours_overwrite_flag() {
    use tempfile::TempDir;
    let temp_dir = TempDir::new().expect("temp dir");
    let path = temp_dir.path().join("snapshot.norito");
    let bytes = sample_guard_directory_snapshot_bytes();

    write_guard_directory_snapshot(&path, &bytes, false).expect("first write should succeed");
    let second = write_guard_directory_snapshot(&path, &bytes, false);
    assert!(second.is_err(), "expected overwrite protection");
    write_guard_directory_snapshot(&path, &bytes, true).expect("overwrite when allowed");
}

#[test]
fn pin_list_with_prints_payload() {
    let args = PinListArgs {
        status: Some("approved".to_string()),
        limit: Some(5),
        offset: Some(10),
    };
    let mut ctx = TestContext::new();

    args.run_with(&mut ctx, |_client, filter| {
        assert_eq!(filter.status, Some("approved"));
        assert_eq!(filter.limit, Some(5));
        assert_eq!(filter.offset, Some(10));
        json_response(
            StatusCode::OK,
            &norito::json!({
                "manifests": [ { "digest": "aa" } ]
            }),
        )
    })
    .expect("run should succeed");

    ctx.assert_single_output_contains("\"manifests\"");
}

#[test]
fn pin_list_with_propagates_error_status() {
    let args = PinListArgs {
        status: None,
        limit: None,
        offset: None,
    };
    let mut ctx = TestContext::new();

    let result = args.run_with(&mut ctx, |_client, _| {
        json_response(
            StatusCode::BAD_REQUEST,
            &norito::json!({ "error": "bad request" }),
        )
    });

    assert!(result.is_err());
    assert!(ctx.printed.is_empty());
}

#[test]
fn pin_show_with_handles_not_found() {
    let args = PinShowArgs {
        digest: "deadbeef".to_string(),
    };
    let mut ctx = TestContext::new();

    args.run_with(&mut ctx, |_client, digest| {
        assert_eq!(digest, "deadbeef");
        json_response(
            StatusCode::NOT_FOUND,
            &norito::json!({ "error": "missing" }),
        )
    })
    .expect("run should succeed for 404");

    assert_eq!(
        ctx.printed,
        vec!["manifest `deadbeef` not found".to_string()]
    );
}

#[test]
fn alias_list_with_prints_payload() {
    let args = AliasListArgs {
        limit: Some(3),
        offset: Some(0),
        namespace: Some("docs".to_string()),
        manifest_digest: Some("aa".to_string()),
    };
    let mut ctx = TestContext::new();

    args.run_with(&mut ctx, |_client, filter| {
        assert_eq!(filter.limit, Some(3));
        assert_eq!(filter.namespace, Some("docs"));
        assert_eq!(filter.manifest_digest, Some("aa"));
        json_response(
            StatusCode::OK,
            &norito::json!({
                "aliases": [
                    { "alias": "docs/latest", "digest": "aa" }
                ]
            }),
        )
    })
    .expect("run should succeed");

    ctx.assert_single_output_contains("\"aliases\"");
}

#[test]
fn replication_list_with_prints_payload() {
    let args = ReplicationListArgs {
        limit: Some(2),
        offset: None,
        status: Some("completed".to_string()),
        manifest_digest: None,
    };
    let mut ctx = TestContext::new();

    args.run_with(&mut ctx, |_client, filter| {
        assert_eq!(filter.status, Some("completed"));
        json_response(
            StatusCode::OK,
            &norito::json!({
                "orders": [
                    { "id": "order1", "status": "completed" }
                ]
            }),
        )
    })
    .expect("run should succeed");

    ctx.assert_single_output_contains("\"orders\"");
}

#[test]
fn transparency_cycles_list_prints_payload() {
    let args = TransparencyCyclesListArgs { limit: Some(8) };
    let mut ctx = TestContext::new();

    args.run_with(&mut ctx, |_client, filter| {
        assert_eq!(filter.limit, Some(8));
        json_response(
            StatusCode::OK,
            &norito::json!({
                "cycles": [
                    { "cycle_id_hex": "aa" }
                ]
            }),
        )
    })
    .expect("run should succeed");

    ctx.assert_single_output_contains("\"cycles\"");
}

#[test]
fn transparency_cycles_get_normalizes_cycle_id() {
    let args = TransparencyCyclesGetArgs {
        cycle_id: format!(" 0x{} ", "AA".repeat(16)),
        limit: Some(3),
    };
    let mut ctx = TestContext::new();

    args.run_with(&mut ctx, |_client, cycle_id, filter| {
        assert_eq!(cycle_id, "aa".repeat(16));
        assert_eq!(filter.limit, Some(3));
        json_response(
            StatusCode::OK,
            &norito::json!({
                "cycle_id_hex": "aa"
            }),
        )
    })
    .expect("run should succeed");

    ctx.assert_single_output_contains("\"cycle_id_hex\"");
}

#[test]
fn transparency_cycles_entry_normalizes_identifiers() {
    let args = TransparencyCyclesEntryArgs {
        cycle_id: format!(" 0x{} ", "AB".repeat(16)),
        entry_id: format!(" 0x{} ", "CD".repeat(16)),
    };
    let mut ctx = TestContext::new();

    args.run_with(&mut ctx, |_client, cycle_id, entry_id| {
        assert_eq!(cycle_id, "ab".repeat(16));
        assert_eq!(entry_id, "cd".repeat(16));
        json_response(
            StatusCode::OK,
            &norito::json!({
                "entry_id_hex": "bb"
            }),
        )
    })
    .expect("run should succeed");

    ctx.assert_single_output_contains("\"entry_id_hex\"");
}

#[test]
fn transparency_explorer_prints_payload() {
    let args = TransparencyExplorerArgs { limit: Some(5) };
    let mut ctx = TestContext::new();

    args.run_with(&mut ctx, |_client, filter| {
        assert_eq!(filter.limit, Some(5));
        json_response(
            StatusCode::OK,
            &norito::json!({
                "schema": "sorafs.transparency.explorer_snapshot.v1"
            }),
        )
    })
    .expect("run should succeed");

    ctx.assert_single_output_contains("explorer_snapshot");
}

fn transparency_explorer_canary_fixture_json(
    value: Value,
) -> Result<TransparencyExplorerCanaryHttpResponse> {
    Ok(TransparencyExplorerCanaryHttpResponse {
        status: StatusCode::OK,
        content_type: Some("application/json".to_string()),
        body: norito::json::to_vec(&value)?,
    })
}

fn transparency_explorer_canary_fixture_response(
    url: &str,
    include_private_key: bool,
) -> Result<TransparencyExplorerCanaryHttpResponse> {
    let parsed = Url::parse(url).expect("canary URL should parse");
    let path = parsed.path();
    if path.ends_with("/v1/sorafs/transparency/explorer") {
        assert_eq!(
            parsed
                .query_pairs()
                .find(|(key, _)| key == "limit")
                .map(|(_, value)| value.into_owned()),
            Some("6".to_string())
        );
        let value = if include_private_key {
            norito::json!({
                "schema": "sorafs.transparency.explorer_snapshot.v1",
                "payload_bytes_included": false,
                "private_digest_keys_included": false,
                "proof_token_issuances": [
                    { "proof_token_digest_key": "must-not-ship" }
                ]
            })
        } else {
            norito::json!({
                "schema": "sorafs.transparency.explorer_snapshot.v1",
                "payload_bytes_included": false,
                "private_digest_keys_included": false,
                "cycles": [],
                "proof_token_issuances": []
            })
        };
        return transparency_explorer_canary_fixture_json(value);
    }
    if path.ends_with("/v1/sorafs/transparency/explorer/ui") {
        return Ok(TransparencyExplorerCanaryHttpResponse {
            status: StatusCode::OK,
            content_type: Some("text/html; charset=utf-8".to_string()),
            body: b"<main><h1>SoraFS Transparency Explorer</h1></main>".to_vec(),
        });
    }
    if path.ends_with("/v1/sorafs/transparency/tokens") {
        assert_eq!(
            parsed
                .query_pairs()
                .find(|(key, _)| key == "limit")
                .map(|(_, value)| value.into_owned()),
            Some("6".to_string())
        );
        return transparency_explorer_canary_fixture_json(norito::json!({
            "schema": "sorafs.transparency.proof_token_issuances.v1",
            "payload_bytes_included": false,
            "private_digest_keys_included": false,
            "entries": []
        }));
    }
    panic!("unexpected transparency explorer canary route: {url}");
}

#[test]
fn transparency_explorer_canary_builds_payload_free_evidence() {
    let out_dir = TempDir::new().expect("canary evidence dir");
    let out = out_dir.path().join("nested/evidence.json");
    let args = TransparencyExplorerCanaryArgs {
        torii_url: Some(" https://torii.test/root ".to_string()),
        limit: Some(6),
        timeout_secs: 1,
        out: Some(out.clone()),
    };
    let mut ctx = TestContext::new();
    let mut requested = Vec::new();

    args.run_with_fetch(&mut ctx, |url| {
        requested.push(url.to_string());
        transparency_explorer_canary_fixture_response(url, false)
    })
    .expect("transparency explorer canary should render evidence");

    assert_eq!(requested.len(), 3);
    assert_eq!(ctx.printed.len(), 1);
    assert!(!ctx.printed[0].contains("proof_token_digest_key"));
    let value: Value = norito::json::from_str(&ctx.printed[0]).expect("canary evidence JSON");
    assert_eq!(
        value.get("schema").and_then(Value::as_str),
        Some("sorafs.transparency.explorer_canary.v1")
    );
    assert_eq!(value.get("status").and_then(Value::as_str), Some("passed"));
    assert_eq!(value.get("limit").and_then(Value::as_u64), Some(6));
    assert_eq!(value.get("route_count").and_then(Value::as_u64), Some(3));
    assert_eq!(
        value.get("payload_bytes_included").and_then(Value::as_bool),
        Some(false)
    );
    assert_eq!(
        value
            .get("private_digest_keys_included")
            .and_then(Value::as_bool),
        Some(false)
    );
    let routes = value
        .get("routes")
        .and_then(Value::as_array)
        .expect("canary routes");
    assert!(
        routes
            .iter()
            .any(|route| route.get("name").and_then(Value::as_str) == Some("browser_ui"))
    );
    assert!(routes.iter().any(
        |route| route.get("name").and_then(Value::as_str) == Some("proof_token_issuance_index")
    ));
    let explorer = routes
        .iter()
        .find(|route| route.get("name").and_then(Value::as_str) == Some("explorer_snapshot"))
        .expect("explorer route evidence");
    let explorer_url = explorer
        .get("url")
        .and_then(Value::as_str)
        .expect("explorer URL");
    assert!(explorer_url.contains("/root/v1/sorafs/transparency/explorer"));
    assert!(explorer_url.contains("limit=6"));

    let written: Value = norito::json::from_slice(&fs::read(out).expect("written canary evidence"))
        .expect("written evidence JSON");
    assert_eq!(
        written.get("schema").and_then(Value::as_str),
        Some("sorafs.transparency.explorer_canary.v1")
    );
}

#[test]
fn transparency_explorer_canary_rejects_private_digest_keys() {
    let args = TransparencyExplorerCanaryArgs {
        torii_url: Some("https://torii.test/root".to_string()),
        limit: Some(6),
        timeout_secs: 1,
        out: None,
    };
    let mut ctx = TestContext::new();

    let err = args
        .run_with_fetch(&mut ctx, |url| {
            transparency_explorer_canary_fixture_response(url, true)
        })
        .expect_err("transparency explorer canary must reject private digest keys");

    assert!(err.to_string().contains("digest-key"));
    assert!(ctx.printed.is_empty());
}

fn transparency_publication_canary_fixture_response(
    url: &str,
    include_publisher_identity: bool,
    status: StatusCode,
) -> Result<TransparencyExplorerCanaryHttpResponse> {
    if status != StatusCode::OK {
        return Ok(TransparencyExplorerCanaryHttpResponse {
            status,
            content_type: Some("application/json".to_string()),
            body: br#"{"error":"publication route unavailable must not leak"}"#.to_vec(),
        });
    }
    let parsed = Url::parse(url).expect("publication canary URL should parse");
    assert_eq!(
        parsed
            .query_pairs()
            .find(|(key, _)| key == "limit")
            .map(|(_, value)| value.into_owned()),
        Some("3".to_string())
    );
    let path = parsed.path();
    let cycle_id = "11".repeat(16);
    let publisher_labels = if include_publisher_identity {
        norito::json!({
            "publisher_peer_id": "peer-a",
            "publisher_public_key_hex": ("a1".repeat(32)),
        })
    } else {
        norito::json!({})
    };
    if path.ends_with("/v1/sorafs/transparency/cycles") {
        return transparency_explorer_canary_fixture_json(norito::json!({
            "schema": "sorafs.transparency.cycles.v1",
            "published_cycle_count": 1_u64,
            "returned_cycle_count": 1_u64,
            "limit": 3_u64,
            "truncated": false,
            "cycles": [
                {
                    "cycle_id_hex": cycle_id,
                    "block_hash_hex": ("b2".repeat(32)),
                    "publication_hash_hex": ("c3".repeat(32)),
                    "entry_root_hex": ("d4".repeat(32)),
                    "encoded_blake3": ("e5".repeat(32)),
                    "source_entry": {
                        "labels": publisher_labels
                    }
                }
            ]
        }));
    }
    if path.ends_with(&format!("/v1/sorafs/transparency/cycles/{cycle_id}")) {
        return transparency_explorer_canary_fixture_json(norito::json!({
            "schema": "sorafs.transparency.cycle_publication.v1",
            "cycle_id_hex": cycle_id,
            "encoded_blake3": ("e5".repeat(32)),
            "proof_count": 2_u64,
            "returned_proof_count": 1_u64,
            "limit": 3_u64,
            "truncated_proofs": true,
            "entry": {
                "labels": publisher_labels
            },
            "verification": {
                "valid": true,
                "all_proofs_verified": true,
                "block_hash_hex": ("b2".repeat(32)),
                "publication_hash_hex": ("c3".repeat(32)),
                "entry_root_hex": ("d4".repeat(32)),
                "proof_count": 2_u64
            },
            "publication": {
                "proofs": [
                    { "public_subject": "manifest-must-not-leak" }
                ]
            }
        }));
    }
    panic!("unexpected transparency publication canary route: {url}");
}

#[test]
fn transparency_publication_canary_builds_payload_free_evidence() {
    let out_dir = TempDir::new().expect("publication canary evidence dir");
    let out = out_dir.path().join("nested/evidence.json");
    let cycle_id = "11".repeat(16);
    let args = TransparencyPublicationCanaryArgs {
        torii_url: Some(" https://torii.test/root ".to_string()),
        cycle_ids: vec![cycle_id],
        limit: Some(3),
        timeout_secs: 1,
        out: Some(out.clone()),
    };
    let mut ctx = TestContext::new();
    let mut requested = Vec::new();

    args.run_with_fetch(&mut ctx, |url| {
        requested.push(url.to_string());
        transparency_publication_canary_fixture_response(url, true, StatusCode::OK)
    })
    .expect("publication canary should render evidence");

    assert_eq!(requested.len(), 2);
    assert_eq!(ctx.printed.len(), 1);
    assert!(!ctx.printed[0].contains("manifest-must-not-leak"));
    let value: Value =
        norito::json::from_str(&ctx.printed[0]).expect("publication canary evidence JSON");
    assert_eq!(
        value.get("schema").and_then(Value::as_str),
        Some("sorafs.transparency.publication_canary.v1")
    );
    assert_eq!(value.get("status").and_then(Value::as_str), Some("passed"));
    assert_eq!(value.get("route_count").and_then(Value::as_u64), Some(2));
    assert_eq!(
        value.get("passed_route_count").and_then(Value::as_u64),
        Some(2)
    );
    assert_eq!(
        value
            .get("cycle_detail_probe_count")
            .and_then(Value::as_u64),
        Some(1)
    );
    assert_eq!(
        value
            .get("publication_bodies_included")
            .and_then(Value::as_bool),
        Some(false)
    );
    let routes = value
        .get("routes")
        .and_then(Value::as_array)
        .expect("publication canary routes");
    assert!(routes.iter().all(|route| {
        route
            .get("anchor_metadata_present")
            .and_then(Value::as_bool)
            == Some(true)
    }));
    assert!(routes.iter().all(|route| {
        route
            .get("publisher_identity_present")
            .and_then(Value::as_bool)
            == Some(true)
    }));

    let written: Value =
        norito::json::from_slice(&fs::read(out).expect("written publication canary evidence"))
            .expect("written evidence JSON");
    assert_eq!(
        written.get("schema").and_then(Value::as_str),
        Some("sorafs.transparency.publication_canary.v1")
    );
}

#[test]
fn transparency_publication_canary_rejects_malformed_cycle_id_before_fetch() {
    let args = TransparencyPublicationCanaryArgs {
        torii_url: Some("https://torii.test/root".to_string()),
        cycle_ids: vec!["not-a-cycle-id".to_string()],
        limit: Some(3),
        timeout_secs: 1,
        out: None,
    };
    let mut ctx = TestContext::new();

    let err = args
        .run_with_fetch(&mut ctx, |_url| {
            panic!("malformed cycle id must fail before HTTP fetch")
        })
        .expect_err("malformed cycle id must be rejected");

    assert!(
        err.to_string()
            .contains("--cycle-id must be a 16-byte hex string")
    );
    assert!(ctx.printed.is_empty());
}

#[test]
fn transparency_publication_canary_fails_missing_publisher_identity() {
    let args = TransparencyPublicationCanaryArgs {
        torii_url: Some("https://torii.test/root".to_string()),
        cycle_ids: Vec::new(),
        limit: Some(3),
        timeout_secs: 1,
        out: None,
    };
    let mut ctx = TestContext::new();

    args.run_with_fetch(&mut ctx, |url| {
        transparency_publication_canary_fixture_response(url, false, StatusCode::OK)
    })
    .expect("publication canary should emit failed evidence");

    let value: Value =
        norito::json::from_str(&ctx.printed[0]).expect("publication canary evidence JSON");
    assert_eq!(value.get("status").and_then(Value::as_str), Some("failed"));
    assert_eq!(
        value.get("passed_route_count").and_then(Value::as_u64),
        Some(0)
    );
    assert!(
        value
            .get("routes")
            .and_then(Value::as_array)
            .expect("routes")
            .iter()
            .all(|route| route
                .get("publisher_identity_present")
                .and_then(Value::as_bool)
                == Some(false))
    );
}

#[test]
fn transparency_publication_canary_records_http_failure_without_body() {
    let args = TransparencyPublicationCanaryArgs {
        torii_url: Some("https://torii.test/root".to_string()),
        cycle_ids: Vec::new(),
        limit: Some(3),
        timeout_secs: 1,
        out: None,
    };
    let mut ctx = TestContext::new();

    args.run_with_fetch(&mut ctx, |url| {
        transparency_publication_canary_fixture_response(url, true, StatusCode::BAD_GATEWAY)
    })
    .expect("HTTP failure should still emit canary evidence");

    assert_eq!(ctx.printed.len(), 1);
    assert!(!ctx.printed[0].contains("publication route unavailable"));
    let value: Value =
        norito::json::from_str(&ctx.printed[0]).expect("publication canary evidence JSON");
    assert_eq!(value.get("status").and_then(Value::as_str), Some("failed"));
    assert_eq!(
        value.get("passed_route_count").and_then(Value::as_u64),
        Some(0)
    );
}

#[test]
fn transparency_tokens_prints_payload() {
    let args = TransparencyTokensArgs { limit: Some(7) };
    let mut ctx = TestContext::new();

    args.run_with(&mut ctx, |_client, filter| {
        assert_eq!(filter.limit, Some(7));
        json_response(
            StatusCode::OK,
            &norito::json!({
                "entries": [
                    { "payload_kind": "proof_token_issuance" }
                ]
            }),
        )
    })
    .expect("run should succeed");

    ctx.assert_single_output_contains("\"proof_token_issuance\"");
}

#[test]
fn transparency_token_issuance_submit_reads_json_payload() {
    let file = write_json_file(&norito::json!({
        "token_b64": "proof-token-frame",
        "signer_key_hex": ("a1".repeat(32)),
        "evidence_digest_hex": ("b2".repeat(32)),
        "policy_digest_hex": ("c3".repeat(32)),
        "metadata": [
            { "key": "producer", "value": "gateway-a" }
        ]
    }));
    let args = TransparencyTokenIssuanceSubmitArgs {
        payload: file.path().to_path_buf(),
    };
    let mut ctx = TestContext::new();

    args.run_with(&mut ctx, |_client, payload| {
        let value: Value = norito::json::from_slice(payload).expect("payload is json");
        assert_eq!(
            value.get("token_b64").and_then(Value::as_str),
            Some("proof-token-frame")
        );
        assert_eq!(
            value.get("signer_key_hex").and_then(Value::as_str),
            Some("a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1")
        );
        json_response(
            StatusCode::ACCEPTED,
            &norito::json!({
                "schema": "sorafs.transparency.proof_token_issuance.ingest.v1"
            }),
        )
    })
    .expect("run should succeed");

    ctx.assert_single_output_contains("proof_token_issuance");
}

#[test]
fn transparency_token_issuance_canary_writes_payload_free_evidence() {
    let issuance_file = write_json_file(&norito::json!({
        "token_b64": "proof-token-frame-must-not-leak",
        "signer_key_hex": ("a1".repeat(32)),
        "evidence_digest_hex": ("b2".repeat(32)),
        "policy_digest_hex": ("c3".repeat(32)),
        "metadata": [
            { "key": "producer", "value": "gateway-a" }
        ]
    }));
    let out_dir = TempDir::new().expect("proof-token issuance canary evidence dir");
    let out = out_dir.path().join("nested/evidence.json");
    let args = TransparencyTokenIssuanceCanaryArgs {
        issuances: vec![issuance_file.path().to_path_buf()],
        out: Some(out.clone()),
    };
    let mut ctx = TestContext::new();
    let mut submitted = 0_usize;

    args.run_with(&mut ctx, |_client, payload| {
        submitted += 1;
        let value: Value = norito::json::from_slice(payload).expect("issuance payload JSON");
        assert_eq!(
            value.get("token_b64").and_then(Value::as_str),
            Some("proof-token-frame-must-not-leak")
        );
        json_response(
            StatusCode::ACCEPTED,
            &norito::json!({
                "schema": "sorafs.transparency.proof_token_issuance.ingest.v1",
                "token_id_hex": "token-id-must-not-leak"
            }),
        )
    })
    .expect("proof-token issuance canary should succeed");

    assert_eq!(submitted, 1);
    assert!(out.exists(), "canary evidence should be written");
    assert_eq!(ctx.printed.len(), 1);
    let evidence: Value = norito::json::from_str(&ctx.printed[0]).expect("canary evidence JSON");
    assert_eq!(
        evidence.get("schema").and_then(Value::as_str),
        Some("sorafs.transparency.proof_token_issuance.canary.v1")
    );
    assert_eq!(
        evidence.get("status").and_then(Value::as_str),
        Some("passed")
    );
    assert_eq!(evidence.get("probe_count").and_then(Value::as_u64), Some(1));
    assert_eq!(
        evidence.get("passed_probe_count").and_then(Value::as_u64),
        Some(1)
    );
    assert_eq!(
        evidence.get("issuance_probe_count").and_then(Value::as_u64),
        Some(1)
    );
    assert_eq!(
        evidence
            .get("payload_bytes_included")
            .and_then(Value::as_bool),
        Some(false)
    );
    assert_eq!(
        evidence
            .get("proof_token_frames_included")
            .and_then(Value::as_bool),
        Some(false)
    );
    assert_eq!(
        evidence
            .get("response_bodies_included")
            .and_then(Value::as_bool),
        Some(false)
    );
    assert!(
        !ctx.printed[0].contains("proof-token-frame-must-not-leak"),
        "canary evidence must not include proof-token frames"
    );
    assert!(
        !ctx.printed[0].contains("token-id-must-not-leak"),
        "canary evidence must not archive response bodies"
    );
}

#[test]
fn transparency_token_issuance_canary_records_failed_probe_without_body() {
    let issuance_file = write_json_file(&norito::json!({
        "token_b64": "proof-token-frame-must-not-leak",
        "signer_key_hex": ("a1".repeat(32)),
        "evidence_digest_hex": ("b2".repeat(32)),
        "policy_digest_hex": ("c3".repeat(32)),
    }));
    let args = TransparencyTokenIssuanceCanaryArgs {
        issuances: vec![issuance_file.path().to_path_buf()],
        out: None,
    };
    let mut ctx = TestContext::new();

    args.run_with(&mut ctx, |_client, _payload| {
        json_response(
            StatusCode::BAD_GATEWAY,
            &norito::json!({
                "error": "proof-token producer unavailable"
            }),
        )
    })
    .expect("failed probe should still emit canary evidence");

    assert_eq!(ctx.printed.len(), 1);
    let evidence: Value = norito::json::from_str(&ctx.printed[0]).expect("canary evidence JSON");
    assert_eq!(
        evidence.get("status").and_then(Value::as_str),
        Some("failed")
    );
    assert_eq!(
        evidence.get("passed_probe_count").and_then(Value::as_u64),
        Some(0)
    );
    assert!(
        !ctx.printed[0].contains("proof-token producer unavailable"),
        "canary evidence must not archive response bodies"
    );
}

#[test]
fn transparency_token_issuance_canary_rejects_empty_payload_list() {
    let args = TransparencyTokenIssuanceCanaryArgs {
        issuances: Vec::new(),
        out: None,
    };
    let mut ctx = TestContext::new();

    let err = args
        .run_with(&mut ctx, |_client, _| unreachable!("submit must not run"))
        .expect_err("missing issuance payloads must be rejected");
    assert!(err.to_string().contains("at least one --issuance"));
    assert!(ctx.printed.is_empty());
}

#[test]
fn transparency_privacy_aggregate_source_event_reads_json_payload() {
    let mut file = NamedTempFile::new().expect("privacy aggregate source-event file");
    file.write_all(
        &norito::json::to_vec(&norito::json!({
            "event_id": "privacy-event-1",
            "occurred_at_unix": 1_800_000_500_u64,
            "population_label": "moderation.global",
            "metrics": [
                { "key": "quarantined", "value": 3_u64 }
            ],
            "policy_digest_hex": ("a1".repeat(32)),
        }))
        .expect("serialize privacy aggregate source-event JSON"),
    )
    .expect("write privacy aggregate source-event JSON");
    let args = TransparencyPrivacyAggregateSourceEventArgs {
        payload: file.path().to_path_buf(),
    };
    let mut ctx = TestContext::new();

    args.run_with(&mut ctx, |_client, payload| {
        let value: Value = norito::json::from_slice(payload).expect("payload is json");
        assert_eq!(
            value.get("event_id").and_then(Value::as_str),
            Some("privacy-event-1")
        );
        assert_eq!(
            value.get("population_label").and_then(Value::as_str),
            Some("moderation.global")
        );
        json_response(
            StatusCode::ACCEPTED,
            &norito::json!({ "status": "accepted" }),
        )
    })
    .expect("run should succeed");

    ctx.assert_single_output_contains("\"accepted\"");
}
