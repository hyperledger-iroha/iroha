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
    let records = private_settlement_staged_lock_records_v1(&barrier, height, &[]).unwrap();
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

/// A staged member that missed the Prepare QC handoff can take custody of the registered
/// barrier's certificate for its leg, and of nothing else, and then vote Commit.
#[test]
fn registered_prepare_repair_restores_commit_custody_only_from_the_registered_barrier() {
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
    let digest = fixture.sidecar.payload_digest();
    let member_store = |name: &str, stage: bool| {
        let store = PrivateSettlementFileSidecarStoreV1::open(
            directory.path().join(name),
            Default::default(),
        )
        .unwrap();
        store.store(fixture.sidecar.clone()).unwrap();
        let approval = audit_approval(&store, &fixture, digest, 12);
        store
            .record_audited(digest, vec![approval.clone()], 12)
            .unwrap();
        if stage {
            let evidence = store.durable_availability_evidence(digest).unwrap();
            let verified = validated_private_settlement_leg_for_sidecar_test_v1(
                manifest,
                &fixture.sidecar.payload,
                &[approval],
                evidence.evidence_digest(),
                12,
            );
            store.stage_verified(digest, verified, 12).unwrap();
        }
        store
    };
    let staged = member_store("staged", true);
    let audited_only = member_store("audited", false);

    let state = State::new_with_chain_and_network_id_for_testing(
        World::default(),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
        ChainId::from("prepare-repair"),
        manifest.network_id,
    );
    let (mut parent, mut tip) = (None, 0_u64);
    let mut advance_to = |target: u64| {
        for h in tip + 1..=target {
            let header = BlockHeader::new(NonZeroU64::new(h).unwrap(), parent, None, 0, 0);
            parent = Some(header.hash());
            state.append_committed_block_header_for_tests(header);
        }
        tip = tip.max(target);
    };
    let height = 13;
    advance_to(height);

    let signer = PrivateSettlementPhaseSignerV1::new(fixture.validator_keys[0].clone()).unwrap();
    let registered = barrier.prepare_certificates[0].clone();
    let repair = |store: &PrivateSettlementFileSidecarStoreV1,
                  certificate: &PrivateSettlementPhaseCertificateV1,
                  height: u64| {
        signer.persist_registered_prepare_certificate(
            &state.view(),
            store,
            manifest,
            digest,
            certificate.clone(),
            height,
        )
    };
    assert_eq!(
        repair(&staged, &registered, height),
        Err(PrivateSettlementPhaseErrorV1),
        "an unregistered bundle has no certificate to repair from"
    );

    let records = private_settlement_staged_lock_records_v1(&barrier, height, &[]).unwrap();
    let count = records.len();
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

    let commit_certificate = certificate(
        manifest,
        local_delta,
        &authorities[0],
        &fixture.validator_keys,
        PrivateSettlementPhaseV1::Commit,
        barrier.prepared_bundle_digest,
    );
    for (certificate, case) in [
        (
            &barrier.prepare_certificates[1],
            "another leg's registered certificate",
        ),
        (&commit_certificate, "a Commit certificate"),
    ] {
        assert_eq!(
            repair(&staged, certificate, height),
            Err(PrivateSettlementPhaseErrorV1),
            "{case}"
        );
    }
    assert_eq!(
        repair(&staged, &registered, height - 1),
        Err(PrivateSettlementPhaseErrorV1),
        "a height other than the authenticated State height"
    );
    assert_eq!(
        repair(&audited_only, &registered, height),
        Err(PrivateSettlementPhaseErrorV1),
        "a member that never staged this leg"
    );

    let vote = || signer.commit_vote(&state.view(), &staged, digest, &barrier, height);
    assert_eq!(
        vote(),
        Err(PrivateSettlementPhaseErrorV1),
        "no Commit vote without local Prepare custody"
    );
    repair(&staged, &registered, height).expect("the registered certificate for a staged member");
    repair(&staged, &registered, height).expect("an equivalent replay is write-free");
    let share = vote().expect("repaired custody admits the Commit vote");
    assert_eq!(share.signer, fixture.validator);

    // Torii authenticates the height before its deadline job and repairs in a later
    // job through a fresh view. A block committed in between, here an Abort that
    // releases the registration, moves that view past the authenticated height.
    let raced = member_store("raced", true);
    advance_to(height + 1);
    let mut world = state.world.block();
    for (key, _) in private_settlement_staged_lock_records_v1(&barrier, height, &[]).unwrap() {
        world.private_settlement_staged_locks.remove(key);
    }
    world
        .private_settlement_lock_counts
        .remove(manifest.bundle_id);
    world
        .private_settlement_lock_expiries
        .remove((manifest.expiry_height, manifest.bundle_id));
    world.commit();
    assert_eq!(
        repair(&raced, &registered, height),
        Err(PrivateSettlementPhaseErrorV1),
        "a block committed after the height was authenticated"
    );
    assert_eq!(
        repair(&raced, &registered, height + 1),
        Err(PrivateSettlementPhaseErrorV1),
        "the released registration at the new height"
    );
    let mut world = state.world.block();
    for (key, row) in private_settlement_staged_lock_records_v1(&barrier, height, &[]).unwrap() {
        world.private_settlement_staged_locks.insert(key, row);
    }
    world
        .private_settlement_lock_counts
        .insert(manifest.bundle_id, count);
    world
        .private_settlement_lock_expiries
        .insert((manifest.expiry_height, manifest.bundle_id), ());
    world.commit();

    // Past expiry nothing is repaired, even with the registered rows still in State.
    let late = member_store("late", true);
    let expired = manifest.expiry_height + 1;
    advance_to(expired);
    assert_eq!(
        repair(&late, &registered, expired),
        Err(PrivateSettlementPhaseErrorV1),
        "past expiry"
    );
}
