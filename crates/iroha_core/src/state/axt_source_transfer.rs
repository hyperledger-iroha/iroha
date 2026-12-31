//! Authenticate finalized AXT source transfers before atomic destination publication.

pub(super) mod ordinary;

use std::num::NonZeroUsize;

use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    block::{BlockHeader, CommitCertificate, SignedBlock},
    fastpq::{
        FastpqExecutionEffectsV1, FastpqOrdinarySourceStatementOpeningV1, FastpqPublicInputs,
        FastpqPublicTransferDeltaV1,
    },
    nexus::{
        AxtAnchoredSpendV1, AxtFinalizedSpendAnchorV1, AxtProofEnvelope, AxtSourceEvidenceV1,
        AxtSourceTransferOccurrenceV1, MAX_REMOTE_SPEND_INTENT_COMMITMENTS_V1,
        axt_ordered_transaction_slice_digest_v1, axt_source_transfer_digest_v1,
    },
};
use thiserror::Error;

use super::{State, StateReadOnly, StateTransaction, consensus_lane_dataspace_at_height};
#[cfg(test)]
use crate::smartcontracts::isi::tx::FinalizedExecutionCarrier;

/// Authority for a single, exact signed spend. Neither the staged IVM object
/// nor an independently verified quantity proof is a source authorization.
pub(crate) struct VerifiedAxtSourceV1<'a> {
    spend: &'a AxtAnchoredSpendV1,
}

impl<'a> VerifiedAxtSourceV1<'a> {
    pub(crate) fn spend(&self) -> &'a AxtAnchoredSpendV1 {
        self.spend
    }

    /// Unit-test the destination journals independently of source finality.
    #[cfg(test)]
    pub(super) fn for_test(spend: &'a AxtAnchoredSpendV1) -> Self {
        Self { spend }
    }
}

/// Facts read from a canonical, QC-authenticated source block.
///
/// This value confirms successful Network execution and the physical transfer
/// coordinate only. It does not authenticate a successful-execution receipt,
/// a complete State root, an issuer, or a remote spend.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FinalizedAxtSourceTransferFactV1 {
    /// Canonical height that owns the source execution.
    pub(crate) height: u64,
    /// Header hash selected by the State-owned canonical history.
    pub(crate) block_header_hash: HashOf<BlockHeader>,
    /// Exact execution-call identity present once in the block.
    pub(crate) source_tx_commitment: [u8; 32],
    /// Exact Network input position.
    pub(crate) source_tx_index: u32,
    /// Exact ordered transfer transcript position.
    pub(crate) transcript_index: u32,
    /// Exact delta position in that transcript.
    pub(crate) delta_index: u32,
    /// Exact flattened transfer position across the source execution.
    pub(crate) pair_ordinal: u32,
    /// Digest of the complete public transfer facts at that position.
    pub(crate) transfer_digest: [u8; 32],
    /// Exact transfer at that coordinate, for comparison with the signed intent.
    transfer: FastpqPublicTransferDeltaV1,
}

/// Failure to confirm a claimed physical transfer against finalized execution.
#[derive(Debug, Error)]
pub enum FinalizedAxtSourceTransferErrorV1 {
    /// The original finalized-history read is unfinished because its local resources are occupied.
    #[error("AXT finalized source history deferred: {0}")]
    Deferred(crate::execution_attempt::ExecutionDeferred),
    /// The claim is structurally malformed or its height cannot be indexed.
    #[error("AXT source transfer claim has invalid coordinates or digests")]
    InvalidClaim,
    /// Canonical history, its finality, or its executed body was unavailable or invalid.
    #[error("AXT finalized source carrier is unavailable or invalid")]
    FinalizedCarrier,
    /// Network, height, header, ordered inputs or executing data space differ.
    #[error("AXT source anchor differs from the authenticated execution block")]
    SourceAnchor,
    /// Submitted quorum, signed availability or incumbent committee differs from the anchor.
    #[error("AXT certificate evidence differs from the signed anchor")]
    CertificateBinding,
    /// The claimed complete State roots differ from the original certified execution.
    #[error("AXT source roots differ from the certified complete World roots")]
    StateRoots,
    /// Native source receipts require the signed service and matching write opening.
    #[error("AXT source transaction receipt is absent or invalid")]
    SourceReceipt,
    /// The supplied ordinary statement is absent or differs from the source effects.
    #[error("AXT quantity effects differ from the certified ordinary writes")]
    OrdinaryEffects,
    /// The proof does not bind the source, transfer, receipt and public inputs.
    #[error("AXT proof does not verify against the committed execution")]
    SourceProof,
    /// The claimed source transaction is absent from the canonical input position.
    #[error("AXT source execution differs from the finalized input")]
    SourceExecution,
    /// One execution-call identity occurs more than once in the finalized block.
    #[error("AXT source execution is not unique in the finalized block")]
    DuplicateSourceExecution,
    /// The exact source input did not execute successfully.
    #[error("AXT finalized source execution was rejected")]
    RejectedExecution,
    /// No retained transfer transcripts belong to the source execution.
    #[error("AXT finalized source transfer transcripts are absent")]
    MissingTranscripts,
    /// A retained transcript is miskeyed or exceeds the V1 transfer bound.
    #[error("AXT finalized source transfer transcript inventory is invalid")]
    InvalidTranscripts,
    /// The claimed transcript, delta, and pair ordinal do not select one transfer.
    #[error("AXT finalized source transfer coordinate differs from the claim")]
    TransferCoordinate,
    /// The transfer at the selected physical coordinate has different facts.
    #[error("AXT finalized source transfer facts differ from the claim")]
    TransferFacts,
}

fn proof_error(error: fastpq_prover::Error) -> FinalizedAxtSourceTransferErrorV1 {
    use FinalizedAxtSourceTransferErrorV1 as Error;
    use fastpq_prover::Error as Proof;
    match error {
        Proof::AllocationAdmission(original)
        | Proof::AllocationBacking(iroha_allocation::PrepaidBufferError::Allocation(
            iroha_allocation::ChargedBufferError::Admission(original),
        )) => Error::Deferred(original.into()),
        Proof::LocalAllocationUnavailable { .. }
        | Proof::AllocationBacking(_)
        | Proof::AllocationReservation(_)
        | Proof::AllocationForeignPool => {
            Error::Deferred(ivm::error::ExecutionDeferral::AllocationUnavailable.into())
        }
        _ => Error::SourceProof,
    }
}

/// Resolve only within the current, continuously active incarnation.
/// Never consult a node's particular set of QC signers for this decision.
fn source_height(
    state: &impl StateReadOnly,
    anchor: &AxtFinalizedSpendAnchorV1,
) -> Result<NonZeroUsize, FinalizedAxtSourceTransferErrorV1> {
    use FinalizedAxtSourceTransferErrorV1 as Error;
    anchor.validate().map_err(|_| Error::InvalidClaim)?;
    let height = usize::try_from(anchor.finalized_height)
        .ok()
        .and_then(NonZeroUsize::new)
        .ok_or(Error::InvalidClaim)?;
    if state.network_id() != &anchor.network_id
        || state.block_hashes().get(height.get() - 1) != Some(&anchor.block_header_hash)
        || state.lane_incarnation_at_height(anchor.lane_id, anchor.finalized_height)
            != Some(anchor.lane_incarnation)
        || consensus_lane_dataspace_at_height(
            anchor.lane_id,
            state.nexus(),
            anchor.finalized_height,
        ) != Some(anchor.dataspace_id)
    {
        return Err(Error::SourceAnchor);
    }
    Ok(height)
}

impl super::StateBlock<'_> {
    /// Check the immutable source selector again during block admission.
    pub(crate) fn check_axt_source_selector_v1(
        &self,
        anchor: &AxtFinalizedSpendAnchorV1,
    ) -> Result<(), FinalizedAxtSourceTransferErrorV1> {
        if anchor.finalized_height >= self._curr_block.height().get() {
            return Err(FinalizedAxtSourceTransferErrorV1::SourceAnchor);
        }
        source_height(self, anchor).map(|_| ())
    }
}

impl StateTransaction<'_, '_> {
    /// Check the source selector against the same transaction view as issuer authority.
    /// This never grants authority to consume a receipt or reserve either replay key.
    pub(crate) fn check_axt_source_selector_v1(
        &self,
        anchor: &AxtFinalizedSpendAnchorV1,
    ) -> Result<(), FinalizedAxtSourceTransferErrorV1> {
        if anchor.finalized_height >= self.block_height() {
            return Err(FinalizedAxtSourceTransferErrorV1::SourceAnchor);
        }
        source_height(self, anchor).map(|_| ())
    }
}

impl State {
    /// Compare an issuer claim to a Network input, outcome and transfer in an
    /// already authenticated canonical source block. This function never reads
    /// node-local history. The caller owns authentication of the network, physical
    /// lane incarnation, QC, DA, State roots, effect receipt, proof and issuer.
    ///
    /// # Errors
    /// Rejects inconsistent claims, mismatched canonical inputs, failed execution
    /// and substitution of another transfer, asset, participant or amount.
    pub(crate) fn verify_axt_source_transfer_in_block_v1(
        block: &SignedBlock,
        spend: &AxtAnchoredSpendV1,
    ) -> Result<(), FinalizedAxtSourceTransferErrorV1> {
        use FinalizedAxtSourceTransferErrorV1 as Error;
        let draft = &spend.draft;
        let anchor = &spend.authorization.anchor;
        ivm_abi::axt::validate_model_remote_spend_intent(&draft.intent)
            .map_err(|_| Error::InvalidClaim)?;
        spend.issuer_payload_v1().map_err(|_| Error::InvalidClaim)?;
        if block.header().height().get() != anchor.finalized_height
            || block.hash() != anchor.block_header_hash
            || axt_ordered_transaction_slice_digest_v1(block.external_entrypoints_slice())
                .map_err(|_| Error::SourceAnchor)?
                != anchor.transaction_set_digest
        {
            return Err(Error::SourceAnchor);
        }
        let index = draft.source_occurrence.source_tx_index as usize;
        let input = block
            .network_entrypoint_at(index)
            .ok_or(Error::SourceExecution)?;
        let context = block.execution_context().ok_or(Error::SourceAnchor)?;
        // These rows identify native ordering. Physical policy lanes have their
        // own IDs, but their data space must match the native execution route.
        if !context.has_current_version()
            || block.header().execution_context_hash() != Some(HashOf::new(context))
            || context.external.len() != block.network_entrypoint_count()
            || context.external[index].entrypoint_hash != input.hash()
            || context.external[index].dataspace_id != anchor.dataspace_id
        {
            return Err(Error::SourceAnchor);
        }
        let fact = Self::axt_source_transfer_in_block(block, &draft.source_occurrence)?;
        let op = &draft.intent.op;
        if op.asset_definition_id != fact.transfer.asset_definition
            || op.from != fact.transfer.from_account.to_string()
            || op.to != fact.transfer.to_account.to_string()
            || op.amount.as_ref() != Some(&fact.transfer.amount)
        {
            return Err(Error::TransferFacts);
        }
        Ok(())
    }

    /// Authenticate the native result before interpreting any submitted effects.
    pub(super) fn authenticated_axt_execution(
        &self,
        spend: &AxtAnchoredSpendV1,
        witness: &CommitCertificate,
        max_work: u64,
        max_bytes: u64,
    ) -> Result<crate::sumeragi::certified_chain::CommittedBlock, FinalizedAxtSourceTransferErrorV1>
    {
        Self::authenticated_axt_execution_in(&self.view(), spend, witness, max_work, max_bytes)
    }

    fn authenticated_axt_execution_in(
        view: &impl StateReadOnly,
        spend: &AxtAnchoredSpendV1,
        witness: &CommitCertificate,
        mut max_work: u64,
        mut max_bytes: u64,
    ) -> Result<crate::sumeragi::certified_chain::CommittedBlock, FinalizedAxtSourceTransferErrorV1>
    {
        use crate::{
            execution_attempt::ExecutionAttemptError, sumeragi::certified_chain::CertifiedChain,
        };
        use FinalizedAxtSourceTransferErrorV1 as Error;
        use iroha_data_model::query::error::QueryExecutionFail;
        let anchor = &spend.authorization.anchor;
        let height = source_height(view, anchor)?;
        if height.get() <= 1 {
            return Err(Error::SourceAnchor);
        }
        let proof = spend.draft.proof.as_ref().ok_or(Error::InvalidClaim)?;
        if crate::fastpq::axt_proof_payload_exceeds_decode_limit(&proof.payload) {
            return Err(Error::SourceProof);
        }
        let capacity = || {
            ExecutionAttemptError::<QueryExecutionFail>::Deferred(
                ivm::error::ExecutionDeferral::CanonicalHistoryCapacity.into(),
            )
        };
        let source_error = |error| match error {
            ExecutionAttemptError::Deferred(original) => Error::Deferred(original),
            ExecutionAttemptError::Rejected(_) => Error::FinalizedCarrier,
        };
        let mut admit = |work, bytes| {
            max_work = max_work.checked_sub(work).ok_or_else(capacity)?;
            max_bytes = max_bytes.checked_sub(bytes).ok_or_else(capacity)?;
            Ok(())
        };
        admit(1, witness.payload_len() as u64).map_err(source_error)?;
        if Hash::new(witness.commit_qc()) != anchor.quorum_certificate_digest
            || Hash::new(witness.availability()) != anchor.da_manifest_digest
        {
            return Err(Error::CertificateBinding);
        }
        let reader = CertifiedChain::new_with_source_admission(view, &mut admit).map_err(
            |error| match error {
                ExecutionAttemptError::Deferred(original) => Error::Deferred(original),
                ExecutionAttemptError::Rejected(_) => Error::Deferred(
                    ivm::error::ExecutionDeferral::CanonicalHistoryUnavailable.into(),
                ),
            },
        )?;
        let committed = reader
            .witnessed_execution(height, witness, &mut admit)
            .map_err(source_error)?;
        let rows = committed
            .block()
            .network_entrypoint_count()
            .max(committed.block().execution_outputs().len())
            .max(1);
        admit(rows as u64, 0).map_err(source_error)?;
        let epoch_id = committed
            .commitment()
            .schedule
            .current
            .context_id()
            .map_err(|_| Error::FinalizedCarrier)?;
        if anchor.committee_digest.as_ref() != &epoch_id {
            return Err(Error::CertificateBinding);
        }
        drop(reader);
        let execution = &committed.commitment().execution;
        if execution.parent_world_state_root != anchor.pre_state_root
            || execution.world_state_root != anchor.post_state_root
        {
            return Err(Error::StateRoots);
        }
        Self::verify_axt_source_transfer_in_block_v1(committed.block(), spend)?;
        Ok(committed)
    }

    /// Verify one complete public transfer statement against the native execution,
    /// submitted certificate, ordinary-write opening and ordered quantity effects.
    /// Callers bound witness decoding. The cumulative read limits cover the
    /// certificate and native source frames and execution rows. This diagnostic
    /// cannot authorize a spend without an authenticated transaction State
    /// receipt and current issuer authority.
    ///
    /// # Errors
    /// Rejects invalid finality, different World roots, incorrect ordered
    /// effects, transfer substitution or an invalid proof. Local capacity
    /// refusal retains its release owner.
    pub fn verify_finalized_axt_transfer_claim_v1(
        &self,
        spend: &AxtAnchoredSpendV1,
        witness: &CommitCertificate,
        opening: &FastpqOrdinarySourceStatementOpeningV1,
        effects: &FastpqExecutionEffectsV1,
        max_work: u64,
        max_bytes: u64,
    ) -> Result<(), FinalizedAxtSourceTransferErrorV1> {
        let committed = self.authenticated_axt_execution(spend, witness, max_work, max_bytes)?;
        Self::check_axt_quantity_claim(
            &committed,
            spend,
            opening,
            effects,
            self.ivm_execution_budget(),
        )
    }

    fn check_axt_quantity_claim(
        committed: &crate::sumeragi::certified_chain::CommittedBlock,
        spend: &AxtAnchoredSpendV1,
        opening: &FastpqOrdinarySourceStatementOpeningV1,
        effects: &FastpqExecutionEffectsV1,
        budget: iroha_allocation::AllocationBudget,
    ) -> Result<(), FinalizedAxtSourceTransferErrorV1> {
        use crate::execution_attempt::{ExecutionAttemptError, canonical_decode_attempt_error};
        use FinalizedAxtSourceTransferErrorV1 as Error;
        use fastpq_prover::gadgets::public_transfer_statement::{
            PublicTransferLimits, TransferSmtBuildLimits,
        };
        let block = committed.block();
        let anchor = &spend.authorization.anchor;
        let proof = spend.draft.proof.as_ref().ok_or(Error::InvalidClaim)?;
        if !ordinary::verify_ordinary_source(
            block,
            spend,
            committed.commitment().execution.ordinary_writes_root,
            opening,
            effects,
        ) {
            return Err(Error::OrdinaryEffects);
        }
        // The signed receipt binds the two complete World roots. D7 binds
        // the quantity tape. Rebuild every row and both inner balance roots
        // before reading the prover's statement.
        let leaf = &opening.leaf;
        let transcripts = block
            .fastpq_transcripts()
            .get(&leaf.entry_hash)
            .ok_or(Error::MissingTranscripts)?;
        let updates = transcripts
            .iter()
            .try_fold(0usize, |sum, transcript| {
                sum.checked_add(transcript.deltas.len().checked_mul(2)?)
            })
            .ok_or(Error::InvalidTranscripts)?;
        let limits =
            TransferSmtBuildLimits::for_update_limit(updates).ok_or(Error::InvalidTranscripts)?;
        let bytes = limits
            .allocation_bytes(updates, updates)
            .map_err(proof_error)?;
        let mut reservation = budget
            .try_reserve_bytes(bytes)
            .map_err(|original| Error::Deferred(original.into()))?;
        let expected = crate::fastpq::quantity_statement_from_finalized_transcripts(
            FastpqPublicInputs {
                dsid: crate::fastpq::dataspace_id_bytes(leaf.dataspace_id),
                slot: leaf.slot,
                perm_root: leaf.perm_root,
                tx_set_hash: leaf.tx_set_hash,
                // Nonempty transcript materialization computes both roots.
                old_root: [0; 32],
                new_root: [0; 32],
            },
            transcripts,
            PublicTransferLimits::default(),
            limits,
            &budget,
            &mut reservation,
        )
        .map_err(proof_error)?;
        let (expected, paths) = expected.into_parts();
        drop(paths);
        drop(reservation);
        let envelope = norito::core::classify_decode_attempt(|| {
            norito::decode_canonical::<AxtProofEnvelope>(&proof.payload)
        })
        .map_err(|error| {
            match canonical_decode_attempt_error(error, |_| Error::SourceProof) {
                ExecutionAttemptError::Deferred(original) => Error::Deferred(original),
                ExecutionAttemptError::Rejected(error) => error,
            }
        })?;
        fastpq_prover::verify_axt_proof_envelope_against_anchor_and_claimed_source_v1(
            &envelope,
            proof.expiry_slot,
            anchor,
            committed.block().external_entrypoints_slice(),
            &spend.draft.source_receipt,
            &spend.draft.source_occurrence,
            &expected,
        )
        .map_err(proof_error)?;
        Ok(())
    }

    #[cfg(test)]
    fn axt_source_carrier(
        &self,
        finalized_height: u64,
        max_work: u64,
        max_bytes: u64,
    ) -> Result<FinalizedExecutionCarrier, FinalizedAxtSourceTransferErrorV1> {
        let height = usize::try_from(finalized_height)
            .ok()
            .and_then(NonZeroUsize::new)
            .ok_or(FinalizedAxtSourceTransferErrorV1::InvalidClaim)?;
        self.read_finalized_execution_carrier(height, max_work, max_bytes)
            .map_err(|error| match error {
                crate::execution_attempt::ExecutionAttemptError::Deferred(original) => {
                    FinalizedAxtSourceTransferErrorV1::Deferred(original)
                }
                crate::execution_attempt::ExecutionAttemptError::Rejected(_) => {
                    FinalizedAxtSourceTransferErrorV1::FinalizedCarrier
                }
            })
    }

    /// Isolate the carrier and occurrence for tests that have no issuer claim.
    #[cfg(test)]
    pub(super) fn resolve_finalized_axt_source_transfer_v1(
        &self,
        finalized_height: u64,
        claimed: &AxtSourceTransferOccurrenceV1,
        max_work: u64,
        max_bytes: u64,
    ) -> Result<FinalizedAxtSourceTransferFactV1, FinalizedAxtSourceTransferErrorV1> {
        claimed
            .validate()
            .map_err(|_| FinalizedAxtSourceTransferErrorV1::InvalidClaim)?;
        let carrier = self.axt_source_carrier(finalized_height, max_work, max_bytes)?;
        Self::axt_source_transfer_in_block(carrier.block(), claimed)
    }

    fn axt_source_transfer_in_block(
        block: &SignedBlock,
        claimed: &AxtSourceTransferOccurrenceV1,
    ) -> Result<FinalizedAxtSourceTransferFactV1, FinalizedAxtSourceTransferErrorV1> {
        let source = block
            .network_entrypoint_at(claimed.source_tx_index as usize)
            .ok_or(FinalizedAxtSourceTransferErrorV1::SourceExecution)?;
        let source_hash = source.execution_call_hash();
        if source_hash.as_ref() != &claimed.source_tx_commitment {
            return Err(FinalizedAxtSourceTransferErrorV1::SourceExecution);
        }
        if block
            .network_entrypoints()
            .filter(|entry| entry.execution_call_hash() == source_hash)
            .take(2)
            .count()
            != 1
        {
            return Err(FinalizedAxtSourceTransferErrorV1::DuplicateSourceExecution);
        }
        let (_, output) = block
            .network_execution_output_at(claimed.source_tx_index)
            .ok_or(FinalizedAxtSourceTransferErrorV1::SourceExecution)?;
        if !output.result().is_ok() {
            return Err(FinalizedAxtSourceTransferErrorV1::RejectedExecution);
        }
        let source_hash = Hash::from(source_hash);
        let transcripts = block
            .fastpq_transcripts()
            .get(&source_hash)
            .ok_or(FinalizedAxtSourceTransferErrorV1::MissingTranscripts)?;
        let mut pair_ordinal = 0_usize;
        let mut selected = None;
        for (transcript_index, transcript) in transcripts.iter().enumerate() {
            if transcript.batch_hash != source_hash {
                return Err(FinalizedAxtSourceTransferErrorV1::InvalidTranscripts);
            }
            for (delta_index, delta) in transcript.deltas.iter().enumerate() {
                if pair_ordinal >= MAX_REMOTE_SPEND_INTENT_COMMITMENTS_V1 {
                    return Err(FinalizedAxtSourceTransferErrorV1::InvalidTranscripts);
                }
                if transcript_index == claimed.transcript_index as usize
                    && delta_index == claimed.delta_index as usize
                {
                    if pair_ordinal != claimed.pair_ordinal as usize {
                        return Err(FinalizedAxtSourceTransferErrorV1::TransferCoordinate);
                    }
                    let public_delta = FastpqPublicTransferDeltaV1::from(delta);
                    if axt_source_transfer_digest_v1(&public_delta) != claimed.transfer_digest {
                        return Err(FinalizedAxtSourceTransferErrorV1::TransferFacts);
                    }
                    selected = Some(public_delta);
                }
                pair_ordinal += 1;
            }
        }
        Ok(FinalizedAxtSourceTransferFactV1 {
            transfer: selected.ok_or(FinalizedAxtSourceTransferErrorV1::TransferCoordinate)?,
            height: block.header().height().get(),
            block_header_hash: block.hash(),
            source_tx_commitment: claimed.source_tx_commitment,
            source_tx_index: claimed.source_tx_index,
            transcript_index: claimed.transcript_index,
            delta_index: claimed.delta_index,
            pair_ordinal: claimed.pair_ordinal,
            transfer_digest: claimed.transfer_digest,
        })
    }
}

/// The signed call owns the evidence bytes. Each inner decoder also has
/// explicit allocation and nesting bounds.
fn decode_source_evidence(
    bytes: &[u8],
) -> Result<AxtSourceEvidenceV1, FinalizedAxtSourceTransferErrorV1> {
    use super::MAX_AXT_SPEND_FRAME_BYTES_V1 as MAX;
    use crate::execution_attempt::ExecutionAttemptError;
    use FinalizedAxtSourceTransferErrorV1 as Error;
    if bytes.is_empty() || bytes.len() > MAX {
        return Err(Error::SourceReceipt);
    }
    norito::core::classify_decode_attempt(|| {
        norito::decode_canonical_with_limits(
            bytes,
            norito::DecodeLimits::new(MAX, 2 * MAX, 4 * MAX, 16 * MAX, 64),
        )
    })
    .map_err(|error| {
        match crate::execution_attempt::canonical_decode_attempt_error(error, |_| {
            Error::SourceReceipt
        }) {
            ExecutionAttemptError::Deferred(reason) => Error::Deferred(reason),
            ExecutionAttemptError::Rejected(error) => error,
        }
    })
}

impl StateTransaction<'_, '_> {
    /// Authenticate against this invocation's committed predecessor. Never
    /// acquire a second State view while holding the execution overlay.
    fn verify_axt_source_v1<'a>(
        &self,
        spend: &'a AxtAnchoredSpendV1,
    ) -> Result<VerifiedAxtSourceV1<'a>, FinalizedAxtSourceTransferErrorV1> {
        self.check_axt_source_selector_v1(&spend.authorization.anchor)?;
        State::check_axt_source_proof_v1(self, spend)?;
        Ok(VerifiedAxtSourceV1 { spend })
    }
}

impl State {
    /// Read-only proof verification against the pinned execution snapshot.
    /// This returns no spend token. Only the executing transaction can bind
    /// this check to the signed invocation, recheck the issuer and publish.
    pub(crate) fn check_axt_source_proof_v1(
        view: &impl StateReadOnly,
        spend: &AxtAnchoredSpendV1,
    ) -> Result<(), FinalizedAxtSourceTransferErrorV1> {
        use super::WorldReadOnly;
        use FinalizedAxtSourceTransferErrorV1 as Error;
        use iroha_data_model::nexus::{
            MAX_AXT_FINALIZED_TRANSACTION_WIRE_BYTES_V1, verify_axt_source_receipt_opening_v1,
        };
        let anchor = &spend.authorization.anchor;
        let selection = view.world().runtime_selection();
        if !crate::runtime::keyed_state::selected(selection)
            || !iroha_data_model::runtime::axt_source_receipts::selected(
                selection,
                &crate::runtime::change_set::PublishedDefinitions(
                    view.world().runtime_definitions(),
                ),
            )
            .map_err(|_| Error::SourceReceipt)?
        {
            return Err(Error::SourceReceipt);
        }
        let evidence = decode_source_evidence(&spend.source_evidence)?;
        // Allow exactly the ancestry interval, genesis, parent and certificate.
        // Every admitted execution row occupies at least one wire byte.
        let frames = (view.block_hashes().len() as u64)
            .checked_sub(anchor.finalized_height)
            .and_then(|count| count.checked_add(4))
            .ok_or(Error::SourceAnchor)?;
        let committed = State::authenticated_axt_execution_in(
            view,
            spend,
            &evidence.certificate,
            frames.saturating_add(MAX_AXT_FINALIZED_TRANSACTION_WIRE_BYTES_V1),
            frames.saturating_mul(MAX_AXT_FINALIZED_TRANSACTION_WIRE_BYTES_V1),
        )?;
        if !verify_axt_source_receipt_opening_v1(
            &spend.draft.source_receipt,
            spend.draft.source_occurrence.source_tx_index,
            committed.commitment().execution.ordinary_writes_root,
            &evidence.receipt_siblings,
        ) {
            return Err(Error::SourceReceipt);
        }
        State::check_axt_quantity_claim(
            &committed,
            spend,
            &evidence.opening,
            &evidence.effects,
            view.execution_budget(),
        )?;
        Ok(())
    }
}

impl StateTransaction<'_, '_> {
    /// Authenticate the exact records to append, then consume the issuer
    /// projection and all matching sources together. Reserve capacity before
    /// the first journal mutation so no fallible append follows publication.
    pub(crate) fn record_axt_invocation_v1(
        &mut self,
        records: Vec<iroha_data_model::nexus::AxtEnvelopeRecord>,
        projected: super::axt_spend_issuer::AxtSpendProjectionV1<'_>,
    ) -> Result<(), crate::execution_attempt::ExecutionAttemptError<iroha_data_model::ValidationFail>>
    {
        use crate::execution_attempt::ExecutionAttemptError;
        use iroha_data_model::ValidationFail;
        let allocation = |_| {
            ExecutionAttemptError::<ValidationFail>::Deferred(
                ivm::error::ExecutionDeferral::AllocationUnavailable.into(),
            )
        };
        self.pending_axt_envelopes
            .try_reserve(records.len())
            .map_err(allocation)?;
        let mut sources = Vec::new();
        for record in &records {
            if record.spends.is_empty() {
                continue;
            }
            crate::block::valid::check_axt_spend_claims(&record.spends).map_err(|error| {
                crate::execution_attempt::vm_attempt_error(error, |_| {
                    ValidationFail::NotPermitted(
                        "AXT proof claims differ from the staged spends".into(),
                    )
                })
            })?;
            sources
                .try_reserve(record.spends.len())
                .map_err(allocation)?;
            for spend in &record.spends {
                if record
                    .proofs
                    .iter()
                    .any(|fragment| fragment.dsid == spend.draft.intent.asset_dsid)
                    || spend.draft.handle.axt_binding != record.binding
                    || record.commit_height != self.block_height()
                    || record.lane
                        != self
                            .current_lane_id
                            .unwrap_or_else(|| iroha_model_base::topology::LaneId::new(0))
                {
                    return Err(ValidationFail::NotPermitted(
                        "AXT invocation record differs from execution".into(),
                    )
                    .into());
                }
                let source = self
                    .verify_axt_source_v1(spend)
                    .map_err(|error| match error {
                        FinalizedAxtSourceTransferErrorV1::Deferred(reason) => {
                            ExecutionAttemptError::Deferred(reason)
                        }
                        error => ExecutionAttemptError::Rejected(ValidationFail::NotPermitted(
                            error.to_string(),
                        )),
                    })?;
                sources.push(source);
            }
        }
        self.publish_verified_axt_spends_v1(projected, &sources)?;
        drop(sources);
        self.pending_axt_envelopes.extend(records);
        Ok(())
    }
}
