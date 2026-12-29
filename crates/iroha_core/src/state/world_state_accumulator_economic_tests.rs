//! The selected economic record family contributes to the certified World commitment.

use super::WorldStateAccumulator;
use crate::{
    runtime::{
        activate_additions_for_testing,
        catalog::additions::{PARLIAMENT_ANONYMOUS, PARLIAMENT_ECONOMICS},
    },
    state::{World, WorldReadOnly},
};
use iroha_data_model::governance::economics::{frame, sample_mandate};

#[test]
fn economic_rows_are_authenticated_in_forward_cold_and_reverse_world_capture() {
    let world = World::default();
    activate_additions_for_testing(&world, PARLIAMENT_ANONYMOUS.module).unwrap();
    activate_additions_for_testing(&world, PARLIAMENT_ECONOMICS.module).unwrap();
    let mut block = world.block();
    let selection = block.runtime_selection().clone();
    let before = WorldStateAccumulator::capture(&block).unwrap();
    let root = before.root(&selection).unwrap();
    let mandate = sample_mandate();
    let key = format!("terms/{}", hex::encode(mandate.id().unwrap()));
    let bytes = frame(&mandate).unwrap();
    // Injecting an isolated row tests storage only. It has no parliamentary authority.
    block.economic_records.insert(key.clone(), bytes.clone());
    let applied = before.apply_block(&block).unwrap();
    assert_eq!(applied, WorldStateAccumulator::capture(&block).unwrap());
    assert_ne!(root, applied.root(&selection).unwrap());
    assert_eq!(
        before,
        WorldStateAccumulator::capture_predecessor(&block).unwrap()
    );
    let mut altered = bytes;
    *altered.last_mut().unwrap() ^= 1;
    block.economic_records.insert(key, altered);
    let changed = before.apply_block(&block).unwrap();
    assert_eq!(changed, WorldStateAccumulator::capture(&block).unwrap());
    assert_ne!(
        applied.root(&selection).unwrap(),
        changed.root(&selection).unwrap()
    );
    drop(block);
    assert_eq!(
        before,
        WorldStateAccumulator::capture(&world.block()).unwrap()
    );
}
