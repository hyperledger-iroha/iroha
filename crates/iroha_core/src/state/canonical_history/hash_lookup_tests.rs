//! A block hash resolves through Kura's reverse index only where the journal holds that hash.

use super::*;
use crate::{
    state::{BlockHashIter, BlockHashRead, StateReadOnly, World},
    sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
};
use std::sync::atomic::{AtomicUsize, Ordering};

/// A view's journal that counts how often it is walked in order.
struct ObservedJournal<'a> {
    journal: &'a dyn BlockHashRead,
    walks: AtomicUsize,
}

impl BlockHashRead for ObservedJournal<'_> {
    fn hash_count(&self) -> usize {
        self.journal.hash_count()
    }

    fn hash_at(&self, index: usize) -> Option<&HashOf<BlockHeader>> {
        self.journal.hash_at(index)
    }

    fn hash_range(&self, start: usize, end: usize) -> BlockHashIter<'_> {
        self.walks.fetch_add(1, Ordering::Relaxed);
        self.journal.hash_range(start, end)
    }
}

fn three_block_chain() -> CertifiedTestChain {
    let mut chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
    chain.commit(Vec::new());
    chain.commit(Vec::new());
    chain
}

fn at(height: usize) -> NonZeroUsize {
    NonZeroUsize::new(height).expect("positive height")
}

#[test]
fn an_indexed_block_hash_resolves_without_walking_the_journal() {
    let chain = three_block_chain();
    let view = chain.state().view();
    let journal = ObservedJournal {
        journal: view.block_hashes(),
        walks: AtomicUsize::new(0),
    };
    let source = CanonicalHistorySource::new(view.kura(), &journal, None, view.execution_budget());
    for position in 0..3 {
        let hash = *view.block_hashes().get(position).expect("committed hash");
        assert_eq!(source.block_height_by_hash(hash), Some(at(position + 1)));
        assert_eq!(view.block_height_by_hash(hash), Some(at(position + 1)));
    }
    assert_eq!(
        journal.walks.load(Ordering::Relaxed),
        0,
        "an indexed hash is confirmed by one journal slot"
    );

    let unknown = HashOf::from_untyped_unchecked(iroha_crypto::Hash::new([42]));
    assert_eq!(source.block_height_by_hash(unknown), None);
    assert_eq!(view.block_height_by_hash(unknown), None);
}

#[test]
fn a_block_hash_missing_from_the_index_is_found_in_the_journal() {
    let chain = three_block_chain();
    let view = chain.state().view();
    // This store has committed nothing, so its reverse index proposes no height.
    let unindexed = Kura::blank_kura_for_testing();
    let source = CanonicalHistorySource::new(
        &unindexed,
        view.block_hashes(),
        None,
        view.execution_budget(),
    );
    for position in 0..3 {
        let hash = *view.block_hashes().get(position).expect("committed hash");
        assert_eq!(unindexed.get_block_height_by_hash(hash), None);
        assert_eq!(source.block_height_by_hash(hash), Some(at(position + 1)));
    }
}

#[test]
fn the_journal_overrules_an_index_that_places_a_hash_elsewhere() {
    let chain = three_block_chain();
    let view = chain.state().view();
    let committed: Vec<HashOf<BlockHeader>> = view.block_hashes().iter().copied().collect();
    // Without the first hash, this journal holds each block one height below the index's answer.
    let shifted = committed[1..].to_vec();
    let source = CanonicalHistorySource::new(view.kura(), &shifted, None, view.execution_budget());
    assert_eq!(
        view.kura().get_block_height_by_hash(committed[2]),
        Some(at(3))
    );
    assert_eq!(source.block_height_by_hash(committed[2]), Some(at(2)));
    assert_eq!(source.block_height_by_hash(committed[1]), Some(at(1)));
    assert_eq!(source.block_height_by_hash(committed[0]), None);
}
