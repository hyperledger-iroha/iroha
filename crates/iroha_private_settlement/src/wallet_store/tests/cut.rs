//! Synthetic World originals under genuine native finality, for wallet checkpoint tests.

use super::super::test_fixture;
use iroha_core_privacy::privacy_engines::{
    atomic_private_settlement::atomic_private_settlement_program_id_v1,
    proof_managed_accumulator::{
        append_proof_managed_commitments_v1, build_proof_managed_frontier_v1,
    },
};
use iroha_crypto::Hash;
use iroha_data_model::{
    NetworkId,
    nexus::{
        PrivateSettlementCapsulePaddingV1, PrivateSettlementNullifierKeyV1,
        PrivateSettlementPaddingKeyV1, PrivateSettlementPaddingRevisionV1,
        PrivateSettlementPoolCutProofV1, PrivateSettlementPoolGovernanceProjectionV1,
        PrivateSettlementPoolGovernanceV1, PrivateSettlementPoolKeyV1,
        PrivateSettlementPoolStateV1, PrivateSettlementReceiptV1,
        VerifiedPrivateSettlementPoolCutV1,
    },
    privacy::{
        PrivacyCommitmentV1, PrivacyNamespaceScopeV1, PrivacyNullifierV1, PrivacyPoolIdV1,
        PrivacyPoolProgramNamespaceV1, PrivacyRecipientIdV1, PrivacyRuntimeNamespaceV1,
        PrivacyRuntimeProtocolIdV1,
    },
    sumeragi_finality::{
        VerifiedSumeragiBlock, WorldStateElementKindV1, WorldStateSnapshotEntryV1,
        WorldStateSnapshotV1, test_fixtures::NativeFinalityFixture, world_state_value_hash_v1,
    },
};

fn namespace(pool_id: PrivacyPoolIdV1) -> PrivacyRuntimeNamespaceV1 {
    PrivacyRuntimeNamespaceV1::new(
        PrivacyRuntimeProtocolIdV1::IrohaIvmPrivateNoteStarkV1,
        PrivacyNamespaceScopeV1::PoolProgram(PrivacyPoolProgramNamespaceV1 {
            pool_id,
            program_id: atomic_private_settlement_program_id_v1().unwrap(),
        }),
    )
}

// Build the oracle from the complete ordered leaf set, independently of the wallet's append path.
pub(super) fn pool(
    governance: &PrivateSettlementPoolGovernanceV1,
    commitments: &[PrivacyCommitmentV1],
    epoch: u64,
) -> PrivateSettlementPoolStateV1 {
    let body = &governance.body;
    let frontier = build_proof_managed_frontier_v1(namespace(body.pool_id), commitments).unwrap();
    PrivateSettlementPoolStateV1 {
        version: body.version,
        route: body.route,
        pool_id: body.pool_id,
        restricted_pool_policy_digest: governance.governance_digest,
        epoch,
        root: frontier.root,
        tree_size: frontier.tree_size,
        leaf: frontier.leaf,
        ommers: frontier.ommers,
    }
}

pub(super) struct CertifiedPool {
    pub(super) block: VerifiedSumeragiBlock,
    pub(super) proof: PrivateSettlementPoolCutProofV1,
    network: NetworkId,
    key: PrivateSettlementPoolKeyV1,
}

impl CertifiedPool {
    pub(super) fn verified(&self) -> VerifiedPrivateSettlementPoolCutV1<'_> {
        self.proof
            .verify(
                self.network,
                self.proof.world.schema_hash,
                self.key,
                &self.block,
            )
            .unwrap()
    }
}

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

pub(super) fn certify(
    chain: &mut NativeFinalityFixture,
    governance: &PrivateSettlementPoolGovernanceV1,
    pool: PrivateSettlementPoolStateV1,
    receipts: &[PrivateSettlementReceiptV1],
) -> CertifiedPool {
    certify_with_padding(chain, governance, pool, receipts, None)
}

pub(super) fn certify_with_padding(
    chain: &mut NativeFinalityFixture,
    governance: &PrivateSettlementPoolGovernanceV1,
    pool: PrivateSettlementPoolStateV1,
    receipts: &[PrivateSettlementReceiptV1],
    padding: Option<PrivateSettlementCapsulePaddingV1>,
) -> CertifiedPool {
    let key = PrivateSettlementPoolKeyV1 {
        route: pool.route,
        pool_id: pool.pool_id,
    };
    let body = &governance.body;
    let governance = PrivateSettlementPoolGovernanceProjectionV1 {
        version: body.version,
        route: body.route,
        pool_id: body.pool_id,
        asset_binding_commitment: body.asset_binding_commitment,
        audit_policy_digest: body.audit_policy_digest,
        audit_key_epoch: body.audit_key_epoch,
        lifecycle: body.lifecycle,
        governance_digest: governance.governance_digest,
        prior_revisions: Vec::new(),
    };
    let mut entries = vec![
        row("world.private_settlement_governance", &key, &governance),
        row("world.private_settlement_pools", &key, &pool),
    ];
    if let Some(capsule_padding) = padding {
        let revision = governance.current_public_revision();
        entries.push(row(
            "world.private_settlement_padding",
            &PrivateSettlementPaddingKeyV1 {
                pool: key,
                revision: revision.lifecycle.governance_revision,
            },
            &PrivateSettlementPaddingRevisionV1 {
                governance: revision,
                capsule_padding,
            },
        ));
    }
    for receipt in receipts {
        let bundle = &receipt.manifest.bundle_id;
        entries.push(row("world.private_settlement_receipts", bundle, receipt));
        for leg in &receipt.legs {
            if leg.delta.route == key.route && leg.delta.pool_id == key.pool_id {
                for &nullifier in &leg.delta.nullifiers {
                    entries.push(row(
                        "world.private_settlement_nullifiers",
                        &PrivateSettlementNullifierKeyV1 {
                            pool: key,
                            nullifier,
                        },
                        bundle,
                    ));
                }
            }
        }
    }
    entries
        .sort_by(|a, b| (&a.field_id, a.kind, a.key_hash).cmp(&(&b.field_id, b.kind, b.key_hash)));
    let world = WorldStateSnapshotV1 {
        schema_hash: if padding.is_some() {
            Hash::new(b"private wallet padded test schema")
        } else {
            Hash::new(b"private wallet test schema")
        },
        entries,
    };
    let block = chain.block_with_submitted_work(chain.next_header());
    let certificate = chain.certify_with_world_root(block, world.root().unwrap());
    let block = chain
        .verifier()
        .verify_retained_decision(&certificate)
        .unwrap();
    CertifiedPool {
        block,
        proof: PrivateSettlementPoolCutProofV1 {
            world,
            governance,
            pool,
        },
        network: chain.network_id(),
        key,
    }
}

// A second public transition for replay-order and spent-marker controls. Its unowned
// ciphertexts, phase signatures and execution are synthetic. Only World authentication,
// retained-anchor semantics and wallet handling are exercised by this fixture.
pub(super) fn advance(
    first: &PrivateSettlementReceiptV1,
    ordinal: usize,
    pool: &PrivateSettlementPoolStateV1,
    spent: Option<PrivacyNullifierV1>,
) -> PrivateSettlementReceiptV1 {
    let mut next = first.clone();
    let manifest = &mut next.manifest;
    manifest.authority_context_height = first.finalized_height;
    manifest.expiry_height += 1;
    manifest.bundle_id = manifest.computed_bundle_id().unwrap();
    next.finalized_height += 1;
    for (index, leg) in next.legs.iter_mut().enumerate() {
        let delta = &mut leg.delta;
        delta.bundle_id = manifest.bundle_id;
        let fresh = |purpose: &[u8], slot: u8| {
            *Hash::new_from_chunks(&[
                manifest.bundle_id.as_ref(),
                &[delta.leg_ordinal, slot],
                purpose,
            ])
            .as_ref()
        };
        for (slot, nullifier) in (0_u8..).zip(&mut delta.nullifiers) {
            *nullifier = PrivacyNullifierV1::new(fresh(b"spent", slot));
        }
        for (slot, (commitment, output)) in (0_u8..).zip(
            delta
                .output_commitments
                .iter_mut()
                .zip(&mut delta.encrypted_outputs),
        ) {
            *commitment = PrivacyCommitmentV1::new(fresh(b"commitment", slot));
            output.commitment = *commitment;
            output.recipient = PrivacyRecipientIdV1::new(fresh(b"recipient", slot));
        }
        // A disjoint payment can share the original anchor. A spend of a
        // received note needs the advanced root.
        if index == ordinal
            && let Some(spent) = spent
        {
            delta.anchor_root = pool.root;
            delta.anchor_epoch = pool.epoch;
            delta.nullifiers[0] = spent;
        }
        manifest.legs[index].delta_digest = delta.digest().unwrap();
    }
    let digest = manifest.manifest_digest().unwrap();
    for (leg, expected) in next.legs.iter_mut().zip(&manifest.legs) {
        for body in [&mut leg.prepare.body, &mut leg.commit.body] {
            body.bundle_id = manifest.bundle_id;
            body.manifest_digest = digest;
            body.authority_context_height = manifest.authority_context_height;
            body.expiry_height = manifest.expiry_height;
            body.delta_digest = expected.delta_digest;
        }
    }
    next.validate_shape().unwrap();
    next
}

#[test]
fn certified_pool_advances_with_ordered_frontier_and_exact_spent_keys() {
    let label = "wallet-cut-fixture";
    let mut chain = test_fixture::genesis(label);
    let fixture = test_fixture::complete_for(label);
    let first = fixture.receipt.receipt();
    for (index, leg) in first.legs.iter().enumerate() {
        let governance = &fixture.openings[index].governance;
        let mut leaves = test_fixture::initial_commitments(&fixture.authorized[index]).to_vec();
        let initial = pool(governance, &leaves, 1);
        assert_eq!(initial.root, leg.delta.anchor_root);
        assert_eq!(initial.epoch, leg.delta.anchor_epoch);
        let appended = append_proof_managed_commitments_v1(
            namespace(initial.pool_id),
            initial.tree_size,
            initial.leaf,
            &initial.ommers,
            initial.root,
            &leg.delta.output_commitments,
        )
        .unwrap();
        leaves.extend_from_slice(&leg.delta.output_commitments);
        assert_eq!(pool(governance, &leaves, 2).root, appended.root);
    }
    let governance = &fixture.openings[0].governance;
    let mut leaves = test_fixture::initial_commitments(&fixture.authorized[0]).to_vec();
    leaves.extend_from_slice(&first.legs[0].delta.output_commitments);
    let initial = pool(governance, &leaves, 2);
    let certified = certify(
        &mut chain,
        governance,
        initial.clone(),
        std::slice::from_ref(first),
    );
    let spent = PrivacyNullifierV1::new([0x62; 32]);
    let cut = certified.verified();
    assert_eq!(cut.verify_receipt(first).unwrap(), &first.legs[0].delta);
    assert_eq!(cut.pool(), &initial);
    cut.verify_nullifier_absent(spent).unwrap();
    let next = advance(first, 0, &initial, Some(spent));
    leaves.extend_from_slice(&next.legs[0].delta.output_commitments);
    let after = pool(governance, &leaves, 3);
    let certified = certify(
        &mut chain,
        governance,
        after.clone(),
        &[first.clone(), next.clone()],
    );
    let cut = certified.verified();
    assert_eq!(cut.verify_receipt(&next).unwrap().anchor_root, initial.root);
    assert_eq!(cut.pool(), &after);
    assert!(cut.verify_nullifier_absent(spent).is_err());
}
