//! Parent service of A+1, whose parent is the last archived decision A.
//!
//! A child of the ordinary parent-service attempt, compiled only with the feature `taira-cut`.
//! The ordinary attempt reads the parent and its predecessor as current blocks. At A both are
//! archived: their decisions come from the audited archive of this private copy, and the
//! certificate of A is verified by the same relation under the schedule that A-1 certified.
//! Every other parent, also A+1, stays with the ordinary attempt.
//!
//! Several valid certificates of A can exist. The executor always takes the one in this seat's
//! own archive. Only an execution without a vote can name another one, so that all seats can
//! compare one block.
//!
//! No method here is reachable from a node start: [`Kura::taira_cut_decisions`] returns nothing
//! unless the store is a private copy that `TairaArchiveV1::open_at_cut` opened.
//!
//! [`Kura::taira_cut_decisions`]: crate::kura::Kura

use super::*;
use iroha_data_model::block::BlockPayload;

#[cfg(test)]
#[path = "parent_service_tests.rs"]
mod tests;

/// The two archived decisions that stand in for the receipts of A-1 and A.
pub(super) struct CutParent {
    predecessor: Arc<TairaSourceAnchorV1>,
    parent: Arc<TairaSourceAnchorV1>,
    // The same decision of A from another proof file. Only a trial sets it, never the executor.
    certified: Option<Arc<TairaSourceAnchorV1>>,
    // Only a proposer copies the certificate of A out of this carrier.
    carrier: Option<SharedSignedBlock>,
}

impl CutParent {
    /// Predecessor and parent, in the order of the ordinary attempt.
    pub(super) fn blocks(&self) -> (&dyn ParentServiceBlock, &dyn ParentServiceCurrent) {
        (self.predecessor.as_ref(), self.parent.as_ref())
    }

    /// The decision of A whose certificate the block at A+1 carries.
    fn certified(&self) -> &TairaSourceAnchorV1 {
        self.certified.as_ref().unwrap_or(&self.parent)
    }
}

/// Whether the parent at `parent_height` is A, at the tip of a private copy opened at the cut.
pub(super) fn serves_parent(
    view: &(impl StateReadOnly + ?Sized),
    parent_height: u64,
) -> Result<bool, ParentServiceError> {
    Ok(crate::sumeragi::certified_chain::taira_cut_tip(view)
        .map_err(ParentServiceError::NativeSource)?
        .is_some_and(|archived| archived.height() == parent_height))
}

/// Header and certificate of A without a body. It never enters a store or a receipt: a proposer
/// reads the parent hash and time from the header, and the certificate bytes through the verified
/// producer copy.
fn carrier(
    archived: &TairaSourceAnchorV1,
    budget: &AllocationBudget,
) -> Result<SharedSignedBlock, ParentServiceError> {
    let block = SignedBlock::unsigned_with_payload(BlockPayload {
        header: archived.header(),
        external_entrypoints: Vec::new(),
        da_commitments: None,
        da_proof_policies: None,
        da_pin_intents: None,
        npos_consensus_effects: None,
        global_beacon_pulse: None,
        execution_context: None,
    })
    .with_commit_certificate(Some(archived.archive_certificate().clone()));
    SharedSignedBlock::try_new(block, budget)
        .map_err(|(_, original)| ParentServiceError::Deferred(original.into()))
}

impl ParentServicePreparation {
    /// Header and certificate of A for the proposer of A+1. `None` for every other parent.
    ///
    /// # Errors
    /// The published tip at A is not the audited decision, or a local allocation refusal.
    pub(crate) fn archived_parent_carrier(
        view: &(impl StateReadOnly + ?Sized),
    ) -> Result<Option<SharedSignedBlock>, ParentServiceError> {
        crate::sumeragi::certified_chain::taira_cut_tip(view)
            .map_err(ParentServiceError::NativeSource)?
            .map(|archived| carrier(archived, &view.execution_budget()))
            .transpose()
    }

    /// Header and certificate of one verified decision of A, as the parent of an assembly.
    ///
    /// # Errors
    /// A local allocation refusal.
    pub(crate) fn certified_parent_carrier(
        certified: &TairaSourceAnchorV1,
        budget: &AllocationBudget,
    ) -> Result<SharedSignedBlock, ParentServiceError> {
        carrier(certified, budget)
    }

    /// Take the certificate of A from another proof file, for an execution without a vote.
    ///
    /// `certified` comes from [`Kura::taira_cut_tip_from`], which verified that file. Call this
    /// after [`Self::prepare`] and before [`Self::prepare_producer_copy`]. The executor never
    /// calls it.
    ///
    /// # Errors
    /// Another decision than the audited one, a preparation that is not complete or not at A, or
    /// a certificate that was already prepared.
    ///
    /// [`Kura::taira_cut_tip_from`]: crate::kura::Kura
    pub(crate) fn certify_parent_at_cut(
        &mut self,
        view: &(impl StateReadOnly + ?Sized),
        certified: &Arc<TairaSourceAnchorV1>,
    ) -> Result<(), ParentServiceError> {
        self.require_complete(view, certified.height())?;
        let cut = self
            .cut
            .as_mut()
            .ok_or_else(|| parent_source_failure("Taira parent-service anchor is absent"))?;
        if cut.certified.is_some() || cut.carrier.is_some() {
            return Err(parent_source_failure(
                "the certificate of the archived parent was already prepared",
            ));
        }
        if certified.block_hash() != cut.parent.block_hash()
            || certified.core_hash() != cut.parent.core_hash()
            || certified.result() != cut.parent.result()
        {
            return Err(parent_source_failure(
                "another decision than the audited one of the archived parent",
            ));
        }
        cut.certified = Some(Arc::clone(certified));
        Ok(())
    }

    /// Whether this preparation serves A+1 from the audited archive of a private copy.
    pub(in super::super) fn is_at_cut(&self) -> bool {
        self.cut.is_some()
    }

    /// [`Self::prepare`] for the parent A. A retry keeps every completed stage.
    pub(super) fn prepare_at_cut(
        &mut self,
        view: &(impl StateReadOnly + ?Sized),
        parent_height: u64,
    ) -> Result<(), ParentServiceError> {
        if self.cut.is_none() {
            self.capture_at_cut(view)?;
        }
        let context = self.require_view_at_cut(view, parent_height)?;
        self.authenticated = Some((context.instance, context.root_scope));
        if self.authority.is_none() {
            let cut = self.cut.as_ref().expect("captured archived parent");
            // Checks both parent hashes, the result, the scope and the schedule succession.
            self.authority = Some(
                parent_service_authority(
                    cut.predecessor.as_ref(),
                    cut.parent.as_ref(),
                    &view.execution_budget(),
                )
                .map_err(parent_verification_source)?
                .into_graph(),
            );
        }
        Ok(())
    }

    fn capture_at_cut(
        &mut self,
        view: &(impl StateReadOnly + ?Sized),
    ) -> Result<(), ParentServiceError> {
        if self.original.is_some() {
            return Err(parent_source_failure(
                "parent-service retry changed its original source, pool or native cut",
            ));
        }
        let [predecessor, parent] = view
            .kura()
            .taira_cut_decisions()
            .ok_or_else(|| parent_source_failure("Taira parent-service anchor is absent"))?;
        if [predecessor, parent].into_iter().any(|decision| {
            decision.commitment().schedule.current.authorization.beacon
                == BeaconEpochBindingV1::PqV1
        }) {
            return Err(parent_source_failure(
                "invalid archived parent-service boundary",
            ));
        }
        let tip = view.native_execution_tip().ok_or_else(|| {
            parent_source_failure("parent service requires original native execution")
        })?;
        let genesis = *view
            .block_hashes()
            .get(0)
            .ok_or_else(|| parent_source_failure("original genesis is absent"))?;
        let chain_bytes = view.chain_id().as_str().as_bytes();
        let mut chain = [0; iroha_model_base::chain::MAX_CHAIN_ID_BYTES];
        chain[..chain_bytes.len()].copy_from_slice(chain_bytes);
        self.original = Some(Original {
            kura: view.kura_handle(),
            budget: view.execution_budget(),
            tip,
            network: *view.network_id(),
            chain,
            chain_len: chain_bytes.len(),
            genesis,
            archived_predecessor: None,
            approval: None,
        });
        self.cut = Some(CutParent {
            predecessor: Arc::clone(predecessor),
            parent: Arc::clone(parent),
            certified: None,
            carrier: None,
        });
        Ok(())
    }

    /// [`Self::require_view`] for the parent A.
    pub(super) fn require_view_at_cut(
        &self,
        view: &(impl StateReadOnly + ?Sized),
        parent_height: u64,
    ) -> Result<PrefixVerifierContext, ParentServiceError> {
        let (Some(original), Some(cut)) = (&self.original, &self.cut) else {
            return Err(parent_source_failure(
                "original parent-service preparation absent",
            ));
        };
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
        // Compares the tip with the audited decision, and reads the physical slots of genesis,
        // F and A again, on every retry and lend.
        let served = serves_parent(view, parent_height)?;
        let context = super::super::super::taira_context(view)
            .map_err(source)?
            .ok_or_else(|| parent_source_failure("Taira parent-service source disappeared"))?;
        if !served
            || view
                .kura()
                .taira_cut_decisions()
                .is_none_or(|[predecessor, parent]| {
                    !Arc::ptr_eq(predecessor, &cut.predecessor) || !Arc::ptr_eq(parent, &cut.parent)
                })
            || self.genesis.is_some()
            || self.predecessor.is_some()
            || self.parent.is_some()
            || self.portable.is_some()
            || view.kura().checkpoint_prefix_height().is_some()
            || original.archived_predecessor.is_some()
            || original.approval.is_some()
            || context.root_scope != original.tip.root_scope()
            || self
                .authenticated
                .is_some_and(|identity| identity != (context.instance, context.root_scope))
        {
            return Err(parent_source_failure("Taira parent-service source changed"));
        }
        Ok(context)
    }

    /// The end of [`Self::require_complete`] for the parent A, after [`Self::require_view`].
    pub(super) fn require_authority_at_cut(&self) -> Result<(), ParentServiceError> {
        if self.authority.is_none() || self.authenticated.is_none() {
            return Err(parent_source_failure(
                "original parent-service authority is incomplete",
            ));
        }
        Ok(())
    }

    /// [`Self::prepare_signers`] for the parent A.
    pub(super) fn prepare_signers_at_cut(
        &mut self,
        view: &(impl StateReadOnly + ?Sized),
        proposal: &SignedBlock,
    ) -> Result<(), ParentServiceError> {
        let (Some(cut), Some(authority), Some((instance, root_scope))) =
            (&self.cut, &self.authority, self.authenticated)
        else {
            return Err(parent_source_failure(
                "original parent-service authority is incomplete",
            ));
        };
        let (predecessor, current) = cut.blocks();
        let schedule::ScheduledSlot::Ready(scheduled) = &predecessor.commitment().schedule.next
        else {
            unreachable!("original complete authority is ready")
        };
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

    /// The producer relation of a native parent, for the audited decision of A.
    ///
    /// It refuses what `require_producer_relation` refuses for a native body: an incomplete or
    /// changed preparation, another assembly parent, an absent or oversized certificate, a
    /// malformed certificate or QC, another scope, epoch, instance, height, hash or result, an
    /// invalid quorum and a wrong epoch boundary. That relation also verifies the availability
    /// of the parent body. The archive walk made this check for A, and without it no decision of
    /// A exists.
    fn require_producer_relation_at_cut(
        &self,
        view: &(impl StateReadOnly + ?Sized),
        parent: &SignedBlock,
    ) -> Result<&CutParent, ParentServiceError> {
        self.require_complete(view, parent.header().height().get())?;
        let cut = self
            .cut
            .as_ref()
            .ok_or_else(|| parent_source_failure("Taira parent-service anchor is absent"))?;
        let height = cut.parent.height();
        if cut.parent.block_hash() != parent.hash() {
            return Err(ParentServiceError::Invalid(
                "assembly parent differs from original executed parent".into(),
            ));
        }
        let certificate = cut.certified().archive_certificate();
        let bytes = certificate.commit_qc();
        if bytes.is_empty()
            || bytes.len() > iroha_data_model::consensus::PARENT_SERVICE_COMMIT_QC_MAX_BYTES
        {
            return Err(ParentServiceError::Invalid(
                "parent service original exceeds the protocol bound".into(),
            ));
        }
        let malformed = |error| parent_verification_source(verification_codec_error(height, error));
        norito::core::classify_decode_attempt(|| norito::canonical_frame_len(certificate))
            .map_err(malformed)?;
        let qc = norito::core::classify_decode_attempt(|| norito::decode_canonical::<Qc>(bytes))
            .map_err(malformed)?;
        let (predecessor, current, authority, _, context) = self.service_inputs();
        verify_parent_service_relation(predecessor, current, &qc, authority, context)?;
        Ok(cut)
    }

    /// [`Self::prepare_producer_copy`] for the parent A.
    pub(super) fn prepare_producer_copy_at_cut(
        &mut self,
        view: &(impl StateReadOnly + ?Sized),
        parent: &SignedBlock,
    ) -> Result<(), ParentServiceError> {
        self.require_producer_relation_at_cut(view, parent)?;
        let budget = view.execution_budget();
        let cut = self.cut.as_mut().expect("required archived parent");
        if cut.carrier.is_none() {
            cut.carrier = Some(carrier(cut.certified(), &budget)?);
        }
        let original = cut.carrier.as_ref().expect("prepared archived carrier");
        self.producer_copy.prepare(original, &budget)
    }

    /// The certificate of A that a proposal of A+1 carries, after the same relation verified.
    pub(in super::super) fn proposal_original_at_cut(
        &self,
        view: &(impl StateReadOnly + ?Sized),
        parent: &SignedBlock,
    ) -> Result<iroha_data_model::consensus::NposParentServiceCommitQc, ParentServiceError> {
        let cut = self.require_producer_relation_at_cut(view, parent)?;
        let original = cut
            .carrier
            .as_ref()
            .ok_or_else(|| parent_source_failure("producer copy is incomplete"))?;
        self.producer_copy.get(original, &view.execution_budget())
    }
}
