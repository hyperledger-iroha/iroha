//! The lanes that continue after the last old block, as the validators sign them.
//!
//! There is one row for every lane incarnation that ever existed up to that block: active,
//! retired or empty. One lane can have several, because closing a lane starts a new
//! incarnation. A row holds decoded values only, never the digest of a file: the seats hold
//! the same blocks in different bytes.

use sha2::{Digest, Sha256};

use super::{CutError, refuse};

/// Epoch that certifies the blocks of the lane.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_adoption_import::TairaLaneEpochV1")]
pub struct LaneEpoch {
    /// Number of the epoch.
    pub epoch: u64,
    /// Digest of the complete epoch context.
    pub context: [u8; 32],
}

/// One decided lane block. A lane without blocks has height 0 and the starting values of
/// the State.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_adoption_import::TairaLanePointV1")]
pub struct LanePoint {
    /// Height on the lane.
    pub height: u64,
    /// Hash of the lane block.
    pub block: [u8; 32],
    /// Its certified execution result.
    pub result: [u8; 32],
}

/// Whether the incarnation still accepts blocks.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_adoption_import::TairaLaneStateV1")]
pub enum LaneState {
    /// It continues after the cut.
    Active,
    /// Retired at this global height.
    Retired(u64),
}

/// Transactions that the lane certified and that no State ever executed.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_adoption_import::TairaLaneUnexecutedV1")]
pub struct Unexecuted {
    /// How many there are.
    pub count: u64,
    /// SHA-256 of their 32-byte hashes in ascending order, without separators.
    pub sha256: [u8; 32],
}

/// One incarnation of one lane.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_adoption_import::TairaContinuingLaneV1")]
pub struct Lane {
    /// Number of the lane.
    pub lane: u32,
    /// Data space of the lane.
    pub dataspace: u64,
    /// Identity of this incarnation.
    pub incarnation: [u8; 32],
    /// Consensus instance of this incarnation.
    pub instance: [u8; 32],
    /// Digest of its committee.
    pub committee: [u8; 32],
    /// Epoch that certifies its blocks.
    pub epoch: LaneEpoch,
    /// Active or retired.
    pub state: LaneState,
    /// Number of stored old frames. The old release stores every block from 1 to the tip.
    pub frames: u64,
    /// Last decided lane block.
    pub tip: LanePoint,
    /// Where the certified State stands. It must be the tip. It is absent exactly when the
    /// State holds neither a record nor a custody row of this incarnation, which only
    /// happens some time after its retirement.
    pub cursor: Option<LanePoint>,
    /// Global height of the last merge, 0 if there was none.
    pub last_merge: u64,
    /// What the lane certified and nothing executed.
    pub unexecuted: Unexecuted,
}

/// Encode a checked table. The digest of these bytes is `lanes_sha256`.
///
/// # Errors
/// Refuses every table that [`check`] refuses.
pub fn encode(rows: &[Lane], cut: u64) -> Result<Vec<u8>, CutError> {
    check(rows, cut)?;
    super::encode(&rows.to_vec())
}

/// Refuse a table that is empty, out of order, incomplete or ahead of its State.
///
/// # Errors
/// Names the lane, its incarnation and the first rule that the row breaks.
pub fn check(rows: &[Lane], cut: u64) -> Result<(), CutError> {
    if rows.is_empty() {
        return refuse("the lanes that continue after the cut are not bound yet");
    }
    let order = |row: &Lane| (row.lane, row.incarnation);
    if !rows.is_sorted_by(|a, b| order(a) < order(b)) {
        return refuse("the lane rows are not sorted by lane and incarnation, or repeat one");
    }
    for row in rows {
        let ids = [
            row.incarnation,
            row.instance,
            row.committee,
            row.epoch.context,
        ];
        let retired = match row.state {
            LaneState::Active => 0,
            LaneState::Retired(height) => height,
        };
        let none = row.unexecuted.sha256 == <[u8; 32]>::from(Sha256::digest([]));
        let reason = if ids.contains(&[0; 32]) {
            "an identity is missing"
        } else if row.cursor.as_ref().is_some_and(|at| *at != row.tip)
            || (row.cursor.is_none() && row.state == LaneState::Active)
        {
            "the State does not stand at the last lane block"
        } else if row.frames != row.tip.height {
            "the number of frames does not fit the last lane block"
        } else if row.last_merge > cut || retired > cut {
            "a height lies after the last old block"
        } else if (row.unexecuted.count == 0) != none {
            "count and digest of the unexecuted transactions disagree"
        } else {
            continue;
        };
        return Err(CutError::Lane {
            lane: row.lane,
            incarnation: hex::encode(row.incarnation),
            reason,
        });
    }
    Ok(())
}

/// Every signed value of the rows in plain words.
#[must_use]
pub fn lines(rows: &[Lane]) -> Vec<String> {
    let mut lines = vec![format!("Lanes that continue after A: {}", rows.len())];
    for row in rows {
        // Without `..`: a new field does not compile here before it has a line.
        let Lane {
            lane,
            dataspace,
            incarnation,
            instance,
            committee,
            epoch: LaneEpoch { epoch, context },
            state,
            frames,
            tip,
            cursor,
            last_merge,
            unexecuted: Unexecuted { count, sha256 },
        } = row;
        let LanePoint {
            height,
            block,
            result,
        } = tip;
        let [
            incarnation,
            instance,
            committee,
            context,
            block,
            result,
            digest,
        ] = [
            incarnation,
            instance,
            committee,
            context,
            block,
            result,
            sha256,
        ]
        .map(hex::encode);
        let state = match state {
            LaneState::Active => "active".to_owned(),
            LaneState::Retired(height) => format!("retired at block {height}"),
        };
        let (last, name) = if *height == 0 {
            ("no lane blocks".to_owned(), "starting values ")
        } else {
            (format!("last lane block  {height}"), "its hash        ")
        };
        let known = match cursor {
            None => "the State has already forgotten this retired lane".to_owned(),
            Some(at) if at == tip => "the State stands at the last lane block".to_owned(),
            Some(LanePoint {
                height,
                block,
                result,
            }) => format!(
                "THE STATE STANDS AT ANOTHER LANE BLOCK, {height} {} result {}",
                hex::encode(block),
                hex::encode(result)
            ),
        };
        let unexecuted = if *count == 0 {
            format!("every certified transaction was executed, digest {digest}")
        } else {
            format!("{count} CERTIFIED TRANSACTIONS WERE NEVER EXECUTED, digest {digest}")
        };
        lines.extend([
            format!("  Lane {lane}, data space {dataspace}, {state}"),
            format!("    incarnation      {incarnation}"),
            format!("    instance         {instance}"),
            format!("    committee        {committee}"),
            format!("    epoch            {epoch} context {context}"),
            format!("    {last}"),
            format!("    stored frames    {frames}"),
            format!("    {name} {block}"),
            format!("    its result       {result}"),
            format!("    last merge       {last_merge}"),
            format!("    {known}"),
            format!("    {unexecuted}"),
        ]);
    }
    lines
}
