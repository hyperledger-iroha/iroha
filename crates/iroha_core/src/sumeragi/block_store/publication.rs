//! Exact source-bound publication without copying the executed proposal or complete payload.
use super::*;
use crate::execution_attempt::ExecutionAttemptError as Attempt;
use committed_read::certified_source;
use iroha_data_model::sumeragi_finality::ComparedProposal;

/// Created here only after execution validation and the exact proposal comparison.
/// The private borrow cannot outlive this synchronous append, including on retry.
pub(in crate::sumeragi) struct CheckedStructure<'block>(&'block ComparedProposal<'block>);

impl PreparedIndexWitness<'_> {
    /// Check the staged, prepared and freshly validated allocations independently.
    /// The comparison additionally requires an unchanged instruction registry,
    /// archive limit and codec root, no lane suffix and closed transfer successes.
    pub(crate) fn covers_structure(&self, indexed: &SignedBlock) -> bool {
        std::ptr::eq(self.block.as_ref(), indexed)
            && self.prepared.for_block(self.block).is_some()
            && self
                .checked
                .as_ref()
                .is_some_and(|checked| checked.0.covers_stored_wire(indexed))
    }
}

impl KuraBlockStore {
    pub(super) fn write(&self, body: &AvailableBody, qc: &Qc) -> Result<(), Attempt<io::Error>> {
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
        let executed = &staged.executed;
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
        let identity =
            super::execution::validate_for_append(executed, self.root_scope, prepared.as_ref())?;
        let Some(proposal) = matches_payload(executed, body.payload().as_slice())? else {
            return Err(invalid("staged proposal differs from the original signed payload").into());
        };
        let witness = prepared.as_ref().map(|prepared| PreparedIndexWitness {
            block: executed,
            prepared,
            checked: same_scope().then_some(CheckedStructure(&proposal)),
            proposal: Some(&proposal),
        });
        self.kura
            .store_block_with_index_witness(executed.clone(), witness)
            .map_err(io::Error::other)?;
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
    ComparedProposal::compare(block, payload).map_err(codec)
}
