//! The execution tip of the converted State at A, the last archived block.
//!
//! No certified successor of A exists yet, so [`NativeExecutionTipSnapshot::restore`] cannot
//! answer there and keeps refusing. The offline run holds the audited decisions of A-1 and A
//! instead. This module sits below the native execution tip, because only that module can
//! install a tip.
//!
//! TODO: delete this file with the feature `taira-cut` after the adoption.

use super::*;
use iroha_data_model::sumeragi_finality::taira_history::TairaSourceAnchorV1;

fn record(anchor: &TairaSourceAnchorV1) -> NativeExecutionTipRecord {
    decision(&anchor.header(), anchor.core_hash(), anchor.result())
}

impl NativeExecutionTipSnapshot {
    /// Compare the claimed tip and undo with the audited decisions of A-1 and A, then build the
    /// tip cell from the decisions. The result has no certified State root.
    pub(in crate::state) fn restore_source(
        &self,
        budget: &AllocationBudget,
        [previous, archived]: [&TairaSourceAnchorV1; 2],
    ) -> Result<RestoredNativeTip, TipRestoreError> {
        if previous.network_id() != archived.network_id()
            || previous.height().checked_add(1) != Some(archived.height())
            || archived.header().prev_block_hash() != Some(previous.block_hash())
        {
            return Err("the two audited Taira decisions are not consecutive".into());
        }
        let [tip, undo] = [archived, previous].map(record);
        self.verify_taira_pair(tip, undo)?;
        Ok(RestoredNativeTip {
            cell: initialize(
                budget,
                Some(NativeExecutionTip(tip)),
                Some(Some(NativeExecutionTip(undo))),
            )
            .map_err(TipRestoreError::Admission)?,
            state_root: None,
        })
    }

    /// Build the tip cell from the claim itself. A fixture chain has no Taira decisions.
    #[cfg(test)]
    pub(in crate::state) fn restore_claimed_for_testing(
        &self,
        budget: &AllocationBudget,
    ) -> RestoredNativeTip {
        let undo = self
            .revert
            .as_ref()
            .map(|undo| undo.value.map(NativeExecutionTip));
        RestoredNativeTip {
            cell: initialize(budget, self.blocks.map(NativeExecutionTip), undo).unwrap(),
            state_root: None,
        }
    }

    /// Show every certified result from genesis to A to `observe`, as [`Self::restore`] does
    /// for a node. The walk verifies each staged proof again and must end at `archived`.
    pub(in crate::state) fn observe_source(
        kura: &Kura,
        budget: &AllocationBudget,
        hashes: &[HashOf<BlockHeader>],
        archived: &TairaSourceAnchorV1,
        observe: &mut dyn FnMut(RestoredCertifiedBlock<'_>) -> Result<(), TipRestoreError>,
    ) -> Result<(), TipRestoreError> {
        let first = kura.staged_taira_proof(1, budget)?;
        let origin = TairaOriginV1::authenticate(&first).map_err(taira_proof_error)?;
        if Some(&origin.header().hash()) != hashes.first() {
            return Err("the converted State has another genesis than the archive".into());
        }
        observe(RestoredCertifiedBlock::Taira(TairaCertifiedBlock {
            header: &first.block_header,
            commitment: origin.commitment(),
        }))?;
        let mut walk = origin.into_history();
        for (height, &hash) in (2..).zip(hashes.iter().skip(1)) {
            let proof = kura.staged_taira_proof(height, budget)?;
            if proof.block_header.hash() != hash {
                return Err("the converted State has another block than the archive".into());
            }
            let anchor = walk
                .advance_with_source_anchor(&proof)
                .map_err(taira_proof_error)?;
            observe(RestoredCertifiedBlock::Taira(TairaCertifiedBlock {
                header: &proof.block_header,
                commitment: anchor.commitment(),
            }))?;
        }
        let (height, core_hash, result) = walk.tip();
        if height != archived.height()
            || core_hash != archived.core_hash()
            || result != archived.result()
        {
            return Err("the converted State does not end at the audited Taira block".into());
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "source_walk_tests.rs"]
mod tests;
