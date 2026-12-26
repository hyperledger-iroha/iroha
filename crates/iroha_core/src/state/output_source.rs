//! Borrowed original signed global inputs for the sole economic output producer.

use iroha_crypto::{Hash, HashOf, MerkleTree};
use iroha_data_model::{
    block::{BlockHeader, OutputProposal, SignedBlock, execution_output::ExecutionInputs},
    transaction::signed::TransactionEntrypoint,
};

/// Production keeps an exclusive borrow until attachment. Isolated phase tests
/// can deliberately replace the source and must validate that borrow afresh.
#[derive(Clone, Copy)]
pub(super) enum ProposalRef<'a> {
    Exclusive(&'a OutputProposal<'a>),
    #[cfg(test)]
    Detached(&'a SignedBlock),
}

impl<'a> ProposalRef<'a> {
    pub(super) fn header(self) -> BlockHeader {
        match self {
            Self::Exclusive(proposal) => proposal.header(),
            #[cfg(test)]
            Self::Detached(block) => block.header(),
        }
    }

    pub(super) fn validate(self) -> Result<ExecutionSource<'a>, String> {
        match self {
            Self::Exclusive(proposal) => proposal.checked().map(ExecutionSource),
            #[cfg(test)]
            Self::Detached(block) => ExecutionSource::checked(block),
        }
    }
}

/// Only the immutable proposal borrow whose complete commitments were checked.
pub(super) struct ExecutionSource<'source>(&'source SignedBlock);

impl<'source> ExecutionSource<'source> {
    #[cfg(test)]
    pub(super) fn checked(block: &'source SignedBlock) -> Result<Self, String> {
        block.validate_proposal_commitments()?;
        Ok(Self(block))
    }

    pub(super) fn block(&self) -> &'source SignedBlock {
        self.0
    }

    /// Read at the original comparison or retention point. A caller can enter a
    /// meter even after validation, so each metered read repeats the traversal.
    pub(super) fn input_root(&self) -> Option<Hash> {
        if norito::core::decode_limits_active() || norito::core::encode_work_accounting_active() {
            return MerkleTree::root_from_typed_leaves(self.0.network_input_hashes())
                .map(Hash::from);
        }
        // The constructor matched this header root to these exact network inputs.
        self.header().merkle_root().map(Hash::from)
    }

    pub(super) fn header(&self) -> BlockHeader {
        self.0.header()
    }

    pub(super) fn hash(&self) -> HashOf<BlockHeader> {
        self.header().hash()
    }

    pub(super) fn network_entrypoint_count(&self) -> usize {
        self.0.network_entrypoint_count()
    }

    pub(super) fn network_entrypoint_at(
        &self,
        index: usize,
    ) -> Option<&'source TransactionEntrypoint> {
        self.0.network_entrypoint_at(index)
    }

    pub(super) fn network_entrypoints(
        &self,
    ) -> impl Iterator<Item = &'source TransactionEntrypoint> + '_ {
        (0..self.network_entrypoint_count()).map(|index| {
            self.network_entrypoint_at(index)
                .expect("immutable source count and indexed projection agree")
        })
    }
}

impl ExecutionInputs for ExecutionSource<'_> {
    fn input_count(&self) -> usize {
        self.network_entrypoint_count()
    }

    fn input_at(&self, index: usize) -> Option<&TransactionEntrypoint> {
        self.network_entrypoint_at(index)
    }
}
