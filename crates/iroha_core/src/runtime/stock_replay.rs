//! Selection and native row migration for the replay-bearing Stock checkpoint.
//! The original game session table remains authoritative throughout staging.

use iroha_crypto::Hash;
use iroha_data_model::{
    game::{GameSessionRecordV1, ReplayGameSessionV1, stock_replay_profile_id_v1},
    isi::game::CommitStockCheckpointV1,
    runtime::definition::RootSelectionV1,
};

use super::{
    catalog::migrations::{DrainOutcome, MigrationAddition, StageOutcome},
    migration::{
        MigrationResult,
        storage::{
            BarrierStorage, GAME_TABLES, ScanOnly, SourceChanges, SourceDrain, StageStorage,
            TableMigration,
        },
    },
};

/// Module of the migration that must cut over with the Stock instruction.
pub const MIGRATION: &str = "iroha.game.stock_replay_migration.v1";

/// Whether the validated selection reads and writes the successor table. A restriction on
/// opening new work must never change the authoritative layout of retained sessions.
#[must_use]
pub fn selected(selection: &RootSelectionV1) -> bool {
    selection
        .bindings
        .binary_search_by(|b| b.wire_id.as_str().cmp(CommitStockCheckpointV1::WIRE_ID))
        .is_ok()
}

pub(crate) const PROGRAM: MigrationAddition = MigrationAddition {
    module: MIGRATION,
    from: &["world.game_sessions"],
    to: &["world.replay_game_sessions"],
    cursor: "norito:iroha_crypto::Hash@stock-replay-v1",
    rows_per_stage: 2,
    code: &CODE,
};

static CODE: TableMigration<ScanOnly, Hash, GameSessionRecordV1, Hash, ReplayGameSessionV1> =
    GAME_TABLES.migration(stage, barrier, drain, stale);

fn codec<T>(operation: impl FnOnce() -> Result<T, norito::Error>) -> MigrationResult<T> {
    norito::core::classify_decode_attempt(operation).map_err(|original| {
        crate::execution_attempt::canonical_decode_attempt_error(original, |error| {
            error.to_string()
        })
    })
}

pub(crate) fn after(cursor: &[u8]) -> MigrationResult<Option<Hash>> {
    if cursor.is_empty() {
        return Ok(None);
    }
    codec(|| norito::decode_canonical(cursor)).map(Some)
}

fn successor(key: &Hash, row: &GameSessionRecordV1) -> MigrationResult<ReplayGameSessionV1> {
    if *key != row.session_id
        || row.profile_id != row.manifest.profile_id
        || row.profile_id == stock_replay_profile_id_v1()
    {
        return Err(
            "invalid predecessor game session or unselected Stock history"
                .to_owned()
                .into(),
        );
    }
    // Move the bounded owned row directly into the successor. No accumulated batch of
    // variable-sized histories or invented replay evidence.
    Ok(row.clone().into())
}

fn stage(
    mut storage: StageStorage<
        '_,
        '_,
        ScanOnly,
        Hash,
        GameSessionRecordV1,
        Hash,
        ReplayGameSessionV1,
    >,
    cursor: &[u8],
    limit: u32,
) -> MigrationResult<StageOutcome> {
    let start = after(cursor)?;
    let mut last = None;
    let mut rows = 0;
    let mut done = true;
    let capacity = usize::try_from(limit).map_err(|e| e.to_string())?;
    for (key, row) in storage
        .source
        .scan_after(start.as_ref(), capacity.saturating_add(1))?
    {
        if rows == limit {
            done = false;
            break;
        }
        storage.successor.insert(*key, successor(key, row)?)?;
        last = Some(*key);
        rows += 1;
    }
    let cursor = match last {
        Some(key) => codec(|| norito::encode_canonical(&key))?,
        None => cursor.to_vec(),
    };
    Ok(StageOutcome { cursor, rows, done })
}

fn barrier(
    mut storage: BarrierStorage<'_, '_, '_, Hash, GameSessionRecordV1, Hash, ReplayGameSessionV1>,
    cursor: &[u8],
) -> MigrationResult<()> {
    let staged = after(cursor)?;
    for entry in storage.source.touched_entries() {
        if storage.copy_complete || staged.as_ref().is_some_and(|key| entry.key <= key) {
            match entry.after {
                Some(row) => storage
                    .successor
                    .insert(*entry.key, successor(entry.key, row)?)?,
                None => storage.successor.remove(*entry.key)?,
            }
        }
    }
    Ok(())
}

fn drain(
    mut source: SourceDrain<'_, '_, Hash, GameSessionRecordV1>,
    limit: u32,
) -> MigrationResult<DrainOutcome> {
    let mut rows = 0;
    while rows < limit {
        let Some(key) = source.keys(1)?.next().copied() else {
            break;
        };
        source.remove(key)?;
        rows += 1;
    }
    Ok(DrainOutcome {
        rows,
        empty: source.is_empty(),
    })
}

fn stale(source: SourceChanges<'_, '_, Hash, GameSessionRecordV1>) -> bool {
    source.touched_entries().any(|entry| entry.after.is_some())
}

/// Select the Stock layout on an empty predecessor for isolated World fixtures.
/// The migration tests separately execute the real bounded stages and validator votes.
#[cfg(any(test, feature = "iroha-core-tests"))]
pub fn install_for_test(world: &mut crate::state::World) {
    use super::{
        catalog::{MigrationStep, additions::RUNTIME_LIFECYCLE},
        change_set::PublishedDefinitions,
    };
    use crate::state::StorageReadOnly as _;
    use iroha_data_model::runtime::obligation::{MigrationRecordV1, MigrationStatusV1};

    assert!(world.game_sessions.view().is_empty());
    super::activate_additions_for_testing(world, RUNTIME_LIFECYCLE.module).unwrap();
    let catalog = super::release_catalog().unwrap();
    let network = iroha_data_model::NetworkId::from_genesis_hash(
        iroha_crypto::HashOf::from_untyped_unchecked(Hash::prehashed([3; 32])),
    );
    let mut block = world.block();
    for (height, step) in [(2, MigrationStep::Start), (3, MigrationStep::CutOver)] {
        let current = block.runtime_selection.get();
        let published = PublishedDefinitions(&block.runtime_definitions);
        let change = catalog
            .migration_step(
                MIGRATION, step, current, &published, network, height, [0; 32],
            )
            .unwrap();
        let applied = change.apply(current, &published).unwrap();
        assert_eq!(catalog.unsupported(&applied.selection), None);
        for (id, definition) in applied.published {
            block.runtime_definitions.insert(id, definition);
        }
        *block.runtime_selection.get_mut() = applied.selection;
    }
    let (id, _) = catalog
        .migration_definition(MIGRATION, block.runtime_selection.get())
        .unwrap();
    let mut record = MigrationRecordV1::started(2);
    record.stages = 1;
    record.status = MigrationStatusV1::CutOver(3);
    block.runtime_migrations.insert(id, record);
    block.commit();
}
