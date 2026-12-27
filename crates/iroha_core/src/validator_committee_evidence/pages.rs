//! Bounded pages of original native history. The evidence contains the
//! nonempty final page. No page or status response supplies authority.

use super::*;
use crate::sumeragi::native_journal::{CommitteeJournal, NativeJournalCursor};

/// Explicitly bounded source for pages preceding the journal in the evidence.
/// The loader must bound each file before allocation and yield them in order.
pub struct CommitteeHistoryPagesV1<I> {
    /// Original canonical NativeFinalityJournal frames, starting with signed genesis.
    pub pages: I,
    /// Aggregate byte limit including the terminal journal's standalone frame.
    pub max_bytes: usize,
    /// Cumulative count from H1 through the tip, including subsequent DKG
    /// phases. The independent native block count still caps each page.
    pub max_blocks: usize,
}

struct Observation {
    selection: VerifiedValidatorCommitteeSelectionV1,
    latest: CertifiedBlock,
    finalizing: Option<CertifiedBlock>,
    clock: NativeJournalCursor,
}

struct Attempt<'a> {
    chain: &'a ChainId,
    network: NetworkId,
    target_epoch: u64,
    transition_id: [u8; 32],
    limits: NativeFinalityLimits,
    pool: &'a AllocationBudget,
}

impl Attempt<'_> {
    fn verify(
        &self,
        status: &ValidatorCommitteeStatusV1,
        tail: &NativeFinalityJournal,
        effective: Option<u64>,
        history: CommitteeHistoryPagesV1<impl Iterator<Item = Result<Vec<u8>, NativeJournalError>>>,
    ) -> Result<Observation, NativeJournalError> {
        let selected =
            selection_for_attempt(status, self.network, self.target_epoch, self.transition_id)?;
        let selecting_height = selected.transition.preparation.selection_height;
        tail.validate_source(self.limits)?;
        if tail.blocks.last() != Some(&status.latest_finality) {
            return Err("committee status differs from the final native frame".into());
        }
        let tail_bytes = norito::canonical_frame_len(tail).map_err(|e| e.to_string())?;
        if tail_bytes > self.limits.journal_bytes {
            return Err("terminal journal exceeds per-page byte limit".into());
        }
        let mut remaining = history
            .max_bytes
            .checked_sub(tail_bytes)
            .ok_or("terminal journal exceeds aggregate history limit")?;
        let mut walk = CommitteeJournal::new(
            self.chain,
            self.network,
            self.limits,
            self.pool,
            history.max_blocks,
        )?;
        let mut selecting = None;
        let mut finalizing = None;
        let mut capture = |receipt: &CertifiedBlock, wire: &[u8]| {
            if receipt.height() == selecting_height {
                if wire != selected.selecting_finality.block_wire.as_slice() {
                    return Err(NativeJournalError::from(
                        "selection differs from its exact native frame",
                    ));
                }
                selecting = Some(receipt.clone());
            }
            if effective == Some(receipt.height()) {
                finalizing = Some(receipt.clone());
            }
            Ok(())
        };
        let mut preceding = false;
        for bytes in history.pages {
            let bytes = bytes?;
            remaining = remaining
                .checked_sub(bytes.len())
                .ok_or("aggregate committee history limit exceeded")?;
            let page = NativeFinalityJournal::decode(&bytes, self.limits)?;
            drop(bytes);
            walk = walk.append((&page).into(), &mut capture)?;
            preceding = true;
        }
        if !preceding {
            return Err("paged committee history needs an original preceding page".into());
        }
        let (latest, clock) = walk.finish(tail.into(), capture)?;
        let selection = verify_selected_receipts(
            &selected.transition,
            &selecting.ok_or("native history omits the selection boundary")?,
            &latest,
            self.target_epoch,
        )?;
        Ok(Observation {
            selection,
            latest,
            finalizing,
            clock,
        })
    }
}

/// Verify an original paged selection and return its authenticated phase clock.
/// Subsequent phase journals must contain every successor since this observation.
///
/// # Errors
/// Rejects missing or invalid pages, any failed native link, wrong attachments,
/// foreign or expired attempts, and exhaustion of any original resource bound.
#[allow(clippy::too_many_arguments)]
pub fn verify_paged_validator_committee_selection_evidence_v1(
    evidence: &ValidatorCommitteeSelectionEvidenceV1,
    chain: &ChainId,
    network: NetworkId,
    target_epoch: u64,
    transition_id: [u8; 32],
    limits: NativeFinalityLimits,
    pool: &AllocationBudget,
    history: CommitteeHistoryPagesV1<impl Iterator<Item = Result<Vec<u8>, NativeJournalError>>>,
) -> Result<(VerifiedValidatorCommitteeSelectionV1, NativeJournalCursor), NativeJournalError> {
    check_evidence_size(evidence, limits)?;
    norito::core::with_decode_limits_scope(
        CommitteeJournal::history_limits(limits, history.max_bytes)?,
        || {
            let attempt = Attempt {
                chain,
                network,
                target_epoch,
                transition_id,
                limits,
                pool,
            };
            let verified =
                attempt.verify(&evidence.status, &evidence.finality_journal, None, history)?;
            Ok((verified.selection, verified.clock))
        },
    )
}

/// Authenticate the full paged history before admitting pending credentials.
/// Finalization may coincide with the latest certified decision.
///
/// # Errors
/// Rejects any selection, authorization or transcript mismatch. Original
/// decoder, prefix and credential allocation refusals retain their causes.
#[allow(clippy::too_many_arguments)]
pub fn verify_paged_validator_committee_provisioning_evidence_v1(
    evidence: &ValidatorCommitteeProvisioningEvidenceV1,
    chain: &ChainId,
    network: NetworkId,
    target_epoch: u64,
    transition_id: [u8; 32],
    limits: NativeFinalityLimits,
    pool: &AllocationBudget,
    history: CommitteeHistoryPagesV1<impl Iterator<Item = Result<Vec<u8>, NativeJournalError>>>,
) -> Result<VerifiedValidatorCommitteeProvisioningV1, ValidatorCommitteeProvisioningEvidenceError> {
    check_evidence_size(evidence, limits)?;
    norito::core::with_decode_limits_scope(
        CommitteeJournal::history_limits(limits, history.max_bytes)?,
        || {
            let attempt = Attempt {
                chain,
                network,
                target_epoch,
                transition_id,
                limits,
                pool,
            };
            let observed = attempt.verify(
                &evidence.status,
                &evidence.finality_journal,
                Some(evidence.beacon_finalization.effective_height),
                history,
            )?;
            verify_provisioning_receipts(evidence, network, observed.selection, pool, |height| {
                [Some(&observed.latest), observed.finalizing.as_ref()]
                    .into_iter()
                    .flatten()
                    .find(|block| block.height() == height)
                    .cloned()
                    .ok_or_else(|| "missing authenticated custody receipt".into())
            })
        },
    )
}
