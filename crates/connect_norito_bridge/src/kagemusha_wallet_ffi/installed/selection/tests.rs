//! Genuine metadata signature/genesis tests; fixture relation bytes grant no source graph.

use super::*;
use iroha_crypto::KeyPair;
use iroha_data_model::{
    nexus::AxtAssetIncarnationV1, parameter::system::SumeragiConsensusMode,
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
/// A signer certificate that the public test scheme root signs. It names no genuine issuer.
fn signer_certificate(
    scheme: &KagemushaWalletSchemeV1,
    role: KagemushaWalletSignerRoleV1,
    seed: u8,
    serial: u64,
) -> KagemushaWalletSignerCertificateV1 {
    let body = KagemushaWalletSignerCertificateBodyV1 {
        version: 1,
        scheme_id: scheme.scheme_id(),
        role,
        key: g1_public(&g1_key(seed)),
        serial,
    };
    KagemushaWalletSignerCertificateV1::sign(
        body,
        scheme,
        g1_sign(&g1_key(7), &body.signing_message()),
    )
    .unwrap()
}
/// Genuine originals both signed formats share. Each format's own fixture completes `app`
/// and `runtime` and signs them.
struct BaseFixture {
    key: KeyPair,
    app: Value,
    runtime: Value,
    genesis: Vec<u8>,
    scheme: KagemushaWalletSchemeV1,
}
impl BaseFixture {
    fn with_asset_and_mode(asset_id: &str, mode: SumeragiConsensusMode) -> Self {
        let native =
            NativeFinalityFixture::start_with_mode("fc56984b-2be7-431d-840e-21514d1883f0", mode);
        let genesis = native.genesis().encode_wire().unwrap();
        let epoch = authenticated_genesis(native.genesis())
            .map(|genesis| genesis.into_parts().0)
            .unwrap();
        let root = g1_key(7);
        let artifact = g1_key(8);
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
        let artifact_certificate =
            signer_certificate(&scheme, KagemushaWalletSignerRoleV1::Artifact, 8, 1);
        let enrollment_certificate =
            signer_certificate(&scheme, KagemushaWalletSignerRoleV1::Enrollment, 9, 1);
        body.signer_certificate = artifact_certificate.certificate_digest();
        let manifest = KagemushaWalletArtifactManifestV1::sign(
            body,
            &artifact_certificate,
            g1_sign(&artifact, &body.signing_message()),
        )
        .unwrap();
        let asset = KagemushaWalletAssetScopeV1::new(
            AssetDefinitionId::from_str(asset_id).unwrap(),
            &AxtAssetIncarnationV1::try_from_bytes(
                *iroha_crypto::Hash::new(b"native-installation-test-incarnation").as_ref(),
            )
            .unwrap(),
            2,
        )
        .unwrap();
        let platform = |apple| {
            let app = KagemushaWalletAppPolicyV1 {
                version: 1,
                scheme_id: scheme.scheme_id(),
                identity: if apple {
                    KagemushaWalletAppIdentityV1::Apple {
                        app_id: APPLE_APP_ID.into(),
                    }
                } else {
                    KagemushaWalletAppIdentityV1::Android {
                        package_name: APP_NAME.into(),
                        minimum_package_version: 7,
                        signer_set: vec![[3; 32]],
                    }
                },
            };
            let enrollment = KagemushaWalletEnrollmentPolicyV1 {
                version: 1,
                scheme_id: scheme.scheme_id(),
                asset_digest: asset.asset_digest(),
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
            norito::json!({"app_policy_hex":(hex::encode(app.policy_digest().unwrap())),"enrollment_policy_hex":(hex::encode(enrollment.policy_digest().unwrap())),"app_policy_original_base64":(STANDARD.encode(norito::encode_canonical(&app).unwrap())),"enrollment_policy_original_base64":(STANDARD.encode(norito::encode_canonical(&enrollment).unwrap()))})
        };
        let runtime = norito::json!({"schema":("test.unselected-wallet-runtime.v1"),"version":(1),"scheme_id":(hex::encode(scheme.scheme_id())),"scheme_original_base64":(STANDARD.encode(scheme.to_canonical_bytes().unwrap())),"asset_original_base64":(STANDARD.encode(norito::encode_canonical(&asset).unwrap())),"enrollment_certificate_original_base64":(STANDARD.encode(enrollment_certificate.to_canonical_bytes().unwrap())),"artifact_signer_certificate_original_base64":(STANDARD.encode(artifact_certificate.to_canonical_bytes().unwrap())),"artifact_manifest_original_base64":(STANDARD.encode(manifest.to_canonical_bytes().unwrap())),"regulatory_policy_original_base64":(STANDARD.encode(norito::encode_canonical(&KagemushaWalletRegulatoryPolicyV1::default()).unwrap())),"challenge_lifetime_ms":(120000),"android":(platform(false)),"apple":(platform(true))});
        let ledger = norito::json!({"toriiUrl":("https://ledger.example"),"networkId":(native.network_id().to_string()),"networkPrefix":(369),"chainId":(native.chain_id()),"irohaSourceCommit":("77".repeat(20)),"irohaBuildSha256":("88".repeat(32))});
        let validators:Vec<_>=epoch.committee.iter().map(|member|norito::json!({"peerId":(member.validator.public_key().to_string()),"directToriiUrl":("https://test.invalid"),"nodeFingerprint":("11".repeat(32)),"buildFingerprint":("22".repeat(32)),"configFingerprint":("33".repeat(32))})).collect();
        let genesis_key = native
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
        let consensus = norito::json!({"mode":(if epoch.mode.is_permissioned() { "permissioned" } else { "npos" }),"protocolVersion":(1),"networkId":(native.network_id().to_string()),"genesisBlockHash":(hex::encode(native.genesis().hash().as_ref())),"signedGenesisSha256":(hex::encode(BlobV1::of(&genesis).sha256)),"genesisPublicKey":(genesis_key),"validators":(validators)});
        Self {
            key: KeyPair::from_seed(vec![14; 32], Algorithm::Ed25519),
            app: norito::json!({"ledger":(ledger),"consensus":(consensus)}),
            runtime,
            genesis,
            scheme,
        }
    }
    /// Replace the signed runtime's Android enrollment policy platform, keeping its digest pin
    /// consistent, so a genuinely signed release can select it.
    fn set_android_platform(&mut self, platform: KagemushaWalletEnrollmentPlatformV1) {
        let scheme = self.scheme.scheme_id();
        let android = object_mut(object_mut(&mut self.runtime).get_mut("android").unwrap());
        let original = STANDARD
            .decode(
                android["enrollment_policy_original_base64"]
                    .as_str()
                    .unwrap(),
            )
            .unwrap();
        let mut policy =
            KagemushaWalletEnrollmentPolicyV1::decode_canonical(&original, &scheme).unwrap();
        policy.platform = platform;
        android.insert(
            "enrollment_policy_original_base64".into(),
            Value::String(STANDARD.encode(norito::encode_canonical(&policy).unwrap())),
        );
        android.insert(
            "enrollment_policy_hex".into(),
            Value::String(hex::encode(policy.policy_digest().unwrap())),
        );
    }
}
/// The app identity both platform policies name. The team prefix is a placeholder.
const APP_NAME: &str = "org.example.wallet";
const APPLE_APP_ID: &str = "AB12CD34EF.org.example.wallet";
/// Public component DATA; this root never qualifies a physical device.
const SESSION_ROOT: &[u8] = b"public component root DER placeholder";
fn session_key(index: u8) -> KeyPair {
    KeyPair::from_seed(vec![150 + index; 32], Algorithm::Ed25519)
}

mod boi_tests;
mod universal_tests;
