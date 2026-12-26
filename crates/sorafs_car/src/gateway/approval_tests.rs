//! Shared gateway approval validation preserves exact bytes and refuses substitutions.

use super::*;
use ed25519_dalek::{Signer as _, SigningKey};
use sorafs_manifest::{CouncilSignature, DagCodecId, ManifestBuilder, ManifestV1, PinPolicy};

fn object<const N: usize>(entries: [(&str, Value); N]) -> Value {
    Value::Object(
        entries
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    )
}

pub(in crate::gateway) fn fixture() -> (ManifestV1, Value) {
    let key = SigningKey::from_bytes(&[0x51; 32]);
    let mut manifest = ManifestBuilder::new()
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
    let unsigned_digest = manifest.digest().unwrap();
    manifest
        .governance
        .council_signatures
        .push(CouncilSignature {
            signer: key.verifying_key().to_bytes(),
            signature: key.sign(unsigned_digest.as_bytes()).to_bytes().to_vec(),
        });
    let digest = manifest.digest().unwrap();
    assert_ne!(digest, unsigned_digest);
    let envelope = object([
        ("manifest", Value::from("manifest.to")),
        (
            "manifest_blake3",
            Value::from(hex::encode(digest.as_bytes())),
        ),
        (
            "chunk_digest_sha3_256",
            Value::from(hex::encode(manifest.chunk_digest_sha3_256)),
        ),
        ("profile", Value::from("sorafs.sf1@1.0.0")),
        (
            "profile_aliases",
            Value::Array(vec![Value::from("sorafs.sf1@1.0.0")]),
        ),
        (
            "signatures",
            Value::Array(vec![object([
                ("algorithm", Value::from("ed25519")),
                (
                    "signer",
                    Value::from(hex::encode(key.verifying_key().to_bytes())),
                ),
                (
                    "signature",
                    Value::from(hex::encode(key.sign(digest.as_bytes()).to_bytes())),
                ),
            ])]),
        ),
    ]);
    (manifest, envelope)
}

#[test]
fn exact_bytes_and_signed_content_bindings_survive_base64_validation() {
    let (manifest, envelope) = fixture();
    let bytes = format!("  {}\n", norito::json::to_string_pretty(&envelope).unwrap()).into_bytes();
    let digest = manifest.digest().unwrap();
    let parsed = verify_manifest_approval_envelope(&bytes).unwrap();
    assert_eq!(parsed.manifest_digest(), digest.as_bytes());
    assert_eq!(parsed.chunk_digest(), &manifest.chunk_digest_sha3_256);
    assert_eq!(parsed.profile(), "sorafs.sf1@1.0.0");
    assert_eq!(
        decode_manifest_approval_envelope(
            &STANDARD.encode(&bytes),
            digest.as_bytes(),
            &manifest.chunk_digest_sha3_256,
            parsed.profile()
        )
        .unwrap(),
        bytes
    );
    for (manifest_digest, chunk_digest, profile) in [
        ([0xBB; 32], manifest.chunk_digest_sha3_256, parsed.profile()),
        (*digest.as_bytes(), [0xCC; 32], parsed.profile()),
        (*digest.as_bytes(), manifest.chunk_digest_sha3_256, "sf1"),
    ] {
        assert!(
            validate_manifest_approval_envelope(&bytes, &manifest_digest, &chunk_digest, profile)
                .is_err()
        );
    }
}

#[test]
fn byte_and_base64_limits_are_enforced_before_parsing() {
    let (manifest, envelope) = fixture();
    let mut bytes = norito::json::to_vec(&envelope).unwrap();
    bytes.resize(MAX_GATEWAY_APPROVAL_ENVELOPE_BYTES, b' ');
    let encoded = STANDARD.encode(&bytes);
    assert_eq!(
        encoded.len(),
        super::super::MAX_MANIFEST_ENVELOPE_BASE64_BYTES
    );
    let digest = manifest.digest().unwrap();
    assert_eq!(
        decode_manifest_approval_envelope(
            &encoded,
            digest.as_bytes(),
            &manifest.chunk_digest_sha3_256,
            "sorafs.sf1@1.0.0"
        )
        .unwrap(),
        bytes
    );
    bytes.push(b' ');
    assert!(
        verify_manifest_approval_envelope(&bytes)
            .unwrap_err()
            .contains("fit the gateway header")
    );
    for bad in [
        String::new(),
        format!("{encoded} "),
        STANDARD.encode(&bytes),
        "not-base64!?".into(),
    ] {
        assert!(
            decode_manifest_approval_envelope(
                &bad,
                digest.as_bytes(),
                &manifest.chunk_digest_sha3_256,
                "sorafs.sf1@1.0.0"
            )
            .is_err()
        );
    }
    for bad in [
        Vec::new(),
        b"not-an-envelope".to_vec(),
        manifest.encode().unwrap(),
    ] {
        assert!(verify_manifest_approval_envelope(&bad).is_err());
    }
}

#[test]
fn canonical_schema_profile_and_signature_cannot_be_substituted() {
    let (manifest, envelope) = fixture();
    for (name, replacement) in [
        ("profile", Value::from("sf1")),
        ("manifest", Value::from(" manifest.to")),
        ("manifest_blake3", Value::from("ab".repeat(32))),
        ("unknown", Value::from(true)),
        ("profile_aliases", Value::Array(vec![Value::from("sf1")])),
        ("signatures", Value::Array(vec![])),
    ] {
        let mut bad = envelope.clone();
        bad.as_object_mut()
            .unwrap()
            .insert(name.into(), replacement);
        assert!(
            verify_manifest_approval_envelope(&norito::json::to_vec(&bad).unwrap()).is_err(),
            "accepted {name}"
        );
    }
    for replacement in [
        vec![0; 64],
        manifest.governance.council_signatures[0].signature.clone(),
    ] {
        let mut bad = envelope.clone();
        bad.get_mut("signatures").unwrap().as_array_mut().unwrap()[0]
            .as_object_mut()
            .unwrap()
            .insert("signature".into(), Value::from(hex::encode(replacement)));
        assert!(verify_manifest_approval_envelope(&norito::json::to_vec(&bad).unwrap()).is_err());
    }
}

#[test]
fn distinct_ordered_signers_are_required() {
    let (manifest, mut envelope) = fixture();
    let key = SigningKey::from_bytes(&[0x52; 32]);
    let digest = manifest.digest().unwrap();
    let signatures = envelope
        .get_mut("signatures")
        .unwrap()
        .as_array_mut()
        .unwrap();
    signatures.push(object([
        ("algorithm", Value::from("ed25519")),
        (
            "signer",
            Value::from(hex::encode(key.verifying_key().to_bytes())),
        ),
        (
            "signature",
            Value::from(hex::encode(key.sign(digest.as_bytes()).to_bytes())),
        ),
    ]));
    signatures.sort_by(|a, b| a["signer"].as_str().cmp(&b["signer"].as_str()));
    verify_manifest_approval_envelope(&norito::json::to_vec(&envelope).unwrap()).unwrap();
    envelope
        .get_mut("signatures")
        .unwrap()
        .as_array_mut()
        .unwrap()
        .reverse();
    assert!(
        verify_manifest_approval_envelope(&norito::json::to_vec(&envelope).unwrap())
            .unwrap_err()
            .contains("distinct and ordered")
    );
    let signatures = envelope
        .get_mut("signatures")
        .unwrap()
        .as_array_mut()
        .unwrap();
    signatures[1] = signatures[0].clone();
    assert!(
        verify_manifest_approval_envelope(&norito::json::to_vec(&envelope).unwrap())
            .unwrap_err()
            .contains("distinct and ordered")
    );
}
