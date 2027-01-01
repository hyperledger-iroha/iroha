use super::*;
use iroha::data_model::soracloud::{
    SECRET_ENVELOPE_VERSION_V1, SecretEnvelopeEncryptionV1, SoraInrouGuestIsaV1,
    SoraServiceExecutionPlaneV1,
};
use iroha_crypto::Algorithm;
use iroha_version::codec::EncodeVersioned as _;
use norito::json::Value;
use rand::rand_core::{TryCryptoRng, TryRng};

include!("tests/part_01.rs");
include!("tests/part_02.rs");
include!("tests/part_03.rs");
include!("tests/part_04.rs");
include!("tests/part_05.rs");
include!("tests/part_06.rs");

#[path = "tests/availability.rs"]
mod availability_tests;
#[path = "tests/publisher.rs"]
mod publisher_tests;
#[path = "tests/readiness.rs"]
mod readiness_tests;
#[path = "tests/revision.rs"]
mod revision_tests;
#[cfg(unix)]
#[path = "tests/rolling_preseed.rs"]
mod rolling_preseed_tests;
#[path = "tests/wait.rs"]
mod wait_tests;
use readiness_tests::mock_commit_app_status;

#[test]
fn config_set_token_file_is_exclusive_and_command_local() {
    use clap::{Parser as _, error::ErrorKind};

    #[derive(clap::Parser, Debug)]
    struct ServiceParser {
        #[command(subcommand)]
        command: ServiceCommand,
    }

    let parse = |extra: &[&str]| {
        ServiceParser::try_parse_from(
            [
                "service",
                "config-set",
                "--service-name",
                "example",
                "--config-name",
                "setting",
                "--value-json",
                "true",
            ]
            .into_iter()
            .chain(extra.iter().copied()),
        )
    };
    let parsed = parse(&["--api-token-file", "private/token"]).unwrap();
    assert!(!parsed.command.allows_fallback_config());
    let ServiceCommand::ConfigSet(args) = parsed.command else {
        panic!("expected config-set");
    };
    assert_eq!(
        args.api_token_file.as_deref(),
        Some(Path::new("private/token"))
    );
    assert!(parse(&[]).is_ok());
    assert!(parse(&["--api-token-file"]).is_err());
    assert_eq!(
        parse(&["--api-token-file", "token", "--api-token-file", "other"])
            .unwrap_err()
            .kind(),
        ErrorKind::ArgumentConflict
    );
    assert_eq!(
        ServiceParser::try_parse_from([
            "service",
            "--api-token-file",
            "token",
            "config-set",
            "--config-name",
            "setting",
        ])
        .unwrap_err()
        .kind(),
        ErrorKind::UnknownArgument
    );
}

/// Local accounts can read process arguments, so no command may take the token itself.
#[test]
fn every_network_command_takes_its_token_from_a_file_only() {
    use clap::{CommandFactory as _, ValueHint};

    fn check(command: &clap::Command, path: &str, checked: &mut usize) {
        let option = |name: &str| {
            command
                .get_arguments()
                .find(|argument| argument.get_long() == Some(name))
        };
        assert!(option("api-token").is_none(), "{path}");
        if option("torii-url").is_some() {
            let file = option("api-token-file").unwrap_or_else(|| panic!("{path}"));
            assert_eq!(file.get_value_hint(), ValueHint::AnyPath, "{path}");
            *checked += 1;
        }
        for child in command.get_subcommands() {
            check(child, &format!("{path} {}", child.get_name()), checked);
        }
    }

    let command = crate::Args::command();
    let soracloud = command.find_subcommand("soracloud").unwrap();
    let mut checked = 0;
    check(soracloud, "soracloud", &mut checked);
    assert!(checked >= 40, "only {checked} network commands");
}

#[test]
fn config_set_token_accepts_exactly_visible_ascii_and_one_optional_lf() {
    for byte in 0_u8..=255 {
        let wire = [b'!', byte, b'~'];
        let actual = parse_api_token(&wire);
        if (0x21..=0x7e).contains(&byte) {
            assert_eq!(actual.unwrap().as_bytes(), wire);
        } else {
            assert!(actual.is_err());
        }
    }
    assert_eq!(parse_api_token(b"abc+/-=\n").unwrap(), "abc+/-=");
    for bytes in [
        b"".as_slice(),
        b"\n",
        b" abc",
        b"abc ",
        b"abc\r\n",
        b"abc\n\n",
        b"abc\nmore",
        "aé".as_bytes(),
    ] {
        assert_eq!(
            parse_api_token(bytes).unwrap_err().to_string(),
            "invalid --api-token-file contents"
        );
    }
}

#[test]
fn config_set_token_file_bounds_and_failures_precede_submission() {
    use iroha_fs::{PrivateDirectory, PublishMode};

    let root = tempfile::tempdir().unwrap();
    let dir = PrivateDirectory::open_or_create(root.path().join("private")).unwrap();
    let path = dir.path().join("synthetic-token");
    let post = |_: Option<&str>| -> Result<()> { panic!("unexpected submission") };
    let error = with_api_token(Some(&path), post).unwrap_err();
    assert_eq!(
        format!("{error:#}"),
        "failed to read private --api-token-file"
    );
    dir.write_atomic("synthetic-token", b"fixture+X/9=\n", PublishMode::CreateNew)
        .unwrap();
    with_api_token(Some(&path), |token| {
        assert_eq!(token, Some("fixture+X/9="));
        Ok(())
    })
    .unwrap();
    with_api_token(None, |token| {
        assert_eq!(token, None);
        Ok(())
    })
    .unwrap();
    let mut bytes = vec![b'x'; MAX_API_TOKEN_FILE_BYTES];
    dir.write_atomic("synthetic-token", &bytes, PublishMode::Replace)
        .unwrap();
    with_api_token(Some(&path), |token| {
        assert_eq!(token.unwrap().as_bytes(), bytes);
        Ok(())
    })
    .unwrap();
    bytes.push(b'\n');
    dir.write_atomic("synthetic-token", &bytes, PublishMode::Replace)
        .unwrap();
    assert!(with_api_token(Some(&path), post).is_err());
    dir.write_atomic("synthetic-token", b"bad\r\n", PublishMode::Replace)
        .unwrap();
    let error = with_api_token(Some(&path), post).unwrap_err();
    assert_eq!(format!("{error:#}"), "invalid --api-token-file contents");
}

#[test]
fn api_token_file_is_removed_from_errors_that_echo_it() {
    use iroha_fs::{PrivateDirectory, PublishMode};

    let root = tempfile::tempdir().unwrap();
    let dir = PrivateDirectory::open_or_create(root.path().join("private")).unwrap();
    let path = dir.path().join("synthetic-token");
    let token = r#"quo"te\slash+X/9="#;
    dir.write_atomic("synthetic-token", token.as_bytes(), PublishMode::CreateNew)
        .unwrap();
    let failure = |body: String| {
        with_api_token::<()>(Some(&path), |_| {
            Err(eyre!("inner {body}").wrap_err("Torii refused the request"))
        })
        .unwrap_err()
    };
    let json_echo = json::to_json(&Value::from(token)).unwrap();
    assert!(json_echo.contains(r"\\"));
    for echo in [token.to_owned(), json_echo] {
        let rendered = format!("{:?}", failure(echo));
        assert!(rendered.contains("Torii refused the request"));
        assert!(rendered.contains("[redacted x-api-token]"));
        assert!(!rendered.contains("slash+X/9="), "{rendered}");
    }
    // An unrelated error keeps its structured chain.
    let unrelated = failure("route unavailable".to_owned());
    assert_eq!(unrelated.to_string(), "Torii refused the request");
    assert_eq!(unrelated.chain().count(), 2);
}

#[cfg(unix)]
#[test]
fn config_set_token_file_refuses_shared_permissions_and_links() {
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("token");
    let alias = dir.path().join("alias");
    let post = |_: Option<&str>| -> Result<()> { panic!("unexpected submission") };
    fs::write(&path, b"fixture").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
    assert!(with_api_token(Some(&path), post).is_err());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    with_api_token(Some(&path), |token| {
        assert_eq!(token, Some("fixture"));
        Ok(())
    })
    .unwrap();
    symlink(&path, &alias).unwrap();
    assert!(with_api_token(Some(&alias), post).is_err());
    fs::remove_file(&alias).unwrap();
    fs::hard_link(&path, &alias).unwrap();
    for linked in [&path, &alias] {
        assert!(with_api_token(Some(linked), post).is_err());
    }
}

/// The private file that `--api-token-file` names in a test.
struct TokenFile {
    path: PathBuf,
    _root: tempfile::TempDir,
}

fn token_file(token: &str) -> TokenFile {
    use iroha_fs::{PrivateDirectory, PublishMode};

    let root = tempfile::tempdir().unwrap();
    let private = PrivateDirectory::open_or_create(root.path().join("private")).unwrap();
    private
        .write_atomic("token", token.as_bytes(), PublishMode::CreateNew)
        .unwrap();
    TokenFile {
        path: private.path().join("token"),
        _root: root,
    }
}

fn prepared_inrou_test_transaction(key: &KeyPair) -> SignedTransaction {
    use iroha_data_model::{
        Level,
        isi::Log,
        transaction::{FeePaymentIntent, TransactionBuilder},
    };
    let network = iroha::data_model::NetworkId::from_genesis_hash(
        iroha_crypto::HashOf::from_untyped_unchecked(Hash::prehashed([0x2b; 32])),
    );
    TransactionBuilder::new(
        network,
        AccountId::new(key.public_key().clone()),
        FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, "prepared inrou".to_owned())])
    .try_sign(key.private_key())
    .unwrap()
}

fn prepared_inrou_multisig_authority(key: &KeyPair) -> AccountId {
    AccountId::new_multisig(
        iroha::data_model::account::MultisigPolicy::new(
            1,
            vec![
                iroha::data_model::account::MultisigMember::new(key.public_key().clone(), 1)
                    .unwrap(),
            ],
        )
        .unwrap(),
    )
}

#[test]
fn prepared_inrou_authority_key_comes_from_the_bound_ed25519_witness() {
    let key = KeyPair::from_seed(vec![0x2c; 32], Algorithm::Ed25519);
    let transaction = prepared_inrou_test_transaction(&key);
    let (_, expected) = key.public_key().to_bytes();
    assert_eq!(
        prepared_inrou_authority_ed25519_key(&transaction).unwrap(),
        <[u8; 32]>::try_from(expected).unwrap()
    );
    let secp = KeyPair::from_seed(vec![0x2d; 32], Algorithm::Secp256k1);
    assert_eq!(
        prepared_inrou_authority_ed25519_key(&prepared_inrou_test_transaction(&secp))
            .unwrap_err()
            .to_string(),
        "prepared Inrou authority must use an Ed25519 key"
    );
    // The carried witness binds the original authority only.
    let other = KeyPair::from_seed(vec![0x2b; 32], Algorithm::Ed25519);
    let foreign = transaction
        .clone()
        .with_authority(AccountId::new(other.public_key().clone()));
    assert_eq!(
        prepared_inrou_authority_ed25519_key(&foreign)
            .unwrap_err()
            .to_string(),
        "prepared Inrou authority witness does not bind the authority"
    );
    let multisig = transaction.with_authority(prepared_inrou_multisig_authority(&key));
    assert_eq!(
        prepared_inrou_authority_ed25519_key(&multisig)
            .unwrap_err()
            .to_string(),
        "prepared Inrou authority must be single-signatory"
    );
}

#[test]
fn prepared_inrou_deployment_signer_must_bind_the_transaction_authority() {
    let key = KeyPair::from_seed(vec![0x2e; 32], Algorithm::Ed25519);
    let transaction = prepared_inrou_test_transaction(&key);
    ensure_prepared_inrou_deployment_signer(&transaction, key.public_key()).unwrap();
    let other = KeyPair::from_seed(vec![0x2f; 32], Algorithm::Ed25519);
    assert_eq!(
        ensure_prepared_inrou_deployment_signer(&transaction, other.public_key())
            .unwrap_err()
            .to_string(),
        "prepared Inrou deployment signer differs from the transaction authority"
    );
    let multisig = transaction.with_authority(prepared_inrou_multisig_authority(&key));
    assert_eq!(
        ensure_prepared_inrou_deployment_signer(&multisig, key.public_key())
            .unwrap_err()
            .to_string(),
        "prepared Inrou authority must be single-signatory"
    );
}

#[test]
fn inrou_lease_projection_checks_current_terms_and_replenishment() {
    let (dir, _) = service_fixture("inrou_lease_projection", InitTemplate::HttpService);
    prepare_http_service_bundle(&dir, "upgrade");
    let mut response =
        mock_prior_service_status(&dir, &mock_control_plane_status_payload(&["echo_console"]));
    let bundle = availability_tests::advertise_fixture(
        &dir,
        &soracloud_fixture_key_pair(0x3F),
        &mut response,
    );
    let (_, snapshot) = decode_network_control_plane_snapshot(&response).unwrap();
    let original = &snapshot.services[0];
    lease_projection::check_upgrade(original, &bundle).unwrap();

    let mut changed = bundle.clone();
    changed.service.economics.egress_price_per_mib = "314159".parse().unwrap();
    let error = lease_projection::check_upgrade(original, &changed).unwrap_err();
    assert!(error.to_string().contains("unit prices"), "{error}");
    let mut stale = original.clone();
    let expiry = stale
        .service_lease
        .as_ref()
        .unwrap()
        .authoritative_state
        .lease_expires_height;
    stale.inrou_requirements.as_mut().unwrap().block_height = expiry - 2;
    lease_projection::check_upgrade(&stale, &bundle).expect("one usable block remains");
    for height in [expiry - 1, expiry] {
        stale.inrou_requirements.as_mut().unwrap().block_height = height;
        let error = lease_projection::check_upgrade(&stale, &bundle).unwrap_err();
        assert!(error.to_string().contains("lapsed"), "{error}");
    }
    stale.inrou_requirements.as_mut().unwrap().block_height = u64::MAX;
    let error = lease_projection::check_upgrade(&stale, &bundle).unwrap_err();
    assert!(error.to_string().contains("next block height"), "{error}");

    let mut depleted = original.clone();
    let lease = &mut depleted.service_lease.as_mut().unwrap().authoritative_state;
    lease.status = SoraServiceLeaseStatusV1::Exhausted;
    lease.prepaid_runtime_balance = "0.000000001".parse().unwrap();
    lease_projection::check_upgrade(&depleted, &bundle).expect("cumulative terms restore quota");
    let lease = &mut depleted.service_lease.as_mut().unwrap().authoritative_state;
    lease.settled_egress_bytes = 1 << 80;
    lease.accounted_egress_bytes = 1 << 80;
    let error = lease_projection::check_upgrade(&depleted, &bundle).unwrap_err();
    assert!(error.to_string().contains("active lease"), "{error}");
}
