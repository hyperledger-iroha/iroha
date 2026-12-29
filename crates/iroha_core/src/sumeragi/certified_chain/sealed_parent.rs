//! The predecessor side of a join between separately authenticated history and native frames.
//!
//! A sealed portable checkpoint and the end of the audited Taira archive both identify one
//! certified decision without a current-format body. This owner lends exactly the predecessor
//! fields the native successor verifier reads. Constructing it authenticates nothing: only the
//! modules that hold such a sealed decision may call [`SealedParent::new`], and the joined
//! frame still passes every native continuity, quorum, availability and schedule check.

use super::*;
use iroha_data_model::sumeragi_finality::{
    ChainParamsRecord, ScheduleOutcome, ScheduledConfig, ScheduledSlot,
};

/// Who owns the incumbent authority that a join retains in its cursor.
#[derive(Clone, Copy)]
pub(super) enum AuthorityOwner<'a> {
    /// An ordinary State-backed or pinned reader.
    Transient,
    /// A bounded query cursor, charged to the caller's decoder allowance.
    Query,
    /// A phase journal, funded by its original operation pool.
    Funded(&'a iroha_allocation::AllocationBudget),
}

/// One transient predecessor for the shared successor verifier.
pub(super) struct SealedParent {
    pub(super) tip: ParentProjection,
    pub(super) schedule: schedule::ConsensusSchedule,
    pub(super) authority: PrefixAuthority,
    pub(super) validation: EpochValidationScope,
}

impl SealedParent {
    /// Rebuild the schedule window and incumbent authority of one sealed decision.
    ///
    /// `params` fills the slot at the decision's own height, which no successor reads.
    pub(super) fn new(
        tip: ParentProjection,
        outcome: &ScheduleOutcome,
        params: ChainParamsRecord,
        owner: AuthorityOwner<'_>,
    ) -> Result<Self, ExecutionAttemptError<ChainReadError>> {
        let height = tip.height;
        let committee = |reason: String| ChainReadError::Committee { height, reason };
        // Account for each cloned epoch graph before reconstructing the three-slot window.
        norito::core::reserve_decode_allocation(3 * std::mem::size_of::<ScheduledSlot>())
            .map_err(|error| read_decode_error(height, error))?;
        query_reader::admit_epoch_clone(&outcome.current, height)?;
        for slot in [&outcome.next, &outcome.after_next] {
            if let ScheduledSlot::Ready(config) = slot {
                query_reader::admit_epoch_clone(&config.epoch, height)?;
            }
        }
        let schedule = schedule::ConsensusSchedule::from_owned_entries(vec![
            ScheduledSlot::Ready(ScheduledConfig {
                height,
                epoch: outcome.current.clone(),
                params,
            }),
            outcome.next.clone(),
            outcome.after_next.clone(),
        ])
        .map_err(|error| committee(error.to_string()))?;
        let mut validation = EpochValidationScope::new();
        let authority = if let AuthorityOwner::Funded(budget) = owner {
            schedule_custody::check_prefix(&schedule)?;
            let incumbent = schedule
                .ready(height)
                .map_err(|error| committee(error.to_string()))?;
            PrefixAuthority::Funded(funded_authority::FundedPrefixAuthority::admit(
                incumbent,
                height,
                &mut validation,
                budget,
            )?)
        } else {
            query_reader::admit_epoch_clone(&outcome.current, height)?;
            norito::core::reserve_decode_arc_allocation::<VerifiedAuthority>()
                .map_err(|error| read_decode_error(height, error))?;
            let current = outcome.current.clone();
            let authority = if matches!(owner, AuthorityOwner::Query) {
                VerifiedAuthority::new_query(current, height, &mut validation)?
            } else {
                VerifiedAuthority::new(current, height, &mut validation)?
            };
            PrefixAuthority::Transient(Arc::new(authority))
        };
        Ok(Self {
            tip,
            schedule,
            authority,
            validation,
        })
    }

    /// Lend the predecessor to the shared successor verifier.
    pub(super) fn borrowed(&mut self) -> PrefixRef<'_> {
        PrefixRef {
            tip: self.tip,
            schedule: &self.schedule,
            authority: &self.authority,
            validation: &mut self.validation,
            proof_source: None,
        }
    }
}
