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
    sumeragi::epoch::{
        BeaconEpochBindingV1, InstalledBeaconEpochBindingV1, ValidatorCommitteeMemberV1,
        ValidatorEpochBoundaryV1, ValidatorEpochDecisionV1,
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

    /// Certify the short retention boundary from an explicitly parameterized signed genesis.
    /// Native adapters can derive their complete selected anchor from this same root;
    /// execution roots and beacon output remain synthetic fixture data.
    #[must_use]
    pub fn short_npos_boundary_chain_with_explicit_parameters(
        seats: usize,
    ) -> (Self, Vec<SumeragiFinalityProof>) {
        Self::short_npos_boundary_chain_parameters(seats, true)
    }

    /// Certify H3 under the genesis validators and H4 under disjoint successor keys.
    /// The exact quorum signatures, availability tables and schedule are genuine. The
    /// activation decision is synthetic execution output for portable verifier tests.
    #[must_use]
    pub fn short_npos_activation_chain(
        incumbent_seats: usize,
        successor_seats: usize,
    ) -> (Self, Vec<SumeragiFinalityProof>) {
        Self::short_npos_boundary_chain_built(
            incumbent_seats,
            true,
            Some(successor_seats),
            |fixture, header| fixture.block_with_submitted_work(header),
        )
    }

    /// Certify two consecutive activations from one signed genesis, including both
    /// preboundary pulses and the first decision by the final four-seat committee.
    #[must_use]
    pub fn short_npos_four_seven_four_chain() -> (Self, Vec<SumeragiFinalityProof>) {
        let (mut fixture, mut chain) = Self::short_npos_activation_chain(4, 7);
        Self::append_short_epoch(&mut fixture, &mut chain, Some(4), |fixture, header| {
            fixture.block_with_submitted_work(header)
        });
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
        Self::short_npos_boundary_chain_built(seats, true, None, build)
    }

    fn short_npos_boundary_chain_parameters(
        seats: usize,
        explicit_parameters: bool,
    ) -> (Self, Vec<SumeragiFinalityProof>) {
        Self::short_npos_boundary_chain_built(
            seats,
            explicit_parameters,
            None,
            |fixture, header| fixture.block_with_submitted_work(header),
        )
    }

    fn short_npos_boundary_chain_built(
        seats: usize,
        explicit_parameters: bool,
        successor_seats: Option<usize>,
        build: impl FnOnce(&Self, BlockHeader) -> SignedBlock,
    ) -> (Self, Vec<SumeragiFinalityProof>) {
        let parameters = crate::parameter::system::SumeragiNposParameters {
            epoch_length_blocks: NonZeroU64::new(3).unwrap(),
            finality_margin_blocks: 1,
            evidence_horizon_blocks: 3,
            activation_lag_blocks: 1,
            slashing_delay_blocks: 3,
            ..Default::default()
        };
        parameters.validate().unwrap();
        let mut fixture = Self::start_with_selected_npos_parameters(
            &format!("ordinary-load-npos-schedule-{seats}"),
            SumeragiConsensusMode::Npos,
            crate::block::consensus::SumeragiRootScope::Global,
            explicit_parameters,
            parameters,
            seats,
        );
        let mut chain = vec![fixture.genesis_proof().clone()];
        Self::append_short_epoch(&mut fixture, &mut chain, successor_seats, build);
        (fixture, chain)
    }

    fn append_short_epoch(
        fixture: &mut Self,
        chain: &mut Vec<SumeragiFinalityProof>,
        successor_seats: Option<usize>,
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
        let replacement = successor_seats.map(|size| {
            let mut keys = (0..size)
                .map(|seat| {
                    KeyPair::from_seed(
                        vec![40 * u8::try_from(epoch).unwrap() + u8::try_from(seat).unwrap(); 32],
                        Algorithm::BlsNormal,
                    )
                })
                .collect::<Vec<_>>();
            keys.sort_by_key(|k| k.public_key().try_to_bytes().unwrap().1.to_vec());
            let validators: Vec<_> = keys
                .iter()
                .map(|k| FinalityValidator {
                    public_key: k.public_key().clone(),
                    proof_of_possession: bls_normal_pop_prove(k.private_key()).unwrap(),
                })
                .collect();
            successor.committee = validators
                .iter()
                .map(|v| ValidatorCommitteeMemberV1 {
                    validator: PeerId::new(v.public_key.clone()),
                    proof_of_possession: v.proof_of_possession.clone(),
                })
                .collect();
            successor.authorization.decision = ValidatorEpochDecisionV1::Activate;
            successor.authorization.transition_id = Hash::new(
                [
                    b"fixture frozen activation".as_slice(),
                    &epoch.to_be_bytes(),
                ]
                .concat(),
            )
            .into();
            successor.authorization.authority_generation += 1;
            successor.authorization.authority_id = successor.generation().generation_id().unwrap();
            (keys, validators)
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
                    preparation: None,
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
        assert_eq!(chain.len(), 7);
        for (proof, seats) in chain.iter().zip([4, 4, 4, 7, 7, 7, 4]) {
            assert_eq!(proof.committee.len(), seats);
            assert_eq!(verifier.verify(proof).unwrap().height(), proof.height());
        }
    }

    fn verify_disjoint_activation((incumbent, next): (usize, usize)) {
        let (fixture, chain) = NativeFinalityFixture::short_npos_activation_chain(incumbent, next);
        let [genesis, preboundary, boundary, successor] = chain.as_slice() else {
            panic!("four fixture heights");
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
        for proof in [genesis, preboundary, boundary] {
            verifier.verify(proof).unwrap();
        }
        let mut substituted = successor.clone();
        substituted.committee.clone_from(&boundary.committee);
        assert!(verifier.verify(&substituted).is_err());
        assert_eq!(verifier.verify(successor).unwrap().height(), 4);
    }
}
