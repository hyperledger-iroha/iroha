//! Offline preparation tests use synthetic component DATA and establish no release evidence.
use super::*;
use iroha_crypto::{PrivateKey, Signature as EdSignature};
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt as _;

#[test]
fn endpoint_roles_and_json_limits_match_the_native_contract() {
    for origin in [
        "https://localhost:9443",
        "https://[::1]:9443",
        "https://example.test",
    ] {
        assert!(origin_valid(origin));
    }
    for origin in [
        "http://localhost",
        "https://localhost/",
        "https://user@host",
        "https://localhost:0",
        "https://[invalid]",
        "https://host:65536",
    ] {
        assert!(!origin_valid(origin));
    }
    assert!(path_valid("/v1/retail/enrollment/challenge"));
    for path in ["//host/path", "/a/../b", "/a?b", "/a#b", "/a\\b"] {
        assert!(!path_valid(path));
    }
    assert!(roles_valid(&["RETAIL_USER".into()], "RETAIL_USER"));
    assert!(!roles_valid(
        &["RETAIL_USER".into(), "RETAIL_USER".into()],
        "RETAIL_USER"
    ));
    assert!(!roles_valid(&["RETAIL_USER".into()], "ADMIN"));
    let bytes = canonical(&norito::json!({"z":1,"a":2}), 128).unwrap();
    assert_eq!(bytes, b"{\"a\":2,\"z\":1}\n");
    assert!(parse(&bytes, 128, true).is_ok());
    assert!(parse(b"{\"z\":1,\"a\":2}\n", 128, true).is_err());
    assert!(parse(b"{\"a\":1,\"a\":2}", 128, false).is_err());
    assert!(parse(&bytes, 3, false).is_err());
}
#[test]
fn output_is_exclusive_and_selected_originals_are_retained() {
    let temp = tempfile::tempdir().unwrap();
    let parent =
        PrivateDirectory::open_or_create(temp.path().canonicalize().unwrap().join("parent"))
            .unwrap();
    let child = output(parent.path().to_str().unwrap(), "fresh").unwrap();
    assert!(output(parent.path().to_str().unwrap(), "fresh").is_err());
    assert!(output(parent.path().to_str().unwrap(), "../escape").is_err());
    publish(&child, "original", b"exact bytes").unwrap();
    #[cfg(unix)]
    {
        assert_eq!(
            std::fs::metadata(child.path())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        assert_eq!(
            std::fs::metadata(child.path().join("original"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o400
        );
    }
    let mut held = Vec::new();
    let selector = OriginalInput {
        path: child.path().join("original").to_str().unwrap().into(),
        sha256: hex::encode(BlobV1::of(b"exact bytes").sha256),
    };
    assert_eq!(input(&selector, 64, &mut held).unwrap(), b"exact bytes");
    recheck(&held).unwrap();
    std::fs::rename(child.path().join("original"), child.path().join("prior")).unwrap();
    assert!(recheck(&held).is_err());
}
fn test_release(key: &PrivateKey) -> Vec<u8> {
    let network = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
        iroha_crypto::Hash::new(b"component-test-only-genesis-identity"),
    ));
    canonical(&norito::json!({"schema":DOMAIN,"nativeBridgeAbiVersion":29,"runtimeSha256":("11".repeat(32)),
        "signedGenesisSha256":("22".repeat(32)),"genesisBlockHash":(hex::encode(network.as_bytes())),
        "genesisPublicKey":(PublicKey::from_private_key(key).unwrap().to_string()),"chainId":"component-test-only","networkId":(network.to_string()),
        "financialOriginals":{"verifierPack":(blob(b"test-only pack")),"producerInventory":(blob(b"test-only catalog")),
        "producerCatalogDigest":("33".repeat(32)),"transport":(blob(b"test-only transport"))}}),APP_MAX).unwrap()
}
#[test]
fn signature_assembly_checks_real_eddsa_exact_manifest_domain_and_key() {
    let key = PrivateKey::from_bytes(Algorithm::Ed25519, &[37; 32]).unwrap();
    let public = PublicKey::from_private_key(&key).unwrap();
    let (_, bytes) = public.to_bytes();
    let public: [u8; 32] = bytes.try_into().unwrap();
    let manifest = test_release(&key);
    let signature = EdSignature::new(&key, &signing_message(&manifest));
    let result = envelope(&manifest, signature.payload(), public).unwrap();
    let document = parse(&result, 4096, true).unwrap();
    assert_eq!(
        document.get("keyId").unwrap().as_str().unwrap(),
        format!("sha256:{}", hex::encode(BlobV1::of(&public).sha256))
    );
    assert_eq!(
        document.get("signatureBase64").unwrap().as_str().unwrap(),
        STANDARD.encode(signature.payload())
    );
    assert!(envelope(&manifest, &signature.payload()[..63], public).is_err());
    let wrong_domain = EdSignature::new(&key, &manifest);
    assert!(envelope(&manifest, wrong_domain.payload(), public).is_err());
    let mut changed = manifest.clone();
    let at = changed.iter().position(|b| *b == b'1').unwrap();
    changed[at] = b'2';
    assert!(envelope(&changed, signature.payload(), public).is_err());
    let other = PrivateKey::from_bytes(Algorithm::Ed25519, &[38; 32]).unwrap();
    let other = PublicKey::from_private_key(&other).unwrap();
    let (_, bytes) = other.to_bytes();
    assert!(envelope(&manifest, signature.payload(), bytes.try_into().unwrap()).is_err());
}
#[test]
fn typed_templates_bind_app_platform_scheme_and_control_lifetime() {
    let app = KagemushaWalletAppPolicyV1 {
        version: 1,
        scheme_id: [3; 32],
        identity: KagemushaWalletAppIdentityV1::Apple {
            app_id: "TESTONLY.example.wallet".into(),
        },
    };
    let controls = EnrollmentPolicy {
        permitted_controls: 0,
        time_anchor_max_response_ms: 0,
        challenge_lifetime_ms: 60_000,
        attestation_lease_lifetime_ms: 0,
    };
    let platform = KagemushaWalletEnrollmentPlatformV1::Apple {
        attestation_root_sha256: [5; 32],
    };
    let bytes = policy(&app, platform.clone(), &controls).unwrap();
    let decoded =
        KagemushaWalletEnrollmentPolicyTemplateV1::decode_canonical(&bytes, &app.scheme_id)
            .unwrap();
    decoded.validate_for_app(&app).unwrap();
    assert!(KagemushaWalletEnrollmentPolicyTemplateV1::decode_canonical(&bytes, &[4; 32]).is_err());
    let invalid = EnrollmentPolicy {
        attestation_lease_lifetime_ms: 1,
        ..controls
    };
    assert!(policy(&app, platform, &invalid).is_err());
    assert!(
        policy(
            &app,
            KagemushaWalletEnrollmentPlatformV1::Android {
                root_set: vec![],
                patch_floor_yyyymm: 202_610
            },
            &invalid
        )
        .is_err()
    );
}

#[test]
fn assembly_refuses_signed_but_malformed_release_data() {
    let key = PrivateKey::from_bytes(Algorithm::Ed25519, &[37; 32]).unwrap();
    let public = PublicKey::from_private_key(&key).unwrap();
    let (_, bytes) = public.to_bytes();
    let public = bytes.try_into().unwrap();
    let manifest = test_release(&key);
    let value = parse(&manifest, APP_MAX, true).unwrap();
    for name in [
        "nativeBridgeAbiVersion",
        "runtimeSha256",
        "financialOriginals",
    ] {
        let mut changed = value.clone();
        changed.as_object_mut().unwrap().remove(name);
        let changed = canonical(&changed, APP_MAX).unwrap();
        let signature = EdSignature::new(&key, &signing_message(&changed));
        assert!(envelope(&changed, signature.payload(), public).is_err());
    }
    let mut changed = value.clone();
    changed
        .as_object_mut()
        .unwrap()
        .insert("attestationAccepted".into(), Value::Bool(true));
    assert!(release_document(&canonical(&changed, APP_MAX).unwrap()).is_err());
    let mut changed = value;
    changed
        .as_object_mut()
        .unwrap()
        .get_mut("financialOriginals")
        .unwrap()
        .as_object_mut()
        .unwrap()
        .get_mut("transport")
        .unwrap()
        .as_object_mut()
        .unwrap()
        .insert("bytes".into(), Value::from(0u64));
    assert!(release_document(&canonical(&changed, APP_MAX).unwrap()).is_err());
}
#[test]
fn transport_requires_exact_catalog_addresses_and_extents() {
    use iroha_core_zk::kagemusha_wallet_artifacts_v1::producer_inventory::{
        EncodedOriginalV1, OriginalV1, ProducerInventoryV1,
    };
    let a = BlobV1::of(b"test-descriptor");
    let b = BlobV1::of(b"test-verifier");
    let c = BlobV1::of(b"test-prover");
    let inventory = ProducerInventoryV1 {
        version: 1,
        native_profile: [1; 32],
        originals: vec![OriginalV1 {
            descriptor: a,
            verifying_key: b,
            proving_key: c,
        }],
        sigma: [0; 11],
        operations: vec![],
        routes: vec![],
        terminals: vec![],
        omega: 0,
    };
    let mut rows = vec![a, b, c]
        .into_iter()
        .map(|original| EncodedOriginalV1 {
            original,
            stored: BlobV1::of(b"synthetic stored bytes"),
        })
        .collect::<Vec<_>>();
    rows.sort_by_key(|r| r.original.sha256);
    let transport = EncodedTransportV1::new(rows.clone()).unwrap();
    transport_closure(&inventory, &transport).unwrap();
    let mut missing = rows.clone();
    missing.pop();
    assert!(transport_closure(&inventory, &EncodedTransportV1::new(missing).unwrap()).is_err());
    let mut extent = rows;
    extent[0].original.bytes += 1;
    assert!(transport_closure(&inventory, &EncodedTransportV1::new(extent).unwrap()).is_err());
    let mut conflict = inventory.clone();
    let mut other = conflict.originals[0];
    other.descriptor.bytes += 1;
    conflict.originals.push(other);
    assert!(transport_closure(&conflict, &transport).is_err());
}
#[test]
fn external_signature_finish_command_publishes_exact_checked_envelope() {
    let temp = tempfile::tempdir().unwrap();
    let root = PrivateDirectory::open_or_create(temp.path().canonicalize().unwrap().join("public"))
        .unwrap();
    let key = PrivateKey::from_bytes(Algorithm::Ed25519, &[37; 32]).unwrap();
    let public = PublicKey::from_private_key(&key).unwrap();
    let (_, public) = public.to_bytes();
    let manifest = test_release(&key);
    let signature = EdSignature::new(&key, &signing_message(&manifest));
    publish(&root, "release.json", &manifest).unwrap();
    publish(&root, "signature.raw", signature.payload()).unwrap();
    let request=canonical(&norito::json!({"schema":"iroha.kagemusha.wallet-application-signature-assembly.v1",
        "manifest":{"path":(root.path().join("release.json").to_str().unwrap()),"sha256":(hex::encode(BlobV1::of(&manifest).sha256))},
        "signature":{"path":(root.path().join("signature.raw").to_str().unwrap()),"sha256":(hex::encode(BlobV1::of(signature.payload()).sha256))},
        "independent_release_public_key_hex":(hex::encode(public)),"output_parent":(root.path().to_str().unwrap()),"output_name":"signature"}),REQUEST_MAX).unwrap();
    publish(&root, "request.json", &request).unwrap();
    let path = root.path().join("request.json");
    finish(path.to_str().unwrap()).unwrap();
    assert!(finish(path.to_str().unwrap()).is_err());
    let actual = std::fs::read(
        root.path()
            .join("signature/application-release-signature.json"),
    )
    .unwrap();
    assert_eq!(
        actual,
        envelope(&manifest, signature.payload(), public.try_into().unwrap()).unwrap()
    );
    assert!(actual.len() < ENVELOPE_MAX);
}

#[test]
fn session_rows_name_one_issuer_for_all_or_a_distinct_issuer_each() {
    use p256::ecdsa::SigningKey;
    const APPLE: &str = "AB12CD34EF.example.wallet";
    let temp = tempfile::tempdir().unwrap();
    let root = PrivateDirectory::open_or_create(temp.path().canonicalize().unwrap().join("public"))
        .unwrap();
    let key = |seed: u8| SigningKey::from_bytes((&[seed; 32]).into()).unwrap();
    let public = |key: &SigningKey| {
        let point = key.verifying_key().to_sec1_point(false);
        KagemushaDevicePublicKeyV1::from_sec1_bytes(point.as_bytes()).unwrap()
    };
    let scheme = KagemushaWalletSchemeV1 {
        version: 1,
        network_id: [1; 32],
        scheme_root_key: public(&key(7)),
        relation_id: [2; 32],
        provider_contract: kagemusha_wallet_provider_contract_v1(),
    };
    let original = |name: &str, bytes: &[u8]| {
        publish(&root, name, bytes).unwrap();
        norito::json!({"path":(root.path().join(name).to_str().unwrap()),"sha256":(hex::encode(BlobV1::of(bytes).sha256))})
    };
    let release = original("release", b"component release");
    let issuer = |name: &str, seed: u8, role: KagemushaWalletSignerRoleV1| {
        let certificate = certificate(&scheme, &key(7), public(&key(seed)), role).unwrap();
        original(name, &certificate.to_canonical_bytes().unwrap())
    };
    let role = KagemushaWalletSignerRoleV1::Enrollment;
    let (first, second) = (issuer("first", 8, role), issuer("second", 9, role));
    let artifact = issuer("artifact", 10, KagemushaWalletSignerRoleV1::Artifact);
    let (_, session_key) = {
        let private = PrivateKey::from_bytes(Algorithm::Ed25519, &[41; 32]).unwrap();
        let key = PublicKey::from_private_key(&private).unwrap();
        let (algorithm, bytes) = key.to_bytes();
        (algorithm, hex::encode(bytes))
    };
    // Requests are read as operators write them, so an omitted field stays omitted.
    let session = |bank: &str, extra: &[(&str, Value)]| -> Authority {
        let mut row = norito::json!({"issuer":(format!("{bank}-core")),"audience":(format!("{bank}.example")),
            "request_origin":(format!("https://{bank}.example")),"verification_key_ed25519_hex":(session_key),
            "release_original":(release.clone()),"enrollment_challenge_path":"/v1/enrollment/challenge",
            "roles":["RETAIL_USER"],"required_role":"RETAIL_USER"});
        for (name, value) in extra {
            row.as_object_mut()
                .unwrap()
                .insert((*name).into(), value.clone());
        }
        json::from_slice(&canonical(&row, REQUEST_MAX).unwrap()).unwrap()
    };
    let rows = |sessions: &[Authority], shares_issuer: bool| {
        session_rows(
            sessions,
            &scheme,
            shares_issuer,
            "example.wallet",
            APPLE,
            &mut Vec::new(),
        )
    };
    let own = "enrollment_certificate";
    let named = |bank: &str, certificate: &Value| session(bank, &[(own, certificate.clone())]);

    let shared = rows(&[session("one", &[]), session("two", &[])], true).unwrap();
    for row in &shared {
        assert!(row.get("enrollmentCertificateOriginalBase64").is_none());
        assert_eq!(row.get("appleClientApp").unwrap().as_str(), Some(APPLE));
    }
    let each = rows(&[named("one", &first), named("two", &second)], false).unwrap();
    for (row, name) in each.iter().zip(["first", "second"]) {
        let encoded = row.get("enrollmentCertificateOriginalBase64").unwrap();
        assert_eq!(
            STANDARD.decode(encoded.as_str().unwrap()).unwrap(),
            std::fs::read(root.path().join(name)).unwrap()
        );
    }
    for (sessions, shares_issuer) in [
        (vec![named("one", &first), session("two", &[])], false),
        (vec![named("one", &first), session("two", &[])], true),
        (vec![session("one", &[])], false),
        (vec![named("one", &first)], true),
        (vec![named("one", &first), named("two", &first)], false),
        (vec![named("one", &artifact)], false),
        (vec![named("one", &first), named("one", &second)], false),
    ] {
        assert!(rows(&sessions, shares_issuer).is_err());
    }

    for (name, accepted) in [
        (APPLE, true),
        ("example.wallet", true),
        ("ZZ12CD34EF.example.wallet", false),
        ("wallet", false),
    ] {
        let row = session("one", &[("apple_client_app", Value::from(name))]);
        let row = rows(&[row], true);
        assert_eq!(row.is_ok(), accepted, "{name}");
        if let Ok(row) = row {
            assert_eq!(row[0].get("appleClientApp").unwrap().as_str(), Some(name));
        }
    }
}
