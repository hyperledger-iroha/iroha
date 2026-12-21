//! Private metadata borrowed from native receipts, sealed portable ancestry or the verified Taira archive edge.

use super::*;
use iroha_data_model::sumeragi_finality::{
    PortableCertifiedBlockV1, taira_history::TairaSourceAnchorV1,
};

/// A verified predecessor supplies links, schedule and beacon, without granting body custody.
pub(super) trait ParentServiceBlock {
    fn height(&self) -> u64;
    fn block_hash(&self) -> HashOf<IrohaHeader>;
    fn core_hash(&self) -> Hash32;
    fn result(&self) -> Hash32;
    fn header(&self) -> Option<&BlockHeader>;
    fn iroha_header(&self) -> IrohaHeader;
    fn root_scope(&self) -> SumeragiRootScope;
    fn commitment(&self) -> &ExecutionResultCommitment;
    fn block_time_ms(&self) -> u64 {
        u64::try_from(self.iroha_header().creation_time().as_millis()).unwrap_or(u64::MAX)
    }
}
/// Only a native receipt or sealed portable decision can be the current service target.
/// An archived Taira predecessor never supplies the proposed service certificate.
pub(super) trait ParentServiceCurrent: ParentServiceBlock {
    fn active_result(&self) -> bool;
}

impl ParentServiceBlock for TairaSourceAnchorV1 {
    fn height(&self) -> u64 {
        TairaSourceAnchorV1::height(self)
    }
    fn block_hash(&self) -> HashOf<IrohaHeader> {
        TairaSourceAnchorV1::block_hash(self)
    }
    fn core_hash(&self) -> Hash32 {
        Hash32(TairaSourceAnchorV1::core_hash(self))
    }
    fn result(&self) -> Hash32 {
        Hash32(TairaSourceAnchorV1::result(self))
    }
    fn header(&self) -> Option<&BlockHeader> {
        // Only threshold-beacon archive edges are admitted. Their authenticated
        // pulse comes from the result commitment, without a current header.
        None
    }
    fn iroha_header(&self) -> IrohaHeader {
        TairaSourceAnchorV1::header(self)
    }
    fn root_scope(&self) -> SumeragiRootScope {
        SumeragiRootScope::Global
    }
    fn commitment(&self) -> &ExecutionResultCommitment {
        TairaSourceAnchorV1::commitment(self)
    }
}

impl ParentServiceCurrent for CommittedBlock {
    fn active_result(&self) -> bool {
        self.certified_result().header().is_active()
    }
}
impl ParentServiceBlock for CommittedBlock {
    fn height(&self) -> u64 {
        CommittedBlock::height(self)
    }
    fn block_hash(&self) -> HashOf<IrohaHeader> {
        CommittedBlock::block_hash(self)
    }
    fn core_hash(&self) -> Hash32 {
        CommittedBlock::core_hash(self)
    }
    fn result(&self) -> Hash32 {
        CommittedBlock::result(self)
    }
    fn header(&self) -> Option<&BlockHeader> {
        CommittedBlock::header(self)
    }
    fn iroha_header(&self) -> IrohaHeader {
        self.block().header()
    }
    fn root_scope(&self) -> SumeragiRootScope {
        CommittedBlock::root_scope(self)
    }
    fn commitment(&self) -> &ExecutionResultCommitment {
        CommittedBlock::commitment(self)
    }
}
impl ParentServiceCurrent for PortableCertifiedBlockV1 {
    fn active_result(&self) -> bool {
        self.certified_result().header().is_active()
    }
}
impl ParentServiceBlock for PortableCertifiedBlockV1 {
    fn height(&self) -> u64 {
        self.header().height().get()
    }
    fn block_hash(&self) -> HashOf<IrohaHeader> {
        self.header().hash()
    }
    fn core_hash(&self) -> Hash32 {
        PortableCertifiedBlockV1::core_hash(self)
    }
    fn result(&self) -> Hash32 {
        PortableCertifiedBlockV1::result(self)
    }
    fn header(&self) -> Option<&BlockHeader> {
        self.core_header()
    }
    fn iroha_header(&self) -> IrohaHeader {
        *PortableCertifiedBlockV1::header(self)
    }
    fn root_scope(&self) -> SumeragiRootScope {
        PortableCertifiedBlockV1::root_scope(self)
    }
    fn commitment(&self) -> &ExecutionResultCommitment {
        self.certified_result().commitment()
    }
}

pub(super) fn parent_service_authority<'a>(
    predecessor: &'a dyn ParentServiceBlock,
    parent: &dyn ParentServiceCurrent,
    budget: &iroha_allocation::AllocationBudget,
) -> Result<FundedExecutionAuthority<'a>, VerificationReadError> {
    let height = parent.height();
    let header = parent
        .header()
        .ok_or(ChainReadError::HeaderMismatch { height })?;
    if predecessor.height().checked_add(1) != Some(height)
        || parent.root_scope() != predecessor.root_scope()
        || parent.iroha_header().prev_block_hash() != Some(predecessor.block_hash())
        || header.parent_hash != predecessor.core_hash()
        || header.parent_result != predecessor.result()
    {
        return Err(ChainReadError::Discontinuous { height }.into());
    }
    predecessor
        .commitment()
        .schedule
        .validate_successor(&parent.commitment().schedule)
        .map_err(|error| ChainReadError::Committee {
            height,
            reason: error.to_string(),
        })?;
    let schedule::ScheduledSlot::Ready(scheduled) = &predecessor.commitment().schedule.next else {
        return Err(ChainReadError::Committee {
            height,
            reason: "parent has no authorized successor".into(),
        }
        .into());
    };
    FundedExecutionAuthority::admit(scheduled, height, budget)
}

pub(super) fn verify_service_boundary(
    current: &dyn ParentServiceCurrent,
    predecessor: &dyn ParentServiceBlock,
    authority: AuthorityRef<'_>,
) -> Result<(), ChainReadError> {
    verify_boundary_context(
        current.height(),
        &current.commitment().schedule,
        &ParentProjection {
            height: predecessor.height(),
            iroha_hash: predecessor.block_hash(),
            core_hash: predecessor.core_hash(),
            result: predecessor.result(),
            root_scope: predecessor.root_scope(),
            beacon: ParentBeacon::from_checked(predecessor.commitment(), predecessor.header()),
        },
        authority,
    )
}
