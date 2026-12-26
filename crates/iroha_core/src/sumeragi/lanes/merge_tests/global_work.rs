//! The global work of committed global blocks (`specs/sumeragi_lanes.md` §0, §8): the inputs a
//! block executed by the lane that carried them and the lane blocks it merged.

use super::*;
use crate::sumeragi::lanes::work::GlobalBlockWork;

#[test]
fn global_block_work_counts_inputs_by_carrying_lane_and_merged_frames() {
    let mut fixture = Fixture::start();
    fixture.chain.commit(Vec::new());
    fixture.chain.commit(Vec::new());
    assert_eq!(fixture.chain.height(), 3);
    let first = fixture.log(&lane_user(), "lane one", GENESIS_MS - 12);
    let second = fixture.log(&lane_user(), "lane two", GENESIS_MS - 11);
    let third = fixture.log(&lane_user(), "lane three", GENESIS_MS - 10);
    fixture.certify(1, 3, vec![first, second]);
    fixture.certify(2, 3, vec![third]);
    let own = fixture.log(&other_user(), "own", GENESIS_MS - 9);
    assert_eq!(fixture.chain.commit(vec![own]), vec![true]);
    let merged = fixture.chain.committed(4);
    assert_eq!(merged.block().merged_entrypoint_count(), 3);
    let work = GlobalBlockWork::of(merged.block());
    assert_eq!(work.inputs, BTreeMap::from([(GLOBAL_LANE, 1), (LANE, 3)]));
    assert_eq!(work.merged_frames, BTreeMap::from([(LANE, 2)]));
    assert_eq!(work.total_inputs(), 4);

    // A block without merges does only its own work.
    let alone = fixture.log(&other_user(), "alone", GENESIS_MS - 8);
    assert_eq!(fixture.chain.commit(vec![alone]), vec![true]);
    let own_only = GlobalBlockWork::of(fixture.chain.committed(5).block());
    assert_eq!(own_only.inputs, BTreeMap::from([(GLOBAL_LANE, 1)]));
    assert!(own_only.merged_frames.is_empty());

    // Telemetry adds the blocks of one classified chunk lane by lane.
    let mut chunk = GlobalBlockWork::default();
    assert_eq!(chunk.total_inputs(), 0);
    chunk.add(&work);
    chunk.add(&own_only);
    assert_eq!(chunk.inputs, BTreeMap::from([(GLOBAL_LANE, 2), (LANE, 3)]));
    assert_eq!(chunk.merged_frames, BTreeMap::from([(LANE, 2)]));
    assert_eq!(
        crate::sumeragi::lanes::work::input_slots(&fixture.chain.state().world_view()),
        block_capacity(&fixture.chain.state().world_view())
    );
}
