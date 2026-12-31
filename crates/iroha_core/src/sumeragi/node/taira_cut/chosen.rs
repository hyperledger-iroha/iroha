//! The executor of the cut: only the transactions of the signed choices may become blocks.
//!
//! The four seats agree on one transaction for A+1 and one for A+2. The vote rules know nothing
//! of that choice, and the ordinary executor accepts every valid block. A seat signs a first
//! Prepare only for a block that its executor calls valid. So this executor calls every other
//! block invalid, and with it every block above A+2.
//!
//! It judges the exact bytes of the proposal before anything runs. A seat that cannot decode a
//! block for want of a local resource reports an error: it has no verdict, so it must not reject
//! the block.
//!
//! New choices can replace earlier ones, and then a block of the earlier ones can still come
//! back. If it has a certificate, the protocol allows no other block at this height, so the seats
//! must finish it. Honest seats voted for it, under choices that all four signed. Without a
//! certificate this seat does not vote for it. The answer is then a local failure, because the
//! vote rules ask again after one and ask with the certificate as soon as it is there. An
//! invalid block they never ask about again.
//!
//! This does not stop a Commit: the vote rules sign it for every block that already has a
//! Prepare certificate. Three seats without this check could make one for a block that no
//! choices name. This seat then stops before it stores or applies the block. It also assembles
//! no block above A+2, and proposes a new block only with the transaction of the present
//! choices. Everything else goes to the ordinary executor unchanged.
//!
//! What the proposer of A+1 and A+2 still decides: the block time, the view and which valid
//! certificate of the parent the block carries. A beacon pulse and the staking effects are not
//! its choice, and the ordinary execution checks them on every seat.

use super::*;
use crate::sumeragi::{
    driver::traits::{Executor, PublicationError},
    payload::{self, PayloadError},
};
use iroha_data_model::transaction::TransactionEntrypoint;
use iroha_sumeragi::{
    api::{ApplicationControlContext, ControlWitnessContext, ExecOutcome},
    availability::AvailableBody,
    message::ApplicationControl,
    proposal_admission::{BuiltPayload, ProposalAdmission},
    types::{AppliedConfig, ControlWitness},
};
use sha2::{Digest as _, Sha256};

#[cfg(test)]
mod tests;

/// Which choices name exactly the block in question.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Named {
    /// The present ones.
    Present,
    /// Only an earlier link of the chain of choices.
    Earlier,
    /// None. That includes a block with more than its one transaction.
    Never,
}

/// The proposal in `payload`, or `None` for bytes that are no proposal.
///
/// # Errors
/// The bytes could not be read here and now. That says nothing about them.
fn read_proposal(payload: &[u8]) -> Result<Option<SignedBlock>, PublicationError> {
    match payload::decode(payload) {
        Ok(proposal) => Ok(Some(proposal)),
        Err(PayloadError::DecodeResource(original)) => {
            Err(PublicationError::Deferred(original.into()))
        }
        // The ordinary executor gives the same verdict for bytes that are no proposal.
        Err(PayloadError::NotCanonical(_) | PayloadError::EmptyBlock) => Ok(None),
        Err(error) => Err(PublicationError::Retryable(error.to_string())),
    }
}

/// Delegates to `inner`, but gives a verdict of its own on every block that was not chosen.
pub(super) struct ChosenBlocks<E> {
    inner: E,
    // The queue from which `inner` builds a block.
    queue: Arc<Queue>,
    // Height of A.
    archived: u64,
    // SHA-256 of the V1 wire of the only transaction of A+1 and of A+2.
    chosen: [[u8; 32]; 2],
    // The same for every earlier link of the chain of choices.
    earlier: Vec<[[u8; 32]; 2]>,
}

impl<E> ChosenBlocks<E> {
    /// Guard `inner`, which builds from `queue`, for the two blocks above `archived`.
    pub(super) fn new(
        inner: E,
        queue: Arc<Queue>,
        archived: u64,
        chosen: [[u8; 32]; 2],
        earlier: Vec<[[u8; 32]; 2]>,
    ) -> Self {
        Self {
            inner,
            queue,
            archived,
            chosen,
            earlier,
        }
    }

    /// 0 for A+1 and 1 for A+2. No choices name a block at another height.
    fn position(&self, height: u64) -> Option<usize> {
        let above = height.checked_sub(self.archived)?;
        let position = usize::try_from(above.checked_sub(1)?).ok()?;
        (position < self.chosen.len()).then_some(position)
    }

    /// Which choices name `transaction` at `position`.
    fn names(
        &self,
        position: usize,
        transaction: &TransactionEntrypoint,
    ) -> Result<Named, PublicationError> {
        let TransactionEntrypoint::External(transaction) = transaction else {
            return Ok(Named::Never);
        };
        let wire = transaction
            .encode_wire_v1()
            .map_err(|error| PublicationError::Retryable(error.to_string()))?;
        let digest = <[u8; 32]>::from(Sha256::digest(&wire));
        Ok(if self.chosen[position] == digest {
            Named::Present
        } else if self.earlier.iter().any(|link| link[position] == digest) {
            Named::Earlier
        } else {
            Named::Never
        })
    }

    /// Which choices name `proposal` at `position`: it carries exactly their transaction, no
    /// lane block and no data-availability record. A proposer takes such records from a queue of
    /// its own.
    fn judge(&self, position: usize, proposal: &SignedBlock) -> Result<Named, PublicationError> {
        if proposal.lane_merge().is_some()
            || proposal.da_commitments().is_some()
            || proposal.da_pin_intents().is_some()
        {
            return Ok(Named::Never);
        }
        match proposal.external_entrypoints_slice() {
            [transaction] => self.names(position, transaction),
            _ => Ok(Named::Never),
        }
    }

    /// Which choices name `block`.
    ///
    /// # Errors
    /// The block could not be judged here and now. That says nothing about the block.
    fn named(&self, block: &AvailableBody) -> Result<Named, PublicationError> {
        let Some(position) = self.position(block.header().height) else {
            return Ok(Named::Never);
        };
        match read_proposal(block.payload().as_slice())? {
            Some(proposal) => self.judge(position, &proposal),
            None => Ok(Named::Never),
        }
    }

    /// Take the transactions of `proposal` out of the queue, except the one that the present
    /// choices name at `position`. Returns how many left.
    fn retire(&self, position: usize, proposal: &SignedBlock) -> Result<usize, PublicationError> {
        let mut others = Vec::new();
        for transaction in proposal.external_entrypoints_slice() {
            if self.names(position, transaction)? != Named::Present {
                others.push(transaction.hash());
            }
        }
        Ok(self.queue.remove_committed_hashes(others, None))
    }
}

impl<E: Executor> Executor for ChosenBlocks<E> {
    fn execute(
        &mut self,
        block: &AvailableBody,
        block_hash: &Hash32,
        certified: bool,
    ) -> Result<Option<ExecOutcome>, PublicationError> {
        let height = block.header().height;
        match self.named(block)? {
            Named::Present => {}
            Named::Earlier if certified => {}
            Named::Earlier => {
                let reason = format!(
                    "block {height} carries the transaction of earlier choices and has no \
                     certificate: no vote"
                );
                iroha_logger::warn!(%reason, "the Taira cut gives no verdict on a block yet");
                return Ok(Some(ExecOutcome::Failed(reason)));
            }
            Named::Never => {
                iroha_logger::error!(
                    height,
                    "the block is not exactly the one chosen for the Taira cut: no vote"
                );
                return Ok(Some(ExecOutcome::Invalid));
            }
        }
        self.inner.execute(block, block_hash, certified)
    }

    fn discard(&mut self, height: u64, keep: &[Hash32]) {
        self.inner.discard(height, keep);
    }

    fn prepare(
        &mut self,
        block: &AvailableBody,
        commit_qc: &Qc,
    ) -> Result<Option<Hash32>, PublicationError> {
        // The driver asks this first for a certified block, before it stores or applies it. With
        // that certificate a block of earlier choices is as good as one of the present ones.
        if self.named(block)? == Named::Never {
            return Err(PublicationError::RecoveryRequired(format!(
                "height {} has a certificate for a block that was not chosen for the Taira cut",
                block.header().height
            )));
        }
        self.inner.prepare(block, commit_qc)
    }

    fn commit(
        &mut self,
        block: &AvailableBody,
        commit_qc: &Qc,
    ) -> Result<AppliedConfig, PublicationError> {
        self.inner.commit(block, commit_qc)
    }

    fn build_control_witness(
        &mut self,
        context: &ControlWitnessContext,
    ) -> Result<ControlWitness, PublicationError> {
        self.inner.build_control_witness(context)
    }

    fn drive_control(
        &mut self,
        context: &ApplicationControlContext,
    ) -> Result<Option<ApplicationControl>, PublicationError> {
        self.inner.drive_control(context)
    }

    fn receive_application_control(
        &mut self,
        from: &PublicKey,
        message: &ApplicationControl,
    ) -> Result<(), PublicationError> {
        self.inner.receive_application_control(from, message)
    }

    fn build(
        &mut self,
        height: u64,
        view: u64,
        max_bytes: u32,
        exec_budget_ms: u32,
    ) -> Result<Option<BuiltPayload>, PublicationError> {
        let Some(position) = self.position(height) else {
            return Ok(None);
        };
        // The queue still holds the first transaction of the present choices if A+1 became final
        // with the one of earlier choices. The ordinary executor would put it into A+2, on every
        // seat and in every view. So it leaves the queue here, and the build runs again at once.
        while let Some(built) = self.inner.build(height, view, max_bytes, exec_budget_ms)? {
            let Some(proposal) = read_proposal(built.payload.as_slice())? else {
                break;
            };
            if self.judge(position, &proposal)? == Named::Present {
                return Ok(Some(built));
            }
            let retired = self.retire(position, &proposal)?;
            iroha_logger::warn!(
                height,
                retired,
                "this seat built another block than the present choices name: not proposed"
            );
            if retired == 0 {
                break;
            }
        }
        Ok(None)
    }

    fn recover_proposal_admission(
        &mut self,
        body: &AvailableBody,
    ) -> Result<ProposalAdmission, PublicationError> {
        self.inner.recover_proposal_admission(body)
    }

    fn reject(&mut self, height: u64, view: u64, block_hash: &Hash32) {
        self.inner.reject(height, view, block_hash);
    }

    fn time_to_next_block(&mut self) -> Option<std::time::Duration> {
        self.inner.time_to_next_block()
    }
}
