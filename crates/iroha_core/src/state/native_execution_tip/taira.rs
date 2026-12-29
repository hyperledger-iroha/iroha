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

#[cfg(feature = "taira-cut")]
#[path = "../taira_successor/source_walk.rs"]
mod source_walk;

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
    // Chain readers: a test can name the keys that it signed A+1 with. No release has this.
    #[cfg(any(test, feature = "iroha-core-tests"))]
    crate::sumeragi::certified_chain::taira_test_committee(walk, boundary);
    if boundary.last_archived.checked_add(1) == Some(proof.height()) {
        boundary
            .advance_first_current(walk, &proof)
            .map_err(taira_proof_error)
    } else {
        walk.advance_current(&proof).map_err(taira_proof_error)
    }
}

// Both operations verify the same archive and ordinary certified suffix.
// Only restoration reconstructs committee progress and publishes sparse checkpoints.
enum SnapshotWalk<'a> {
    Write,
    Restore(&'a mut dyn FnMut(RestoredCertifiedBlock<'_>) -> Result<(), TipRestoreError>),
}

impl SnapshotWalk<'_> {
    fn observe(&mut self, block: TairaCertifiedBlock<'_>) -> Result<(), TipRestoreError> {
        match self {
            Self::Write => Ok(()),
            Self::Restore(observe) => observe(RestoredCertifiedBlock::Taira(block)),
        }
    }

    // The migration always requires the first two current QCs. Once both
    // are inside the cut a writer can snapshot the durable tip, just like
    // an ordinary node. Restoration always needs the certified successor.
    fn needs_successor(&self, archived: usize, height: usize) -> bool {
        matches!(self, Self::Restore(_)) || height.saturating_sub(archived) < 2
    }
}

struct VerifiedCut {
    tip: NativeExecutionTipRecord,
    undo: NativeExecutionTipRecord,
    successor_root: Option<KeyedStateRoot>,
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
        let cut = self.walk_taira(
            budget,
            chain_id,
            network,
            hashes,
            kura,
            SnapshotWalk::Restore(observe),
        )?;
        let root = cut
            .successor_root
            .ok_or(TipRestoreError::SuccessorRequired {
                height: cut.tip.height,
            })?;
        Ok(RestoredNativeTip {
            cell: initialize(
                budget,
                Some(NativeExecutionTip(cut.tip)),
                Some(Some(NativeExecutionTip(cut.undo))),
            )
            .map_err(TipRestoreError::Admission)?,
            state_root: Some(root),
        })
    }

    /// Authenticate a captured native tip and its exact undo before signing
    /// a Taira snapshot. This never creates an execution owner or State claim.
    pub(crate) fn verify_taira_write(
        &self,
        budget: &AllocationBudget,
        chain_id: &iroha_model_base::chain::ChainId,
        network: &NetworkId,
        hashes: &[HashOf<BlockHeader>],
        kura: &Kura,
    ) -> Result<(), ExecutionAttemptError<String>> {
        self.walk_taira(budget, chain_id, network, hashes, kura, SnapshotWalk::Write)
            .map(drop)
            .map_err(|error| match error {
                TipRestoreError::Deferred(reason) => ExecutionAttemptError::Deferred(reason),
                TipRestoreError::History(reason) => ExecutionAttemptError::Rejected(reason),
                other => {
                    ExecutionAttemptError::Rejected(format!("Taira snapshot evidence: {other:?}"))
                }
            })
    }

    fn walk_taira(
        &self,
        budget: &AllocationBudget,
        chain_id: &iroha_model_base::chain::ChainId,
        network: &NetworkId,
        hashes: &[HashOf<BlockHeader>],
        kura: &Kura,
        mut operation: SnapshotWalk<'_>,
    ) -> Result<VerifiedCut, TipRestoreError> {
        if kura.emergency_fast_startup_enabled() || kura.taira_origin().is_none() {
            return Err("Taira snapshots require the original strict archive".into());
        }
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
            || (operation.needs_successor(archived, height) && journal.hashes.get(height).is_none())
        {
            return Err("Taira snapshot does not extend the original durable archive".into());
        }
        let first = kura.staged_taira_proof(1, budget)?;
        let origin = TairaOriginV1::authenticate(&first).map_err(taira_proof_error)?;
        if origin.header().hash() != hashes[0] || origin.initial_epoch().network_id != *network {
            return Err("Taira snapshot genesis differs from the original network".into());
        }
        operation.observe(TairaCertifiedBlock {
            header: &first.block_header,
            commitment: origin.commitment(),
        })?;
        let mut walk = origin.into_history();
        let mut previous = None;
        let mut latest = None;
        for (slot, &hash) in hashes.iter().enumerate().take(archived).skip(1) {
            let h = u64::try_from(slot + 1).map_err(|e| e.to_string())?;
            let proof = kura.staged_taira_proof(h, budget)?;
            if proof.block_header.hash() != hash {
                return Err("Taira historical block differs from the snapshot journal".into());
            }
            let anchor = walk
                .advance_with_source_anchor(&proof)
                .map_err(taira_proof_error)?;
            if h == boundary.last_archived {
                kura.verify_taira_migration_source(&anchor)?;
            }
            operation.observe(TairaCertifiedBlock {
                header: &proof.block_header,
                commitment: anchor.commitment(),
            })?;
            let (_, core_hash, result) = walk.tip();
            latest = Some(decision(&proof.block_header, core_hash, result));
        }
        for (slot, &hash) in hashes.iter().enumerate().skip(archived) {
            let block = current(&mut walk, kura, budget, slot + 1, hash)?;
            block
                .verify_global_scope(*network, chain_id.as_ref())
                .map_err(|e| e.to_string())?;
            // A publication is visible to committed receipt readers on this
            // Kura. Authenticate the signed Global instance before recording it.
            kura.verify_taira_migration_publication(&block)?;
            let header = block.header();
            operation.observe(TairaCertifiedBlock {
                header: &header,
                commitment: block.commitment(),
            })?;
            let record = decision(&header, block.core_hash().0, block.result().0);
            if matches!(operation, SnapshotWalk::Restore(_)) {
                kura.history_checkpoints()
                    .record_sparse(record.height, checkpoint_of(record));
            }
            previous = latest.replace(record);
        }
        let (Some(tip), Some(undo)) = (latest, previous) else {
            return Err("Taira snapshot is missing its authenticated tip or predecessor".into());
        };
        self.verify_taira_pair(tip, undo)?;
        // advance_current checks both the Iroha and consensus parent identities,
        // the certified parent result, exact schedule, original QC and availability.
        let successor_root = if let Some(&hash) = journal.hashes.get(height) {
            let successor = current(&mut walk, kura, budget, height + 1, hash)?;
            successor
                .verify_global_scope(*network, chain_id.as_ref())
                .map_err(|e| e.to_string())?;
            if successor.header().prev_block_hash() != Some(tip.iroha_hash) {
                return Err("Taira successor differs from snapshot tip".into());
            }
            kura.verify_taira_migration_publication(&successor)?;
            Some(successor.commitment().execution.parent_world_state_root)
        } else {
            None
        };
        if kura.exact_replay_boundary().map_err(|e| e.to_string())? != journal {
            return Err("Taira history changed before snapshot authentication".into());
        }
        Ok(VerifiedCut {
            tip,
            undo,
            successor_root,
        })
    }

    fn verify_taira_pair(
        &self,
        tip: NativeExecutionTipRecord,
        undo: NativeExecutionTipRecord,
    ) -> Result<(), TipRestoreError> {
        if self.blocks != Some(tip)
            || self.revert.as_ref().map(|value| value.value) != Some(Some(undo))
        {
            return Err("Taira snapshot tip or undo differs from authenticated history".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taira_write_requires_both_current_certificates_and_restore_always_requires_successor() {
        let archived = 100;
        assert!(SnapshotWalk::Write.needs_successor(archived, archived + 1));
        assert!(!SnapshotWalk::Write.needs_successor(archived, archived + 2));
        let mut observer = |_: RestoredCertifiedBlock<'_>| Ok(());
        let restore = SnapshotWalk::Restore(&mut observer);
        assert!(restore.needs_successor(archived, archived + 1));
        assert!(restore.needs_successor(archived, archived + 2));
        assert!(restore.needs_successor(archived, archived + 3));
    }

    #[test]
    fn taira_write_rejects_substituted_tip_or_missing_or_changed_undo() {
        let record = |height: u64| NativeExecutionTipRecord {
            root_scope: SumeragiRootScope::Global,
            height,
            creation_time_ms: height,
            iroha_hash: HashOf::from_untyped_unchecked(iroha_crypto::Hash::new(
                height.to_le_bytes(),
            )),
            core_hash: [1; 32],
            result: [2; 32],
        };
        let (tip, undo) = (record(101), record(100));
        let mut snapshot = NativeExecutionTipSnapshot {
            blocks: Some(tip),
            revert: Some(NativeExecutionTipUndo { value: Some(undo) }),
        };
        snapshot.verify_taira_pair(tip, undo).unwrap();
        let mut changed = tip;
        changed.result[0] ^= 1;
        assert!(snapshot.verify_taira_pair(changed, undo).is_err());
        let mut changed = undo;
        changed.core_hash[0] ^= 1;
        assert!(snapshot.verify_taira_pair(tip, changed).is_err());
        snapshot.revert = Some(NativeExecutionTipUndo { value: None });
        assert!(snapshot.verify_taira_pair(tip, undo).is_err());
        snapshot.revert = None;
        assert!(snapshot.verify_taira_pair(tip, undo).is_err());
    }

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
