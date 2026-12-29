//! Utility to print the expected `SoraFS` pin registry snapshot fixture.

use std::{convert::TryInto, error::Error, fs, path::PathBuf};

use iroha_core::{smartcontracts::Execute, state::WorldReadOnly};
use iroha_crypto::{KeyPair, Signature};
#[cfg(test)]
use iroha_data_model::metadata::Metadata;
use iroha_data_model::{
    isi::sorafs::{
        ApprovePinManifest, BindManifestAlias, CompleteReplicationOrder, IssueReplicationOrder,
        RegisterPinManifest,
    },
    sorafs::{
        capacity::ProviderId,
        pin_registry::{
            ManifestAliasBinding, ManifestAliasId, ManifestDigest, PinManifestRecord,
            ReplicationOrderId,
        },
    },
};
use mv::storage::StorageReadOnly;
use norito::{json, json::Value, to_bytes};
#[cfg(test)]
use sorafs_manifest::pin_registry::verify_alias_proof_bundle;
use sorafs_manifest::{
    AliasBindingV1, CouncilSignature,
    pin_registry::{AliasProofBundleV1, alias_merkle_root, alias_proof_signature_digest},
};

#[path = "../tests/common/pin_registry_fixture.rs"]
mod pin_registry_fixture;
use pin_registry_fixture::{
    alice, block_header, bootstrap_sorafs, checked_ed25519_public_key_bytes, chunk_digest_for_seed,
    completion_anchor, completion_authority, council_keypair, default_digest,
    fixture_seed_for_digest, make_state, manifest_fixture_with_chunk_digest, replication_order,
    root_cid_for_manifest, seed_completion_anchor, snapshot_json,
};
#[cfg(test)]
use pin_registry_fixture::{
    default_chunker, default_content_length, default_policy, manifest_fixture,
};

const FIXTURE_PATH: &str = "crates/iroha_core/tests/fixtures/sorafs_pin_registry/snapshot.json";

fn main() -> Result<(), Box<dyn Error>> {
    let state = make_state();
    seed_completion_anchor(&state);
    let mut block = state.block(block_header(2));
    let mut tx = block.transaction();
    bootstrap_sorafs(&mut tx);

    let digest = default_digest();
    let chunk_digest = chunk_digest_for_seed(0xAA);
    let council_keys = council_keypair();

    register_and_approve(&mut tx, digest, chunk_digest, &council_keys)?;

    let alias_binding = alias_binding_for(digest, "sora", "docs", 12, 36, &council_keys)?;
    BindManifestAlias {
        digest,
        binding: alias_binding.clone(),
        bound_epoch: 12,
        expiry_epoch: 36,
    }
    .execute(&alice(), &mut tx)?;

    let providers = [
        ProviderId::new([0x51; 32]),
        ProviderId::new([0x52; 32]),
        ProviderId::new([0x53; 32]),
    ];
    let order_id = ReplicationOrderId::new([0x44; 32]);
    let order_struct = replication_order(order_id, digest, &providers, 3);
    let order_payload = norito::to_bytes(&order_struct)?;
    IssueReplicationOrder {
        order_id,
        order_payload,
        issued_epoch: 20,
        deadline_epoch: 28,
    }
    .execute(&alice(), &mut tx)?;

    for provider_id in providers {
        CompleteReplicationOrder {
            order_id,
            provider_id,
            completion_epoch: 25,
            expected_authority: completion_authority(&alice()),
            expected_assignment_revision: 1,
            finalized_anchor: completion_anchor(),
        }
        .execute(&alice(), &mut tx)?;
    }

    tx.apply();
    block.commit()?;

    let view = state.view();
    let world = view.world();

    let manifest = world.pin_manifests().get(&digest).expect("manifest stored");
    let alias_id = ManifestAliasId::from(&alias_binding);
    let alias_record = world
        .manifest_aliases()
        .get(&alias_id)
        .expect("alias stored");
    let order_record = world
        .replication_orders()
        .get(&order_id)
        .expect("order stored");

    let snapshot = snapshot_json(manifest, alias_record, order_record);
    let pretty = json::to_string_pretty(&snapshot)?;
    fs::write(PathBuf::from(FIXTURE_PATH), format!("{pretty}\n"))?;
    println!("{pretty}");
    Ok(())
}

fn register_and_approve(
    tx: &mut iroha_core::state::StateTransaction<'_, '_>,
    digest: ManifestDigest,
    chunk_digest: [u8; 32],
    council_keys: &KeyPair,
) -> Result<(), iroha_crypto::Error> {
    let seed = fixture_seed_for_digest(digest);
    let manifest = manifest_fixture_with_chunk_digest(seed, chunk_digest);
    assert_eq!(
        ManifestDigest::from_manifest(&manifest).expect("digest registration fixture"),
        digest,
        "registration helper chunk digest must match the fixture digest"
    );
    RegisterPinManifest {
        manifest_payload: manifest.encode().expect("encode registration fixture"),
        submitted_epoch: 5,
        alias: None,
        successor_of: None,
    }
    .execute(&alice(), tx)
    .expect("register manifest");

    let stored = tx
        .world()
        .pin_manifests()
        .get(&digest)
        .expect("manifest stored")
        .clone();
    tx.gov.sorafs_pin_policy.require_council_signatures = true;
    tx.gov.sorafs_pin_policy.approval_quorum = 1;
    tx.gov.sorafs_pin_policy.approval_signers =
        vec![iroha_config::parameters::actual::SorafsPinApprovalSigner {
            signer_id: "council-a".to_owned(),
            public_key: council_keys.public_key().clone(),
            valid_from_block_height: 0,
            revoked_at_block_height: None,
        }];
    let envelope = build_envelope(&stored, council_keys)?;

    ApprovePinManifest {
        digest,
        approved_epoch: 5,
        council_envelope: Some(envelope),
        council_envelope_digest: None,
    }
    .execute(&alice(), tx)
    .expect("approve manifest");
    Ok(())
}

fn alias_binding_for(
    digest: ManifestDigest,
    namespace: &str,
    name: &str,
    bound_at: u64,
    expiry_epoch: u64,
    council_keys: &KeyPair,
) -> Result<ManifestAliasBinding, iroha_crypto::Error> {
    let binding_payload = AliasBindingV1 {
        alias: format!("{namespace}/{name}"),
        manifest_cid: root_cid_for_manifest(digest).as_bytes().to_vec(),
        bound_at,
        expiry_epoch,
    };

    let merkle_path: Vec<[u8; 32]> = Vec::new();
    let registry_root =
        alias_merkle_root(&binding_payload, &merkle_path).expect("compute alias proof merkle root");

    let generated_at_unix = 1_700_000_000;
    let expires_at_unix = generated_at_unix + 86_400;

    let mut bundle = AliasProofBundleV1 {
        binding: binding_payload,
        registry_root,
        registry_height: bound_at,
        generated_at_unix,
        expires_at_unix,
        merkle_path,
        council_signatures: Vec::new(),
    };

    let digest = alias_proof_signature_digest(&bundle);
    let signature = Signature::try_new(council_keys.private_key(), digest.as_ref())?;
    let public_bytes = checked_ed25519_public_key_bytes(council_keys, "alias council public key");
    let signer: [u8; 32] = public_bytes
        .try_into()
        .expect("ed25519 public key must contain 32 bytes");

    bundle.council_signatures.push(CouncilSignature {
        signer,
        signature: signature.payload().to_vec(),
    });

    let proof = to_bytes(&bundle).expect("encode alias proof bundle");
    Ok(ManifestAliasBinding {
        name: name.to_owned(),
        namespace: namespace.to_owned(),
        proof,
    })
}

fn build_envelope(
    record: &PinManifestRecord,
    keypair: &KeyPair,
) -> Result<Vec<u8>, iroha_crypto::Error> {
    let mut sig_entry = json::Map::new();
    let signature = Signature::try_new(keypair.private_key(), record.digest.as_bytes())?;
    let public_bytes_hex = hex::encode(checked_ed25519_public_key_bytes(
        keypair,
        "pin fixture signer public key",
    ));
    sig_entry.insert("algorithm".into(), Value::from("ed25519"));
    sig_entry.insert("signer".into(), Value::from(public_bytes_hex));
    sig_entry.insert(
        "signature".into(),
        Value::from(hex::encode(signature.payload())),
    );
    sig_entry.insert(
        "signer_multihash".into(),
        Value::from(keypair.public_key().to_string()),
    );

    let mut envelope = json::Map::new();
    envelope.insert(
        "chunk_digest_sha3_256".into(),
        Value::from(hex::encode(record.chunk_digest_sha3_256)),
    );
    envelope.insert(
        "manifest_blake3".into(),
        Value::from(hex::encode(record.digest.as_bytes())),
    );
    envelope.insert("profile".into(), Value::from(record.chunker.to_handle()));
    envelope.insert(
        "signatures".into(),
        Value::Array(vec![Value::Object(sig_entry)]),
    );

    let mut serialized = json::to_vec_pretty(&Value::Object(envelope)).expect("serialize envelope");
    serialized.push(b'\n');
    Ok(serialized)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_manifest_record() -> PinManifestRecord {
        PinManifestRecord::new(
            default_digest(),
            root_cid_for_manifest(default_digest()),
            default_chunker(),
            chunk_digest_for_seed(0xAA),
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
    fn alias_binding_uses_checked_signature_and_verifies() {
        let council_keys = council_keypair();
        let binding = alias_binding_for(default_digest(), "sora", "docs", 12, 36, &council_keys)
            .expect("alias binding should sign");
        let bundle: AliasProofBundleV1 =
            norito::decode_from_bytes(&binding.proof).expect("decode alias proof bundle");

        verify_alias_proof_bundle(&bundle).expect("checked alias proof signature should verify");
    }

    #[test]
    fn council_envelope_uses_checked_signature_and_verifies() {
        let keypair = council_keypair();
        let record = test_manifest_record();
        let envelope = build_envelope(&record, &keypair).expect("council envelope should sign");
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
