//! Authenticate the entire predecessor archive and current native suffix in one
//! walk. F is the immutable foundation anchor. The archive ends at A, before
//! the final BLS vote H. The snapshot never selects a committee or decision.

use super::*;
use iroha_data_model::{
    NetworkId,
    block::consensus::SumeragiRootScope,
    sumeragi_finality::{
        CertifiedResultV1, ExecutionResultCommitment, FinalityReadError, FinalityValidator,
        SumeragiFinalityProof, VerifiedSumeragiBlock,
        pq::{TAIRA_CHAIN_ID_V1, TAIRA_NETWORK_ID_V1},
        taira_history::{TairaHistoryV1, TairaOriginV1},
    },
};

/// Only this module can provide an authenticated observation to committee recovery.
pub(in crate::state) struct TairaCertifiedBlock<'a> {
    header: &'a BlockHeader,
    commitment: &'a ExecutionResultCommitment,
}

impl TairaCertifiedBlock<'_> {
    pub(in crate::state) fn header(&self) -> &BlockHeader {
        self.header
    }

    pub(in crate::state) fn commitment(&self) -> &ExecutionResultCommitment {
        self.commitment
    }
}

impl From<ExecutionAttemptError<String>> for TipRestoreError {
    fn from(error: ExecutionAttemptError<String>) -> Self {
        match error {
            ExecutionAttemptError::Rejected(reason) => Self::History(reason),
            ExecutionAttemptError::Deferred(original) => Self::Deferred(original),
        }
    }
}

/// Preserve the original verifier refusal for both restoration and historical reads.
pub(crate) fn taira_proof_error(error: FinalityReadError) -> ExecutionAttemptError<String> {
    use crate::sumeragi::finality::ProofError;
    match ProofError::from(error) {
        ProofError::Deferred(original) => ExecutionAttemptError::Deferred(original),
        error => ExecutionAttemptError::Rejected(error.to_string()),
    }
}

fn decision(
    header: &BlockHeader,
    core_hash: [u8; 32],
    result: [u8; 32],
) -> NativeExecutionTipRecord {
    NativeExecutionTipRecord {
        root_scope: SumeragiRootScope::Global,
        height: header.height().get(),
        creation_time_ms: u64::try_from(header.creation_time().as_millis())
            .expect("original block time is a u64 millisecond value"),
        iroha_hash: header.hash(),
        core_hash,
        result,
    }
}

// Kura supplies the full current-format signed body, including its original
// certificate. Its embedded voter list is only a candidate. The contiguous
// reader compares it against the last certified successor schedule.
#[inline(never)]
fn current(
    walk: &mut TairaHistoryV1,
    kura: &Kura,
    budget: &AllocationBudget,
    height: usize,
    hash: HashOf<BlockHeader>,
) -> Result<VerifiedSumeragiBlock, TipRestoreError> {
    let index = core::num::NonZeroUsize::new(height).ok_or("invalid Taira height")?;
    let block = kura
        .get_block(index, budget)
        .map_err(|error| match error {
            ExecutionAttemptError::Deferred(original) => TipRestoreError::Deferred(original),
            ExecutionAttemptError::Rejected(error) => TipRestoreError::History(error.to_string()),
        })?
        .ok_or("Taira current suffix requires a full durable block")?;
    if block.hash() != hash || block.header().height().get() != height as u64 {
        return Err("Taira current block differs from its journal slot".into());
    }
    let boundary = kura
        .taira_encoding_boundary()
        .ok_or("missing Taira encoding pins")?;
    Ok(advance_taira_current(walk, boundary, &block)?)
}

/// Authenticate the original current body against the preceding certified schedule.
/// The caller must independently match this exact body to its selected journal slot.
#[inline(never)]
pub(crate) fn advance_taira_current(
    walk: &mut TairaHistoryV1,
    boundary: &iroha_data_model::sumeragi_finality::taira_history::TairaEncodingBoundaryV1,
    block: &iroha_data_model::block::SignedBlock,
) -> Result<VerifiedSumeragiBlock, ExecutionAttemptError<String>> {
    let certificate = block
        .commit_certificate()
        .ok_or("missing Taira current commit certificate")?;
    let candidate = CertifiedResultV1::decode(
        certificate.result_preimage(),
        SumeragiRootScope::Global.into(),
    )
    .map_err(|e| taira_proof_error(e.into()))?;
    let committee = candidate
        .commitment()
        .schedule
        .current
        .committee
        .iter()
        .map(|member| FinalityValidator {
            public_key: member.validator.public_key().clone(),
            proof_of_possession: member.proof_of_possession.clone(),
        })
        .collect();
    let proof = SumeragiFinalityProof {
        block_header: block.header(),
        block_wire: block.encode_wire().map_err(|e| e.to_string())?,
        committee,
    };
    if boundary.last_archived.checked_add(1) == Some(proof.height()) {
        return boundary
            .advance_first_current(walk, &proof)
            .map_err(taira_proof_error);
    }
    walk.advance_current(&proof).map_err(taira_proof_error)
}

impl NativeExecutionTipSnapshot {
    pub(super) fn restore_taira(
        self,
        budget: &AllocationBudget,
        chain_id: &iroha_model_base::chain::ChainId,
        network: &NetworkId,
        hashes: &[HashOf<BlockHeader>],
        kura: &Kura,
        observe: &mut dyn FnMut(RestoredCertifiedBlock<'_>) -> Result<(), TipRestoreError>,
    ) -> Result<RestoredNativeTip, TipRestoreError> {
        let cut = kura
            .upgrade_checkpoint()
            .ok_or("missing Taira foundation checkpoint")?;
        let boundary = kura
            .taira_encoding_boundary()
            .ok_or("missing Taira encoding pins")?;
        boundary
            .validate(*network, cut.height, cut.block_hash)
            .map_err(|e| e.to_string())?;
        boundary.check_prefix(hashes).map_err(|e| e.to_string())?;
        let archived = usize::try_from(boundary.last_archived).map_err(|e| e.to_string())?;
        let journal = kura.exact_replay_boundary().map_err(|e| e.to_string())?;
        let height = hashes.len();
        if chain_id.as_ref() != TAIRA_CHAIN_ID_V1
            || network.as_bytes() != &TAIRA_NETWORK_ID_V1
            || journal.hashes.get(..height) != Some(hashes)
            || journal.hashes.get(height).is_none()
        {
            return Err("Taira snapshot does not extend the original durable archive".into());
        }
        let first = kura.staged_taira_proof(1, budget)?;
        let origin = TairaOriginV1::authenticate(&first).map_err(taira_proof_error)?;
        if origin.header().hash() != hashes[0] || origin.initial_epoch().network_id != *network {
            return Err("Taira snapshot genesis differs from the original network".into());
        }
        observe(RestoredCertifiedBlock::Taira(TairaCertifiedBlock {
            header: &first.block_header,
            commitment: origin.commitment(),
        }))?;
        let mut walk = origin.into_history();
        let mut previous = None;
        let mut latest = None;
        for (slot, &hash) in hashes.iter().enumerate().take(archived).skip(1) {
            let h = u64::try_from(slot + 1).map_err(|e| e.to_string())?;
            let proof = kura.staged_taira_proof(h, budget)?;
            if proof.block_header.hash() != hash {
                return Err("Taira historical block differs from the snapshot journal".into());
            }
            let commitment = walk
                .advance_with_commitment(&proof)
                .map_err(taira_proof_error)?;
            observe(RestoredCertifiedBlock::Taira(TairaCertifiedBlock {
                header: &proof.block_header,
                commitment: &commitment,
            }))?;
            let (_, core_hash, result) = walk.tip();
            latest = Some(decision(&proof.block_header, core_hash, result));
        }
        for (slot, &hash) in hashes.iter().enumerate().skip(archived) {
            let block = current(&mut walk, kura, budget, slot + 1, hash)?;
            block
                .verify_global_scope(*network, chain_id.as_ref())
                .map_err(|e| e.to_string())?;
            let header = block.header();
            observe(RestoredCertifiedBlock::Taira(TairaCertifiedBlock {
                header: &header,
                commitment: block.commitment(),
            }))?;
            let record = decision(&header, block.core_hash().0, block.result().0);
            kura.history_checkpoints()
                .record_sparse(record.height, checkpoint_of(record));
            previous = latest.replace(record);
        }
        let (Some(tip), Some(undo)) = (latest, previous) else {
            return Err("Taira snapshot is missing its authenticated tip or predecessor".into());
        };
        if self.blocks != Some(tip)
            || self.revert.as_ref().map(|value| value.value) != Some(Some(undo))
        {
            return Err("Taira snapshot tip or undo differs from authenticated history".into());
        }
        // advance_current checks both the Iroha and consensus parent identities,
        // the certified parent result, exact schedule, original QC and availability.
        let successor = current(&mut walk, kura, budget, height + 1, journal.hashes[height])?;
        successor
            .verify_global_scope(*network, chain_id.as_ref())
            .map_err(|e| e.to_string())?;
        if successor.header().prev_block_hash() != Some(tip.iroha_hash)
            || kura.exact_replay_boundary().map_err(|e| e.to_string())? != journal
        {
            return Err("Taira history changed before snapshot authentication".into());
        }
        Ok(RestoredNativeTip {
            cell: initialize(
                budget,
                Some(NativeExecutionTip(tip)),
                Some(Some(NativeExecutionTip(undo))),
            )
            .map_err(TipRestoreError::Admission)?,
            state_root: Some(successor.commitment().execution.parent_world_state_root),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn staged_archive_errors_preserve_original_refusal() {
        let error = ExecutionAttemptError::<String>::Deferred(
            iroha_allocation::AllocationRefusal::DemandOverflow.into(),
        );
        assert!(matches!(
            TipRestoreError::from(error),
            TipRestoreError::Deferred(_)
        ));
        assert!(matches!(
            TipRestoreError::from(ExecutionAttemptError::Rejected(String::from("changed slot"))),
            TipRestoreError::History(message) if message == "changed slot"
        ));
    }
}
