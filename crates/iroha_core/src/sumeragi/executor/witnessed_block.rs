//! Preserve a measured execution graph across the move that attaches its commit certificate.

use std::panic::{AssertUnwindSafe, catch_unwind};

use super::{PublicationPhase, Worker};
use crate::{
    block::{CommittedBlock, ValidBlock},
    kura::retained_result::ResultHandle,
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
        &mut self,
        budget: &iroha_allocation::AllocationBudget,
    ) -> Result<super::PublicationHashes, iroha_allocation::ChargedBufferError> {
        let count = self.valid.as_ref().network_input_hashes().len();
        let mut hashes = match ChargedBuffer::new(count, budget) {
            Ok(hashes) => hashes,
            Err(error) => {
                drop(self.valid.take_sealed_result());
                return Err(error);
            }
        };
        for hash in self.valid.as_ref().network_input_hashes() {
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
        // Certificate allocation can retry later in a different codec scope.
        // A remeasurement here must never acquire the old result on retry.
        let measured = valid.measured_execution_wire().is_some();
        let identity = overlay.verify_valid_execution_witness(valid, witness);
        if !measured || identity.is_err() {
            drop(valid.take_sealed_result());
        }
        let identity = identity?;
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
        mut self,
        certificate: CommitCertificate,
        shell: ReservedSharedSignedBlock,
        events: &mut Vec<EventBox>,
    ) -> (CommittedBlock, PreparedWireIdentity) {
        // A remeasurement can bind the certificate-free bytes to the State
        // seal without retaining the original validated input graph. Only
        // ValidBlock's mutation-invalidated attachment proves that stronger fact.
        let original_inputs = self
            .valid
            .measured_execution_wire()
            .is_some_and(|(_, identity)| identity == self.identity);
        // No candidate block or detached identity can enter here. Move the
        // attachment out of this very ValidBlock, then freeze that graph.
        let result = self.valid.take_sealed_result().filter(|_| original_inputs);
        let committed = self
            .valid
            .with_commit_certificate(certificate)
            .commit_unchecked(shell)
            .unpack(|event| events.push(event.into()));
        let prepared = PreparedWireIdentity {
            block: committed.shared().clone(),
            identity: self.identity,
            original_inputs,
            result,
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
    /// The valid block still owned the original checked attachment at certification.
    original_inputs: bool,
    /// Shared, single-use custody of precisely this execution's original result.
    result: Option<ResultHandle>,
}

impl PreparedWireIdentity {
    /// Custody stays with the immutable allocation from the certificate-only move.
    pub(in crate::sumeragi) fn result_for(
        &self,
        block: &SharedSignedBlock,
    ) -> Option<&ResultHandle> {
        SharedSignedBlock::ptr_eq(&self.block, block).then_some(self.result.as_ref()?)
    }

    /// Report the stronger input proof only alongside the exact allocation
    /// measurement. A reloaded or metered graph cannot borrow either.
    pub(in crate::sumeragi) fn for_append(
        &self,
        block: &SharedSignedBlock,
    ) -> Option<((u64, Hash), bool)> {
        self.for_block(block)
            .map(|identity| (identity, self.original_inputs))
    }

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

#[cfg(test)]
thread_local! {
    /// Panic once in the next release of the optional result scratch.
    pub(super) static PANIC_ON_RELEASE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

impl Worker<'_> {
    /// Forget only optional result scratch. Certified owners, deferred
    /// resources, execution measurements and publication state stay intact.
    /// Releasing it can wake other owners of the pool. A panic there latches
    /// recovery like one in preparation, and never leaves this call.
    pub(super) fn retire_append_result(&mut self) {
        if catch_unwind(AssertUnwindSafe(|| self.release_append_result())).is_err() {
            self.recovery.get_or_insert_with(|| {
                "retained result release panicked; recovery required".to_owned()
            });
        }
    }

    fn release_append_result(&mut self) {
        // An early body borrows the same scratch. This also ends its helper with the worker.
        self.state.kura().settle_early_body();
        #[cfg(test)]
        assert!(!PANIC_ON_RELEASE.replace(false), "injected release panic");
        if let Some(finishing) = &mut self.finishing {
            drop(finishing.valid.take_sealed_result());
        }
        let Some(live) = &mut self.live else {
            return;
        };
        match &mut live.phase {
            PublicationPhase::Executed { valid, .. } => drop(valid.take_sealed_result()),
            PublicationPhase::EncodingCertificate { valid, .. }
            | PublicationPhase::Certifying { valid, .. } => drop(valid.valid.take_sealed_result()),
            PublicationPhase::Prepared { prepared_wire, .. }
            | PublicationPhase::Published { prepared_wire, .. } => {
                // Staging can outlive the worker, so empty the shared slot.
                if let Some(result) = prepared_wire.result.take() {
                    drop(result.take());
                }
            }
            PublicationPhase::Consuming => {}
        }
    }
}
