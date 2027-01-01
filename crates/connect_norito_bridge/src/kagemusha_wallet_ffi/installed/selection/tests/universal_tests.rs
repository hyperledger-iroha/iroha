//! Generic release and exact native registration component tests. Synthetic successful rows do
//! not qualify real asset execution, a complete financial grant, hardware or a device runtime.
use super::*;
use crate::kagemusha_wallet_ffi::installed::tests::private_registration_root;
use iroha_core_zk::kagemusha_wallet_registration_v1::{
    RegistrationSelectionV1, publish_registration_source_v1,
};
use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    account::AccountId,
    asset::AssetBalanceScope,
    block::{BlockSignatures, builder::BlockBuilder},
    isi::kagemusha_wallet::{KagemushaWalletLedgerActionV1, KagemushaWalletLedgerV1},
    query::CommittedTransaction,
    transaction::{FeePaymentIntent, TransactionBuilder},
};
fn encode<T: norito::core::NoritoSerialize>(value: &T) -> Vec<u8> {
    norito::encode_canonical(value).unwrap()
}
type Originals = (Vec<u8>, Vec<u8>, Vec<u8>);

/// A general application release over genuine originals, and one finalized registration.
struct ReleaseFixture {
    base: BaseFixture,
    app: Value,
    runtime: Value,
    source: Vec<u8>,
    asset: KagemushaWalletAssetScopeV1,
    parent: iroha_fs::PrivateDirectory,
    _temp: tempfile::TempDir,
}
impl ReleaseFixture {
    fn new() -> Self {
        let base = BaseFixture::with_asset_and_mode(
            &registered_asset(6, 2).asset.to_string(),
            SumeragiConsensusMode::Permissioned,
        );
        let (app, runtime) = selection(&base);
        let (temp, parent) = private_registration_root();
        let (source, asset) = registration(&base, &parent, "registered", 6, 2);
        Self {
            base,
            app,
            runtime,
            source,
            asset,
            parent,
            _temp: temp,
        }
    }
    /// Sign the current documents, with the release bound to the exact runtime bytes.
    fn originals(&self) -> Originals {
        let runtime = canonical(&self.runtime);
        let mut app = self.app.clone();
        mutate(
            &mut app,
            "runtimeSha256",
            Value::String(hex::encode(BlobV1::of(&runtime).sha256)),
        );
        let app = canonical(&app);
        let envelope = sign_generic(&self.base, &app);
        (app, envelope, runtime)
    }
    fn load(&self) -> Result<Selection> {
        load(&self.base, &self.originals(), &self.source)
    }
    fn runtime_mut(&mut self, section: &str) -> &mut Map {
        object_mut(object_mut(&mut self.runtime).get_mut(section).unwrap())
    }
    fn sessions_mut(&mut self) -> &mut Vec<Value> {
        let Value::Array(rows) = object_mut(&mut self.runtime).get_mut("sessions").unwrap() else {
            panic!("rows")
        };
        rows
    }
    /// Replace the one shared issuer and its session with a session and an issuer per bank.
    fn use_an_issuer_per_bank(&mut self) {
        object_mut(&mut self.runtime).remove(SHARED_ISSUER);
        let scheme = self.base.scheme;
        let rows = BANKS
            .iter()
            .enumerate()
            .map(|(index, bank)| {
                let index = u8::try_from(index).unwrap();
                let signer = session_key(index);
                let (_, key) = signer.public_key().to_bytes();
                norito::json!({"issuer":(format!("{bank}-core")),"audience":(format!("{bank}.example")),"requestOrigin":(format!("https://{bank}.example")),"verificationKeyEd25519Base64":(STANDARD.encode(key)),"releaseOriginalBase64":(STANDARD.encode(b"service-release")),"androidClientApp":(APP_NAME),"appleClientApp":(APP_NAME),"enrollmentChallengePath":(BANK_PATH),"roles":[("RETAIL_USER"),("FI_ADMIN")],"requiredRole":("RETAIL_USER"),"enrollmentCertificateOriginalBase64":(certificate_original(&bank_issuer(&scheme, index)))})
            })
            .collect();
        *self.sessions_mut() = rows;
    }
}
const SHARED_ISSUER: &str = "enrollment_certificate_original_base64";
const OWN_ISSUER: &str = "enrollmentCertificateOriginalBase64";
const BANKS: [&str; 3] = ["one", "two", "three"];
const BANK_PATH: &str = "/api/v1/retail/enrollment/challenge";
fn bank_issuer(scheme: &KagemushaWalletSchemeV1, index: u8) -> KagemushaWalletSignerCertificateV1 {
    signer_certificate(
        scheme,
        KagemushaWalletSignerRoleV1::Enrollment,
        50 + index,
        1,
    )
}
fn certificate_original(certificate: &KagemushaWalletSignerCertificateV1) -> String {
    STANDARD.encode(certificate.to_canonical_bytes().unwrap())
}

fn selection(f: &BaseFixture) -> (Value, Value) {
    let runtime = object(&f.runtime).unwrap();
    let mut generic = runtime.clone();
    for key in [
        "asset_original_base64",
        "regulatory_policy_original_base64",
        "challenge_lifetime_ms",
    ] {
        generic.remove(key);
    }
    generic.insert(
        "schema".into(),
        Value::String("iroha.kagemusha.wallet-runtime.v1".into()),
    );
    for platform in ["android", "apple"] {
        let row = object(field(runtime, platform).unwrap()).unwrap();
        let policy = KagemushaWalletEnrollmentPolicyV1::decode_canonical(
            &raw(row, "enrollment_policy_original_base64", 1024).unwrap(),
            &f.scheme.scheme_id(),
        )
        .unwrap();
        let mut selected = norito::json!({"app_policy_original_base64":(text(row,"app_policy_original_base64").unwrap()),"enrollment_template_original_base64":(STANDARD.encode(policy.template().encode_canonical().unwrap()))});
        // Only Apple selects a root DER original; Android pins roots by SPKI in its policy.
        if platform == "apple" {
            object_mut(&mut selected).insert(
                "attestation_root_der_base64".into(),
                Value::String(STANDARD.encode(SESSION_ROOT)),
            );
        }
        generic.insert(platform.into(), selected);
    }
    let (_, key) = f.key.public_key().to_bytes();
    generic.insert("sessions".into(), norito::json!([{"issuer":("community-provider"),"audience":("universal-provider"),"requestOrigin":("https://provider.example"),"verificationKeyEd25519Base64":(STANDARD.encode(key)),"releaseOriginalBase64":(STANDARD.encode(b"independent-provider-release")),"androidClientApp":(APP_NAME),"appleClientApp":(APPLE_APP_ID),"enrollmentChallengePath":("/v1/kagemusha/enrollment"),"roles":[("WALLET_USER")],"requiredRole":("WALLET_USER")} ]));
    let native = NativeFinalityFixture::start("fc56984b-2be7-431d-840e-21514d1883f0");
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
    let app = norito::json!({"schema":("iroha.kagemusha.wallet-application-release.v1"),"nativeBridgeAbiVersion":(crate::CONNECT_NORITO_BRIDGE_ABI_VERSION),"runtimeSha256":null,"signedGenesisSha256":(hex::encode(BlobV1::of(&f.genesis).sha256)),"genesisBlockHash":(hex::encode(native.genesis().hash().as_ref())),"genesisPublicKey":(public),"chainId":(native.chain_id()),"networkId":(native.network_id().to_string()),"financialOriginals":{"verifierPack":(identity(TEST_PACK)),"producerInventory":(identity(TEST_CATALOG)),"producerCatalogDigest":("13".repeat(32)),"transport":(identity(b"unadmitted-transport-metadata"))}});
    (app, Value::Object(generic))
}
fn sign_generic(f: &BaseFixture, app: &[u8]) -> Vec<u8> {
    let domain = "iroha.kagemusha.wallet-application-release.v1";
    let mut msg = domain.as_bytes().to_vec();
    msg.push(0);
    msg.extend_from_slice(app);
    let signature = Signature::try_new(f.key.private_key(), &msg).unwrap();
    let (_, key) = f.key.public_key().to_bytes();
    canonical(
        &norito::json!({"schema":("iroha.kagemusha.wallet-application-release-signature.v1"),"algorithm":("ed25519"),"domain":(domain),"keyId":(format!("sha256:{}",hex::encode(BlobV1::of(key).sha256))),"manifestSha256":(hex::encode(BlobV1::of(app).sha256)),"signatureBase64":(STANDARD.encode(signature.payload()))}),
    )
}
fn registered_asset(seed: u8, scale: u32) -> KagemushaWalletAssetScopeV1 {
    KagemushaWalletAssetScopeV1::new(
        AssetDefinitionId::from_uuid_bytes([
            seed, 1, 2, 3, 4, 5, 0x46, 7, 0x88, 9, 10, 11, 12, 13, 14, 15,
        ])
        .unwrap(),
        &AxtAssetIncarnationV1::try_from_bytes(*Hash::new([seed; 32]).as_ref()).unwrap(),
        scale,
    )
    .unwrap()
}
fn registration(
    f: &BaseFixture,
    parent: &iroha_fs::PrivateDirectory,
    name: &str,
    seed: u8,
    scale: u32,
) -> (Vec<u8>, KagemushaWalletAssetScopeV1) {
    let mut native = NativeFinalityFixture::start("fc56984b-2be7-431d-840e-21514d1883f0");
    let genesis = native.verifier();
    let asset = registered_asset(seed, scale);
    let key = KeyPair::from_seed(vec![41; 32], Algorithm::Ed25519);
    let authority = AccountId::new(key.public_key().clone());
    let register = KagemushaWalletLedgerV1::new(
        f.scheme.scheme_id(),
        KagemushaWalletLedgerActionV1::Register {
            scheme: f.scheme.to_canonical_bytes().unwrap(),
            asset: encode(&asset),
            reserve: authority.clone(),
            balance_scope: AssetBalanceScope::Global,
        },
    );
    let header = native.next_header();
    let mut tx = TransactionBuilder::new(
        native.network_id(),
        authority,
        FeePaymentIntent::authority(vec![], None),
    );
    tx.set_creation_time(std::time::Duration::from_millis(
        header.creation_time_ms - 1,
    ));
    let mut builder = BlockBuilder::new(header);
    builder.push_transaction(tx.with_instructions([register]).sign(key.private_key()));
    let mut block = builder.build(BlockSignatures::default());
    NativeFinalityFixture::install_network_results(&mut block, vec![Ok(vec![])]);
    let proof = native.certify(block);
    let verified = native.verifier().verify_retained_decision(&proof).unwrap();
    let block = verified.block();
    let entrypoint = block.network_entrypoint_at(0).unwrap().clone();
    let (index, _) = block.network_output_at(0).unwrap();
    let output = block.execution_outputs()[index as usize].clone();
    let committed = CommittedTransaction {
        block_hash: block.hash(),
        entrypoint_hash: entrypoint.hash(),
        entrypoint_proof: block.network_input_proof(0).unwrap(),
        entrypoint,
        output_hash: HashOf::new(&output),
        output_proof: block.output_proof(index).unwrap(),
        output,
    };
    let proofs = [native.genesis_proof().clone(), proof];
    let (source, _) = publish_registration_source_v1(
        parent,
        name,
        RegistrationSelectionV1 {
            genesis: &genesis,
            scheme: &f.scheme,
            asset_digest: asset.asset_digest(),
            instruction_index: 0,
        },
        std::io::Cursor::new(encode(&committed)),
        proofs
            .iter()
            .map(|proof| Ok(std::io::Cursor::new(encode(proof)))),
        || false,
    )
    .unwrap();
    (source.encode_canonical().unwrap(), asset)
}
fn load(f: &BaseFixture, originals: &Originals, source: &[u8]) -> Result<Selection> {
    Selection::load(
        &RuntimeTrust::test(f.key.public_key().clone()),
        &RuntimeOriginals {
            app_manifest: &originals.0,
            envelope: &originals.1,
            wallet_runtime: &originals.2,
            verifier_pack: TEST_PACK,
            producer_inventory: TEST_CATALOG,
            signed_genesis: &f.genesis,
            originals_root: TEST_ROOT,
            registration_source: source,
        },
    )
}
#[test]
fn one_authenticated_release_derives_exact_policies_for_distinct_registered_tokens() {
    let f = ReleaseFixture::new();
    let original = f.originals();
    for (name, seed, scale) in [("first", 2, 0), ("second", 4, 28)] {
        let (source, asset) = registration(&f.base, &f.parent, name, seed, scale);
        let selected = load(&f.base, &original, &source).unwrap();
        assert_eq!(selected.asset, asset);
        assert_eq!(selected.asset_original, encode(&asset));
        assert_eq!(
            selected.android_enrollment.1.asset_digest,
            asset.asset_digest()
        );
        assert_eq!(
            selected.apple_enrollment.1.asset_digest,
            asset.asset_digest()
        );
        assert_eq!(selected._originals._app_manifest.as_ref(), original.0);
        assert!(matches!(
            selected.application,
            ApplicationBinding::ApplicationReleaseV1 { .. }
        ));
    }
}
#[test]
fn generic_release_refuses_missing_registration_wrong_key_or_reintroduced_asset_allowlist() {
    let f = ReleaseFixture::new();
    let mut original = f.originals();
    assert!(load(&f.base, &original, &[]).is_err());
    let wrong = RuntimeTrust::test(
        KeyPair::from_seed(vec![91; 32], Algorithm::Ed25519)
            .public_key()
            .clone(),
    );
    assert!(signed_app(&wrong, &original.0, &original.1).is_err());
    let mut document = json(&original.0, APP_MANIFEST_MAX, true).unwrap();
    object_mut(&mut document).insert(
        "asset".into(),
        Value::String("caller-selected-token".into()),
    );
    let bytes = canonical(&document);
    assert!(
        signed_app(
            &RuntimeTrust::test(f.base.key.public_key().clone()),
            &bytes,
            &sign_generic(&f.base, &bytes)
        )
        .is_err()
    );
    original.2.push(0);
    assert!(load(&f.base, &original, &f.source).is_err());
}
#[test]
fn generic_release_genesis_key_must_be_the_genesis_authority_key() {
    let fixture = ReleaseFixture::new();
    let original = fixture.originals();
    let f = &fixture.base;
    let input = RuntimeOriginals {
        app_manifest: &original.0,
        envelope: &original.1,
        wallet_runtime: &original.2,
        verifier_pack: TEST_PACK,
        producer_inventory: TEST_CATALOG,
        signed_genesis: &f.genesis,
        originals_root: TEST_ROOT,
        registration_source: b"",
    };
    let document = json(&original.0, APP_MANIFEST_MAX, true).unwrap();
    let app = universal::application(&document).unwrap();
    assert!(universal::finality(app, &input, &f.scheme).is_ok());
    let mut substituted = document.clone();
    object_mut(&mut substituted).insert(
        "genesisPublicKey".into(),
        Value::String(
            KeyPair::from_seed(vec![92; 32], Algorithm::Ed25519)
                .public_key()
                .to_string(),
        ),
    );
    let app = universal::application(&substituted).unwrap();
    assert!(universal::finality(app, &input, &f.scheme).is_err());
}

/// The values one issuer signs into a session token and its device proof.
#[derive(Clone)]
struct Token {
    key: KeyPair,
    issuer: String,
    audience: String,
    role: &'static str,
    app: &'static str,
    endpoint: String,
    device: &'static str,
    proof_seed: u8,
    proof_iat: u64,
}
const DEVICE: &str = "00000000-0000-4000-8000-000000000001";
fn provider_token(f: &ReleaseFixture, android: bool) -> Token {
    Token {
        key: f.base.key.clone(),
        issuer: "community-provider".into(),
        audience: "universal-provider".into(),
        role: "WALLET_USER",
        app: if android { APP_NAME } else { APPLE_APP_ID },
        endpoint: "https://provider.example/v1/kagemusha/enrollment".into(),
        device: DEVICE,
        proof_seed: 31,
        proof_iat: 1500,
    }
}
fn bank_token(index: u8) -> Token {
    let bank = BANKS[usize::from(index)];
    Token {
        key: session_key(index),
        issuer: format!("{bank}-core"),
        audience: format!("{bank}.example"),
        role: "RETAIL_USER",
        app: APP_NAME,
        endpoint: format!("https://{bank}.example{BANK_PATH}"),
        device: DEVICE,
        proof_seed: 31,
        proof_iat: 1500,
    }
}
fn enroll(selected: &Selection, android: bool, token: &Token) -> Result<Session> {
    let originals = session_originals(token, android, None);
    selected.enrollment_session(android, originals.each_ref().map(Vec::as_slice))
}
fn session_originals(token: &Token, android: bool, mutation: Option<&str>) -> [Vec<u8>; 3] {
    let proof_key = g1_key(token.proof_seed);
    let point = proof_key.verifying_key().to_sec1_point(false);
    let x = URL_SAFE_NO_PAD.encode(point.x().unwrap());
    let y = URL_SAFE_NO_PAD.encode(point.y().unwrap());
    let jwk = format!("{{\"crv\":\"P-256\",\"kty\":\"EC\",\"x\":\"{x}\",\"y\":\"{y}\"}}");
    let encode = |value: Value| URL_SAFE_NO_PAD.encode(norito::json::to_json(&value).unwrap());
    let header = encode(norito::json!({"alg":("EdDSA"),"typ":("JWT")}));
    let mut claims = norito::json!({"sub":("alice@example.test"),"dataspace_id":(token.audience.clone()),"roles":[(token.role)],"iat":(1000),"nbf":(1000),"exp":(2000),"iss":(token.issuer.clone()),"aud":(token.audience.clone()),"device_id":(token.device),"client_app":(token.app),"cnf":{"jkt":(URL_SAFE_NO_PAD.encode(BlobV1::of(jwk.as_bytes()).sha256))}});
    if let Some(key @ ("iss" | "aud" | "dataspace_id" | "client_app")) = mutation {
        object_mut(&mut claims).insert(key.into(), Value::String("foreign".into()));
    }
    if mutation == Some("roles") {
        object_mut(&mut claims).insert("roles".into(), norito::json!([("UNSELECTED_ROLE")]));
    }
    let message = format!("{header}.{}", encode(claims));
    let signature = Signature::try_new(token.key.private_key(), message.as_bytes()).unwrap();
    let jwt = format!("{message}.{}", URL_SAFE_NO_PAD.encode(signature.payload())).into_bytes();
    let header = encode(
        norito::json!({"typ":("dpop+jwt"),"alg":("ES256"),"jwk":{"kty":("EC"),"crv":("P-256"),"x":(x),"y":(y)}}),
    );
    let mut claims = norito::json!({"htm":("POST"),"htu":(token.endpoint.clone()),"iat":(token.proof_iat),"jti":("00000000-0000-4000-8000-000000000002"),"ath":(URL_SAFE_NO_PAD.encode(BlobV1::of(&jwt).sha256))});
    if mutation == Some("htu") {
        object_mut(&mut claims).insert(
            "htu".into(),
            Value::String("https://foreign.example/v1/kagemusha/enrollment".into()),
        );
    }
    let message = format!("{header}.{}", encode(claims));
    let signature: G1Signature = proof_key.sign(message.as_bytes());
    let proof = format!("{message}.{}", URL_SAFE_NO_PAD.encode(signature.to_bytes())).into_bytes();
    let root = match (mutation == Some("root"), android) {
        (true, _) => b"foreign root".to_vec(),
        (false, true) => Vec::new(),
        (false, false) => SESSION_ROOT.to_vec(),
    };
    [jwt, proof, root]
}

#[test]
fn generic_provider_sessions_bind_selected_role_apps_origin_and_root() {
    let f = ReleaseFixture::new();
    let selected = f.load().unwrap();
    for android in [true, false] {
        let token = provider_token(&f, android);
        let originals = session_originals(&token, android, None);
        let session = selected
            .enrollment_session(android, originals.each_ref().map(Vec::as_slice))
            .unwrap();
        assert_eq!(session.config.fi, b"universal-provider");
        assert_eq!(session.config.actor, b"alice@example.test");
        assert_eq!(session.config.release, b"independent-provider-release");
        assert_eq!(
            session.config.policy.asset_digest,
            selected.asset.asset_digest()
        );
        assert!(
            selected
                .enrollment_session(!android, originals.each_ref().map(Vec::as_slice))
                .is_err()
        );
        for field in [
            "iss",
            "aud",
            "dataspace_id",
            "client_app",
            "roles",
            "htu",
            "root",
        ] {
            let changed = session_originals(&token, android, Some(field));
            assert!(
                selected
                    .enrollment_session(android, changed.each_ref().map(Vec::as_slice))
                    .is_err(),
                "{field}"
            );
        }
    }
}

#[test]
fn generic_release_selects_only_the_apple_root_original() {
    ReleaseFixture::new().load().unwrap();
    // The retired Android root DER is refused even when well formed.
    let mut android_root = ReleaseFixture::new();
    android_root.runtime_mut("android").insert(
        "attestation_root_der_base64".into(),
        Value::String(STANDARD.encode(SESSION_ROOT)),
    );
    assert!(android_root.load().is_err());
    let mut apple_missing = ReleaseFixture::new();
    apple_missing
        .runtime_mut("apple")
        .remove("attestation_root_der_base64");
    assert!(apple_missing.load().is_err());
    let mut apple_foreign = ReleaseFixture::new();
    apple_foreign.runtime_mut("apple").insert(
        "attestation_root_der_base64".into(),
        Value::String(STANDARD.encode(b"foreign root")),
    );
    assert!(apple_foreign.load().is_err());
}

#[test]
fn generic_provider_selection_rejects_ambiguous_or_foreign_signed_scope() {
    let f = ReleaseFixture::new();
    let sessions = &f.runtime["sessions"];
    let selected = f.load().unwrap();
    let authorities = |sessions: &Value| {
        session::universal_authorities(
            sessions,
            &selected.scheme,
            Some(selected.shared_issuer().unwrap()),
            &selected.android_enrollment.0,
            &selected.apple_enrollment.0,
        )
    };
    authorities(sessions).unwrap();
    for (key, value) in [
        ("requestOrigin", "http://provider.example"),
        ("requestOrigin", "https://user@provider.example"),
        ("requestOrigin", "https://provider.example/path"),
        ("requestOrigin", "https://provider.example:0"),
        ("enrollmentChallengePath", "//foreign.example"),
        ("enrollmentChallengePath", "/v1/../enrollment"),
        ("androidClientApp", "foreign.app"),
        ("appleClientApp", "FOREIGN.app"),
        ("appleClientApp", "ZZ12CD34EF.org.example.wallet"),
        ("appleClientApp", "example.wallet"),
        ("requiredRole", "unselected-role"),
    ] {
        let mut changed = sessions.clone();
        let Value::Array(rows) = &mut changed else {
            panic!("rows")
        };
        object_mut(&mut rows[0]).insert(key.into(), Value::String(value.into()));
        assert!(authorities(&changed).is_err(), "{key}: {value}");
    }
    let mut duplicate = sessions.clone();
    let Value::Array(rows) = &mut duplicate else {
        panic!("rows")
    };
    rows.push(rows[0].clone());
    assert!(authorities(&duplicate).is_err());
}

// These genuinely delegated credential signatures test signed scope only. Evidence facts
// are DATA fixtures, confer no platform qualification and never create a custody provider.
fn scoped_credential(
    selected: &Selection,
    kind: KagemushaWalletEvidenceKindV1,
    policy: [u8; 32],
    issuer_seed: u8,
) -> KagemushaWalletCredentialV1 {
    let issuer = g1_key(issuer_seed);
    let payment = g1_public(&g1_key(13));
    let certificate = signer_certificate(
        &selected.scheme,
        KagemushaWalletSignerRoleV1::Enrollment,
        issuer_seed,
        2,
    );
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
    let fixture = ReleaseFixture::new();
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
    let fixture = ReleaseFixture::new();
    let selected = Arc::new(fixture.load().unwrap());
    let renewed = scoped_credential(
        &selected,
        KagemushaWalletEvidenceKindV1::AndroidKeyMintTee,
        selected.android_app_policy,
        11,
    );
    let certificate = selected.shared_issuer().unwrap();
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
fn only_the_installed_key_accepts_the_exact_signed_release_bytes() {
    let f = ReleaseFixture::new();
    let (app, envelope, _) = f.originals();
    let trust = RuntimeTrust::test(f.base.key.public_key().clone());
    signed_app(&trust, &app, &envelope).unwrap();
    let mut changed = app.clone();
    changed[3] ^= 1;
    assert!(signed_app(&trust, &changed, &envelope).is_err());
    let mut changed = envelope.clone();
    let last = changed.len() - 3;
    changed[last] ^= 1;
    assert!(signed_app(&trust, &app, &changed).is_err());
    // A genuine signature over a noncanonical original is still refused.
    let mut spaced = app.clone();
    spaced.insert(1, b' ');
    assert!(signed_app(&trust, &spaced, &sign_generic(&f.base, &spaced)).is_err());
    let mut spaced = envelope.clone();
    spaced.insert(1, b' ');
    assert!(signed_app(&trust, &app, &spaced).is_err());
    // So is an envelope that names another release format.
    for (name, value) in [
        ("schema", "example.application-release-signature.v1"),
        ("domain", "example.application-release.v1"),
    ] {
        let mut foreign = json(&envelope, ENVELOPE_MAX, true).unwrap();
        mutate(&mut foreign, name, Value::String(value.into()));
        assert!(
            signed_app(&trust, &app, &canonical(&foreign)).is_err(),
            "{name}"
        );
    }
}

#[test]
fn signed_release_and_runtime_have_closed_fields() {
    let f = ReleaseFixture::new();
    for name in object(&f.app).unwrap().keys() {
        let mut changed = ReleaseFixture::new();
        object_mut(&mut changed.app).remove(name);
        // `originals` always binds the runtime, so its digest is replaced, not removed.
        if name == "runtimeSha256" {
            continue;
        }
        assert!(changed.load().is_err(), "{name}");
    }
    for name in object(&f.runtime).unwrap().keys() {
        let mut changed = ReleaseFixture::new();
        object_mut(&mut changed.runtime).remove(name);
        assert!(changed.load().is_err(), "{name}");
    }
    for name in [
        "python_path",
        "asset_original_base64",
        "firstDeviceAuthentication",
    ] {
        let mut changed = ReleaseFixture::new();
        mutate(
            &mut changed.runtime,
            name,
            Value::String("unselected".into()),
        );
        assert!(changed.load().is_err(), "{name}");
    }
    let mut changed = ReleaseFixture::new();
    mutate(
        &mut changed.runtime,
        "schema",
        Value::String("boi.current-wallet-core-runtime.v1".into()),
    );
    assert!(changed.load().is_err());
}

#[test]
fn signed_release_derives_installation_and_retains_every_original() {
    let f = ReleaseFixture::new();
    let selected = f.load().unwrap();
    assert_eq!(selected.installation.scheme_id, f.base.scheme.scheme_id());
    assert_eq!(
        *selected.genesis.initial_epoch().network_id.as_bytes(),
        f.base.scheme.network_id
    );
    assert_eq!(selected.asset, f.asset);
    assert!(Arc::ptr_eq(&selected.authenticated_base(), &selected.base));
    let (app, envelope, runtime) = f.originals();
    let retained = &selected._originals;
    assert_eq!(retained._app_manifest.as_ref(), app);
    assert_eq!(retained._envelope.as_ref(), envelope);
    assert_eq!(retained._wallet_runtime.as_ref(), runtime);
    assert_eq!(retained._signed_genesis.as_ref(), f.base.genesis);
}

#[test]
fn signed_release_rejects_missing_or_rebound_policy_preimages() {
    for name in [
        "app_policy_original_base64",
        "enrollment_template_original_base64",
    ] {
        let mut f = ReleaseFixture::new();
        f.runtime_mut("android").remove(name);
        assert!(f.load().is_err(), "{name} removed");
        let mut f = ReleaseFixture::new();
        let foreign = f.runtime["apple"][name].clone();
        f.runtime_mut("android").insert(name.into(), foreign);
        assert!(f.load().is_err(), "{name} rebound");
    }
}

#[test]
fn signed_release_cannot_be_retargeted_to_another_runtime_or_genesis() {
    let mut f = ReleaseFixture::new();
    f.base.genesis[0] ^= 1;
    assert!(f.load().is_err());
    let f = ReleaseFixture::new();
    let mut originals = f.originals();
    originals.2.push(b' ');
    assert!(load(&f.base, &originals, &f.source).is_err());
    let foreign_key = KeyPair::from_seed(vec![0x5a; 32], Algorithm::Ed25519)
        .public_key()
        .to_string();
    for (name, value) in [
        ("genesisPublicKey", foreign_key),
        ("genesisBlockHash", "1f".repeat(32)),
        ("signedGenesisSha256", "1f".repeat(32)),
        (
            "networkId",
            NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(b"foreign")))
                .to_string(),
        ),
    ] {
        let mut f = ReleaseFixture::new();
        mutate(&mut f.app, name, Value::String(value));
        assert!(f.load().is_err(), "{name}");
    }
}

#[test]
fn signed_release_requires_whole_financial_originals_that_match_its_pins() {
    let f = ReleaseFixture::new();
    let (app, envelope, runtime) = f.originals();
    let selected = Arc::new(f.load().unwrap());
    let input = |verifier_pack, producer_inventory, originals_root| RuntimeOriginals {
        app_manifest: &app,
        envelope: &envelope,
        wallet_runtime: &runtime,
        verifier_pack,
        producer_inventory,
        signed_genesis: &f.base.genesis,
        originals_root,
        registration_source: &f.source,
    };
    for offered in 0..8 {
        let original = |bit: u8, bytes: &'static [u8]| if offered & bit == 0 { b"" } else { bytes };
        let input = input(
            original(1, TEST_PACK),
            original(2, TEST_CATALOG),
            original(4, TEST_ROOT),
        );
        assert_eq!(input.validate_bounds().is_ok(), matches!(offered, 0 | 7));
    }
    // Absent or substituted financial originals never register an owner.
    for (pack, inventory, root) in [
        (b"".as_slice(), b"".as_slice(), b"".as_slice()),
        (b"foreign pack", TEST_CATALOG, TEST_ROOT),
        (TEST_PACK, b"foreign catalog", TEST_ROOT),
    ] {
        assert!(matches!(
            PreparedInstallation::from_selected(
                input(pack, inventory, root),
                Arc::clone(&selected),
                OpeningMetricsV1::start(),
            ),
            Err(Failure {
                status: INVALID,
                ..
            })
        ));
    }
}

#[test]
fn android_template_naming_an_unqualified_or_unknown_vendor_adapter_fails_configuration() {
    // The `huawei` profile ships unqualified until a genuine chain qualifies it; an unknown
    // adapter is never implemented. Either fails installation before any session or challenge.
    let with_roots = |roots| {
        let mut f = ReleaseFixture::new();
        let scheme = f.base.scheme.scheme_id();
        let android = f.runtime_mut("android");
        let mut template = KagemushaWalletEnrollmentPolicyTemplateV1::decode_canonical(
            &raw(android, "enrollment_template_original_base64", 1024).unwrap(),
            &scheme,
        )
        .unwrap();
        template.platform = android_platform(roots);
        android.insert(
            "enrollment_template_original_base64".into(),
            Value::String(STANDARD.encode(template.encode_canonical().unwrap())),
        );
        f.load()
    };
    for adapter in ["huawei", "unknown-vendor"] {
        let mut roots = google_roots();
        roots.push(vendor_root(adapter));
        assert!(with_roots(roots).is_err(), "{adapter}");
    }
    // The same policy edit with Google roots only is still admitted.
    with_roots(vec![google_roots().remove(1)]).unwrap();
}

#[test]
fn session_tokens_name_the_apple_app_exactly_as_the_signed_row_does() {
    for (selected_name, other_name) in [(APPLE_APP_ID, APP_NAME), (APP_NAME, APPLE_APP_ID)] {
        let mut f = ReleaseFixture::new();
        mutate(
            &mut f.sessions_mut()[0],
            "appleClientApp",
            Value::String(selected_name.into()),
        );
        let selected = f.load().unwrap();
        let mut token = provider_token(&f, false);
        token.app = selected_name;
        let session = enroll(&selected, false, &token).unwrap();
        // The policy App Attest is checked against always names the whole App ID.
        assert_eq!(
            session.config.app.identity,
            iroha_data_model::kagemusha::KagemushaWalletAppIdentityV1::Apple {
                app_id: APPLE_APP_ID.into()
            }
        );
        token.app = other_name;
        assert!(enroll(&selected, false, &token).is_err());
    }
}

#[test]
fn each_bank_enrolls_only_with_the_issuer_in_its_own_session_row() {
    let mut f = ReleaseFixture::new();
    f.use_an_issuer_per_bank();
    let selected = f.load().unwrap();
    for android in [true, false] {
        for (index, bank) in (0_u8..).zip(BANKS) {
            let session = enroll(&selected, android, &bank_token(index)).unwrap();
            assert_eq!(session.config.fi, format!("{bank}.example").as_bytes());
            assert_eq!(
                session.config.enrollment_certificate,
                bank_issuer(&f.base.scheme, index)
            );
            // Another bank's session key never selects this bank's issuer.
            let mut foreign = bank_token(index);
            foreign.key = session_key((index + 1) % 3);
            assert!(enroll(&selected, android, &foreign).is_err());
        }
    }
    // No session means no issuer, so nothing outside a session can pick one.
    assert!(selected.shared_issuer().is_err());
    // A release with one shared issuer gives it to its session and to owners without one.
    let f = ReleaseFixture::new();
    let selected = f.load().unwrap();
    let session = enroll(&selected, true, &provider_token(&f, true)).unwrap();
    assert_eq!(
        session.config.enrollment_certificate,
        *selected.shared_issuer().unwrap()
    );
}

#[test]
fn a_release_never_mixes_repeats_or_omits_enrollment_issuers() {
    let load_with = |change: &dyn Fn(&KagemushaWalletSchemeV1, &mut Vec<Value>)| {
        let mut f = ReleaseFixture::new();
        f.use_an_issuer_per_bank();
        let scheme = f.base.scheme;
        change(&scheme, f.sessions_mut());
        f.load()
    };
    load_with(&|_, _| {}).unwrap();
    assert!(load_with(&|_, rows| drop(object_mut(&mut rows[1]).remove(OWN_ISSUER))).is_err());
    let issuer = |certificate: &KagemushaWalletSignerCertificateV1| {
        Value::String(certificate_original(certificate))
    };
    // The first bank's key is still the same issuer under another serial.
    for serial in [1, 2] {
        assert!(
            load_with(&|scheme, rows| {
                let role = KagemushaWalletSignerRoleV1::Enrollment;
                let repeated = signer_certificate(scheme, role, 50, serial);
                mutate(&mut rows[1], OWN_ISSUER, issuer(&repeated));
            })
            .is_err(),
            "{serial}"
        );
    }
    assert!(
        load_with(&|scheme, rows| {
            let role = KagemushaWalletSignerRoleV1::Artifact;
            let other_role = signer_certificate(scheme, role, 60, 1);
            mutate(&mut rows[1], OWN_ISSUER, issuer(&other_role));
        })
        .is_err()
    );
    assert!(
        load_with(&|scheme, rows| {
            let mut foreign = *scheme;
            foreign.network_id[0] ^= 1;
            mutate(&mut rows[1], OWN_ISSUER, issuer(&bank_issuer(&foreign, 1)));
        })
        .is_err()
    );
    // One release cannot name both a shared issuer and an issuer per session.
    let shared = ReleaseFixture::new().runtime[SHARED_ISSUER].clone();
    let mut both = ReleaseFixture::new();
    both.use_an_issuer_per_bank();
    mutate(&mut both.runtime, SHARED_ISSUER, shared.clone());
    assert!(both.load().is_err());
    let mut both = ReleaseFixture::new();
    mutate(&mut both.sessions_mut()[0], OWN_ISSUER, shared);
    assert!(both.load().is_err());
}

#[test]
fn renewed_session_keeps_the_device_proof_key_bank_and_issuer() {
    let mut f = ReleaseFixture::new();
    f.use_an_issuer_per_bank();
    let selected = f.load().unwrap();
    for android in [true, false] {
        let current = enroll(&selected, android, &bank_token(0)).unwrap();
        assert_eq!(current.config.session_valid_from_ms, 1_440_000);
        assert_eq!(current.config.session_expires_at_ms, 1_561_000);
        let mut later = bank_token(0);
        later.proof_iat = 1600;
        let renewed = enroll(&selected, android, &later).unwrap();
        current.require_renewal_identity(&renewed).unwrap();
        assert_eq!(renewed.config.session_expires_at_ms, 1_661_000);
        let mut other_key = later.clone();
        other_key.proof_seed = 32;
        let mut other_device = later;
        other_device.device = "00000000-0000-4000-8000-000000000003";
        for foreign in [other_key, other_device, bank_token(1)] {
            // These are individually valid signed sessions, not malformed DATA.
            let foreign = enroll(&selected, android, &foreign).unwrap();
            assert!(current.require_renewal_identity(&foreign).is_err());
        }
    }
}

#[test]
fn session_originals_are_exact_on_each_platform() {
    let f = ReleaseFixture::new();
    let selected = f.load().unwrap();
    for android in [true, false] {
        let originals = session_originals(&provider_token(&f, android), android, None);
        let session = selected
            .enrollment_session(android, originals.each_ref().map(Vec::as_slice))
            .unwrap();
        assert!(session.matches(originals.each_ref().map(Vec::as_slice)));
        assert_eq!(
            session.config.attestation_root_der,
            (!android).then(|| SESSION_ROOT.to_vec())
        );
        for field in 0..3 {
            let mut changed = originals.clone();
            match changed[field].first_mut() {
                Some(byte) => *byte ^= 1,
                // Android selects no root original: any offered root bytes are refused.
                None => changed[field] = SESSION_ROOT.to_vec(),
            }
            assert!(
                selected
                    .enrollment_session(android, changed.each_ref().map(Vec::as_slice))
                    .is_err()
            );
        }
    }
    // Apple requires the exact selected root original; it is never optional.
    let mut apple = session_originals(&provider_token(&f, false), false, None);
    apple[2].clear();
    assert!(
        selected
            .enrollment_session(false, apple.each_ref().map(Vec::as_slice))
            .is_err()
    );
}
