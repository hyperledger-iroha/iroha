//! The lane stores a node must be able to read before it can propose a global block.

use std::{
    io,
    time::{Duration, Instant},
};

use iroha_data_model::sumeragi_lanes::{SumeragiLaneRecord, SumeragiLaneState};
use iroha_model_base::topology::LaneId;

use crate::execution_attempt::ExecutionAttemptError as Attempt;

/// How long the start-up check waits for a lane store that is only temporarily unavailable.
pub(in crate::sumeragi) const START_WAIT: Duration = Duration::from_secs(120);
const RETRY: Duration = Duration::from_millis(50);

/// One lane whose own blocks this node must be able to read before it can propose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ActiveLane {
    /// The lane.
    pub lane: LaneId,
    /// Last lane height merged by the applied global State.
    pub merged: u64,
    /// Last lane height of this node's own store.
    pub tip: u64,
}

/// Read the tip of every lane store that a proposal of global `height` asks, in lane order.
///
/// # Errors
/// Names the first lane whose store does not open or authenticate, is missing, or stays
/// temporarily unavailable for `wait`.
pub(in crate::sumeragi) fn active_lanes(
    lanes: &SumeragiLaneState,
    height: u64,
    wait: Duration,
    tip: impl Fn(&SumeragiLaneRecord) -> Result<Option<u64>, Attempt<io::Error>>,
) -> Result<Vec<ActiveLane>, String> {
    let deadline = Instant::now() + wait;
    super::merge::mergeable(lanes, height)
        .map(|record| {
            let mut reported = false;
            loop {
                let error = match tip(record) {
                    Ok(Some(tip)) => {
                        return Ok(ActiveLane {
                            lane: record.lane,
                            merged: record.merged.height,
                            tip,
                        });
                    }
                    Ok(None) => {
                        return Err(format!(
                            "lane {} has no block store on this node",
                            record.lane
                        ));
                    }
                    Err(error) => error,
                };
                let temporary = matches!(
                    error.io_kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                );
                if !temporary || Instant::now() >= deadline {
                    return Err(format!("lane {} block store: {error}", record.lane));
                }
                if !reported {
                    iroha_logger::warn!(lane = %record.lane, %error, "waiting for a lane block store");
                    reported = true;
                }
                std::thread::sleep(RETRY);
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use iroha_data_model::sumeragi_lanes::SumeragiLaneFrontier;

    use super::*;
    use crate::sumeragi::lanes::tests::record;

    fn lanes(ids: &[(u32, u64)]) -> SumeragiLaneState {
        SumeragiLaneState {
            lanes: ids
                .iter()
                .map(|(id, merged)| {
                    let mut record = record(None);
                    record.lane = LaneId::new(*id);
                    record.active_from = 3;
                    record.merged = SumeragiLaneFrontier {
                        height: *merged,
                        ..record.merged
                    };
                    record
                })
                .collect(),
            ..SumeragiLaneState::default()
        }
    }

    #[test]
    fn every_lane_a_proposal_reads_is_asked_once_and_reported_beside_its_cursor() {
        let state = lanes(&[(1, 0), (5, 1_345)]);
        let asked = RefCell::new(Vec::new());
        let tip = |record: &SumeragiLaneRecord| {
            asked.borrow_mut().push(record.lane.as_u32());
            Ok(Some(record.merged.height + 1))
        };
        assert_eq!(
            active_lanes(&state, 4, Duration::ZERO, tip).unwrap(),
            [(1, 0, 1), (5, 1_345, 1_346)].map(|(lane, merged, tip)| ActiveLane {
                lane: LaneId::new(lane),
                merged,
                tip,
            })
        );
        assert_eq!(*asked.borrow(), [1, 5]);
        // At the activation height itself no proposal reads the lane yet.
        assert_eq!(active_lanes(&state, 3, Duration::ZERO, tip).unwrap(), []);
        assert_eq!(asked.borrow().len(), 2);
    }

    #[test]
    fn a_lane_store_that_cannot_be_read_is_named_and_never_skipped() {
        let state = lanes(&[(1, 0), (5, 1_345), (7, 0)]);
        for (answer, expected) in [
            (
                Some(io::ErrorKind::InvalidData),
                "lane 5 block store: broken",
            ),
            (Some(io::ErrorKind::NotFound), "lane 5 block store: broken"),
            (None, "lane 5 has no block store on this node"),
        ] {
            let error = active_lanes(&state, 4, Duration::from_secs(60), |record| {
                assert_ne!(record.lane.as_u32(), 7, "the first failure ends the check");
                if record.lane.as_u32() == 1 {
                    return Ok(Some(0));
                }
                answer.map_or(Ok(None), |kind| Err(io::Error::new(kind, "broken").into()))
            })
            .unwrap_err();
            assert_eq!(error, expected);
        }
    }

    #[test]
    fn a_busy_lane_store_is_asked_again_until_the_deadline() {
        let state = lanes(&[(5, 7)]);
        let busy = || Err(io::Error::new(io::ErrorKind::WouldBlock, "busy").into());
        let calls = Cell::new(0);
        let ready = active_lanes(&state, 4, Duration::from_secs(60), |_| {
            calls.set(calls.get() + 1);
            if calls.get() < 3 { busy() } else { Ok(Some(7)) }
        })
        .unwrap();
        assert_eq!((ready.len(), ready[0].tip, calls.get()), (1, 7, 3));
        assert_eq!(
            active_lanes(&state, 4, Duration::ZERO, |_| busy()).unwrap_err(),
            "lane 5 block store: busy"
        );
    }
}
