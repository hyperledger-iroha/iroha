//! Consuming common output attachment, preserving State ownership on every exit.
//! Sealed actual outputs join the original witness and durable finality before
//! one deterministic metadata tail can authorize their exact journal publication.
//!
//! Generic mutable projection and child acquisition end at Sealed. Witness cache
//! bookkeeping and input extraction use their existing private owners. After exact
//! durable authorization, the private finalizer exclusively borrows State through
//! Finalizing and returns only Finalized or Poisoned; ordinary callers cannot retain
//! a writable tail. Refusing a late caller does not poison the intact original output.
//! TODO: retain the complete original pre-tail byte/change stream and join the
//! selected keyed engine to publication and authenticated recovery. This boundary
//! alone grants neither a complete State root nor committed local-policy validity.

use super::*;
use crate::queue::RoutingDecision;
use crate::state::output_publication::{
    ExternalEventSeal, FinalizedPublicationSurface, StagedEvents,
};
use crate::sumeragi::block_store::{AppendedWireIdentity, can_reuse_publication_wire};
use iroha_data_model::block::{OutputProposal, SharedSignedBlock};

#[cfg(test)]
thread_local! {
    pub(super) static MEASURED_ROWS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Independent checked traversal over exactly the retained output slice.
pub(super) fn retained_row_bytes(rows: &[ExecutionOutputV1]) -> Result<u64, String> {
    rows.iter().try_fold(0_u64, |total, row| {
        #[cfg(test)]
        MEASURED_ROWS.set(MEASURED_ROWS.get() + 1);
        let bytes = norito::canonical_frame_len(row).map_err(|error| error.to_string())?;
        total
            .checked_add(u64::try_from(bytes).map_err(|_| "row length exceeds u64")?)
            .ok_or_else(|| "retained row bytes overflow".to_owned())
    })
}

/// Overlap only the immutable recount with the owner's final inventory work.
/// The caller still selects the inventory error first. A worker refusal, a
/// checked sum overflow, or a nested codec replays the ordered traversal here.
pub(super) fn recount_during_inventory<T, E>(
    rows: &[ExecutionOutputV1],
    pool: Option<&rayon::ThreadPool>,
    finish: impl FnOnce() -> Result<T, E>,
) -> Result<(T, Result<u64, String>), E> {
    use iroha_data_model::account::address::{ChainDiscriminantGuard, chain_discriminant};
    use rayon::prelude::*;

    let eligible = || {
        norito::core::unmetered_encode_root() && norito::core::effective_decode_flags().is_none()
    };
    if rows.len() >= 256
        && eligible()
        && let Some(pool) = pool.filter(|pool| pool.current_num_threads() > 1)
        // Rejects and callbacks can embed instruction writers that consult a
        // replaceable registry. Only closed network successes may run early.
        && rows.iter().all(|output| matches!(output, ExecutionOutputV1::Network(row)
            if matches!(&*row.result, Ok(steps) if steps.is_empty())
                && row.result.batch_transfer_outcomes().is_empty()
                && row.result.contract_events().is_empty()
                && row.completions.is_empty()))
    {
        let chain = chain_discriminant();
        let mut total = None;
        let inventory = pool.in_place_scope(|scope| {
            scope.spawn(|_| {
                total = rows
                    .par_chunks(64)
                    .map(|chunk| {
                        if !eligible() {
                            return None;
                        }
                        let _guard = ChainDiscriminantGuard::enter(chain);
                        retained_row_bytes(chunk).ok()
                    })
                    .try_reduce(|| 0_u64, u64::checked_add);
            });
            finish()
        })?;
        if let Some(bytes) = total
            && eligible()
            && chain_discriminant() == chain
        {
            return Ok((inventory, Ok(bytes)));
        }
        return Ok((inventory, retained_row_bytes(rows)));
    }
    Ok((finish()?, retained_row_bytes(rows)))
}

/// Block validation supplies the actual fragment count before attachment.
/// Rows, sources, receipts, transcripts and applying policy remain State-owned.
pub struct ExecutionOutputSealMetadata {
    /// Exact fixed-width X produced by the same post-execution finalizer.
    pub(crate) sccp_finality_header: iroha_data_model::sumeragi_finality::SccpFinalityHeaderV1,
    /// Actual fragment count after the finalizer's deterministic State changes.
    pub(crate) committed_fragment_count: u64,
}

/// Keep source-specific validation errors intact across State's consuming seal.
#[derive(Debug)]
pub enum ExecutionOutputSealError<E> {
    /// Original local storage admission refused; the carrier is retryable.
    Storage(crate::state::StateStorageAdmissionError),
    /// Original replay-membership reservation or acquisition refused.
    Membership(crate::state::MembershipAdmissionError),
    /// The State owner, retained source or canonical attachment was inconsistent.
    Owner(String),
    /// Local execution did not complete; no output may be sealed or published.
    Deferred(crate::execution_attempt::ExecutionDeferred),
    /// Authenticated genesis produced a rejected output before schedule finalization.
    RejectedGenesis(crate::block::GenesisOutputRejection),
    /// The block finalizer rejected its actual deterministic effects.
    Finalizer(E),
}

impl<E> From<ExecutionAttemptError<String>> for ExecutionOutputSealError<E> {
    fn from(error: ExecutionAttemptError<String>) -> Self {
        match error {
            ExecutionAttemptError::Rejected(reason) => Self::Owner(reason),
            ExecutionAttemptError::Deferred(reason) => Self::Deferred(reason),
        }
    }
}

impl<E> From<ExecutionOutputAttemptError> for ExecutionOutputSealError<E> {
    fn from(error: ExecutionOutputAttemptError) -> Self {
        match error {
            ExecutionOutputAttemptError::Owner(reason) => Self::Owner(reason),
            ExecutionOutputAttemptError::Deferred(reason) => Self::Deferred(reason),
            ExecutionOutputAttemptError::Storage(reason) => Self::Storage(reason),
        }
    }
}

impl<E> From<String> for ExecutionOutputSealError<E> {
    fn from(error: String) -> Self {
        Self::Owner(error)
    }
}

impl<E> From<&str> for ExecutionOutputSealError<E> {
    fn from(error: &str) -> Self {
        Self::Owner(error.to_owned())
    }
}

struct SealOwner<'owner, 'state> {
    state: &'owner mut StateBlock<'state>,
    finished: bool,
}

impl Drop for SealOwner<'_, '_> {
    fn drop(&mut self) {
        if !self.finished {
            self.state
                .fields
                .as_mut()
                .expect("original execution output owner")
                .execution_output_plan = Some(ExecutionOutputPlanState::Poisoned);
        }
    }
}

/// The witness a publication check compares with the hash bound at sealing.
///
/// The captured owner supplies the hash it computed once from its own immutable original
/// (offered test bytes are hashed afresh there). Any other borrowed witness is hashed
/// afresh at the comparison, so its verdict and refusal stay where they were.
#[derive(Clone, Copy)]
enum PublicationWitness<'a> {
    /// The retained original owner.
    Captured(&'a crate::state::CapturedExecWitness),
    /// Any other witness value.
    Borrowed(&'a iroha_data_model::block::consensus::ExecWitness),
}

impl PublicationWitness<'_> {
    fn hash(self) -> HashOf<iroha_data_model::block::consensus::ExecWitness> {
        match self {
            Self::Captured(captured) => captured.hash(),
            Self::Borrowed(witness) => HashOf::new(witness),
        }
    }
}

#[cfg(test)]
std::thread_local! {
    /// Complete `validate_execution_outputs` runs inside `validated_output_seal_with`.
    pub(in crate::state) static COMPLETE_OUTPUT_VALIDATIONS: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
}

/// The certificate-free wire measurement and the immutable attachment that produced it.
struct MeasuredOutputAttachment<'block> {
    block: &'block SignedBlock,
    wire_bytes: u64,
    wire_hash: Hash,
}

impl<'block> MeasuredOutputAttachment<'block> {
    fn measure(block: &'block SignedBlock) -> Result<Self, String> {
        let (wire_bytes, wire_hash) = block
            .executed_block_wire_identity()
            .map_err(|error| error.to_string())?;
        Ok(Self {
            block,
            wire_bytes,
            wire_hash,
        })
    }

    fn from_valid(valid: &'block crate::block::ValidBlock) -> Option<Self> {
        let (block, (wire_bytes, wire_hash)) = valid.measured_execution_wire()?;
        Some(Self {
            block,
            wire_bytes,
            wire_hash,
        })
    }

    fn after_append(
        block: &'block SharedSignedBlock,
        appended: Option<AppendedWireIdentity<'_>>,
    ) -> Result<Self, String> {
        if let Some(appended) = appended {
            let (measured, (wire_bytes, wire_hash)) = appended.measurement();
            if can_reuse_publication_wire(
                measured,
                block,
                wire_bytes,
                norito::core::max_archive_len(),
            ) {
                return Ok(Self {
                    block,
                    wire_bytes,
                    wire_hash,
                });
            }
        }
        Self::measure(block)
    }

    fn verify_binding(&self, sealed: &SealedExecutionOutputs) -> Result<(), String> {
        if self.block.hash() != sealed.proposal
            || self.wire_bytes != sealed.wire_bytes
            || self.wire_hash != sealed.wire_hash
        {
            return Err("execution output attachment changed after its seal".into());
        }
        Ok(())
    }
}

/// The original finality header and the exact attachment checked against its seal.
/// The immutable borrow prevents substitution or mutation before the commitment is built.
pub(crate) struct VerifiedExecutionOutput<'block> {
    attachment: MeasuredOutputAttachment<'block>,
    header: iroha_data_model::sumeragi_finality::certified_result::SccpFinalityHeaderV1,
}

impl<'block> VerifiedExecutionOutput<'block> {
    pub(crate) fn block(&self) -> &'block SignedBlock {
        self.attachment.block
    }

    pub(crate) fn header(
        &self,
    ) -> iroha_data_model::sumeragi_finality::certified_result::SccpFinalityHeaderV1 {
        self.header
    }

    /// Only a certificate-free block has the same complete and executed wire images.
    /// Keep the original traversal whenever a caller accounts for codec work.
    pub(crate) fn reusable_wire_identity(&self) -> Option<(u64, Hash)> {
        (self.block().commit_certificate().is_none()
            && !norito::core::decode_limits_active()
            && !norito::core::encode_work_accounting_active())
        .then_some((self.attachment.wire_bytes, self.attachment.wire_hash))
    }
}

impl StateBlock<'_> {
    /// Reuse the original attachment only after rejoining this State's seal.
    pub(crate) fn verified_valid_execution_output<'block>(
        &self,
        valid: &'block crate::block::ValidBlock,
    ) -> Result<VerifiedExecutionOutput<'block>, String> {
        MeasuredOutputAttachment::from_valid(valid)
            .and_then(|attachment| self.verified_attachment(attachment))
            .unwrap_or_else(|| self.verified_execution_output(valid.as_ref()))
    }

    /// Rejoin the original header and attachment after checking the complete output seal.
    pub(crate) fn verified_execution_output<'block>(
        &self,
        block: &'block SignedBlock,
    ) -> Result<VerifiedExecutionOutput<'block>, String> {
        if let Some(verified) = self.seal_bound_execution_output(block) {
            return verified;
        }
        let sealed = self.validated_output_seal(block)?;
        let attachment = MeasuredOutputAttachment::measure(block)?;
        self.verify_measured_output_seal(sealed, &attachment)?;
        Ok(VerifiedExecutionOutput {
            attachment,
            header: sealed.sccp_finality_header,
        })
    }

    /// The seal's identity was measured on the attachment that the complete
    /// `set_execution_outputs` validation had just accepted under these same frozen
    /// limits, and nothing else mints a seal. An unmetered measurement with the same
    /// length and hash is the same canonical certificate-free wire (outputs, cached
    /// output nodes, proposal bodies and policy), and the measurement applied the
    /// current archive cap, so the complete `validate_execution_outputs` verdict is
    /// Ok and the original order would reach the same remaining seal checks. Every
    /// other case returns None: the caller runs the original order and its first error.
    pub(in crate::state) fn seal_bound_execution_output<'block>(
        &self,
        block: &'block SignedBlock,
    ) -> Option<Result<VerifiedExecutionOutput<'block>, String>> {
        if norito::core::decode_limits_active() || norito::core::encode_work_accounting_active() {
            return None;
        }
        self.verified_attachment(MeasuredOutputAttachment::measure(block).ok()?)
    }

    fn verified_attachment<'block>(
        &self,
        attachment: MeasuredOutputAttachment<'block>,
    ) -> Option<Result<VerifiedExecutionOutput<'block>, String>> {
        let sealed = self.bound_seal(&attachment)?;
        Some(
            self.verify_measured_output_seal(sealed, &attachment)
                .map(|()| VerifiedExecutionOutput {
                    attachment,
                    header: sealed.sccp_finality_header,
                }),
        )
    }

    /// The completed seal when the unmetered `attachment` binds to it (proposal, length
    /// and hash of the certificate-free wire) within the frozen executed-wire limit: the
    /// seal-bound predicate of [`Self::seal_bound_execution_output`]. None under any codec
    /// meter, without a completed seal or frozen limits, or on any difference.
    fn bound_seal(
        &self,
        attachment: &MeasuredOutputAttachment<'_>,
    ) -> Option<&SealedExecutionOutputs> {
        if norito::core::decode_limits_active() || norito::core::encode_work_accounting_active() {
            return None;
        }
        let Some(ExecutionOutputPlanState::Sealed(sealed)) = self.execution_output_plan.as_ref()
        else {
            return None;
        };
        let limits = self.frozen_output_capacity().ok()?.policy.limits();
        (attachment.verify_binding(sealed).is_ok()
            && attachment.wire_bytes
                <= limits
                    .max_executed_wire_bytes
                    .min(iroha_data_model::block::consensus::MAX_EXECUTED_BLOCK_WIRE_BYTES))
        .then_some(sealed)
    }

    /// Capture the surface that a binder below compares and keeps, which does not
    /// depend on the witness. Its error comes before every error of the binder.
    /// None only without an output plan, where the binder has nothing to seal.
    pub(in crate::state) fn capture_witness_surface(
        &self,
        prepared_events: Option<ExternalEventSeal>,
    ) -> Result<Option<FinalizedPublicationSurface>, String> {
        if self.execution_output_plan.is_none() {
            return Ok(None);
        }
        FinalizedPublicationSurface::capture_against(self, None, prepared_events).map(Some)
    }

    /// Bind the recorder's actual complete witness before extraction. A second
    /// capture cannot replace the first witness owned by this execution.
    pub(in crate::state) fn bind_execution_output_witness(
        &mut self,
        witness: &iroha_data_model::block::consensus::ExecWitness,
        surface: Option<FinalizedPublicationSurface>,
    ) -> Result<(), String> {
        self.bind_publication_witness(PublicationWitness::Borrowed(witness), surface)
    }

    /// The recorder has already hashed this immutable witness during retention.
    pub(in crate::state) fn bind_captured_execution_output_witness(
        &mut self,
        witness: &crate::state::CapturedExecWitness,
        surface: Option<FinalizedPublicationSurface>,
    ) -> Result<(), String> {
        if norito::core::decode_limits_active() || norito::core::encode_work_accounting_active() {
            return self.bind_execution_output_witness(witness.wire(), surface);
        }
        self.bind_publication_witness(PublicationWitness::Captured(witness), surface)
    }

    fn bind_publication_witness(
        &mut self,
        witness: PublicationWitness<'_>,
        surface: Option<FinalizedPublicationSurface>,
    ) -> Result<(), String> {
        let Some(plan) = self
            .fields
            .as_mut()
            .expect("original execution output owner")
            .execution_output_plan
            .as_mut()
        else {
            return Ok(());
        };
        // A plan without its surface is refused too, so no caller can skip the seal.
        let (ExecutionOutputPlanState::Sealed(sealed), Some(surface)) = (plan, surface) else {
            return Err("witness capture requires completed execution outputs".into());
        };
        let hash = witness.hash();
        match sealed.witness_hash {
            Some(previous) if previous != hash => {
                Err("captured execution witness changed after sealing".into())
            }
            _ => {
                if let Some(previous) = sealed.witness_surface.as_ref()
                    && previous.as_ref() != &surface
                {
                    return Err("execution surface changed after witness capture".into());
                }
                sealed.witness_hash = Some(hash);
                sealed.witness_surface = Some(Box::new(surface));
                Ok(())
            }
        }
    }

    /// Compare the original captured witness using the same attachment that was
    /// checked at execution. The State seal and publication surface are still live checks.
    pub(crate) fn verify_valid_execution_witness(
        &self,
        valid: &crate::block::ValidBlock,
        witness: &crate::state::CapturedExecWitness,
    ) -> Result<(u64, Hash), String> {
        let Some(measured) = MeasuredOutputAttachment::from_valid(valid) else {
            return self.verify_captured_execution_witness(valid.as_ref(), witness);
        };
        self.verify_publication_witness(
            valid.as_ref(),
            PublicationWitness::Captured(witness),
            || Ok(measured),
        )
    }

    /// Check the retained original witness owner against the exact original sealed
    /// execution, comparing the hash it computed once from its own immutable original.
    /// Return the certificate-free identity actually measured during the check.
    /// This grants no finality and performs no durable write or ownership transfer.
    pub(crate) fn verify_captured_execution_witness(
        &self,
        block: &SignedBlock,
        witness: &crate::state::CapturedExecWitness,
    ) -> Result<(u64, Hash), String> {
        self.verify_publication_witness(block, PublicationWitness::Captured(witness), || {
            MeasuredOutputAttachment::measure(block)
        })
    }

    fn verify_publication_witness<'block>(
        &self,
        block: &'block SignedBlock,
        witness: PublicationWitness<'_>,
        measure: impl FnOnce() -> Result<MeasuredOutputAttachment<'block>, String>,
    ) -> Result<(u64, Hash), String> {
        self.verify_publication_witness_with(block, witness, None, measure)
    }

    /// `appended_wire_bytes` is the certificate-free length that a durable append receipt
    /// measured on this exact graph, admitted by `can_reuse_publication_wire`.
    fn verify_publication_witness_with<'block>(
        &self,
        block: &'block SignedBlock,
        witness: PublicationWitness<'_>,
        appended_wire_bytes: Option<u64>,
        measure: impl FnOnce() -> Result<MeasuredOutputAttachment<'block>, String>,
    ) -> Result<(u64, Hash), String> {
        let (sealed, measured) = if norito::core::decode_limits_active()
            || norito::core::encode_work_accounting_active()
        {
            let sealed = self.validated_output_seal_with(block, appended_wire_bytes)?;
            (sealed, measure()?)
        } else {
            // Unmetered, the measurement is a pure function of this immutable graph, so
            // taking it first changes no verdict: every refusal still comes from the
            // original order below, with the same first error.
            let measured = measure();
            let sealed = match measured
                .as_ref()
                .ok()
                .and_then(|measured| self.seal_bound_measurement(block, measured))
            {
                Some(sealed) => sealed,
                None => self.validated_output_seal_with(block, appended_wire_bytes)?,
            };
            (sealed, measured?)
        };
        self.verify_measured_output_seal(sealed, &measured)?;
        if sealed.witness_hash != Some(witness.hash()) {
            return Err("publication witness differs from the actual captured witness".into());
        }
        Ok((measured.wire_bytes, measured.wire_hash))
    }

    /// The completed seal, when an unmetered measurement of this very `block` binds to it
    /// within the frozen executed-wire limit: the shared seal-bound predicate
    /// [`Self::bound_seal`], applied only to the graph being verified. The seal's identity
    /// was measured right after `set_execution_outputs` accepted that attachment under the
    /// same write-once frozen limits, and nothing else mints a seal. Equal length and hash of
    /// the canonical certificate-free wire are the same signatures, proposal, outputs,
    /// leaves and policy; encoding it rechecked every cached output node against those
    /// leaves and applied the current archive cap. The complete `validate_execution_outputs`
    /// verdict is therefore Ok. Any other case returns None and the caller runs the complete
    /// validation.
    fn seal_bound_measurement(
        &self,
        block: &SignedBlock,
        measured: &MeasuredOutputAttachment<'_>,
    ) -> Option<&SealedExecutionOutputs> {
        std::ptr::eq(measured.block, block)
            .then(|| self.bound_seal(measured))
            .flatten()
    }

    /// Authorize this exact execution of a block the Sumeragi core committed: its witness
    /// is the one sealed at execution, and Kura already holds the block with exactly this
    /// commit certificate (the durable boundary, `specs/sumeragi.md` §12.3 O3).
    pub(crate) fn authorize_sumeragi_output_publication(
        &mut self,
        block: &crate::block::CommittedBlock,
        witness: &iroha_data_model::block::consensus::ExecWitness,
        certificate: &iroha_data_model::block::CommitCertificate,
        native_execution: crate::sumeragi::executor::NativeExecutionAuthorization,
        appended: Option<AppendedWireIdentity<'_>>,
    ) -> Result<(), ExecutionAttemptError<String>> {
        self.authorize_output_publication(
            block,
            PublicationWitness::Borrowed(witness),
            certificate,
            native_execution,
            appended,
        )
    }

    /// [`Self::authorize_sumeragi_output_publication`] for the retained original owner,
    /// comparing the hash it computed once from its own immutable original.
    pub(crate) fn authorize_captured_output_publication(
        &mut self,
        block: &crate::block::CommittedBlock,
        witness: &crate::state::CapturedExecWitness,
        certificate: &iroha_data_model::block::CommitCertificate,
        native_execution: crate::sumeragi::executor::NativeExecutionAuthorization,
        appended: Option<AppendedWireIdentity<'_>>,
    ) -> Result<(), ExecutionAttemptError<String>> {
        self.authorize_output_publication(
            block,
            PublicationWitness::Captured(witness),
            certificate,
            native_execution,
            appended,
        )
    }

    fn authorize_output_publication(
        &mut self,
        block: &crate::block::CommittedBlock,
        witness: PublicationWitness<'_>,
        certificate: &iroha_data_model::block::CommitCertificate,
        native_execution: crate::sumeragi::executor::NativeExecutionAuthorization,
        appended: Option<AppendedWireIdentity<'_>>,
    ) -> Result<(), ExecutionAttemptError<String>> {
        // A successful append receipt for this same immutable graph means its output leaves
        // and nodes were already checked: by the witness check that minted the prepared
        // identity, or by append's own complete validation. Any other graph or an active
        // codec meter or lowered archive cap keeps the complete original validation.
        let appended_wire_bytes = appended.as_ref().and_then(|appended| {
            let (measured, (wire_bytes, _)) = appended.measurement();
            can_reuse_publication_wire(
                measured,
                block.shared(),
                wire_bytes,
                norito::core::max_archive_len(),
            )
            .then_some(wire_bytes)
        });
        let executed = self.verify_publication_witness_with(
            block.as_ref(),
            witness,
            appended_wire_bytes,
            || MeasuredOutputAttachment::after_append(block.shared(), appended),
        )?;
        self.validate_native_execution_authorization(&native_execution, block, certificate)?;
        let height = usize::try_from(block.as_ref().header().height().get())
            .ok()
            .and_then(core::num::NonZeroUsize::new)
            .ok_or("block height does not fit the store")?;
        let durable = self
            .state_ref
            .kura
            .get_block(height, &self.state_ref.ivm_execution_budget())
            .map_err(|error| error.map_rejection(|error| error.to_string()))?
            .ok_or("the committed block has not been durably stored")?;
        if durable.hash() != block.as_ref().hash()
            || durable.commit_certificate() != Some(certificate)
            // The signed header and certificate alone do not cover a substituted output
            // attachment. Recheck the canonical wire if Kura restored a different graph.
            || (!cfg!(all(test, sumeragi_core_mutation = "HC870"))
                && !SharedSignedBlock::ptr_eq(&durable, block.shared())
                && durable.executed_block_wire_identity().map_err(|error| error.to_string())? != executed)
        {
            return Err(
                "the durable block or its certificate differs from the committed one".into(),
            );
        }
        let Some(ExecutionOutputPlanState::Sealed(sealed)) = self
            .fields
            .as_mut()
            .expect("original execution output owner")
            .execution_output_plan
            .take()
        else {
            unreachable!("exclusive borrow retains the checked seal")
        };
        self.fields
            .as_mut()
            .expect("original execution output owner")
            .execution_output_plan = Some(ExecutionOutputPlanState::Authorized(
            AuthorizedExecutionOutputs {
                sealed,
                measured_block: block.shared().clone(),
                finality_hash: HashOf::new(certificate).into(),
                native_execution,
            },
        ));
        Ok(())
    }

    /// Finalize the exact native commit authorized by `certificate`.
    pub(in crate::state) fn finalize_sumeragi_execution_outputs(
        &mut self,
        block: &crate::block::CommittedBlock,
        certificate: &iroha_data_model::block::CommitCertificate,
        prepare: impl FnOnce(
            &mut Self,
            &VerifiedExecutionOutput<'_>,
        ) -> Result<
            Vec<iroha_data_model::events::EventBox>,
            crate::state::MergeLedgerCommitError,
        >,
    ) -> Result<Vec<iroha_data_model::events::EventBox>, crate::state::MergeLedgerCommitError> {
        let finality_hash = Hash::from(HashOf::new(certificate));
        self.finalize_execution_outputs_with_finality(block, finality_hash, prepare)
    }

    fn finalize_execution_outputs_with_finality(
        &mut self,
        block: &crate::block::CommittedBlock,
        finality_hash: Hash,
        prepare: impl FnOnce(
            &mut Self,
            &VerifiedExecutionOutput<'_>,
        ) -> Result<
            Vec<iroha_data_model::events::EventBox>,
            crate::state::MergeLedgerCommitError,
        >,
    ) -> Result<Vec<iroha_data_model::events::EventBox>, crate::state::MergeLedgerCommitError> {
        let invalid = crate::state::MergeLedgerCommitError::ExecutionBatchInvalid;
        let Some(ExecutionOutputPlanState::Authorized(authorized)) = self
            .fields
            .as_mut()
            .expect("original execution output owner")
            .execution_output_plan
            .replace(ExecutionOutputPlanState::Finalizing)
        else {
            self.fields
                .as_mut()
                .expect("original execution output owner")
                .execution_output_plan = Some(ExecutionOutputPlanState::Poisoned);
            return Err(invalid(
                "execution publication lacks exact durable finality authorization".into(),
            ));
        };
        let mut owner = SealOwner {
            state: self,
            finished: false,
        };
        let state = &mut *owner.state;
        let wire_matches = can_reuse_publication_wire(
            &authorized.measured_block,
            block.shared(),
            authorized.sealed.wire_bytes,
            norito::core::max_archive_len(),
        ) || block
            .as_ref()
            .executed_block_wire_identity()
            .map_err(|error| invalid(error.to_string()))?
            == (authorized.sealed.wire_bytes, authorized.sealed.wire_hash);
        if authorized.finality_hash != finality_hash
            || authorized.sealed.proposal != block.as_ref().hash()
            || state._curr_block != block.as_ref().header()
            || !wire_matches
            || state.world.net_state_delta().map_err(invalid)? != authorized.sealed.world_delta
        {
            return Err(invalid(
                "authorized execution changed before metadata preparation".into(),
            ));
        }
        authorized
            .sealed
            .witness_surface
            .as_ref()
            .ok_or_else(|| invalid("publication lost its captured execution surface".into()))?
            .verify(state)
            .map_err(invalid)?;
        // The seal is now in the finality owner, outside State. Lend the
        // attachment whose exact wire and World delta we just checked so
        // metadata preparation cannot substitute a detached spend record.
        let verified = VerifiedExecutionOutput {
            attachment: MeasuredOutputAttachment {
                block: block.as_ref(),
                wire_bytes: authorized.sealed.wire_bytes,
                wire_hash: authorized.sealed.wire_hash,
            },
            header: authorized.sealed.sccp_finality_header,
        };
        let events = prepare(state, &verified)?;
        state
            .advance_native_execution_tip(&authorized.native_execution, block)
            .map_err(invalid)?;
        let surface = state
            .prepare_finalized_publication_surface()
            .map_err(invalid)?;
        state
            .fields
            .as_mut()
            .expect("original execution output owner")
            .execution_output_plan = Some(ExecutionOutputPlanState::Finalized(
            FinalizedExecutionOutputs {
                authorized,
                surface: Box::new(surface),
            },
        ));
        owner.finished = true;
        drop(owner);
        Ok(events)
    }

    /// Validate the retained linear owner immediately before journal publication.
    pub(in crate::state) fn verify_execution_output_publication(&self) -> Result<(), String> {
        match self.execution_output_plan.as_ref() {
            None => Ok(()),
            #[cfg(test)]
            Some(ExecutionOutputPlanState::Inspecting) => {
                Err("execution output inspection cannot authorize publication".into())
            }
            Some(ExecutionOutputPlanState::Finalized(finalized)) => {
                if finalized.authorized.sealed.proposal != self._curr_block.hash() {
                    return Err("finalized execution belongs to another carrier".into());
                }
                finalized.surface.verify(self)
            }
            _ => Err(
                "execution output owner has not completed finality and publication preparation"
                    .into(),
            ),
        }
    }

    /// Local telemetry classification belongs to the original authenticated output owner.
    /// It cannot authorize an execution or relax any source, witness or finality check.
    #[cfg(feature = "telemetry")]
    pub(in crate::state) fn committed_telemetry_origin(
        &self,
    ) -> Result<crate::sumeragi::executor::CommitTelemetryOrigin, String> {
        match self.execution_output_plan.as_ref() {
            None => Ok(crate::sumeragi::executor::CommitTelemetryOrigin::Forward),
            Some(ExecutionOutputPlanState::Finalized(finalized)) => {
                Ok(finalized.authorized.native_execution.telemetry_origin())
            }
            _ => Err("telemetry origin lacks finalized execution authority".into()),
        }
    }

    /// Run the complete execution output owner and consume its actual sources.
    /// The caller still owes source/finality and non-output resource admission.
    /// The sealed output owner does not grant commit authority by itself: the
    /// original witness, durable finality and publication surface must join it.
    #[cfg(test)]
    pub(crate) fn execute_and_seal_ordinary_outputs<E>(
        &mut self,
        block: &mut SignedBlock,
        genesis: Option<&crate::block::AuthenticatedGenesisOutputSource>,
        finalize: impl FnOnce(
            &mut Self,
            &SignedBlock,
            &[RoutingDecision],
        ) -> Result<ExecutionOutputSealMetadata, E>,
    ) -> Result<(), ExecutionOutputSealError<E>> {
        self.execute_and_seal_ordinary_outputs_with_amx(
            OutputProposal::new(block),
            genesis,
            finalize,
            None,
        )
        .map(drop)
    }

    /// Repeated staging checks the original prepaid input set without
    /// acquiring history again. Both receipt and seal errors keep their owner.
    fn stage_keyed_output_membership<E>(
        &mut self,
        block: &SignedBlock,
    ) -> Result<(), ExecutionOutputSealError<E>> {
        let height = block
            .header()
            .height()
            .try_into()
            .map_err(|_| "height exceeds usize")?;
        self.stage_prepaid_ordinary_carrier_membership(block, height)
            .map_err(|error| match error {
                crate::state::MergeLedgerCommitError::MembershipAdmission(original) => {
                    ExecutionOutputSealError::Membership(original)
                }
                crate::state::MergeLedgerCommitError::ExecutionDeferred(original) => {
                    ExecutionOutputSealError::Deferred(original)
                }
                other => ExecutionOutputSealError::Owner(other.to_string()),
            })
    }

    pub(crate) fn execute_and_seal_ordinary_outputs_with_amx<E>(
        &mut self,
        proposal: OutputProposal<'_>,
        genesis: Option<&crate::block::AuthenticatedGenesisOutputSource>,
        finalize: impl FnOnce(
            &mut Self,
            &SignedBlock,
            &[RoutingDecision],
        ) -> Result<ExecutionOutputSealMetadata, E>,
        mut amx_legs: Option<&mut crate::sumeragi::amx::NativeAmxLegPreparations>,
    ) -> Result<Option<(u64, Hash)>, ExecutionOutputSealError<E>> {
        // The worker borrows this exact backing alongside execution. The
        // bank lends its current source again at the attachment boundary.
        let wire = amx_legs
            .as_ref()
            .and_then(|bank| bank.proposal_wire_owner());
        let mut proposal =
            proposal.retain_proposal_source(wire.as_ref(), &self.state_ref.ivm_execution_budget());
        self.reserve_proposal_outputs(ProposalRef::Exclusive(&proposal))?;
        // Intermediate keyed cuts need the same staged membership as X_h.
        // The complete carrier was authenticated and funded before execution.
        // Membership covers inclusion irrespective of each transaction verdict.
        if self.axt_source_receipts_selected()? {
            self.stage_keyed_output_membership(proposal.checked()?)?;
        }
        let pool = self.state_ref.pipeline_parallelism().pool();
        // The exact proposal owner retains the result. The worker can only
        // complete an immutable traversal. Join even on an early refusal and
        // keep error selection and all mutable work on the calling thread.
        let execution = proposal.prepare_ordered_digest_during(
            wire.as_ref().map(|pin| pin.as_slice()),
            |original, job| {
                let mut execute = || {
                    self.execute_ordinary_output_plan_with_amx(
                        ProposalRef::Exclusive(original),
                        genesis,
                        amx_legs.as_deref_mut(),
                    )
                };
                if let Some(job) = job
                    && let Some(pool) = pool.as_deref().filter(|p| p.current_num_threads() > 1)
                {
                    pool.in_place_scope(|scope| {
                        scope.spawn(move |_| job());
                        execute()
                    })
                } else {
                    execute()
                }
            },
        );
        self.require_storage_admission()
            .map_err(ExecutionOutputSealError::Storage)?;
        execution?;
        // A rejected genesis transaction rolls back its entire batch, including
        // validator registrations. Report the actual output failure before the
        // schedule finalizer inspects that rolled-back World. Component fixtures
        // without authenticated genesis keep their ordinary output semantics.
        if genesis.is_some() {
            let rejection = match self.execution_output_plan.as_ref() {
                Some(ExecutionOutputPlanState::Retained(retained)) => {
                    crate::block::GenesisOutputRejection::first(&retained.rows)
                }
                _ => None,
            };
            if let Some(rejection) = rejection {
                self.fields
                    .as_mut()
                    .expect("original execution output owner")
                    .execution_output_plan = Some(ExecutionOutputPlanState::Poisoned);
                return Err(ExecutionOutputSealError::RejectedGenesis(rejection));
            }
        }
        // The unmerged native execution owner still holds the original funded wire.
        // Output attachment checks it against the entire live proposal before borrowing.
        let proposal_wire = amx_legs.and_then(|bank| bank.proposal_wire());
        let (attachment, events) =
            self.attach_execution_outputs(proposal, finalize, proposal_wire)?;
        // The seal was just minted from this very attachment, under the same immutable
        // borrow, after `set_execution_outputs` accepted it (`bound_seal`).
        let bound = self.bound_seal(&attachment);
        let sealed = match bound {
            Some(sealed) => sealed,
            None => self.validated_output_seal(attachment.block)?,
        };
        self.verify_measured_output_seal(sealed, &attachment)?;
        if let Some(events) = events {
            self.stage_publication_events(events);
        }
        Ok(
            (bound.is_some() && attachment.block.commit_certificate().is_none())
                .then_some((attachment.wire_bytes, attachment.wire_hash)),
        )
    }

    /// Exercise the attachment in isolation before a fixture runs its own checks.
    #[cfg(test)]
    pub(crate) fn seal_execution_outputs<E>(
        &mut self,
        block: &mut SignedBlock,
        finalize: impl FnOnce(
            &mut Self,
            &SignedBlock,
            &[RoutingDecision],
        ) -> Result<ExecutionOutputSealMetadata, E>,
    ) -> Result<(), ExecutionOutputSealError<E>> {
        self.attach_execution_outputs(OutputProposal::new(block), finalize, None)
            .map(drop)
    }

    /// Consume completed execution and bind its final metadata to the borrowed block.
    /// The finalizer cannot replace rows, sources or policy, and its State effects
    /// precede transcript sealing and the checked model attachment.
    fn attach_execution_outputs<'block, E>(
        &mut self,
        proposal: OutputProposal<'block>,
        finalize: impl FnOnce(
            &mut Self,
            &SignedBlock,
            &[RoutingDecision],
        ) -> Result<ExecutionOutputSealMetadata, E>,
        proposal_wire: Option<&[u8]>,
    ) -> Result<(MeasuredOutputAttachment<'block>, Option<StagedEvents>), ExecutionOutputSealError<E>>
    {
        self.require_storage_admission()
            .map_err(ExecutionOutputSealError::Storage)?;
        let Some(ExecutionOutputPlanState::Retained(retained)) = self
            .fields
            .as_mut()
            .expect("original execution output owner")
            .execution_output_plan
            .replace(ExecutionOutputPlanState::Sealing)
        else {
            self.fields
                .as_mut()
                .expect("original execution output owner")
                .execution_output_plan = Some(ExecutionOutputPlanState::Poisoned);
            return Err("output seal requires one retained actual execution".into());
        };
        let mut owner = SealOwner {
            state: self,
            finished: false,
        };
        let state = &mut *owner.state;
        let result = (|proposal: OutputProposal<'block>| {
            // Reauthenticate auxiliary proposal bodies before any finalizer work;
            // equal headers and Network roots alone do not bind those bytes.
            let source = ProposalRef::Exclusive(&proposal).validate()?;
            let block = source.block();
            let input_root = source.input_root();
            if retained.proposal != block.hash()
                || block.header() != state._curr_block
                || retained.input_root != input_root
            {
                return Err("output seal source differs from its actual execution".into());
            }
            let sources = retained
                .sources
                .ok_or("output seal requires all actual phases")?;
            if sources.proposal() != block.hash()
                || sources.source_context().network_id != state.network_id
                || sources.source_context().height != state._curr_block.height().get()
                || sources.entries().len() != retained.rows.len()
                || sources.carrier_network_routes().len() != block.network_entrypoint_count()
            {
                return Err("output seal lost its complete actual source inventory".into());
            }
            if !state.batch_transfer_outcomes.is_empty() {
                return Err("output seal retains unowned business receipts".into());
            }
            let metadata = finalize(state, block, sources.carrier_network_routes())
                .map_err(ExecutionOutputSealError::Finalizer)?;
            if !matches!(
                state.execution_output_plan,
                Some(ExecutionOutputPlanState::Sealing)
            ) {
                return Err("output finalizer invalidated its State owner".into());
            }
            if !state.batch_transfer_outcomes.is_empty() {
                return Err("output finalizer introduced unowned business receipts".into());
            }
            if metadata.sccp_finality_header.network_id() != *state.network_id.as_bytes()
                || metadata.sccp_finality_header.height() != block.header().height().get()
                || metadata.sccp_finality_header.timestamp_ms() != block.header().creation_time_ms
            {
                return Err("SCCP finality header differs from its original execution".into());
            }
            let fragments = u64::try_from(state.committed_fragment_count())
                .map_err(|_| "committed fragment count exceeds u64")?;
            if fragments != metadata.committed_fragment_count {
                return Err("output finalizer did not account for every applied fragment".into());
            }
            // Under the keyed profile X_h includes this signed carrier's membership.
            // The apply tail checks the same funded source again and reuses its staging.
            if crate::runtime::keyed_state::selected(state.world.runtime_selection.get()) {
                state.stage_keyed_output_membership(block)?;
            }
            let tx_set = proposal
                .ordered_transaction_digest()
                .map_err(|error| error.to_string())?;
            state.set_fastpq_tx_set_hash(tx_set.into());
            let pending = state.submit_transfer_transcript_digest_batch();
            let pool = state.state_ref.pipeline_parallelism().pool();
            // Only a dense wire installation can hand the worker's result
            // to first capture. No event job competes with ordered payments.
            let event_pool = pool.as_deref().filter(|_| {
                proposal_wire.is_some()
                    && retained.rows.len() >= 256
                    && retained.rows.len() == state.fastpq_transcripts.len()
            });
            let ((transcripts, events, envelopes, policy, transitions, limits), measured) =
                recount_during_inventory(&retained.rows, pool.as_deref(), || {
                    let (transcripts, events) =
                        StagedEvents::during_inventory(state, event_pool, |state| {
                            state.finalize_source_output_transcripts(&sources, pending)
                        })?;
                    let envelopes = state.drain_axt_envelopes();
                    let policy = state.axt_policy_snapshot();
                    let transitions = state.axt_authorization_transitioned().clone();
                    let limits = state.frozen_output_capacity()?.policy.limits();
                    Ok::<_, ExecutionOutputSealError<E>>((
                        transcripts,
                        events,
                        envelopes,
                        policy,
                        transitions,
                        limits,
                    ))
                })?;
            let measured = measured?;
            if measured != retained.row_bytes {
                return Err("retained rows differ from their consumed output budget".into());
            }
            // Borrow the actual World journals after every finalizer effect.
            // Encoding failure is a local ownership error before attachment.
            // Retain inclusion paths from this exact event cut before World and
            // witness capture. No carrier/QC hash enters these deterministic rows.
            let budget = state.state_ref.ivm_execution_budget();
            let height = state._curr_block.height().get();
            crate::kagemusha_wallet_v1::event_evidence::retain(&mut state.world, height, &budget)
                .map_err(|error| match error {
                crate::kagemusha_wallet_v1::event_evidence::PreparationError::Invalid(reason) => {
                    ExecutionOutputSealError::Owner(reason)
                }
                crate::kagemusha_wallet_v1::event_evidence::PreparationError::Deferred(reason) => {
                    ExecutionOutputSealError::Deferred(reason)
                }
            })?;
            state
                .require_storage_admission()
                .map_err(ExecutionOutputSealError::Storage)?;
            let world_delta = state.world.net_state_delta()?;
            // The governance block-start rows of this block precede every execution row.
            // Their pass ran before any input, in this same block overlay, so the rows and
            // the State they describe are committed or abandoned together.
            let mut rows = retained.rows;
            // SPEC: §13.4 HC807 — the executed block commits its governance-start rows.
            if let Some(governance) = state
                .fields
                .as_mut()
                .expect("original execution output owner")
                .governance_start_outputs
                .take()
                .filter(|_| !cfg!(all(test, sumeragi_core_mutation = "HC807")))
            {
                let (mut leading, _) = governance.finish();
                if !leading.is_empty() {
                    leading.try_reserve_exact(rows.len()).map_err(|_| {
                        ExecutionOutputSealError::Deferred(
                            ivm::error::ExecutionDeferral::AllocationUnavailable.into(),
                        )
                    })?;
                    leading.append(&mut rows);
                    rows = leading;
                }
            }
            let (block, installed) = state
                .install_source_outputs(
                    proposal,
                    rows,
                    fragments,
                    transcripts,
                    envelopes,
                    policy,
                    transitions,
                    &limits,
                    proposal_wire,
                )
                .map_err(|error| error.to_string())?;
            if let Some(ledgers) = retained.lifecycle_custody {
                // SAFETY: these ledgers followed the exact original rows through
                // fitting. The setter moved them without cloning; BlockResult
                // destroys those rows before refunding its non-wire custody.
                #[allow(unsafe_code)]
                unsafe {
                    block.retain_lifecycle_output_custody(
                        iroha_data_model::block::LifecycleOutputCustody::new(ledgers),
                    );
                }
            }
            let attachment = match installed {
                Some((wire_bytes, wire_hash)) => MeasuredOutputAttachment {
                    block: &*block,
                    wire_bytes,
                    wire_hash,
                },
                None => MeasuredOutputAttachment::measure(block)?,
            };
            let sealed = SealedExecutionOutputs {
                sccp_finality_header: metadata.sccp_finality_header,
                witness_hash: None,
                witness_surface: None,
                _sources: sources,
                world_delta,
                proposal: block.hash(),
                wire_hash: attachment.wire_hash,
                wire_bytes: attachment.wire_bytes,
            };
            Ok((sealed, attachment, events))
        })(proposal);
        match result {
            Ok((sealed, attachment, events)) => {
                state
                    .fields
                    .as_mut()
                    .expect("original execution output owner")
                    .execution_output_plan = Some(ExecutionOutputPlanState::Sealed(sealed));
                owner.finished = true;
                drop(owner);
                Ok((attachment, events))
            }
            Err(error) => {
                state
                    .fields
                    .as_mut()
                    .expect("original execution output owner")
                    .execution_output_plan = Some(ExecutionOutputPlanState::Poisoned);
                Err(error)
            }
        }
    }

    fn validated_output_seal(
        &self,
        block: &SignedBlock,
    ) -> Result<&SealedExecutionOutputs, String> {
        self.validated_output_seal_with(block, None)
    }

    fn validated_output_seal_with(
        &self,
        block: &SignedBlock,
        appended_wire_bytes: Option<u64>,
    ) -> Result<&SealedExecutionOutputs, String> {
        let Some(ExecutionOutputPlanState::Sealed(sealed)) = self.execution_output_plan.as_ref()
        else {
            return Err("execution outputs do not have a completed seal".into());
        };
        let limits = self.frozen_output_capacity()?.policy.limits();
        if !appended_wire_bytes
            .is_some_and(|wire_bytes| appended_outputs_revalidate(block, &limits, wire_bytes))
        {
            #[cfg(test)]
            COMPLETE_OUTPUT_VALIDATIONS.with(|count| count.set(count.get() + 1));
            block
                .validate_execution_outputs(&limits)
                .map_err(|error| error.to_string())?;
        }
        Ok(sealed)
    }

    fn verify_measured_output_seal(
        &self,
        sealed: &SealedExecutionOutputs,
        attachment: &MeasuredOutputAttachment<'_>,
    ) -> Result<(), String> {
        attachment.verify_binding(sealed)?;
        if self._curr_block != attachment.block.header() {
            return Err("execution output attachment changed after its seal".into());
        }
        if self.world.net_state_delta()? != sealed.world_delta {
            return Err("World values changed after the execution output seal".into());
        }
        if let Some(surface) = sealed.witness_surface.as_ref() {
            surface.verify(self)?;
        }
        self.verified_fastpq_source_inventory_for_capture()?;
        Ok(())
    }
}

// Extraction moves only completed native inputs; it never reopens State journals.
impl StateBlock<'_> {
    /// Move the exact canonical fields and original allocation ledger into execution-result
    /// custody, retaining ordinary continuation rollback through finishing and live execution.
    pub(crate) fn take_sumeragi_execution_inputs(
        &mut self,
    ) -> Result<
        crate::sumeragi::schedule::CompletedExecution,
        crate::sumeragi::schedule::ScheduleError,
    > {
        let step = std::mem::take(
            &mut self
                .fields
                .as_mut()
                .expect("original native input owner")
                .sumeragi_schedule,
        );
        match step {
            crate::sumeragi::schedule::ScheduleStep::Done(inputs) => Ok(inputs),
            other => {
                self.fields
                    .as_mut()
                    .expect("original native input owner")
                    .sumeragi_schedule = other;
                Err(crate::sumeragi::schedule::ScheduleError::NotAdvanced)
            }
        }
    }

    /// The outcome of the requested step.
    ///
    /// # Errors
    /// The step failed or never ran.
    pub(crate) fn take_sumeragi_lanes(
        &mut self,
    ) -> Result<(), crate::sumeragi::lanes::step::LaneStepError> {
        match std::mem::take(
            &mut self
                .fields
                .as_mut()
                .expect("original lane result owner")
                .sumeragi_lanes_step,
        ) {
            crate::sumeragi::lanes::step::LaneStep::Done => Ok(()),
            crate::sumeragi::lanes::step::LaneStep::Off
            | crate::sumeragi::lanes::step::LaneStep::Requested(_) => {
                Err(crate::sumeragi::lanes::step::LaneStepError::NotAdvanced)
            }
            crate::sumeragi::lanes::step::LaneStep::FailedOwnerMoved => {
                self.fields
                    .as_mut()
                    .expect("original lane result owner")
                    .sumeragi_lanes_step = crate::sumeragi::lanes::step::LaneStep::FailedOwnerMoved;
                Err(crate::execution_attempt::ExecutionDeferred::from(
                    ivm::error::ExecutionDeferral::LocalInvariantViolation,
                )
                .into())
            }
        }
    }
}

/// Whether `validate_execution_outputs(limits)` must accept `block`, given a durable append
/// receipt for this exact immutable graph whose certificate-free wire is `wire_bytes` long
/// and was admitted by `can_reuse_publication_wire` (so `wire_bytes <= max_archive_len`).
///
/// The receipt proves the output leaves and cached nodes were checked: the prepared identity
/// is minted only after the witness check ran the complete validation on this graph, and
/// otherwise append ran `validate_finality_merkle_commitments` itself. The executed wire is
/// the version byte followed by the canonical certificate-free frame, so `wire_bytes` is the
/// `actual` length the original compares, and the payload is shorter than the archive cap.
/// Everything else is checked here exactly as the original does. Any `false` sends the
/// caller to the complete original validation, so every refusal keeps its error and order.
fn appended_outputs_revalidate(
    block: &SignedBlock,
    limits: &iroha_data_model::block::output_budget::ExecutionOutputLimits,
    wire_bytes: u64,
) -> bool {
    block.has_results()
        && block.validate_execution_result_structure().is_ok()
        && limits.validate_outputs(block.execution_outputs()).is_ok()
        && wire_bytes
            <= limits
                .max_executed_wire_bytes
                .min(iroha_data_model::block::consensus::MAX_EXECUTED_BLOCK_WIRE_BYTES)
}

#[test]
fn appended_output_revalidation_accepts_only_what_the_complete_validation_accepts() {
    use iroha_data_model::{
        block::{decode_framed_signed_block, output_budget::ExecutionOutputLimits},
        sumeragi_finality::test_fixtures::NativeFinalityFixture,
    };

    let fixture = NativeFinalityFixture::new();
    let block = decode_framed_signed_block(&fixture.latest().block_wire).unwrap();
    let (wire_bytes, _) = block.executed_block_wire_identity().unwrap();
    let generous = ExecutionOutputLimits {
        max_outputs: u32::MAX,
        max_output_bytes: wire_bytes,
        max_total_output_bytes: wire_bytes,
        max_executed_wire_bytes: wire_bytes,
    };
    // The fixture's cached output tree is valid, so skipping its leaves changes no verdict.
    let verdict = |limits: &ExecutionOutputLimits, block: &SignedBlock| {
        let complete = block.validate_execution_outputs(limits).is_ok();
        assert_eq!(
            appended_outputs_revalidate(block, limits, wire_bytes),
            complete
        );
        complete
    };

    assert!(verdict(&generous, &block));
    // The receipt's length is exactly the length the complete validation measures.
    let tight = ExecutionOutputLimits {
        max_executed_wire_bytes: wire_bytes - 1,
        max_total_output_bytes: wire_bytes - 1,
        max_output_bytes: wire_bytes - 1,
        ..generous
    };
    assert!(matches!(
        block.validate_execution_outputs(&tight),
        Err(iroha_data_model::block::SetExecutionOutputsError::ExecutedWireTooLarge {
            actual,
            ..
        }) if actual == wire_bytes
    ));
    assert!(!verdict(&tight, &block));
    let small_rows = ExecutionOutputLimits {
        max_output_bytes: 1,
        ..generous
    };
    verdict(&small_rows, &block);
    let invalid_policy = ExecutionOutputLimits {
        max_outputs: 0,
        ..generous
    };
    assert!(!verdict(&invalid_policy, &block));

    // A block without results is refused.
    let resultless = block.clone().into_resultless_proposal().unwrap();
    assert!(!verdict(&generous, &resultless));
}

#[test]
fn publication_wire_reuse_requires_original_shared_graph_and_unmetered_codec() {
    use crate::block::{ValidBlock, reserve_block_for_tests};
    use norito::core::{EncodeWorkLimits, with_bounded_encode_work};

    let source: SignedBlock =
        ValidBlock::new_dummy(iroha_test_samples::ALICE_KEYPAIR.private_key()).into();
    let measured = reserve_block_for_tests().initialize(source.clone());
    let retained = measured.clone();
    let independent = reserve_block_for_tests().initialize(source);
    let (wire_len, _) = measured.executed_block_wire_identity().unwrap();
    let reusable_at =
        |candidate, limit| can_reuse_publication_wire(&measured, candidate, wire_len, limit);
    assert!(reusable_at(&retained, wire_len));
    assert_eq!(measured, independent);
    assert!(!reusable_at(&independent, wire_len));
    let payload_len = wire_len - 1 - norito::core::Header::SIZE as u64;
    assert!(!reusable_at(&retained, payload_len));
    assert!(!reusable_at(&retained, payload_len - 1));

    norito::with_decode_limits_scope(
        norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, 64),
        || assert!(!reusable_at(&retained, u64::MAX)),
    );
    with_bounded_encode_work(
        EncodeWorkLimits {
            max_frame_bytes: 4096,
            max_byte_visits: 4096,
            max_operations: 4096,
            max_depth: 64,
        },
        || {
            assert!(!reusable_at(&retained, u64::MAX));
            Ok(())
        },
    )
    .unwrap();
    assert!(reusable_at(&retained, wire_len));
}
