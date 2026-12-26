//! Genuine native finality signatures over synthetic public pool preimages; no prover authority.

use super::*;
use crate::sumeragi_finality::{
    WorldStateElementKindV1, WorldStateSnapshotEntryV1, test_fixtures::NativeFinalityFixture,
    world_state_value_hash_v1,
};
use iroha_model_base::topology::{DataSpaceId, LaneId};

fn row<K: norito::codec::Encode, V: norito::codec::Encode>(
    field: &str,
    key: &K,
    value: &V,
) -> WorldStateSnapshotEntryV1 {
    WorldStateSnapshotEntryV1 {
        field_id: field.into(),
        kind: WorldStateElementKindV1::Table,
        key_hash: Some(world_state_value_hash_v1(key).unwrap()),
        value_hash: world_state_value_hash_v1(value).unwrap(),
    }
}
pub fn fixture() -> (PrivateSettlementPoolKeyV1, PrivateSettlementPoolCutProofV1) {
    let key = PrivateSettlementPoolKeyV1 {
        route: PrivateSettlementRouteV1 {
            dataspace_id: DataSpaceId::new(17),
            lane_id: LaneId::new(3),
            lane_incarnation: Hash::new(b"selected lane incarnation"),
        },
        pool_id: PrivacyPoolIdV1::new([19; 32]),
    };
    let governance = PrivateSettlementPoolGovernanceProjectionV1 {
        version: 1,
        route: key.route,
        pool_id: key.pool_id,
        asset_binding_commitment: Hash::new(b"opaque asset mapping"),
        audit_policy_digest: Hash::new(b"audit policy"),
        audit_key_epoch: 1,
        lifecycle: PrivateSettlementPoolGovernanceLifecycleV1 {
            governance_revision: 1,
            activation_height: 1,
            retirement_height: None,
        },
        governance_digest: Hash::new(b"restricted governance"),
        prior_revisions: Vec::new(),
    };
    let pool = PrivateSettlementPoolStateV1 {
        version: 1,
        route: key.route,
        pool_id: key.pool_id,
        restricted_pool_policy_digest: governance.governance_digest,
        epoch: 1,
        root: PrivacyRootV1::new([21; 32]),
        tree_size: 1,
        leaf: Some([23; 32]),
        ommers: Vec::new(),
    };
    let mut entries = vec![
        row("world.private_settlement_governance", &key, &governance),
        row("world.private_settlement_pools", &key, &pool),
    ];
    entries
        .sort_by(|a, b| (&a.field_id, a.kind, a.key_hash).cmp(&(&b.field_id, b.kind, b.key_hash)));
    (
        key,
        PrivateSettlementPoolCutProofV1 {
            world: WorldStateSnapshotV1 {
                schema_hash: Hash::new(b"independently selected native schema fixture"),
                entries,
            },
            governance,
            pool,
        },
    )
}
fn certify(
    native: &mut NativeFinalityFixture,
    proof: &PrivateSettlementPoolCutProofV1,
) -> VerifiedSumeragiBlock {
    let block = native.block_with_submitted_work(native.next_header());
    let certificate = native.certify_with_world_root(block, proof.world.root().unwrap());
    native
        .verifier()
        .verify_retained_decision(&certificate)
        .unwrap()
}

#[test]
fn private_pool_cut_binds_exact_rows_and_borrowed_canonical_frame() {
    let (key, proof) = fixture();
    let mut native = NativeFinalityFixture::new();
    let block = certify(&mut native, &proof);
    let cut = proof
        .verify(native.network_id(), proof.world.schema_hash, key, &block)
        .unwrap();
    assert_eq!(cut.key(), key);
    assert_eq!(cut.context_id(), block.context_id());
    assert_eq!(cut.height(), block.height());
    assert_eq!(cut.pool(), &proof.pool);
    assert_eq!(cut.governance(), &proof.governance);
    cut.verify_nullifier_absent(PrivacyNullifierV1::new([33; 32]))
        .unwrap();
    cut.verify_output_absent(PrivacyCommitmentV1::new([34; 32]))
        .unwrap();
    let encoded = norito::encode_canonical(&proof).unwrap();
    let borrowed =
        PrivateSettlementPoolCutProofRefV1::new(&proof.world, &proof.governance, &proof.pool);
    assert_eq!(norito::encode_canonical(&borrowed).unwrap(), encoded);
    assert_eq!(
        norito::json::to_vec(&borrowed).unwrap(),
        norito::json::to_vec(&proof).unwrap()
    );
    assert_eq!(
        PrivateSettlementPoolCutProofV1::decode_frame(&encoded).unwrap(),
        proof
    );
    let mut trailing = encoded;
    trailing.push(0);
    assert!(PrivateSettlementPoolCutProofV1::decode_frame(&trailing).is_err());
    assert!(PrivateSettlementPoolCutProofV1::decode_frame(&[]).is_err());
}

#[test]
fn private_pool_cut_rejects_network_schema_key_value_and_genesis_substitution() {
    let (key, proof) = fixture();
    let mut native = NativeFinalityFixture::new();
    let block = certify(&mut native, &proof);
    let network = native.network_id();
    let schema = proof.world.schema_hash;
    // NetworkId follows signed genesis; a different chain label alone keeps the same network.
    let foreign = NativeFinalityFixture::start_with_mode(
        native.chain_id(),
        crate::parameter::system::SumeragiConsensusMode::Npos,
    )
    .network_id();
    assert_ne!(foreign, network);
    assert!(proof.verify(foreign, schema, key, &block).is_err());
    assert!(
        proof
            .verify(network, Hash::new(b"foreign schema"), key, &block)
            .is_err()
    );
    let mut changed_key = key;
    changed_key.pool_id = PrivacyPoolIdV1::new([35; 32]);
    assert!(proof.verify(network, schema, changed_key, &block).is_err());
    let mut changed = proof.clone();
    changed.pool.epoch += 1;
    assert!(changed.verify(network, schema, key, &block).is_err());
    let mut changed = proof.clone();
    changed.governance.audit_key_epoch += 1;
    assert!(changed.verify(network, schema, key, &block).is_err());
    let mut incomplete = proof.clone();
    incomplete.world.entries.pop();
    assert!(incomplete.verify(network, schema, key, &block).is_err());
    let genesis = native
        .verifier()
        .verify_retained_decision(native.genesis_proof())
        .unwrap();
    assert!(proof.verify(network, schema, key, &genesis).is_err());
}

#[test]
fn private_pool_padding_proof_binds_the_class_on_both_sides_of_rotation() {
    use crate::nexus::{
        PrivateSettlementCapsulePaddingV1 as Class, PrivateSettlementPaddingKeyV1 as Key,
        PrivateSettlementPaddingRevisionV1 as Row,
    };

    let (pool, mut proof) = fixture();
    let original = Row {
        governance: proof.governance.current_public_revision(),
        capsule_padding: Class::KiB4,
    };
    let mut baseline = NativeFinalityFixture::new();
    let before = certify(&mut baseline, &proof);
    let digest_only = proof
        .verify(
            baseline.network_id(),
            proof.world.schema_hash,
            pool,
            &before,
        )
        .unwrap();
    assert!(
        digest_only
            .verify_padding_revision(before.height(), &original)
            .is_err()
    );
    digest_only
        .check_policy_padding(original.capsule_padding)
        .unwrap();

    // A separate root has the addition from this pool's first revision.
    let mut native = NativeFinalityFixture::start("private-selected-padding");
    proof.world.schema_hash = Hash::new(b"independently pinned padded schema");
    proof.world.entries.insert(
        1,
        row(
            "world.private_settlement_padding",
            &Key { pool, revision: 1 },
            &original,
        ),
    );
    let first = certify(&mut native, &proof);
    proof
        .verify(native.network_id(), proof.world.schema_hash, pool, &first)
        .unwrap()
        .verify_padding_revision(first.height(), &original)
        .unwrap();
    let activation = first.height() + 1;
    let governance = &mut proof.governance;
    governance.prior_revisions.push(original.governance);
    governance.lifecycle.governance_revision += 1;
    governance.lifecycle.activation_height = activation;
    governance.audit_key_epoch += 1;
    governance.audit_policy_digest = Hash::new(b"new audit policy");
    governance.governance_digest = Hash::new(b"new restricted governance");
    proof.pool.restricted_pool_policy_digest = governance.governance_digest;
    let current = Row {
        governance: governance.current_public_revision(),
        capsule_padding: Class::KiB64,
    };
    proof.world.entries = vec![
        row("world.private_settlement_governance", &pool, governance),
        row("world.private_settlement_pools", &pool, &proof.pool),
    ];
    for revision in [original, current] {
        let key = Key {
            pool,
            revision: revision.governance.lifecycle.governance_revision,
        };
        proof
            .world
            .entries
            .push(row("world.private_settlement_padding", &key, &revision));
    }
    proof
        .world
        .entries
        .sort_by(|a, b| (&a.field_id, a.kind, a.key_hash).cmp(&(&b.field_id, b.kind, b.key_hash)));
    let after = certify(&mut native, &proof);
    let cut = proof
        .verify(native.network_id(), proof.world.schema_hash, pool, &after)
        .unwrap();
    cut.check_policy_padding(current.capsule_padding).unwrap();
    assert!(cut.check_policy_padding(original.capsule_padding).is_err());
    for (height, expected, other) in [
        (activation - 1, original, current),
        (activation, current, original),
    ] {
        cut.verify_padding_revision(height, &expected).unwrap();
        assert!(cut.verify_padding_revision(height, &other).is_err());
        let substituted = Row {
            capsule_padding: other.capsule_padding,
            ..expected
        };
        assert!(cut.verify_padding_revision(height, &substituted).is_err());
    }
}

#[test]
fn private_pool_cut_authenticates_whole_receipt_across_policy_rotation() {
    use super::super::super::tests::measured_receipt_at;

    let mut native = NativeFinalityFixture::new();
    let receipt = measured_receipt_at(2, native.network_id(), 1, 2);
    let delta = &receipt.legs[0].delta;
    let key = PrivateSettlementPoolKeyV1 {
        route: delta.route,
        pool_id: delta.pool_id,
    };
    let (_, mut proof) = fixture();
    let governance = &mut proof.governance;
    governance.route = key.route;
    governance.pool_id = key.pool_id;
    governance.asset_binding_commitment = delta.asset_binding_commitment;
    governance.audit_policy_digest = delta.audit_policy_digest;
    governance.audit_key_epoch = delta.audit_key_epoch;
    let prior = governance.current_public_revision();
    governance.prior_revisions.push(prior);
    governance.audit_policy_digest = Hash::new(b"rotated policy");
    governance.governance_digest = Hash::new(b"rotated governance");
    governance.audit_key_epoch += 1;
    governance.lifecycle.activation_height = 3;
    governance.lifecycle.governance_revision += 1;
    proof.pool.route = key.route;
    proof.pool.pool_id = key.pool_id;
    // Another append preceded this receipt. The certified pool supplies the
    // current root independently of the spend anchor carried by the delta.
    proof.pool.epoch = delta.anchor_epoch + 2;
    proof.pool.restricted_pool_policy_digest = governance.governance_digest;
    proof.world.entries = vec![
        row("world.private_settlement_governance", &key, governance),
        row("world.private_settlement_pools", &key, &proof.pool),
        row(
            "world.private_settlement_receipts",
            &receipt.manifest.bundle_id,
            &receipt,
        ),
    ];
    let block = certify(&mut native, &proof);
    let cut = proof
        .verify(native.network_id(), proof.world.schema_hash, key, &block)
        .unwrap();
    let authenticated = cut.verify_receipt(&receipt).unwrap();
    assert_eq!(authenticated, delta);
    assert!(authenticated.anchor_epoch < cut.pool().epoch());
    assert_ne!(authenticated.anchor_root, cut.pool().root());

    let mut backdated = proof.clone();
    backdated.pool.epoch = authenticated.anchor_epoch;
    backdated.pool.root = authenticated.anchor_root;
    assert!(
        backdated
            .verify(native.network_id(), proof.world.schema_hash, key, &block)
            .is_err()
    );

    // A shape-valid signature substitution on a different leg cannot authenticate.
    let mut substituted = receipt.clone();
    substituted.legs[1]
        .commit
        .quorum_signature
        .flip_bit_for_tests(0);
    substituted.validate_shape().unwrap();
    assert!(cut.verify_receipt(&substituted).is_err());
    let mut future = receipt.clone();
    future.finalized_height = cut.height() + 1;
    assert!(cut.verify_receipt(&future).is_err());
    proof.world.entries.pop();
    let block = certify(&mut native, &proof);
    let missing = proof
        .verify(native.network_id(), proof.world.schema_hash, key, &block)
        .unwrap();
    assert!(missing.verify_receipt(&receipt).is_err());
}

#[test]
fn private_pool_cut_absence_is_exact_and_cannot_ignore_existing_typed_keys() {
    let (key, mut proof) = fixture();
    let nullifier = PrivacyNullifierV1::new([36; 32]);
    let commitment = PrivacyCommitmentV1::new([37; 32]);
    proof.world.entries.extend([
        row(
            "world.private_settlement_nullifiers",
            &PrivateSettlementNullifierKeyV1 {
                pool: key,
                nullifier,
            },
            &Hash::new(b"original spent reference"),
        ),
        row(
            "world.private_settlement_outputs",
            &PrivateSettlementOutputKeyV1 {
                pool: key,
                commitment,
            },
            &Hash::new(b"original output reference"),
        ),
    ]);
    proof
        .world
        .entries
        .sort_by(|a, b| (&a.field_id, a.kind, a.key_hash).cmp(&(&b.field_id, b.kind, b.key_hash)));
    let mut native = NativeFinalityFixture::new();
    let block = certify(&mut native, &proof);
    let cut = proof
        .verify(native.network_id(), proof.world.schema_hash, key, &block)
        .unwrap();
    assert!(cut.verify_nullifier_absent(nullifier).is_err());
    assert!(cut.verify_output_absent(commitment).is_err());
    cut.verify_nullifier_absent(PrivacyNullifierV1::new([38; 32]))
        .unwrap();
    cut.verify_output_absent(PrivacyCommitmentV1::new([39; 32]))
        .unwrap();
}

#[test]
fn private_pool_cut_refuses_an_independently_authenticated_private_root() {
    let (key, proof) = fixture();
    let global = NativeFinalityFixture::new();
    let mut private = NativeFinalityFixture::start_with_scope(
        "private-context-participant-root",
        SumeragiRootScope::Dataspace {
            parent_network_id: global.network_id(),
            dataspace_id: key.route.dataspace_id,
        },
    );
    let block = certify(&mut private, &proof);
    assert_ne!(block.root_scope(), SumeragiRootScope::Global);
    assert!(
        proof
            .verify(private.network_id(), proof.world.schema_hash, key, &block)
            .is_err()
    );
}

#[test]
fn private_pool_padding_snapshot_preserves_the_row_and_undo_at_the_exact_byte_limit() {
    use crate::nexus::{PrivateSettlementCapsulePaddingV1, PrivateSettlementPaddingRevisionV1};
    use mv::storage::{Storage, StorageReadOnly as _};
    use norito::json::{BoundedJsonError, from_json, to_json, to_json_bounded};

    let (pool, proof) = fixture();
    let row = PrivateSettlementPaddingRevisionV1 {
        governance: proof.governance.current_public_revision(),
        capsule_padding: PrivateSettlementCapsulePaddingV1::KiB64,
    };
    let key = PrivateSettlementPaddingKeyV1 {
        pool,
        revision: row.governance.lifecycle.governance_revision,
    };
    let storage = Storage::new();
    let mut block = storage.block();
    block.insert(key, row);
    block.commit();

    let canonical = to_json(&storage).unwrap();
    let bounded = to_json_bounded(&storage, canonical.len()).unwrap();
    assert_eq!(bounded, canonical);
    assert_eq!(
        to_json_bounded(&storage, canonical.len() - 1),
        Err(BoundedJsonError::BodyTooLarge)
    );
    let restored: Storage<PrivateSettlementPaddingKeyV1, PrivateSettlementPaddingRevisionV1> =
        from_json(&bounded).unwrap();
    assert_eq!(restored.view().get(&key), Some(&row));
    assert!(restored.block_and_revert().is_empty());
}

#[test]
fn private_pool_public_keys_roundtrip_once_with_exact_canonical_json_spelling() {
    use norito::json::JsonKeyCodec;
    fn check<T>(value: &T)
    where
        T: norito::NoritoSerialize
            + for<'a> norito::NoritoDeserialize<'a>
            + JsonKeyCodec
            + PartialEq
            + std::fmt::Debug,
    {
        let mut json = String::new();
        value.encode_json_key(&mut json);
        let literal: String = norito::json::from_str(&json).unwrap();
        assert_eq!(T::decode_json_key(&literal).unwrap(), *value);
        assert_eq!(literal, hex::encode_upper(norito::to_bytes(value).unwrap()));
        assert!(T::decode_json_key(&literal.to_ascii_lowercase()).is_err());
        assert!(T::decode_json_key(&format!("{literal}00")).is_err());
    }
    let (key, _) = fixture();
    check(&key);
    check(&PrivateSettlementPaddingKeyV1 {
        pool: key,
        revision: 2,
    });
    check(&PrivateSettlementNullifierKeyV1 {
        pool: key,
        nullifier: PrivacyNullifierV1::new([41; 32]),
    });
    check(&PrivateSettlementOutputKeyV1 {
        pool: key,
        commitment: PrivacyCommitmentV1::new([42; 32]),
    });
}

#[test]
fn ironwood_private_pool_schema_family_authenticates_each_certified_height() {
    let (key, mut proof) = fixture();
    let baseline = proof.world.schema_hash;
    let successor = Hash::new(b"independently qualified successor schema");
    let schemas = [baseline, successor];
    let mut native = NativeFinalityFixture::new();
    let before = certify(&mut native, &proof);
    proof
        .verify(native.network_id(), schemas.as_slice(), key, &before)
        .unwrap();
    let old = proof.clone();
    proof.world.schema_hash = successor;
    let after = certify(&mut native, &proof);
    proof
        .verify(native.network_id(), schemas.as_slice(), key, &after)
        .unwrap();
    assert!(
        proof
            .verify(native.network_id(), baseline, key, &after)
            .is_err()
    );
    assert!(
        old.verify(native.network_id(), schemas.as_slice(), key, &after)
            .is_err()
    );
    assert!(
        proof
            .verify(native.network_id(), schemas.as_slice(), key, &before)
            .is_err()
    );
    old.verify(native.network_id(), schemas.as_slice(), key, &before)
        .unwrap();
}
