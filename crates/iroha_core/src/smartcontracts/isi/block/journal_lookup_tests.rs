//! Lookups of listed block hashes in the block journal.
//!
//! In a file of its own because the journal below implements a State reader trait: the State table
//! inventory takes every such type outside test files for a production reader.
use super::*;
use crate::{
    state::{BlockHashIter, World},
    sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
};
use iroha_primitives::nonzero;
use std::sync::atomic::{AtomicUsize, Ordering};

fn test_hash(seed: u8) -> HashOf<BlockHeader> {
    HashOf::from_untyped_unchecked(iroha_crypto::Hash::new([seed]))
}
/// A journal that counts how often it is walked in order.
struct WalkCountedJournal {
    hashes: Vec<HashOf<BlockHeader>>,
    walks: AtomicUsize,
}
impl BlockHashRead for WalkCountedJournal {
    fn hash_count(&self) -> usize {
        self.hashes.len()
    }
    fn hash_at(&self, index: usize) -> Option<&HashOf<BlockHeader>> {
        self.hashes.get(index)
    }
    fn hash_range(&self, start: usize, end: usize) -> BlockHashIter<'_> {
        self.walks.fetch_add(1, Ordering::Relaxed);
        BlockHashRead::hash_range(&self.hashes, start, end)
    }
}
#[test]
fn listed_hashes_resolve_through_the_journal_whatever_the_index_proposes() {
    let journal: Vec<_> = (1..=4).map(test_hash).collect();
    let listed = [journal[3], test_hash(9), journal[0], journal[3]];
    let expected = BTreeSet::from([nonzero!(1_usize), nonzero!(4_usize)]);
    let exact = |hash: HashOf<BlockHeader>| {
        journal
            .iter()
            .position(|candidate| *candidate == hash)
            .and_then(|index| NonZeroUsize::new(index + 1))
    };
    assert_eq!(
        journal_heights_by_hash(&journal, listed, |_| None),
        expected
    );
    assert_eq!(journal_heights_by_hash(&journal, listed, exact), expected);
    for misplaced in [nonzero!(2_usize), nonzero!(99_usize)] {
        assert_eq!(
            journal_heights_by_hash(&journal, listed, |_| Some(misplaced)),
            expected
        );
    }
}
#[test]
fn a_list_of_block_hashes_walks_the_journal_once_at_most() {
    let journal = WalkCountedJournal {
        hashes: (1..=4).map(test_hash).collect(),
        walks: AtomicUsize::new(0),
    };
    let unknown = (10..=40).map(test_hash);
    assert!(journal_heights_by_hash(&journal, unknown, |_| None).is_empty());
    assert_eq!(journal.walks.load(Ordering::Relaxed), 1);

    let placed = [journal.hashes[1], journal.hashes[2]];
    let indexed = |hash: HashOf<BlockHeader>| {
        journal
            .hashes
            .iter()
            .position(|candidate| *candidate == hash)
            .and_then(|index| NonZeroUsize::new(index + 1))
    };
    assert_eq!(
        journal_heights_by_hash(&journal, placed, indexed),
        BTreeSet::from([nonzero!(2_usize), nonzero!(3_usize)])
    );
    assert_eq!(
        journal.walks.load(Ordering::Relaxed),
        1,
        "hashes the index places need no walk"
    );
}
#[test]
fn committed_heights_by_hash_agrees_with_the_single_lookup() {
    let mut chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
    chain.commit(Vec::new());
    chain.commit(Vec::new());
    let view = chain.state().view();
    let committed: Vec<_> = view.block_hashes().iter().copied().collect();
    let listed = [committed[2], test_hash(42), committed[0], committed[2]];
    let one_by_one: BTreeSet<_> = listed
        .iter()
        .filter_map(|hash| view.block_height_by_hash(*hash))
        .collect();
    assert_eq!(
        one_by_one,
        BTreeSet::from([nonzero!(1_usize), nonzero!(3_usize)])
    );
    assert_eq!(committed_heights_by_hash(&view, listed), one_by_one);
}
