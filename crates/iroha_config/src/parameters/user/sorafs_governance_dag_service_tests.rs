use iroha_config_base::toml::TomlSource;

use super::*;

const VALID_PUBLISHER_PUBLIC_KEY_HEX: &str =
    "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";
const ALTERNATE_PUBLISHER_PUBLIC_KEY_HEX: &str =
    "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c";

#[test]
fn enabled_service_rejects_missing_endpoints_keys_and_source() {
    let root = SorafsGovernanceDagServiceRoot {
        sorafs: SorafsGovernanceDagServiceRootSorafs {
            storage: SorafsGovernanceDagServiceRootStorage {
                governance_dag_dir: None,
                governance_dag_service: SorafsGovernanceDagService {
                    enabled: true,
                    ..SorafsGovernanceDagService::default()
                },
                ..SorafsGovernanceDagServiceRootStorage::default()
            },
        },
    };

    assert!(root.parse().is_err());
}

#[test]
fn service_rejects_zero_bounds_bad_timeout_order_and_unknown_mode() {
    let mut service = SorafsGovernanceDagService::default();
    service.poll_interval_secs = 0;
    service.connect_timeout_ms = 10;
    service.request_timeout_ms = 9;
    service.max_response_bytes = Bytes(0);
    service.mirror_max_entries = 0;
    service.head_mode = "unversioned".to_owned();
    service.listen_addr = "localhost:9094".to_owned();
    let mut emitter = Emitter::new();

    let _ = service.parse(false, &mut emitter);

    assert!(emitter.into_result().is_err());
}

#[test]
fn service_request_bound_covers_the_canonical_governance_block_ceiling() {
    let minimum = defaults::sorafs::storage::governance_dag_service::MAX_REQUEST_BYTES.0;
    let mut exact = valid_governance_dag_service();
    exact.max_request_bytes = Bytes(minimum);
    let mut exact_emitter = Emitter::new();
    let _ = exact.parse(false, &mut exact_emitter);
    exact_emitter
        .into_result()
        .expect("the exact canonical block request ceiling must parse");

    let mut undersized = valid_governance_dag_service();
    undersized.max_request_bytes = Bytes(minimum - 1);
    let mut undersized_emitter = Emitter::new();
    let _ = undersized.parse(false, &mut undersized_emitter);
    let diagnostic = format!(
        "{:?}",
        undersized_emitter
            .into_result()
            .expect_err("one byte below the canonical block ceiling must fail")
    );
    assert!(diagnostic.contains("canonical Governance DAG block ceiling"));
}

#[test]
fn governance_runtime_bindings_reject_test_marked_handles() {
    for marker in [
        "null",
        "mock",
        "test",
        "dev",
        "fake",
        "dummy",
        "placeholder",
    ] {
        let mut service = valid_governance_dag_service();
        service.ipfs_authenticator_handle = Some(format!("vault:governance:{marker}:ipfs"));
        let mut emitter = Emitter::new();
        let _ = service.parse(false, &mut emitter);
        let diagnostic = format!(
            "{:?}",
            emitter
                .into_result()
                .expect_err("test-marked service handle must fail")
        );
        assert!(diagnostic.contains("must be a production runtime handle"));
        assert!(!diagnostic.contains(&format!("vault:governance:{marker}:ipfs")));

        let mut root = valid_dedicated_view_root();
        root.sorafs.storage.governance_dag_signer_handle =
            Some(format!("pkcs11:governance:{marker}:signer"));
        let diagnostic = format!(
            "{:?}",
            root.parse()
                .expect_err("test-marked producer handle must fail")
        );
        assert!(diagnostic.contains("must be a production runtime handle"));
        assert!(!diagnostic.contains(&format!("pkcs11:governance:{marker}:signer")));
    }
}

fn valid_governance_dag_service() -> SorafsGovernanceDagService {
    SorafsGovernanceDagService {
        enabled: true,
        ipfs_api_url: Some("https://ipfs-api.example".to_owned()),
        signed_head_url: Some("https://governance-head.example/v1/head".to_owned()),
        ipfs_authenticator_handle: Some("vault:governance/ipfs".to_owned()),
        ipfs_authenticator_revision: Some(11),
        ipfs_authenticator_policy_digest_hex: Some("81".repeat(32)),
        ipfs_request_auth_public_key_hex: Some(VALID_PUBLISHER_PUBLIC_KEY_HEX.to_owned()),
        head_authenticator_handle: Some("vault:governance/head".to_owned()),
        head_authenticator_revision: Some(12),
        head_authenticator_policy_digest_hex: Some("83".repeat(32)),
        head_request_auth_public_key_hex: Some(ALTERNATE_PUBLISHER_PUBLIC_KEY_HEX.to_owned()),
        checkpoint_store_handle: Some("kms:governance/checkpoint".to_owned()),
        checkpoint_store_revision: Some(13),
        checkpoint_store_policy_digest_hex: Some("82".repeat(32)),
        publisher_public_key_hex: Some(VALID_PUBLISHER_PUBLIC_KEY_HEX.to_owned()),
        ..SorafsGovernanceDagService::default()
    }
}

fn valid_dedicated_view_root() -> SorafsGovernanceDagServiceRoot {
    let service = valid_governance_dag_service();
    SorafsGovernanceDagServiceRoot {
        sorafs: SorafsGovernanceDagServiceRootSorafs {
            storage: SorafsGovernanceDagServiceRootStorage {
                governance_dag_dir: Some(PathBuf::from("/var/lib/iroha/sorafs/governance")),
                governance_dag_publisher_peer_id: Some("sorafs-governance-primary".to_owned()),
                governance_dag_signer_handle: Some("pkcs11:governance/producer".to_owned()),
                governance_dag_signer_revision: Some(17),
                governance_dag_signer_policy_digest_hex: Some("84".repeat(32)),
                governance_dag_publisher_public_key_hex: Some(
                    VALID_PUBLISHER_PUBLIC_KEY_HEX.to_owned(),
                ),
                governance_dag_service: service,
            },
        },
    }
}

fn valid_dedicated_view_toml(storage_extra: &str, service_extra: &str) -> toml::Table {
    toml::from_str(&format!(
            r#"
private_key = "this-is-not-a-node-key-and-must-not-be-read"

[sorafs.storage]
governance_dag_dir = "/var/lib/iroha/sorafs/governance"
governance_dag_publisher_peer_id = "sorafs-governance-primary"
governance_dag_signer_handle = "pkcs11:governance/producer"
governance_dag_signer_revision = 17
governance_dag_signer_policy_digest_hex = "8484848484848484848484848484848484848484848484848484848484848484"
governance_dag_publisher_public_key_hex = "{VALID_PUBLISHER_PUBLIC_KEY_HEX}"
{storage_extra}

[sorafs.storage.governance_dag_service]
enabled = true
ipfs_api_url = "https://ipfs-api.example"
signed_head_url = "https://governance-head.example/v1/head"
ipfs_authenticator_handle = "vault:governance/ipfs"
ipfs_authenticator_revision = 11
ipfs_authenticator_policy_digest_hex = "8181818181818181818181818181818181818181818181818181818181818181"
ipfs_request_auth_public_key_hex = "{VALID_PUBLISHER_PUBLIC_KEY_HEX}"
head_authenticator_handle = "vault:governance/head"
head_authenticator_revision = 12
head_authenticator_policy_digest_hex = "8383838383838383838383838383838383838383838383838383838383838383"
head_request_auth_public_key_hex = "{ALTERNATE_PUBLISHER_PUBLIC_KEY_HEX}"
checkpoint_store_handle = "kms:governance/checkpoint"
checkpoint_store_revision = 13
checkpoint_store_policy_digest_hex = "8282828282828282828282828282828282828282828282828282828282828282"
publisher_public_key_hex = "{VALID_PUBLISHER_PUBLIC_KEY_HEX}"
allow_private_ipfs_endpoint = true
allow_private_head_endpoint = false
{service_extra}
"#
        ))
        .expect("parse valid dedicated Governance DAG service TOML")
}

#[test]
fn governance_runtime_bindings_require_complete_canonical_exact_qualifications() {
    let mut valid_emitter = Emitter::new();
    let _ = valid_governance_dag_service().parse(false, &mut valid_emitter);
    valid_emitter
        .into_result()
        .expect("complete exact provider qualifications must parse");

    let mut cases = Vec::new();
    let mut missing_digest = valid_governance_dag_service();
    missing_digest.ipfs_authenticator_policy_digest_hex = None;
    cases.push(missing_digest);

    let mut missing_request_auth_key = valid_governance_dag_service();
    missing_request_auth_key.ipfs_request_auth_public_key_hex = None;
    cases.push(missing_request_auth_key);

    let mut zero_revision = valid_governance_dag_service();
    zero_revision.checkpoint_store_revision = Some(0);
    cases.push(zero_revision);

    let mut uppercase_digest = valid_governance_dag_service();
    uppercase_digest.head_authenticator_policy_digest_hex = Some("AB".repeat(32));
    cases.push(uppercase_digest);

    let mut uppercase_request_auth_key = valid_governance_dag_service();
    uppercase_request_auth_key.head_request_auth_public_key_hex =
        Some(ALTERNATE_PUBLISHER_PUBLIC_KEY_HEX.to_ascii_uppercase());
    cases.push(uppercase_request_auth_key);

    let mut weak_request_auth_key = valid_governance_dag_service();
    weak_request_auth_key.ipfs_request_auth_public_key_hex = Some("ff".repeat(32));
    cases.push(weak_request_auth_key);

    let mut test_marked_checkpoint = valid_governance_dag_service();
    test_marked_checkpoint.checkpoint_store_handle =
        Some("kms:governance:test:checkpoint".to_owned());
    cases.push(test_marked_checkpoint);

    let mut zero_checkpoint_digest = valid_governance_dag_service();
    zero_checkpoint_digest.checkpoint_store_policy_digest_hex = Some("00".repeat(32));
    cases.push(zero_checkpoint_digest);

    let mut disabled_with_binding = valid_governance_dag_service();
    disabled_with_binding.enabled = false;
    cases.push(disabled_with_binding);

    for service in cases {
        let mut emitter = Emitter::new();
        let _ = service.parse(false, &mut emitter);
        assert!(
            emitter.into_result().is_err(),
            "partial, zero, non-canonical, or disabled provider binding must fail closed"
        );
    }
}

#[test]
fn request_auth_replay_windows_are_strictly_bounded() {
    let mut cases = Vec::new();

    let mut zero_lifetime = valid_governance_dag_service();
    zero_lifetime.request_auth_max_envelope_lifetime_secs = 0;
    cases.push(zero_lifetime);

    let mut excessive_lifetime = valid_governance_dag_service();
    excessive_lifetime.request_auth_max_envelope_lifetime_secs =
            defaults::sorafs::storage::governance_dag_service::
                REQUEST_AUTH_MAX_ENVELOPE_LIFETIME_LIMIT_SECS
                + 1;
    cases.push(excessive_lifetime);

    let mut excessive_skew = valid_governance_dag_service();
    excessive_skew.request_auth_max_future_skew_secs =
        defaults::sorafs::storage::governance_dag_service::REQUEST_AUTH_MAX_FUTURE_SKEW_LIMIT_SECS
            + 1;
    cases.push(excessive_skew);

    let mut whole_lifetime_skew = valid_governance_dag_service();
    whole_lifetime_skew.request_auth_max_envelope_lifetime_secs = 30;
    whole_lifetime_skew.request_auth_max_future_skew_secs = 30;
    cases.push(whole_lifetime_skew);

    for service in cases {
        let mut emitter = Emitter::new();
        let _ = service.parse(false, &mut emitter);
        assert!(
            emitter.into_result().is_err(),
            "out-of-range or whole-lifetime future skew must fail closed"
        );
    }
}

#[test]
fn ipns_mode_rejects_every_signed_head_authenticator_field() {
    let mut service = valid_governance_dag_service();
    service.head_mode = "ipns".to_owned();
    service.signed_head_url = None;
    service.ipns_name = Some("k51qzi5uqu5dl-governance".to_owned());
    service.ipns_key_name = Some("governance-publisher".to_owned());
    service.head_authenticator_handle = None;
    service.head_authenticator_revision = None;
    service.head_authenticator_policy_digest_hex = None;
    service.head_request_auth_public_key_hex = None;
    let mut valid_emitter = Emitter::new();
    let _ = service.clone().parse(false, &mut valid_emitter);
    valid_emitter
        .into_result()
        .expect("IPNS mode without a signed-head authenticator must parse");

    service.signed_head_url = Some("https://governance-head.example/v1/head".to_owned());
    let mut endpoint_emitter = Emitter::new();
    let _ = service.clone().parse(false, &mut endpoint_emitter);
    drop(
        endpoint_emitter
            .into_result()
            .expect_err("a signed-head endpoint must fail in IPNS mode"),
    );

    service.signed_head_url = None;
    service.head_request_auth_public_key_hex = Some(ALTERNATE_PUBLISHER_PUBLIC_KEY_HEX.to_owned());
    let mut invalid_emitter = Emitter::new();
    let _ = service.parse(false, &mut invalid_emitter);
    drop(
        invalid_emitter
            .into_result()
            .expect_err("even a lone signed-head verifier key must fail in IPNS mode"),
    );
}

#[test]
fn signed_http_mode_rejects_every_ipns_selector() {
    let selectors: [fn(&mut SorafsGovernanceDagService); 2] = [
        |service: &mut SorafsGovernanceDagService| {
            service.ipns_name = Some("k51qzi5uqu5dl-governance".to_owned());
        },
        |service: &mut SorafsGovernanceDagService| {
            service.ipns_key_name = Some("governance-publisher".to_owned());
        },
    ];
    for set_selector in selectors {
        let mut service = valid_governance_dag_service();
        set_selector(&mut service);
        let mut emitter = Emitter::new();
        let _ = service.parse(false, &mut emitter);
        drop(
            emitter
                .into_result()
                .expect_err("IPNS selectors must fail in signed_http mode"),
        );
    }
}

#[test]
fn dedicated_view_rejects_incomplete_invalid_or_substituted_producer_binding() {
    let mut cases = Vec::new();

    let mut missing_revision = valid_dedicated_view_root();
    missing_revision
        .sorafs
        .storage
        .governance_dag_signer_revision = None;
    cases.push(missing_revision);

    let mut zero_revision = valid_dedicated_view_root();
    zero_revision.sorafs.storage.governance_dag_signer_revision = Some(0);
    cases.push(zero_revision);

    let mut zero_digest = valid_dedicated_view_root();
    zero_digest
        .sorafs
        .storage
        .governance_dag_signer_policy_digest_hex = Some("00".repeat(32));
    cases.push(zero_digest);

    let mut test_marked_handle = valid_dedicated_view_root();
    test_marked_handle
        .sorafs
        .storage
        .governance_dag_signer_handle = Some("pkcs11:governance/test/producer".to_owned());
    cases.push(test_marked_handle);

    let mut whitespace_peer = valid_dedicated_view_root();
    whitespace_peer
        .sorafs
        .storage
        .governance_dag_publisher_peer_id = Some("governance peer".to_owned());
    cases.push(whitespace_peer);

    let mut substituted_service_key = valid_dedicated_view_root();
    substituted_service_key
        .sorafs
        .storage
        .governance_dag_service
        .publisher_public_key_hex = Some(ALTERNATE_PUBLISHER_PUBLIC_KEY_HEX.to_owned());
    cases.push(substituted_service_key);

    let mut binding_without_source = valid_dedicated_view_root();
    binding_without_source.sorafs.storage.governance_dag_dir = None;
    cases.push(binding_without_source);

    for root in cases {
        assert!(
            root.parse().is_err(),
            "incomplete, invalid, dormant, or substituted producer binding must fail closed"
        );
    }
}

#[test]
fn dedicated_view_rejects_invalid_or_weak_ed25519_producer_keys() {
    for public_key_hex in ["ff".repeat(32), format!("01{}", "00".repeat(31))] {
        let mut root = valid_dedicated_view_root();
        root.sorafs.storage.governance_dag_publisher_public_key_hex = Some(public_key_hex.clone());
        root.sorafs
            .storage
            .governance_dag_service
            .publisher_public_key_hex = Some(public_key_hex);

        let diagnostic = format!(
            "{:?}",
            root.parse()
                .expect_err("invalid or weak Ed25519 producer key must fail")
        );
        assert!(
            diagnostic.contains("canonical lowercase strong Ed25519 public key"),
            "{diagnostic}"
        );
    }
}

#[test]
fn disabled_service_rejects_substituted_dormant_publisher_key() {
    let mut root = valid_dedicated_view_root();
    let service = &mut root.sorafs.storage.governance_dag_service;
    service.enabled = false;
    service.ipfs_api_url = None;
    service.signed_head_url = None;
    service.ipfs_authenticator_handle = None;
    service.ipfs_authenticator_revision = None;
    service.ipfs_authenticator_policy_digest_hex = None;
    service.ipfs_request_auth_public_key_hex = None;
    service.head_authenticator_handle = None;
    service.head_authenticator_revision = None;
    service.head_authenticator_policy_digest_hex = None;
    service.head_request_auth_public_key_hex = None;
    service.publisher_public_key_hex = Some(ALTERNATE_PUBLISHER_PUBLIC_KEY_HEX.to_owned());

    let diagnostic = format!(
        "{:?}",
        root.parse()
            .expect_err("substituted dormant service key must fail")
    );
    assert!(diagnostic.contains(
        "governance_dag_service.publisher_public_key_hex must exactly match \
             governance_dag_publisher_public_key_hex"
    ));
}

#[test]
fn embedded_public_service_rejects_substituted_producer_key() {
    let root = valid_dedicated_view_root();
    let dedicated = root.sorafs.storage;
    let mut storage = SorafsStorage::default();
    storage.enabled = true;
    storage.governance_dag_dir = dedicated.governance_dag_dir;
    storage.governance_dag_publisher_peer_id = dedicated.governance_dag_publisher_peer_id;
    storage.governance_dag_signer_handle = dedicated.governance_dag_signer_handle;
    storage.governance_dag_signer_revision = dedicated.governance_dag_signer_revision;
    storage.governance_dag_signer_policy_digest_hex =
        dedicated.governance_dag_signer_policy_digest_hex;
    storage.governance_dag_publisher_public_key_hex =
        dedicated.governance_dag_publisher_public_key_hex;
    storage.governance_dag_service = dedicated.governance_dag_service;
    storage.governance_dag_service.publisher_public_key_hex =
        Some(ALTERNATE_PUBLISHER_PUBLIC_KEY_HEX.to_owned());
    let mut emitter = Emitter::new();

    let _ = storage.parse(false, &mut emitter);

    let diagnostic = format!(
        "{:?}",
        emitter
            .into_result()
            .expect_err("substituted producer key must fail")
    );
    assert!(diagnostic.contains(
        "governance_dag_service.publisher_public_key_hex must exactly match \
             governance_dag_publisher_public_key_hex"
    ));
}

#[test]
fn dedicated_view_reads_only_service_fields_without_node_identity() {
    let table = valid_dedicated_view_toml("", "");

    let view = actual::SorafsGovernanceDagServiceView::from_toml_source(TomlSource::inline(table))
        .expect("read and validate dedicated view");

    assert!(view.service.enabled);
    assert_eq!(
        view.source_dir.as_deref(),
        Some(Path::new("/var/lib/iroha/sorafs/governance"))
    );
    assert_eq!(
        view.producer_publisher_peer_id.as_deref(),
        Some("sorafs-governance-primary")
    );
    assert_eq!(
        view.producer_signer_handle.as_deref(),
        Some("pkcs11:governance/producer")
    );
    assert_eq!(view.producer_signer_revision, Some(17));
    assert_eq!(view.producer_signer_policy_digest, Some([0x84; 32]));
    assert_eq!(
        view.producer_publisher_public_key_hex.as_deref(),
        Some(VALID_PUBLISHER_PUBLIC_KEY_HEX)
    );
    assert_eq!(view.service.head_mode, "signed_http");
    assert_eq!(
        view.service.checkpoint_store_handle.as_deref(),
        Some("kms:governance/checkpoint")
    );
    assert_eq!(view.service.ipfs_authenticator_revision, Some(11));
    assert_eq!(
        view.service.ipfs_request_auth_public_key,
        Some(
            hex::decode(VALID_PUBLISHER_PUBLIC_KEY_HEX)
                .expect("valid IPFS request-auth key")
                .try_into()
                .expect("32-byte IPFS request-auth key")
        )
    );
    assert_eq!(
        view.service.head_authenticator_policy_digest,
        Some([0x83; 32])
    );
    assert_eq!(
        view.service.head_request_auth_public_key,
        Some(
            hex::decode(ALTERNATE_PUBLISHER_PUBLIC_KEY_HEX)
                .expect("valid head request-auth key")
                .try_into()
                .expect("32-byte head request-auth key")
        )
    );
    assert_eq!(
        view.service.request_auth_max_envelope_lifetime_secs,
        defaults::sorafs::storage::governance_dag_service::REQUEST_AUTH_MAX_ENVELOPE_LIFETIME_SECS
    );
    assert_eq!(
        view.service.request_auth_max_future_skew_secs,
        defaults::sorafs::storage::governance_dag_service::REQUEST_AUTH_MAX_FUTURE_SKEW_SECS
    );
    assert_eq!(view.service.checkpoint_store_revision, Some(13));
    assert!(view.service.allow_private_ipfs_endpoint);
    assert!(!view.service.allow_private_head_endpoint);
}

#[test]
fn dedicated_view_rejects_removed_file_secret_paths() {
    for field in [
        "ipfs_bearer_token_path",
        "head_bearer_token_path",
        "checkpoint_key_path",
    ] {
        let table = valid_dedicated_view_toml("", &format!("{field} = \"/run/secrets/legacy\""));
        let diagnostic = format!(
            "{:?}",
            actual::SorafsGovernanceDagServiceView::from_toml_source(TomlSource::inline(table))
                .expect_err("retired service secret path must fail")
        );
        assert!(diagnostic.contains(field));
        assert!(diagnostic.contains("forbidden in V1"));
    }

    let table = valid_dedicated_view_toml(
        "governance_dag_signing_key_path = \"/run/secrets/legacy\"",
        "",
    );
    let diagnostic = format!(
        "{:?}",
        actual::SorafsGovernanceDagServiceView::from_toml_source(TomlSource::inline(table))
            .expect_err("retired signer key path must fail")
    );
    assert!(diagnostic.contains("governance_dag_signing_key_path is forbidden in V1"));
}

#[test]
fn dedicated_view_rejects_unknown_service_fields() {
    let table = valid_dedicated_view_toml("", "unknown_service_field = true");
    let diagnostic = format!(
        "{:?}",
        actual::SorafsGovernanceDagServiceView::from_toml_source(TomlSource::inline(table))
            .expect_err("unknown service field must fail")
    );

    assert!(diagnostic.contains("unknown_service_field"), "{diagnostic}");
}

#[test]
fn dedicated_view_rejects_unknown_governance_storage_fields() {
    for (field, assignment) in [
        (
            "governance_dag_signer_revison",
            "governance_dag_signer_revison = 17",
        ),
        (
            "governance_dag_signer_token",
            "governance_dag_signer_token = \"secret\"",
        ),
        (
            "governance_dag_publisher_key",
            "governance_dag_publisher_key = \"alias\"",
        ),
    ] {
        let table = valid_dedicated_view_toml(assignment, "");
        let diagnostic = format!(
            "{:?}",
            actual::SorafsGovernanceDagServiceView::from_toml_source(TomlSource::inline(table))
                .expect_err("unknown Governance DAG storage field must fail")
        );
        assert!(diagnostic.contains(field), "{diagnostic}");
        assert!(
            diagnostic.contains("is not a supported Governance DAG V1 field"),
            "{diagnostic}"
        );
        assert!(
            !diagnostic.contains("\"secret\""),
            "unknown credential values must remain redacted"
        );
    }
}

#[test]
fn dedicated_view_rejects_unresolved_extends() {
    let mut table = valid_dedicated_view_toml("", "");
    table.insert(
        "extends".to_owned(),
        toml::Value::String("base-validator.toml".to_owned()),
    );
    let diagnostic = format!(
        "{:?}",
        actual::SorafsGovernanceDagServiceView::from_toml_source(TomlSource::inline(table))
            .expect_err("standalone unresolved extends must fail")
    );

    assert!(diagnostic.contains("requires a self-contained TOML file"));
    assert!(diagnostic.contains("`extends` is not supported"));
}
