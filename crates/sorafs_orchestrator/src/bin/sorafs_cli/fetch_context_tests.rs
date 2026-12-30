//! Canonical CLI context keeps root CIDs and approved evidence separate from manifests.

use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use sorafs_manifest::{DagCodecId, ManifestBuilder, ManifestV1, PinPolicy, chunker_registry};

fn object(fields: impl IntoIterator<Item = (&'static str, Value)>) -> Value {
    Value::Object(
        fields
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    )
}

fn signed_approval(manifest: &ManifestV1) -> String {
    use iroha_crypto::{Algorithm, KeyPair, Signature};
    let key = KeyPair::try_from_seed(vec![0x67; 32], Algorithm::Ed25519).unwrap();
    let digest = manifest.digest().unwrap();
    let signature = Signature::try_new(key.private_key(), digest.as_bytes()).unwrap();
    let entry = object([
        ("algorithm", Value::from("ed25519")),
        (
            "signer",
            Value::from(hex::encode(key.public_key().try_to_bytes().unwrap().1)),
        ),
        ("signature", Value::from(hex::encode(signature.payload()))),
    ]);
    let value = object([
        (
            "manifest_blake3",
            Value::from(hex::encode(digest.as_bytes())),
        ),
        (
            "chunk_digest_sha3_256",
            Value::from(hex::encode(manifest.chunk_digest_sha3_256)),
        ),
        ("profile", Value::from("sorafs.sf1@1.0.0")),
        ("signatures", Value::Array(vec![entry])),
    ]);
    STANDARD.encode(format!(
        " {}\n",
        norito::json::to_string_pretty(&value).unwrap()
    ))
}

fn fixture() -> (ManifestV1, String, Value) {
    let manifest = ManifestBuilder::new()
        .root_cid(sorafs_manifest::canonical_manifest_root_cid([0xA1; 32]))
        .dag_codec(DagCodecId(chunker_registry::MANIFEST_DAG_CODEC))
        .chunking_from_registry(chunker_registry::default_descriptor().id)
        .chunk_digest_sha3_256([0xA2; 32])
        .por_root([0xA3; 32])
        .content_length(1024)
        .car_digest([0xA4; 32])
        .car_size(2048)
        .pin_policy(PinPolicy::default())
        .build()
        .unwrap();
    let id = hex::encode(manifest.digest().unwrap().as_bytes());
    let report = object([
        (
            "manifest_b64",
            Value::from(STANDARD.encode(manifest.encode().unwrap())),
        ),
        // This old report field is a digest, never a root CID or approval.
        ("manifest_id_hex", Value::from(id.clone())),
    ]);
    (manifest, id, report)
}

#[test]
fn manifest_report_derives_cid_without_inventing_council_evidence() {
    let (manifest, id, report) = fixture();
    let config = gateway_config(
        &id,
        "sorafs.sf1@1.0.0",
        &[0xA2; 32],
        None,
        None,
        Some(&report),
    )
    .unwrap();
    assert!(config.manifest_envelope_b64.is_none());
    assert_eq!(
        config.expected_manifest_cid_hex,
        Some(hex::encode(&manifest.root_cid))
    );
    assert_ne!(
        config.expected_manifest_cid_hex.as_deref(),
        Some(id.as_str())
    );
    let explicit = signed_approval(&manifest);
    let config = gateway_config(
        &id,
        "sorafs.sf1@1.0.0",
        &[0xA2; 32],
        Some(&explicit),
        None,
        Some(&report),
    )
    .unwrap();
    assert_eq!(config.manifest_envelope_b64, Some(explicit));
}

#[test]
fn explicit_cid_accepts_only_canonical_36_byte_layout() {
    let (manifest, id, _) = fixture();
    let cid = hex::encode(&manifest.root_cid);
    let config =
        gateway_config(&id, "sorafs.sf1@1.0.0", &[0xA2; 32], None, Some(&cid), None).unwrap();
    assert_eq!(config.expected_manifest_cid_hex, Some(cid.clone()));
    let mut malformed = manifest.root_cid;
    malformed[0] = 0;
    for invalid in [
        id.clone(),
        cid.to_ascii_uppercase(),
        format!(" {cid}"),
        hex::encode(malformed),
    ] {
        assert!(
            gateway_config(
                &id,
                "sorafs.sf1@1.0.0",
                &[0xA2; 32],
                None,
                Some(&invalid),
                None
            )
            .is_err(),
            "accepted {invalid}"
        );
    }
}

#[test]
fn manifest_report_must_bind_digest_profile_and_supplied_cid() {
    let (_, id, report) = fixture();
    assert!(
        gateway_config(
            &"11".repeat(32),
            "sorafs.sf1@1.0.0",
            &[0xA2; 32],
            None,
            None,
            Some(&report)
        )
        .unwrap_err()
        .contains("digest")
    );
    assert!(
        gateway_config(&id, "sf1", &[0xA2; 32], None, None, Some(&report))
            .unwrap_err()
            .contains("chunker")
    );
    let other_cid = hex::encode(sorafs_manifest::canonical_manifest_root_cid([0xF1; 32]));
    assert!(
        gateway_config(
            &id,
            "sorafs.sf1@1.0.0",
            &[0xA2; 32],
            None,
            Some(&other_cid),
            Some(&report)
        )
        .unwrap_err()
        .contains("differs")
    );
    let malformed = object([(
        "manifest_b64",
        Value::from(STANDARD.encode(b"invalid manifest")),
    )]);
    assert!(
        gateway_config(
            &id,
            "sorafs.sf1@1.0.0",
            &[0xA2; 32],
            None,
            None,
            Some(&malformed)
        )
        .is_err()
    );
    let missing = object([("manifest_id_hex", Value::from(id.clone()))]);
    assert!(
        gateway_config(
            &id,
            "sorafs.sf1@1.0.0",
            &[0xA2; 32],
            None,
            None,
            Some(&missing)
        )
        .is_err()
    );
    assert!(
        gateway_config(
            &id,
            "sorafs.sf1@1.0.0",
            &[0x99; 32],
            None,
            None,
            Some(&report)
        )
        .unwrap_err()
        .contains("chunk digest")
    );
}

#[test]
fn explicit_approval_binds_the_requested_manifest_and_chunk_plan() {
    let (manifest, id, _) = fixture();
    let approval = signed_approval(&manifest);
    let config = gateway_config(
        &id,
        "sorafs.sf1@1.0.0",
        &[0xA2; 32],
        Some(&approval),
        None,
        None,
    )
    .unwrap();
    assert_eq!(
        config.manifest_envelope_b64.as_deref(),
        Some(approval.as_str())
    );
    for (id, profile, chunk_digest) in [
        ("12".repeat(32), "sorafs.sf1@1.0.0", [0xA2; 32]),
        (id.clone(), "sf1", [0xA2; 32]),
        (id.clone(), "sorafs.sf1@1.0.0", [0x99; 32]),
    ] {
        assert!(gateway_config(&id, profile, &chunk_digest, Some(&approval), None, None).is_err());
    }
    let raw_manifest = STANDARD.encode(manifest.encode().unwrap());
    assert!(
        gateway_config(
            &id,
            "sorafs.sf1@1.0.0",
            &[0xA2; 32],
            Some(&raw_manifest),
            None,
            None
        )
        .is_err()
    );
    let mut tampered = STANDARD.decode(&approval).unwrap();
    let mut value: Value = norito::json::from_slice(&tampered).unwrap();
    value.get_mut("signatures").unwrap().as_array_mut().unwrap()[0]
        .as_object_mut()
        .unwrap()
        .insert("signature".into(), Value::from("00".repeat(64)));
    tampered = norito::json::to_vec(&value).unwrap();
    assert!(
        gateway_config(
            &id,
            "sorafs.sf1@1.0.0",
            &[0xA2; 32],
            Some(&STANDARD.encode(tampered)),
            None,
            None
        )
        .is_err()
    );
}
