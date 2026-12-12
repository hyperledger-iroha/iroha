//! Preserve a measured execution graph across the move that attaches its commit certificate.

use super::PublicationPhase;
use crate::{
    block::{CommittedBlock, ValidBlock},
    state::{CapturedExecWitness, StateBlock},
    sumeragi::block_store::can_reuse_publication_wire,
};
use iroha_allocation::ChargedBuffer;
use iroha_crypto::Hash;
use iroha_data_model::{
    block::{CommitCertificate, ReservedSharedSignedBlock, SharedSignedBlock},
    events::EventBox,
};

/// Own the checked graph until its sole, certificate-only transformation.
pub(super) struct WitnessedBlock {
    valid: ValidBlock,
    identity: (u64, Hash),
}

impl WitnessedBlock {
    /// Retain the ordered signed input identities before the irreversible certification move.
    pub(super) fn publication_hashes(
        &self,
        budget: &iroha_allocation::AllocationBudget,
    ) -> Result<super::PublicationHashes, iroha_allocation::ChargedBufferError> {
        let inputs = self.valid.as_ref().network_input_hashes();
        let mut hashes = ChargedBuffer::new(inputs.len(), budget)?;
        for hash in inputs {
            hashes
                .try_push(hash)
                .expect("exact sealed network input count");
        }
        Ok(hashes)
    }

    /// Leave the original phase intact on refusal. An exclusive phase borrow binds
    /// the measurement to the very graph moved out after verification.
    pub(super) fn verify(
        phase: &mut PublicationPhase,
        overlay: &StateBlock<'_>,
        witness: &CapturedExecWitness,
    ) -> Result<(Self, ChargedBuffer<u8>), String> {
        let PublicationPhase::Executed { valid, .. } = phase else {
            unreachable!("original executed phase")
        };
        let identity = overlay.verify_captured_execution_witness(valid.as_ref(), witness)?;
        let PublicationPhase::Executed { valid, preimage } =
            std::mem::replace(phase, PublicationPhase::Consuming)
        else {
            unreachable!("same exclusively borrowed execution")
        };
        Ok((Self { valid, identity }, preimage))
    }

    /// Attach the certificate (excluded from the measured frame) and bind the
    /// measurement to the resulting immutable allocation before sharing it.
    pub(super) fn certify(
        self,
        certificate: CommitCertificate,
        shell: ReservedSharedSignedBlock,
        events: &mut Vec<EventBox>,
    ) -> (CommittedBlock, PreparedWireIdentity) {
        let committed = self
            .valid
            .with_commit_certificate(certificate)
            .commit_unchecked(shell)
            .unpack(|event| events.push(event.into()));
        let prepared = PreparedWireIdentity {
            block: committed.shared().clone(),
            identity: self.identity,
        };
        (committed, prepared)
    }
}

/// A pre-append measurement, bound to the original certified allocation.
/// Its only constructor above consumes the exact witness-checked execution.
#[derive(Clone, Debug)]
pub(in crate::sumeragi) struct PreparedWireIdentity {
    block: SharedSignedBlock,
    identity: (u64, Hash),
}

impl PreparedWireIdentity {
    pub(in crate::sumeragi) fn for_block(&self, block: &SharedSignedBlock) -> Option<(u64, Hash)> {
        can_reuse_publication_wire(
            &self.block,
            block,
            self.identity.0,
            norito::core::max_archive_len(),
        )
        .then_some(self.identity)
    }
}
