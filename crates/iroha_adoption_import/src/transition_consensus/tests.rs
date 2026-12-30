use super::*;
use crate::{
    genesis_stakes::{GenesisSelfStakeV1, stage_genesis_stakes},
    tests::{bytes, list, vectors},
};
use iroha_crypto::{Algorithm, KeyPair, bls_normal_pop_prove};
use iroha_data_model::{
    nexus::ValidatorElectionPolicyV1,
    parameter::system::SumeragiNposParameters,
    sumeragi::epoch::{
        BeaconEpochBindingV1, InstalledBeaconEpochBindingV1, ValidatorEpochBoundaryV1,
    },
    sumeragi_finality::ScheduledSlot,
};
use iroha_model_base::peer::PeerId;
use iroha_primitives::numeric::Quantity;

fn proof(height: u64) -> SumeragiFinalityProof {
    let bytes = crate::archive_fixture::proof(height);
    norito::decode_canonical_with_limits(bytes, norito::canonical_decode_limits(bytes.len()))
        .unwrap()
}

fn source() -> (TransitionConsensus, TairaSourceAnchorV1) {
    let origin = TairaOriginV1::authenticate(&proof(1)).unwrap();
    let mut progress = Progress::begin(&origin).unwrap();
    let mut history = origin.into_history();
    let second = history.advance_with_source_anchor(&proof(2)).unwrap();
    progress.advance(&second).unwrap();
    let cut = progress.finish(history.clone(), &second).unwrap();
    let third = history.advance_with_source_anchor(&proof(3)).unwrap();
    (cut, third)
}

#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
#[test]
fn next_authority_is_the_exact_already_scheduled_native_context() {
    let (cut, third) = source();
    assert_eq!(cut.schedule().tip(), Some(2));
    assert_eq!(cut.next().unwrap().height, 3);
    let bytes = cut.projection_bytes().unwrap();
    let projection: TairaNposProjectionV1 = norito::decode_canonical(&bytes).unwrap();
    assert_eq!(projection.schedule, *cut.schedule());
    assert_eq!(projection.obligations, cut.obligations().unwrap());
    assert_eq!(projection.tip, cut.history.tip());
    assert_eq!(projection.pulses, *cut.pulses());
    assert_eq!(projection.preparations, *cut.preparations());
    assert_eq!(
        cut.next().unwrap().epoch,
        third.commitment().schedule.current
    );
    let next = cut
        .candidate_schedule(&third.commitment().schedule)
        .unwrap();
    assert_eq!(next.tip(), Some(3));
    let obligations = cut.obligations().unwrap();
    assert_eq!(obligations.live.len(), 4);
    for seat in third.committee() {
        let key = seat.validator.public_key();
        assert_eq!(
            obligations.live[key],
            third
                .commitment()
                .schedule
                .current
                .authorization
                .last_height
        );
        assert!(obligations.historical[key] >= obligations.live[key]);
    }
    cut.verify_projection(cut.schedule(), cut.pulses(), &BTreeMap::new())
        .unwrap();
    assert_eq!(
        cut.verify_projection(&next, cut.pulses(), &BTreeMap::new()),
        Err(TransitionError::Schedule)
    );
}

#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
#[test]
fn replayed_substituted_or_foreign_candidate_cannot_rewrite_authority() {
    let (cut, third) = source();
    let candidate = third.commitment().schedule.clone();
    let mut bad = candidate.clone();
    bad.current.committee.swap(0, 1);
    assert!(cut.candidate_schedule(&bad).is_err());
    bad = candidate.clone();
    bad.current.mode = ConsensusMode::Permissioned;
    assert!(cut.candidate_schedule(&bad).is_err());
    bad = candidate.clone();
    bad.height += 1;
    assert!(cut.candidate_schedule(&bad).is_err());
    bad = candidate.clone();
    bad.current.leader_seed[0] ^= 1;
    assert!(cut.candidate_schedule(&bad).is_err());
    assert!(cut.verify_successors(&proof(2), &proof(3)).is_err());
    assert!(cut.verify_successors(&proof(3), &proof(3)).is_err());
    assert_eq!(cut.schedule().tip(), Some(2));
    assert!(cut.candidate_schedule(&candidate).is_ok());
}

#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
#[test]
fn wrong_cut_or_duplicate_edge_is_refused() {
    let origin = TairaOriginV1::authenticate(&proof(1)).unwrap();
    let mut progress = Progress::begin(&origin).unwrap();
    let mut history = origin.into_history();
    let second = history.advance_with_source_anchor(&proof(2)).unwrap();
    progress.advance(&second).unwrap();
    assert_eq!(progress.advance(&second), Err(TransitionError::Schedule));
    let third = history.advance_with_source_anchor(&proof(3)).unwrap();
    assert!(progress.finish(history, &third).is_err());
}

/// The same epoch with another leader seed. No block of the real epoch continues it.
#[cfg(feature = "native-successor")]
fn reseeded(schedule: &ScheduleOutcome, byte: usize) -> ScheduleOutcome {
    let mut schedule = schedule.clone();
    schedule.current.leader_seed[byte] ^= 1;
    for slot in [&mut schedule.next, &mut schedule.after_next] {
        let ScheduledSlot::Ready(slot) = slot else {
            panic!("the epoch goes on");
        };
        slot.epoch.leader_seed[byte] ^= 1;
    }
    schedule
}

/// Nobody here can sign an archived block again. So the test turns the case round: the block is
/// the real one, and the reader holds another epoch than the one that finalized it.
#[cfg(feature = "native-successor")]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
#[test]
fn a_block_that_the_held_epoch_did_not_finalize_passes_only_with_its_own_entry() {
    let origin = TairaOriginV1::authenticate(&proof(1)).unwrap();
    let mut history = origin.clone().into_history();
    let second = history.advance_with_source_anchor(&proof(2)).unwrap();
    let real = second.commitment().schedule.clone();
    let foreign = reseeded(&real, 0);
    let mut walk = history
        .clone()
        .with_test_committee_for_tests(foreign.clone());
    let third = history.advance_with_source_anchor(&proof(3)).unwrap();

    let advance = |anchor: &TairaSourceAnchorV1| {
        let mut progress = Progress::begin(&origin).unwrap();
        progress.advance(&second).unwrap();
        let applied = ScheduledSlot::Ready(ScheduledConfig {
            height: foreign.height,
            epoch: foreign.current.clone(),
            params: *foreign.next.params(),
        });
        progress.schedule = ConsensusSchedule::from_owned_entries(vec![
            applied,
            foreign.next.clone(),
            foreign.after_next.clone(),
        ])
        .unwrap();
        progress.advance(anchor)
    };
    // With an empty table the reader compares the block with the epoch that it holds.
    assert_eq!(advance(&third), Err(TransitionError::Schedule));
    // The name alone is not enough. A walk must have verified the block with it.
    TairaHistoryV1::use_test_committee_before_archived(third.result(), real);
    assert_eq!(advance(&third), Err(TransitionError::Schedule));
    walk.advance(&proof(3)).unwrap();
    assert_eq!(advance(&third), Ok(()));

    // Another block at this height is refused as before.
    let unknown = *b"no block has this result either.";
    let schedule = reseeded(&third.commitment().schedule, 1);
    TairaHistoryV1::use_test_committee_before_archived(unknown, schedule);
    let changed = third.clone().with_test_schedule_for_tests(&unknown);
    assert_ne!(changed.commitment(), third.commitment());
    assert_eq!(advance(&changed), Err(TransitionError::Schedule));
    // So is the named block, if the reader does not stand directly before it.
    let mut early = Progress::begin(&origin).unwrap();
    assert_eq!(early.advance(&third), Err(TransitionError::Schedule));
}

/// The last block of epoch 1 and of epoch 2 in [`with_an_open_election`].
const NEXT_LAST: u64 = 3_601;
const FROZEN_LAST: u64 = 7_201;

fn strangers() -> Vec<ValidatorCommitteeMemberV1> {
    [0xD1, 0xD2, 0xD3]
        .map(|seed| {
            let key = KeyPair::from_seed(vec![seed; 32], Algorithm::BlsNormal);
            ValidatorCommitteeMemberV1 {
                validator: PeerId::new(key.public_key().clone()),
                proof_of_possession: bls_normal_pop_prove(key.private_key()).unwrap(),
            }
        })
        .to_vec()
}

#[test]
fn a_frozen_election_only_extends_the_duty_of_an_incumbent() {
    let mut chosen = strangers();
    let mut live = BTreeMap::new();
    for seed in 1..=4 {
        let key = KeyPair::from_seed(vec![seed; 32], Algorithm::BlsNormal);
        live.insert(key.public_key().clone(), NEXT_LAST);
        if seed == 1 {
            chosen.push(ValidatorCommitteeMemberV1 {
                validator: PeerId::new(key.public_key().clone()),
                proof_of_possession: bls_normal_pop_prove(key.private_key()).unwrap(),
            });
        }
    }
    let mut expected = live.clone();
    expected.insert(chosen[3].validator.public_key().clone(), FROZEN_LAST);
    extend_live(&mut live, &chosen, FROZEN_LAST);
    assert_eq!(live, expected);
    extend_live(&mut live, &chosen, NEXT_LAST);
    assert_eq!(live, expected);
}

/// The fixture cut with an open election. Block 3 belongs to epoch 1, and block 1 has chosen
/// the committee of epoch 2: the first of the four validators and three strangers.
fn with_an_open_election() -> TransitionConsensus {
    let (mut cut, third) = source();
    let mut next = cut.next().unwrap().clone();
    let authorization = &mut next.epoch.authorization;
    authorization.epoch = 1;
    authorization.first_height = 2;
    authorization.last_height = NEXT_LAST;
    authorization.decision = ValidatorEpochDecisionV1::Retain;
    authorization.previous_authorization_id = [1; 32];
    authorization.beacon = BeaconEpochBindingV1::Installed(InstalledBeaconEpochBindingV1 {
        session_id: [2; 32],
        transcript_hash: [3; 32],
    });
    let authorization = next.epoch.authorization;
    let mut committee = strangers();
    committee.push(next.epoch.committee[0].clone());
    committee.sort_by(|left, right| left.validator.cmp(&right.validator));
    let policy = SumeragiNposParameters::default();
    let preparation = ValidatorCommitteePreparationV1 {
        version: 1,
        network_id: next.epoch.network_id,
        selection_epoch: 0,
        selection_height: 1,
        selection_anchor: proof(1).block_header.hash(),
        target_epoch: 2,
        first_height: NEXT_LAST + 1,
        last_height: FROZEN_LAST,
        authority_generation: authorization.authority_generation + 1,
        preparing_authorization_id: authorization.authorization_id().unwrap(),
        election_seed: [4; 32],
        eligibility: ValidatorElectionPolicyV1 {
            epoch_length_blocks: FROZEN_LAST - NEXT_LAST,
            ..ValidatorElectionPolicyV1::from_npos_parameters(&policy).unwrap()
        },
        committee,
    };
    let slots = [2, 3, 4].map(|height| {
        ScheduledSlot::Ready(ScheduledConfig {
            height,
            ..next.clone()
        })
    });
    cut.state.schedule = ConsensusSchedule::from_owned_entries(slots.to_vec()).unwrap();
    let mut selecting = third.commitment().clone();
    selecting.height = 1;
    selecting.beacon = None;
    selecting.schedule.boundary = Some(ValidatorEpochBoundaryV1 {
        version: 1,
        height: 1,
        predecessor_context_id: [5; 32],
        selection_anchor: preparation.selection_anchor,
        next: next.epoch,
        preparation: Some(preparation),
    });
    cut.state.retain(&selecting).unwrap();
    assert!(cut.preparations()[&2].outcome.is_none());
    cut
}

#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
#[test]
fn a_chosen_account_without_an_office_has_no_duty() {
    let cut = with_an_open_election();
    let obligations = cut.obligations().unwrap();
    let offices = cut.next().unwrap().epoch.committee.iter();
    let offices = offices.map(|seat| seat.validator.public_key().clone());
    assert_eq!(
        obligations.live.keys().cloned().collect::<BTreeSet<_>>(),
        offices.collect::<BTreeSet<_>>()
    );
    // The import of the stakes compares the two maps.
    assert_eq!(obligations.historical, obligations.live);
}

#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
#[test]
fn a_chosen_validator_in_office_keeps_its_duty_until_the_later_height() {
    let cut = with_an_open_election();
    let obligations = cut.obligations().unwrap();
    let duties = cut.next().unwrap().epoch.committee.iter();
    let duties = duties.map(|seat| obligations.live[seat.validator.public_key()]);
    assert_eq!(
        duties.collect::<Vec<_>>(),
        [FROZEN_LAST, NEXT_LAST, NEXT_LAST, NEXT_LAST]
    );
}

/// A committee that was only chosen does not stop the import of the stakes. A fifth account
/// that signed a block of the original network still does.
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
#[test]
fn an_account_that_really_served_still_stops_the_import_of_the_stakes() {
    let mut cut = with_an_open_election();
    let data = vectors();
    let owners = list(&data, "positive").iter();
    let mut stakes = Vec::new();
    for (seat, owner) in cut.next().unwrap().epoch.committee.iter().zip(owners) {
        for lane in [0, 2] {
            stakes.push(GenesisSelfStakeV1 {
                lane,
                retired: bytes(owner, "retired_id_hex"),
                peer: seat.validator.public_key().clone(),
                principal: Quantity::one(),
            });
        }
    }
    stage_genesis_stakes(&stakes, &cut.obligations().unwrap()).unwrap();

    let (_, third) = source();
    let mut served = third.commitment().clone();
    served.schedule.current.committee[0] = strangers().remove(0);
    cut.state.retain(&served).unwrap();
    let obligations = cut.obligations().unwrap();
    assert_eq!(
        (obligations.historical.len(), obligations.live.len()),
        (5, 4)
    );
    assert_eq!(
        stage_genesis_stakes(&stakes, &obligations),
        Err(TransitionError::Election)
    );
}
