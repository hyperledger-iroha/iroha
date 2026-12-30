//! Typed current/undo snapshot checks at each game session authority boundary.

use super::*;
use crate::runtime::{
    activate_additions_for_testing,
    catalog::{MigrationStep, additions::RUNTIME_LIFECYCLE},
    change_set::PublishedDefinitions,
};
use iroha_data_model::{
    Registrable,
    account::Account,
    runtime::{definition::DefinitionId, obligation::MigrationRecordV1},
};

fn restore(world: &World) -> Result<World, StateRestoreError> {
    let encoded = json::to_json(world).unwrap();
    let ivm = IVM::new(0);
    parse_world(
        &iroha_allocation::AllocationBudget::new(
            iroha_config::parameters::defaults::pipeline::IVM_EXECUTION_MAX_BYTES,
        ),
        SnapshotJsonMap::parse_world_fixture(&encoded)?,
        &IvmSeed {
            ivm: &ivm,
            _marker: PhantomData,
        },
    )
}

fn draft(block: &mut WorldBlock<'_>, step: MigrationStep, height: u64) -> DefinitionId {
    let catalog = crate::runtime::release_catalog().unwrap();
    let selection = block.runtime_selection.get();
    let migration = catalog
        .migration_definition(stock_replay::MIGRATION, selection)
        .unwrap()
        .0;
    let published = PublishedDefinitions(&block.runtime_definitions);
    let change = catalog
        .migration_step(
            stock_replay::MIGRATION,
            step,
            selection,
            &published,
            original_session_for_test(Hash::new([])).network_id,
            height,
            [0x17; 32],
        )
        .unwrap();
    let applied = change.apply(selection, &published).unwrap();
    for (id, descriptor) in applied.published {
        block.runtime_definitions.insert(id, descriptor);
    }
    *block.runtime_selection.get_mut() = applied.selection;
    migration
}

// Build an exact partial prefix on an activated lifecycle. The tests below are
// snapshot projection controls and do not attest or enact an upgrade.
fn staged() -> (World, DefinitionId, Hash, Hash) {
    let first = Hash::prehashed([1; 32]);
    let last = Hash::prehashed([2; 32]);
    let rows = [first, last].map(original_session_for_test);
    let mut world = World::with(
        [],
        rows.iter()
            .map(|row| Account::new(row.custody.clone()).build(&row.custody)),
        [],
    );
    crate::runtime::keyed_state::install_for_test(&mut world);
    activate_additions_for_testing(&world, RUNTIME_LIFECYCLE.module).unwrap();
    let mut block = world.block();
    let id = draft(&mut block, MigrationStep::Start, 2);
    let mut record = MigrationRecordV1::started(2);
    record.cursor = norito::encode_canonical(&first).unwrap();
    record.rows = 1;
    record.stages = 1;
    block.runtime_migrations.insert(id, record);
    block
        .replay_game_sessions
        .insert(first, rows[0].clone().into());
    for row in rows {
        block.game_sessions.insert(row.session_id, row);
    }
    block.commit();
    (world, id, first, last)
}

#[test]
fn interrupted_prefix_round_trips_and_rejects_substitution_in_either_cut() {
    let (world, _, first, _) = staged();
    let restored = restore(&world).unwrap();
    assert_eq!(restored.game_custody_by_account.view().len(), 2);
    assert_eq!(restored.game_sessions.view().len(), 2);
    assert_eq!(restored.replay_game_sessions.view().len(), 1);
    assert_eq!(
        json::to_json(&restored.replay_game_sessions).unwrap(),
        json::to_json(&world.replay_game_sessions).unwrap()
    );
    let mut block = world.block();
    block.replay_game_sessions.get_mut(&first).unwrap().revision += 1;
    block.commit();
    let error = restore(&world).err().expect("changed staged copy");
    assert!(error.to_string().contains("staged game session"), "{error}");
    let mut block = world.block();
    block.replay_game_sessions.get_mut(&first).unwrap().revision -= 1;
    block.commit();
    validate(&world.view(), "current").unwrap();
    let error = restore(&world).err().expect("changed undo copy");
    assert!(
        error.to_string().contains("replay_game_sessions.revert"),
        "{error}"
    );
}

#[test]
fn faulted_prefix_cannot_gain_rows_or_skip_the_completed_suffix() {
    let (world, migration, first, last) = staged();
    let mut block = world.block();
    block.runtime_migrations.get_mut(&migration).unwrap().status = MigrationStatusV1::Faulted(3);
    validate(&block, "faulted").unwrap();
    block
        .replay_game_sessions
        .insert(last, original_session_for_test(last).into());
    assert!(validate(&block, "outside cursor").is_err());
    block.runtime_migrations.get_mut(&migration).unwrap().status = MigrationStatusV1::Complete(4);
    validate(&block, "complete").unwrap();
    block.replay_game_sessions.remove(last);
    assert!(validate(&block, "missing suffix").is_err());
    block.runtime_migrations.get_mut(&migration).unwrap().status = MigrationStatusV1::Running;
    block.replay_game_sessions.remove(first);
    assert!(validate(&block, "missing prefix").is_err());
    block
        .replay_game_sessions
        .insert(first, original_session_for_test(first).into());
    block
        .runtime_migrations
        .get_mut(&migration)
        .unwrap()
        .cursor
        .push(0);
    assert!(validate(&block, "noncanonical cursor").is_err());
}

#[test]
fn selected_rows_own_custody_while_draining_and_drained_means_empty() {
    let (world, migration, first, last) = staged();
    let mut block = world.block();
    block
        .replay_game_sessions
        .insert(last, original_session_for_test(last).into());
    let record = block.runtime_migrations.get_mut(&migration).unwrap();
    record.status = MigrationStatusV1::Complete(3);
    record.cursor = norito::encode_canonical(&last).unwrap();
    record.rows = 2;
    record.stages = 2;
    block.commit();
    let mut block = world.block();
    assert_eq!(draft(&mut block, MigrationStep::CutOver, 4), migration);
    assert!(validate(&block, "premature readers").is_err());
    block.runtime_migrations.get_mut(&migration).unwrap().status = MigrationStatusV1::CutOver(4);
    block.replay_game_sessions.get_mut(&first).unwrap().revision += 1;
    block.commit();
    let restored = restore(&world).unwrap();
    assert_eq!(restored.game_custody_by_account.view().len(), 2);
    let mut revisions = Vec::new();
    restored
        .visit_selected_game_sessions(|_, row| {
            revisions.push(row.revision);
            Ok(())
        })
        .unwrap();
    assert_eq!(revisions, [2, 1]);

    let mut block = world.block();
    block.replay_game_sessions.remove(last);
    assert!(validate(&block, "missing successor").is_err());
    block
        .replay_game_sessions
        .insert(last, original_session_for_test(last).into());
    block.runtime_migrations.get_mut(&migration).unwrap().status = MigrationStatusV1::Drained(5);
    assert!(validate(&block, "source still populated").is_err());
    block.game_sessions.remove(first);
    block.game_sessions.remove(last);
    block.commit();
    let restored = restore(&world).unwrap();
    assert_eq!(restored.game_custody_by_account.view().len(), 2);
    assert_eq!(restored.game_sessions.view().len(), 0);
    assert_eq!(restored.replay_game_sessions.view().len(), 2);

    let mut block = world.block();
    assert_eq!(draft(&mut block, MigrationStep::Retire, 6), migration);
    validate(&block, "retired").unwrap();
    block.runtime_migrations.remove(migration);
    assert!(validate(&block, "missing drained record").is_err());
}

#[test]
fn original_table_cannot_authorize_stock_or_a_shadow_copy() {
    let mut world = World::default();
    let id = Hash::new(b"unselected Stock");
    let mut row = original_session_for_test(id);
    let mut block = world.block();
    block.replay_game_sessions.insert(id, row.clone().into());
    assert!(validate(&block, "shadow copy").is_err());
    block.replay_game_sessions.remove(id);
    row.profile_id = iroha_data_model::game::stock_replay_profile_id_v1();
    row.manifest.profile_id = row.profile_id;
    block.game_sessions.insert(id, row);
    block.commit();
    assert!(validate(&world.view(), "inactive Stock").is_err());
    assert!(
        world
            .rebuild_game_session_indexes()
            .unwrap_err()
            .contains("Stock replay")
    );
    assert!(restore(&world).is_err());
}

#[test]
fn release_without_migration_reads_the_original_game_table_only() {
    crate::runtime::catalog::test_catalog::with_release(&[], &[], || {
        let world = World::default();
        let id = Hash::new(b"installed game session");
        let mut block = world.block();
        let row = original_session_for_test(id);
        block.game_sessions.insert(id, row.clone());
        assert!(!stock_replay::selected(block.runtime_selection.get()));
        validate(&block, "original game").unwrap();
        block.replay_game_sessions.insert(id, row.into());
        assert!(validate(&block, "unavailable migration").is_err());
    });
}
