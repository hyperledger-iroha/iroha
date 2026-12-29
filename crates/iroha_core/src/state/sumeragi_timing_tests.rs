use std::{sync::Arc, time::Duration};

use super::*;

#[test]
fn v2_block_cadence_reads_the_signed_genesis_value() {
    let kura = crate::kura::Kura::blank_kura_for_testing();
    let query = crate::query::store::LiveQueryStore::start_test();
    let state = State::new_for_testing(World::default(), Arc::clone(&kura), query);
    let mut parameters = state.world.parameters.block();
    parameters.sumeragi.block_cadence_ms =
        NonZeroU64::new(1_000).expect("test cadence must be non-zero");
    parameters.commit();

    assert_eq!(state.sumeragi_block_cadence(), Duration::from_secs(1));
}
