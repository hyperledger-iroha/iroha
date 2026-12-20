//! Exercise lookup and mutation costs separately from chain setup and signing.
use super::*;
use crate::{kura::Kura, query::store::LiveQueryStore, smartcontracts::Execute};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    isi::{Grant, Revoke},
    prelude::Registrable,
    role::Role,
};
use iroha_primitives::{json::Json, nonzero};
use iroha_test_samples::ALICE_ID;
use std::{hint::black_box, time::Instant};

fn median_ns(mut action: impl FnMut()) -> u128 {
    action();
    let mut samples = [0; 31];
    for sample in &mut samples {
        let start = Instant::now();
        action();
        *sample = start.elapsed().as_nanos();
    }
    samples.sort_unstable();
    samples[15]
}

#[test]
#[ignore = "manual role cost measurement, run alone with --nocapture"]
fn role_operation_costs() {
    for (held, tokens, padding, unrelated) in [
        (1, 1, 0, 0),
        (1, 1, 0, 5000),
        (64, 1, 0, 0),
        (128, 1, 0, 0),
        (1, 1, 8192, 0),
        (1, 1, 32640, 0),
        (1, 256, 64, 0),
        (64, 256, 64, 0),
        (128, 256, 64, 0),
    ] {
        let mut world = World::new();
        // The 128-role rows deliberately measure a counterfactual limit.
        // Spread unrelated assignments over separate bounded account prefixes.
        let others: Vec<_> = (0..(unrelated + 63) / 64)
            .map(|i| {
                let key = KeyPair::from_seed(vec![1 + i as u8; 32], Algorithm::Ed25519);
                AccountId::new(key.public_key().clone())
            })
            .collect();
        for i in 0..held + unrelated {
            let id: RoleId = format!("r{i}").parse().unwrap();
            let mut role = Role::new(id.clone(), ALICE_ID.clone());
            if i < held {
                for j in 0..tokens {
                    let payload = Json::new(format!("{j}{}", "x".repeat(padding)));
                    role =
                        role.add_permission(Permission::new("CanRegisterDomain".into(), payload));
                }
            }
            let mut row = role.build(&ALICE_ID);
            row.ensure_permission_epochs(1);
            world.roles.insert(id.clone(), row);
            world.grant_role_for_tests(
                if i < held {
                    ALICE_ID.clone()
                } else {
                    others[(i - held) / 64].clone()
                },
                id,
            );
        }
        let state = State::new_for_testing(
            world,
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, 0, 0));
        let mut tx = block.transaction();
        let id: RoleId = "r0".parse().unwrap();
        let probe = Permission::new("CanRegisterDomain".into(), Json::new(()));
        // Keep the former full-table filter as a reference for both account
        // order and the cost of unrelated rows on exactly the same overlay.
        let scan = median_ns(|| {
            let owners: Vec<_> = tx
                .world
                .account_roles
                .iter()
                .filter(|(key, ())| key.id == id)
                .map(|(key, ())| key.account.clone())
                .collect();
            assert_eq!(owners, vec![ALICE_ID.clone()]);
        });
        let members = median_ns(|| {
            assert_eq!(tx.accounts_with_role(&id), vec![ALICE_ID.clone()]);
        });
        let summary = median_ns(|| {
            black_box(tx.build_permission_summary(&ALICE_ID));
        });
        let lookup = median_ns(|| {
            let hit = tx
                .world
                .account_roles_iter(&ALICE_ID)
                .any(|id| tx.world.roles.get(id).unwrap().permissions.contains(&probe));
            assert!(!black_box(hit));
        });
        let edit = median_ns(|| {
            Grant::role_permission(probe.clone(), id.clone())
                .execute(&ALICE_ID, &mut tx)
                .unwrap();
            Revoke::role_permission(probe.clone(), id.clone())
                .execute(&ALICE_ID, &mut tx)
                .unwrap();
        });
        println!(
            "held={held} tokens={tokens} padding={padding} unrelated={unrelated} scan_ns={scan} members_ns={members} summary_ns={summary} lookup_ns={lookup} grant_revoke_ns={edit}"
        );
    }
}
