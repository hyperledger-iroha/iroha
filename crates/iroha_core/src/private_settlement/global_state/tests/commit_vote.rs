//! Operational Commit signer coverage for the registered lock lookup and local custody.

use super::*;
use crate::{
    kura::Kura,
    privacy_engines::atomic_private_settlement::test_fixtures::other_leg_delta_v1,
    private_settlement::{
        phase::{PrivateSettlementPhaseErrorV1, PrivateSettlementPhaseSignerV1},
        protocol::private_settlement_prepare_barrier_v1,
        sidecar_store::{PrivateSettlementFileSidecarStoreV1, tests::audit_approval},
        state::validated_private_settlement_leg_for_sidecar_test_v1,
    },
    query::store::LiveQueryStore,
    state::{State, World},
};
use iroha_data_model::block::BlockHeader;
use iroha_model_base::chain::ChainId;
use std::num::NonZeroU64;

#[test]
fn commit_vote_requires_durable_prepare_exact_registered_rows_and_owner_count() {
    let fixture = sidecar_fixture();
    let manifest = &fixture.sidecar.manifest;
    let local_delta = &fixture.sidecar.payload.delta;
    let other_delta = other_leg_delta_v1(manifest, local_delta);
    let authorities = [
        fixture.sidecar.authority.clone(),
        PrivateSettlementCommitteeAuthorityV1 {
            route: other_delta.route,
            ..fixture.sidecar.authority.clone()
        },
    ];
    let deltas = vec![local_delta.clone(), other_delta];
    let prepares = deltas
        .iter()
        .zip(&authorities)
        .map(|(delta, authority)| {
            certificate(
                manifest,
                delta,
                authority,
                &fixture.validator_keys,
                PrivateSettlementPhaseV1::Prepare,
                private_settlement_reserved_prepared_bundle_digest_v1(),
            )
        })
        .collect();
    let barrier =
        private_settlement_prepare_barrier_v1(manifest.clone(), &authorities, deltas, prepares)
            .unwrap();

    let directory = tempfile::tempdir().unwrap();
    let store = PrivateSettlementFileSidecarStoreV1::open(
        directory.path().join("committee"),
        Default::default(),
    )
    .unwrap();
    let digest = fixture.sidecar.payload_digest();
    store.store(fixture.sidecar.clone()).unwrap();
    let approval = audit_approval(&store, &fixture, digest, 12);
    store
        .record_audited(digest, vec![approval.clone()], 12)
        .unwrap();
    let evidence = store.durable_availability_evidence(digest).unwrap();
    let verified = validated_private_settlement_leg_for_sidecar_test_v1(
        manifest,
        &fixture.sidecar.payload,
        &[approval],
        evidence.evidence_digest(),
        12,
    );
    store.stage_verified(digest, verified, 12).unwrap();

    let state = State::new_with_chain_and_network_id_for_testing(
        World::default(),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
        ChainId::from("commit-vote"),
        manifest.network_id,
    );
    let height = 13;
    let mut parent = None;
    for h in 1..=height {
        let header = BlockHeader::new(NonZeroU64::new(h).unwrap(), parent, None, 0, 0);
        parent = Some(header.hash());
        state.append_committed_block_header_for_tests(header);
    }
    let records = private_settlement_staged_lock_records_v1(&barrier, height).unwrap();
    let count = records.len();
    let resource = records
        .keys()
        .find(|k| matches!(k, PrivateSettlementStagedLockKeyV1::Recipient(_)))
        .copied()
        .unwrap();
    let mut world = state.world.block();
    for (key, row) in records {
        world.private_settlement_staged_locks.insert(key, row);
    }
    world
        .private_settlement_lock_counts
        .insert(manifest.bundle_id, count);
    world
        .private_settlement_lock_expiries
        .insert((manifest.expiry_height, manifest.bundle_id), ());
    world.commit();

    let signer = PrivateSettlementPhaseSignerV1::new(fixture.validator_keys[0].clone()).unwrap();
    let vote = || signer.commit_vote(&state.view(), &store, digest, &barrier, height);
    assert_eq!(
        vote(),
        Err(PrivateSettlementPhaseErrorV1),
        "staging alone cannot authorize Commit"
    );
    signer
        .persist_certificate(
            &store,
            manifest,
            digest,
            barrier.prepare_certificates[0].clone(),
            height,
        )
        .unwrap();

    let share = vote().expect("complete registered and local evidence");
    assert_eq!(share.signer, fixture.validator);
    assert_eq!(
        share.body,
        private_settlement_phase_body_v1(
            manifest,
            local_delta,
            &authorities[0],
            PrivateSettlementPhaseV1::Commit,
            barrier.prepared_bundle_digest
        )
        .unwrap()
    );
    iroha_crypto::Signature::try_from_bytes(&share.signature)
        .unwrap()
        .verify(
            share.signer.public_key(),
            &share.body.signature_preimage().unwrap(),
        )
        .expect("authentic Commit share for this prepared bundle");

    // Hold the local QC and barrier constant while varying each State input independently.
    for mismatched_count in [count - 1, count + 1] {
        let mut world = state.world.block();
        world
            .private_settlement_lock_counts
            .insert(manifest.bundle_id, mismatched_count);
        world.commit();
        assert_eq!(
            vote(),
            Err(PrivateSettlementPhaseErrorV1),
            "complete rows with owner count {mismatched_count}, expected {count}"
        );
    }
    let mut world = state.world.block();
    world
        .private_settlement_lock_counts
        .insert(manifest.bundle_id, count);
    let removed = world
        .private_settlement_staged_locks
        .remove(resource)
        .unwrap();
    world.commit();
    assert_eq!(
        vote(),
        Err(PrivateSettlementPhaseErrorV1),
        "a matching count cannot replace an absent resource row"
    );
    let mut world = state.world.block();
    world
        .private_settlement_staged_locks
        .insert(resource, removed);
    world.commit();
    assert_eq!(vote(), Ok(share));
}
