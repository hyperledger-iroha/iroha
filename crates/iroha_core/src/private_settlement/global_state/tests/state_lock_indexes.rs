//! State block-start expiry and governed pool rotation at lock-index boundaries.

use super::{
    state_machine_fixture::{fixture_node, header, prepare_barrier},
    *,
};

type RegisteredRows =
    BTreeMap<PrivateSettlementStagedLockKeyV1, PrivateSettlementStagedLockRecordV1>;

fn assert_registered_rows(
    primary: &impl StorageReadOnly<
        PrivateSettlementStagedLockKeyV1,
        PrivateSettlementStagedLockRecordV1,
    >,
    owners: &impl StorageReadOnly<Hash, usize>,
    expiries: &impl StorageReadOnly<(u64, Hash), ()>,
    live: &[(Hash, u64, RegisteredRows)],
) {
    assert_eq!(owners.len(), live.len());
    assert_eq!(expiries.len(), live.len());
    assert_eq!(
        primary.len(),
        live.iter().map(|(_, _, rows)| rows.len()).sum::<usize>()
    );
    for (id, expiry, expected) in live {
        assert_eq!(owners.get(id), Some(&expected.len()));
        assert_eq!(expiries.get(&(*expiry, *id)), Some(&()));
        for (key, row) in expected {
            assert_eq!(primary.get(key), Some(row));
        }
    }
}

#[test]
fn block_start_expiry_releases_both_equal_deadlines_and_preserves_later_registration() {
    let fixture = sidecar_fixture();
    let registered_at = fixture.sidecar.manifest.authority_context_height;
    let due = fixture.sidecar.manifest.expiry_height;
    let later = due + 2;
    let mut pools = PrivateSettlementGlobalStateV1::default();
    // Use separate pools and recipients on the same two governed participant routes.
    let (first, keys) = prepare_barrier(&mut pools, &fixture, 1..=2, due);
    let (second, _) = prepare_barrier(&mut pools, &fixture, 3..=4, due);
    let (third, _) = prepare_barrier(&mut pools, &fixture, 5..=6, later);
    let state = fixture_node(pools, &first, &keys);
    let mut block = state.block(header(registered_at));
    let mut tx = block.transaction();
    let mut registrations = Vec::new();
    for barrier in [&first, &second, &third] {
        assert_eq!(
            tx.apply_private_settlement_prepare_locks_v1(barrier, &[]),
            Ok(PrivateSettlementGlobalStateOutcomeV1::Applied)
        );
        registrations.push((
            barrier.manifest.bundle_id,
            barrier.manifest.expiry_height,
            private_settlement_staged_lock_records_v1(barrier, registered_at, &[]).unwrap(),
        ));
        assert_registered_rows(
            &tx.world.private_settlement_staged_locks,
            &tx.world.private_settlement_lock_counts,
            &tx.world.private_settlement_lock_expiries,
            &registrations,
        );
    }
    tx.apply();
    block.commit_world_overlay_for_testing().unwrap();

    let assert_published = |live: &[(Hash, u64, RegisteredRows)]| {
        let world = state.world.view();
        assert_registered_rows(
            &world.private_settlement_staged_locks,
            &world.private_settlement_lock_counts,
            &world.private_settlement_lock_expiries,
            live,
        );
    };
    let at_height = |height, live: &[(Hash, u64, RegisteredRows)], publish| {
        let block = state.block(header(height));
        assert_registered_rows(
            &block.world.private_settlement_staged_locks,
            &block.world.private_settlement_lock_counts,
            &block.world.private_settlement_lock_expiries,
            live,
        );
        if publish {
            block.commit_world_overlay_for_testing().unwrap();
        }
    };
    let remaining = &registrations[2..];
    at_height(due, &registrations, true);
    assert_published(&registrations);
    at_height(due + 1, remaining, false);
    assert_published(&registrations);
    at_height(due + 1, remaining, true);
    assert_published(remaining);
    at_height(later, remaining, true);
    at_height(later + 1, &[], true);
    assert_published(&[]);
}

#[test]
fn state_pool_rotation_checks_both_output_row_endpoints_and_excludes_other_pools() {
    let fixture = sidecar_fixture();
    let mut pools = PrivateSettlementGlobalStateV1::default();
    let (barrier, keys) = prepare_barrier(
        &mut pools,
        &fixture,
        2..=3,
        fixture.sidecar.manifest.expiry_height,
    );
    let leg = &barrier.deltas[0];
    let target = PrivateSettlementPoolKeyV1::new(leg.route, leg.pool_id).unwrap();
    let current = pools.governance[&target].clone();
    let height = barrier.manifest.authority_context_height;
    let mut replacement = current.clone();
    replacement.audit_policy_digest = Hash::new(b"rotated endpoint-test policy");
    replacement.audit_key_epoch += 1;
    replacement.lifecycle.governance_revision += 1;
    replacement.lifecycle.activation_height = height;
    replacement.governance_digest = Hash::new(b"rotated endpoint-test governance");
    let state = fixture_node(pools, &barrier, &keys);
    let mut block = state.block(header(height));
    let owner = PrivateSettlementStagedLockRecordV1::Resource {
        bundle_id: barrier.manifest.bundle_id,
        prepared_bundle_digest: barrier.prepared_bundle_digest,
        leg_ordinal: 0,
    };
    // Each transaction is discarded. Endpoints are synthetic so the exact lower and upper
    // output commitments of the in-flight range are exercised.
    for bytes in [[0; 32], [u8::MAX; 32]] {
        let commitment = PrivacyCommitmentV1::new(bytes);
        let mut tx = block.transaction();
        // Other pools on the same route, on either side of the target in key order, and
        // the target's own nullifier rows, which are outside the output range.
        for pool_id in [PrivacyPoolIdV1::new([1; 32]), PrivacyPoolIdV1::new([3; 32])] {
            let pool = PrivateSettlementPoolKeyV1::new(leg.route, pool_id).unwrap();
            tx.world.private_settlement_staged_locks.insert(
                PrivateSettlementStagedLockKeyV1::Output(PrivateSettlementOutputKeyV1 {
                    pool,
                    commitment,
                }),
                owner.clone(),
            );
        }
        tx.world.private_settlement_staged_locks.insert(
            PrivateSettlementStagedLockKeyV1::Nullifier(PrivateSettlementNullifierKeyV1 {
                pool: target,
                nullifier: PrivacyNullifierV1::new(bytes),
            }),
            owner.clone(),
        );
        let key = PrivateSettlementStagedLockKeyV1::Output(PrivateSettlementOutputKeyV1 {
            pool: target,
            commitment,
        });
        tx.world
            .private_settlement_staged_locks
            .insert(key, owner.clone());
        assert_eq!(
            tx.rotate_private_settlement_pool_policy_v1(
                current.governance_digest,
                replacement.clone()
            ),
            Err(PrivateSettlementGlobalStateErrorV1::Conflict),
        );
        assert_eq!(
            tx.world.private_settlement_governance.get(&target),
            Some(&current)
        );
        tx.world
            .private_settlement_staged_locks
            .remove(key)
            .unwrap();
        assert_eq!(
            tx.rotate_private_settlement_pool_policy_v1(
                current.governance_digest,
                replacement.clone()
            ),
            Ok(PrivateSettlementGlobalStateOutcomeV1::Applied),
        );
        assert_eq!(
            tx.world
                .private_settlement_governance
                .get(&target)
                .unwrap()
                .governance_digest,
            replacement.governance_digest
        );
    }
}
