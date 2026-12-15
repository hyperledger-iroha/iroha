//! Snapshot restore of the private-swap tables at the current cut and at the
//! cut before the last block.
//!
//! The swap statement digest of every fixture bundle is the PROBE digest
//! (`crate::private_swap::protocol::probe`), not the APX1 relation: none of
//! these tests is a genuine-proof test.

use std::collections::BTreeMap;

use iroha_data_model::nexus::{
    PRICED_SETTLEMENT_RESOURCE_LOCKS_V1, PricedBundleStateV1, PricedPrepareBarrierV1,
};

use super::*;
use crate::{
    private_settlement::global_state::PrivateSettlementGlobalStateV1,
    private_swap::tests::{
        PricedCoreFixtureV1, TestLedgerV1, fill_world_with_predecessor, priced_fixture,
        registered_ledger,
    },
};

/// The four World members the private-swap addition installs.
const SWAP_MEMBERS: [&str; 4] = [
    "priced_settlement_bundles",
    "private_swap_head_locks",
    "private_swap_pools",
    "private_swap_transitions",
];

/// The eight serialized baseline note tables both settlement families share.
/// The ninth, the recipient index, is derived from the outputs at decode.
const NOTE_MEMBERS: [&str; 8] = [
    "private_settlement_governance",
    "private_settlement_pools",
    "private_settlement_roots",
    "private_settlement_nullifiers",
    "private_settlement_outputs",
    "private_settlement_staged_locks",
    "private_settlement_receipts",
    "private_settlement_aborts",
];

/// A World whose root runs the private-swap addition, as its governed change
/// set leaves it, holding `current` with `previous` as the cut before the last
/// block.
fn swap_world(previous: &TestLedgerV1, current: &TestLedgerV1) -> World {
    let mut world = World::default();
    // Activation commits a World block, so it precedes the two cuts.
    crate::runtime::activate_additions_for_testing(
        &world,
        crate::runtime::catalog::additions::PRIVATE_SWAP.module,
    )
    .expect("activate the private-swap addition");
    fill_world_with_predecessor(&mut world, previous, current);
    world
}

/// The fixture ledger with one live registration holding one Commit record,
/// the same ledger after the second record completed it, and the barrier.
fn registered_and_completed(
    fixture: &PricedCoreFixtureV1,
) -> (TestLedgerV1, TestLedgerV1, PricedPrepareBarrierV1) {
    let (registered, barrier) = registered_ledger(fixture, true);
    let mut completed = registered.clone();
    assert_eq!(
        completed.record(fixture, (12, 0), &fixture.commit(&barrier, 0, [0, 1, 2])),
        Ok(true)
    );
    (registered, completed, barrier)
}

fn restore_map(map: SnapshotJsonMap<'_>) -> Result<World, json::Error> {
    let ivm = IVM::new(0);
    let seed = IvmSeed {
        ivm: &ivm,
        _marker: PhantomData,
    };
    parse_world(
        &iroha_allocation::AllocationBudget::new(
            iroha_config::parameters::defaults::pipeline::IVM_EXECUTION_MAX_BYTES,
        ),
        map,
        &seed,
    )
    .map_err(crate::state::deserialize::snapshot_format_error_for_test)
}

fn restore(world: &World) -> Result<World, json::Error> {
    let encoded = json::to_json(world).unwrap();
    restore_map(SnapshotJsonMap::parse(&encoded, "world")?)
}

/// `world` as a snapshot writes it: without the members its selection does not install.
fn written(world: &World) -> String {
    let uninstalled =
        crate::runtime::uninstalled_world_members(world.runtime_selection.view().get())
            .unwrap()
            .members;
    let encoded = json::to_json(world).unwrap();
    let members = json_object_members(&encoded).unwrap();
    let written: Vec<String> = members
        .iter()
        .filter(|(key, _)| !uninstalled.iter().any(|member| member == key))
        .map(|(key, raw)| format!("\"{key}\":{raw}"))
        .collect();
    format!("{{{}}}", written.join(","))
}

fn rows<K: mv::Key, V: mv::Value>(cut: &impl mv::storage::StorageReadOnly<K, V>) -> BTreeMap<K, V> {
    cut.iter()
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect()
}

/// One cut of the thirteen settlement tables of `world` as the planners' ledger.
macro_rules! ledger_at {
    ($world:expr, $cut:ident) => {{
        let world: &World = $world;
        TestLedgerV1 {
            notes: PrivateSettlementGlobalStateV1 {
                governance: rows(&world.private_settlement_governance.$cut()),
                pools: rows(&world.private_settlement_pools.$cut()),
                roots: rows(&world.private_settlement_roots.$cut()),
                nullifiers: rows(&world.private_settlement_nullifiers.$cut()),
                outputs: rows(&world.private_settlement_outputs.$cut()),
                recipient_index: rows(&world.private_settlement_recipient_index.$cut()),
                staged_locks: rows(&world.private_settlement_staged_locks.$cut()),
                receipts: rows(&world.private_settlement_receipts.$cut()),
                aborts: rows(&world.private_settlement_aborts.$cut()),
            },
            swap_pools: rows(&world.private_swap_pools.$cut()),
            bundles: rows(&world.priced_settlement_bundles.$cut()),
            head_locks: rows(&world.private_swap_head_locks.$cut()),
            transitions: rows(&world.private_swap_transitions.$cut()),
            ..TestLedgerV1::default()
        }
    }};
}

/// The thirteen tables of a planners' ledger, without what only tests track.
fn tables_of(ledger: &TestLedgerV1) -> TestLedgerV1 {
    TestLedgerV1 {
        notes: ledger.notes.clone(),
        swap_pools: ledger.swap_pools.clone(),
        bundles: ledger.bundles.clone(),
        head_locks: ledger.head_locks.clone(),
        transitions: ledger.transitions.clone(),
        ..TestLedgerV1::default()
    }
}

#[test]
fn a_private_swap_snapshot_restores_both_cuts_of_every_table() {
    let fixture = priced_fixture();
    let (registered, completed, barrier) = registered_and_completed(&fixture);
    let bundle_id = barrier.manifest.intent.bundle_id;
    let world = swap_world(&registered, &completed);
    validate_private_swap_persistence(&world).expect("both cuts validate before encoding");

    let encoded = json::to_json(&world).unwrap();
    let restored = restore(&world).expect("a completed priced settlement restores");

    // Every source byte of the thirteen tables, undo preimages included.
    let reencoded = json::to_json(&restored).unwrap();
    let source = json_object_members(&encoded).unwrap();
    let again = json_object_members(&reencoded).unwrap();
    let raw = |members: &[(&str, &str)], member: &str| {
        members
            .iter()
            .find(|(key, _)| *key == member)
            .map(|(_, raw)| (*raw).to_owned())
    };
    for member in SWAP_MEMBERS.into_iter().chain(NOTE_MEMBERS) {
        let written = raw(&source, member);
        assert!(written.is_some(), "{member} is written");
        assert_eq!(
            raw(&again, member),
            written,
            "{member} restores byte for byte"
        );
    }

    // Current cut: completed, the pool head moved, every lock released.
    assert_eq!(ledger_at!(&restored, view), tables_of(&completed));
    assert!(matches!(
        restored.priced_settlement_bundles.view().get(&bundle_id),
        Some(PricedBundleStateV1::Completed(_))
    ));
    assert!(rows(&restored.private_swap_head_locks.view()).is_empty());
    assert!(rows(&restored.private_settlement_staged_locks.view()).is_empty());
    assert!(rows(&restored.private_settlement_lock_counts.view()).is_empty());
    assert!(rows(&restored.private_settlement_lock_expiries.view()).is_empty());
    assert_eq!(rows(&restored.private_swap_transitions.view()).len(), 1);

    // The predecessor cut retains the live registration with its swap-head lock, its sixteen
    // resource locks and its derived owner count, and no ordinary expiry entry.
    assert_eq!(
        ledger_at!(&restored, block_and_revert),
        tables_of(&registered)
    );
    assert!(matches!(
        restored
            .priced_settlement_bundles
            .block_and_revert()
            .get(&bundle_id),
        Some(PricedBundleStateV1::Registered(_))
    ));
    assert_eq!(
        rows(&restored.private_swap_head_locks.block_and_revert()).len(),
        1
    );
    assert_eq!(
        rows(&restored.private_settlement_staged_locks.block_and_revert()).len(),
        PRICED_SETTLEMENT_RESOURCE_LOCKS_V1
    );
    assert_eq!(
        rows(&restored.private_settlement_lock_counts.block_and_revert()),
        BTreeMap::from([(bundle_id.0, PRICED_SETTLEMENT_RESOURCE_LOCKS_V1)])
    );
    assert!(rows(&restored.private_settlement_lock_expiries.block_and_revert()).is_empty());
    assert!(rows(&restored.private_swap_transitions.block_and_revert()).is_empty());

    // Observing the predecessor consumed nothing: the restored World validates
    // and encodes exactly as before.
    validate_private_swap_persistence(&restored).expect("the restored World validates");
    assert_eq!(json::to_json(&restored).unwrap(), reencoded);
}

#[test]
fn a_live_priced_registration_restores_with_its_locks() {
    let fixture = priced_fixture();
    let (registered, barrier) = registered_ledger(&fixture, false);
    let world = swap_world(&fixture.ledger, &registered);

    let restored = restore(&world).expect("a live priced registration restores");
    assert_eq!(ledger_at!(&restored, view), tables_of(&registered));
    assert_eq!(
        ledger_at!(&restored, block_and_revert),
        tables_of(&fixture.ledger)
    );
    assert_eq!(
        rows(&restored.private_settlement_lock_counts.view()),
        BTreeMap::from([(
            barrier.manifest.intent.bundle_id.0,
            PRICED_SETTLEMENT_RESOURCE_LOCKS_V1
        )])
    );
    // A priced registration is released only by its own carrier: the ordinary
    // block-start sweep reads this index and must find nothing.
    assert!(rows(&restored.private_settlement_lock_expiries.view()).is_empty());
    assert!(rows(&restored.private_settlement_lock_counts.block_and_revert()).is_empty());
}

#[test]
fn restore_refuses_a_damaged_current_or_predecessor_swap_cut() {
    let fixture = priced_fixture();
    let (registered, completed, barrier) = registered_and_completed(&fixture);
    let pool_id = barrier.manifest.intent.swap.pool_id;
    let mut unlocked = registered.clone();
    unlocked
        .head_locks
        .remove(&pool_id)
        .expect("live head lock");

    // Current cut: a live registration without its head lock.
    let error = restore(&swap_world(&fixture.ledger, &unlocked))
        .err()
        .expect("a damaged current cut is refused");
    let error = error.to_string();
    assert!(
        error.contains("invalid current private-swap projection") && error.contains("head lock"),
        "{error}"
    );

    // Predecessor cut: the same damage in the state a replaced last block
    // would return to, under a valid current cut.
    let world = swap_world(&unlocked, &completed);
    assert!(
        crate::state::private_swap_execution::validate_private_settlement_and_swap_world_v1(
            &world, None
        )
        .is_ok(),
        "the current cut alone is valid"
    );
    let error = restore(&world)
        .err()
        .expect("a damaged predecessor cut is refused");
    let error = error.to_string();
    assert!(
        error.contains("invalid predecessor private-swap projection")
            && error.contains("head lock"),
        "{error}"
    );

    // The undamaged pair restores.
    restore(&swap_world(&registered, &completed)).expect("both valid cuts restore");
}

#[test]
fn a_swap_row_under_ordinary_rows_is_not_validated_as_ordinary_state() {
    // The ordinary validator alone refuses the shared rows of a priced
    // completion, so a World with swap rows must take the union validator.
    let fixture = priced_fixture();
    let (registered, completed, _) = registered_and_completed(&fixture);
    let world = swap_world(&registered, &completed);
    assert!(
        crate::private_settlement::global_state::validate_private_settlement_persisted_state_v1(
            &world.private_settlement_governance.view(),
            &world.private_settlement_pools.view(),
            &world.private_settlement_roots.view(),
            &world.private_settlement_nullifiers.view(),
            &world.private_settlement_outputs.view(),
            &world.private_settlement_recipient_index.view(),
            &world.private_settlement_staged_locks.view(),
            &world.private_settlement_receipts.view(),
            &world.private_settlement_aborts.view(),
        )
        .is_err(),
        "priced rows are not ordinary private-settlement state"
    );
    restore(&world).expect("the union validator accepts them");

    // Dropping the four swap tables from such a state is refused: the note
    // rows then name a priced receipt that no longer exists.
    let mut stripped = completed.clone();
    stripped.swap_pools.clear();
    stripped.bundles.clear();
    stripped.head_locks.clear();
    stripped.transitions.clear();
    let error = restore(&swap_world(&stripped, &stripped))
        .err()
        .expect("note rows without their priced receipt are refused");
    assert!(
        error.to_string().contains("private_settlement_state"),
        "{error}"
    );
}

#[test]
fn the_private_swap_members_follow_the_selection() {
    let fixture = priced_fixture();
    let (registered, completed, _) = registered_and_completed(&fixture);

    // Installed by the addition: each member is authoritative and cannot be left out.
    let encoded = written(&swap_world(&registered, &completed));
    for member in SWAP_MEMBERS {
        let mut map = SnapshotJsonMap::parse_world_fixture(&encoded).unwrap();
        map.omit_uninstalled_world_members().unwrap();
        assert!(map.remove(member).is_some(), "{member} is written");
        let error = restore_map(map)
            .err()
            .expect("a missing authoritative member is refused");
        assert!(error.to_string().contains(member), "{member}: {error}");
    }
    let mut map = SnapshotJsonMap::parse_world_fixture(&encoded).unwrap();
    map.omit_uninstalled_world_members().unwrap();
    let restored = restore_map(map).expect("the written snapshot restores");
    assert_eq!(ledger_at!(&restored, view), tables_of(&completed));
    assert_eq!(
        ledger_at!(&restored, block_and_revert),
        tables_of(&registered)
    );

    // On the baseline the members are uninstalled: snapshots leave them out and
    // a restore reads them empty, exactly as on a release without the addition.
    let baseline = World::default();
    let uninstalled =
        crate::runtime::uninstalled_world_members(baseline.runtime_selection.view().get())
            .unwrap()
            .members;
    for member in SWAP_MEMBERS {
        assert!(uninstalled.contains(&member), "{member} is uninstalled");
    }
    let encoded = written(&baseline);
    for member in SWAP_MEMBERS {
        assert!(
            !encoded.contains(&format!("\"{member}\":")),
            "{member} stays out of a baseline snapshot"
        );
    }
    let mut map = SnapshotJsonMap::parse_world_fixture(&encoded).unwrap();
    map.omit_uninstalled_world_members().unwrap();
    let restored = restore_map(map).expect("a baseline World restores without the members");
    assert!(
        crate::private_swap::recovery::private_swap_tables_are_empty_v1(
            &restored.private_swap_pools.view(),
            &restored.priced_settlement_bundles.view(),
            &restored.private_swap_head_locks.view(),
            &restored.private_swap_transitions.view(),
        )
    );
}
