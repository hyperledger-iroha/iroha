//! Regenerate the SoraFS pin registry snapshot from the integration fixture.
#[path = "../tests/common/pin_registry_fixture.rs"]
mod fixture;
#[path = "../tests/common/native_genesis.rs"]
mod native_genesis;

use std::{error::Error, fs, path::Path};

fn snapshot_bytes() -> Result<Vec<u8>, Box<dyn Error>> {
    let mut bytes = norito::json::to_vec_pretty(&fixture::generate_snapshot())?;
    bytes.push(b'\n');
    Ok(bytes)
}

fn main() -> Result<(), Box<dyn Error>> {
    let bytes = snapshot_bytes()?;
    fs::write(
        Path::new(env!("CARGO_MANIFEST_DIR")).join(fixture::FIXTURE_PATH),
        &bytes,
    )?;
    std::io::Write::write_all(&mut std::io::stdout().lock(), &bytes)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::fixture::{
        alias_binding_for, alice, build_envelope, completion_anchor, council_keypair,
        default_chunk_digest, default_chunker, default_content_length, default_digest,
        default_policy, make_state, manifest_fixture, next_block_header_at, root_cid_for_manifest,
    };
    use iroha_crypto::Signature;
    use iroha_data_model::sorafs::pin_registry::PinManifestRecord;
    use iroha_model_base::metadata::Metadata;
    use norito::{json, json::Value};
    use sorafs_manifest::pin_registry::{
        AliasProofBundleV1, verify_alias_proof_bundle_untrusted_signers,
    };
    fn test_manifest_record() -> PinManifestRecord {
        PinManifestRecord::new(
            default_digest(),
            root_cid_for_manifest(default_digest()),
            default_chunker(),
            default_chunk_digest(),
            manifest_fixture(0xAA).por_root,
            default_content_length(),
            default_policy(),
            alice(),
            5,
            None,
            None,
            Metadata::default(),
        )
    }
    #[test]
    fn generated_snapshot_matches_the_checked_in_bytes() {
        let expected = include_bytes!("../tests/fixtures/sorafs_pin_registry/snapshot.json");
        assert_eq!(
            super::snapshot_bytes().expect("encode snapshot"),
            expected.as_slice()
        );
    }

    #[test]
    fn completion_anchor_survives_da_hydration() {
        let state = make_state();
        let body = state
            .block_by_height(std::num::NonZeroUsize::MIN)
            .expect("read committed history")
            .expect("height-one anchor body");
        assert_eq!(*body.hash().as_ref(), completion_anchor(&state).block_hash);
        let _block = state
            .try_block(next_block_header_at(&state, 5_000))
            .expect("hydrate DA indexes");
    }

    #[test]
    fn alias_binding_uses_checked_signature_and_verifies() {
        let council_keys = council_keypair();
        let binding = alias_binding_for(default_digest(), "sora", "docs", 12, 36, &council_keys);
        let bundle: AliasProofBundleV1 =
            norito::decode_from_bytes(&binding.proof).expect("decode alias proof bundle");
        verify_alias_proof_bundle_untrusted_signers(&bundle)
            .expect("checked alias proof signature integrity should verify");
    }
    #[test]
    fn council_envelope_uses_checked_signature_and_verifies() {
        let keypair = council_keypair();
        let record = test_manifest_record();
        let envelope = build_envelope(&record, &keypair);
        let value: Value = json::from_slice(&envelope).expect("parse council envelope json");
        let map = match value {
            Value::Object(map) => map,
            other => panic!("council envelope should be a JSON object, got {other:?}"),
        };
        let signatures = match map.get("signatures").expect("signatures field") {
            Value::Array(signatures) => signatures,
            other => panic!("signatures field should be an array, got {other:?}"),
        };
        let signature_entry = match signatures.first().expect("one signature entry") {
            Value::Object(entry) => entry,
            other => panic!("signature entry should be an object, got {other:?}"),
        };
        let signature_hex = match signature_entry.get("signature").expect("signature field") {
            Value::String(signature_hex) => signature_hex,
            other => panic!("signature field should be a string, got {other:?}"),
        };
        let signature_bytes = hex::decode(signature_hex).expect("signature hex");
        let signature = Signature::try_from_bytes(&signature_bytes)
            .expect("council envelope signature is non-empty and nonzero");
        signature
            .verify(keypair.public_key(), record.digest.as_bytes())
            .expect("checked council envelope signature should verify");
    }
}
