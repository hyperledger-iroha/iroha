//! Genuine metadata signature/genesis tests; fixture relation bytes grant no source graph.

use super::*;
use iroha_crypto::KeyPair;
use iroha_data_model::{
    asset::AssetDefinitionId, nexus::AxtAssetIncarnationV1,
    parameter::system::SumeragiConsensusMode,
    sumeragi_finality::test_fixtures::NativeFinalityFixture,
};
use p256::ecdsa::{Signature as G1Signature, SigningKey, signature::Signer as _};

fn canonical(value: &Value) -> Vec<u8> {
    let mut bytes = norito::json::to_json_bounded(value, APP_MANIFEST_MAX - 1)
        .unwrap()
        .into_bytes();
    bytes.push(b'\n');
    bytes
}
fn object_mut(value: &mut Value) -> &mut Map {
    let Value::Object(map) = value else {
        panic!("fixture object")
    };
    map
}
fn mutate(value: &mut Value, key: &str, replacement: Value) {
    object_mut(value).insert(key.into(), replacement);
}
fn issuer(key: &KeyPair) -> ApplicationReleaseV1 {
    ApplicationReleaseV1 {
        issuer: key.public_key().clone(),
    }
}
fn sign(key: &KeyPair, app: &[u8]) -> Vec<u8> {
    let domain = "iroha.kagemusha.wallet-application-release.v1";
    let mut msg = domain.as_bytes().to_vec();
    msg.push(0);
    msg.extend_from_slice(app);
    let signature = Signature::try_new(key.private_key(), &msg).unwrap();
    let (_, key) = key.public_key().to_bytes();
    canonical(
        &norito::json!({"schema":("iroha.kagemusha.wallet-application-release-signature.v1"),"algorithm":("ed25519"),"domain":(domain),"keyId":(format!("sha256:{}",hex::encode(BlobV1::of(key).sha256))),"manifestSha256":(hex::encode(BlobV1::of(app).sha256)),"signatureBase64":(STANDARD.encode(signature.payload()))}),
    )
}
#[test]
fn only_the_independently_selected_trust_key_accepts_exact_signed_app_bytes() {
    let key = KeyPair::from_seed(vec![11; 32], Algorithm::Ed25519);
    let other = KeyPair::from_seed(vec![12; 32], Algorithm::Ed25519);
    let trust = issuer(&key);
    let app = BaseFixture::new().originals().0;
    let envelope = sign(&key, &app);
    signed_app(&trust, &app, &envelope).unwrap();
    assert!(signed_app(&issuer(&other), &app, &envelope).is_err());
    let foreign = sign(&other, &app);
    assert!(signed_app(&trust, &app, &foreign).is_err());
    // Keep all metadata, including the expected key ID, valid. Only the signature differs.
    let mut substituted = json(&envelope, ENVELOPE_MAX, true).unwrap();
    let foreign = json(&foreign, ENVELOPE_MAX, true).unwrap();
    mutate(
        &mut substituted,
        "signatureBase64",
        object(&foreign).unwrap()["signatureBase64"].clone(),
    );
    assert!(signed_app(&trust, &app, &canonical(&substituted)).is_err());
    let mut changed = app.clone();
    changed[3] ^= 1;
    assert!(signed_app(&trust, &changed, &envelope).is_err());
    let mut changed = envelope.clone();
    let last = changed.len() - 3;
    changed[last] ^= 1;
    assert!(signed_app(&trust, &app, &changed).is_err());
}
#[test]
fn even_genuinely_signed_unknown_fields_and_noncanonical_originals_refuse() {
    let key = KeyPair::from_seed(vec![13; 32], Algorithm::Ed25519);
    let trust = issuer(&key);
    let mut app = BaseFixture::new().app;
    mutate(
        &mut app,
        "offeredTrustKey",
        Value::String("untrusted".into()),
    );
    let bytes = canonical(&app);
    assert!(signed_app(&trust, &bytes, &sign(&key, &bytes)).is_err());
    let bytes = BaseFixture::new().originals().0;
    let mut spaced = bytes.clone();
    spaced.insert(1, b' ');
    assert!(signed_app(&trust, &spaced, &sign(&key, &spaced)).is_err());
    let mut envelope = sign(&key, &bytes);
    envelope.insert(1, b' ');
    assert!(signed_app(&trust, &bytes, &envelope).is_err());
}
#[test]
fn lexical_boundaries_reject_duplicates_fractions_unsafe_integers_and_depth_before_owned_decode() {
    for bytes in [
        b"{\"a\":1,\"a\":2}".as_slice(),
        b"{\"a\":0.5}",
        b"{\"a\":9007199254740992}",
        b"{\"\\u00e9\":1}",
    ] {
        assert!(json(bytes, 1024, false).is_err());
    }
    assert!(json(b"", 1024, false).is_err());
    assert!(json(&[b' '; 1025], 1024, false).is_err());
    let nested = format!("{}0{}", "[".repeat(33), "]".repeat(33));
    assert!(json(nested.as_bytes(), 1024, false).is_err());
    assert!(json(b"{\"a\":9007199254740991}", 1024, false).is_ok());
}
#[test]
fn byte_originals_have_canonical_base64_and_nonzero_lowercase_digest_forms() {
    let map = exact(&norito::json!({"bytes":("AQI=")}), &["bytes"])
        .unwrap()
        .clone();
    assert_eq!(raw(&map, "bytes", 2).unwrap(), vec![1, 2]);
    assert!(raw(&map, "bytes", 1).is_err());
    let map = exact(&norito::json!({"bytes":("AQI")}), &["bytes"])
        .unwrap()
        .clone();
    assert!(raw(&map, "bytes", 2).is_err());
    for hash in [
        "0".repeat(64),
        "A".repeat(64),
        "g".repeat(64),
        "1".repeat(63),
    ] {
        assert!(sha(&hash).is_err());
    }
    assert_eq!(sha(&"1".repeat(64)).unwrap(), [0x11; 32]);
    assert!(exact(&norito::json!({"a":(1),"b":(2)}), &["a"]).is_err());
}
fn g1_key(seed: u8) -> SigningKey {
    SigningKey::from_bytes((&[seed; 32]).into()).unwrap()
}
fn g1_public(key: &SigningKey) -> KagemushaDevicePublicKeyV1 {
    KagemushaDevicePublicKeyV1::from_sec1_bytes(key.verifying_key().to_sec1_point(false).as_bytes())
        .unwrap()
}
fn g1_sign(key: &SigningKey, bytes: &[u8]) -> KagemushaWalletSignerOutputV1<'static> {
    let signature: G1Signature = key.sign(bytes);
    KagemushaWalletSignerOutputV1::Raw(signature.to_bytes().into())
}
// Explicit SOFTWARE DATA buffers exercise metadata selection only. They cannot decode
// as a Native verifier pack/catalog and cannot admit installation or a custody provider.
const TEST_PACK: &[u8] = b"PUBLIC_SOFTWARE_DATA_UNADMITTED_PACK";
const TEST_CATALOG: &[u8] = b"PUBLIC_SOFTWARE_DATA_UNADMITTED_CATALOG";
const TEST_ROOT: &[u8] = b"/unadmitted/metadata-only";
/// Public placeholder SPKI pins ordered as the policy requires; they name no genuine root.
fn google_roots() -> Vec<KagemushaWalletAndroidRootV1> {
    vec![
        KagemushaWalletAndroidRootV1 {
            family: KagemushaWalletAndroidRootFamilyV1::GoogleCa1,
            spki_sha256: [0x3e; 32],
            revocation_source: KagemushaWalletRevocationSourceV1::GoogleAttestationStatus,
        },
        KagemushaWalletAndroidRootV1 {
            family: KagemushaWalletAndroidRootFamilyV1::GoogleRsa,
            spki_sha256: [0xfe; 32],
            revocation_source: KagemushaWalletRevocationSourceV1::GoogleAttestationStatus,
        },
    ]
}
fn android_platform(
    root_set: Vec<KagemushaWalletAndroidRootV1>,
) -> KagemushaWalletEnrollmentPlatformV1 {
    KagemushaWalletEnrollmentPlatformV1::Android {
        root_set,
        patch_floor_yyyymm: 202610,
    }
}
fn vendor_root(adapter_id: &str) -> KagemushaWalletAndroidRootV1 {
    KagemushaWalletAndroidRootV1 {
        family: KagemushaWalletAndroidRootFamilyV1::Vendor {
            adapter_id: adapter_id.into(),
        },
        spki_sha256: [0xff; 32],
        revocation_source: KagemushaWalletRevocationSourceV1::OperatorDenylist,
    }
}
const SESSION_ROOT: &[u8] = b"public component root DER placeholder";
const TEST_CHAIN: &str = "wallet-release-test";
struct BaseFixture {
    key: KeyPair,
    mode: SumeragiConsensusMode,
    app: Value,
    runtime: Value,
    genesis: Vec<u8>,
    scheme: KagemushaWalletSchemeV1,
}
impl BaseFixture {
    fn new() -> Self {
        Self::with_mode(SumeragiConsensusMode::Permissioned)
    }
    fn with_mode(mode: SumeragiConsensusMode) -> Self {
        let native = NativeFinalityFixture::start_with_mode(TEST_CHAIN, mode);
        let genesis = native.genesis().encode_wire().unwrap();
        let root = g1_key(7);
        let artifact = g1_key(8);
        let enrollment = g1_key(9);
        // These metadata-only protocol bytes deliberately have no proof keys. Real
        // InstalledRuntime still requires strict qualification of the complete graph.
        let mut body = KagemushaWalletArtifactManifestBodyV1 {
            version: 1,
            network_id: *native.network_id().as_bytes(),
            relation_id: [1; 32],
            eq_protocol_digest: [2; 32],
            ep_protocol_digest: [3; 32],
            native_profile_digest: [4; 32],
            verifying_key_set_digest: [5; 32],
            artifact_inventory_digest: [6; 32],
            provider_contract: kagemusha_wallet_provider_contract_v1(),
            signer_certificate: [1; 32],
        };
        body.relation_id = body.recomputed_relation_id();
        let scheme = KagemushaWalletSchemeV1 {
            version: 1,
            network_id: body.network_id,
            scheme_root_key: g1_public(&root),
            relation_id: body.relation_id,
            provider_contract: body.provider_contract,
        };
        let certificate = |role, signer: &SigningKey| {
            let body = KagemushaWalletSignerCertificateBodyV1 {
                version: 1,
                scheme_id: scheme.scheme_id(),
                role,
                key: g1_public(signer),
                serial: 1,
            };
            KagemushaWalletSignerCertificateV1::sign(
                body,
                &scheme,
                g1_sign(&root, &body.signing_message()),
            )
            .unwrap()
        };
        let artifact_certificate = certificate(KagemushaWalletSignerRoleV1::Artifact, &artifact);
        let enrollment_certificate =
            certificate(KagemushaWalletSignerRoleV1::Enrollment, &enrollment);
        body.signer_certificate = artifact_certificate.certificate_digest();
        let manifest = KagemushaWalletArtifactManifestV1::sign(
            body,
            &artifact_certificate,
            g1_sign(&artifact, &body.signing_message()),
        )
        .unwrap();
        let platform = |apple| {
            let app = KagemushaWalletAppPolicyV1 {
                version: 1,
                scheme_id: scheme.scheme_id(),
                identity: if apple {
                    KagemushaWalletAppIdentityV1::Apple {
                        app_id: "TEAM.org.example.wallet".into(),
                    }
                } else {
                    KagemushaWalletAppIdentityV1::Android {
                        package_name: "org.example.wallet".into(),
                        minimum_package_version: 7,
                        signer_set: vec![[3; 32]],
                    }
                },
            };
            let enrollment = KagemushaWalletEnrollmentPolicyTemplateV1 {
                version: 1,
                scheme_id: scheme.scheme_id(),
                app_policy: app.policy_digest().unwrap(),
                platform: if apple {
                    KagemushaWalletEnrollmentPlatformV1::Apple {
                        attestation_root_sha256: BlobV1::of(SESSION_ROOT).sha256,
                    }
                } else {
                    android_platform(google_roots())
                },
                regulatory_policy: KagemushaWalletRegulatoryPolicyV1::default(),
                challenge_lifetime_ms: 120000,
                attestation_lease_lifetime_ms: 0,
            };
            let mut row = norito::json!({
                "app_policy_original_base64":(STANDARD.encode(norito::encode_canonical(&app).unwrap())),
                "enrollment_template_original_base64":(STANDARD.encode(enrollment.encode_canonical().unwrap()))
            });
            if apple {
                mutate(
                    &mut row,
                    "attestation_root_der_base64",
                    Value::String(STANDARD.encode(SESSION_ROOT)),
                );
            }
            row
        };
        let key = KeyPair::from_seed(vec![14; 32], Algorithm::Ed25519);
        let (_, public) = key.public_key().to_bytes();
        let runtime = norito::json!({
            "schema":("iroha.kagemusha.wallet-runtime.v1"),
            "version":(1),
            "scheme_id":(hex::encode(scheme.scheme_id())),
            "scheme_original_base64":(STANDARD.encode(scheme.to_canonical_bytes().unwrap())),
            "enrollment_certificate_original_base64":(STANDARD.encode(enrollment_certificate.to_canonical_bytes().unwrap())),
            "artifact_signer_certificate_original_base64":(STANDARD.encode(artifact_certificate.to_canonical_bytes().unwrap())),
            "artifact_manifest_original_base64":(STANDARD.encode(manifest.to_canonical_bytes().unwrap())),
            "android":(platform(false)),
            "apple":(platform(true)),
            "sessions":[{
                "issuer":("community-provider"),
                "audience":("universal-provider"),
                "requestOrigin":("https://provider.example"),
                "verificationKeyEd25519Base64":(STANDARD.encode(public)),
                "releaseOriginalBase64":(STANDARD.encode(b"independent-provider-release")),
                "androidClientApp":("org.example.wallet"),
                "appleClientApp":("TEAM.org.example.wallet"),
                "enrollmentChallengePath":("/v1/kagemusha/enrollment"),
                "roles":[("WALLET_USER")],
                "requiredRole":("WALLET_USER")
            }]
        });
        let public = native
            .genesis()
            .external_transactions()
            .next()
            .unwrap()
            .bound_authority_witness()
            .expect("the genesis transaction's witness binds its authority")
            .view()
            .single_public_key()
            .unwrap()
            .to_string();
        let identity = |raw: &[u8]| norito::json!({"bytes":(raw.len()),"sha256":(hex::encode(BlobV1::of(raw).sha256))});
        let app = norito::json!({
            "schema":("iroha.kagemusha.wallet-application-release.v1"),
            "nativeBridgeAbiVersion":(crate::CONNECT_NORITO_BRIDGE_ABI_VERSION),
            "runtimeSha256":(hex::encode(BlobV1::of(&canonical(&runtime)).sha256)),
            "signedGenesisSha256":(hex::encode(BlobV1::of(&genesis).sha256)),
            "genesisBlockHash":(hex::encode(native.genesis().hash().as_ref())),
            "genesisPublicKey":(public),
            "chainId":(native.chain_id()),
            "networkId":(native.network_id().to_string()),
            "financialOriginals":{
                "verifierPack":(identity(TEST_PACK)),
                "producerInventory":(identity(TEST_CATALOG)),
                "producerCatalogDigest":("13".repeat(32)),
                "transport":(identity(b"unadmitted-transport-metadata"))
            }
        });
        Self {
            key,
            mode,
            app,
            runtime,
            genesis,
            scheme,
        }
    }
    fn originals(&self) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        let runtime = canonical(&self.runtime);
        let mut app = self.app.clone();
        mutate(
            &mut app,
            "runtimeSha256",
            Value::String(hex::encode(BlobV1::of(&runtime).sha256)),
        );
        let app = canonical(&app);
        let envelope = sign(&self.key, &app);
        (app, envelope, runtime)
    }
    fn set_android_platform(&mut self, platform: KagemushaWalletEnrollmentPlatformV1) {
        let android = object_mut(object_mut(&mut self.runtime).get_mut("android").unwrap());
        let field = "enrollment_template_original_base64";
        let mut policy = KagemushaWalletEnrollmentPolicyTemplateV1::decode_canonical(
            &raw(android, field, 1024).unwrap(),
            &self.scheme.scheme_id(),
        )
        .unwrap();
        policy.platform = platform;
        android.insert(
            field.into(),
            Value::String(STANDARD.encode(policy.encode_canonical().unwrap())),
        );
    }

    fn load(&self) -> Result<Selection> {
        let (_temp, parent) = super::super::tests::private_registration_root();
        let (source, _) = universal_tests::registration(self, &parent, "registered", 6, 2);
        universal_tests::load(self, &self.originals(), &source)
    }
}
#[test]
fn genuine_signed_genesis_and_delegated_monetary_manifest_derive_installation_internally() {
    let fixture = BaseFixture::new();
    let selection = fixture.load().unwrap();
    assert_eq!(selection.installation.scheme_id, fixture.scheme.scheme_id());
    assert_eq!(
        *selection.genesis.initial_epoch().network_id.as_bytes(),
        fixture.scheme.network_id
    );
    assert_eq!(
        selection._originals._signed_genesis.as_ref(),
        fixture.genesis
    );
    let (app, envelope, runtime) = fixture.originals();
    assert_eq!(selection._originals._app_manifest.as_ref(), app);
    assert_eq!(selection._originals._envelope.as_ref(), envelope);
    assert_eq!(selection._originals._wallet_runtime.as_ref(), runtime);
}

#[test]
fn signed_runtime_retains_canonical_enrollment_policy_preimages() {
    let fixture = BaseFixture::new();
    let selection = fixture.load().unwrap();
    let retained = json(
        &selection._originals._wallet_runtime,
        WALLET_RUNTIME_MAX,
        true,
    )
    .unwrap();
    for name in ["android", "apple"] {
        let platform = object(field(object(&retained).unwrap(), name).unwrap()).unwrap();
        let original = raw(platform, "enrollment_template_original_base64", 1024).unwrap();
        let offered = object(field(object(&fixture.runtime).unwrap(), name).unwrap()).unwrap();
        assert_eq!(
            original,
            raw(offered, "enrollment_template_original_base64", 1024).unwrap()
        );
        let template = KagemushaWalletEnrollmentPolicyTemplateV1::decode_canonical(
            &original,
            &fixture.scheme.scheme_id(),
        )
        .unwrap();
        let actual = if name == "android" {
            &selection.android_enrollment.1
        } else {
            &selection.apple_enrollment.1
        };
        assert_eq!(&template.for_asset(&selection.asset).unwrap(), actual);
    }
}

#[test]
fn both_signed_genesis_modes_derive_their_own_native_finality_context() {
    for mode in [
        SumeragiConsensusMode::Permissioned,
        SumeragiConsensusMode::Npos,
    ] {
        let fixture = BaseFixture::with_mode(mode);
        let selected = fixture.load().unwrap();
        assert_eq!(
            selected.genesis.initial_epoch().mode.is_permissioned(),
            mode == SumeragiConsensusMode::Permissioned
        );
    }
}
#[test]
fn genuine_signed_runtime_rejects_missing_or_rebound_policy_preimages() {
    for field_name in [
        "app_policy_original_base64",
        "enrollment_template_original_base64",
    ] {
        let mut fixture = BaseFixture::new();
        let Value::Object(runtime) = &mut fixture.runtime else {
            panic!("runtime")
        };
        let Value::Object(platform) = runtime.get_mut("android").unwrap() else {
            panic!("platform")
        };
        platform.remove(field_name);
        assert!(fixture.load().is_err());

        let mut fixture = BaseFixture::new();
        let Value::Object(runtime) = &mut fixture.runtime else {
            panic!("runtime")
        };
        let replacement = object(runtime.get("apple").unwrap()).unwrap()[field_name].clone();
        mutate(runtime.get_mut("android").unwrap(), field_name, replacement);
        assert!(fixture.load().is_err());
    }
    let mut fixture = BaseFixture::new();
    mutate(
        &mut fixture.runtime,
        "challenge_lifetime_ms",
        Value::from(120001u64),
    );
    assert!(fixture.load().is_err());
}
#[test]
fn exact_whole_runtime_and_signed_genesis_preimages_cannot_be_retargeted() {
    let mut fixture = BaseFixture::new();
    fixture.genesis[0] ^= 1;
    assert!(fixture.load().is_err());
    let fixture = BaseFixture::new();
    let (_temp, parent) = super::super::tests::private_registration_root();
    let (source, _) = universal_tests::registration(&fixture, &parent, "registered", 6, 2);
    let mut original = fixture.originals();
    universal_tests::load(&fixture, &original, &source).unwrap();
    original.2.push(b' ');
    assert!(universal_tests::load(&fixture, &original, &source).is_err());
}

#[test]
fn genuinely_resigned_application_still_cannot_change_genesis_or_select_an_asset() {
    for (name, other) in [
        ("networkId", Value::String("other-network".into())),
        ("genesisBlockHash", Value::String("1a".repeat(32))),
        ("asset", Value::String("caller-selected".into())),
        (
            "genesisPublicKey",
            Value::String(
                KeyPair::from_seed(vec![0x5a; 32], Algorithm::Ed25519)
                    .public_key()
                    .to_string(),
            ),
        ),
    ] {
        let mut fixture = BaseFixture::new();
        mutate(&mut fixture.app, name, other);
        assert!(fixture.load().is_err(), "{name}");
    }
}

#[test]
fn closed_runtime_rejects_tool_fields_and_unbound_policy_inputs() {
    for (name, value) in [
        ("python_path", Value::String("relative/tool".into())),
        ("challenge_lifetime_ms", Value::from(0u64)),
        ("challenge_lifetime_ms", Value::from(600001u64)),
        ("asset_original_base64", Value::String("AQI=".into())),
    ] {
        let mut fixture = BaseFixture::new();
        mutate(&mut fixture.runtime, name, value);
        assert!(fixture.load().is_err(), "{name}");
    }
}

#[test]
fn generic_release_requires_complete_canonical_financial_pins() {
    let fixture = BaseFixture::new();
    let financial = &object(&fixture.app).unwrap()["financialOriginals"];
    for name in [
        "verifierPack",
        "producerInventory",
        "producerCatalogDigest",
        "transport",
    ] {
        let mut changed = financial.clone();
        object_mut(&mut changed).remove(name);
        let mut f = BaseFixture::new();
        mutate(&mut f.app, "financialOriginals", changed);
        assert!(f.load().is_err(), "{name}");
    }
    let mut invalid = BaseFixture::new();
    mutate(&mut invalid.app, "financialOriginals", Value::Null);
    assert!(invalid.load().is_err());
    let selected = fixture.load().unwrap();
    selected
        .require_transport_selection(b"unadmitted-transport-metadata")
        .unwrap();
    assert!(selected.require_transport_selection(b"changed").is_err());
}
#[test]
fn genuine_signed_base_cannot_omit_financial_originals_or_register_an_owner() {
    let fixture = BaseFixture::new();
    let selected = Arc::new(fixture.load().unwrap());
    let (app, envelope, runtime) = fixture.originals();
    let result = PreparedInstallation::from_selected(
        RuntimeOriginals {
            app_manifest: &app,
            envelope: &envelope,
            wallet_runtime: &runtime,
            verifier_pack: b"",
            producer_inventory: b"",
            signed_genesis: &fixture.genesis,
            originals_root: b"",
            registration_source: b"",
        },
        selected,
        OpeningMetricsV1::start(),
    );
    assert!(matches!(
        result,
        Err(Failure {
            status: INVALID,
            ..
        })
    ));
}

fn scoped_credential(
    selected: &Selection,
    kind: KagemushaWalletEvidenceKindV1,
    policy: [u8; 32],
    issuer_seed: u8,
) -> KagemushaWalletCredentialV1 {
    let root = g1_key(7);
    let issuer = g1_key(issuer_seed);
    let payment = g1_public(&g1_key(13));
    let issuer_body = KagemushaWalletSignerCertificateBodyV1 {
        version: 1,
        scheme_id: selected.scheme.scheme_id(),
        role: KagemushaWalletSignerRoleV1::Enrollment,
        key: g1_public(&issuer),
        serial: 2,
    };
    let certificate = KagemushaWalletSignerCertificateV1::sign(
        issuer_body,
        &selected.scheme,
        g1_sign(&root, &issuer_body.signing_message()),
    )
    .unwrap();
    let challenge = KagemushaWalletEnrollmentChallengeV1 {
        version: 1,
        scheme_id: selected.scheme.scheme_id(),
        asset_digest: selected.asset.asset_digest(),
        account_digest: [11; 32],
        app_policy: policy,
        enrollment_policy: [12; 32],
        issuer_nonce: [4; 32],
    };
    let facts = if kind.is_android() {
        KAGEMUSHA_WALLET_ANDROID_REQUIRED_FACTS_V1
    } else {
        KAGEMUSHA_WALLET_APPLE_REQUIRED_FACTS_V1
    };
    let patch = if kind.is_android() { 202_609 } else { 0 };
    let evidence = KagemushaWalletEvidenceV1 {
        digest: [10; 32],
        time_ms: 1000,
        facts,
        os_patch_level: patch,
        vendor_patch_level: patch,
        boot_patch_level: patch,
    };
    let body = KagemushaWalletCredentialBodyV1 {
        version: 1,
        scheme_id: challenge.scheme_id,
        asset_digest: challenge.asset_digest,
        wallet_id: challenge.wallet_id(&payment),
        account_digest: challenge.account_digest,
        payment_key: payment,
        provider_contract: selected.scheme.provider_contract,
        evidence_kind: kind,
        enrollment_evidence: evidence,
        fresh_evidence: evidence,
        app_policy: policy,
        regulatory_policy: KagemushaWalletRegulatoryPolicyV1::default(),
        enrollment_id: challenge.enrollment_id(&payment),
        issued_at_ms: 2000,
        renewal_sequence: 0,
        lease_expires_at_ms: 0,
        issuer_certificate: certificate.certificate_digest(),
    };
    KagemushaWalletCredentialV1::sign(
        body,
        &certificate,
        g1_sign(&issuer, &body.signing_message()),
    )
    .unwrap()
}
#[test]
fn independently_signed_runtime_scope_cannot_be_retargeted_by_an_original_credential() {
    let fixture = BaseFixture::new();
    let selected = Arc::new(fixture.load().unwrap());
    let binding = BoundOriginals {
        selected: Arc::clone(&selected),
        android: true,
    };
    let credential = scoped_credential(
        &selected,
        KagemushaWalletEvidenceKindV1::AndroidKeyMintTee,
        selected.android_app_policy,
        9,
    )
    .to_canonical_bytes()
    .unwrap();
    binding
        .require([
            &credential,
            b"certificates",
            b"account",
            &selected.asset_original,
        ])
        .unwrap();
    let wrong = scoped_credential(
        &selected,
        KagemushaWalletEvidenceKindV1::AndroidKeyMintTee,
        selected.apple_app_policy,
        9,
    )
    .to_canonical_bytes()
    .unwrap();
    assert!(
        binding
            .require([
                &wrong,
                b"certificates",
                b"account",
                &selected.asset_original
            ])
            .is_err()
    );
    let apple = scoped_credential(
        &selected,
        KagemushaWalletEvidenceKindV1::AppleAppAttest,
        selected.android_app_policy,
        9,
    )
    .to_canonical_bytes()
    .unwrap();
    assert!(
        binding
            .require([
                &apple,
                b"certificates",
                b"account",
                &selected.asset_original
            ])
            .is_err()
    );
    let mut changed = selected.asset_original.clone();
    changed.push(0);
    assert!(
        binding
            .require([&credential, b"certificates", b"account", &changed])
            .is_err()
    );
}
#[test]
fn renewed_issuer_original_is_left_to_genuine_intake_and_never_replaced_by_current_runtime_certificate()
 {
    let fixture = BaseFixture::new();
    let selected = Arc::new(fixture.load().unwrap());
    let renewed = scoped_credential(
        &selected,
        KagemushaWalletEvidenceKindV1::AndroidKeyMintTee,
        selected.android_app_policy,
        11,
    );
    let retained = json(
        &selected._originals._wallet_runtime,
        WALLET_RUNTIME_MAX,
        false,
    )
    .unwrap();
    let certificate = KagemushaWalletSignerCertificateV1::decode_canonical(
        &raw(
            object(&retained).unwrap(),
            "enrollment_certificate_original_base64",
            KAGEMUSHA_WALLET_CERTIFICATE_MAX_BYTES_V1,
        )
        .unwrap(),
        &selected.scheme,
    )
    .unwrap();
    assert_ne!(
        renewed.body.issuer_certificate,
        certificate.certificate_digest()
    );
    let original = renewed.to_canonical_bytes().unwrap();
    let binding = BoundOriginals {
        selected: Arc::clone(&selected),
        android: true,
    };
    binding
        .require([
            &original,
            b"certificates",
            b"account",
            &selected.asset_original,
        ])
        .unwrap();
    // This is scope admission only. Native original intake still requires its exact
    // actual issuer certificate, retained credential and positive enrolled key.
}
#[test]
fn android_policy_naming_an_unqualified_or_unknown_vendor_adapter_fails_configuration() {
    // The `huawei` profile ships unqualified until a genuine chain qualifies it; an unknown
    // adapter is never implemented. Either fails installation before any session or challenge.
    for adapter in ["huawei", "unknown-vendor"] {
        let mut roots = google_roots();
        roots.push(vendor_root(adapter));
        let mut fixture = BaseFixture::new();
        fixture.set_android_platform(android_platform(roots));
        assert!(matches!(
            fixture.load(),
            Err(Failure {
                status: INVALID,
                ..
            })
        ));
    }
    // The same policy edit with Google roots only is still admitted.
    let mut fixture = BaseFixture::new();
    fixture.set_android_platform(android_platform(vec![google_roots().remove(1)]));
    fixture.load().unwrap();
}

mod universal_tests;
