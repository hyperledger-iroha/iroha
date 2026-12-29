//! The bytes of the lane table that the validators approve.
//!
//! Commissioning defines the layout and requires that two separately written programs give
//! the same bytes. These types are therefore declared here again and not shared.

use super::{Checked, Digest, Life, Row, Tip};

#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_adoption_import::TairaLaneEpochV1")]
struct Epoch {
    epoch: u64,
    context: Digest,
}

#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_adoption_import::TairaLanePointV1")]
struct Point {
    height: u64,
    block: Digest,
    result: Digest,
}

#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_adoption_import::TairaLaneStateV1")]
enum State {
    Active,
    Retired(u64),
}

#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_adoption_import::TairaLaneUnexecutedV1")]
struct Unexecuted {
    count: u64,
    sha256: Digest,
}

#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_adoption_import::TairaContinuingLaneV1")]
struct Lane {
    lane: u32,
    dataspace: u64,
    incarnation: Digest,
    instance: Digest,
    committee: Digest,
    epoch: Epoch,
    state: State,
    frames: u64,
    tip: Point,
    cursor: Option<Point>,
    last_merge: u64,
    unexecuted: Unexecuted,
}

impl From<Tip> for Point {
    fn from(tip: Tip) -> Self {
        Self {
            height: tip.height,
            block: tip.hash,
            result: tip.result,
        }
    }
}

impl TryFrom<&Row> for Lane {
    type Error = String;

    fn try_from(row: &Row) -> Checked<Self> {
        let state = match row.life {
            Life::Active => State::Active,
            Life::Retired(Some(height)) => State::Retired(height),
            Life::Retired(None) => {
                return Err(format!(
                    "lane {}: the State has forgotten when this incarnation retired, and the \
                     table has no value for that",
                    row.lane
                ));
            }
        };
        let (count, sha256) = row.never_executed;
        Ok(Self {
            lane: row.lane,
            dataspace: row.dataspace,
            incarnation: row.incarnation,
            instance: row.instance,
            committee: row.committee,
            epoch: Epoch {
                epoch: 0,
                context: row.epoch_context,
            },
            state,
            frames: row.frames,
            tip: row.tip.into(),
            cursor: row.cursor.map(Into::into),
            last_merge: row.last_merge.unwrap_or(0),
            unexecuted: Unexecuted { count, sha256 },
        })
    }
}

/// Encode rows that are ordered by lane and incarnation.
///
/// # Errors
///
/// The retirement height of an incarnation is unknown, or the encoder fails.
pub(super) fn encode<'a>(rows: impl IntoIterator<Item = &'a Row>) -> Checked<Vec<u8>> {
    let lanes = rows
        .into_iter()
        .map(Lane::try_from)
        .collect::<Checked<Vec<_>>>()?;
    norito::encode_canonical(&lanes).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row() -> Row {
        let tip = Tip {
            height: 2,
            hash: [6; 32],
            result: [7; 32],
        };
        Row {
            lane: 5,
            dataspace: 105,
            incarnation: [1; 32],
            instance: [2; 32],
            committee: [3; 32],
            epoch_context: [4; 32],
            created_at: 9,
            life: Life::Retired(Some(25)),
            frames: 2,
            tip,
            cursor: Some(tip),
            last_merge: Some(20),
            never_executed: (1, [8; 32]),
        }
    }

    #[test]
    fn every_field_has_its_own_place_in_the_table() {
        let bytes = encode([&row()]).unwrap();
        let [lane]: [Lane; 1] = norito::decode_from_bytes::<Vec<Lane>>(&bytes)
            .unwrap()
            .try_into()
            .ok()
            .unwrap();
        assert_eq!((lane.lane, lane.dataspace), (5, 105));
        assert_eq!(
            [lane.incarnation, lane.instance, lane.committee],
            [[1; 32], [2; 32], [3; 32]]
        );
        assert_eq!((lane.epoch.epoch, lane.epoch.context), (0, [4; 32]));
        assert!(matches!(lane.state, State::Retired(25)));
        let cursor = lane.cursor.unwrap();
        for point in [&lane.tip, &cursor] {
            assert_eq!(
                (point.height, point.block, point.result),
                (2, [6; 32], [7; 32])
            );
        }
        assert_eq!((lane.frames, lane.last_merge), (2, 20));
        assert_eq!(
            (lane.unexecuted.count, lane.unexecuted.sha256),
            (1, [8; 32])
        );
    }

    #[test]
    fn a_forgotten_retirement_height_is_never_guessed() {
        let mut row = row();
        row.life = Life::Retired(None);
        row.cursor = None;
        assert!(encode([&row]).unwrap_err().contains("forgotten"));
    }
}
