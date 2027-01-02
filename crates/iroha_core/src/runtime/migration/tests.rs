//! One migration end to end at the level the kernel drives it: three governed change sets, the
//! bounded stages between them, and the write barrier at the end of every block.

use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair, PublicKey};
use iroha_data_model::{
    NetworkId,
    account::AccountId,
    runtime::lifecycle::{
        ChangeSetRecordV1, ChangeSetStatusV1, RuntimeNoticeV1, SupportAttestationV1,
    },
};

use super::*;

mod funding_tests;
mod refusal_tests;
use crate::{
    runtime::{
        catalog::{
            MigrationStep,
            additions::test_additions::MIGRATED,
            migrations::test_migrations::{FROM, MODULE, SEQUENCES, TO, successor},
            test_catalog,
        },
        change_set::{PublishedDefinitions, activate_due},
    },
    state::{World, WorldReadOnly as _},
};

fn network() -> NetworkId {
    NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::prehashed([0x11; 32])))
}

fn validators() -> Vec<KeyPair> {
    (1..=4)
        .map(|seed| KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519))
        .collect()
}

fn committee() -> Vec<PublicKey> {
    validators()
        .iter()
        .map(|pair| pair.public_key().clone())
        .collect()
}

fn account(seed: u8) -> AccountId {
    AccountId::new(
        KeyPair::from_seed(vec![0x40 + seed; 32], Algorithm::Ed25519)
            .public_key()
            .clone(),
    )
}

/// The accounts of the test rows, in the key order the stages copy them.
fn accounts() -> Vec<AccountId> {
    let mut accounts: Vec<AccountId> = (1..=5).map(account).collect();
    accounts.sort();
    accounts
}

/// Install the migration's old storage on the root of `world`, as an earlier change set did.
fn install_old_storage(world: &World) {
    let catalog = release_catalog().unwrap();
    let storage = catalog.world_storage[FROM];
    let mut block = world.block();
    block
        .runtime_definitions
        .insert(storage, catalog.definitions[&storage].clone());
    let selection = block.runtime_selection.get_mut();
    selection.installed_storage.push(storage);
    selection.installed_storage.sort_unstable();
    block.commit();
}

/// A World of a release that adds the `MIGRATED` storage and the lifecycle addition and
/// compiles the `SEQUENCES` migration, with the lifecycle State active, the old storage
/// installed and five old rows.
fn world() -> World {
    let world = World::default();
    crate::runtime::activate_additions_for_testing(&world, RUNTIME_LIFECYCLE.module)
        .expect("activate the lifecycle addition");
    install_old_storage(&world);
    let mut block = world.block();
    for (index, account) in accounts().into_iter().enumerate() {
        block
            .tx_sequences
            .insert(account, u64::try_from(index).unwrap() + 1);
    }
    block.commit();
    world
}

/// Record `change` as scheduled and attested by every validator, so it activates at its height.
fn schedule(world: &World, change: &ChangeSetV1) {
    let attestations = validators()
        .iter()
        .map(|pair| {
            SupportAttestationV1 {
                network: change.network,
                root: change.root,
                change_set: change.id().unwrap(),
                predecessor: change.predecessor,
                successor: change.successor,
                tested_checkpoint: 1,
                valid_from: 0,
                valid_until: u64::MAX,
                release: [0x44; 32],
                validator: pair.public_key().clone(),
            }
            .sign(pair.private_key())
            .unwrap()
        })
        .collect::<Vec<_>>();
    let mut record = awaiting_support(change);
    for attestation in attestations {
        crate::runtime::change_set::record_attestation(&mut record, attestation);
    }
    let mut block = world.block();
    block
        .runtime_change_sets
        .insert(change.id().unwrap(), record);
    block.commit();
}

fn awaiting_support(change: &ChangeSetV1) -> ChangeSetRecordV1 {
    ChangeSetRecordV1 {
        support_window_blocks: std::num::NonZeroU64::MIN,
        change_set: change.clone(),
        status: ChangeSetStatusV1::Scheduled,
        proposed_ms: 0,
        approved_height: 1,
        approved_ms: 0,
        notice: RuntimeNoticeV1 {
            blocks: 1,
            ms: 0,
            approval_cushion_ms: 0,
        },
        attestations: Vec::new(),
    }
}

/// Draft and schedule one step of the migration at `height`.
fn schedule_step(world: &World, step: MigrationStep, height: u64) -> ChangeSetV1 {
    let view = world.view();
    let change = draft_step(&view, network(), MODULE, step, height, [0x55; 32])
        .unwrap_or_else(|error| panic!("draft {step:?}: {error}"));
    drop(view);
    schedule(world, &change);
    change
}

/// Execute the block at `height` as the kernel does: the height's change sets and migration
/// stages in the block-start transaction, then `writes` as the block's own execution, then the
/// write barrier as the block's last World write.
fn run_block(world: &World, height: u64, writes: impl FnOnce(&mut crate::state::WorldBlock<'_>)) {
    let mut block = world.block();
    let mut transaction = block
        .transaction_without_telemetry(iroha_config::parameters::actual::LaneConfig::default(), 0);
    activate_due(&mut transaction, height, 1_000, &committee()).expect("block start");
    transaction.apply();
    run_stages_for_testing(&mut block, height).expect("migration stages complete");
    writes(&mut block);
    barrier(&mut block, height).expect("migration barrier completes");
    block.commit();
}

fn run_stages_for_testing(world: &mut WorldBlock<'_>, height: u64) -> MigrationBoundaryResult<()> {
    let lane_map = std::collections::BTreeMap::new();
    let mut quantity_candidate =
        crate::state::fastpq_quantity_capture::QuantityCandidateArchive::default();
    run_stages(
        world,
        height,
        &mut MigrationContext {
            current_slot: 0,
            lane_map: &lane_map,
            quantity_candidate: &mut quantity_candidate,
            #[cfg(feature = "telemetry")]
            telemetry: None,
            world_lifetime: core::marker::PhantomData,
        },
    )
}

fn migration_id(world: &World) -> DefinitionId {
    let view = world.view();
    release_catalog()
        .unwrap()
        .migration_definition(MODULE, view.runtime_selection())
        .expect("compiled migration")
        .0
}

fn record(world: &World) -> MigrationRecordV1 {
    let id = migration_id(world);
    world
        .view()
        .runtime_migrations()
        .get(&id)
        .cloned()
        .expect("migration record")
}

fn status_of(world: &World, change: &ChangeSetV1) -> ChangeSetStatusV1 {
    world
        .view()
        .runtime_change_sets()
        .get(&change.id().unwrap())
        .expect("recorded change set")
        .status
}

/// Old rows and successor rows, each sorted by key.
fn rows(world: &World) -> (Vec<(AccountId, u64)>, Vec<(Hash, bool)>) {
    let view = world.view();
    (
        view.tx_sequences()
            .iter()
            .map(|(account, sequence)| (account.clone(), *sequence))
            .collect(),
        view.viral_bonus_paid()
            .iter()
            .map(|(key, value)| (*key, *value))
            .collect(),
    )
}

/// The successor rows an exact copy of `old` holds, sorted by key.
fn copied(old: &[(AccountId, u64)]) -> Vec<(Hash, bool)> {
    let mut copied: Vec<(Hash, bool)> = old
        .iter()
        .map(|(account, sequence)| successor(account, *sequence).unwrap())
        .collect();
    copied.sort();
    copied
}

fn with_migration<T>(body: impl FnOnce() -> T) -> T {
    test_catalog::with_release(&[MIGRATED, RUNTIME_LIFECYCLE], &[SEQUENCES], body)
}

#[test]
fn a_migration_copies_cuts_over_drains_and_retires_its_old_storage() {
    with_migration(|| {
        let world = world();
        let accounts = accounts();
        let catalog = release_catalog().unwrap();
        let (from, to) = (catalog.world_storage[FROM], catalog.world_storage[TO]);
        let installs = |world: &World, storage| {
            world
                .view()
                .runtime_selection()
                .installed_storage
                .binary_search(&storage)
                .is_ok()
        };
        assert!(installs(&world, from) && !installs(&world, to));

        // Start: the successor is installed and every block copies two rows.
        let start = schedule_step(&world, MigrationStep::Start, 10);
        run_block(&world, 10, |_| {});
        assert_eq!(status_of(&world, &start), ChangeSetStatusV1::Activated(10));
        assert!(installs(&world, to));
        let staged = record(&world);
        assert_eq!(
            (staged.status, staged.started_at, staged.rows, staged.stages),
            (MigrationStatusV1::Running, 10, 2, 1)
        );
        let (old, new) = rows(&world);
        assert_eq!(new, copied(&old[..2]), "the first two rows are staged");

        // The barrier mirrors what the block writes at or before the cursor: a changed row and
        // a removed row. A row after the cursor waits for its stage.
        run_block(&world, 11, |block| {
            block.tx_sequences.insert(accounts[0].clone(), 100);
            block.tx_sequences.remove(accounts[1].clone());
            block.tx_sequences.insert(accounts[4].clone(), 7);
        });
        let (old, new) = rows(&world);
        assert_eq!(old.len(), 4);
        assert_eq!(new, copied(&old[..3]), "rows up to the cursor are exact");
        assert_eq!(record(&world).rows, 4);

        // A cutover before the copy is complete lapses.
        let early = schedule_step(&world, MigrationStep::CutOver, 12);
        run_block(&world, 12, |_| {});
        assert_eq!(status_of(&world, &early), ChangeSetStatusV1::Lapsed(12));
        let complete = record(&world);
        assert_eq!(complete.status, MigrationStatusV1::Complete(12));
        assert_eq!(complete.rows, 5);
        let (old, new) = rows(&world);
        assert_eq!(new, copied(&old), "the successor is an exact copy");

        // The barrier keeps holding until the cutover.
        run_block(&world, 13, |block| {
            block.tx_sequences.insert(accounts[2].clone(), 8);
        });
        let (old, new) = rows(&world);
        assert_eq!(new, copied(&old));
        assert_eq!(record(&world).status, MigrationStatusV1::Complete(12));

        // A retirement before the old storage is drained lapses.
        let hasty = schedule_step(&world, MigrationStep::Retire, 14);
        run_block(&world, 14, |_| {});
        assert_eq!(status_of(&world, &hasty), ChangeSetStatusV1::Lapsed(14));
        assert!(installs(&world, from));

        // Cutover: the successor is authoritative and the old rows drain, two a block.
        let cutover = schedule_step(&world, MigrationStep::CutOver, 15);
        run_block(&world, 15, |_| {});
        assert_eq!(
            status_of(&world, &cutover),
            ChangeSetStatusV1::Activated(15)
        );
        assert_eq!(record(&world).status, MigrationStatusV1::CutOver(15));
        let successor_rows = rows(&world).1;
        run_block(&world, 16, |_| {});
        assert_eq!(rows(&world).0.len(), 2);
        assert_eq!(record(&world).status, MigrationStatusV1::CutOver(15));
        run_block(&world, 17, |_| {});
        assert!(rows(&world).0.is_empty());
        assert_eq!(record(&world).status, MigrationStatusV1::Drained(17));
        assert_eq!(
            rows(&world).1,
            successor_rows,
            "draining leaves the successor alone"
        );

        // Retirement adds exactly the empty old storage to the already omitted members.
        // Independently dormant owners (including generic carrier backing) stay omitted.
        let mut omitted =
            crate::runtime::uninstalled_world_members(world.view().runtime_selection())
                .unwrap()
                .members;
        assert!(!omitted.contains(&"tx_sequences"));
        omitted.push("tx_sequences");
        omitted.sort_unstable();
        let migration = migration_id(&world);
        let retire = schedule_step(&world, MigrationStep::Retire, 18);
        run_block(&world, 18, |_| {});
        assert_eq!(status_of(&world, &retire), ChangeSetStatusV1::Activated(18));
        assert!(!installs(&world, from) && installs(&world, to));
        let view = world.view();
        assert!(
            view.runtime_selection()
                .active
                .binary_search(&migration)
                .is_err()
        );
        assert_eq!(
            view.runtime_migrations()
                .get(&migration)
                .map(|record| record.status),
            Some(MigrationStatusV1::Drained(17)),
            "the record stays as the retirement receipt"
        );
        assert_eq!(
            crate::runtime::uninstalled_world_members(view.runtime_selection())
                .unwrap()
                .members,
            omitted,
            "only the retired field additionally leaves snapshots"
        );
    });
}

#[test]
fn a_restriction_suspends_a_migration_and_a_stale_write_stops_its_drain() {
    with_migration(|| {
        let world = world();
        let accounts = accounts();
        schedule_step(&world, MigrationStep::Start, 10);
        run_block(&world, 10, |_| {});
        assert_eq!(record(&world).rows, 2);

        // Closing the migration's admission suspends its stages; the barrier keeps holding.
        let migration = migration_id(&world);
        let restrict = |world: &World, restriction: Option<RestrictionV1>| {
            let mut block = world.block();
            let selection = block.runtime_selection.get_mut();
            selection
                .restrictions
                .retain(|entry| entry.definition != migration);
            if let Some(restriction) = restriction {
                selection.restrictions.push(
                    iroha_data_model::runtime::definition::RestrictionEntryV1 {
                        definition: migration,
                        restriction,
                    },
                );
                selection.restrictions.sort_by_key(|entry| entry.definition);
            }
            block.commit();
        };
        restrict(&world, Some(RestrictionV1::AdmissionClosed(11)));
        run_block(&world, 11, |block| {
            block.tx_sequences.insert(accounts[0].clone(), 50);
        });
        let suspended = record(&world);
        assert_eq!((suspended.rows, suspended.stages), (2, 1));
        let (old, new) = rows(&world);
        assert_eq!(new, copied(&old[..2]), "the barrier holds while suspended");

        // Lifting the restriction resumes from the committed cursor.
        restrict(&world, None);
        run_block(&world, 12, |_| {});
        run_block(&world, 13, |_| {});
        assert_eq!(record(&world).status, MigrationStatusV1::Complete(13));

        // After the cutover a write that still reaches the old storage stops the drain.
        restrict(&world, Some(RestrictionV1::CompletionOnly(14)));
        run_block(&world, 14, |_| {});
        assert_eq!(record(&world).status, MigrationStatusV1::CutOver(14));
        run_block(&world, 15, |block| {
            block.tx_sequences.insert(accounts[4].clone(), 9);
        });
        assert_eq!(record(&world).status, MigrationStatusV1::StaleWrite(15));
        let remaining = rows(&world).0.len();
        run_block(&world, 16, |_| {});
        assert_eq!(
            rows(&world).0.len(),
            remaining,
            "a stale write stops the drain"
        );
    });
}

#[test]
fn live_barrier_mirrors_the_stage_fault_sentinel_before_and_after_copy_completion() {
    with_migration(|| {
        let world = world();
        let accounts = accounts();
        schedule_step(&world, MigrationStep::Start, 10);

        // The first copying stage stores the even sequence 2. A later write in the same
        // block changes that staged source row to the odd sentinel; it must reach the barrier.
        run_block(&world, 10, |block| {
            block.tx_sequences.insert(accounts[1].clone(), u64::MAX);
        });
        let (old, new) = rows(&world);
        assert_eq!(old[1], (accounts[1].clone(), u64::MAX));
        let staged_key = successor(&accounts[1], 0).unwrap().0;
        assert!(
            new.contains(&(staged_key, true)),
            "the barrier kept a stale even value"
        );
        assert_eq!(new, copied(&old[..2]));
        assert_eq!(record(&world).status, MigrationStatusV1::Running);

        run_block(&world, 11, |_| {});
        run_block(&world, 12, |_| {});
        assert_eq!(record(&world).status, MigrationStatusV1::Complete(12));
        let (old, new) = rows(&world);
        assert_eq!(new, copied(&old));

        // Completed copying still owes the live barrier. Change another even row so a stale
        // successor is observable, then verify the governed cutover preserves the exact copy.
        run_block(&world, 13, |block| {
            block.tx_sequences.insert(accounts[3].clone(), u64::MAX);
        });
        let (old, new) = rows(&world);
        assert_eq!(old[3], (accounts[3].clone(), u64::MAX));
        let completed_key = successor(&accounts[3], 0).unwrap().0;
        assert!(
            new.contains(&(completed_key, true)),
            "the completed barrier kept a stale even value"
        );
        assert_eq!(new, copied(&old));
        assert_eq!(record(&world).status, MigrationStatusV1::Complete(12));

        let cutover = schedule_step(&world, MigrationStep::CutOver, 14);
        run_block(&world, 14, |_| {});
        assert_eq!(
            status_of(&world, &cutover),
            ChangeSetStatusV1::Activated(14)
        );
        assert_eq!(record(&world).status, MigrationStatusV1::CutOver(14));
        let (old, new) = rows(&world);
        assert_eq!(new, copied(&old));
    });
}

#[test]
fn completed_copy_mirrors_inserts_beyond_the_cursor_even_for_an_empty_source() {
    with_migration(|| {
        let accounts = accounts();
        for retained in [0, 2] {
            let world = world();
            let mut setup = world.block();
            for key in &accounts[retained..] {
                setup.tx_sequences.remove(key.clone());
            }
            setup.commit();
            schedule_step(&world, MigrationStep::Start, 10);
            // The final stage runs before this block's own writes. No later stage will
            // visit this new key, so the same block's barrier must already cover it.
            run_block(&world, 10, |block| {
                block.tx_sequences.insert(accounts[3].clone(), 3);
            });
            let completed = record(&world);
            assert_eq!(completed.status, MigrationStatusV1::Complete(10));
            assert_eq!(completed.cursor.is_empty(), retained == 0);
            let (old, new) = rows(&world);
            assert_eq!(new, copied(&old));

            run_block(&world, 11, |block| {
                block.tx_sequences.remove(accounts[3].clone());
                block.tx_sequences.insert(accounts[4].clone(), 4);
            });
            assert_eq!(record(&world), completed);
            let cutover = schedule_step(&world, MigrationStep::CutOver, 12);
            run_block(&world, 12, |_| {});
            assert_eq!(
                status_of(&world, &cutover),
                ChangeSetStatusV1::Activated(12)
            );
            let (old, new) = rows(&world);
            assert_eq!(new, copied(&old));
        }
    });
}

#[test]
fn a_failing_stage_faults_the_migration_without_writing() {
    with_migration(|| {
        let world = world();
        let accounts = accounts();
        // A copying-stage fault sentinel lies in the second batch. The shared row transform
        // remains total so the barrier can still mirror every already-staged source row.
        let mut block = world.block();
        block.tx_sequences.insert(accounts[3].clone(), u64::MAX);
        block.commit();
        schedule_step(&world, MigrationStep::Start, 10);
        run_block(&world, 10, |_| {});
        let staged = rows(&world).1;
        run_block(&world, 11, |_| {});
        let faulted = record(&world);
        assert_eq!(faulted.status, MigrationStatusV1::Faulted(11));
        assert_eq!((faulted.rows, faulted.stages), (2, 1));
        assert_eq!(rows(&world).1, staged, "the failing stage wrote nothing");
        run_block(&world, 12, |block| {
            block.tx_sequences.insert(accounts[0].clone(), 3);
        });
        assert_eq!(record(&world).status, MigrationStatusV1::Faulted(11));
        let (old, new) = rows(&world);
        assert_eq!(
            new,
            copied(&old[..2]),
            "the barrier of a faulted migration keeps the staged rows exact"
        );
    });
}

#[test]
fn a_root_without_the_lifecycle_state_admits_no_migration() {
    with_migration(|| {
        let world = World::default();
        install_old_storage(&world);
        let view = world.view();
        let catalog = release_catalog().unwrap();
        assert!(!lifecycle_installed(view.runtime_selection()));
        // The draft is closed over the published definitions, but the root refuses its effect.
        let change = draft_step(&view, network(), MODULE, MigrationStep::Start, 10, [0; 32])
            .expect("a structurally valid start");
        let applied = change
            .apply(
                view.runtime_selection(),
                &PublishedDefinitions(view.runtime_definitions()),
            )
            .expect("the start applies to the baseline");
        let reason = unsupported_transition(
            &change,
            false,
            view.runtime_selection(),
            view.runtime_selection(),
            &applied.selection,
            &catalog.definitions,
        )
        .expect("a root without the engine refuses a migration");
        assert!(
            reason.contains("unimplemented migration execution"),
            "{reason}"
        );
    });
}

#[test]
fn inactive_migration_cannot_authorize_retirement_or_leave_an_orphan_cursor() {
    with_migration(|| {
        let world = world();
        let original = rows(&world);
        let catalog = release_catalog().unwrap();
        let migration = migration_id(&world);
        let from = catalog.world_storage[FROM];
        let selection = world.view().runtime_selection().clone();
        for step in [MigrationStep::CutOver, MigrationStep::Retire] {
            assert!(draft_step(&world.view(), network(), MODULE, step, 10, [0; 32]).is_err());
        }
        // A hand-authored change can still be closed over its published definitions.
        // Even unanimous support cannot turn the identity exclusion into a drain.
        for (height, retire) in [(10, true), (11, false)] {
            let view = world.view();
            let mut change = draft_step(
                &view,
                network(),
                MODULE,
                MigrationStep::Start,
                height,
                [0; 32],
            )
            .unwrap();
            let mut successor = selection.clone();
            change.transitions.clear();
            if retire {
                successor.installed_storage.retain(|id| *id != from);
                change
                    .transitions
                    .push(SelectionTransitionV1::RetireStorage(from));
            } else {
                change
                    .transitions
                    .push(SelectionTransitionV1::Activate(migration));
            }
            change.transitions.extend([
                SelectionTransitionV1::Restrict {
                    definition: migration,
                    restriction: RestrictionKindV1::Disabled,
                },
                SelectionTransitionV1::Deactivate(migration),
            ]);
            change.successor = successor.id().unwrap();
            change
                .apply(
                    &selection,
                    &PublishedDefinitions(view.runtime_definitions()),
                )
                .expect("the selection alone cannot authorize these migration effects");
            drop(view);
            schedule(&world, &change);
            run_block(&world, height, |_| {});
            assert_eq!(
                status_of(&world, &change),
                ChangeSetStatusV1::Lapsed(height)
            );
            assert_eq!(rows(&world), original);
            let view = world.view();
            assert_eq!(view.runtime_selection(), &selection);
            assert!(view.runtime_definitions().get(&migration).is_none());
            assert!(view.runtime_migrations().is_empty());
        }
    });
}

#[test]
fn an_inactive_exclusion_cannot_replace_the_live_migration_cursor() {
    use crate::runtime::catalog::migrations::MigrationAddition;
    let second = MigrationAddition {
        module: "iroha.test.migration.second",
        ..SEQUENCES
    };
    let third = MigrationAddition {
        module: "iroha.test.migration.third",
        ..SEQUENCES
    };
    test_catalog::with_release(
        &[MIGRATED, RUNTIME_LIFECYCLE],
        &[SEQUENCES, second, third],
        || {
            let world = world();
            schedule_step(&world, MigrationStep::Start, 10);
            run_block(&world, 10, |_| {});
            let first = migration_id(&world);
            let mut current = first;
            for (height, module) in [(11, second.module), (12, third.module)] {
                let view = world.view();
                let mut change = draft_step(
                    &view,
                    network(),
                    module,
                    MigrationStep::Start,
                    height,
                    [0; 32],
                )
                .unwrap();
                let mut successor = view.runtime_selection().clone();
                let (next, _) = release_catalog()
                    .unwrap()
                    .migration_definition(module, &successor)
                    .unwrap();
                let index = successor.active.binary_search(&current).unwrap();
                successor.active[index] = next;
                successor.active.sort_unstable();
                change.successor = successor.id().unwrap();
                // At height 12 the exclusion of the already replaced first migration
                // precedes the deactivation of the one that actually owns the barrier.
                for id in [Some(first), (current != first).then_some(current)]
                    .into_iter()
                    .flatten()
                {
                    change.transitions.extend([
                        SelectionTransitionV1::Restrict {
                            definition: id,
                            restriction: RestrictionKindV1::Disabled,
                        },
                        SelectionTransitionV1::Deactivate(id),
                    ]);
                }
                drop(view);
                schedule(&world, &change);
                run_block(&world, height, |_| {});
                assert_eq!(
                    status_of(&world, &change),
                    ChangeSetStatusV1::Activated(height)
                );
                let view = world.view();
                assert_eq!(view.runtime_selection(), &successor);
                assert_eq!(
                    view.runtime_migrations().get(&current).unwrap().status,
                    MigrationStatusV1::Replaced(height)
                );
                assert_eq!(
                    view.runtime_migrations().get(&first).unwrap().status,
                    MigrationStatusV1::Replaced(11)
                );
                current = next;
            }
            let view = world.view();
            let latest = view.runtime_migrations().get(&current).unwrap();
            assert_eq!(latest.status, MigrationStatusV1::Complete(12));
            assert_eq!((latest.started_at, latest.rows, latest.stages), (10, 5, 3));
            let (old, new) = rows(&world);
            assert_eq!(new, copied(&old));
        },
    );
}

#[test]
fn the_change_sets_of_a_migration_are_structurally_bound() {
    with_migration(|| {
        let world = world();
        let catalog = release_catalog().unwrap();
        schedule_step(&world, MigrationStep::Start, 10);
        run_block(&world, 10, |_| {});
        let view = world.view();
        let current = view.runtime_selection().clone();
        let (migration, descriptor) = catalog.migration_definition(MODULE, &current).unwrap();
        let unsupported = |transitions: Vec<SelectionTransitionV1>| {
            let change = ChangeSetV1 {
                network: network(),
                root: iroha_data_model::runtime::lifecycle::RootScopeV1::Universal,
                predecessor: current.id().unwrap(),
                successor: current.id().unwrap(),
                effective_height: 20,
                publish: Vec::new(),
                transitions,
                qualification: [0; 32],
            };
            unsupported_transition(
                &change,
                false,
                &current,
                &current,
                &current,
                &catalog.definitions,
            )
        };
        let from = descriptor.from[0];
        // Storage is retired only with its migration, and a migration is deactivated only by
        // retiring its old storage or by a replacement.
        assert!(
            unsupported(vec![SelectionTransitionV1::RetireStorage(from)])
                .is_some_and(|reason| reason.contains("outside the retirement"))
        );
        assert!(
            unsupported(vec![SelectionTransitionV1::Deactivate(migration)])
                .is_some_and(|reason| reason.contains("deactivated only"))
        );
        assert_eq!(
            unsupported(vec![
                SelectionTransitionV1::RetireStorage(from),
                SelectionTransitionV1::Deactivate(migration),
            ]),
            None
        );
        assert_eq!(
            unsupported(vec![SelectionTransitionV1::Restrict {
                definition: migration,
                restriction: RestrictionKindV1::CompletionOnly,
            }]),
            None,
            "the cutover is structurally an ordinary restriction"
        );
        // An identity cutover's retirements belong to no migration.
        let identity = ChangeSetV1 {
            network: network(),
            root: iroha_data_model::runtime::lifecycle::RootScopeV1::Universal,
            predecessor: current.id().unwrap(),
            successor: current.id().unwrap(),
            effective_height: 20,
            publish: Vec::new(),
            transitions: vec![SelectionTransitionV1::RetireStorage(from)],
            qualification: [0; 32],
        };
        assert_eq!(
            unsupported_transition(
                &identity,
                true,
                &current,
                &current,
                &current,
                &catalog.definitions
            ),
            None
        );
    });
}

/// The universal release uses the native lifecycle engine and its real validator support checks.
#[test]
fn stock_replay_requires_staging_then_moves_every_owner_and_drains() {
    use crate::runtime::{catalog::additions::STOCK_REPLAY, stock_replay};
    use iroha_data_model::runtime::lifecycle::RootScopeV1;
    let mut world = World::default();
    crate::runtime::keyed_state::install_for_test(&mut world);
    crate::runtime::activate_additions_for_testing(&world, RUNTIME_LIFECYCLE.module).unwrap();
    let catalog = release_catalog().unwrap();
    let source = catalog.world_storage["world.game_sessions"];
    let target = catalog.world_storage["world.replay_game_sessions"];
    let (id, _) = catalog
        .migration_definition(stock_replay::MIGRATION, world.view().runtime_selection())
        .unwrap();
    let mut keys: Vec<_> = (0..5).map(|i| Hash::new([i])).collect();
    keys.sort_unstable();
    let mut block = world.block();
    for &key in &keys {
        block
            .game_sessions
            .insert(key, crate::state::original_session_for_test(key));
    }
    block.commit();
    let status = || world.view().runtime_migrations().get(&id).unwrap().status;
    let draft = |step, height| {
        draft_step(
            &world.view(),
            network(),
            stock_replay::MIGRATION,
            step,
            height,
            [0x55; 32],
        )
        .unwrap()
    };
    let initial = world.view().runtime_selection().clone();
    assert!(!initial.installed_storage.contains(&target));
    assert!(
        catalog
            .activation(
                STOCK_REPLAY.module,
                &initial,
                &catalog.definitions,
                network(),
                10,
                [0; 32]
            )
            .is_err()
    );
    let start = draft(MigrationStep::Start, 10);
    assert_eq!(start.root, RootScopeV1::Universal);
    schedule(&world, &start);
    run_block(&world, 10, |block| {
        assert_eq!(block.replay_game_sessions.len(), 2);
        let mut changed = block.game_sessions.get(&keys[0]).unwrap().clone();
        changed.revision += 1;
        block.game_sessions.insert(keys[0], changed);
        block.game_sessions.remove(keys[1]);
    });
    assert_eq!(status_of(&world, &start), ChangeSetStatusV1::Activated(10));
    {
        let view = world.view();
        assert!(!stock_replay::selected(view.runtime_selection()));
        assert_eq!(view.replay_game_sessions().len(), 1);
        assert_eq!(
            view.replay_game_sessions().get(&keys[0]),
            Some(&view.game_sessions().get(&keys[0]).unwrap().clone().into())
        );
        let mut partial = view.runtime_selection().clone();
        partial.active.retain(|def| *def != id);
        assert_eq!(catalog.unsupported(&partial), Some(target));
    }
    let early = draft(MigrationStep::CutOver, 11);
    schedule(&world, &early);
    run_block(&world, 11, |_| {});
    assert_eq!(status_of(&world, &early), ChangeSetStatusV1::Lapsed(11));
    assert_eq!(status(), MigrationStatusV1::Running);
    run_block(&world, 12, |block| {
        block
            .game_sessions
            .insert(keys[1], crate::state::original_session_for_test(keys[1]));
    });
    assert_eq!(status(), MigrationStatusV1::Complete(12));
    assert_eq!(world.view().replay_game_sessions().len(), 5);
    let cut = draft(MigrationStep::CutOver, 13);
    {
        let view = world.view();
        assert_eq!(
            catalog
                .activation(
                    STOCK_REPLAY.module,
                    view.runtime_selection(),
                    &PublishedDefinitions(view.runtime_definitions()),
                    network(),
                    13,
                    [0x55; 32]
                )
                .unwrap(),
            cut
        );
    }
    schedule(&world, &cut);
    run_block(&world, 13, |_| {});
    assert_eq!(status_of(&world, &cut), ChangeSetStatusV1::Activated(13));
    assert_eq!(status(), MigrationStatusV1::CutOver(13));
    {
        let view = world.view();
        let selected = view.runtime_selection();
        assert!(stock_replay::selected(selected));
        assert!(catalog.supports_lifecycle_bindings(selected));
        assert_eq!(catalog.unsupported(selected), None);
        assert_eq!(selected.services_profile, initial.services_profile);
        assert_eq!(selected.kernel, initial.kernel);
        assert_eq!(selected.commitment_profile, initial.commitment_profile);
        for (key, original) in view.game_sessions().iter() {
            let row = view.replay_game_sessions().get(key).unwrap();
            assert_eq!(
                iroha_data_model::game::GameSessionRecordV1::try_from(row.clone()).unwrap(),
                *original
            );
        }
    }
    let premature = draft(MigrationStep::Retire, 14);
    schedule(&world, &premature);
    run_block(&world, 14, |_| {});
    assert_eq!(status_of(&world, &premature), ChangeSetStatusV1::Lapsed(14));
    assert_eq!(world.view().game_sessions().len(), 3);
    run_block(&world, 15, |_| {});
    run_block(&world, 16, |_| {});
    assert_eq!(status(), MigrationStatusV1::Drained(16));
    let retire = draft(MigrationStep::Retire, 17);
    schedule(&world, &retire);
    run_block(&world, 17, |_| {});
    assert_eq!(status_of(&world, &retire), ChangeSetStatusV1::Activated(17));
    let view = world.view();
    assert!(!view.runtime_selection().installed_storage.contains(&source));
    assert!(view.runtime_selection().installed_storage.contains(&target));
    assert!(view.runtime_definitions().get(&source).is_some());
    assert_eq!(view.replay_game_sessions().len(), 5);
    assert_eq!(catalog.unsupported(view.runtime_selection()), None);
}

/// Validators see the full scheduled plan, but their signatures for later
/// migration steps require the actual committed predecessor and cursor.
#[test]
fn stock_sign_support_waits_for_committed_completion_and_drain() {
    use crate::{
        execution_attempt::ExecutionAttemptError,
        runtime::{attestation::sign_support, change_set::record_attestation, stock_replay},
    };
    let mut world = World::default();
    crate::runtime::keyed_state::install_for_test(&mut world);
    let catalog = release_catalog().unwrap();
    let keys = validators();
    let seats = committee();
    let sign = |change: &ChangeSetV1, height, key: &KeyPair| {
        sign_support(
            &world.view(),
            &seats,
            height,
            change.id().unwrap(),
            key,
            [0x44; 32],
        )
    };
    let support = |change: &ChangeSetV1, height| {
        let mut record = awaiting_support(change);
        for key in &keys {
            let signed = sign(change, height, key).unwrap();
            signed.verify().unwrap();
            record_attestation(&mut record, signed);
        }
        let mut block = world.block();
        block
            .runtime_change_sets
            .insert(change.id().unwrap(), record);
        block.commit();
    };
    let refusal = |change: &ChangeSetV1, height| {
        let error = sign(change, height, &keys[0]).unwrap_err();
        let ExecutionAttemptError::Rejected(reason) = error else {
            panic!("readiness must be a definite refusal");
        };
        reason.to_string()
    };

    // The ordinary lifecycle addition still signs without a migration record.
    let lifecycle = {
        let view = world.view();
        catalog
            .activation(
                RUNTIME_LIFECYCLE.module,
                view.runtime_selection(),
                &PublishedDefinitions(view.runtime_definitions()),
                network(),
                5,
                [3; 32],
            )
            .unwrap()
    };
    let mut block = world.block();
    block
        .runtime_change_sets
        .insert(lifecycle.id().unwrap(), awaiting_support(&lifecycle));
    block.commit();
    support(&lifecycle, 2);
    run_block(&world, 5, |_| {});
    assert_eq!(
        status_of(&world, &lifecycle),
        ChangeSetStatusV1::Activated(5)
    );

    // Three rows require two staging blocks and two drain blocks.
    let mut block = world.block();
    for i in 0..3 {
        let key = Hash::new([i]);
        block
            .game_sessions
            .insert(key, crate::state::original_session_for_test(key));
    }
    let mut selection = block.runtime_selection.get().clone();
    let (migration, _) = catalog
        .migration_definition(stock_replay::MIGRATION, &selection)
        .unwrap();
    let mut known = block
        .runtime_definitions
        .iter()
        .map(|(id, d)| (*id, d.clone()))
        .collect::<std::collections::BTreeMap<_, _>>();
    let [start, cut, retire] = [
        (MigrationStep::Start, 10, [4; 32]),
        (MigrationStep::CutOver, 14, [5; 32]),
        (MigrationStep::Retire, 20, [6; 32]),
    ]
    .map(|(step, height, qualification)| {
        let change = catalog
            .migration_step(
                stock_replay::MIGRATION,
                step,
                &selection,
                &known,
                network(),
                height,
                qualification,
            )
            .unwrap();
        let applied = change.apply(&selection, &known).unwrap();
        selection = applied.selection;
        known.extend(applied.published);
        block
            .runtime_change_sets
            .insert(change.id().unwrap(), awaiting_support(&change));
        change
    });
    block.commit();

    let status = || {
        world
            .view()
            .runtime_migrations()
            .get(&migration)
            .unwrap()
            .status
    };
    let mismatch = format!("migration_predecessor_mismatch migration={migration}");
    assert_eq!(refusal(&retire, 5), mismatch);
    support(&start, 5);
    run_block(&world, 10, |_| {});
    assert_eq!(status(), MigrationStatusV1::Running);
    assert_eq!(
        refusal(&cut, 10),
        format!("migration_not_ready migration={migration} status=Running height=-")
    );
    run_block(&world, 11, |_| {});
    assert_eq!(status(), MigrationStatusV1::Complete(11));
    assert_eq!(refusal(&retire, 11), mismatch);
    support(&cut, 11);
    for height in [14, 15] {
        run_block(&world, height, |_| {});
        assert_eq!(status(), MigrationStatusV1::CutOver(14));
        assert_eq!(
            refusal(&retire, height),
            format!("migration_not_ready migration={migration} status=CutOver height=14")
        );
    }
    run_block(&world, 16, |_| {});
    assert_eq!(status(), MigrationStatusV1::Drained(16));
    support(&retire, 16);
    run_block(&world, 20, |_| {});
    assert_eq!(status_of(&world, &retire), ChangeSetStatusV1::Activated(20));
}

/// Even with no sessions, an ordinary block after cutover must record the drain
/// before the retirement can activate. Other tables remain writable throughout.
#[test]
fn stock_replay_empty_source_drains_on_the_next_block_before_retirement() {
    use crate::runtime::stock_replay;
    use iroha_model_base::state_path::StatePath;

    let mut world = World::default();
    crate::runtime::keyed_state::install_for_test(&mut world);
    crate::runtime::activate_additions_for_testing(&world, RUNTIME_LIFECYCLE.module).unwrap();
    let catalog = release_catalog().unwrap();
    let (id, _) = catalog
        .migration_definition(stock_replay::MIGRATION, world.view().runtime_selection())
        .unwrap();
    let status = || world.view().runtime_migrations().get(&id).unwrap().status;
    let activate = |step, height, qualification| {
        let change = draft_step(
            &world.view(),
            network(),
            stock_replay::MIGRATION,
            step,
            height,
            qualification,
        )
        .unwrap();
        schedule(&world, &change);
        run_block(&world, height, |_| {});
        assert_eq!(
            status_of(&world, &change),
            ChangeSetStatusV1::Activated(height)
        );
    };

    assert!(world.view().game_sessions().is_empty());
    activate(MigrationStep::Start, 98, [4; 32]);
    assert_eq!(status(), MigrationStatusV1::Complete(98));
    activate(MigrationStep::CutOver, 122, [5; 32]);
    assert_eq!(status(), MigrationStatusV1::CutOver(122));
    let key: StatePath = "fixture/row/123".parse().unwrap();
    run_block(&world, 123, |block| {
        block.smart_contract_state.insert(key.clone(), vec![123]);
    });
    assert_eq!(status(), MigrationStatusV1::Drained(123));
    activate(MigrationStep::Retire, 146, [6; 32]);

    let view = world.view();
    let selected = view.runtime_selection();
    let source = catalog.world_storage["world.game_sessions"];
    let target = catalog.world_storage["world.replay_game_sessions"];
    assert!(stock_replay::selected(selected));
    assert_eq!(catalog.unsupported(selected), None);
    assert!(!selected.active.contains(&id));
    assert!(!selected.installed_storage.contains(&source));
    assert!(selected.installed_storage.contains(&target));
    assert!(view.game_sessions().is_empty());
    assert!(view.replay_game_sessions().is_empty());
    let receipt = view.runtime_migrations().get(&id).unwrap();
    assert_eq!(receipt.status, MigrationStatusV1::Drained(123));
    assert_eq!(receipt.rows, 0);
    assert_eq!(
        view.smart_contract_state().get(&key).map(Vec::as_slice),
        Some(&[123][..])
    );
}

#[test]
fn late_stock_cutover_lapses_preattested_retirement_but_waits_for_missing_support() {
    use crate::runtime::{change_set, stock_replay};

    for early in [true, false] {
        let mut world = World::default();
        crate::runtime::keyed_state::install_for_test(&mut world);
        crate::runtime::activate_additions_for_testing(&world, RUNTIME_LIFECYCLE.module).unwrap();
        let catalog = release_catalog().unwrap();
        let (migration, _) = catalog
            .migration_definition(stock_replay::MIGRATION, world.view().runtime_selection())
            .unwrap();
        let status = || {
            world
                .view()
                .runtime_migrations()
                .get(&migration)
                .unwrap()
                .status
        };
        let draft = |step, height, qualification| {
            draft_step(
                &world.view(),
                network(),
                stock_replay::MIGRATION,
                step,
                height,
                qualification,
            )
            .unwrap()
        };
        let start = draft(MigrationStep::Start, 98, [4; 32]);
        schedule(&world, &start);
        run_block(&world, 98, |_| {});
        assert_eq!(status(), MigrationStatusV1::Complete(98));
        let cut = draft(MigrationStep::CutOver, 122, [5; 32]);
        // Draft the exact successor before CutOver, just like the founding plan.
        let after_cut = {
            let view = world.view();
            cut.apply(
                view.runtime_selection(),
                &PublishedDefinitions(view.runtime_definitions()),
            )
            .unwrap()
        };
        let retire = catalog
            .migration_step(
                stock_replay::MIGRATION,
                MigrationStep::Retire,
                &after_cut.selection,
                &catalog.definitions,
                network(),
                146,
                [6; 32],
            )
            .unwrap();
        let scheduled = |change: &ChangeSetV1| {
            world
                .view()
                .runtime_change_sets()
                .get(&change.id().unwrap())
                .unwrap()
                .clone()
        };
        let replace = |record: ChangeSetRecordV1| {
            let mut block = world.block();
            block
                .runtime_change_sets
                .insert(record.change_set.id().unwrap(), record);
            block.commit();
        };
        // Both records have the long ordinary support window. Delay CutOver
        // support and compare early versus withheld Retire confirmations.
        let prepare = |change: &ChangeSetV1, withhold: bool| {
            schedule(&world, change);
            let mut record = scheduled(change);
            record.support_window_blocks = std::num::NonZeroU64::new(10_800).unwrap();
            let mut waiting = record.clone();
            if withhold {
                waiting.attestations.clear();
            }
            replace(waiting);
            record
        };
        let confirmed_cut = prepare(&cut, true);
        let confirmed_retire = prepare(&retire, !early);
        for height in [122, 145] {
            run_block(&world, height, |_| {});
            assert_eq!(status_of(&world, &cut), ChangeSetStatusV1::Scheduled);
        }
        replace(confirmed_cut);
        assert!(change_set::ready(
            &scheduled(&cut),
            cut.id().unwrap(),
            146,
            1_000,
            &committee()
        ));
        assert_eq!(
            change_set::ready(
                &scheduled(&retire),
                retire.id().unwrap(),
                146,
                1_000,
                &committee()
            ),
            early
        );
        run_block(&world, 146, |_| {});
        assert_eq!(status_of(&world, &cut), ChangeSetStatusV1::Activated(146));
        assert_eq!(status(), MigrationStatusV1::CutOver(146));
        let expected = if early {
            ChangeSetStatusV1::Lapsed(146)
        } else {
            ChangeSetStatusV1::Scheduled
        };
        assert_eq!(status_of(&world, &retire), expected);
        run_block(&world, 147, |_| {});
        assert_eq!(status(), MigrationStatusV1::Drained(147));
        assert_eq!(status_of(&world, &retire), expected);
        if !early {
            replace(confirmed_retire);
        }
        run_block(&world, 148, |_| {});
        assert_eq!(
            status_of(&world, &retire),
            if early {
                ChangeSetStatusV1::Lapsed(146)
            } else {
                ChangeSetStatusV1::Activated(148)
            }
        );
        assert_eq!(
            world.view().runtime_selection().active.contains(&migration),
            early
        );
    }
}

#[test]
fn stock_replay_invalid_second_row_rolls_back_the_entire_stage() {
    use crate::runtime::stock_replay;
    let world = World::default();
    crate::runtime::activate_additions_for_testing(&world, RUNTIME_LIFECYCLE.module).unwrap();
    let mut keys = [Hash::new([1]), Hash::new([2])];
    keys.sort_unstable();
    let mut block = world.block();
    block
        .game_sessions
        .insert(keys[0], crate::state::original_session_for_test(keys[0]));
    block
        .game_sessions
        .insert(keys[1], crate::state::original_session_for_test(keys[0]));
    block.commit();
    let start = draft_step(
        &world.view(),
        network(),
        stock_replay::MIGRATION,
        MigrationStep::Start,
        10,
        [0x55; 32],
    )
    .unwrap();
    schedule(&world, &start);
    run_block(&world, 10, |_| {});
    let view = world.view();
    let (id, _) = release_catalog()
        .unwrap()
        .migration_definition(stock_replay::MIGRATION, view.runtime_selection())
        .unwrap();
    let record = view.runtime_migrations().get(&id).unwrap();
    assert_eq!(record.status, MigrationStatusV1::Faulted(10));
    assert!(record.cursor.is_empty());
    assert_eq!(record.rows, 0);
    assert_eq!(view.game_sessions().len(), 2);
    assert_eq!(view.replay_game_sessions().len(), 0);
}
