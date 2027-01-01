//! Original parent-service source and authority backing retained by the real worker attempt.
//!
//! Preparation precedes transient overlay/queue-lease allocation. Final authentication still
//! consumes the same native verifier and rechecks the exact captured source and proposal.
//! TODO: nested native body/result decoding retains its incomplete funding contract; this owner does not enable request-funded HTTP reads.

use super::super::{AdmittedFrameRead, funded_authority::FundedAuthorityGraph};
use super::parent_service_context::ParentServiceCurrent;
use super::*;
use iroha_allocation::AllocationBudget;
use iroha_data_model::block::SharedSignedBlock;
use iroha_data_model::runtime::adoption::certificate::VerifiedAdoption;
use iroha_data_model::sumeragi_finality::{MeasuredBlockWire, taira_history::TairaSourceAnchorV1};
use iroha_sumeragi::types::HeightConfig;

mod approved;
#[cfg(feature = "taira-cut")]
#[path = "../taira_cut/parent_service.rs"]
mod cut;

/// Private attempt custody, not an imported certificate or a reusable State authority.
#[derive(Default)]
pub struct ParentServicePreparation {
    assembly_parent: Option<SharedSignedBlock>,
    pub(super) producer_copy: parent_service_copy::ParentServiceCopyPreparation,
    pub(super) offered_qc: ParentServiceQcPreparation,
    pub(super) signers: ParentServiceSignersPreparation,
    authority: Option<FundedAuthorityGraph>,
    predecessor: Option<ReceiptRead>,
    parent: Option<ReceiptRead>,
    portable: Option<iroha_data_model::sumeragi_finality::VerifiedPortableCheckpointV1>,
    genesis: Option<Carrier>,
    authenticated: Option<(
        Hash32,
        iroha_data_model::block::consensus::SumeragiRootScope,
    )>,
    original: Option<Original>,
    // The two archived decisions that serve A+1 in the one-time run at the cut.
    #[cfg(feature = "taira-cut")]
    cut: Option<cut::CutParent>,
}
struct Original {
    kura: Arc<crate::kura::Kura>,
    budget: AllocationBudget,
    tip: crate::state::NativeExecutionTip,
    network: NetworkId,
    chain: [u8; iroha_model_base::chain::MAX_CHAIN_ID_BYTES],
    chain_len: usize,
    genesis: HashOf<IrohaHeader>,
    // Retain the audited original only when the service parent is A+1.
    archived_predecessor: Option<Arc<TairaSourceAnchorV1>>,
    approval: Option<Arc<VerifiedAdoption>>,
}
struct Carrier {
    // A completed receipt retains its measurements on the same immutable body. The
    // signed genesis read alone needs no projections.
    body: Option<MeasuredBlockWire>,
    acquisition: NativeCarrierAcquisition<'static>,
    height: u64,
    hash: HashOf<IrohaHeader>,
}
struct ReceiptRead {
    frame: AdmittedFrameRead,
    complete: bool,
    carrier: Carrier,
}

fn source(error: ExecutionAttemptError<ChainReadError>) -> ParentServiceError {
    match error {
        ExecutionAttemptError::Rejected(original) => ParentServiceError::NativeSource(original),
        ExecutionAttemptError::Deferred(original) => ParentServiceError::Deferred(original),
    }
}
fn index(height: u64) -> Result<NonZeroUsize, ParentServiceError> {
    usize::try_from(height)
        .ok()
        .and_then(NonZeroUsize::new)
        .ok_or_else(|| parent_source_failure("parent-service source height is not addressable"))
}
// A supplies the schedule and links for A+1 only. Every later parent and
// predecessor must be acquired as full current receipts, even on Taira.
fn archived_predecessor(
    anchor: Option<&Arc<TairaSourceAnchorV1>>,
    parent_height: u64,
) -> Result<Option<&Arc<TairaSourceAnchorV1>>, ParentServiceError> {
    let Some(anchor) = anchor else {
        return Ok(None);
    };
    if parent_height <= anchor.height()
        || anchor.commitment().schedule.current.authorization.beacon == BeaconEpochBindingV1::PqV1
    {
        return Err(parent_source_failure(
            "invalid archived parent-service boundary",
        ));
    }
    Ok((anchor.height().checked_add(1) == Some(parent_height)).then_some(anchor))
}
impl Carrier {
    fn new(
        view: &(impl StateReadOnly + ?Sized),
        height: u64,
        budget: &AllocationBudget,
    ) -> Result<Self, ParentServiceError> {
        let index = index(height)?;
        let hash = *view.block_hashes().get(index.get() - 1).ok_or_else(|| {
            parent_source_failure("parent-service source is outside the original cut")
        })?;
        // The existing native source loader has no independent wire cap. Capture its actual
        // physical extent and retain/recheck the original descriptor; do not invent a limit.
        let extent = bounded_native_carrier_extent(view, height, usize::MAX).map_err(source)?;
        Ok(Self {
            body: None,
            acquisition: NativeCarrierAcquisition::new_owned(
                view.kura_handle(),
                index,
                hash,
                budget.clone(),
                extent,
            ),
            height,
            hash,
        })
    }
    fn recheck(
        &self,
        view: &(impl StateReadOnly + ?Sized),
        budget: &AllocationBudget,
    ) -> Result<(), ParentServiceError> {
        if !self
            .acquisition
            .matches_owner(view.kura(), self.height, self.hash, budget)
            || view.block_hashes().get(index(self.height)?.get() - 1) != Some(&self.hash)
        {
            return Err(parent_source_failure(
                "parent-service original carrier owner changed",
            ));
        }
        self.acquisition.recheck_original_source().map_err(source)
    }
    fn complete(
        &mut self,
        view: &(impl StateReadOnly + ?Sized),
        budget: &AllocationBudget,
    ) -> Result<&MeasuredBlockWire, ParentServiceError> {
        if self.body.is_none() {
            if !self
                .acquisition
                .matches_owner(view.kura(), self.height, self.hash, budget)
                || view.block_hashes().get(index(self.height)?.get() - 1) != Some(&self.hash)
            {
                return Err(parent_source_failure(
                    "parent-service original carrier owner changed",
                ));
            }
            self.body = Some(
                self.acquisition
                    .complete_measured_with_parent(Some(view.kura()))
                    .map_err(source)?,
            );
        } else {
            self.recheck(view, budget)?;
        }
        Ok(self
            .body
            .as_ref()
            .expect("completed original native carrier"))
    }
}
impl ReceiptRead {
    fn new(
        view: &(impl StateReadOnly + ?Sized),
        height: u64,
        budget: &AllocationBudget,
    ) -> Result<Self, ParentServiceError> {
        Ok(Self {
            frame: AdmittedFrameRead::default(),
            complete: false,
            carrier: Carrier::new(view, height, budget)?,
        })
    }
    fn complete(
        &mut self,
        view: &(impl StateReadOnly + ?Sized),
        budget: &AllocationBudget,
        scope: iroha_data_model::block::consensus::SumeragiRootScope,
    ) -> Result<&CommittedBlock, ParentServiceError> {
        let height = self.carrier.height;
        let frame = self.carrier.complete(view, budget)?;
        if !self.complete {
            // Keep the graph-bound measurements with the carrier across an initialization
            // refusal and subsequent adoption. The original slot is rechecked on every lend.
            self.frame
                .initialize(
                    frame.clone(),
                    height,
                    scope,
                    &mut EpochValidationScope::new(),
                    budget,
                )
                .map_err(source)?;
            self.complete = true;
        }
        Ok(self.frame.committed())
    }
}
impl ParentServicePreparation {
    /// Retain the actual independently authenticated physical parent acquired by assembly.
    /// The same allocation survives a later authority refusal; this method grants no trust.
    pub(crate) fn retain_assembly_parent(
        &mut self,
        parent: SharedSignedBlock,
    ) -> Result<(), ParentServiceError> {
        if let Some(original) = &self.assembly_parent {
            if !SharedSignedBlock::ptr_eq(original, &parent) {
                return Err(parent_source_failure(
                    "assembly replaced its original physical parent",
                ));
            }
        } else {
            self.assembly_parent = Some(parent);
        }
        Ok(())
    }
    /// Borrow only the existing source after the same cut and physical descriptors recheck.
    pub(crate) fn assembly_parent(
        &self,
        view: &(impl StateReadOnly + ?Sized),
    ) -> Result<Option<SharedSignedBlock>, ParentServiceError> {
        let Some(parent) = &self.assembly_parent else {
            return Ok(None);
        };
        let _ = self.require_view(view, parent.header().height().get())?;
        for carrier in [
            self.genesis.as_ref(),
            self.parent.as_ref().map(|read| &read.carrier),
            self.predecessor.as_ref().map(|read| &read.carrier),
        ]
        .into_iter()
        .flatten()
        {
            if carrier.body.is_some() {
                carrier.recheck(view, &view.execution_budget())?;
            }
        }
        Ok(Some(parent.clone()))
    }

    /// The measured native parent this preparation read, decoded and initialized, with the
    /// acquisition of its original slot, for the successor-context preparation of the same
    /// attempt (`SuccessorContextPreparation::adopt_parent`). `None` until that read completed.
    pub(crate) fn completed_parent(
        &self,
    ) -> Option<(&NativeCarrierAcquisition<'static>, &MeasuredBlockWire)> {
        let parent = self.parent.as_ref().filter(|parent| parent.complete)?;
        Some((&parent.carrier.acquisition, parent.carrier.body.as_ref()?))
    }

    /// Original signed genesis carrier for the same attempt's successor check.
    /// Keep the authentication result and the policy owner private to this preparation.
    pub(in crate::sumeragi::certified_chain) fn completed_genesis(
        &self,
    ) -> Option<(&NativeCarrierAcquisition<'static>, &MeasuredBlockWire)> {
        self.authenticated.as_ref()?;
        let genesis = self.genesis.as_ref()?;
        Some((&genesis.acquisition, genesis.body.as_ref()?))
    }

    /// Whether no original cut has been captured yet: no read, authority or copy is retained.
    pub(crate) fn is_unprepared(&self) -> bool {
        self.original.is_none()
    }

    /// Whether another attempt for the same parent may continue this preparation in place of a
    /// fresh one: its complete reads and authority recheck against `view` exactly as a retry of
    /// this preparation would (`require_complete`), including the physical Taira pins.
    pub(crate) fn serves(&self, view: &(impl StateReadOnly + ?Sized), parent_height: u64) -> bool {
        self.require_complete(view, parent_height).is_ok()
    }

    /// Retain original source and complete authority before the worker allocates a disposable
    /// execution overlay or selected-input lease. This method returns no execution authority.
    pub(crate) fn prepare(
        &mut self,
        view: &(impl StateReadOnly + ?Sized),
        parent_height: u64,
    ) -> Result<(), ParentServiceError> {
        if parent_height < 2 {
            return Err(ParentServiceError::Invalid(
                "genesis has no native parent quorum".into(),
            ));
        }
        #[cfg(feature = "taira-cut")]
        if cut::serves_parent(view, parent_height)? {
            return self.prepare_at_cut(view, parent_height);
        }
        let budget = view.execution_budget();
        if self.original.is_none() {
            let tip = view.native_execution_tip().ok_or_else(|| {
                parent_source_failure("parent service requires original native execution")
            })?;
            if usize::try_from(tip.height()).ok() != Some(view.height())
                || tip.height() != parent_height
                || view.block_hashes().get(index(parent_height)?.get() - 1)
                    != Some(&tip.iroha_hash())
            {
                return Err(parent_source_failure(
                    "parent service differs from the original native cut",
                ));
            }
            let genesis = *view
                .block_hashes()
                .get(0)
                .ok_or_else(|| parent_source_failure("original genesis is absent"))?;
            let chain_bytes = view.chain_id().as_str().as_bytes();
            let mut chain = [0; iroha_model_base::chain::MAX_CHAIN_ID_BYTES];
            chain[..chain_bytes.len()].copy_from_slice(chain_bytes);
            self.original = Some(Original {
                kura: view.kura_handle(),
                budget: budget.clone(),
                tip,
                network: *view.network_id(),
                chain,
                chain_len: chain_bytes.len(),
                genesis,
                archived_predecessor: archived_predecessor(
                    view.kura().taira_archived_parent(),
                    parent_height,
                )?
                .cloned(),
                approval: view.kura().adoption_handle(),
            });
        }
        if let Some(context) = self.require_view(view, parent_height)? {
            self.authenticated = Some((context.instance, context.root_scope));
        } else {
            if self.genesis.is_none() {
                self.genesis = Some(Carrier::new(view, 1, &budget)?);
            }
            let genesis = self
                .genesis
                .as_mut()
                .expect("original genesis read")
                .complete(view, &budget)?
                .block();
            if self.authenticated.is_none() {
                let (_, instance, scope) =
                    authenticate_genesis(genesis, view.network_id(), view.chain_id())
                        .map_err(source)?;
                if Some(scope)
                    != self
                        .original
                        .as_ref()
                        .map(|original| original.tip.root_scope())
                {
                    return Err(parent_source_failure(
                        "signed genesis differs from original native root scope",
                    ));
                }
                self.authenticated = Some((instance, scope));
            }
        }
        let scope = self
            .authenticated
            .expect("original genesis authenticated")
            .1;
        if let Some(approval) = self.approved_parent() {
            if self.authority.is_none() {
                let current = schedule::approved_parent_schedule(view, approval)
                    .map_err(parent_source_failure)?;
                self.authority = Some(
                    FundedExecutionAuthority::admit(current, parent_height, &budget)
                        .map_err(parent_verification_source)?
                        .into_graph(),
                );
            }
            return Ok(());
        }
        if view.kura().checkpoint_prefix_height().is_some_and(|floor| {
            parent_height == floor || floor.checked_add(1) == Some(parent_height)
        }) {
            let sealed = super::super::portable_checkpoint_for_state(view)
                .map_err(source)?
                .ok_or_else(|| parent_source_failure("portable parent-service cut disappeared"))?;
            let floor = sealed.checkpoint().header().height().get();
            if sealed.successor_header().instance != self.authenticated.unwrap().0 {
                return Err(parent_source_failure(
                    "portable parent-service instance differs",
                ));
            }
            if self.portable.is_none() {
                self.portable = Some(sealed);
            } else {
                self.require_portable_cut(&sealed)?;
            }
            if parent_height > floor {
                if self.parent.is_none() {
                    self.parent = Some(ReceiptRead::new(view, parent_height, &budget)?);
                }
                let parent = self
                    .parent
                    .as_mut()
                    .unwrap()
                    .complete(view, &budget, scope)?;
                let tip = self.original.as_ref().unwrap().tip;
                crate::state::CanonicalHistorySource::require_native_execution_link(
                    parent,
                    tip.core_hash(),
                    tip.result(),
                )
                .map_err(parent_source_attempt)?;
                let sealed = self.portable.as_ref().unwrap();
                if parent.header() != Some(sealed.successor_header())
                    || parent.certified_result() != sealed.successor_result()
                {
                    return Err(parent_source_failure(
                        "native successor differs from portable parent-service cut",
                    ));
                }
            }
            if self.authority.is_none() {
                let (predecessor, parent) = self.blocks();
                self.authority = Some(
                    parent_service_authority(predecessor, parent, &budget)
                        .map_err(parent_verification_source)?
                        .into_graph(),
                );
            }
            return Ok(());
        }
        if self.parent.is_none() {
            self.parent = Some(ReceiptRead::new(view, parent_height, &budget)?);
        }
        let parent = self
            .parent
            .as_mut()
            .expect("original parent read")
            .complete(view, &budget, scope)?;
        let tip = self.original.as_ref().expect("original native cut").tip;
        crate::state::CanonicalHistorySource::require_native_execution_link(
            parent,
            tip.core_hash(),
            tip.result(),
        )
        .map_err(parent_source_attempt)?;
        let expected_predecessor =
            parent.block().header().prev_block_hash().ok_or_else(|| {
                parent_source_failure("native parent omits its original predecessor")
            })?;
        if view.block_hashes().get(index(parent_height - 1)?.get() - 1)
            != Some(&expected_predecessor)
        {
            return Err(parent_source_failure(
                "parent-service predecessor contradicts original State hash",
            ));
        }
        if let Some(archived) = self
            .original
            .as_ref()
            .and_then(Original::sealed_predecessor)
        {
            if let Some(approval) = view.kura().verified_adoption()
                && parent
                    .commitment()
                    .execution
                    .parent_world_state_root
                    .payload()
                    != &approval.record().imported_state_root
            {
                return Err(parent_source_failure(
                    "first successor did not execute the approved imported State",
                ));
            }
            // A is a verified decision, never a current body. Check both parent
            // hashes, the result and the exact scheduled authority as usual.
            if self.authority.is_none() {
                self.authority = Some(
                    parent_service_authority(archived, parent, &budget)
                        .map_err(parent_verification_source)?
                        .into_graph(),
                );
            }
            return Ok(());
        }
        if self.predecessor.is_none() {
            self.predecessor = Some(ReceiptRead::new(view, parent_height - 1, &budget)?);
        }
        let predecessor = self
            .predecessor
            .as_mut()
            .expect("original predecessor read")
            .complete(view, &budget, scope)?;
        let parent = self
            .parent
            .as_ref()
            .expect("original parent read")
            .frame
            .committed();
        let header = parent
            .header()
            .ok_or_else(|| parent_source_failure("native parent has no consensus header"))?;
        crate::state::CanonicalHistorySource::require_native_execution_link(
            predecessor,
            header.parent_hash,
            header.parent_result,
        )
        .map_err(parent_source_attempt)?;
        if self.authority.is_none() {
            self.authority = Some(
                executed_successor_authority(predecessor, parent, &budget)
                    .map_err(parent_verification_source)?
                    .into_graph(),
            );
        }
        Ok(())
    }

    fn require_view(
        &self,
        view: &(impl StateReadOnly + ?Sized),
        parent_height: u64,
    ) -> Result<Option<PrefixVerifierContext>, ParentServiceError> {
        #[cfg(feature = "taira-cut")]
        if self.cut.is_some() {
            return self.require_view_at_cut(view, parent_height).map(Some);
        }
        let original = self
            .original
            .as_ref()
            .ok_or_else(|| parent_source_failure("original parent-service preparation absent"))?;
        if !std::ptr::eq(original.kura.as_ref(), view.kura())
            || !original.budget.same_pool(&view.execution_budget())
            || view.native_execution_tip() != Some(original.tip)
            || original.tip.height() != parent_height
            || usize::try_from(parent_height).ok() != Some(view.height())
            || original.network != *view.network_id()
            || &original.chain[..original.chain_len] != view.chain_id().as_str().as_bytes()
            || view.block_hashes().get(0) != Some(&original.genesis)
            || view.block_hashes().get(index(parent_height)?.get() - 1)
                != Some(&original.tip.iroha_hash())
        {
            return Err(parent_source_failure(
                "parent-service retry changed its original source, pool or native cut",
            ));
        }
        // Revalidate the archived physical slots on every retry and lend. The
        // retained anchor alone cannot authenticate the source on a later cut.
        let taira = super::super::taira_context(view).map_err(source)?;
        if let Some(approval) = original.approval.as_ref() {
            let context = taira.ok_or_else(|| {
                parent_source_failure("approved parent-service source disappeared")
            })?;
            if !view
                .kura()
                .verified_adoption()
                .is_some_and(|fresh| std::ptr::eq(approval.as_ref(), fresh))
                || original.archived_predecessor.is_some()
                || self.genesis.is_some()
                || self.portable.is_some()
                || parent_height < approval.record().height
                || context.root_scope != original.tip.root_scope()
                || self
                    .authenticated
                    .is_some_and(|identity| identity != (context.instance, context.root_scope))
            {
                return Err(parent_source_failure(
                    "approved parent-service source changed",
                ));
            }
            if parent_height == approval.record().height {
                if self.parent.is_some() || self.predecessor.is_some() {
                    return Err(parent_source_failure(
                        "approved parent cannot have current-format receipts",
                    ));
                }
                schedule::approved_parent_schedule(view, approval)
                    .map_err(parent_source_failure)?;
            }
        } else if let Some(context) = taira {
            let anchor = view
                .kura()
                .taira_archived_parent()
                .ok_or_else(|| parent_source_failure("Taira parent-service anchor is absent"))?;
            if self.genesis.is_some()
                || self.portable.is_some()
                || view.kura().checkpoint_prefix_height().is_some()
                || context.root_scope != original.tip.root_scope()
                || self
                    .authenticated
                    .is_some_and(|identity| identity != (context.instance, context.root_scope))
                || archived_predecessor(Some(anchor), parent_height)?.map(Arc::as_ptr)
                    != original.archived_predecessor.as_ref().map(Arc::as_ptr)
            {
                return Err(parent_source_failure("Taira parent-service source changed"));
            }
        } else if original.archived_predecessor.is_some()
            || (self.authenticated.is_some() && self.genesis.is_none())
        {
            return Err(parent_source_failure(
                "Taira parent-service source disappeared",
            ));
        }
        Ok(taira)
    }

    pub(super) fn require_complete(
        &self,
        view: &(impl StateReadOnly + ?Sized),
        parent_height: u64,
    ) -> Result<(), ParentServiceError> {
        let taira = self.require_view(view, parent_height)?;
        #[cfg(feature = "taira-cut")]
        if self.cut.is_some() {
            return self.require_authority_at_cut();
        }
        if self.portable.is_some() {
            self.require_portable(view)?;
            self.genesis
                .as_ref()
                .ok_or_else(|| parent_source_failure("original genesis is incomplete"))?
                .recheck(view, &view.execution_budget())?;
            if let Some(parent) = &self.parent {
                parent.carrier.recheck(view, &view.execution_budget())?;
            }
            if self.authority.is_none() {
                return Err(parent_source_failure(
                    "portable parent-service authority is incomplete",
                ));
            }
            return Ok(());
        }
        let original = self.original.as_ref().expect("original cut checked");
        for (required, carrier) in [
            (taira.is_none(), self.genesis.as_ref()),
            (
                self.approved_parent().is_none(),
                self.parent.as_ref().map(|read| &read.carrier),
            ),
            (
                self.approved_parent().is_none() && original.sealed_predecessor().is_none(),
                self.predecessor.as_ref().map(|read| &read.carrier),
            ),
        ] {
            if !required {
                continue;
            }
            carrier
                .ok_or_else(|| {
                    parent_source_failure("original parent-service carrier is incomplete")
                })?
                .recheck(view, &original.budget)?;
        }
        if self.authority.is_none() {
            return Err(parent_source_failure(
                "original parent-service authority is incomplete",
            ));
        }
        Ok(())
    }
    pub(super) fn service_inputs(
        &self,
    ) -> (
        &dyn ParentServiceBlock,
        &dyn ParentServiceCurrent,
        AuthorityRef<'_>,
        &HeightConfig,
        PrefixVerifierContext,
    ) {
        let (predecessor, parent) = self.blocks();
        let schedule::ScheduledSlot::Ready(scheduled) = &predecessor.commitment().schedule.next
        else {
            unreachable!("original complete authority is ready")
        };
        let authority = self.authority.as_ref().expect("complete authority backing");
        let (instance, root_scope) = self.authenticated.expect("original signed genesis");
        (
            predecessor,
            parent,
            authority.projection(&scheduled.epoch),
            authority.config(),
            PrefixVerifierContext {
                instance,
                root_scope,
            },
        )
    }

    #[cfg(test)]
    pub(super) fn inputs(
        &self,
    ) -> (
        &CommittedBlock,
        &CommittedBlock,
        AuthorityRef<'_>,
        &HeightConfig,
        PrefixVerifierContext,
    ) {
        let (_, _, authority, config, context) = self.service_inputs();
        (
            self.predecessor
                .as_ref()
                .expect("native test predecessor")
                .frame
                .committed(),
            self.native_current().expect("native test current"),
            authority,
            config,
            context,
        )
    }

    fn blocks(&self) -> (&dyn ParentServiceBlock, &dyn ParentServiceCurrent) {
        #[cfg(feature = "taira-cut")]
        if let Some(cut) = &self.cut {
            return cut.blocks();
        }
        Self::blocks_from(
            self.portable.as_ref(),
            self.original
                .as_ref()
                .and_then(Original::sealed_predecessor),
            self.predecessor.as_ref(),
            self.parent.as_ref(),
        )
    }

    fn blocks_from<'a>(
        portable: Option<&'a iroha_data_model::sumeragi_finality::VerifiedPortableCheckpointV1>,
        archived: Option<&'a dyn ParentServiceBlock>,
        predecessor: Option<&'a ReceiptRead>,
        parent: Option<&'a ReceiptRead>,
    ) -> (&'a dyn ParentServiceBlock, &'a dyn ParentServiceCurrent) {
        if let Some(sealed) = portable {
            return if let Some(parent) = parent {
                (sealed.checkpoint(), parent.frame.committed())
            } else {
                (
                    sealed.predecessor().expect("checkpoint above genesis"),
                    sealed.checkpoint(),
                )
            };
        }
        let predecessor: &dyn ParentServiceBlock = match archived {
            Some(anchor) => anchor,
            None => predecessor.expect("complete predecessor").frame.committed(),
        };
        (
            predecessor,
            parent.expect("complete parent").frame.committed(),
        )
    }

    fn require_portable(
        &self,
        view: &(impl StateReadOnly + ?Sized),
    ) -> Result<(), ParentServiceError> {
        let fresh = super::super::portable_checkpoint_for_state(view)
            .map_err(source)?
            .ok_or_else(|| parent_source_failure("portable parent-service source disappeared"))?;
        self.require_portable_cut(&fresh)
    }

    fn require_portable_cut(
        &self,
        fresh: &iroha_data_model::sumeragi_finality::VerifiedPortableCheckpointV1,
    ) -> Result<(), ParentServiceError> {
        let retained = self
            .portable
            .as_ref()
            .ok_or_else(|| parent_source_failure("portable parent-service capture absent"))?;
        if fresh.checkpoint().header() != retained.checkpoint().header()
            || fresh.checkpoint().core_hash() != retained.checkpoint().core_hash()
            || fresh.checkpoint().result() != retained.checkpoint().result()
            || fresh.successor_core_hash() != retained.successor_core_hash()
            || fresh.successor_result_hash() != retained.successor_result_hash()
        {
            return Err(parent_source_failure(
                "portable parent-service original source changed",
            ));
        }
        Ok(())
    }

    pub(super) fn native_current(&self) -> Result<&CommittedBlock, ParentServiceError> {
        self.parent
            .as_ref()
            .filter(|parent| parent.complete)
            .map(|parent| parent.frame.committed())
            .ok_or_else(|| parent_source_failure("omitted checkpoint parent has no native body"))
    }

    /// Prepare the destination copy before queue leases, retaining original native inputs.
    pub(crate) fn prepare_producer_copy(
        &mut self,
        view: &(impl StateReadOnly + ?Sized),
        parent: &SignedBlock,
        workers: Option<std::sync::Arc<rayon::ThreadPool>>,
    ) -> Result<(), ParentServiceError> {
        if let Some(authority) = &mut self.authority {
            authority.set_availability_pool(workers);
        }
        #[cfg(feature = "taira-cut")]
        if self.cut.is_some() {
            return self.prepare_producer_copy_at_cut(view, parent);
        }
        if self.approved_parent().is_some() {
            let approval = self.require_approved_producer(view, parent)?;
            return self
                .producer_copy
                .prepare_adoption(&approval, &view.execution_budget());
        }
        self.require_producer_relation(view, parent)?;
        let original = self
            .parent
            .as_ref()
            .expect("complete original parent")
            .frame
            .committed();
        self.producer_copy
            .prepare(original.block(), &view.execution_budget())
    }

    /// Split disjoint retained fields without cloning any original decoded receipt.
    pub(super) fn prepare_signers(
        &mut self,
        view: &(impl StateReadOnly + ?Sized),
        proposal: &SignedBlock,
    ) -> Result<(), ParentServiceError> {
        #[cfg(feature = "taira-cut")]
        if self.cut.is_some() {
            return self.prepare_signers_at_cut(view, proposal);
        }
        if let Some(approval) = self.approved_parent().cloned() {
            let qc = self.offered_qc.get(proposal, &view.execution_budget())?;
            self.verify_approved_qc(&approval, qc)?;
            // The ratified decision itself is the source of both the election and
            // the service target. H-1 has no current-format receipt.
            return self
                .signers
                .prepare(view, proposal, approval.as_ref(), approval.as_ref(), qc);
        }
        let (predecessor, current) = Self::blocks_from(
            self.portable.as_ref(),
            self.original
                .as_ref()
                .and_then(Original::sealed_predecessor),
            self.predecessor.as_ref(),
            self.parent.as_ref(),
        );
        let schedule::ScheduledSlot::Ready(scheduled) = &predecessor.commitment().schedule.next
        else {
            unreachable!("original complete authority is ready")
        };
        let authority = self.authority.as_ref().expect("complete authority backing");
        let (instance, root_scope) = self.authenticated.expect("original signed genesis");
        let qc = self.offered_qc.get(proposal, &view.execution_budget())?;
        verify_parent_service_relation(
            predecessor,
            current,
            qc,
            authority.projection(&scheduled.epoch),
            PrefixVerifierContext {
                instance,
                root_scope,
            },
        )?;
        self.signers
            .prepare(view, proposal, predecessor, current, qc)
    }
}

#[cfg(test)]
impl ParentServicePreparation {
    /// Exact selected output pointers, including a partially copied key prefix.
    pub(crate) fn signer_pointers(&self) -> (usize, usize, usize) {
        self.signers.retained_pointers()
    }

    /// Original semantic source and completed bitmap identities, used by worker controls.
    pub(crate) fn qc_pointers(&self) -> (usize, usize) {
        self.offered_qc.retained_pointers()
    }
    /// Actual retained allocation identities, used only by caller custody controls.
    pub(crate) fn original_pointers(&self) -> [usize; 5] {
        [
            self.genesis
                .as_ref()
                .and_then(|read| read.body.as_ref())
                .map_or(0, |frame| {
                    std::ptr::from_ref::<SignedBlock>(frame.block()) as usize
                }),
            self.predecessor
                .as_ref()
                .filter(|read| read.complete)
                .map_or(0, |read| {
                    std::ptr::from_ref(read.frame.committed()) as usize
                }),
            self.parent
                .as_ref()
                .filter(|read| read.complete)
                .map_or(0, |read| {
                    std::ptr::from_ref(read.frame.committed()) as usize
                }),
            self.predecessor
                .as_ref()
                .filter(|read| read.complete)
                .map_or(0, |read| {
                    std::ptr::from_ref::<SignedBlock>(read.frame.committed().block()) as usize
                }),
            self.parent
                .as_ref()
                .filter(|read| read.complete)
                .map_or(0, |read| {
                    std::ptr::from_ref::<SignedBlock>(read.frame.committed().block()) as usize
                }),
        ]
    }
}

#[cfg(test)]
mod taira_tests {
    use super::*;
    use iroha_data_model::sumeragi_finality::{
        SumeragiFinalityProof, taira_history::TairaOriginV1,
    };

    fn archived_edge() -> Arc<TairaSourceAnchorV1> {
        let proof = |bytes: &[u8]| -> SumeragiFinalityProof {
            norito::decode_canonical_with_limits(
                bytes,
                norito::canonical_decode_limits(bytes.len()),
            )
            .unwrap()
        };
        let first = proof(include_bytes!(
            "../../../../../../fixtures/sumeragi/taira-adoption/1.norito"
        ));
        let second = proof(include_bytes!(
            "../../../../../../fixtures/sumeragi/taira-adoption/2.norito"
        ));
        let third = proof(include_bytes!(
            "../../../../../../fixtures/sumeragi/taira-adoption/3.norito"
        ));
        let mut walk = TairaOriginV1::authenticate(&first).unwrap().into_history();
        walk.advance(&second).unwrap();
        let anchor = walk.advance_with_source_anchor(&third).unwrap();
        assert_eq!(anchor.block_hash(), third.block_header.hash());
        assert_eq!(
            (anchor.height(), anchor.core_hash(), anchor.result()),
            walk.tip()
        );
        Arc::new(anchor)
    }

    #[test]
    fn taira_parent_service_uses_the_archived_schedule_only_for_the_first_current_parent() {
        let anchor = archived_edge();
        assert!(archived_predecessor(None, 4).unwrap().is_none());
        for height in [1, 2, 3] {
            assert!(archived_predecessor(Some(&anchor), height).is_err());
        }
        for height in [5, u64::MAX] {
            assert!(
                archived_predecessor(Some(&anchor), height)
                    .unwrap()
                    .is_none()
            );
        }
        let selected = archived_predecessor(Some(&anchor), 4).unwrap().unwrap();
        assert!(Arc::ptr_eq(selected, &anchor));
        let source: &dyn ParentServiceBlock = selected.as_ref();
        assert_eq!(source.height(), 3);
        assert_eq!(source.block_hash(), anchor.block_hash());
        assert_eq!(source.iroha_header(), anchor.header());
        assert_eq!(source.core_hash().0, anchor.core_hash());
        assert_eq!(source.result().0, anchor.result());
        assert_eq!(source.root_scope(), SumeragiRootScope::Global);
        assert!(std::ptr::eq(source.header().unwrap(), anchor.core_header()));
        assert_eq!(source.active_result(), anchor.active_result());
        assert!(std::ptr::eq(source.commitment(), anchor.commitment()));
        assert_eq!(
            ParentBeacon::from_checked(source.commitment(), source.header()),
            anchor
                .commitment()
                .beacon
                .map_or(ParentBeacon::None, ParentBeacon::Threshold)
        );
    }

    #[test]
    fn taira_parent_service_refuses_a_foreign_native_parent_and_mixed_retry() {
        use crate::{
            state::World,
            sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
        };
        let anchor = archived_edge();
        let mut chain =
            CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
        for time in [2_000, 3_000, 4_000] {
            chain.commit_at(time, Vec::new());
        }
        let view = chain.state().view();
        let mut prepared = ParentServicePreparation::default();
        prepared.prepare(&view, 4).unwrap();
        let retained = prepared.original_pointers();
        let (archived, current) = ParentServicePreparation::blocks_from(
            None,
            Some(anchor.as_ref()),
            None,
            prepared.parent.as_ref(),
        );
        assert_eq!(archived.block_hash(), anchor.block_hash());
        assert_eq!(current.height(), 4);
        assert!(parent_service_authority(archived, current, &view.execution_budget()).is_err());
        prepared.original.as_mut().unwrap().archived_predecessor = Some(anchor);
        assert!(prepared.require_complete(&view, 4).is_err());
        assert!(prepared.prepare(&view, 4).is_err());
        assert_eq!(retained, prepared.original_pointers());
        prepared.original.as_mut().unwrap().archived_predecessor = None;
        prepared.require_complete(&view, 4).unwrap();
    }
}
