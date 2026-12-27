//! Allocation-conscious accessors for the committed block-hash journal.
use super::{State, is_stable_state_view_generation};
use iroha_crypto::HashOf;
use iroha_data_model::{block::BlockHeader, transaction::signed::TransactionEntrypoint};
use std::num::NonZeroUsize;
impl State {
    /// Snapshot committed block hashes from the block-hash journal.
    ///
    /// This is cheaper than acquiring a full [`StateView`](super::StateView) when only the
    /// committed hash sequence is required.
    #[track_caller]
    pub fn committed_block_hashes_snapshot(&self) -> Vec<HashOf<BlockHeader>> {
        self.block_hashes.view().iter().copied().collect()
    }
    /// Compare an expected committed hash sequence without cloning the journal.
    #[track_caller]
    pub fn committed_block_hashes_match(&self, expected: &[HashOf<BlockHeader>]) -> bool {
        let hashes = self.block_hashes.view();
        hashes.len() == expected.len() && hashes.iter().copied().eq(expected.iter().copied())
    }
    /// Visit committed hashes in one-based height order without cloning the journal.
    ///
    /// # Errors
    ///
    /// Returns the first error produced by `visit`.
    #[track_caller]
    pub fn try_for_each_committed_block_hash<E>(
        &self,
        mut visit: impl FnMut(NonZeroUsize, HashOf<BlockHeader>) -> core::result::Result<(), E>,
    ) -> core::result::Result<(), E> {
        let hashes = self.block_hashes.view();
        for (index, hash) in hashes.iter().copied().enumerate() {
            let height = NonZeroUsize::new(index.saturating_add(1))
                .expect("enumerated block height is non-zero");
            visit(height, hash)?;
        }
        Ok(())
    }
    /// Return the committed block hash at one-based `height` without cloning
    /// the complete block-hash journal.
    #[track_caller]
    pub fn committed_block_hash_at_height(&self, height: u64) -> Option<HashOf<BlockHeader>> {
        let index = usize::try_from(height).ok()?.checked_sub(1)?;
        self.block_hashes.view().get(index).copied()
    }
    /// Read an entrypoint's indexed height and block hash from one State publication.
    ///
    /// An unindexed entrypoint returns `None`. An indexed height missing from the
    /// journal returns `Some((height, None))` so callers can reject inconsistent history.
    /// Neither reader is retained across the other lookup or subsequent authentication.
    #[track_caller]
    pub fn committed_entrypoint_binding(
        &self,
        hash: &HashOf<TransactionEntrypoint>,
    ) -> Option<(NonZeroUsize, Option<HashOf<BlockHeader>>)> {
        loop {
            let before = self.state_view_generation();
            if before.is_multiple_of(2) {
                let binding = self.committed_entrypoint_height(hash).map(|height| {
                    let block_hash = self.block_hashes.view().get(height.get() - 1).copied();
                    (height, block_hash)
                });
                // Even a miss must come from a completed publication.
                if is_stable_state_view_generation(before, self.state_view_generation()) {
                    return binding;
                }
            }
            std::thread::yield_now();
        }
    }
    /// Try to observe an uncommitted carrier for a Queue status read.
    ///
    /// Use the same journal and replay-index readers as a State view. A busy
    /// writer, inconsistent cut or indexed input needs the ordinary lookup.
    /// Release both physical readers before notifications or Queue acquisition.
    /// A miss is usable only after rechecking this exact State generation under
    /// the Queue fence. It authorizes neither admission nor signing.
    pub(crate) fn try_uncommitted_entrypoint_generation(
        &self,
        hash: &HashOf<TransactionEntrypoint>,
    ) -> Option<u64> {
        let generation = self.state_view_generation();
        if !generation.is_multiple_of(2) {
            return None;
        }
        let mut hashes = self.block_hashes.reader_release_batch();
        let mut membership = self.transactions.reader_release_batch();
        let _journal = self.block_hashes.try_view_retaining(&mut hashes).ok()?;
        let entries = self.transactions.try_view_retaining(&mut membership).ok()?;
        (entries.excludes_current_entrypoint(hash)
            && is_stable_state_view_generation(generation, self.state_view_generation()))
        .then_some(generation)
    }
    /// Resolve a one-based committed height from the in-memory hash journal.
    ///
    /// The lookup scans the retained journal without cloning it. Callers should
    /// prefer [`Self::block_height_by_hash`] when Kura's durable index is
    /// available and use this only for hash-only recovery projections.
    #[track_caller]
    pub fn committed_block_height_for_hash(
        &self,
        hash: HashOf<BlockHeader>,
    ) -> Option<NonZeroUsize> {
        self.block_hashes
            .view()
            .iter()
            .position(|candidate| *candidate == hash)
            .and_then(|index| NonZeroUsize::new(index.saturating_add(1)))
    }
}
