//! Genuine short-epoch native certificates for schedule-wire fixtures.
//!
//! Execution roots and the certified beacon output remain synthetic. The QC,
//! signed genesis, parent chain, boundary barrier and retained-authority checks
//! are the production native verifier's; this is not beacon-ceremony evidence.

use super::*;
use crate::{
    consensus::{
        FinalizedGlobalThresholdBeaconPulseV1, GLOBAL_THRESHOLD_BEACON_VERSION_V1,
        GlobalThresholdBeaconChainAnchorV1, GlobalThresholdBeaconPulseContextV1,
    },
    nexus::{ValidatorCommitteePreparationV1, ValidatorElectionPolicyV1},
    sumeragi::epoch::{
        BeaconEpochBindingV1, InstalledBeaconEpochBindingV1, VOTING_UPGRADE_VERSION,
        ValidatorCommitteeMemberV1, ValidatorEpochBoundaryV1, ValidatorEpochDecisionV1,
    },
};

impl NativeFinalityFixture {
    /// Certify H1 genesis, H2 preboundary, H3 retention and H4 successor.
    /// The explicit short `NPoS` policy and exact quorum are valid for every
    /// supported seat count; the beacon output is synthetic execution data.
    #[cfg(test)]
    pub(crate) fn short_npos_boundary_chain(seats: usize) -> (Self, Vec<SumeragiFinalityProof>) {
        Self::short_npos_boundary_chain_parameters(seats, false)
    }

    /// Reproduce the SDK schedule with the captured global fee policy.
    #[cfg(test)]
    pub(crate) fn short_npos_capture(seats: usize) -> (Self, Vec<SumeragiFinalityProof>) {
        Self::short_npos_boundary_chain_built(
            seats,
            false,
            None,
            Some(CAPTURE_NEXUS_AMX_CONTEXT),
            |fixture, header| fixture.block_with_submitted_work(header),
        )
    }

    /// Certify the short retention boundary from an explicitly parameterized signed genesis.
    /// Native adapters can derive their complete selected anchor from this same root;
    /// execution roots and beacon output remain synthetic fixture data.
    #[must_use]
    pub fn short_npos_boundary_chain_with_explicit_parameters(
        seats: usize,
    ) -> (Self, Vec<SumeragiFinalityProof>) {
        Self::short_npos_boundary_chain_parameters(seats, true)
    }

    /// Freeze the election at H3, activate it at H6 and certify H7 under disjoint keys.
    /// The exact quorum signatures, availability tables and schedule are genuine. The
    /// activation decision is synthetic execution output for portable verifier tests.
    #[must_use]
    pub fn short_npos_activation_chain(
        incumbent_seats: usize,
        successor_seats: usize,
    ) -> (Self, Vec<SumeragiFinalityProof>) {
        Self::short_npos_rotations(incumbent_seats, successor_seats, None)
    }

    /// Certify two consecutive activations after the complete preparation epoch.
    #[must_use]
    pub fn short_npos_four_seven_four_chain() -> (Self, Vec<SumeragiFinalityProof>) {
        Self::short_npos_rotations(4, 7, Some(4))
    }

    /// Certify H3 retention, H6 preparation and H9 activation with the original
    /// four BLS voters, then H10 with four ML-DSA-65 voters. This fixture uses
    /// real native quorum and availability signatures over synthetic execution
    /// outputs, including the same BLS pulse shape as ordinary NPoS elections.
    #[must_use]
    pub fn short_npos_voting_upgrade_chain() -> (Self, Vec<SumeragiFinalityProof>) {
        let (mut fixture, mut chain) = Self::short_npos_boundary_chain_with_explicit_parameters(4);
        let build = |fixture: &Self, header| fixture.block_with_submitted_work(header);
        Self::append_short_epoch(&mut fixture, &mut chain, Some((4, Algorithm::MlDsa)), build);
        Self::append_short_epoch(&mut fixture, &mut chain, None, build);
        (fixture, chain)
    }

    fn short_npos_rotations(
        incumbent: usize,
        next: usize,
        last: Option<usize>,
    ) -> (Self, Vec<SumeragiFinalityProof>) {
        let build = |fixture: &Self, header| fixture.block_with_submitted_work(header);
        let (mut fixture, mut chain) =
            Self::short_npos_boundary_chain_built(incumbent, true, Some(next), None, build);
        Self::append_short_epoch(
            &mut fixture,
            &mut chain,
            last.map(|n| (n, Algorithm::BlsNormal)),
            build,
        );
        if last.is_some() {
            Self::append_short_epoch(&mut fixture, &mut chain, None, build);
        }
        (fixture, chain)
    }

    /// The explicit-parameter boundary chain with a caller-built H4, the first block of the
    /// successor epoch, for tests that need their own transactions there. `build` receives the
    /// fixture and the H4 header; its synthetic results are the caller's.
    #[must_use]
    pub fn short_npos_boundary_chain_with_successor_block(
        seats: usize,
        build: impl FnOnce(&Self, BlockHeader) -> SignedBlock,
    ) -> (Self, Vec<SumeragiFinalityProof>) {
        Self::short_npos_boundary_chain_built(seats, true, None, None, build)
    }

    fn short_npos_boundary_chain_parameters(
        seats: usize,
        explicit_parameters: bool,
    ) -> (Self, Vec<SumeragiFinalityProof>) {
        Self::short_npos_boundary_chain_built(
            seats,
            explicit_parameters,
            None,
            None,
            |fixture, header| fixture.block_with_submitted_work(header),
        )
    }

    fn short_npos_boundary_chain_built(
        seats: usize,
        explicit_parameters: bool,
        prepare_seats: Option<usize>,
        nexus_amx_context_hash: Option<[u8; 32]>,
        build: impl FnOnce(&Self, BlockHeader) -> SignedBlock,
    ) -> (Self, Vec<SumeragiFinalityProof>) {
        let parameters = short_epoch_parameters();
        parameters.validate().unwrap();
        let mut fixture = Self::start_with_selected_npos_parameters(
            &format!("ordinary-load-npos-schedule-{seats}"),
            SumeragiConsensusMode::Npos,
            crate::block::consensus::SumeragiRootScope::Global,
            explicit_parameters,
            parameters,
            seats,
            nexus_amx_context_hash,
        );
        let mut chain = vec![fixture.genesis_proof().clone()];
        Self::append_short_epoch(
            &mut fixture,
            &mut chain,
            prepare_seats.map(|n| (n, Algorithm::BlsNormal)),
            build,
        );
        (fixture, chain)
    }

    fn append_short_epoch(
        fixture: &mut Self,
        chain: &mut Vec<SumeragiFinalityProof>,
        prepare: Option<(usize, Algorithm)>,
        build: impl FnOnce(&Self, BlockHeader) -> SignedBlock,
    ) {
        let parent = fixture
            .verifier
            .verify_retained_decision(&fixture.tip)
            .unwrap();
        let current = fixture.epoch.clone();
        let boundary_height = current.authorization.last_height;
        let epoch = current.authorization.epoch + 1;
        assert_eq!(boundary_height, parent.height() + 2);
        let params = *parent.commitment().schedule.next.params();
        let ready = |height, epoch: &ValidatorEpochContextV1| {
            ScheduledSlot::Ready(ScheduledConfig {
                height,
                epoch: epoch.clone(),
                params,
            })
        };
        let (_, point) = fixture.keys[0].public_key().try_to_bytes().unwrap();
        let mut pulse = FinalizedGlobalThresholdBeaconPulseV1 {
            version: GLOBAL_THRESHOLD_BEACON_VERSION_V1,
            network_id: fixture.network_id(),
            session_id: [1; 32],
            roster_hash: [2; 32],
            transcript_hash: [3; 32],
            context: GlobalThresholdBeaconPulseContextV1 {
                instance: fixture.verifier.instance().0,
                epoch: current.authorization.epoch,
                epoch_context_id: current.context_id().unwrap(),
                parent_consensus_hash: parent.core_hash().0,
                parent_result: parent.result().0,
            },
            height: boundary_height - 1,
            round: 0,
            finalized_chain_anchor: GlobalThresholdBeaconChainAnchorV1 {
                height: parent.height(),
                block_hash: parent.block().hash(),
            },
            signature: point.try_into().unwrap(),
            seed: [4; 32],
            pulse_id: [0; 32],
        };
        if let BeaconEpochBindingV1::Installed(binding) = current.authorization.beacon {
            pulse.session_id = binding.session_id;
            pulse.transcript_hash = binding.transcript_hash;
        }
        pulse.pulse_id = global_threshold_beacon_pulse_id_v1(&pulse, pulse.seed);
        let block = fixture.block_with_submitted_work(fixture.next_header());
        let result = result_with_schedule(
            &block,
            ScheduleOutcome {
                height: boundary_height - 1,
                current: current.clone(),
                boundary: None,
                next: ready(boundary_height, &current),
                after_next: ScheduledSlot::PendingBoundary {
                    height: boundary_height + 1,
                    boundary_height,
                    predecessor_context_id: current.context_id().unwrap(),
                    params,
                },
            },
            Some(&pulse),
        );
        chain.push(fixture.certify_result(block, &result));

        let mut successor = current.clone();
        successor.authorization.version = 1;
        successor.authorization.epoch = epoch;
        successor.authorization.first_height = boundary_height + 1;
        successor.authorization.last_height = boundary_height + 3;
        successor.authorization.previous_authorization_id =
            current.authorization.authorization_id().unwrap();
        successor.authorization.decision = ValidatorEpochDecisionV1::Retain;
        successor.authorization.beacon =
            BeaconEpochBindingV1::Installed(InstalledBeaconEpochBindingV1 {
                session_id: pulse.session_id,
                transcript_hash: pulse.transcript_hash,
            });
        // The incumbent signs the boundary before switching to the successor's keys.
        successor.authorization.transition_id = [0; 32];
        let replacement = fixture
            .verifier
            .selection_for(&current)
            .and_then(|decision| decision.schedule.boundary.as_ref())
            .and_then(|boundary| boundary.preparation.as_ref())
            .map(|frozen| {
                let algorithm = frozen.committee[0]
                    .validator
                    .public_key()
                    .try_algorithm()
                    .unwrap();
                let keys = replacement_keys(epoch, frozen.committee.len(), algorithm);
                let validators = frozen
                    .committee
                    .iter()
                    .map(|member| FinalityValidator {
                        public_key: member.validator.public_key().clone(),
                        proof_of_possession: member.proof_of_possession.clone(),
                    })
                    .collect();
                successor.authorization.version = frozen.version;
                successor.committee.clone_from(&frozen.committee);
                successor.authorization.decision = ValidatorEpochDecisionV1::Activate;
                successor.authorization.transition_id = frozen.transition_id().unwrap();
                successor.authorization.authority_generation = frozen.authority_generation;
                successor.authorization.authority_id =
                    successor.generation().generation_id().unwrap();
                successor.authorization.beacon =
                    BeaconEpochBindingV1::Installed(InstalledBeaconEpochBindingV1 {
                        session_id: frozen.beacon_session_id().unwrap(),
                        transcript_hash: [3; 32],
                    });
                (keys, validators)
            });
        let preparation = prepare.map(|(size, algorithm)| {
            let keys = replacement_keys(epoch + 1, size, algorithm);
            ValidatorCommitteePreparationV1 {
                version: if algorithm == successor.validator_algorithm().unwrap() {
                    1
                } else {
                    VOTING_UPGRADE_VERSION
                },
                network_id: current.network_id,
                selection_epoch: current.authorization.epoch,
                selection_height: boundary_height,
                selection_anchor: fixture.tip.block_header.hash(),
                target_epoch: epoch + 1,
                first_height: successor.authorization.last_height + 1,
                last_height: successor.authorization.last_height + 3,
                authority_generation: successor.authorization.authority_generation + 1,
                preparing_authorization_id: successor.authorization.authorization_id().unwrap(),
                election_seed: election_seed(
                    current.network_id,
                    current.authorization.epoch,
                    &pulse,
                )
                .unwrap(),
                eligibility: ValidatorElectionPolicyV1::from_npos_parameters(
                    &short_epoch_parameters(),
                )
                .unwrap(),
                committee: keys
                    .into_iter()
                    .map(|key| ValidatorCommitteeMemberV1 {
                        validator: PeerId::new(key.public_key().clone()),
                        proof_of_possession: if algorithm == Algorithm::BlsNormal {
                            bls_normal_pop_prove(key.private_key()).unwrap()
                        } else {
                            iroha_crypto::consensus_pop_prove(key.private_key()).unwrap()
                        },
                    })
                    .collect(),
            }
        });
        successor.leader_seed =
            global_threshold_beacon_npos_successor_seed_v1(&pulse, boundary_height, epoch);
        let block = fixture.block_with_submitted_work(fixture.next_header());
        let result = result_with_schedule(
            &block,
            ScheduleOutcome {
                height: boundary_height,
                current: current.clone(),
                boundary: Some(ValidatorEpochBoundaryV1 {
                    version: 1,
                    height: boundary_height,
                    predecessor_context_id: current.context_id().unwrap(),
                    selection_anchor: fixture.tip.block_header.hash(),
                    next: successor.clone(),
                    preparation,
                }),
                next: ready(boundary_height + 1, &successor),
                after_next: ready(boundary_height + 2, &successor),
            },
            None,
        );
        chain.push(fixture.certify_result(block, &result));
        if let Some((keys, validators)) = replacement {
            fixture.keys = keys;
            fixture.validators = validators;
        }
        fixture.epoch = successor;
        let block = build(fixture, fixture.next_header());
        chain.push(fixture.certify(block));
    }
}

fn short_epoch_parameters() -> crate::parameter::system::SumeragiNposParameters {
    crate::parameter::system::SumeragiNposParameters {
        epoch_length_blocks: NonZeroU64::new(3).unwrap(),
        finality_margin_blocks: 1,
        evidence_horizon_blocks: 3,
        activation_lag_blocks: 1,
        slashing_delay_blocks: 3,
        ..Default::default()
    }
}

fn replacement_keys(epoch: u64, size: usize, algorithm: Algorithm) -> Vec<KeyPair> {
    let mut keys = (0..size)
        .map(|seat| {
            KeyPair::from_seed(
                vec![40 * u8::try_from(epoch).unwrap() + u8::try_from(seat).unwrap(); 32],
                algorithm,
            )
        })
        .collect::<Vec<_>>();
    keys.sort_by_key(|k| k.public_key().try_to_bytes().unwrap().1.to_vec());
    keys
}

fn result_with_schedule(
    block: &SignedBlock,
    schedule: ScheduleOutcome,
    beacon: Option<&FinalizedGlobalThresholdBeaconPulseV1>,
) -> ExecutionResultCommitment {
    let height = block.header().height().get();
    let (native_lanes, root) =
        NativeLaneStateProof::empty_for_testing(schedule.current.network_id, height);
    let (len, hash) = block.executed_block_wire_identity().unwrap();
    ExecutionResultCommitment::new(
        height,
        ExecutionCommitment {
            parent_state_root: Hash::new(b"fixture parent"),
            post_state_root: root,
            ordinary_writes_root: root,
            parent_world_state_root: Hash::new(b"fixture parent world").into(),
            world_state_root: Hash::new(b"fixture world").into(),
            event_commitment: None,
            executed_block_wire_len: len,
            executed_block_wire_hash: hash,
            transaction_input_commitment: block.network_input_merkle_commitment(),
            transaction_output_commitment: block.output_merkle_commitment(),
        },
        schedule,
        beacon.copied(),
        native_lanes,
    )
    .unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disjoint_active_committee_signs_first_successor() {
        for sizes in [(4, 4), (4, 7), (7, 4)] {
            verify_disjoint_activation(sizes);
        }
    }

    #[test]
    fn two_activations_follow_the_original_genesis() {
        let (fixture, chain) = NativeFinalityFixture::short_npos_four_seven_four_chain();
        let mut verifier = SumeragiFinalityVerifier::new(
            fixture.genesis(),
            fixture.chain_id(),
            chain[0].committee.clone(),
        )
        .unwrap();
        assert_eq!(chain.len(), 10);
        for (proof, seats) in chain.iter().zip([4, 4, 4, 4, 4, 4, 7, 7, 7, 4]) {
            assert_eq!(proof.committee.len(), seats);
            assert_eq!(verifier.verify(proof).unwrap().height(), proof.height());
        }
    }

    fn verify_disjoint_activation((incumbent, next): (usize, usize)) {
        let (fixture, chain) = NativeFinalityFixture::short_npos_activation_chain(incumbent, next);
        let [genesis, _, _, _, _, boundary, successor] = chain.as_slice() else {
            panic!("seven fixture heights");
        };
        assert_eq!(boundary.committee, genesis.committee);
        assert_eq!(boundary.committee.len(), incumbent);
        assert_eq!(successor.committee.len(), next);
        assert!(successor.committee.iter().all(|key| {
            boundary
                .committee
                .iter()
                .all(|incumbent| incumbent.public_key != key.public_key)
        }));
        let mut verifier = SumeragiFinalityVerifier::new(
            fixture.genesis(),
            fixture.chain_id(),
            genesis.committee.clone(),
        )
        .unwrap();
        for proof in &chain[..6] {
            verifier.verify(proof).unwrap();
        }
        let mut substituted = successor.clone();
        substituted.committee.clone_from(&boundary.committee);
        assert!(verifier.verify(&substituted).is_err());
        assert_eq!(verifier.verify(successor).unwrap().height(), 7);
    }
}

// The native QC authenticates these synthetic results. Only a verifier given
// the original public sideframes can establish their correspondence to a draw.
impl NativeFinalityFixture {
    /// Certify an arbitrary structurally valid B−1 control for a PQ fixture.
    /// Used to test a quorum certifying a substituted pulse or swapped seeds.
    ///
    /// # Panics
    /// Incorrect phase, signer credentials or control shape.
    pub fn certify_pq_draw(&mut self, control: &[u8]) -> SumeragiFinalityProof {
        let current = &self.epoch;
        let boundary_height = current.authorization.last_height;
        assert_eq!(self.tip.height() + 2, boundary_height);
        let block = self.block_with_submitted_work(self.next_header());
        let result = result_with_schedule(
            &block,
            ScheduleOutcome {
                height: boundary_height - 1,
                current: current.clone(),
                boundary: None,
                next: ScheduledSlot::Ready(ScheduledConfig {
                    height: boundary_height,
                    epoch: current.clone(),
                    params: self.params,
                }),
                after_next: ScheduledSlot::PendingBoundary {
                    height: boundary_height + 1,
                    boundary_height,
                    predecessor_context_id: current.context_id().unwrap(),
                    params: self.params,
                },
            },
            None,
        );
        self.certify_result_with_control(
            block,
            &result,
            iroha_sumeragi::types::ControlWitness::try_from_slice(control).unwrap(),
        )
    }

    /// Sign the incumbent boundary, optionally prepare a replacement, and
    /// certify the first successor with the actual selected signing credentials.
    /// Any preparation of the preceding epoch is activated.
    ///
    /// # Panics
    /// The supplied draw or authorized epoch differs from the signed chain.
    pub fn certify_pq_boundary(
        &mut self,
        draw: &super::super::pq_beacon::OutcomeV1,
        prepare: Option<usize>,
    ) -> [SumeragiFinalityProof; 2] {
        let current = self.epoch.clone();
        let height = current.authorization.last_height;
        assert_eq!(self.tip.height() + 1, height);
        assert_eq!(current.authorization.beacon, BeaconEpochBindingV1::PqV1);
        let mut next = current.clone();
        let auth = &mut next.authorization;
        auth.previous_authorization_id = current.authorization.authorization_id().unwrap();
        auth.epoch += 1;
        auth.first_height = height + 1;
        auth.last_height = height + 4;
        auth.transition_id = [0; 32];
        auth.decision = ValidatorEpochDecisionV1::Retain;
        next.leader_seed = draw.leader_seed();
        let replacement = self
            .verifier
            .selection_for(&current)
            .and_then(|decision| decision.schedule.boundary.as_ref())
            .and_then(|boundary| boundary.preparation.as_ref())
            .map(|frozen| {
                let keys = replacement_keys(
                    next.authorization.epoch,
                    frozen.committee.len(),
                    Algorithm::MlDsa,
                );
                next.committee.clone_from(&frozen.committee);
                next.authorization.decision = ValidatorEpochDecisionV1::Activate;
                next.authorization.transition_id = frozen.transition_id().unwrap();
                next.authorization.authority_generation = frozen.authority_generation;
                next.authorization.authority_id = next.generation().generation_id().unwrap();
                keys
            });
        let anchor = self.tip.block_header.hash();
        let preparation = prepare.map(|size| {
            let target = next.authorization.epoch + 1;
            let mut policy = short_epoch_parameters();
            policy.epoch_length_blocks = NonZeroU64::new(4).unwrap();
            policy.max_validators = u32::try_from(current.committee.len()).unwrap();
            policy.slashing_delay_blocks = 4;
            policy.evidence_horizon_blocks = 4;
            ValidatorCommitteePreparationV1 {
                version: 1,
                network_id: current.network_id,
                selection_epoch: current.authorization.epoch,
                selection_height: height,
                selection_anchor: anchor,
                target_epoch: target,
                first_height: next.authorization.last_height + 1,
                last_height: next.authorization.last_height + 4,
                authority_generation: next.authorization.authority_generation + 1,
                preparing_authorization_id: next.authorization.authorization_id().unwrap(),
                election_seed: draw.election_seed(),
                eligibility: ValidatorElectionPolicyV1::from_npos_parameters(&policy).unwrap(),
                committee: replacement_keys(target, size, Algorithm::MlDsa)
                    .into_iter()
                    .map(|key| ValidatorCommitteeMemberV1 {
                        validator: PeerId::new(key.public_key().clone()),
                        proof_of_possession: iroha_crypto::consensus_pop_prove(key.private_key())
                            .unwrap(),
                    })
                    .collect(),
            }
        });
        let ready = |height| {
            ScheduledSlot::Ready(ScheduledConfig {
                height,
                epoch: next.clone(),
                params: self.params,
            })
        };
        let block = self.block_with_submitted_work(self.next_header());
        let result = result_with_schedule(
            &block,
            ScheduleOutcome {
                height,
                boundary: Some(ValidatorEpochBoundaryV1 {
                    version: 1,
                    height,
                    predecessor_context_id: current.context_id().unwrap(),
                    selection_anchor: anchor,
                    next: next.clone(),
                    preparation,
                }),
                current,
                next: ready(height + 1),
                after_next: ready(height + 2),
            },
            None,
        );
        let boundary = self.certify_result(block, &result);
        if let Some(keys) = replacement {
            self.keys = keys;
            self.validators = next
                .committee
                .iter()
                .map(|seat| FinalityValidator {
                    public_key: seat.validator.public_key().clone(),
                    proof_of_possession: seat.proof_of_possession.clone(),
                })
                .collect();
        }
        self.epoch = next;
        let block = self.block_with_submitted_work(self.next_header());
        [boundary, self.certify(block)]
    }
}
