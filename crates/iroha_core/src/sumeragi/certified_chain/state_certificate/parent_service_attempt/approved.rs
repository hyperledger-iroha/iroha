//! The ratified H decision is the only historical evidence used for the first proposal.
//! It supplies its own committee. H+2 obtains H+1's committee from the next slot
//! in that same decision. Every later pair is read as ordinary native receipts.

use super::*;
use iroha_data_model::block::BlockPayload;

impl ParentServiceBlock for VerifiedAdoption {
    fn height(&self) -> u64 {
        self.record().height
    }
    fn block_hash(&self) -> HashOf<IrohaHeader> {
        self.checkpoint_header().hash()
    }
    fn core_hash(&self) -> Hash32 {
        VerifiedAdoption::core_hash(self)
    }
    fn result(&self) -> Hash32 {
        VerifiedAdoption::result(self)
    }
    fn header(&self) -> Option<&BlockHeader> {
        self.facts().core_headers.last()
    }
    fn iroha_header(&self) -> IrohaHeader {
        *self.checkpoint_header()
    }
    fn root_scope(&self) -> SumeragiRootScope {
        self.facts().root_scope
    }
    fn active_result(&self) -> bool {
        self.certified_result().header().is_active()
    }
    fn commitment(&self) -> &ExecutionResultCommitment {
        self.certified_result().commitment()
    }
}
impl ParentServiceCurrent for VerifiedAdoption {}

impl Original {
    pub(super) fn sealed_predecessor(&self) -> Option<&dyn ParentServiceBlock> {
        if let Some(approval) = self.approval.as_deref() {
            return (approval.height().checked_add(1) == Some(self.tip.height()))
                .then_some::<&dyn ParentServiceBlock>(approval);
        }
        self.archived_predecessor
            .as_deref()
            .map(|parent| -> &dyn ParentServiceBlock { parent })
    }
}

impl ParentServicePreparation {
    /// Lend only the original parent header for proposal height, timestamp and hash.
    /// This unsigned, bodyless carrier has neither a certificate nor availability
    /// evidence. The proposer must separately prepare and recheck the original QC.
    pub(crate) fn approved_parent_carrier(
        view: &(impl StateReadOnly + ?Sized),
    ) -> Result<Option<SharedSignedBlock>, ParentServiceError> {
        let Some(approval) = view.kura().verified_adoption() else {
            return Ok(None);
        };
        if (view.height() as u64) > approval.height() {
            return Ok(None);
        }
        let context = super::super::super::taira_context(view)
            .map_err(source)?
            .ok_or_else(|| parent_source_failure("approved original source disappeared"))?;
        if context.instance != approval.instance() || context.root_scope != approval.root_scope() {
            return Err(parent_source_failure("approved original instance changed"));
        }
        schedule::approved_parent_schedule(view, approval).map_err(parent_source_failure)?;
        let carrier = SignedBlock::unsigned_with_payload(BlockPayload {
            header: *approval.checkpoint_header(),
            external_entrypoints: Vec::new(),
            da_commitments: None,
            da_proof_policies: None,
            da_pin_intents: None,
            npos_consensus_effects: None,
            global_beacon_pulse: None,
            execution_context: None,
        });
        if carrier.validate_proposal_commitments().is_ok() {
            return Err(parent_source_failure(
                "an assembly header must not constitute a complete proposal",
            ));
        }
        SharedSignedBlock::try_new(carrier, &view.execution_budget())
            .map(Some)
            .map_err(|(_, original)| ParentServiceError::Deferred(original.into()))
    }

    pub(in super::super) fn approved_parent(&self) -> Option<&Arc<VerifiedAdoption>> {
        let original = self.original.as_ref()?;
        original
            .approval
            .as_ref()
            .filter(|approval| approval.height() == original.tip.height())
    }

    // H is a trust anchor, so there is no H-1 schedule to reconstruct. The complete
    // electorate and epoch of H are authenticated by the ratified result and were
    // matched to the cold imported State before funding this authority graph.
    pub(in super::super) fn verify_approved_qc(
        &self,
        approval: &VerifiedAdoption,
        qc: &Qc,
    ) -> Result<(), ParentServiceError> {
        let (instance, root_scope) = self
            .authenticated
            .ok_or_else(|| parent_source_failure("approved source absent"))?;
        if !self
            .approved_parent()
            .is_some_and(|retained| std::ptr::eq(retained.as_ref(), approval))
            || instance != approval.instance()
            || root_scope != approval.root_scope()
        {
            return Err(parent_source_failure("approved service decision changed"));
        }
        let authority = self
            .authority
            .as_ref()
            .ok_or_else(|| parent_source_failure("approved election absent"))?;
        check_result_scope_identity(approval.height(), approval.active_result(), root_scope)
            .map_err(parent_source_failure)?;
        PrefixVerifierContext {
            instance,
            root_scope,
        }
        .verify_commit_qc_identity(
            approval.height(),
            approval
                .header()
                .ok_or_else(|| parent_source_failure("approved consensus header absent"))?,
            approval.core_hash(),
            approval.result(),
            authority.projection(&approval.commitment().schedule.current),
            qc,
        )
        .map_err(|error| ParentServiceError::Invalid(error.to_string()))
    }

    pub(in super::super) fn require_approved_producer(
        &self,
        view: &(impl StateReadOnly + ?Sized),
        parent: &SignedBlock,
    ) -> Result<Arc<VerifiedAdoption>, ParentServiceError> {
        self.require_complete(view, parent.header().height().get())?;
        let approval = self
            .approved_parent()
            .ok_or_else(|| parent_source_failure("approved parent missing"))?;
        if parent.header() != *approval.checkpoint_header()
            || approval.commit_qc_bytes().is_empty()
            || approval.commit_qc_bytes().len()
                > iroha_data_model::consensus::PARENT_SERVICE_COMMIT_QC_MAX_BYTES
        {
            return Err(parent_source_failure(
                "approved assembly parent or QC extent differs",
            ));
        }
        self.verify_approved_qc(approval, &approval.facts().commit_qc)?;
        Ok(Arc::clone(approval))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        state::{World, WorldReadOnly, native_execution_tip::adoption_fixture},
        sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
    };
    use iroha_data_model::consensus::GlobalThresholdBeaconPulseContextV1;

    fn fixture(suffix: u64) -> (CertifiedTestChain, SignedBlock) {
        let mut world = World::new();
        crate::runtime::keyed_state::install_for_test(&mut world);
        let mut chain = CertifiedTestChain::start(TestChainConfig::new(world, 1_000)).unwrap();
        chain.commit(Vec::new());
        let certificate = adoption_fixture::certificate(&chain);
        let pin = certificate.record.id().unwrap();
        let approval = certificate.verify(chain.network_id(), &pin).unwrap();
        for _ in 0..suffix {
            chain.commit(Vec::new());
        }
        let mut proposal = chain.proposal(None, Vec::new());
        admit_parent_service_fixture(&mut proposal, &chain.state().ivm_execution_budget()).unwrap();
        chain.kura().install_verified_adoption(approval).unwrap();
        (chain, proposal)
    }

    #[test]
    fn adopted_checkpoint_parent_service_authenticates_original_qc_and_schedule() {
        let (chain, proposal) = fixture(0);
        let view = chain.state().view();
        let approval = view.kura().verified_adoption().unwrap();
        let header = proposal.header();
        let carrier = ParentServicePreparation::approved_parent_carrier(&view)
            .unwrap()
            .unwrap();
        assert_eq!(carrier.header(), *approval.checkpoint_header());
        assert!(carrier.commit_certificate().is_none());
        assert!(carrier.validate_proposal_commitments().is_err());
        let mut prepared = ParentServicePreparation::default();
        prepared.prepare(&view, approval.height()).unwrap();
        assert!(prepared.completed_parent().is_none());
        assert!(prepared.completed_genesis().is_none());
        assert!(
            prepared
                .prepare_producer_copy(&view, chain.genesis(), None)
                .is_err()
        );
        prepared
            .prepare_producer_copy(&view, &carrier, None)
            .unwrap();
        let original = prepared.proposal_original(&view, &carrier).unwrap();
        assert!(original.admitted_to(&view.execution_budget()));
        assert_eq!(original.as_slice(), approval.commit_qc_bytes());
        let mut foreign = approval.facts().commit_qc.clone();
        foreign.result.0[0] ^= 1;
        assert!(prepared.verify_approved_qc(approval, &foreign).is_err());
        prepared
            .prepare_proposal_qc(&view, &proposal, None)
            .unwrap();
        let decision = prepared.authenticate(&view, &proposal).unwrap().unwrap();
        assert_eq!(decision.height(), approval.height());
        assert_eq!(decision.signer_keys().count(), 3);
        decision.require_proposal(&proposal).unwrap();
        let next = &view
            .world()
            .consensus_schedule()
            .ready(header.height().get())
            .unwrap()
            .epoch;
        let mut expected = GlobalThresholdBeaconPulseContextV1 {
            instance: approval.instance().0,
            epoch: next.authorization.epoch,
            epoch_context_id: next.context_id().unwrap(),
            parent_consensus_hash: approval.core_hash().0,
            parent_result: approval.result().0,
        };
        let mut context = SuccessorContextPreparation::default();
        context.adopt_parent(&prepared);
        context.authenticate(&view, &header, &expected).unwrap();
        schedule::authenticate_successor_context(&view, &header, &expected).unwrap();
        expected.parent_result[0] ^= 1;
        assert!(context.recheck(&view, &header, &expected).is_err());
        assert!(schedule::authenticate_successor_context(&view, &header, &expected).is_err());
        let pool = view.execution_budget();
        let held = pool
            .try_reserve_bytes(pool.limit_bytes() - pool.reserved_bytes())
            .unwrap();
        assert!(matches!(
            prepared.authenticate(&view, &proposal),
            Err(ParentServiceError::Deferred(_))
        ));
        drop(held);
        prepared.authenticate(&view, &proposal).unwrap().unwrap();
    }

    #[test]
    fn adopted_checkpoint_parent_service_uses_sealed_predecessor_only_once() {
        for suffix in [1, 2] {
            let (chain, proposal) = fixture(suffix);
            let view = chain.state().view();
            assert!(
                ParentServicePreparation::approved_parent_carrier(&view)
                    .unwrap()
                    .is_none()
            );
            let mut prepared = ParentServicePreparation::default();
            prepared.prepare(&view, chain.height()).unwrap();
            assert!(prepared.completed_parent().is_some());
            assert!(prepared.completed_genesis().is_none());
            assert_eq!(prepared.predecessor.is_some(), suffix == 2);
            prepared
                .prepare_proposal_qc(&view, &proposal, None)
                .unwrap();
            let decision = prepared.authenticate(&view, &proposal).unwrap().unwrap();
            assert_eq!(decision.height(), chain.height());
            assert_eq!(decision.signer_keys().count(), 3);
        }
    }
}
