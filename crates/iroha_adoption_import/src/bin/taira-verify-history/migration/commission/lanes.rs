//! Derive the lanes that continue after the last old block from this seat's own files.
//!
//! The signed rows and their rules are in `iroha_adoption_import::taira_cut::lanes`. The rows
//! come from the walk through the archive, because the State forgets a retired lane some time
//! after its retirement.
//!
//! Old lane frames stay where they are on each seat. The seats hold the same blocks in
//! different bytes, so a row holds decoded values only, never the digest of a file. Two
//! separate programs derive the table, each from a seat's own frames and certified State:
//! the lane reader and the verifier of the migration. Both tables must be equal.
use super::{Digest, Path, Result, Sha256, read, release};
use iroha_adoption_import::taira_cut::lanes::check;
pub(super) use iroha_adoption_import::taira_cut::lanes::{
    Lane, LaneEpoch, LanePoint, LaneState, Unexecuted, encode, lines,
};
use iroha_core::sumeragi::lanes::original::{OriginalLaneRow, original_lane_rows};
use iroha_data_model::sumeragi_finality::taira_history::TairaSourceAnchorV1;

/// Table of the lane reader.
pub(super) const TABLE: &str = "continuing-lanes.norito";
/// The same table, derived again by the verifier of the migration.
pub(super) const AGAIN: &str = "continuing-lanes-verified.norito";
const LIMIT: usize = 1 << 20;

fn point((height, block, result): (u64, [u8; 32], [u8; 32])) -> LanePoint {
    LanePoint {
        height,
        block,
        result,
    }
}

/// One row of the lane reader in the form that the validators sign.
fn row(found: OriginalLaneRow) -> Lane {
    // A set of hashes is already in ascending order.
    let sha256 = found
        .unexecuted
        .iter()
        .fold(Sha256::new(), |all, hash| all.chain_update(hash));
    Lane {
        lane: found.lane.as_u32(),
        dataspace: found.dataspace.as_u64(),
        incarnation: found.incarnation,
        instance: found.instance,
        committee: found.committee,
        epoch: LaneEpoch {
            epoch: found.epoch.epoch,
            context: found.epoch.context.0,
        },
        state: found
            .retired_at
            .map_or(LaneState::Active, LaneState::Retired),
        frames: found.frames,
        tip: point(found.tip),
        cursor: found.cursor.map(point),
        last_merge: found.last_merge,
        unexecuted: Unexecuted {
            count: found.unexecuted.len() as u64,
            sha256: sha256.finalize().into(),
        },
    }
}

fn table(rows: Vec<OriginalLaneRow>) -> Vec<Lane> {
    let mut rows: Vec<Lane> = rows.into_iter().map(row).collect();
    rows.sort_by_key(|row| (row.lane, row.incarnation));
    rows
}

/// One seat's own folders. The lane reader opens them read-only.
#[derive(Clone, Copy)]
pub(super) struct Folders<'a> {
    /// Old global blocks.
    pub(super) archive: &'a Path,
    /// Store root with `native-contexts`. They hold the record of a lane that the State has
    /// partly forgotten. The reader checks each one against its certified block.
    pub(super) contexts: &'a Path,
    /// Old lane frames.
    pub(super) stores: &'a Path,
}

/// Derive the rows from this seat's own archive, State and lane stores.
///
/// The lane reader decodes and verifies every old frame. This program contains no decoder
/// for them. The caller has authenticated the archive and the State.
pub(super) fn derive(
    folders: Folders<'_>,
    anchor: &TairaSourceAnchorV1,
    state: &str,
) -> Result<Vec<Lane>> {
    let Folders {
        archive,
        contexts,
        stores,
    } = folders;
    let rows = original_lane_rows(archive, contexts, anchor, state, stores)?;
    Ok(table(rows))
}

/// Read the two separately derived tables and require that they are equal.
pub(super) fn read_both(local: &Path, cut: u64) -> Result<Vec<Lane>> {
    let table = read(&local.join(TABLE), LIMIT)?;
    let rows: Vec<Lane> = release::decode(&table)?;
    check(&rows, cut)?;
    if read(&local.join(AGAIN), LIMIT)? != table {
        return Err("the lane reader and the migration verifier found different lanes".into());
    }
    Ok(rows)
}

#[cfg(test)]
#[path = "lanes/tests.rs"]
pub(super) mod tests;
