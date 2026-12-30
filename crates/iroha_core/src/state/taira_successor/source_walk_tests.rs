use super::*;
use crate::state::native_execution_tip::taira_cut_fixture::CutStore;

fn claim(store: &CutStore) -> NativeExecutionTipSnapshot {
    let text = norito::json::to_json(&store.state().native_execution_tip).unwrap();
    norito::json::from_str(&text).unwrap()
}

fn decisions(store: &CutStore) -> [&TairaSourceAnchorV1; 2] {
    let kura = store.kura();
    [
        kura.taira_cut_predecessor().unwrap(),
        kura.taira_cut_tip().unwrap(),
    ]
}

fn refusal<T>(result: Result<T, TipRestoreError>) -> String {
    match result {
        Err(TipRestoreError::History(reason)) => reason,
        Err(other) => panic!("expected a refusal by the archive, got {other:?}"),
        Ok(_) => panic!("expected a refusal by the archive"),
    }
}

/// The ordinary restore refuses A. The audited decisions of A-1 and A replace the certified
/// successor, and every field of the claim must equal them.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn the_tip_at_the_end_of_the_archive_needs_both_audited_decisions() {
    let store = CutStore::new();
    let [previous, archived] = decisions(&store);
    let budget = AllocationBudget::new(1 << 20);
    let restored = claim(&store)
        .restore_source(&budget, [previous, archived])
        .unwrap();
    assert!(restored.state_root.is_none());
    let expected = &store.state().native_execution_tip;
    assert_eq!(
        norito::json::to_json(&restored.cell).unwrap(),
        norito::json::to_json(expected).unwrap()
    );

    let differs = "Taira snapshot tip or undo differs from authenticated history";
    let mut changed = claim(&store);
    changed.blocks.as_mut().unwrap().result[0] ^= 1;
    assert_eq!(
        refusal(changed.restore_source(&budget, [previous, archived])),
        differs
    );
    let mut changed = claim(&store);
    changed.revert = None;
    assert_eq!(
        refusal(changed.restore_source(&budget, [previous, archived])),
        differs
    );
    for decisions in [[archived, archived], [archived, previous]] {
        assert_eq!(
            refusal(claim(&store).restore_source(&budget, decisions)),
            "the two audited Taira decisions are not consecutive"
        );
    }
}

/// The committee progress of the converted World is checked against every certified result,
/// so the walk must show all of them, in order, and nothing of another chain.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn the_walk_shows_every_certified_result_up_to_the_end_of_the_archive() {
    let store = CutStore::new();
    let [previous, archived] = decisions(&store);
    let budget = AllocationBudget::new(256 << 20);
    let hashes = (1..=archived.height())
        .map(|height| store.archive.proof(height).block_header.hash())
        .collect::<Vec<_>>();
    let mut seen = Vec::new();
    let mut walk = |hashes: &[HashOf<BlockHeader>], end: &TairaSourceAnchorV1| {
        seen.clear();
        let result = NativeExecutionTipSnapshot::observe_source(
            store.kura(),
            &budget,
            hashes,
            end,
            &mut |block| {
                seen.push(block.height());
                Ok(())
            },
        );
        (result, seen.clone())
    };
    let (result, heights) = walk(&hashes, archived);
    result.unwrap();
    assert_eq!(heights, (1..=archived.height()).collect::<Vec<_>>());

    let foreign = HashOf::from_untyped_unchecked(iroha_crypto::Hash::new([9]));
    let mut genesis = hashes.clone();
    genesis[0] = foreign;
    assert!(refusal(walk(&genesis, archived).0).contains("another genesis"));
    let mut block = hashes.clone();
    block[1] = foreign;
    assert!(refusal(walk(&block, archived).0).contains("another block"));
    let short = &hashes[..hashes.len() - 1];
    assert!(refusal(walk(short, archived).0).contains("does not end at the audited"));
    assert!(refusal(walk(&hashes, previous).0).contains("does not end at the audited"));
    assert!(refusal(walk(&[], archived).0).contains("another genesis"));
}

/// A refusal of the committee check stops the walk and stays what it was.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_refusal_by_the_observer_stops_the_walk() {
    let store = CutStore::new();
    let [_, archived] = decisions(&store);
    let hashes = (1..=archived.height())
        .map(|height| store.archive.proof(height).block_header.hash())
        .collect::<Vec<_>>();
    let mut calls = 0;
    let result = NativeExecutionTipSnapshot::observe_source(
        store.kura(),
        &AllocationBudget::new(256 << 20),
        &hashes,
        archived,
        &mut |_| {
            calls += 1;
            Err("the committee progress differs".into())
        },
    );
    assert_eq!(refusal(result), "the committee progress differs");
    assert_eq!(calls, 1);
}
