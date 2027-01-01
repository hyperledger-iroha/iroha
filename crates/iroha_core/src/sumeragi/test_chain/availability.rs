//! Genuine signed availability and cold restoration owned by a certified fixture's State pool.

use crate::execution_attempt::ExecutionAttemptError as Attempt;
use std::io;

use iroha_allocation::ChargedBuffer;
use iroha_sumeragi::{
    availability::{AuthoringError, PayloadAuthoring, PayloadBytes, SourceConfig},
    types::HeightConfig,
};

use super::*;

/// A publishing State writer can defer the fixture's read. Other refusals, including
/// unrelated `WouldBlock` errors, must reach the caller without another attempt.
fn read_schedule(
    mut read: impl FnMut() -> Result<Option<SourceConfig>, Attempt<io::Error>>,
) -> Result<Option<SourceConfig>, Attempt<io::Error>> {
    let busy_until = std::time::Instant::now() + super::STATE_VIEW_BUSY_HANG_GUARD;
    loop {
        match read() {
            Err(Attempt::Rejected(error))
                if std::time::Instant::now() < busy_until
                    && matches!(
                        error
                            .get_ref()
                            .and_then(|cause| cause.downcast_ref::<crate::state::StateViewError>()),
                        Some(crate::state::StateViewError::Busy(_))
                    ) =>
            {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            other => return other,
        }
    }
}

impl CertifiedTestChain {
    /// The original State allocation pool funding this fixture's execution and availability.
    /// Lane fixtures must share this owner rather than create an unrelated admission budget.
    #[must_use]
    pub fn execution_budget(&self) -> iroha_allocation::AllocationBudget {
        self.state.ivm_execution_budget()
    }

    /// Resolve the same authenticated height for both queued and direct fixture payloads.
    pub(super) fn scheduled_height_config(&self, height: u64) -> HeightConfig {
        let config = read_schedule(|| self.availability.height_config(height))
            .expect("read original authenticated historical availability authority")
            .expect("exact height has a ready authenticated configuration");
        HeightConfig::clone(&config)
    }

    /// Author the exact supplied payload with this chain's independently scheduled proposer.
    /// The original State pool funds payload backing, all RS16 work and original signatures.
    /// This supplies availability only; application execution and certification remain mandatory.
    ///
    /// # Panics
    /// The header differs from authenticated authority, fixture custody does not own its proposer,
    /// bytes differ from the declared payload, or the original allocation pool refuses the work.
    #[must_use]
    pub fn author_payload(&self, header: BlockHeader, payload: Vec<u8>) -> AvailableBody {
        assert_eq!(header.instance, self.instance, "original chain instance");
        let config = self.scheduled_height_config(header.height);
        self.author_payload_in_context(header, payload, &config)
            .unwrap_or_else(|(_, error)| panic!("original signed RS16 authoring: {error:?}"))
    }

    /// Author genuine negative input under an explicitly untrusted test context.
    /// This never resolves or replaces the State's authenticated schedule. The executor must
    /// reject a context differing from that schedule even when the original signatures verify.
    /// Every byte remains funded by this chain's State and signed by its real proposer custody.
    ///
    /// # Errors
    /// Returns the exact original authoring owner and protocol failure for invalid input.
    ///
    /// # Panics
    /// The supplied committee has no matching fixture proposer key or the State pool is exhausted.
    #[cfg(test)]
    #[expect(
        clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]
    pub(in crate::sumeragi) fn author_payload_under_test_context(
        &self,
        header: BlockHeader,
        payload: Vec<u8>,
        config: &HeightConfig,
    ) -> Result<AvailableBody, (PayloadAuthoring, AuthoringError)> {
        self.author_payload_in_context(header, payload, config)
    }

    #[expect(
        clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]
    fn author_payload_in_context(
        &self,
        header: BlockHeader,
        payload: Vec<u8>,
        config: &HeightConfig,
    ) -> Result<AvailableBody, (PayloadAuthoring, AuthoringError)> {
        let instance = header.instance;
        let signer = self.authoring_signer(config, header.proposer);
        let budget = self.state.ivm_execution_budget();
        let payload = self.admit_fixture_payload(payload);
        PayloadAuthoring::new(header, payload)
            .complete(instance, config, &budget, &*self.crypto, signer)
            .map(|authored| authored.body)
    }

    /// Resolve fixture custody before reserving any payload bytes.
    pub(super) fn authoring_signer(
        &self,
        config: &HeightConfig,
        index: iroha_sumeragi::types::ValidatorIndex,
    ) -> &KeyPairSigner {
        let proposer = config
            .committee
            .get(index)
            .expect("original proposer belongs to the exact scheduled committee");
        self.signers
            .iter()
            .find(|signer| signer.public_key() == proposer)
            .expect("fixture owns this exact scheduled proposer key")
    }

    /// Admit an ordinary encoding or caller-supplied bytes with no digest authority.
    pub(super) fn admit_fixture_payload(&self, payload: Vec<u8>) -> PayloadBytes {
        let budget = self.state.ivm_execution_budget();
        let mut backing = ChargedBuffer::new(payload.len(), &budget)
            .expect("the original State pool funds the actual payload backing");
        backing
            .append(&payload)
            .expect("exact fixture payload length");
        drop(payload);
        PayloadBytes::from_charged(backing, &budget)
            .unwrap_or_else(|(_, error)| panic!("original payload control admission: {error}"))
    }

    /// Restore the original stored signed body and `CommitQC` into this chain's State pool.
    /// The Kura adapter verifies the complete historical certificate and original availability;
    /// it never substitutes a body funded or signed by another fixture's State owner.
    ///
    /// # Errors
    /// Original storage corruption, unresolved authority, I/O or resource refusal.
    pub fn committed_body(
        &self,
        height: u64,
    ) -> Result<Option<(AvailableBody, Qc)>, Attempt<io::Error>> {
        self.blocks.committed_body(height)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schedule_read_retries_only_a_busy_state_writer() {
        let chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
        let busy = chain
            .state
            .with_held_view_publication_for_reader_test(|_| chain.availability.height_config(2));
        let mut attempts = [
            busy,
            Err(Attempt::Rejected(io::ErrorKind::WouldBlock.into())),
            Ok(None),
        ]
        .into_iter();
        let Err(Attempt::Rejected(error)) = read_schedule(|| attempts.next().unwrap()) else {
            panic!("the unrelated refusal must propagate");
        };
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        assert!(error.get_ref().is_none());
        assert_eq!(attempts.len(), 1);
    }

    #[test]
    fn execution_budget_retains_the_original_state_owner() {
        let chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
        let backing = ChargedBuffer::<u8>::new(64, &chain.execution_budget()).unwrap();
        assert!(backing.belongs_to(&chain.state.ivm_execution_budget()));
        assert!(!backing.belongs_to(&iroha_allocation::AllocationBudget::new(1 << 27)));
    }

    /// Authoring retains the exact independent context and original actual allocation pool.
    #[test]
    fn authored_fixture_body_uses_original_state_pool_and_schedule() {
        let chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
        let proposal = chain.proposal(Some(2_000), Vec::new());
        let payload = payload::encode(&proposal).unwrap();
        let config = chain.scheduled_height_config(2);
        let header = BlockHeader {
            instance: chain.instance,
            epoch: config.epoch.id,
            height: 2,
            origin_view: 0,
            parent_hash: chain.tip.1,
            parent_result: chain.tip.2,
            payload_hash: iroha_sumeragi::preimage::payload_hash(&*chain.crypto, &payload),
            payload_len: u32::try_from(payload.len()).unwrap(),
            availability_digest: Hash32::ZERO,
            proposer: 0,
            skipped_leaders: Vec::new(),
            control_witness: iroha_sumeragi::types::ControlWitness::default(),
        };
        let body = chain.author_payload(header, payload.clone());
        assert_eq!(body.source().config(), &config);
        assert_eq!(body.source().instance(), chain.instance);
        assert_eq!(body.source().height(), 2);
        assert_eq!(body.source().block_hash(), body.hash(&*chain.crypto));
        assert_eq!(body.payload().as_slice(), payload);
        let local =
            chain.author_proposal(proposal, iroha_sumeragi::types::ControlWitness::default());
        assert_eq!(local.header(), body.header());
        assert_eq!(local.payload().as_slice(), payload);
        assert_eq!(
            local.availability().as_slice(),
            body.availability().as_slice()
        );
        assert!(!body.availability().as_slice().is_empty());
        assert!(body.admitted_to(&chain.state.ivm_execution_budget()));
        assert!(!body.admitted_to(&iroha_allocation::AllocationBudget::new(1 << 27)));
    }

    /// Cold replay uses the exact original certificate and target-funded restoration, not re-signing.
    #[test]
    fn committed_fixture_body_restores_into_target_state_without_replacement() {
        let mut source =
            CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
        let mut target =
            CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
        source.commit_at(2_000, Vec::new());
        let (original, original_qc) = source.committed_body(2).unwrap().unwrap();
        assert!(!original.admitted_to(&target.state.ivm_execution_budget()));
        let original_wire = source.committed(2).block().encode_wire().unwrap();
        target.replay_from(&source).unwrap();
        let (restored, restored_qc) = target.committed_body(2).unwrap().unwrap();
        assert_eq!(restored, original);
        assert_eq!(restored_qc, original_qc);
        assert!(restored.admitted_to(&target.state.ivm_execution_budget()));
        assert!(!restored.admitted_to(&source.state.ivm_execution_budget()));
        assert_eq!(
            target.committed(2).block().encode_wire().unwrap(),
            original_wire
        );
        assert_eq!(target.tip, source.tip);
        assert!(target.committed_body(3).unwrap().is_none());
    }
}
