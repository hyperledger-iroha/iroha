//! Issuer-side AXT evidence from the certified native prefix and durable execution archive.

use super::{
    ChargedBufferError, FastpqEffectsDecodeError, NativeContextArchiveError,
    NativeFastpqSourceRead, SourceContents, SourceReadError, SourceReadLimits,
    ordinary_writes::WriteDecodeError,
};
use crate::{
    execution_attempt::{
        ExecutionAttemptError, canonical_decode_deferral, kura_read_attempt_error,
    },
    fastpq::{
        AxtTransferEvidenceV1, FastpqSourceOpeningBuildLimits,
        fastpq_ordinary_source_statement_opening_v1,
    },
    state::{FinalizedAxtSourceTransferErrorV1 as Error, MAX_AXT_SPEND_FRAME_BYTES_V1, State},
    sumeragi::certified_chain::{
        NativeExecutionReadError, NativeExecutionReadLimits, read_authenticated_execution,
    },
};
use fastpq_prover::gadgets::public_transfer_statement::{
    PublicTransferLimits, execution_effect::ExecutionEffectLimits,
};
use iroha_allocation::{AllocatorRefusal, PrepaidBufferError};
use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    fastpq::{FastpqExecutionEffectKindV1, FastpqSourceExecutionKindV1, FastpqSourceRouteV1},
    nexus::{
        AxtFinalizedSpendAnchorV1, AxtSourceEvidenceV1, MAX_AXT_FINALIZED_TRANSACTIONS_V1,
        MAX_REMOTE_SPEND_INTENT_COMMITMENTS_V1, axt_ordered_transaction_slice_digest_v1,
        axt_source_receipt_opening_v1, verify_axt_source_receipt_opening_v1,
    },
    sumeragi_finality::NativeLaneStateProofError,
};

impl State {
    /// Open the authenticated receipt and complete quantity effects for one successful
    /// Network transfer call, including the exact committee certificate to carry with it and
    /// the original transfer transcripts.
    ///
    /// This local, off-chain operation is for a trusted issuer with access to this State.
    /// The selected input's full quantity effects can include other transfers and fees.
    /// Keep the result within the authorized disclosure boundary of that input.
    /// The archive witness and unrelated inputs never leave the reader. The result
    /// grants no spend authority and performs no signing or consensus writes.
    ///
    /// `source_call` is the execution-call hash at the Network input position. The
    /// source block and wire byte limits cover the certified prefix from signed
    /// genesis. Archive reads use Kura's storage ceilings and the State execution
    /// pool. The opening limits additionally bound the ordinary writes and inventory.
    ///
    /// # Errors
    /// Rejects missing or inconsistent history, absent or rejected calls, unavailable
    /// complete tapes, missing receipts, incorrect openings and exceeded work bounds.
    pub fn axt_transfer_evidence_v1(
        &self,
        finalized_height: u64,
        source_tx_index: u32,
        source_call: Hash,
        limits: FastpqSourceOpeningBuildLimits,
        max_source_blocks: u64,
        max_source_wire_bytes: u64,
    ) -> Result<AxtTransferEvidenceV1, Error> {
        if finalized_height < 2
            || finalized_height > max_source_blocks
            || max_source_wire_bytes == 0
            || source_tx_index as usize >= MAX_AXT_FINALIZED_TRANSACTIONS_V1
        {
            return Err(Error::InvalidClaim);
        }
        let height = usize::try_from(finalized_height).map_err(|_| Error::InvalidClaim)?;
        let hashes = self
            .try_published_block_hashes()
            .map_err(|_| Error::FinalizedCarrier)?;
        let hash = *hashes.get(height - 1).ok_or(Error::FinalizedCarrier)?;
        let wire_len = self
            .kura()
            .native_frame_read(finalized_height, hash)
            .map_err(storage_error)?
            .ok_or(Error::FinalizedCarrier)?
            .wire_len();
        let pool = self.ivm_execution_budget();
        let native = read_authenticated_execution(
            self.kura(),
            self.chain_id_ref(),
            *self.network_id_ref(),
            &hashes,
            finalized_height,
            NativeExecutionReadLimits {
                admitted_target_wire_bytes: wire_len,
                max_source_blocks,
                max_source_wire_bytes,
                max_frame_wire_bytes: crate::kura::STRICT_INIT_MAX_BLOCK_BYTES,
            },
            &pool,
        )
        .map_err(|error| match error {
            NativeExecutionReadError::Deferred(original) => Error::Deferred(original),
            _ => Error::FinalizedCarrier,
        })?
        .authority;
        drop(hashes);
        let block = native.block();
        let input = block
            .network_entrypoint_at(source_tx_index as usize)
            .ok_or(Error::SourceExecution)?;
        if block.network_entrypoint_count() > MAX_AXT_FINALIZED_TRANSACTIONS_V1
            || Hash::from(input.execution_call_hash()) != source_call
        {
            return Err(Error::SourceExecution);
        }
        let (_, output) = block
            .network_execution_output_at(source_tx_index)
            .ok_or(Error::SourceExecution)?;
        if output.result().is_err() {
            return Err(Error::RejectedExecution);
        }
        if !block.fastpq_transcripts().contains_key(&source_call) {
            return Err(Error::MissingTranscripts);
        }
        let mut read = NativeFastpqSourceRead::new(
            self.kura_handle(),
            native,
            pool,
            SourceReadLimits {
                max_entries: limits.max_executed_entries,
                max_statements: limits.max_statements,
                max_effects_per_statement: ExecutionEffectLimits::default().max_effects,
            },
        );
        let result = read.axt_transfer_evidence(source_tx_index, source_call, limits)?;
        if self.committed_block_hash_at_height(finalized_height) != Some(hash) {
            return Err(Error::FinalizedCarrier);
        }
        Ok(result)
    }
}

impl NativeFastpqSourceRead {
    // Use the exact witness retained by this read. A second read's witness, a
    // supplied certificate or a caller's proposed root cannot be substituted.
    fn axt_transfer_evidence(
        &mut self,
        index: u32,
        call: Hash,
        limits: FastpqSourceOpeningBuildLimits,
    ) -> Result<AxtTransferEvidenceV1, Error> {
        let source = loop {
            if let Some(source) = self.poll().map_err(source_error)? {
                break source;
            }
        };
        let SourceContents::Complete(record) = &source.contents else {
            return Err(Error::OrdinaryEffects);
        };
        let committed = source.native().committed();
        let block = committed.block();
        let certificate = block
            .commit_certificate()
            .ok_or(Error::CertificateBinding)?;
        let input = block
            .network_entrypoint_at(index as usize)
            .ok_or(Error::SourceExecution)?;
        let context = block.execution_context().ok_or(Error::SourceAnchor)?;
        let entries = record.entries.as_slice();
        let entry = entries.get(index as usize).ok_or(Error::OrdinaryEffects)?;
        if !context.has_current_version()
            || block.header().execution_context_hash() != Some(HashOf::new(context))
            || context.external.len() != block.network_entrypoint_count()
            || context.external[index as usize].entrypoint_hash != input.hash()
            || context.external[index as usize].dataspace_id != entry.dataspace_id
            || entry.execution_kind != FastpqSourceExecutionKindV1::ExecutionCall
            || entry.entry_hash != call
        {
            return Err(Error::SourceExecution);
        }
        if entries
            .iter()
            .filter(|entry| entry.entry_hash == call)
            .take(2)
            .count()
            != 1
        {
            return Err(Error::DuplicateSourceExecution);
        }
        let FastpqSourceRouteV1::Lane(route) = entry.route else {
            return Err(Error::SourceAnchor);
        };
        // The D7 entry is indexed by Network input. Leading governance outputs
        // have no call and earlier inputs can have an empty quantity tape.
        let statement = source
            .leaves()
            .iter()
            .position(|leaf| leaf.entry_index == index && leaf.entry_hash == call)
            .ok_or(Error::OrdinaryEffects)?;
        let (effects, leaf) = source.entry(statement).ok_or(Error::OrdinaryEffects)?;
        let transcripts = block
            .fastpq_transcripts()
            .get(&call)
            .ok_or(Error::MissingTranscripts)?;
        let transfer_limits = PublicTransferLimits::default();
        if transcripts.is_empty() || transcripts.len() > transfer_limits.max_transcripts {
            return Err(Error::InvalidTranscripts);
        }
        let mut count = 0_usize;
        for transcript in transcripts {
            if transcript.batch_hash != call || transcript.deltas.is_empty() {
                return Err(Error::InvalidTranscripts);
            }
            count = count
                .checked_add(transcript.deltas.len())
                .ok_or(Error::InvalidTranscripts)?;
        }
        if count
            > transfer_limits
                .max_deltas
                .min(MAX_REMOTE_SPEND_INTENT_COMMITMENTS_V1)
            || count
                != effects
                    .effects
                    .iter()
                    .filter(|effect| {
                        matches!(&effect.kind, FastpqExecutionEffectKindV1::Transfer(_))
                    })
                    .count()
        {
            return Err(Error::InvalidTranscripts);
        }
        let result = committed.commitment();
        let network_id = result.schedule.current.network_id;
        let anchor = AxtFinalizedSpendAnchorV1 {
            network_id,
            genesis_hash: *network_id.as_bytes(),
            dataspace_id: entry.dataspace_id,
            lane_id: route.lane_id,
            lane_incarnation: route.lane_incarnation,
            finalized_height: committed.height(),
            block_header_hash: block.hash(),
            quorum_certificate_digest: Hash::new(certificate.commit_qc()),
            committee_digest: Hash::prehashed(
                result
                    .schedule
                    .current
                    .context_id()
                    .map_err(|_| Error::CertificateBinding)?,
            ),
            pre_state_root: result.execution.parent_world_state_root,
            post_state_root: result.execution.world_state_root,
            transaction_set_digest: axt_ordered_transaction_slice_digest_v1(
                block.external_entrypoints_slice(),
            )
            .map_err(|_| Error::SourceAnchor)?,
            da_manifest_digest: Hash::new(certificate.availability()),
        };
        anchor.validate().map_err(|_| Error::SourceAnchor)?;
        if leaf.tx_set_hash != *anchor.transaction_set_digest.as_ref() {
            return Err(Error::SourceAnchor);
        }
        let witness = self
            .context_witness
            .as_ref()
            .ok_or(Error::SourceReceipt)?
            .get();
        let (opening, root) = fastpq_ordinary_source_statement_opening_v1(
            witness,
            record.manifest.source,
            entries,
            source.leaves(),
            leaf.statement_index,
            limits,
        )
        .map_err(|_| Error::OrdinaryEffects)?;
        if root != result.execution.ordinary_writes_root || opening.leaf != *leaf {
            return Err(Error::OrdinaryEffects);
        }
        let (receipt, receipt_siblings) = axt_source_receipt_opening_v1(
            witness,
            anchor.digest_v1(),
            index,
            limits.max_ordinary_writes,
            limits.max_ordinary_write_bytes,
        )
        .ok_or(Error::SourceReceipt)?;
        if receipt.source_tx_commitment != *call.as_ref()
            || !verify_axt_source_receipt_opening_v1(&receipt, index, root, &receipt_siblings)
        {
            return Err(Error::SourceReceipt);
        }
        // Measure the variable fields before creating their owned copies.
        let size = norito::canonical_frame_len(certificate)
            .map_err(|_| Error::CertificateBinding)?
            .checked_add(norito::canonical_frame_len(effects).map_err(|_| Error::OrdinaryEffects)?)
            .ok_or(Error::SourceReceipt)?;
        if size > MAX_AXT_SPEND_FRAME_BYTES_V1 {
            return Err(Error::SourceReceipt);
        }
        let evidence = AxtSourceEvidenceV1 {
            certificate: certificate.clone(),
            opening,
            effects: effects.clone(),
            receipt_siblings,
        };
        if norito::canonical_frame_len(&evidence).map_err(|_| Error::SourceReceipt)?
            > MAX_AXT_SPEND_FRAME_BYTES_V1
        {
            return Err(Error::SourceReceipt);
        }
        Ok(AxtTransferEvidenceV1 {
            anchor,
            receipt,
            evidence,
            transcripts: transcripts.clone(),
        })
    }
}

fn storage_error(error: crate::kura::Error) -> Error {
    match kura_read_attempt_error(error, |_| Error::FinalizedCarrier) {
        ExecutionAttemptError::Deferred(original) => Error::Deferred(original),
        ExecutionAttemptError::Rejected(error) => error,
    }
}

fn source_error(error: SourceReadError) -> Error {
    use NativeContextArchiveError as Archive;
    use NativeLaneStateProofError as Lane;
    use SourceReadError as Read;
    match error {
        Read::Allocation(original)
        | Read::Writes(WriteDecodeError::Admission(original))
        | Read::Archive(Archive::CaptureAdmission(original)) => Error::Deferred(original.into()),
        Read::Buffer(error)
        | Read::Writes(WriteDecodeError::Materialization(PrepaidBufferError::Allocation(error)))
        | Read::Effects(FastpqEffectsDecodeError::Allocation(error))
        | Read::Lane(Lane::Scratch(error))
        | Read::Archive(Archive::Proof(Lane::Scratch(error)) | Archive::Allocation(error)) => {
            match error {
                ChargedBufferError::Admission(original) => Error::Deferred(original.into()),
                original @ ChargedBufferError::Allocator { .. } => Error::Deferred(
                    AllocatorRefusal::try_from(original)
                        .expect("physical buffer refusal")
                        .into(),
                ),
            }
        }
        Read::Workspace(norito::core::PreparedDecodeScopeError::Allocation(
            original @ iroha_allocation::PrepaidSharedError::Allocator { .. },
        )) => Error::Deferred(
            AllocatorRefusal::try_from(original)
                .expect("physical control refusal")
                .into(),
        ),
        Read::Decode(error)
        | Read::Lane(Lane::Decode(error))
        | Read::Archive(Archive::Proof(Lane::Decode(error))) => {
            canonical_decode_deferral(&error).map_or(Error::OrdinaryEffects, Error::Deferred)
        }
        Read::Archive(Archive::Storage(error)) => storage_error(error),
        Read::Archive(_) => Error::FinalizedCarrier,
        _ => Error::OrdinaryEffects,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn axt_archive_preserves_storage_and_source_pool_refusals() {
        let pool = iroha_allocation::AllocationBudget::new(8);
        let occupied = pool.try_reserve_bytes(8).unwrap();
        let refusal = pool.try_reserve_bytes(1).unwrap_err();
        let storage = crate::kura::Error::NativeFrameAllocation(ChargedBufferError::Admission(
            refusal.clone(),
        ));
        let source = SourceReadError::Writes(WriteDecodeError::Admission(refusal.clone()));
        for error in [storage_error(storage), source_error(source)] {
            let Error::Deferred(original) = error else {
                panic!("local capacity must preserve the original refusal")
            };
            assert_eq!(original.allocation_refusal(), Some(&refusal));
        }
        drop(occupied);
    }
}
