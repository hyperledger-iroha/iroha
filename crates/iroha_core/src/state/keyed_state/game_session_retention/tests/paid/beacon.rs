//! Exercise the actual keyed State boundary between the Stock checkpoint
//! and permissionless settlement. Only public evidence enters the gate.
use super::{deals::Deals, *};
use crate::sumeragi::{
    certified_chain::CommittedBlock,
    epoch_beacon::producer::NativeBeaconProducer,
    pq_beacon::{
        ProducerV1, PulseProposalV1,
        test_support::{control, receipt, replicas},
    },
    test_chain::Signers,
};
use iroha_data_model::{
    parameter::{
        SumeragiParameter,
        system::{SumeragiConsensusMode, SumeragiNposParameters},
    },
    sumeragi_finality::{
        pq_beacon::{RoundV1, fixture},
        pq_beacon_parameter_v1,
    },
};
use std::num::NonZeroU64;

pub(super) struct Epoch<'a> {
    archive: &'a PrivateDirectory,
    replay: CertifiedTestChain,
    producer: NativeBeaconProducer,
    // Test-only encrypted stores are never exported to the public directory.
    scratch: tempfile::TempDir,
    inbox: PrivateDirectory,
    committed: PrivateDirectory,
    opening: Option<(ProducerV1, PulseProposalV1)>,
}

impl<'a> Epoch<'a> {
    pub(super) fn new(
        mut config: TestChainConfig,
        archive: &'a PrivateDirectory,
        asset: &AssetDefinitionId,
    ) -> (CertifiedTestChain, Self) {
        config.validator_keys = Some(fixture::validators());
        config.consensus_mode = SumeragiConsensusMode::Npos;
        let npos = SumeragiNposParameters {
            xor_asset_definition_id: asset.clone(),
            epoch_length_blocks: NonZeroU64::new(6).unwrap(),
            max_validators: 4,
            finality_margin_blocks: 1,
            evidence_horizon_blocks: 6,
            activation_lag_blocks: 1,
            slashing_delay_blocks: 6,
            ..Default::default()
        };
        config.genesis_parameters.extend([
            Parameter::Sumeragi(SumeragiParameter::EpochLengthBlocks(
                npos.epoch_length_blocks,
            )),
            Parameter::Custom(npos.into_custom_parameter()),
            Parameter::Custom(pq_beacon_parameter_v1()),
        ]);
        let mut world = World::new();
        runtime::keyed_state::install_for_test(&mut world);
        runtime::stock_replay::install_for_test(&mut world);
        let policy = CryptoAdmissionPolicyV1::new(vec![Algorithm::MlDsa]).unwrap();
        let (chain, replay) = replicas(config, policy, world);
        let producer = NativeBeaconProducer::new(chain.instance(), None, None);
        let scratch = tempfile::tempdir().unwrap();
        let inbox = PrivateDirectory::open_or_create(scratch.path().join("inbox")).unwrap();
        let committed = PrivateDirectory::open_or_create(scratch.path().join("committed")).unwrap();
        assert!(
            chain
                .state()
                .attach_pq_beacon_inbox(inbox.retain().unwrap(), inbox.retain().unwrap())
                .is_err()
        );
        chain
            .state()
            .attach_pq_beacon_inbox(inbox.retain().unwrap(), committed.retain().unwrap())
            .unwrap();
        replay
            .state()
            .attach_pq_beacon_inbox(
                inbox.retain().unwrap(),
                PrivateDirectory::open_or_create(scratch.path().join("replayed")).unwrap(),
            )
            .unwrap();
        (
            chain,
            Self {
                archive,
                replay,
                producer,
                scratch,
                inbox,
                committed,
                opening: None,
            },
        )
    }

    pub(super) fn commit(
        &mut self,
        chain: &mut CertifiedTestChain,
        entries: Vec<TransactionEntrypoint>,
    ) -> CommittedBlock {
        let height = chain.height() + 1;
        let instance = chain.instance().0;
        let dealt = if height == 4 {
            self.replay.replay_from(chain).unwrap();
            let round = {
                let view = chain.state().view();
                let epoch = &view
                    .world()
                    .consensus_schedule()
                    .ready(height)
                    .unwrap()
                    .epoch;
                RoundV1::new(instance, epoch).unwrap()
            };
            let root =
                PrivateDirectory::open_or_create(self.scratch.path().join("private")).unwrap();
            let deals = Deals::new(&root, &round);
            assert!(control(chain, &mut self.producer).is_err());
            crate::sumeragi::finality::pq::archive::publish_beacon(
                &self.inbox,
                4,
                deals.proposal().evidence(),
            )
            .unwrap();
            Some(deals)
        } else {
            None
        };
        let witness = control(chain, &mut self.producer).unwrap();
        assert_eq!(!witness.is_empty(), matches!(height, 4 | 5));
        let proposal = chain.proposal_entrypoints(entries);
        let committed = chain.commit_proposal(proposal, Signers::Quorum, witness);
        assert!(committed.commitment().beacon.is_none());
        if let Some(deals) = dealt {
            self.replay.replay_from(chain).unwrap();
            let original = receipt(&self.replay);
            let parent = original.block();
            assert_eq!(parent.result(), receipt(chain).block().result());
            let (reducer, panel) = deals.open(parent, self.archive);
            assert!(control(chain, &mut self.producer).is_err());
            crate::sumeragi::finality::pq::archive::publish_beacon(
                &self.inbox,
                5,
                panel.evidence(),
            )
            .unwrap();
            self.opening = Some((reducer, panel));
        } else if height == 5 {
            let (reducer, panel) = self.opening.take().unwrap();
            let original = receipt(&self.replay);
            let applied = receipt(chain);
            let pulse = applied.block();
            let draw = panel.commit(reducer.frozen(), pulse, self.archive).unwrap();
            assert_eq!(
                pulse.pq_beacon_seeds(),
                Some([draw.leader_seed(), draw.election_seed()])
            );
            let freeze = self
                .archive
                .read(
                    crate::sumeragi::finality::pq::archive::beacon_name(4),
                    iroha_data_model::sumeragi_finality::pq_beacon::MAX_FREEZE_BYTES,
                )
                .unwrap();
            // Remove transient proposals. Both native replay and the local
            // voter must be able to use the original checked copies.
            for h in [4, 5] {
                assert!(
                    self.inbox
                        .remove_private(crate::sumeragi::finality::pq::archive::beacon_name(h))
                        .unwrap()
                );
            }
            assert!(control(chain, &mut self.producer).unwrap().is_empty());
            let state = chain.state();
            let tip = state.view().native_execution_tip().unwrap();
            let generation = state.state_view_generation();
            let read = || {
                state
                    .pq_beacon_staging
                    .prepare_election(tip, generation, &state.ivm_execution_budget())
                    .unwrap()
                    .unwrap()
            };
            let retained = read();
            for (h, expected) in [(4, freeze.as_slice()), (5, panel.evidence())] {
                let stored = self
                    .committed
                    .read(
                        crate::sumeragi::finality::pq::archive::beacon_name(h),
                        iroha_data_model::sumeragi_finality::pq_beacon::MAX_FREEZE_BYTES,
                    )
                    .unwrap();
                assert_eq!(stored.as_slice(), expected);
            }
            state
                .stage_pq_election(
                    self.replay.state(),
                    original.block(),
                    pulse,
                    &freeze,
                    panel.evidence(),
                )
                .unwrap();
            let isolated = read();
            assert_eq!(retained.boundary(), isolated.boundary());
            assert!(
                state
                    .stage_retained_pq_election(original.block(), pulse, &freeze, &[])
                    .is_err()
            );
            assert_eq!(read().boundary(), isolated.boundary());
            state
                .stage_retained_pq_election(original.block(), pulse, &freeze, panel.evidence())
                .unwrap();
            assert_eq!(read().boundary(), isolated.boundary());
        } else if height == 6 {
            let result = receipt(chain);
            let boundary = result
                .block()
                .commitment()
                .schedule
                .boundary
                .as_ref()
                .unwrap();
            assert_eq!(
                boundary.next.committee,
                result.block().commitment().schedule.current.committee
            );
        } else if height == 7 {
            self.replay.replay_from(chain).unwrap();
            assert_eq!(
                receipt(&self.replay).block().result(),
                receipt(chain).block().result()
            );
        }
        committed
    }
}
