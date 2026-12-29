//! An ordinary State restore at or below A is refused, with and without the feature `taira-cut`.
//!
//! The module sits below the native execution tip, because only that module can put a State at A
//! on the store of a node. `sumeragi/node/taira_cut_refusal_tests.rs` uses that State.
//!
//! TODO: delete this file with the feature after the adoption.

use super::{taira_fixture::AdoptedTairaStore, *};
use crate::{kura::taira_fixture::ArchiveFixture, runtime};
use iroha_data_model::{
    block::consensus::SumeragiRootScope,
    runtime::{
        checkpoint::{RuntimeAdoptionAnchorV1, RuntimeBoundaryV1},
        lifecycle::AdoptionRecordV1,
    },
    sumeragi_finality::pq::TAIRA_CHAIN_ID_V1,
};

const A: u64 = 3;

/// Put the ratified adoption anchor at F into World.
pub(crate) fn install_anchor(state: &State, archive: &ArchiveFixture) {
    runtime::activate_additions_for_testing(
        &state.world,
        runtime::catalog::additions::RUNTIME_LIFECYCLE.module,
    )
    .unwrap();
    let foundation = archive.checkpoint();
    let mut world = state.world.block();
    world.runtime_boundaries.insert(
        foundation.height,
        RuntimeBoundaryV1::AdoptionAnchor(RuntimeAdoptionAnchorV1 {
            record: AdoptionRecordV1 {
                network: archive.anchor().network_id(),
                height: foundation.height,
                block_hash: *foundation.block_hash.as_ref(),
                predecessor_world_root: [0; 32],
                imported_state_root: [0; 32],
                committee: [0; 32],
                selection: runtime::release_catalog().unwrap().baseline_id,
                authorization: [0; 32],
            },
            attestations: Vec::new(),
        }),
    );
    world.commit();
}

fn tip_at_a(archive: &ArchiveFixture) -> NativeExecutionTip {
    let archived = archive.anchor();
    let header = archived.header();
    NativeExecutionTip(NativeExecutionTipRecord {
        root_scope: SumeragiRootScope::Global,
        height: archived.height(),
        creation_time_ms: u64::try_from(header.creation_time().as_millis()).unwrap(),
        iroha_hash: archived.block_hash(),
        core_hash: archived.core_hash(),
        result: archived.result(),
    })
}

/// A State without any block over the store of a commissioned node.
pub(crate) fn empty_state(kura: &Arc<Kura>, archive: &ArchiveFixture) -> State {
    State::new_with_chain_and_network_id_for_testing(
        World::default(),
        Arc::clone(kura),
        crate::query::store::LiveQueryStore::start_test(),
        TAIRA_CHAIN_ID_V1.into(),
        archive.anchor().network_id(),
    )
}

/// A State that ends at A over the store of a commissioned node. Its tip is the exact audited
/// decision and its World holds the adoption anchor, so only the height of A refuses it.
pub(crate) fn state_at_a(store: &AdoptedTairaStore) -> Arc<State> {
    let mut state = empty_state(store.kura(), &store.archive);
    for height in 1..=A {
        state.push_block_hash_for_testing(store.hash(height));
    }
    state.native_execution_tip = initialize(
        &state.ivm_execution_budget(),
        Some(tip_at_a(&store.archive)),
        None,
    )
    .unwrap();
    install_anchor(&state, &store.archive);
    Arc::new(state)
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_snapshot_at_or_below_a_is_not_restored() {
    let store = AdoptedTairaStore::new(2, 1);
    let network = store.archive.anchor().network_id();
    let hashes = (1..=A).map(|height| store.hash(height)).collect::<Vec<_>>();
    for end in 0..=hashes.len() {
        let claim = NativeExecutionTipSnapshot::from_original(
            (end == hashes.len()).then(|| tip_at_a(&store.archive)),
            None,
        );
        let restored = claim.restore(
            &AllocationBudget::new(64 * 1024 * 1024),
            &TAIRA_CHAIN_ID_V1.into(),
            &network,
            &hashes[..end],
            store.kura(),
            &mut |_| panic!("no block of a refused restore is observed"),
        );
        assert!(
            matches!(
                restored,
                Err(TipRestoreError::History(reason)) if reason
                    == "Taira recovery requires a current snapshot above the archived prefix"
            ),
            "restore at height {end}"
        );
    }
}
