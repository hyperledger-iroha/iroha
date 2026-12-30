//! Authenticate nonempty Stock migration cuts against each validator's certified State.

use std::{cell::OnceCell, collections::BTreeMap};

use eyre::{Result, ensure, eyre};
use iroha::query::QueryError;
use iroha_core::runtime::{release_catalog, stock_replay};
use iroha_core_privacy::execution_proofs::race_profile_id_v1;
use iroha_crypto::Hash;
use iroha_data_model::{
    Level,
    execution_proofs::{RACE_MAX_TICKS_V1, RaceTrackV1},
    game::{
        GameAccessV1, GameManifestV1, GamePayoutPolicyV1, GameSessionRecordV1, ReplayGameSessionV1,
    },
    isi::{Log, game::OpenGameSessionV1},
    prelude::Quantity,
    query::game::{FindGameSessionById, FindReplayGameSessionById},
    runtime::{
        definition::{RestrictionV1, RootSelectionV1, SelectionId},
        lifecycle::ChangeSetV1,
        lifecycle_binding_owners,
        obligation::{MigrationRecordV1, MigrationStatusV1},
    },
    sumeragi_finality::keyed_state::StateKeyV1,
};
use norito::codec::encode_adaptive;

use super::{Fixture, bootstrap::governed, decision};
use crate::{applied, asset_definition, selection, tip};

const SOURCE: &str = "world.game_sessions";
const TARGET: &str = "world.replay_game_sessions";
// Two full stages and a final partial one exercise both cursor boundaries.
const SESSIONS: usize = 5;
const LIMIT: usize = 2;
const STAGES: usize = SESSIONS.div_ceil(LIMIT);

pub(super) struct StockSample {
    original: RootSelectionV1,
    rows: Vec<GameSessionRecordV1>,
    start: OnceCell<u64>,
    cut: OnceCell<u64>,
}

/// Open ordinary non-Stock sessions through the original binding. No one joins or
/// stakes, and no later assertion requires the short lobby window to remain open.
pub(super) fn seed(f: &Fixture) -> Result<StockSample> {
    let client = f.network.client();
    let original = selection(&f.network.peers()[0])?;
    let rules = GameManifestV1 {
        version: 1,
        application_id: Hash::new(b"parliament-stock-migration"),
        profile_id: race_profile_id_v1(),
        application_parameters: encode_adaptive(&RaceTrackV1::NeonTokyo),
        min_participants: 2,
        max_participants: 2,
        batch_ticks: 6,
        max_ticks: RACE_MAX_TICKS_V1,
        max_input_bytes: 12,
        max_participant_data_bytes: 1,
        access: GameAccessV1::Public,
        payout_policy: GamePayoutPolicyV1::NoPayout,
    };
    let mut rows = Vec::with_capacity(SESSIONS);
    for index in 0..SESSIONS {
        let id = Hash::new(format!("parliament-stock-session-{index}").as_bytes());
        let open = OpenGameSessionV1::new(
            id,
            rules.clone(),
            asset_definition()?,
            Quantity::zero(),
            tip(&client)? + 100,
        );
        applied(&client, open.into())?;
        let row = client.client().query_single(FindGameSessionById::new(id))?;
        ensure!(
            row.session_id == id && row.manifest == rules,
            "wrong original game session"
        );
        rows.push(row);
    }
    rows.sort_by_key(|row| row.session_id);
    let sample = StockSample {
        original,
        rows,
        start: OnceCell::new(),
        cut: OnceCell::new(),
    };
    sample.verify(f, sample.original.id()?, tip(&client)?, false)?;
    Ok(sample)
}

impl StockSample {
    pub(super) fn verify_start(&self, f: &Fixture, change: &ChangeSetV1) -> Result<()> {
        ensure!(
            change.predecessor == self.original.id()?,
            "wrong Stock predecessor"
        );
        ensure!(
            self.start.set(change.effective_height).is_ok(),
            "duplicate Stock start"
        );
        // The first stage runs in the activation block.
        self.advance(f, change, STAGES - 1)
    }

    pub(super) fn verify_cutover(&self, f: &Fixture, change: &ChangeSetV1) -> Result<()> {
        ensure!(
            self.start.get().is_some() && self.cut.set(change.effective_height).is_ok(),
            "missing Stock start or duplicate cutover"
        );
        // The cutover block switches readers. Draining begins one block later.
        self.advance(f, change, STAGES)
    }

    pub(super) fn verify_retire(&self, f: &Fixture, change: &ChangeSetV1) -> Result<()> {
        ensure!(self.cut.get().is_some(), "retirement without cutover");
        self.verify(f, change.successor, change.effective_height, true)
    }

    fn advance(&self, f: &Fixture, change: &ChangeSetV1, blocks: usize) -> Result<()> {
        self.verify(f, change.successor, change.effective_height, false)?;
        for offset in 1..=blocks {
            let height = change.effective_height + u64::try_from(offset)?;
            applied(
                &f.network.client(),
                Log::new(Level::INFO, format!("Stock migration {height}")).into(),
            )?;
            self.verify(f, change.successor, height, false)?;
        }
        Ok(())
    }

    /// Predict the full engine record and the number of removed source keys independently
    /// of all four servers. The cursor uses native Hash order, before proof-key encoding.
    fn progress(
        keys: &[Hash; SESSIONS],
        start: Option<u64>,
        cut: Option<u64>,
        height: u64,
    ) -> Result<(Option<MigrationRecordV1>, usize)> {
        let Some(start) = start else {
            return Ok((None, 0));
        };
        let stages = u64::try_from(STAGES)?;
        ensure!(
            height >= start && start > 0,
            "height precedes the migration"
        );
        let copies = (height - start + 1).min(stages);
        let rows = (usize::try_from(copies)? * LIMIT).min(SESSIONS);
        let mut drains = 0;
        let status = if let Some(cut) = cut {
            ensure!(
                height >= cut && cut >= start && cut - start >= stages,
                "cutover precedes copy completion or is not yet effective"
            );
            drains = (height - cut).min(stages);
            if drains == stages {
                MigrationStatusV1::Drained(cut + stages)
            } else {
                MigrationStatusV1::CutOver(cut)
            }
        } else if rows == SESSIONS {
            MigrationStatusV1::Complete(start + (stages - 1))
        } else {
            MigrationStatusV1::Running
        };
        let record = MigrationRecordV1 {
            status,
            started_at: start,
            cursor: norito::encode_canonical(&keys[rows - 1])?,
            stages: copies + drains,
            rows: u64::try_from(rows)?,
        };
        Ok((
            Some(record),
            (usize::try_from(drains)? * LIMIT).min(SESSIONS),
        ))
    }

    /// Only installed tables belong to the witness schema. Retain the descriptor
    /// check even after the last source row and the table itself have gone.
    fn expected_rows(
        &self,
        selected: &RootSelectionV1,
        record: Option<&MigrationRecordV1>,
        drained: usize,
        retired: bool,
    ) -> Result<BTreeMap<StateKeyV1, Option<Vec<u8>>>> {
        let catalog = release_catalog()?;
        let source = catalog.world_storage[SOURCE];
        let (migration, _) =
            catalog.migration_definition(stock_replay::MIGRATION, &self.original)?;
        let mut expected = BTreeMap::new();
        let mut add = |table: &str, key, value| {
            expected.insert(
                StateKeyV1 {
                    table: table.into(),
                    key,
                },
                value,
            );
        };
        add(
            "world.runtime_selection",
            vec![],
            Some(encode_adaptive(selected)),
        );
        add(
            "world.runtime_definitions",
            encode_adaptive(&source),
            Some(encode_adaptive(&catalog.definitions[&source])),
        );
        add(
            "world.runtime_migrations",
            encode_adaptive(&migration),
            record.map(encode_adaptive),
        );
        for (index, row) in self.rows.iter().enumerate() {
            let key = encode_adaptive(&row.session_id);
            if !retired {
                add(
                    SOURCE,
                    key.clone(),
                    (index >= drained).then(|| encode_adaptive(row)),
                );
            }
            if let Some(record) = record {
                add(
                    TARGET,
                    key,
                    (u64::try_from(index)? < record.rows)
                        .then(|| encode_adaptive(&ReplayGameSessionV1::from(row.clone()))),
                );
            }
        }
        Ok(expected)
    }

    fn verify(
        &self,
        f: &Fixture,
        successor: SelectionId,
        height: u64,
        retired: bool,
    ) -> Result<()> {
        governed::await_height_on_every_peer(&f.network, height)?;
        let selected = selection(&f.network.peers()[0])?;
        let catalog = release_catalog()?;
        let source = catalog.world_storage[SOURCE];
        let target = catalog.world_storage[TARGET];
        let (migration, _) =
            catalog.migration_definition(stock_replay::MIGRATION, &self.original)?;
        let cut = self.cut.get().copied();
        let keys = std::array::from_fn(|index| self.rows[index].session_id);
        let (record, drained) = Self::progress(&keys, self.start.get().copied(), cut, height)?;
        let copied = record.as_ref().map_or(0, |r| r.rows);
        let owners =
            lifecycle_binding_owners(&selected).ok_or_else(|| eyre!("split lifecycle bindings"))?;
        ensure!(
            selected.id()? == successor
                && selected.services_profile == self.original.services_profile
                && selected.kernel == self.original.kernel
                && selected.commitment_profile == self.original.commitment_profile
                && catalog.unsupported(&selected).is_none()
                && owners.parliament.is_some()
                && owners.c10.is_some()
                && owners.kernel.is_some()
                && owners.stock.is_some() == cut.is_some()
                && selected.installed_storage.contains(&source) != retired
                && selected.installed_storage.contains(&target) == record.is_some()
                && selected.active.contains(&migration) == (record.is_some() && !retired)
                && selected
                    .restrictions
                    .iter()
                    .find(|r| r.definition == migration)
                    .map(|r| r.restriction)
                    == cut.filter(|_| !retired).map(RestrictionV1::CompletionOnly),
            "Stock owners, storage or migration restriction differ at {height}"
        );
        let expected = self.expected_rows(&selected, record.as_ref(), drained, retired)?;
        let selectors: Vec<_> = expected.keys().cloned().collect();
        let (at, batches) = decision::current_rows(f, &selectors)?;
        ensure!(at == height, "missed Stock stage at {height}, reached {at}");
        let block = decision::certified_cut(f, height)?;
        let schema = decision::witness_schema(&selected)?;
        for (seat, (peer, rows)) in f.network.peers().iter().zip(batches).enumerate() {
            rows.verify(&block, &schema, &selectors)?;
            for row in rows.rows {
                ensure!(
                    row.value == expected[&row.position],
                    "seat {seat} wrong {} at {height}",
                    row.position.table
                );
            }
            ensure!(
                selection(peer)? == selected,
                "seat {seat} reports a different selection"
            );
            // The first key is already staged at Start and is the first drained at CutOver + 1.
            let original = &self.rows[0];
            let session_id = original.session_id;
            let client = peer.client();
            let ordinary = client
                .client()
                .query_single(FindGameSessionById::new(session_id))?;
            ensure!(
                &ordinary == original,
                "seat {seat} lost the ordinary session at {height}"
            );
            let replay = client
                .client()
                .query_single(FindReplayGameSessionById { session_id });
            if cut.is_some() {
                ensure!(
                    replay?.matches_predecessor(original),
                    "seat {seat} changed the replay session"
                );
            } else {
                ensure!(
                    matches!(replay, Err(QueryError::Http { status, code, .. })
                    if status.as_u16() == 404 && code == "query_validation_failed"),
                    "seat {seat} did not refuse the unselected replay query as absent"
                );
            }
        }
        eprintln!(
            "Stock height {height} verified four finality-bound batches, copied {copied}, drained {drained}, retired {retired}"
        );
        Ok(())
    }
}

#[test]
fn stock_stage_expectations_freeze_the_cursor_through_drain_and_retirement() -> Result<()> {
    use MigrationStatusV1::*;

    let mut keys = [1_u8, 2, 3, 4, 5].map(|i| Hash::new([i]));
    keys.sort();
    assert_eq!(StockSample::progress(&keys, None, None, 9)?, (None, 0));
    for (height, status, stages, copied, removed) in [
        (10, Running, 1, 2, 0),
        (11, Running, 2, 4, 0),
        (12, Complete(12), 3, 5, 0),
        (99, Complete(12), 3, 5, 0),
        (100, CutOver(100), 3, 5, 0),
        (101, CutOver(100), 4, 5, 2),
        (102, CutOver(100), 5, 5, 4),
        (103, Drained(103), 6, 5, 5),
        (900, Drained(103), 6, 5, 5),
    ] {
        let cut = (height >= 100).then_some(100);
        let (record, drained) = StockSample::progress(&keys, Some(10), cut, height)?;
        let record = record.expect("migration retains its last record");
        assert_eq!(record.status, status);
        assert_eq!(record.stages, stages);
        assert_eq!(record.rows, copied);
        assert_eq!(drained, removed);
        assert_eq!(
            norito::decode_canonical::<Hash>(&record.cursor)?,
            keys[usize::try_from(copied)? - 1]
        );
    }
    assert!(StockSample::progress(&keys, Some(10), Some(12), 12).is_err());
    Ok(())
}
