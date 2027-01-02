//! Focused transition, frozen binding, liability and allocation controls.
//!
//! Structural planning tests supply explicit checked committee inputs; only native-chain
//! tests qualify source execution. No fixture creates a production verifier shortcut.

use super::*;
use crate::smartcontracts::isi::sccp::test_support::{
    authority, blank_state, generation_fixture_data, header, install_seats, ml_dsa_voters,
};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    account::AccountId,
    nexus::{PublicLaneValidatorRecord, PublicLaneValidatorStatus},
    sccp::generation::SccpGenerationMemberV1,
};
use iroha_model_base::{metadata::Metadata, topology::LaneId};
use std::num::NonZeroU64;

fn peers(seed: u8, count: u8) -> Vec<PeerId> {
    let mut peers = (seed..seed + count)
        .map(|seed| {
            PeerId::new(
                KeyPair::from_seed(vec![seed; 32], Algorithm::BlsNormal)
                    .public_key()
                    .clone(),
            )
        })
        .collect::<Vec<_>>();
    peers.sort();
    peers
}
fn at(height: u64, time: u64) -> BlockHeader {
    BlockHeader::new(NonZeroU64::new(height).unwrap(), None, None, time, 0)
}
fn inputs<'a>(
    height: u64,
    roster: &'a [PeerId],
    next: Option<&'a [PeerId]>,
) -> SccpHeightInputsV1<'a> {
    use super::super::height::SccpRosterV1;
    SccpHeightInputsV1 {
        mode: ConsensusMode::Npos,
        height,
        epoch: 0,
        epoch_end_height: if next.is_some() { height } else { height + 100 },
        roster: SccpRosterV1::from_peers(roster).unwrap(),
        next_roster: next.map(|peers| SccpRosterV1::from_peers(peers).unwrap()),
    }
}
fn seed(stx: &mut StateTransaction<'_, '_>, peers: &[PeerId]) {
    let parameters = SccpParametersV1::taira_default();
    let seats = OutboundSeats::read(&*stx.world).unwrap();
    let committee = Committee::with_seats(peers, &seats).unwrap();
    let generation = prepare_record(
        stx,
        &committee,
        Creation {
            generation: 1,
            cause: SccpGenerationCauseV1::Genesis,
            start_height: 1,
            timestamp_ms: 1_000,
            liability_clock: 1_000,
        },
        &parameters,
    )
    .unwrap();
    store::parameters::set(stx, Some(parameters));
    install_genesis(stx, generation).unwrap();
}

#[test]
fn epoch_guard_checks_zero_exact_floor_and_overflow_without_wrapping() {
    use crate::smartcontracts::isi::sccp::params::validate_epoch;
    assert!(validate_epoch(0, u64::MAX).is_err());
    assert!(validate_epoch(u64::MAX, 0).is_err());
    assert!(validate_epoch(3_599, 1_000).is_err());
    assert!(validate_epoch(3_600, 1_000).is_ok());
    assert!(validate_epoch(u64::MAX, u64::MAX).is_err());
}

#[test]
fn key_change_beats_heartbeat_and_keeps_outgoing_certificate_generation() {
    let state = blank_state();
    let parameters = SccpParametersV1::taira_default();
    let candidate = at(2, 1_000 + parameters.committee_heartbeat_ms);
    let mut block = state.block(candidate);
    let mut stx = block.transaction();
    let original = peers(1, 4);
    let successor = peers(10, 7);
    seed(&mut stx, &original);
    let source = inputs(2, &original, Some(&successor));
    let prepared = plan(&stx, &candidate, Some(&source)).unwrap();
    assert_eq!(prepared.generation, 1);
    assert_eq!(
        prepared.rotation.as_ref().unwrap().cause,
        SccpGenerationCauseV1::KeyChange
    );
    assert_eq!(prepared.rotation.as_ref().unwrap().keys.len(), 7);
    let next_root = prepared.next_committee_root;
    prepared.publish(&mut stx).unwrap();
    assert_eq!(*store::committee_current::get(&*stx.world), 2);
    assert_eq!(
        store::committee_generations::get(&*stx.world, &1)
            .unwrap()
            .end
            .unwrap()
            .next_committee_root,
        next_root
    );
    let new = store::committee_generations::get(&*stx.world, &2).unwrap();
    assert_eq!(
        (new.start_height, new.start_timestamp_ms),
        (3, timestamp_ms(&candidate))
    );
    assert!(new.end.is_none());
}

#[test]
fn key_change_before_heartbeat_requires_rotation_at_the_original_boundary() {
    let state = blank_state();
    let candidate = at(2, 1_001);
    let mut block = state.block(candidate);
    let mut stx = block.transaction();
    let original = peers(1, 4);
    let successor = peers(10, 7);
    seed(&mut stx, &original);
    let source = inputs(2, &original, Some(&successor));
    let prepared = plan(&stx, &candidate, Some(&source)).unwrap();
    assert!(
        prepared.rotation.is_some(),
        "a changed native boundary committee must rotate before the heartbeat deadline"
    );
    assert_eq!(prepared.generation, 1);
    assert_eq!(
        prepared.rotation.as_ref().unwrap().cause,
        SccpGenerationCauseV1::KeyChange
    );
    let successor_root = Committee::read(&successor).unwrap().root;
    assert_eq!(prepared.next_committee_root, successor_root);
    assert_eq!(
        prepared.committee_root,
        Committee::read(&original).unwrap().root,
        "SC2 boundary header must retain the outgoing committee root"
    );
    prepared.publish(&mut stx).unwrap();
    assert_eq!(*store::committee_current::get(&*stx.world), 2);
    assert_eq!(
        store::committee_generations::get(&*stx.world, &2)
            .unwrap()
            .start_height,
        3
    );
}

#[test]
fn unchanged_committee_has_only_the_exact_heartbeat_trigger() {
    let state = blank_state();
    let original = peers(1, 4);
    let deadline = 1_000 + SccpParametersV1::taira_default().committee_heartbeat_ms;
    let mut block = state.block(at(2, deadline));
    let mut stx = block.transaction();
    seed(&mut stx, &original);
    let source = inputs(2, &original, None);
    let early = plan(&stx, &at(2, deadline - 1), Some(&source)).unwrap();
    assert!(early.rotation.is_none());
    assert_eq!(early.validity_ms, 0);
    let due = plan(&stx, &at(2, deadline), Some(&source)).unwrap();
    assert_eq!(
        due.rotation.as_ref().unwrap().cause,
        SccpGenerationCauseV1::Heartbeat
    );
    assert_eq!(due.next_committee_root, due.committee_root);
    assert_eq!(due.generation, 1);
}

#[test]
fn missing_wrong_height_unsorted_duplicate_and_incomplete_boundary_inputs_leave_generation_unchanged()
 {
    let state = blank_state();
    let candidate = header(2);
    let mut block = state.block(candidate);
    let mut stx = block.transaction();
    let original = peers(1, 4);
    seed(&mut stx, &original);
    assert!(matches!(
        plan(&stx, &candidate, None),
        Err(GenerationError::Degraded(Degraded::MissingInputs))
    ));
    let mut unsorted = original.clone();
    unsorted.swap(0, 1);
    let mut duplicate = original.clone();
    duplicate[1] = duplicate[0].clone();
    let mut incomplete = inputs(2, &original, Some(&original));
    incomplete.next_roster = None;
    let cases = [
        inputs(3, &original, None),
        inputs(2, &unsorted, None),
        incomplete,
        inputs(2, &duplicate, None),
    ];
    for source in cases {
        assert!(matches!(
            plan(&stx, &candidate, Some(&source)),
            Err(GenerationError::Degraded(Degraded::InvalidInputs))
        ));
        assert_eq!(*store::committee_current::get(&*stx.world), 1);
        assert_eq!(store::committee_generations::len(&*stx.world), 1);
        assert!(
            store::committee_generations::get(&*stx.world, &1)
                .unwrap()
                .end
                .is_none()
        );
    }
}

#[test]
fn resync_uses_real_native_parent_time_then_boundary_rotates_again() {
    use crate::{
        state::World,
        sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
    };
    let chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
    let parent = chain.state().view().native_execution_tip().unwrap();
    let candidate = at(2, 5_000);
    let mut block = chain.state().block(candidate);
    let mut stx = block.transaction();
    let previous = peers(1, 4);
    let current = peers(10, 7);
    let next = peers(20, 4);
    seed(&mut stx, &previous);
    let source = inputs(2, &current, Some(&next));
    let prepared = plan(&stx, &candidate, Some(&source)).unwrap();
    assert_eq!(
        prepared.generation, 2,
        "SC23 a missed committee change must create the original resync generation"
    );
    assert_eq!(
        prepared.resync.as_ref().unwrap().cause,
        SccpGenerationCauseV1::Resync
    );
    assert_eq!(prepared.resync.as_ref().unwrap().start_height, 2);
    assert_eq!(
        prepared
            .old_end
            .as_ref()
            .unwrap()
            .end
            .unwrap()
            .end_timestamp_ms,
        parent.creation_time_ms()
    );
    assert_eq!(prepared.rotation.as_ref().unwrap().generation, 3);
    prepared.publish(&mut stx).unwrap();
    assert_eq!(*store::committee_current::get(&*stx.world), 3);
    let restored = store::committee_generations::get(&*stx.world, &2).unwrap();
    assert_eq!(restored.keys.len(), 7);
    assert_eq!(restored.end.unwrap().end_height, 2);
    assert_eq!(
        store::committee_generations::get(&*stx.world, &3)
            .unwrap()
            .keys
            .len(),
        4
    );
}

fn registration(peer: PeerId, owner: u8, lane_id: LaneId) -> PublicLaneValidatorRecord {
    let validator = authority(owner);
    PublicLaneValidatorRecord {
        lane_id,
        validator: validator.clone(),
        peer_id: peer,
        stake_account: validator,
        total_stake: 1_u64.into(),
        self_stake: 1_u64.into(),
        metadata: Metadata::default(),
        status: PublicLaneValidatorStatus::Active,
        activation_height: 1,
        election_exit_height: None,
        deactivation_height: None,
    }
}
#[test]
fn frozen_member_binding_rejects_ambiguous_or_inactive_registration() {
    let state = blank_state();
    let mut block = state.block(header(2));
    let mut stx = block.transaction();
    let peer = peers(1, 4).remove(0);
    let lane = LaneId::SINGLE;
    assert!(stx.is_lane_active_for_authority(lane));
    assert_eq!(stx.staking_authority_lane(lane), Some(lane));
    let first = registration(peer.clone(), 1, lane);
    let second = registration(peer.clone(), 2, lane);
    stx.world
        .public_lane_validators
        .insert((lane, first.validator.clone()), first.clone());
    assert_eq!(
        member_for_peer(&stx, &peer, 2).unwrap().validator,
        &first.validator
    );
    stx.world
        .public_lane_validators
        .insert((lane, second.validator.clone()), second.clone());
    assert!(
        member_for_peer(&stx, &peer, 2).is_none(),
        "ambiguity never selects by map order"
    );
    stx.world
        .public_lane_validators
        .remove((lane, second.validator));
    assert!(member_for_peer(&stx, &peer, 0).is_none());
    let mut ended = first.clone();
    ended.deactivation_height = Some(2);
    stx.world
        .public_lane_validators
        .insert((lane, first.validator), ended);
    assert!(member_for_peer(&stx, &peer, 2).is_none());
    assert!(member_for_peer(&stx, &peer, 1).is_some());
}

#[test]
fn destination_progress_is_strict_and_bounded_and_never_rewrites_clearance() {
    use crate::smartcontracts::isi::sccp::test_support::sample_route;
    use iroha_data_model::{
        bridge::SccpNetworkV1,
        sccp::light_client::{
            SccpLcHeadV1, SccpLcPointV1, SccpLightClientParamsV1, SccpLightClientV1,
        },
    };
    let state = blank_state();
    let mut block = state.block(header(2));
    let mut stx = block.transaction();
    let peers = peers(1, 4);
    let committee = Committee::read(&peers).unwrap();
    let parameters = SccpParametersV1::taira_default();
    for id in 1..=65 {
        let mut record = prepare_record(
            &stx,
            &committee,
            Creation {
                generation: id,
                cause: if id == 1 {
                    SccpGenerationCauseV1::Genesis
                } else {
                    SccpGenerationCauseV1::Heartbeat
                },
                start_height: id,
                timestamp_ms: 1_000,
                liability_clock: 1_000,
            },
            &parameters,
        )
        .unwrap();
        record.end = Some(SccpGenerationEndV1 {
            end_height: 65,
            end_timestamp_ms: 1_000,
            next_committee_root: committee.root,
            successor_validity_ms: parameters.committee_validity_ms,
        });
        publish_record(&mut stx, record).expect("fixture generation publication");
    }
    store::liability_clock::set(&mut stx, 2_000);
    let network = SccpNetworkV1::EthereumMainnet;
    store::routes::insert(&mut stx, network, sample_route(network)).unwrap();
    clear_destinations(&mut stx).unwrap();
    assert!(
        store::committee_generations::get(&*stx.world, &1)
            .unwrap()
            .dest_cleared_lc
            .is_none(),
        "route without light client blocks clearance"
    );
    let deadline = 1_000 + parameters.committee_validity_ms;
    let mut client = SccpLightClientV1 {
        params: SccpLightClientParamsV1::defaults_for(network).unwrap(),
        head: SccpLcHeadV1 {
            latest_set_id: 1,
            latest_finalized: SccpLcPointV1 {
                source_height: 1,
                block_hash: [1; 32],
                source_time_ms: deadline,
            },
            last_progress_taira_ms: 1_000,
        },
        frozen: None,
        state_hash: [2; 32],
    };
    store::light_clients::insert(&mut stx, network, client).unwrap();
    clear_destinations(&mut stx).unwrap();
    assert!(
        store::committee_generations::get(&*stx.world, &1)
            .unwrap()
            .dest_cleared_lc
            .is_none(),
        "deadline itself is insufficient"
    );
    client.head.latest_finalized.source_time_ms += 1;
    store::light_clients::insert(&mut stx, network, client).unwrap();
    clear_destinations(&mut stx).unwrap();
    assert_eq!(
        store::committee_generations::iter(&*stx.world)
            .filter(|(_, g)| g.dest_cleared_lc == Some(2_000))
            .count(),
        64
    );
    assert!(
        store::committee_generations::get(&*stx.world, &65)
            .unwrap()
            .dest_cleared_lc
            .is_none()
    );
    store::liability_clock::set(&mut stx, 3_000);
    clear_destinations(&mut stx).unwrap();
    assert_eq!(
        store::committee_generations::get(&*stx.world, &1)
            .unwrap()
            .dest_cleared_lc,
        Some(2_000)
    );
    assert_eq!(
        store::committee_generations::get(&*stx.world, &65)
            .unwrap()
            .dest_cleared_lc,
        Some(3_000)
    );
    // A deployment registered now at generation 60 can still accept 60 and later, whatever
    // cleared them before. Earlier generations stay cleared.
    let mut record = prepare_record(
        &stx,
        &committee,
        Creation {
            generation: 66,
            cause: SccpGenerationCauseV1::Heartbeat,
            start_height: 66,
            timestamp_ms: 1_000,
            liability_clock: 1_000,
        },
        &parameters,
    )
    .unwrap();
    record.end = None;
    publish_record(&mut stx, record).expect("current generation");
    store::committee_current::set(&mut stx, 66);
    let cleared = |stx: &StateTransaction<'_, '_>, id| {
        store::committee_generations::get(&*stx.world, &id)
            .unwrap()
            .dest_cleared_lc
    };
    reopen_destinations(&mut stx, 60).unwrap();
    assert_eq!(cleared(&stx, 59), Some(2_000));
    for id in 60..=66 {
        assert_eq!(cleared(&stx, id), None, "generation {id}");
    }
    assert_eq!(
        stx.world.sccp_destination_pending_generations.len(),
        6,
        "the reopened generations are visited again, and the current one is not"
    );
    client.head.latest_finalized.source_time_ms = deadline;
    store::light_clients::insert(&mut stx, network, client).unwrap();
    clear_destinations(&mut stx).unwrap();
    assert_eq!(
        cleared(&stx, 60),
        None,
        "the destination can still be there"
    );
    client.head.latest_finalized.source_time_ms = deadline + 1;
    store::light_clients::insert(&mut stx, network, client).unwrap();
    store::liability_clock::set(&mut stx, 4_000);
    clear_destinations(&mut stx).unwrap();
    for id in 60..=65 {
        assert_eq!(cleared(&stx, id), Some(4_000), "generation {id}");
    }
}

#[test]
fn combined_resync_rotation_capacity_wait_stays_pending_until_external_release() {
    use crate::{
        state::World,
        sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
    };
    use iroha_allocation::release::ReleaseRegistration;
    use std::task::{Context, Poll, Waker};
    let chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
    let candidate = at(2, 5_000);
    let mut block = chain.state().block(candidate);
    let mut stx = block.transaction();
    seed(&mut stx, &peers(1, 4));
    let current = peers(10, 7);
    let next = peers(20, 4);
    let source = inputs(2, &current, Some(&next));
    let budget = stx.execution_budget();
    let mut waiter_reservation = budget
        .try_reserve(ReleaseRegistration::allocation_layout())
        .unwrap();
    let mut waiter = ReleaseRegistration::from_reservation(&mut waiter_reservation).unwrap();
    drop(waiter_reservation);
    let draft = draft(&stx, &candidate, Some(&source)).unwrap();
    let demand = draft.demand().unwrap();
    drop(draft);
    let occupied = budget.reserved_bytes();
    let original_limit = budget.limit_bytes();
    budget.set_limit_bytes(occupied + demand);
    let external = budget.try_reserve_bytes(1).unwrap();
    let error = match plan(&stx, &candidate, Some(&source)) {
        Err(GenerationError::Deferred(original)) => original,
        other => panic!("expected original capacity: {other:?}"),
    };
    let Some(AllocationRefusal::Capacity {
        requested_bytes,
        release,
        ..
    }) = error.allocation_refusal()
    else {
        panic!("original capacity retained")
    };
    assert_eq!(*requested_bytes, demand);
    assert_eq!(
        budget.reserved_bytes(),
        occupied + 1,
        "no partial resync payload survives or self-releases"
    );
    let mut cx = Context::from_waker(Waker::noop());
    assert_eq!(waiter.poll_wait(release, &mut cx), Poll::Pending);
    assert_eq!(store::committee_generations::len(&*stx.world), 1);
    assert!(
        store::committee_generations::get(&*stx.world, &1)
            .unwrap()
            .end
            .is_none()
    );
    // This thread owns live admitted writers, so its refunds deliberately cannot wake
    // work that would reacquire them. Model a genuinely external owner releasing credit.
    std::thread::scope(|scope| {
        scope.spawn(move || drop(external)).join().unwrap();
    });
    assert_eq!(waiter.poll_wait(release, &mut cx), Poll::Ready(()));
    let complete = plan(&stx, &candidate, Some(&source)).unwrap();
    assert_eq!(complete.generation, 2);
    assert_eq!(complete.rotation.as_ref().unwrap().generation, 3);
    drop(complete);
    assert_eq!(budget.reserved_bytes(), occupied);
    waiter.cancel();
    budget.set_limit_bytes(original_limit);
}

#[test]
fn handoff_resolves_original_registration_for_successor_tenure_and_freezes_it() {
    let state = blank_state();
    let candidate = at(2, 2_000);
    let mut block = state.block(candidate);
    let mut stx = block.transaction();
    let original = peers(1, 4);
    let next = peers(10, 7);
    seed(&mut stx, &original);
    let lane = LaneId::SINGLE;
    let mut elected = registration(next[0].clone(), 1, lane);
    elected.activation_height = 3;
    let mut departing = registration(next[1].clone(), 2, lane);
    departing.deactivation_height = Some(3);
    stx.world
        .public_lane_validators
        .insert((lane, elected.validator.clone()), elected.clone());
    stx.world
        .public_lane_validators
        .insert((lane, departing.validator.clone()), departing.clone());
    let source = inputs(2, &original, Some(&next));
    let prepared = plan(&stx, &candidate, Some(&source)).unwrap();
    let successor = prepared.rotation.as_ref().unwrap();
    assert_eq!(successor.start_height, 3);
    let frozen = successor.members[0]
        .as_ref()
        .expect("new h+1 seat is slashable");
    assert_eq!(frozen.validator, elected.validator);
    assert_eq!(frozen.activation_height, 3);
    assert!(
        successor.members[1].is_none(),
        "exclusive deactivation at h+1 cannot back its successor"
    );
    assert!(
        member_for_peer(&stx, &elected.peer_id, 1).is_none(),
        "G1 still resolves tenure at genesis"
    );
    assert!(
        member_for_peer(&stx, &elected.peer_id, 2).is_none(),
        "G7 still resolves tenure at h"
    );
    assert!(member_for_peer(&stx, &departing.peer_id, 2).is_some());
    // Changing a later registration lookup cannot rewrite the already admitted generation.
    stx.world
        .public_lane_validators
        .remove((lane, elected.validator.clone()));
    let replacement = registration(elected.peer_id.clone(), 3, lane);
    stx.world
        .public_lane_validators
        .insert((lane, replacement.validator.clone()), replacement);
    prepared.publish(&mut stx).unwrap();
    let committed = store::committee_generations::get(&*stx.world, &2).unwrap();
    assert_eq!(
        committed.members[0].as_ref().unwrap().validator,
        elected.validator
    );
    assert_eq!(committed.members[0].as_ref().unwrap().activation_height, 3);
}

#[test]
fn global_member_binding_ignores_participant_staking_registration() {
    use iroha_data_model::nexus::{DataSpaceCatalog, DataSpaceMetadata, LaneCatalog, LaneConfig};
    use iroha_model_base::topology::DataSpaceId;
    use std::num::NonZeroU32;

    let state = blank_state();
    let candidate = at(2, 2_000);
    let mut block = state.block(candidate);
    let mut stx = block.transaction();
    let participant = LaneId::new(1);
    let dataspace = DataSpaceId::new(1);
    stx.nexus.lane_catalog = LaneCatalog::new(
        NonZeroU32::new(2).unwrap(),
        vec![
            LaneConfig::default(),
            LaneConfig {
                id: participant,
                alias: "participant-root".into(),
                dataspace_id: dataspace,
                ..LaneConfig::default()
            },
        ],
    )
    .unwrap();
    stx.nexus.lane_config =
        iroha_config::parameters::actual::LaneConfig::from_catalog(&stx.nexus.lane_catalog);
    stx.nexus.dataspace_catalog = DataSpaceCatalog::new(vec![
        DataSpaceMetadata::default(),
        DataSpaceMetadata {
            id: dataspace,
            alias: "participant".into(),
            description: None,
            fault_tolerance: 1,
        },
    ])
    .unwrap();
    assert!(stx.is_lane_active_for_authority(participant));
    assert_eq!(stx.staking_authority_lane(participant), Some(participant));
    let original = peers(1, 4);
    let next = peers(10, 7);
    seed(&mut stx, &original);
    let mut global = registration(next[0].clone(), 1, LaneId::SINGLE);
    global.activation_height = 3;
    let participant_record = registration(next[0].clone(), 2, participant);
    stx.world
        .public_lane_validators
        .insert((LaneId::SINGLE, global.validator.clone()), global.clone());
    stx.world.public_lane_validators.insert(
        (participant, participant_record.validator.clone()),
        participant_record,
    );
    let source = inputs(2, &original, Some(&next));
    let prepared = plan(&stx, &candidate, Some(&source)).unwrap();
    let successor = prepared.rotation.as_ref().unwrap();
    assert_eq!(successor.start_height, 3);
    let member = successor.members[0]
        .as_ref()
        .expect("global elected signer remains slashable");
    assert_eq!(member.lane_id, LaneId::SINGLE);
    assert_eq!(member.validator, global.validator);
    assert_eq!(member.activation_height, 3);
    assert!(member_for_peer(&stx, &next[0], 2).is_none());
    let duplicate = registration(next[0].clone(), 3, LaneId::SINGLE);
    stx.world
        .public_lane_validators
        .insert((LaneId::SINGLE, duplicate.validator.clone()), duplicate);
    assert!(
        member_for_peer(&stx, &next[0], 3).is_none(),
        "duplicate global registrations remain unresolved"
    );
}

#[test]
fn destination_clearance_visits_only_bounded_pending_index_after_cleared_history() {
    for cleared_history in [0, 64, 512] {
        let state = blank_state();
        let mut block = state.block(header(2));
        let mut stx = block.transaction();
        let peers = peers(1, 4);
        let committee = Committee::read(&peers).unwrap();
        let parameters = SccpParametersV1::taira_default();
        for id in 1..=cleared_history + 65 {
            let mut record = prepare_record(
                &stx,
                &committee,
                Creation {
                    generation: id,
                    cause: if id == 1 {
                        SccpGenerationCauseV1::Genesis
                    } else {
                        SccpGenerationCauseV1::Heartbeat
                    },
                    start_height: id,
                    timestamp_ms: 1_000,
                    liability_clock: 1_000,
                },
                &parameters,
            )
            .unwrap();
            record.end = Some(SccpGenerationEndV1 {
                end_height: cleared_history + 65,
                end_timestamp_ms: 1_000,
                next_committee_root: committee.root,
                successor_validity_ms: parameters.committee_validity_ms,
            });
            if id <= cleared_history {
                record.dest_cleared_lc = Some(2_000);
            }
            publish_record(&mut stx, record).expect("fixture generation publication");
        }
        store::liability_clock::set(&mut stx, 3_000);
        assert_eq!(stx.world.sccp_destination_pending_generations.len(), 65);
        assert_eq!(
            clear_destinations(&mut stx).unwrap(),
            64,
            "work is independent of {cleared_history} cleared records"
        );
        assert_eq!(
            stx.world
                .sccp_destination_pending_generations
                .iter()
                .map(|(id, ())| *id)
                .collect::<Vec<_>>(),
            vec![cleared_history + 65]
        );
        for id in cleared_history + 1..=cleared_history + 64 {
            assert_eq!(
                store::committee_generations::get(&*stx.world, &id)
                    .unwrap()
                    .dest_cleared_lc,
                Some(3_000)
            );
        }
        assert_eq!(clear_destinations(&mut stx).unwrap(), 1);
        assert_eq!(
            clear_destinations(&mut stx).unwrap(),
            0,
            "no historical scan once work is cleared"
        );
        assert!(stx.world.sccp_destination_pending_generations.is_empty());
    }
}

#[test]
fn current_generation_planning_rejects_before_start_and_after_recorded_end() {
    use crate::smartcontracts::isi::sccp::test_support::{
        generation_fixture_data, install_generation,
    };
    let state = blank_state();
    let peers = peers(1, 4);
    let heartbeat = 1_000 + SccpParametersV1::taira_default().committee_heartbeat_ms;
    let mut block = state.block(at(2, heartbeat));
    let mut stx = block.transaction();
    seed(&mut stx, &peers);
    let source = inputs(2, &peers, None);
    plan(&stx, &at(2, heartbeat), Some(&source))
        .unwrap()
        .publish(&mut stx)
        .unwrap();
    let current =
        generation_fixture_data(store::committee_generations::get(&*stx.world, &2).unwrap());
    assert_eq!(
        (current.start_height, current.start_timestamp_ms),
        (3, heartbeat)
    );
    assert!(current.end.is_none());
    for candidate in [at(2, heartbeat), at(3, heartbeat - 1)] {
        let source = inputs(candidate.height().get(), &peers, None);
        assert!(matches!(
            plan(&stx, &candidate, Some(&source)),
            Err(GenerationError::Degraded(Degraded::InvalidGeneration))
        ));
        assert_eq!(*store::committee_current::get(&*stx.world), 2);
        assert_eq!(store::committee_generations::len(&*stx.world), 2);
        assert_eq!(
            generation_fixture_data(store::committee_generations::get(&*stx.world, &2).unwrap()),
            current
        );
    }
    let mut ended = current;
    ended.end = Some(SccpGenerationEndV1 {
        end_height: 3,
        end_timestamp_ms: heartbeat,
        next_committee_root: ended.committee_root,
        successor_validity_ms: ended.validity_ms,
    });
    install_generation(&mut stx, 2, &(ended)).unwrap();
    let source = inputs(4, &peers, None);
    assert!(matches!(
        plan(&stx, &at(4, heartbeat + 1), Some(&source)),
        Err(GenerationError::Degraded(Degraded::InvalidGeneration))
    ));
    assert_eq!(*store::committee_current::get(&*stx.world), 2);
    assert_eq!(store::committee_generations::len(&*stx.world), 2);
    assert_eq!(
        generation_fixture_data(store::committee_generations::get(&*stx.world, &2).unwrap()),
        ended
    );
}

/// The keys of BLS voters in their order.
fn bls_keys(peers: &[PeerId]) -> Vec<[u8; 48]> {
    peers
        .iter()
        .map(|peer| {
            let (algorithm, key) = peer.public_key().try_to_bytes().unwrap();
            assert_eq!(algorithm, Algorithm::BlsNormal);
            key.try_into().unwrap()
        })
        .collect()
}

/// The keys and the root of a committee that votes with BLS, by its own keys alone.
fn bls_committee(peers: &[PeerId]) -> Option<(Vec<[u8; 48]>, [u8; 32])> {
    let mut keys = Vec::new();
    for peer in peers {
        let (algorithm, key) = peer.public_key().try_to_bytes().ok()?;
        if keys.len() == 31 || algorithm != Algorithm::BlsNormal {
            return None;
        }
        keys.push(key.try_into().ok()?);
    }
    if !iroha_model_base::topology::is_valid_committee_size(keys.len())
        || !keys.is_sorted_by(|left, right| left < right)
    {
        return None;
    }
    let root = committee_root(&keys)?;
    Some((keys, root))
}

fn register(stx: &mut StateTransaction<'_, '_>, peer: &PeerId, owner: u8) {
    let record = registration(peer.clone(), owner, LaneId::SINGLE);
    stx.world
        .public_lane_validators
        .insert((LaneId::SINGLE, record.validator.clone()), record);
}
fn unregister(stx: &mut StateTransaction<'_, '_>, owner: u8) {
    stx.world
        .public_lane_validators
        .remove((LaneId::SINGLE, authority(owner)));
}
fn owners(record: &RetainedSccpGeneration) -> Vec<Option<AccountId>> {
    let owner = |member: &SccpGenerationMemberV1| member.validator.clone();
    record
        .members
        .iter()
        .map(|member| member.as_ref().map(owner))
        .collect()
}
/// Every value that a plan publishes or puts into the finality header.
fn outcome(plan: &GenerationPlan) -> impl PartialEq + core::fmt::Debug + use<> {
    let record = |value: Option<&RetainedSccpGeneration>| value.map(generation_fixture_data);
    (
        record(plan.old_end.as_ref()),
        record(plan.resync.as_ref()),
        record(plan.rotation.as_ref()),
        plan.generation,
        plan.committee_root,
        plan.next_committee_root,
        plan.validity_ms,
    )
}

#[test]
fn bls_committees_are_read_by_their_own_keys_with_and_without_seats() {
    let state = blank_state();
    let mut block = state.block(header(2));
    let mut stx = block.transaction();
    let four = peers(1, 4);
    let bare = OutboundSeats::read(&*stx.world).unwrap();
    install_seats(&mut stx, &ml_dsa_voters(4), &bls_keys(&four));
    let seated = OutboundSeats::read(&*stx.world).unwrap();
    let mut unsorted = four.clone();
    unsorted.swap(0, 1);
    let mut duplicate = four.clone();
    duplicate[1] = duplicate[0].clone();
    let mut foreign = four.clone();
    let ed25519 = KeyPair::from_seed(vec![9; 32], Algorithm::Ed25519);
    foreign[3] = PeerId::new(ed25519.public_key().clone());
    let cases = [
        (four, true),
        (peers(10, 7), true),
        (peers(1, 31), true),
        (Vec::new(), false),
        (peers(1, 3), false),
        (peers(1, 32), false),
        (unsorted, false),
        (duplicate, false),
        (foreign, false),
    ];
    for (index, (voters, valid)) in cases.iter().enumerate() {
        let expected = bls_committee(voters);
        assert_eq!(expected.is_some(), *valid, "case {index}");
        for seats in [&bare, &seated] {
            match (Committee::with_seats(voters, seats), &expected) {
                (Ok(committee), Some((keys, root))) => {
                    assert_eq!(&committee.keys[..committee.len], keys);
                    assert_eq!(committee.root, *root);
                    let order = committee.peers[..committee.len].iter().copied().flatten();
                    assert!(order.eq(voters));
                    assert!(!committee.seated);
                }
                (Err(GenerationError::Degraded(Degraded::InvalidInputs)), None) => {}
                (other, _) => panic!("case {index}: accepted {}", other.is_ok()),
            }
        }
    }
}

#[test]
fn bls_plans_are_the_same_with_seats_and_ignore_a_new_owner_behind_an_unchanged_key() {
    let state = blank_state();
    let heartbeat = 1_000 + SccpParametersV1::taira_default().committee_heartbeat_ms;
    let mut block = state.block(at(2, heartbeat));
    let mut stx = block.transaction();
    let original = peers(1, 4);
    let successor = peers(10, 7);
    for (owner, peer) in (1..).zip(&original) {
        register(&mut stx, peer, owner);
    }
    seed(&mut stx, &original);
    unregister(&mut stx, 1);
    register(&mut stx, &original[0], 9);
    let plans = |stx: &StateTransaction<'_, '_>| {
        [
            (2_000, None, None),
            (2_000, Some(&original), None),
            (heartbeat, None, Some(SccpGenerationCauseV1::Heartbeat)),
            (
                2_000,
                Some(&successor),
                Some(SccpGenerationCauseV1::KeyChange),
            ),
        ]
        .map(|(time, next, cause)| {
            let source = inputs(2, &original, next.map(Vec::as_slice));
            let prepared = plan(stx, &at(2, time), Some(&source)).unwrap();
            assert_eq!(prepared.rotation.as_ref().map(|record| record.cause), cause);
            outcome(&prepared)
        })
    };
    let bare = plans(&stx);
    install_seats(&mut stx, &ml_dsa_voters(4), &bls_keys(&original));
    assert_eq!(plans(&stx), bare);
}

#[test]
fn ml_dsa_voters_behind_unchanged_keys_start_one_generation_with_their_owners() {
    let state = blank_state();
    let candidate = at(2, 2_000);
    let mut block = state.block(candidate);
    let mut stx = block.transaction();
    let outgoing = peers(1, 4);
    let keys = bls_keys(&outgoing);
    let voters = ml_dsa_voters(4);
    for (owner, peer) in (1..).zip(&outgoing) {
        register(&mut stx, peer, owner);
    }
    for (owner, peer) in (21..).zip(&voters) {
        register(&mut stx, peer, owner);
    }
    seed(&mut stx, &outgoing);
    install_seats(&mut stx, &voters, &keys);
    // The schedule orders voters by their own identities.
    let mut roster = voters.clone();
    roster.sort();
    assert!(roster.iter().eq(voters.iter().rev()));
    let source = inputs(2, &outgoing, Some(&roster));
    let prepared = plan(&stx, &candidate, Some(&source)).unwrap();
    assert!(prepared.resync.is_none());
    assert_eq!(prepared.committee_root, committee_root(&keys).unwrap());
    assert_eq!(prepared.next_committee_root, prepared.committee_root);
    let rotation = prepared.rotation.as_ref().expect("the new owners answer");
    assert_eq!(rotation.cause, SccpGenerationCauseV1::Heartbeat);
    assert_eq!(
        rotation.cause,
        iroha_sccp::v1::finality::rotation_cause(
            prepared.committee_root,
            prepared.next_committee_root
        ),
        "a destination derives the recorded cause from the two roots"
    );
    assert_eq!(rotation.keys, keys);
    assert_eq!(
        owners(rotation),
        (21..25)
            .map(|owner| Some(authority(owner)))
            .collect::<Vec<_>>(),
        "signer bit, key and owner belong to one seat"
    );
    prepared.publish(&mut stx).unwrap();

    // Nothing changes again in the middle of an epoch or at a boundary that keeps the voters.
    for next in [None, Some(roster.as_slice())] {
        let candidate = at(3, 3_000);
        let source = inputs(3, &roster, next);
        let prepared = plan(&stx, &candidate, Some(&source)).unwrap();
        assert!(prepared.resync.is_none() && prepared.rotation.is_none());
        assert_eq!(prepared.generation, 2);
        assert_eq!(prepared.committee_root, committee_root(&keys).unwrap());
    }
}

#[test]
fn a_changed_ml_dsa_committee_rotates_to_the_sorted_keys_of_its_seats() {
    let state = blank_state();
    let candidate = at(2, 2_000);
    let mut block = state.block(candidate);
    let mut stx = block.transaction();
    let keys = bls_keys(&peers(1, 10));
    let voters = ml_dsa_voters(10);
    install_seats(&mut stx, &voters, &keys);
    for (owner, peer) in (21..).zip(&voters) {
        register(&mut stx, peer, owner);
    }
    let roster = |seats: core::ops::Range<usize>| {
        let mut roster = voters[seats].to_vec();
        roster.sort();
        roster
    };
    let (outgoing, next) = (roster(0..4), roster(3..10));
    seed(&mut stx, &outgoing);
    let source = inputs(2, &outgoing, Some(&next));
    let prepared = plan(&stx, &candidate, Some(&source)).unwrap();
    assert_eq!(prepared.committee_root, committee_root(&keys[..4]).unwrap());
    assert_eq!(
        prepared.next_committee_root,
        committee_root(&keys[3..]).unwrap()
    );
    let rotation = prepared.rotation.as_ref().unwrap();
    assert_eq!(rotation.cause, SccpGenerationCauseV1::KeyChange);
    assert_eq!(rotation.keys, keys[3..]);
    assert_eq!(
        owners(rotation),
        (24..31)
            .map(|owner| Some(authority(owner)))
            .collect::<Vec<_>>()
    );
}

#[test]
fn ml_dsa_rosters_without_one_seat_for_each_voter_leave_the_generation_unchanged() {
    let state = blank_state();
    let candidate = at(2, 2_000);
    let mut block = state.block(candidate);
    let mut stx = block.transaction();
    let bls = peers(1, 4);
    let voters = ml_dsa_voters(5);
    seed(&mut stx, &bls);
    let refused = |stx: &StateTransaction<'_, '_>, roster: &[PeerId], next: &[PeerId]| {
        let source = inputs(2, roster, Some(next));
        assert!(matches!(
            plan(stx, &candidate, Some(&source)),
            Err(GenerationError::Degraded(Degraded::InvalidInputs))
        ));
    };
    refused(&stx, &bls, &voters[..4]);
    install_seats(&mut stx, &voters[..4], &bls_keys(&bls));
    plan(&stx, &candidate, Some(&inputs(2, &bls, Some(&voters[..4])))).unwrap();
    // A voter without a seat, and each place of a BLS voter among seated ones. Every key of the
    // mixed rosters is known and distinct.
    let unknown = [&voters[..3], &voters[4..]].concat();
    refused(&stx, &bls, &unknown);
    refused(&stx, &unknown, &bls);
    for seat in 0..4 {
        let mut mixed = voters[..4].to_vec();
        mixed[seat] = bls[seat].clone();
        refused(&stx, &bls, &mixed);
        refused(&stx, &mixed, &bls);
    }
    assert_eq!(*store::committee_current::get(&*stx.world), 1);
    assert_eq!(store::committee_generations::len(&*stx.world), 1);
}

#[test]
fn a_new_owner_of_an_ml_dsa_seat_starts_a_generation_and_a_lost_one_waits_for_the_boundary() {
    let changed = |boundary: bool, change: fn(&mut StateTransaction<'_, '_>, &PeerId)| {
        let state = blank_state();
        let candidate = at(2, 2_000);
        let mut block = state.block(candidate);
        let mut stx = block.transaction();
        let keys = bls_keys(&peers(1, 4));
        let voters = ml_dsa_voters(4);
        install_seats(&mut stx, &voters, &keys);
        for (owner, peer) in (21..).zip(&voters) {
            register(&mut stx, peer, owner);
        }
        let mut roster = voters.clone();
        roster.sort();
        seed(&mut stx, &roster);
        change(&mut stx, &voters[0]);
        let next = boundary.then_some(roster.as_slice());
        let prepared = plan(&stx, &candidate, Some(&inputs(2, &roster, next))).unwrap();
        prepared.rotation.as_ref().map(|rotation| {
            assert_eq!(rotation.cause, SccpGenerationCauseV1::Heartbeat);
            assert_eq!(rotation.keys, keys);
            assert_eq!(rotation.start_height, 3);
            owners(rotation)
        })
    };
    let others = |first: Option<u8>| {
        let rest = (22..25).map(|owner| Some(authority(owner)));
        Some(
            core::iter::once(first.map(authority))
                .chain(rest)
                .collect::<Vec<_>>(),
        )
    };
    for boundary in [false, true] {
        assert_eq!(changed(boundary, |_, _| {}), None);
        let replaced = changed(boundary, |stx, peer| {
            unregister(stx, 21);
            register(stx, peer, 9);
        });
        assert_eq!(replaced, others(Some(9)));
    }
    let lost: fn(&mut StateTransaction<'_, '_>, &PeerId) = |stx, _| unregister(stx, 21);
    assert_eq!(
        changed(false, lost),
        None,
        "the recorded owner answers for a seat that still votes"
    );
    assert_eq!(changed(true, lost), others(None));
}
