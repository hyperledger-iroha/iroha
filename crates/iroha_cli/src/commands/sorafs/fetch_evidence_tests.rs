//! Fetch evidence rejects encrypted payloads and preserves the exact approval bytes.

use super::*;
use iroha_crypto::{Algorithm, KeyPair, Signature};
use norito::json::Value;
use sorafs_manifest::{CouncilSignature, DagCodecId, ManifestBuilder, PinPolicy, chunker_registry};
use std::io::Write as _;
use tempfile::NamedTempFile;

fn object(fields: impl IntoIterator<Item = (&'static str, Value)>) -> Value {
    Value::Object(
        fields
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    )
}

fn fixture() -> (ManifestV1, Value) {
    let key = KeyPair::try_from_seed(vec![0x51; 32], Algorithm::Ed25519).unwrap();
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
            signer: key
                .public_key()
                .try_to_bytes()
                .unwrap()
                .1
                .try_into()
                .unwrap(),
            signature: Signature::try_new(key.private_key(), unsigned_digest.as_bytes())
                .unwrap()
                .payload()
                .to_vec(),
        });
    let digest = manifest.digest().unwrap();
    assert_ne!(digest, unsigned_digest);
    let signature = Signature::try_new(key.private_key(), digest.as_bytes()).unwrap();
    let entry = object([
        ("algorithm", Value::from("ed25519")),
        (
            "signer",
            Value::from(hex::encode(key.public_key().try_to_bytes().unwrap().1)),
        ),
        (
            "signer_multihash",
            Value::from(key.public_key().to_string()),
        ),
        ("signature", Value::from(hex::encode(signature.payload()))),
    ]);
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
        ("signatures", Value::Array(vec![entry])),
    ]);
    (manifest, envelope)
}

#[test]
fn loader_preserves_exact_json_bytes_and_final_digest_signatures() {
    let (manifest, envelope) = fixture();
    // Whitespace is deliberately retained because approval hashes the raw file.
    let bytes = format!("  {}\n", norito::json::to_string_pretty(&envelope).unwrap()).into_bytes();
    let mut file = NamedTempFile::new().unwrap();
    file.write_all(&bytes).unwrap();
    let encoded = load_manifest_envelope(file.path(), &manifest).unwrap();
    assert_eq!(STANDARD.decode(encoded).unwrap(), bytes);
    let mut wrong_manifest = manifest.clone();
    wrong_manifest.content_length += 1;
    assert!(
        load_manifest_envelope(file.path(), &wrong_manifest)
            .unwrap_err()
            .to_string()
            .contains("manifest_blake3")
    );
}

#[test]
fn loader_rejects_hybrid_payload_and_raw_manifest_formats() {
    use iroha_crypto::HybridKeyPair;
    use rand::{SeedableRng as _, rngs::StdRng};
    use sorafs_manifest::hybrid_envelope::encrypt_payload;
    let (manifest, _) = fixture();
    let mut rng = StdRng::seed_from_u64(7);
    let keys = HybridKeyPair::generate(&mut rng).unwrap();
    let encrypted = encrypt_payload(
        b"manifest",
        b"sorafs:manifest:test",
        keys.public(),
        &mut rng,
    )
    .unwrap();
    for bytes in [
        norito::to_bytes(&encrypted).unwrap(),
        manifest.encode().unwrap(),
    ] {
        let mut file = NamedTempFile::new().unwrap();
        file.write_all(&bytes).unwrap();
        assert!(
            load_manifest_envelope(file.path(), &manifest)
                .unwrap_err()
                .to_string()
                .contains("council-approval JSON")
        );
    }
}

#[test]
fn loader_bounds_file_before_json_parsing() {
    let (manifest, _) = fixture();
    let file = NamedTempFile::new().unwrap();
    assert!(
        load_manifest_envelope(file.path(), &manifest)
            .unwrap_err()
            .to_string()
            .contains("1..=")
    );
    // A sparse large file must hit the small read limit, not allocate its size.
    file.as_file().set_len(1024 * 1024 * 1024).unwrap();
    assert!(
        load_manifest_envelope(file.path(), &manifest)
            .unwrap_err()
            .to_string()
            .contains("fit the gateway header")
    );
}

#[test]
fn approval_validation_rejects_wrong_binding_and_invalid_signatures() {
    let (manifest, valid) = fixture();
    for (name, value) in [
        ("manifest_blake3", Value::from("ab".repeat(32))),
        ("chunk_digest_sha3_256", Value::from("ab".repeat(32))),
        ("profile", Value::from("sf1")),
        ("manifest", Value::from(" manifest.to")),
        ("signatures", Value::Array(Vec::new())),
        ("profile_aliases", Value::Array(vec![Value::from("sf1")])),
        ("unknown", Value::from(true)),
    ] {
        let mut bad = valid.clone();
        bad.as_object_mut().unwrap().insert(name.into(), value);
        assert!(
            validate_manifest_envelope(&norito::json::to_vec(&bad).unwrap(), &manifest).is_err(),
            "accepted {name}"
        );
    }
    for (name, value) in [
        ("algorithm", Value::from("Ed25519")),
        ("signer", Value::from("00".repeat(32))),
        ("signature", Value::from("00".repeat(64))),
        ("signer_multihash", Value::from("wrong-key")),
        ("unknown", Value::from(true)),
    ] {
        let mut bad = valid.clone();
        bad.get_mut("signatures").unwrap().as_array_mut().unwrap()[0]
            .as_object_mut()
            .unwrap()
            .insert(name.into(), value);
        assert!(
            validate_manifest_envelope(&norito::json::to_vec(&bad).unwrap(), &manifest).is_err(),
            "accepted signature {name}"
        );
    }
    let mut old_signature = valid.clone();
    old_signature
        .get_mut("signatures")
        .unwrap()
        .as_array_mut()
        .unwrap()[0]
        .as_object_mut()
        .unwrap()
        .insert(
            "signature".into(),
            Value::from(hex::encode(
                &manifest.governance.council_signatures[0].signature,
            )),
        );
    assert!(
        validate_manifest_envelope(&norito::json::to_vec(&old_signature).unwrap(), &manifest)
            .unwrap_err()
            .to_string()
            .contains("final manifest digest")
    );
    let mut repeated = valid;
    let entries = repeated
        .get_mut("signatures")
        .unwrap()
        .as_array_mut()
        .unwrap();
    entries.push(entries[0].clone());
    assert!(
        validate_manifest_envelope(&norito::json::to_vec(&repeated).unwrap(), &manifest)
            .unwrap_err()
            .to_string()
            .contains("distinct and ordered")
    );
}

#[test]
fn cid_default_and_override_are_exact_manifest_root_not_digest() {
    let (manifest, _) = fixture();
    let cid = hex::encode(&manifest.root_cid);
    assert_eq!(cid.len(), 72);
    assert_eq!(resolve_manifest_root_cid(&manifest, None).unwrap(), cid);
    assert_eq!(
        resolve_manifest_root_cid(&manifest, Some(&cid)).unwrap(),
        cid
    );
    for invalid in [
        hex::encode(manifest.digest().unwrap().as_bytes()),
        cid.to_ascii_uppercase(),
        format!(" {cid}"),
        hex::encode(sorafs_manifest::canonical_manifest_root_cid([0xA5; 32])),
    ] {
        assert!(resolve_manifest_root_cid(&manifest, Some(&invalid)).is_err());
    }
    let mut malformed = manifest;
    malformed.root_cid[0] = 0;
    assert!(resolve_manifest_root_cid(&malformed, None).is_err());
}
