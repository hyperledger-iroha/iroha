//! Reconcile a signed PQ draw against independent pre-opening and post-opening ledgers.
use super::*;
use crate::sumeragi::schedule::{
    ChainParamsRecord, ConsensusSchedule, RetainedConsensusSchedule, ScheduledConfig, ScheduledSlot,
};
use iroha_data_model::{
    nexus::{PqSeatReadinessV1, ValidatorCommitteeTransitionV1},
    sumeragi::epoch::ValidatorEpochDecisionV1,
    sumeragi_finality::{pq_beacon::fixture, test_fixtures::NativeFinalityFixture},
};

#[test]
fn pq_opening_preserves_the_draw_and_cancels_a_slashed_target() {
    // Four compatible World images and two epochs of original native decisions.
    std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(compare_election_cuts)
        .unwrap()
        .join()
        .unwrap();
}

fn compare_election_cuts() {
    let mut chain = NativeFinalityFixture::start_pq_beacon("pq-election-cut");
    let mut reader = chain.verifier();
    let mut hashes = vec![chain.genesis_proof().block_header.hash()];
    let pulse =
        |chain: &mut NativeFinalityFixture,
         reader: &mut iroha_data_model::sumeragi_finality::SumeragiFinalityVerifier| {
            let round = chain.pq_beacon_round();
            let wire = norito::encode_canonical(&fixture::proposal(&round)).unwrap();
            let work = chain.block_with_submitted_work(chain.next_header());
            let proof = chain.certify_beacon_freeze(work, &round.freeze_marker(&wire).unwrap());
            let parent = reader.verify(&proof).unwrap();
            let frozen = round.freeze(&parent, &wire).unwrap();
            let opening = fixture::opening(&round, *frozen.parent(), &[0, 1]);
            let wire = norito::encode_canonical(&opening).unwrap();
            let draw = frozen.verify_opening(&wire).unwrap();
            let block = reader
                .verify(&chain.certify_pq_draw(&draw.control()))
                .unwrap();
            assert_eq!(frozen.verify_pulse(&block, &wire).unwrap(), draw);
            (parent.header().hash(), block, draw)
        };
    let (freeze, block, first) = pulse(&mut chain, &mut reader);
    hashes.extend([freeze, block.header().hash()]);
    let [boundary, successor] = chain.certify_pq_boundary(&first, Some(4));
    let selection = reader.verify(&boundary).unwrap();
    let next = reader.verify(&successor).unwrap();
    hashes.extend([selection.header().hash(), next.header().hash()]);
    let (freeze, block, draw) = pulse(&mut chain, &mut reader);
    hashes.extend([freeze, block.header().hash()]);
    let current = &block.commitment().schedule.current;
    let preparation = selection
        .commitment()
        .schedule
        .boundary
        .as_ref()
        .unwrap()
        .preparation
        .clone()
        .unwrap();
    // The H4 fixture uses 40 * target_epoch + index for its synthetic signers.
    let mut keys = (80..84u8)
        .map(|seed| KeyPair::from_seed(vec![seed; 32], Algorithm::MlDsa))
        .collect::<Vec<_>>();
    keys.sort_by_key(|k| k.public_key().try_to_bytes().unwrap().1.to_vec());
    let pq_readiness = keys
        .iter()
        .enumerate()
        .map(|(index, signer)| {
            let validator_index = u32::try_from(index).unwrap();
            let message = preparation.pq_readiness_message(validator_index).unwrap();
            let signature =
                iroha_crypto::Signature::try_new(signer.private_key(), &message).unwrap();
            PqSeatReadinessV1 {
                validator_index,
                signature: signature.payload().to_vec(),
            }
        })
        .collect();
    let transition = ValidatorCommitteeTransitionV1 {
        preparation,
        credentials: None,
        readiness: Vec::new(),
        pq_readiness,
        outcome: None,
    };
    transition.validate().unwrap();
    let budget = AllocationBudget::new(16 << 20);
    let cut = |height, minimum: u64, bond| {
        let parameters = SumeragiNposParameters {
            min_self_bond: minimum.into(),
            epoch_length_blocks: NonZeroU64::new(4).unwrap(),
            max_validators: 4,
            finality_margin_blocks: 1,
            evidence_horizon_blocks: 4,
            activation_lag_blocks: 1,
            slashing_delay_blocks: 4,
            ..Default::default()
        };
        let (mut world, policy, _, _) = custody_pool_with_policy(keys.clone(), parameters, bond);
        world
            .validator_committee_transitions
            .insert(2, transition.clone());
        let params = ChainParamsRecord::from_parameters(world.view().parameters().sumeragi());
        let ready = |height| {
            ScheduledSlot::Ready(ScheduledConfig {
                height,
                epoch: current.clone(),
                params,
            })
        };
        let slots = match height {
            6 => vec![ready(6), ready(7), ready(8)],
            7 => vec![
                ready(7),
                ready(8),
                ScheduledSlot::PendingBoundary {
                    height: 9,
                    boundary_height: 8,
                    predecessor_context_id: current.context_id().unwrap(),
                    params,
                },
            ],
            _ => unreachable!(),
        };
        let graph = ConsensusSchedule::from_owned_entries(slots).unwrap();
        let mut cell = world.consensus_schedule.block();
        *cell.get_mut() = RetainedConsensusSchedule::admit(&graph, &budget).unwrap();
        cell.commit();
        (world, policy)
    };
    let (before, policy) = cut(6, 1000, 1000);
    let (after, changed) = cut(7, 1001, 1000);
    let (slashed, _) = cut(7, 1001, 999);
    let (below, _) = cut(6, 1000, 999);
    assert_eq!(policy, transition.preparation.eligibility);
    crate::smartcontracts::isi::staking::tests::assert_pq_opening_guard(&before.view());
    let decide = |original: &World, latest: &World| {
        let (original, latest) = (original.view(), latest.view());
        let inputs = boundary_inputs(
            &latest,
            &hashes,
            current,
            &policy,
            8,
            &budget,
            &original,
            Some(draw),
        )
        .unwrap()
        .unwrap();
        owned::materialize(&inputs, &budget).unwrap()
    };
    let active = decide(&before, &after);
    let canceled = decide(&before, &slashed);
    assert_eq!(
        active.boundary().next.authorization.decision,
        ValidatorEpochDecisionV1::Activate
    );
    assert_eq!(
        canceled.boundary().next.authorization.decision,
        ValidatorEpochDecisionV1::RetainAndCancel
    );
    assert_eq!(canceled.boundary().next.committee, current.committee);
    let future = canceled.boundary().preparation.as_ref().unwrap();
    assert_eq!(future.eligibility, policy);
    assert_eq!(
        future.committee,
        active.boundary().preparation.as_ref().unwrap().committee
    );
    assert_eq!(future.election_seed, draw.election_seed());
    // A penalty is not a missed readiness signature. Selection and the
    // durable renewal check must agree even with zero signatures.
    let mut terminal = transition.clone();
    terminal.outcome = Some(canceled.boundary().next.authorization);
    for missing in 0..=keys.len() {
        terminal.validate().unwrap();
        let excluded = CancelledPreparation {
            attempt: &terminal,
            pq: true,
            incumbents: &current.committee,
        };
        for (index, seat) in terminal.preparation.committee.iter().enumerate() {
            assert_eq!(excluded.defer_candidate(&seat.validator), index < missing);
            assert_eq!(
                missed_readiness(&terminal, &seat.validator),
                index < missing
            );
        }
        if missing < keys.len() {
            terminal.pq_readiness.remove(0);
        }
    }
    // Funds restored after disclosure cannot qualify a target that missed the cut.
    assert_eq!(
        decide(&below, &after)
            .boundary()
            .next
            .authorization
            .decision,
        ValidatorEpochDecisionV1::RetainAndCancel
    );
    assert!(
        boundary_inputs(
            &after.view(),
            &hashes,
            current,
            &changed,
            8,
            &budget,
            &before.view(),
            Some(draw)
        )
        .is_err()
    );
}
