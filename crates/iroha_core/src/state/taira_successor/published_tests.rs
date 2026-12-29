use super::*;
use crate::sumeragi::test_chain::{CertifiedTestChain, TestChainConfig};

fn chain(keyed: bool) -> CertifiedTestChain {
    let mut world = World::new();
    if keyed {
        runtime::keyed_state::install_for_test(&mut world);
    }
    let mut chain = CertifiedTestChain::start(TestChainConfig::new(world, 1000)).unwrap();
    chain.commit(Vec::new());
    chain
}

/// Native execution published a keyed version at this tip. A State without it must build the
/// same root from its committed rows, and the next block must name that root and execute.
#[test]
fn the_cold_root_is_the_parent_root_of_the_next_executed_block() {
    let mut chain = chain(true);
    let header = chain.committed(2).block().header();
    let state = chain.state();
    let native = state.published_taira_source().unwrap();
    *state.keyed_versions.lock() = KeyedVersions::default();
    assert_eq!(state.published_taira_source(), None);
    assert_eq!(state.publish_taira_source(header).unwrap(), native);
    assert_eq!(state.published_taira_source(), Some(native));
    chain.commit(Vec::new());
    let next = chain.committed(3);
    assert_eq!(next.commitment().execution.parent_world_state_root, native);
}

/// The header must be that of the execution tip, and the State must select the keyed profile.
#[test]
fn another_header_or_an_unkeyed_state_publishes_no_root() {
    let refusal = |chain: &CertifiedTestChain, height: u64| {
        let header = chain.committed(height).block().header();
        let error = chain.state().publish_taira_source(header).unwrap_err();
        error.to_string()
    };
    let keyed = chain(true);
    assert!(refusal(&keyed, 1).contains("does not end at the audited block"));
    assert!(refusal(&chain(false), 2).contains("does not select the keyed commitment"));
}
