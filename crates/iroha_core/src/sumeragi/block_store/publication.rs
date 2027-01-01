//! Exact source-bound publication without copying the executed proposal or complete payload.
use super::*;
use crate::execution_attempt::ExecutionAttemptError as Attempt;
use committed_read::certified_source;
use iroha_data_model::{
    block::output_budget::{SealedProposal, SealedResult, StagedResult, WriterImage},
    sumeragi_finality::ComparedProposal,
};
use iroha_sumeragi::availability::PayloadBytes;

/// Created here only after execution validation and the exact proposal comparison.
/// The private borrow cannot outlive this synchronous append, including on retry.
pub(in crate::sumeragi) struct CheckedStructure<'block> {
    /// Comparison of every byte of the original signed proposal.
    proposal: Option<&'block ComparedProposal<'block>>,
    /// Only this module may join the sealed bytes to the original allocation.
    sealed: Option<(&'block SharedSignedBlock, &'block SealedProposal<'block>)>,
    /// One withdrawal moves through validation to the writer, never the index.
    result: Option<WithdrawnResult<'block, WriterImage>>,
    /// The independent result check completed in this same codec scope.
    validation: super::execution::AppendValidation,
}

#[cfg(test)]
impl<'block> CheckedStructure<'block> {
    /// Observe the witness after a rejected handoff without inspecting a shared slot.
    pub(super) fn consumed_for_test(&self) -> bool {
        self.result.is_none()
    }

    /// Pair a real proposal comparison with an explicit validation result
    /// to attack the private allocation check independently in unit tests.
    pub(super) fn for_test(
        proposal: &'block ComparedProposal<'block>,
        result: Option<WithdrawnResult<'block, WriterImage>>,
        validation: super::execution::AppendValidation,
    ) -> Self {
        Self {
            proposal: Some(proposal),
            sealed: None,
            result,
            validation,
        }
    }
}

/// A single append owns the original image from selection until encoding
/// or refusal. The certified allocation stays borrowed for the entire call.
pub(super) struct WithdrawnResult<'block, I = StagedResult> {
    /// Exact graph reached through the certificate-only move.
    block: &'block SharedSignedBlock,
    /// Never cloned or returned to the shared slot.
    image: I,
}

impl<'block> WithdrawnResult<'block> {
    /// Only the prepared allocation can remove the image. A contender
    /// follows the ordinary comparison and cannot retry this withdrawal.
    pub(super) fn take(
        prepared: &PreparedWireIdentity,
        block: &'block SharedSignedBlock,
    ) -> Option<Self> {
        let image = prepared.result_for(block)?.take()?;
        Some(Self { block, image })
    }

    /// Only the pin-free type can enter the storage witness. The caller
    /// retains the original owner even if a different body compared equal.
    pub(super) fn into_writer(
        self,
    ) -> Option<(WithdrawnResult<'block, WriterImage>, Option<PayloadBytes>)> {
        let (image, pin) = SealedResult::into_writer(self.image)?;
        Some((
            WithdrawnResult {
                block: self.block,
                image,
            },
            pin,
        ))
    }

    /// Extract only the compared payload borrow, after all certificate checks.
    pub(super) fn checked_source<'a>(
        &self,
        prepared: &PreparedWireIdentity,
        block: &SharedSignedBlock,
        validation: &super::execution::AppendValidation,
        wire: &'a [u8],
    ) -> Option<SealedProposal<'a>> {
        if !self.covers(prepared, block, validation) {
            return None;
        }
        #[cfg(test)]
        {
            crate::kura::tests::APPEND_PIN_FITS.set(self.image.proposal_pin_fits_for_test());
            super::tests::during_result_inspection();
        }
        self.image.matched_proposal(wire)
    }
}

impl<I: std::ops::Deref<Target = SealedResult>> WithdrawnResult<'_, I> {
    /// Require the very same allocation and both original validation passes.
    fn covers(
        &self,
        prepared: &PreparedWireIdentity,
        block: &SharedSignedBlock,
        validation: &super::execution::AppendValidation,
    ) -> bool {
        SharedSignedBlock::ptr_eq(self.block, block)
            && validation.original
            && prepared.for_append(block) == Some((validation.identity, true))
            && self.image.identity() == validation.identity
    }
}

impl<'block> PreparedIndexWitness<'block> {
    /// Bind the private comparison to both the staged and certified graph,
    /// including at the post-I/O index insertion. A preparation by itself
    /// cannot substitute a different proposal.
    pub(crate) fn sealed_proposal(
        &self,
        block: &SignedBlock,
    ) -> Option<&'block SealedProposal<'block>> {
        let checked = self.checked.as_ref()?;
        let (original, sealed) = checked.sealed?;
        (SharedSignedBlock::ptr_eq(original, self.block)
            && std::ptr::eq(self.block.as_ref(), block)
            && checked.validation.original
            && self.prepared.for_append(self.block) == Some((checked.validation.identity, true))
            && sealed.current())
        .then_some(sealed)
    }

    /// Both proof forms require a live codec scope and the same graph.
    fn compared(&self, block: &SignedBlock) -> bool {
        self.sealed_proposal(block).is_some()
            || self
                .checked
                .as_ref()
                .and_then(|c| c.proposal)
                .is_some_and(|p| p.covers_stored_wire(block))
    }

    /// Move only this append's result to Kura. A failed recheck retires the
    /// image here, before any storage guard or index operation.
    pub(crate) fn take_result(&mut self, block: &SharedSignedBlock) -> Option<WriterImage> {
        let checked = self.checked.as_mut()?;
        let result = checked.result.take()?;
        (SharedSignedBlock::ptr_eq(self.block, block)
            && result.covers(self.prepared, block, &checked.validation)
            && result.image.current()
            && self.compared(block))
        .then_some(result.image)
    }

    /// Whether the append validator accepted the certificate of this exact allocation.
    ///
    /// It creates `checked` only after it compared every certificate part with the
    /// decision, the result with its preimage and the proposal with the signed payload.
    pub(crate) fn certifies(&self, block: &SharedSignedBlock) -> bool {
        self.checked.is_some() && SharedSignedBlock::ptr_eq(self.block, block)
    }

    /// Check the staged, prepared and freshly validated allocations independently.
    /// The comparison additionally requires an unchanged instruction registry,
    /// archive limit and codec root, no lane suffix and closed transfer successes.
    pub(crate) fn covers_structure(&self, indexed: &SignedBlock) -> bool {
        std::ptr::eq(self.block.as_ref(), indexed)
            && self.prepared.for_block(self.block).is_some()
            && self.compared(indexed)
    }
}

/// Until the original selection point, a refusal retires whatever is staged
/// for this exact decision at exit. Never hold the slot across validation.
struct RetireOnRefusal<'a>(Option<(&'a Staging, &'a Hash32)>);

impl Drop for RetireOnRefusal<'_> {
    fn drop(&mut self) {
        if let Some((staging, hash)) = self.0
            && let Some((staged, Some(prepared))) = staging.get_for_append(hash)
        {
            drop(WithdrawnResult::take(&prepared, &staged.executed));
        }
    }
}

impl KuraBlockStore {
    /// Select only after the historical, committed-retry and height checks.
    pub(super) fn write(&self, body: &AvailableBody, qc: &Qc) -> Result<(), Attempt<io::Error>> {
        // An early body borrows the staged result while it is written.
        self.kura.settle_early_body();
        let mut retire = RetireOnRefusal(Some((&self.staging, &qc.block_hash)));
        if !body.admitted_to(&self.execution_budget) {
            return Err(invalid("publication uses another allocation pool").into());
        }
        let height = body.header().height;
        let source = certified_source(&*self.schedule, &*self.hasher, height, body.header(), qc)?;
        if body.source() != &source {
            return Err(invalid("body custody uses another historical authority").into());
        }
        let tip = self.height();
        if height <= tip {
            let (stored, original_qc) = self
                .committed_body(height)?
                .ok_or_else(|| invalid("committed retry has no original frame"))?;
            if stored != *body || original_qc != *qc {
                return Err(invalid("another committed decision is already stored").into());
            }
            return Ok(());
        }
        if tip.checked_add(1) != Some(height) {
            return Err(invalid("publication would leave a committed height gap").into());
        }
        let (staged, prepared) = self
            .staging
            .get_for_append(&qc.block_hash)
            .ok_or_else(|| invalid("no original executed frame staged for commit"))?;
        retire.0 = None;
        let executed = &staged.executed;
        let result = prepared
            .as_ref()
            .and_then(|p| WithdrawnResult::take(p, executed));
        if !executed.belongs_to(&self.execution_budget) {
            return Err(invalid("staged block control uses another allocation pool").into());
        }
        if executed.header().height().get() != height || !executed.has_results() {
            return Err(invalid("staged frame has another height or no execution result").into());
        }
        let certificate = executed
            .commit_certificate()
            .ok_or_else(|| invalid("staged frame has no commit certificate"))?;
        if !certificate.admitted_to(&self.execution_budget) {
            return Err(invalid("staged certificate uses another allocation pool").into());
        }
        norito::verify_exact_canonical_frame(body.header(), certificate.consensus_header())
            .map_err(codec)?;
        norito::verify_exact_canonical_frame(qc, certificate.commit_qc()).map_err(codec)?;
        norito::verify_exact_canonical_frame(body.availability(), certificate.availability())
            .map_err(codec)?;
        if result_of_preimage(certificate.result_preimage()) != Some(qc.result) {
            return Err(invalid("staged result preimage differs from the certified result").into());
        }
        let same_scope = ComparedProposal::validation_scope();
        let validation =
            super::execution::validate_for_append(executed, self.root_scope, prepared.as_ref())?;
        let wire = body.payload().as_slice();
        let sealed = result
            .as_ref()
            .and_then(|result| {
                result.checked_source(prepared.as_ref()?, executed, &validation, wire)
            })
            .filter(|_| same_scope());
        // Keep this pin in the caller through every Kura return and unwind.
        // The comparison itself borrows the exact body slice for the call.
        let (result, payload_pin) = match result.and_then(WithdrawnResult::into_writer) {
            Some((image, pin)) => (Some(image), pin),
            None => (None, None),
        };
        let sealed = sealed.filter(|_| payload_pin.is_some());
        let proposal = if sealed.is_some() {
            None
        } else {
            Some(matches_payload(executed, wire)?.ok_or_else(|| {
                invalid("staged proposal differs from the original signed payload")
            })?)
        };
        let identity = validation.identity;
        let witness = prepared.as_ref().map(|prepared| PreparedIndexWitness {
            block: executed,
            prepared,
            checked: (sealed.is_some() || same_scope()).then_some(CheckedStructure {
                proposal: proposal.as_ref(),
                sealed: sealed.as_ref().map(|source| (executed, source)),
                result,
                validation,
            }),
            proposal: proposal.as_ref(),
        });
        self.kura
            .store_block_with_index_witness(executed.clone(), witness)
            .map_err(io::Error::other)?;
        drop(payload_pin);
        self.staging.record_append(&staged, identity);
        Ok(())
    }
}
fn codec(error: norito::Error) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error)
}
pub(super) fn matches_payload<'a>(
    block: &'a SignedBlock,
    payload: &'a [u8],
) -> io::Result<Option<ComparedProposal<'a>>> {
    #[cfg(test)]
    crate::kura::tests::APPEND_PROPOSAL_COMPARISONS
        .set(crate::kura::tests::APPEND_PROPOSAL_COMPARISONS.get() + 1);
    ComparedProposal::compare(block, payload).map_err(codec)
}
