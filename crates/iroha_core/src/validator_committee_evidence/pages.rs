//! Bounded pages of original native history. The evidence contains the
//! nonempty final page. No page or status response supplies authority.

use super::*;
use crate::sumeragi::{
    certified_chain::TairaJournalPrefixV1,
    native_journal::{CommitteeJournal, NativeJournalCursor},
};

/// Explicitly bounded source for pages preceding the journal in the evidence.
/// The loader must bound each file before allocation and yield them in order.
pub struct CommitteeHistoryPagesV1<I> {
    /// Original canonical NativeFinalityJournal frames, starting with signed genesis.
    /// On the original Taira network they start with the first block after its archive.
    pub pages: I,
    /// Aggregate byte limit including the terminal journal's standalone frame.
    pub max_bytes: usize,
    /// Cumulative count from the first frame through the tip, including subsequent DKG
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
    // Present only for the original Taira network, whose journal continues this archive.
    archive: Option<&'a TairaJournalPrefixV1>,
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
        let mut walk = match self.archive {
            Some(archive) => CommitteeJournal::after_archive(
                self.chain,
                self.network,
                self.limits,
                self.pool,
                history.max_blocks,
                archive,
            )?,
            None => CommitteeJournal::new(
                self.chain,
                self.network,
                self.limits,
                self.pool,
                history.max_blocks,
            )?,
        };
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
        // An archive already authenticates every height before the first frame.
        let mut preceding = self.archive.is_some();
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
        let archived = self
            .archive
            .filter(|archive| selecting_height <= archive.last_archived())
            .map(|archive| {
                archive.selecting(selecting_height, &selected.selecting_finality.block_wire)
            })
            .transpose()?;
        let selecting = match (&selecting, archived) {
            (Some(current), _) => CommitteeDecisionV1::from(current),
            (None, Some(archived)) => archived.into(),
            (None, None) => return Err("native history omits the selection boundary".into()),
        };
        let selection =
            verify_selected_receipts(&selected.transition, selecting, &latest, self.target_epoch)?;
        Ok(Observation {
            selection,
            latest,
            finalizing,
            clock,
        })
    }

    fn selection(
        &self,
        evidence: &ValidatorCommitteeSelectionEvidenceV1,
        history: CommitteeHistoryPagesV1<impl Iterator<Item = Result<Vec<u8>, NativeJournalError>>>,
    ) -> Result<(VerifiedValidatorCommitteeSelectionV1, NativeJournalCursor), NativeJournalError>
    {
        check_evidence_size(evidence, self.limits)?;
        norito::core::with_decode_limits_scope(
            CommitteeJournal::history_limits(self.limits, history.max_bytes)?,
            || {
                let verified =
                    self.verify(&evidence.status, &evidence.finality_journal, None, history)?;
                Ok((verified.selection, verified.clock))
            },
        )
    }

    fn provisioning(
        &self,
        evidence: &ValidatorCommitteeProvisioningEvidenceV1,
        history: CommitteeHistoryPagesV1<impl Iterator<Item = Result<Vec<u8>, NativeJournalError>>>,
    ) -> Result<VerifiedValidatorCommitteeProvisioningV1, ValidatorCommitteeProvisioningEvidenceError>
    {
        check_evidence_size(evidence, self.limits)?;
        norito::core::with_decode_limits_scope(
            CommitteeJournal::history_limits(self.limits, history.max_bytes)?,
            || {
                let observed = self.verify(
                    &evidence.status,
                    &evidence.finality_journal,
                    Some(evidence.beacon_finalization.effective_height),
                    history,
                )?;
                let receipts = [Some(&observed.latest), observed.finalizing.as_ref()];
                verify_provisioning_receipts(
                    evidence,
                    self.network,
                    observed.selection,
                    self.pool,
                    |height| {
                        receipts
                            .into_iter()
                            .flatten()
                            .find(|block| block.height() == height)
                            .map(|block| &block.commitment().schedule.current)
                            .or_else(|| self.archive?.epoch_after_selection(height))
                            .cloned()
                            .ok_or_else(|| "missing authenticated custody receipt".into())
                    },
                )
            },
        )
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
    Attempt {
        chain,
        network,
        target_epoch,
        transition_id,
        limits,
        pool,
        archive: None,
    }
    .selection(evidence, history)
}

/// Verify a selection on the original Taira network from its authenticated archive.
///
/// `archive` replaces every height through A. The first frame of `history`, or of the journal in
/// the evidence when there is no page, must be A+1. A selection made at the last archived epoch
/// boundary is checked against the archive. `None` applies the per-page limits as the totals.
/// The returned clock accepts later phase journals exactly as the paged verifier's does.
///
/// # Errors
/// As [`verify_paged_validator_committee_selection_evidence_v1`]. Also refuses another chain or
/// network, a first frame that is not the commissioned A+1, a World that the migration did not
/// publish, and a selection before the last archived epoch boundary.
#[allow(clippy::too_many_arguments)]
pub fn verify_adopted_validator_committee_selection_evidence_v1<I>(
    evidence: &ValidatorCommitteeSelectionEvidenceV1,
    chain: &ChainId,
    network: NetworkId,
    target_epoch: u64,
    transition_id: [u8; 32],
    limits: NativeFinalityLimits,
    pool: &AllocationBudget,
    archive: &TairaJournalPrefixV1,
    history: Option<CommitteeHistoryPagesV1<I>>,
) -> Result<(VerifiedValidatorCommitteeSelectionV1, NativeJournalCursor), NativeJournalError>
where
    I: Iterator<Item = Result<Vec<u8>, NativeJournalError>>,
{
    Attempt {
        chain,
        network,
        target_epoch,
        transition_id,
        limits,
        pool,
        archive: Some(archive),
    }
    .selection(evidence, after_archive(history, limits))
}

// Without pages the terminal journal is the complete suffix, so its own limits are the totals.
fn after_archive<I>(
    history: Option<CommitteeHistoryPagesV1<I>>,
    limits: NativeFinalityLimits,
) -> CommitteeHistoryPagesV1<impl Iterator<Item = Result<Vec<u8>, NativeJournalError>>>
where
    I: Iterator<Item = Result<Vec<u8>, NativeJournalError>>,
{
    let (pages, max_bytes, max_blocks) = match history {
        Some(history) => (Some(history.pages), history.max_bytes, history.max_blocks),
        None => (None, limits.journal_bytes, limits.block_count),
    };
    CommitteeHistoryPagesV1 {
        pages: pages.into_iter().flatten(),
        max_bytes,
        max_blocks,
    }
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
    Attempt {
        chain,
        network,
        target_epoch,
        transition_id,
        limits,
        pool,
        archive: None,
    }
    .provisioning(evidence, history)
}

/// Authenticate pending credentials on the original Taira network from its archive.
///
/// The history rules are those of [`verify_adopted_validator_committee_selection_evidence_v1`].
/// The beacon can have been finalized at an archived height of the current epoch.
///
/// # Errors
/// As [`verify_paged_validator_committee_provisioning_evidence_v1`] and the adopted selection
/// verifier.
#[allow(clippy::too_many_arguments)]
pub fn verify_adopted_validator_committee_provisioning_evidence_v1<I>(
    evidence: &ValidatorCommitteeProvisioningEvidenceV1,
    chain: &ChainId,
    network: NetworkId,
    target_epoch: u64,
    transition_id: [u8; 32],
    limits: NativeFinalityLimits,
    pool: &AllocationBudget,
    archive: &TairaJournalPrefixV1,
    history: Option<CommitteeHistoryPagesV1<I>>,
) -> Result<VerifiedValidatorCommitteeProvisioningV1, ValidatorCommitteeProvisioningEvidenceError>
where
    I: Iterator<Item = Result<Vec<u8>, NativeJournalError>>,
{
    Attempt {
        chain,
        network,
        target_epoch,
        transition_id,
        limits,
        pool,
        archive: Some(archive),
    }
    .provisioning(evidence, after_archive(history, limits))
}
