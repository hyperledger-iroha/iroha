//! Tests for xtask command parsing and release helpers.
use super::*;
use norito::json::Value;

#[test]
fn kagami_bundle_selects_native_cli_profile_and_one_explicit_authority() {
    assert!(matches!(
        parse_command(["xtask", "kagami-bundle"].into_iter().map(String::from)).unwrap(),
        CommandKind::KagamiBundle { network_profiles: None, profile, .. } if profile == "release"
    ));
    assert!(matches!(
        parse_command(["xtask", "kagami-bundle", "--profile", "debug"].into_iter().map(String::from)).unwrap(),
        CommandKind::KagamiBundle { profile, .. } if profile == "debug"
    ));
    let input = std::env::temp_dir().join("cli-installer-profile.nrt");
    let path = input.to_string_lossy();
    assert!(
        parse_command(
            [
                "xtask",
                "kagami-bundle",
                "--network-profiles",
                path.as_ref()
            ]
            .into_iter()
            .map(String::from)
        )
        .is_err(),
        "default release rejects caller authority"
    );
    assert!(matches!(
        parse_command([
            "xtask", "kagami-bundle", "--profile", "debug", "--network-profiles", path.as_ref(),
        ].into_iter().map(String::from)).unwrap(),
        CommandKind::KagamiBundle { network_profiles: Some(selected), profile, .. }
            if selected == input && profile == "debug"
    ));
    for arguments in [
        vec!["xtask", "kagami-bundle", "--profile", "local-release"],
        vec!["xtask", "kagami-bundle", "--kagami", "other"],
        vec!["xtask", "kagami-bundle", "--network-profiles"],
        vec![
            "xtask",
            "kagami-bundle",
            "--network-profiles",
            "a",
            "--network-profiles",
            "b",
        ],
    ] {
        assert!(parse_command(arguments.into_iter().map(String::from)).is_err());
    }
}

#[test]
fn mochi_bundle_rejects_local_release_profile_during_argument_parsing() {
    let result = parse_command(
        ["xtask", "mochi-bundle", "--profile", "local-release"]
            .into_iter()
            .map(String::from),
    );
    assert!(result.is_err_and(|error| error.to_string().contains("local-release")));
}
#[test]
fn mochi_bundle_profiles_require_one_explicit_installer_artifact() {
    let input = std::env::temp_dir().join("installer-profile.nrt");
    let path = input.to_string_lossy();
    assert!(
        parse_command(
            ["xtask", "mochi-bundle", "--network-profiles", path.as_ref()]
                .into_iter()
                .map(String::from)
        )
        .is_err(),
        "release authority cannot come from a caller override"
    );
    let command = parse_command(
        [
            "xtask",
            "mochi-bundle",
            "--profile",
            "debug",
            "--network-profiles",
            path.as_ref(),
        ]
        .into_iter()
        .map(String::from),
    )
    .unwrap();
    assert!(
        matches!(command, CommandKind::MochiBundle { network_profiles: Some(selected), .. } if selected == input)
    );
    assert!(matches!(
        parse_command(["xtask", "mochi-bundle"].into_iter().map(String::from)).unwrap(),
        CommandKind::MochiBundle {
            network_profiles: None,
            ..
        }
    ));
    assert!(
        parse_command(
            ["xtask", "mochi-bundle", "--network-profiles"]
                .into_iter()
                .map(String::from)
        )
        .is_err()
    );
    assert!(
        parse_command(
            [
                "xtask",
                "mochi-bundle",
                "--network-profiles",
                path.as_ref(),
                "--network-profiles",
                path.as_ref()
            ]
            .into_iter()
            .map(String::from)
        )
        .is_err()
    );
}
#[test]
fn norito_rpc_fixtures_accepts_only_the_canonical_output_root_option() {
    assert!(
        parse_command(
            ["xtask", "norito-rpc-fixtures"]
                .into_iter()
                .map(String::from)
        )
        .is_err(),
        "fixture generation must require a create-only output root"
    );
    let output_root = std::env::temp_dir()
        .join("iroha-norito-stage-parser")
        .to_string_lossy()
        .into_owned();
    let args = [
        "xtask",
        "norito-rpc-fixtures",
        "--output-root",
        output_root.as_str(),
    ];
    assert!(matches!(
        parse_command(args.into_iter().map(String::from)).expect("canonical option parses"),
        CommandKind::NoritoRpcFixtures { .. }
    ));
    for retired in [
        "--fixtures",
        "--exporter",
        "--exporter-manifest",
        "-o",
        "--out",
        "--output",
        "--out-dir",
        "--selection",
        "--selection-manifest",
        "--all",
        "--skip-encoded-check",
    ] {
        let args = ["xtask", "norito-rpc-fixtures", retired];
        let error = match parse_command(args.into_iter().map(String::from)) {
            Ok(_) => panic!("retired option {retired} must be rejected"),
            Err(error) => error,
        };
        assert!(
            error.to_string().contains("unknown flag"),
            "unexpected error for {retired}: {error}"
        );
    }
}
#[test]
fn norito_rpc_fixtures_selects_one_explicit_local_integration_mode() {
    let output_root = workspace_root().join("target/norito-rpc-local/fixture-parser-test");
    let output_text = output_root.to_string_lossy().into_owned();
    let args = [
        "xtask",
        "norito-rpc-fixtures",
        "--local-integration",
        "--output-root",
        output_text.as_str(),
    ];
    let CommandKind::NoritoRpcFixtures { options } =
        parse_command(args.into_iter().map(String::from)).expect("local mode parses")
    else {
        panic!("expected fixture command");
    };
    assert_eq!(
        options,
        NoritoRpcFixtureOptions::local_integration(output_root)
    );
    for invalid in [
        vec!["xtask", "norito-rpc-fixtures", "--local-integration"],
        vec![
            "xtask",
            "norito-rpc-fixtures",
            "--local-integration",
            "--local-integration",
            "--output-root",
            output_text.as_str(),
        ],
    ] {
        assert!(parse_command(invalid.into_iter().map(String::from)).is_err());
    }
}
#[test]
fn norito_rpc_fixtures_rejects_ambiguous_output_roots() {
    for invalid in [
        "",
        ".",
        "..",
        "artifacts/norito-stage",
        "../stage",
        "stage/../escape",
        "/",
        "--all",
    ] {
        let args = ["xtask", "norito-rpc-fixtures", "--output-root", invalid];
        let error = match parse_command(args.into_iter().map(String::from)) {
            Ok(_) => panic!("ambiguous output root {invalid:?} must be rejected"),
            Err(error) => error,
        };
        assert!(
            error.to_string().contains("output-root"),
            "unexpected error for {invalid:?}: {error}"
        );
    }
}
#[test]
fn norito_rpc_verify_accepts_only_one_explicit_report_target() {
    for arguments in [
        vec!["xtask", "norito-rpc-verify"],
        vec!["xtask", "norito-rpc-verify", "--json-out", "-"],
        vec![
            "xtask",
            "norito-rpc-verify",
            "--json-out",
            "artifacts/norito-report.json",
        ],
    ] {
        assert!(matches!(
            parse_command(arguments.into_iter().map(String::from))
                .expect("valid verifier options parse"),
            CommandKind::NoritoRpcVerify { .. }
        ));
    }
    for arguments in [
        vec!["xtask", "norito-rpc-verify", "--json-out"],
        vec!["xtask", "norito-rpc-verify", "--json-out", ""],
        vec!["xtask", "norito-rpc-verify", "--json-out", "--unknown"],
        vec![
            "xtask",
            "norito-rpc-verify",
            "--json-out",
            "first.json",
            "--json-out",
            "second.json",
        ],
    ] {
        assert!(parse_command(arguments.into_iter().map(String::from)).is_err());
    }
}
#[test]
fn norito_rpc_verify_help_describes_the_fixture_only_contract() {
    let help = NORITO_RPC_VERIFY_USAGE_DESCRIPTION.to_ascii_lowercase();
    for required in [
        "fixture", "alias", "schema", "compact", "android", "python", "swift",
    ] {
        assert!(
            help.contains(required),
            "missing `{required}` from verifier help"
        );
    }
    for false_claim in ["router", "endpoint", "transport"] {
        assert!(
            !help.contains(false_claim),
            "verifier help must not claim `{false_claim}` behavior"
        );
    }
}
#[test]
fn norito_rpc_fixture_help_discloses_every_publication_surface() {
    let help = NORITO_RPC_FIXTURES_USAGE_DESCRIPTION.to_ascii_lowercase();
    for required in [
        "canonical",
        "alias",
        "android",
        "python",
        "swift",
        "output root",
    ] {
        assert!(
            help.contains(required),
            "missing `{required}` from fixture-owner help"
        );
    }
}
#[test]
fn dev_vote_fixture_default_path_points_into_fixtures() {
    let default = default_dev_vote_fixture_path();
    assert!(default.ends_with("fixtures/zk/dev_vote_membership"));
}
#[test]
fn soranet_fixture_default_path_points_into_tests() {
    let default = soranet::default_fixture_dir(&workspace_root());
    assert!(default.ends_with("tests/interop/soranet/capabilities"));
}
#[test]
fn parse_sorafs_adoption_check_rejects_relaxation_without_override_id() {
    let args = ["xtask", "sorafs-adoption-check", "--allow-single-source"];
    let iter = args.into_iter().map(String::from);
    let err = match parse_command(iter) {
        Ok(_) => panic!("relaxation flag must require an override id"),
        Err(err) => err,
    };
    let message = err.to_string();
    assert!(
        message.contains("require --adoption-override-id"),
        "unexpected error: {message}"
    );
}
#[test]
fn parse_sorafs_adoption_check_rejects_malformed_override_id() {
    let args = [
        "xtask",
        "sorafs-adoption-check",
        "--allow-zero-weight",
        "--adoption-override-id",
        "bad id",
    ];
    let iter = args.into_iter().map(String::from);
    let err = match parse_command(iter) {
        Ok(_) => panic!("malformed override id must fail"),
        Err(err) => err,
    };
    let message = err.to_string();
    assert!(
        message.contains("may contain only"),
        "unexpected error: {message}"
    );
}
#[test]
fn parse_sorafs_adoption_check_accepts_relaxation_with_override_id() {
    let args = [
        "xtask",
        "sorafs-adoption-check",
        "--allow-single-source",
        "--allow-zero-weight",
        "--adoption-override-id",
        "INC-2026-07-DIRECT",
    ];
    let iter = args.into_iter().map(String::from);
    let command = parse_command(iter).expect("valid override id should parse");
    match command {
        CommandKind::SorafsAdoptionCheck { options, .. } => {
            assert!(options.allow_single_source_fallback);
            assert!(!options.require_positive_weight);
        }
        _ => panic!("expected sorafs-adoption-check command"),
    }
}
/// Write `seed_hex` as one line to a new file under `directory` that only its owner can access:
/// the only form in which `sm-operator-snippet` accepts a seed.
fn write_sm_seed_file(directory: &Path, seed_hex: &str) -> PathBuf {
    use std::io::Write as _;
    // The directory is restricted to its owner whatever the process umask is: the reader
    // refuses a file below a directory that another account can write.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700))
            .expect("restrict the seed directory");
    }
    let path = directory.join("sm2.seed");
    let mut file = iroha_fs::RetainedFile::create_new_private(&path).expect("create the seed file");
    writeln!(file.file_mut(), "{seed_hex}").expect("write the seed file");
    file.file().sync_all().expect("flush the seed file");
    file.revalidate().expect("retain the seed file");
    path
}
#[test]
fn sm_operator_snippet_takes_the_seed_only_as_a_file_path() {
    const SEED: &str = "00112233445566778899AABBCCDDEEFF00112233445566778899AABBCCDDEEFF";
    let args = ["xtask", "sm-operator-snippet", "--seed-hex", SEED];
    let err = match parse_command(args.into_iter().map(String::from)) {
        Ok(_) => panic!("a literal seed must not be an accepted option"),
        Err(err) => err,
    };
    let message = err.to_string();
    assert!(
        message.contains("unknown flag for sm-operator-snippet: --seed-hex"),
        "unexpected error: {message}"
    );
    assert!(!message.contains(SEED), "unexpected error: {message}");
    for (argument, shown) in [
        (format!("--seed-hex={SEED}"), "--seed-hex"),
        (SEED.to_owned(), "<argument>"),
    ] {
        let args = [
            "xtask".to_owned(),
            "sm-operator-snippet".to_owned(),
            argument,
        ];
        let message = match parse_command(args.into_iter()) {
            Ok(_) => panic!("a literal seed must not be an accepted argument"),
            Err(err) => err.to_string(),
        };
        assert!(
            message.contains(&format!("unknown flag for sm-operator-snippet: {shown}")),
            "unexpected error: {message}"
        );
        assert!(!message.contains(SEED), "unexpected error: {message}");
    }
    let args = [
        "xtask",
        "sm-operator-snippet",
        "--seed-file",
        "/private/run/sm2.seed",
    ];
    match parse_command(args.into_iter().map(String::from)).expect("the seed file option parses") {
        CommandKind::SmOperatorSnippet { options } => {
            assert_eq!(
                options.seed_file.as_deref(),
                Some(Path::new("/private/run/sm2.seed"))
            );
        }
        _ => panic!("expected sm-operator-snippet command"),
    }
}
#[cfg(unix)]
#[test]
fn sm_operator_snippet_refuses_shared_linked_relative_and_malformed_seed_files() {
    use std::os::unix::fs::{PermissionsExt as _, symlink};
    const SEED: &str = "00112233445566778899AABBCCDDEEFF00112233445566778899AABBCCDDEEFF";
    let temp = TempDir::new().expect("temp dir");
    let json_path = temp.path().join("sm2-key.json");
    let refused = |seed_file: PathBuf| {
        let options = crate::sm::SmOperatorSnippetOptions {
            distid: Some("CN12345678901234".to_string()),
            seed_file: Some(seed_file),
            json_out: Some(crate::sm::OutputTarget::file(json_path.clone())),
            snippet_out: Some(crate::sm::OutputTarget::file(
                temp.path().join("client-sm2.toml"),
            )),
        };
        let message = match crate::sm::generate_sm_operator_snippet(options) {
            Ok(()) => panic!("an unsafe seed file must be refused"),
            Err(err) => err.to_string(),
        };
        assert!(
            message.contains("--seed-file"),
            "unexpected error: {message}"
        );
        assert!(!message.contains(SEED), "unexpected error: {message}");
        assert!(!json_path.exists(), "nothing is written for a refused seed");
    };
    let seed_file = write_sm_seed_file(temp.path(), SEED);
    let link = temp.path().join("sm2-link.seed");
    symlink(&seed_file, &link).expect("create the seed symlink");
    refused(link);
    refused(PathBuf::from("sm2.seed"));
    // The seed itself in place of the path is a relative path, and is not repeated.
    refused(PathBuf::from(SEED));
    std::fs::set_permissions(&seed_file, std::fs::Permissions::from_mode(0o644))
        .expect("share the seed file");
    refused(seed_file);
    let malformed = TempDir::new().expect("temp dir");
    refused(write_sm_seed_file(malformed.path(), "not hexadecimal"));
}
#[test]
fn sm_operator_snippet_with_seed_emits_expected_files() {
    const SEED: &str = "00112233445566778899AABBCCDDEEFF00112233445566778899AABBCCDDEEFF";
    let temp = TempDir::new().expect("temp dir");
    let json_path = temp.path().join("output").join("sm2-key.json");
    let snippet_path = temp.path().join("output").join("client-sm2.toml");
    let options = crate::sm::SmOperatorSnippetOptions {
        distid: Some("CN12345678901234".to_string()),
        seed_file: Some(write_sm_seed_file(temp.path(), SEED)),
        json_out: Some(crate::sm::OutputTarget::file(json_path.clone())),
        snippet_out: Some(crate::sm::OutputTarget::file(snippet_path.clone())),
    };
    crate::sm::generate_sm_operator_snippet(options).expect("generate snippet");
    let json_text = std::fs::read_to_string(&json_path).expect("read sm2-key.json");
    let value: Value = norito::json::from_str(&json_text).expect("parse sm2 json");
    // The key is the one derived from the seed that the file holds.
    let expected = iroha_crypto::sm::Sm2PrivateKey::from_seed(
        "CN12345678901234",
        &hex::decode(SEED).expect("fixture seed"),
    )
    .expect("derive the key of the fixture seed");
    assert_eq!(
        value["private_key_hex"].as_str(),
        Some(hex::encode_upper(expected.secret_bytes()).as_str())
    );
    assert_eq!(
        value["distid"],
        norito::json!("CN12345678901234"),
        "distid should match input"
    );
    assert!(
        value["public_key_config"]
            .as_str()
            .expect("public key string")
            .parse::<iroha_crypto::PublicKey>()
            .is_ok(),
        "public key config should round-trip via PublicKey::from_str"
    );
    let snippet = std::fs::read_to_string(&snippet_path).expect("read client-sm2.toml");
    assert!(
        snippet.contains("public_key = \""),
        "snippet should contain public key entry"
    );
    assert!(
        snippet.contains("[crypto]"),
        "snippet should include crypto section"
    );
    assert!(
        snippet.contains("default_hash = \"sm3-256\""),
        "snippet should set default_hash to sm3-256"
    );
    assert!(
        snippet.contains("allowed_signing = [\"ed25519\", \"sm2\"]"),
        "snippet should include sm2 in allowed_signing by default (with guidance comment)"
    );
    assert!(
        snippet.contains("sm2_distid_default = \"CN12345678901234\""),
        "snippet should embed the configured sm2_distid_default"
    );
    assert!(
        snippet.contains("# enable_sm_openssl_preview"),
        "snippet should mention optional OpenSSL preview toggle"
    );
}
#[test]
fn sm_operator_snippet_supports_stdout_targets() {
    let temp = TempDir::new().expect("temp dir");
    let snippet_path = temp.path().join("client-sm2.toml");
    let options = crate::sm::SmOperatorSnippetOptions {
        distid: Some("CN5555444433332222".to_string()),
        seed_file: Some(write_sm_seed_file(
            temp.path(),
            "AA11223344556677889900AABBCCDDEEFF00112233445566778899AABBCCDD00",
        )),
        json_out: Some(crate::sm::OutputTarget::Stdout),
        snippet_out: Some(crate::sm::OutputTarget::file(snippet_path.clone())),
    };
    crate::sm::generate_sm_operator_snippet(options).expect("generate snippet");
    assert!(
        !snippet_path.parent().unwrap().join("sm2-key.json").exists(),
        "JSON file should not be created when streamed to stdout"
    );
    let snippet = std::fs::read_to_string(&snippet_path).expect("read snippet");
    assert!(
        snippet.contains("[crypto]"),
        "stdout run should still produce snippet file when requested"
    );
}
#[test]
fn iso_bridge_lint_uses_default_reference_data() {
    lint_iso_bridge(IsoLintOptions::default()).expect("default iso lint should succeed");
}
#[cfg(feature = "dev-vote-fixture")]
#[test]
fn development_vote_fixture_math_identity_and_reproducibility() {
    let temp = TempDir::new().expect("temp dir");
    let summary = write_bundle(temp.path()).expect("write bundle");
    let attestation =
        vote_tally::attestation_manifest(&summary, temp.path()).expect("attestation manifest");
    let second = TempDir::new().expect("second deterministic fixture");
    let second_summary = write_bundle(second.path()).expect("second bundle");
    compare_bundle_dirs(second.path(), temp.path()).expect("exact deterministic artifacts");
    assert_eq!(
        attestation,
        vote_tally::attestation_manifest(&second_summary, second.path()).unwrap()
    );
    assert_eq!(
        attestation["bundle"]["production_admissible"],
        norito::json!(false)
    );
    assert_eq!(
        attestation["bundle"]["purpose"],
        norito::json!("development-only fixed-witness membership")
    );
    assert_eq!(
        attestation["hash_algorithm"],
        norito::json!("blake2b-256"),
        "attestation must record the hash function"
    );
    let artifacts = attestation["artifacts"]
        .as_array()
        .expect("artifacts array");
    assert_eq!(
        artifacts.len(),
        vote_tally::bundle_file_names().len(),
        "expected attestation to include all bundle artifacts"
    );
    for expected in vote_tally::bundle_file_names() {
        let present = artifacts
            .iter()
            .any(|entry| entry["file"] == norito::json!(*expected));
        assert!(present, "missing artifact entry for {expected}");
    }
    let artifact_map = artifacts_to_map(artifacts).expect("artifact map");
    let meta_entry = artifact_map
        .get("dev_vote_membership_meta.json")
        .expect("meta entry present");
    assert!(meta_entry.0 > 0);
    let proof_entry = artifact_map
        .get("dev_vote_membership_proof.norito")
        .expect("proof entry present");
    assert_eq!(proof_entry.0, summary.proof_len as u64);
    let vk_entry = artifact_map
        .get("dev_vote_membership_vk.norito")
        .expect("vk entry present");
    assert_eq!(vk_entry.0, summary.vk_len as u64);
    assert_eq!(summary.backend, "pipa-r/pasta");
    assert_eq!(summary.circuit_id, "pipa-r/pasta/dev-vote-membership-v1");
    assert_eq!(
        summary.commit_hex,
        "20574662a58708e02e0000000000000000000000000000000000000000000000"
    );
    assert_eq!(
        summary.root_hex,
        "b63752ff429362c3a9b3cd5966c23567fdb757ce3b38af724b9303a5ea2f5817"
    );
    assert_eq!(
        summary.public_inputs_hash_hex,
        "fae4cbe786f280b4e2184dbb06305fe46b7aee20464c0be96023ffd8eac064d3"
    );
    let key = iroha_data_model::proof::VerifyingKeyBox::new(
        summary.backend.clone(),
        std::fs::read(temp.path().join("dev_vote_membership_vk.norito")).unwrap(),
    );
    assert_eq!(
        summary.vk_commit_hex,
        hex::encode(iroha_core_zk::hash_vk(&key))
    );
    let mut changed_key = key.clone();
    changed_key.bytes[0] ^= 1;
    assert_ne!(
        summary.vk_commit_hex,
        hex::encode(iroha_core_zk::hash_vk(&changed_key))
    );
    assert!(summary.vk_len > 0);
    assert!(summary.proof_len > 0);
}
#[cfg(feature = "dev-vote-fixture")]
#[test]
fn attestation_verification_rejects_proof_digest_drift() {
    let baseline = TempDir::new().expect("baseline dir");
    let summary = write_bundle(baseline.path()).expect("write bundle");
    let manifest_value =
        vote_tally::attestation_manifest(&summary, baseline.path()).expect("manifest");
    let manifest_path = baseline.path().join("bundle.attestation.json");
    let mut manifest_text = norito::json::to_string_pretty(&manifest_value).unwrap();
    manifest_text.push('\n');
    std::fs::write(&manifest_path, manifest_text).unwrap();
    let mut parsed: Value =
        norito::json::from_str(&std::fs::read_to_string(&manifest_path).unwrap()).unwrap();
    if let Some(object) = parsed.as_object_mut()
        && let Some(Value::Array(artifacts)) = object.get_mut("artifacts")
    {
        for entry in artifacts {
            if let Some(map) = entry.as_object_mut()
                && map.get("file") == Some(&norito::json!("dev_vote_membership_proof.norito"))
            {
                map.insert(
                    "blake2b_256".into(),
                    norito::json!(
                        "deadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeef"
                    ),
                );
            }
        }
    }
    let mut mutated = norito::json::to_string_pretty(&parsed).unwrap();
    mutated.push('\n');
    std::fs::write(&manifest_path, mutated).unwrap();
    let err = handle_attestation_manifest(
        &summary,
        baseline.path(),
        JsonTarget::File(manifest_path.clone()),
        true,
    )
    .expect_err("proof digest drift must be rejected");
    assert!(
        err.to_string().contains("dev_vote_membership_proof.norito"),
        "error must cite proof artefact"
    );
}
#[cfg(feature = "dev-vote-fixture")]
#[test]
fn attestation_verification_rejects_metadata_drift() {
    let baseline = TempDir::new().expect("baseline dir");
    let summary = write_bundle(baseline.path()).expect("write bundle");
    let manifest_value =
        vote_tally::attestation_manifest(&summary, baseline.path()).expect("manifest");
    let manifest_path = baseline.path().join("bundle.attestation.json");
    let mut manifest_text = norito::json::to_string_pretty(&manifest_value).unwrap();
    manifest_text.push('\n');
    std::fs::write(&manifest_path, manifest_text).unwrap();
    // Mutate the meta file digest (deterministic artefact) and ensure verification fails.
    let mut parsed: Value =
        norito::json::from_str(&std::fs::read_to_string(&manifest_path).unwrap()).unwrap();
    if let Some(object) = parsed.as_object_mut()
        && let Some(Value::Array(artifacts)) = object.get_mut("artifacts")
    {
        for entry in artifacts {
            if let Some(map) = entry.as_object_mut()
                && map.get("file") == Some(&norito::json!("dev_vote_membership_meta.json"))
            {
                map.insert(
                    "blake2b_256".into(),
                    norito::json!(
                        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                    ),
                );
            }
        }
    }
    let mut mutated = norito::json::to_string_pretty(&parsed).unwrap();
    mutated.push('\n');
    std::fs::write(&manifest_path, mutated).unwrap();
    let err = handle_attestation_manifest(
        &summary,
        baseline.path(),
        JsonTarget::File(manifest_path.clone()),
        true,
    )
    .expect_err("metadata drift must be rejected");
    assert!(
        err.to_string().contains("dev_vote_membership_meta.json"),
        "error should reference the divergent artefact"
    );
}
#[test]
fn verify_requires_seeded_baseline() {
    let baseline = TempDir::new().expect("baseline dir");
    let err = generate_dev_vote_fixture(baseline.path().to_path_buf(), true, false, None, None)
        .expect_err("verify without seeded fixtures must fail");
    let message = err.to_string();
    assert!(
        message.contains("run `cargo xtask zk-dev-vote-fixture"),
        "error message should suggest seeding baseline, got: {message}"
    );
}

#[cfg(feature = "dev-vote-fixture")]
#[test]
fn development_fixture_metadata_cannot_claim_production_admission() {
    let directory = TempDir::new().unwrap();
    write_bundle(directory.path()).unwrap();
    let path = directory.path().join("dev_vote_membership_meta.json");
    let mut value: Value =
        norito::json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    value
        .as_object_mut()
        .unwrap()
        .insert("production_admissible".into(), Value::from(true));
    std::fs::write(path, norito::json::to_string_pretty(&value).unwrap()).unwrap();
    assert!(
        read_summary(directory.path())
            .unwrap_err()
            .to_string()
            .contains("inadmissible development fixture")
    );
}

#[test]
fn dev_vote_fixture_command_has_no_retired_production_alias() {
    assert!(matches!(
        parse_command(
            ["xtask", "zk-dev-vote-fixture"]
                .into_iter()
                .map(String::from)
        )
        .unwrap(),
        CommandKind::ZkDevVoteFixture { .. }
    ));
    assert!(
        parse_command(
            ["xtask", "zk-vote-tally-bundle"]
                .into_iter()
                .map(String::from)
        )
        .is_err()
    );
}
