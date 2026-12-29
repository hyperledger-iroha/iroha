use super::*;
use crate::{
    state::{World, native_execution_tip::taira_cut_fixture::CutStore},
    sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
};

fn refusal(state: &State) -> String {
    SccpHistoryRead::replay_taira_source(state)
        .unwrap_err()
        .to_string()
}

/// The records come from the seat's own store. A private copy without them is not accepted.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_private_copy_without_the_original_records_is_refused() {
    let store = CutStore::new();
    let missing = refusal(store.state());
    assert!(!missing.contains("does not end at the last archived block"));
    assert!(!missing.contains("has no Taira archive"));
    let folder = store.kura().store_root().join("native-contexts");
    std::fs::create_dir_all(folder).unwrap();
    assert!(SccpHistoryRead::replay_taira_source(store.state()).is_err());
}

#[test]
fn an_ordinary_store_has_no_archived_records() {
    let mut chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
    chain.commit(Vec::new());
    assert!(refusal(chain.state()).contains("has no Taira archive"));
}
