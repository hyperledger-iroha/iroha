//! Runtime support at an `NPoS` handoff. This component fixture authenticates signed genesis,
//! advances the native schedule graph and admits it to State. It supplies the boundary outcome
//! directly, without running the election, beacon ceremony or certificate verification.

mod redemption;

use iroha_data_model::{
    parameter::system::SumeragiConsensusMode,
    sumeragi::epoch::{
        BeaconEpochBindingV1, InstalledBeaconEpochBindingV1, ValidatorCommitteeMemberV1,
        ValidatorEpochBoundaryV1, ValidatorEpochContextV1, ValidatorEpochDecisionV1,
    },
};
use iroha_model_base::peer::PeerId;
use iroha_sumeragi::types::ChainParams;

use super::super::attest as submit;
use super::*;
use crate::{
    state::{State, StateBlockStartError, World},
    sumeragi::{
        epoch,
        schedule::{
            ChainParamsRecord, ConsensusSchedule, RetainedConsensusSchedule, ScheduleOutcome,
            ScheduledConfig, ScheduledSlot, canonical_committee, scheduled_committee,
        },
    },
};

const EPOCH: u64 = 100;
const BOUNDARY: u64 = 2 * EPOCH;
const HANDOFF: u64 = BOUNDARY + 1;

fn incumbent() -> [KeyPair; 4] {
    [1, 2, 3, 4].map(|seed| KeyPair::from_seed(vec![seed; 32], Algorithm::BlsNormal))
}

fn successor() -> [KeyPair; 4] {
    [1, 2, 5, 6].map(|seed| KeyPair::from_seed(vec![seed; 32], Algorithm::BlsNormal))
}

fn public_keys(keys: &[KeyPair]) -> Vec<PublicKey> {
    keys.iter().map(|key| key.public_key().clone()).collect()
}

fn activated_epoch(current: &ValidatorEpochContextV1) -> ValidatorEpochContextV1 {
    let mut next = current.clone();
    next.committee = successor()
        .iter()
        .map(|pair| ValidatorCommitteeMemberV1 {
            validator: PeerId::new(pair.public_key().clone()),
            proof_of_possession: iroha_crypto::bls_normal_pop_prove(pair.private_key()).unwrap(),
        })
        .collect();
    next.committee
        .sort_by(|a, b| a.validator.public_key().cmp(b.validator.public_key()));
    next.authorization.epoch += 1;
    next.authorization.first_height = HANDOFF;
    next.authorization.last_height = BOUNDARY + EPOCH;
    next.authorization.authority_generation += 1;
    next.authorization.authority_id = next.generation().generation_id().unwrap();
    next.authorization.previous_authorization_id =
        current.authorization.authorization_id().unwrap();
    next.authorization.decision = ValidatorEpochDecisionV1::Activate;
    next.authorization.transition_id = [0x44; 32];
    next.authorization.beacon = BeaconEpochBindingV1::Installed(InstalledBeaconEpochBindingV1 {
        session_id: [0x41; 32],
        transcript_hash: [0x42; 32],
    });
    next.leader_seed = [0x43; 32];
    next
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Boundary {
    Pending,
    Rotate,
    Retain,
}

fn genesis_epoch() -> ValidatorEpochContextV1 {
    let genesis = epoch::tests::genesis_fixture(SumeragiConsensusMode::Npos, EPOCH, false);
    epoch::authenticated_genesis(&genesis)
        .unwrap()
        .into_parts()
        .0
}

fn handoff_schedule(initial: &ValidatorEpochContextV1, outcome: Boundary) -> ConsensusSchedule {
    // Election in epoch zero can first seat a replacement in epoch two.
    let mut current = initial.clone();
    current.authorization.epoch = 1;
    current.authorization.first_height = EPOCH + 1;
    current.authorization.last_height = BOUNDARY;
    current.authorization.previous_authorization_id =
        initial.authorization.authorization_id().unwrap();
    current.authorization.decision = ValidatorEpochDecisionV1::Retain;
    current.authorization.beacon = BeaconEpochBindingV1::Installed(InstalledBeaconEpochBindingV1 {
        session_id: [0x51; 32],
        transcript_hash: [0x52; 32],
    });
    current.leader_seed = [0x53; 32];
    current.validate_successor(initial).unwrap();
    let predecessor_context_id = current.context_id().unwrap();
    let params = ChainParamsRecord::from_core(&ChainParams {
        epoch_length: EPOCH,
        ..ChainParams::default()
    });
    let slot = |height, epoch: &ValidatorEpochContextV1| {
        ScheduledSlot::Ready(ScheduledConfig {
            height,
            epoch: epoch.clone(),
            params,
        })
    };
    let pending = ConsensusSchedule::from_owned_entries(vec![
        slot(BOUNDARY - 1, &current),
        slot(BOUNDARY, &current),
        ScheduledSlot::PendingBoundary {
            height: HANDOFF,
            boundary_height: BOUNDARY,
            predecessor_context_id,
            params,
        },
    ])
    .unwrap();
    let next = match outcome {
        Boundary::Pending => return pending,
        Boundary::Rotate => activated_epoch(&current),
        Boundary::Retain => {
            let mut next = current.clone();
            next.authorization.epoch += 1;
            next.authorization.first_height = HANDOFF;
            next.authorization.last_height = BOUNDARY + EPOCH;
            next.authorization.previous_authorization_id =
                current.authorization.authorization_id().unwrap();
            next.leader_seed = [0x43; 32];
            next
        }
    };
    next.validate_successor(&current).unwrap();
    pending
        .advanced(&ScheduleOutcome {
            height: BOUNDARY,
            current,
            next: slot(HANDOFF, &next),
            after_next: slot(HANDOFF + 1, &next),
            boundary: Some(ValidatorEpochBoundaryV1 {
                version: 1,
                height: BOUNDARY,
                predecessor_context_id,
                selection_anchor: HashOf::from_untyped_unchecked(Hash::new(b"boundary parent")),
                next,
                preparation: None,
            }),
        })
        .expect("validated NPoS boundary")
}

fn handoff_state(installed: bool) -> (State, NetworkId) {
    let initial = genesis_epoch();
    let network = initial.network_id;
    let state = State::new_with_chain_and_network_id_for_testing(
        World::default(),
        crate::kura::Kura::blank_kura_for_testing(),
        crate::query::store::LiveQueryStore::start_test(),
        "upgrade-handoff".parse().unwrap(),
        network,
    );
    let outcome = if installed {
        Boundary::Rotate
    } else {
        Boundary::Pending
    };
    install_schedule(&state, &initial, outcome);
    (state, network)
}

fn install_schedule(state: &State, initial: &ValidatorEpochContextV1, outcome: Boundary) {
    assert_eq!(state.network_id, initial.network_id);
    let graph = handoff_schedule(initial, outcome);
    let mut schedule = state.world.consensus_schedule.block();
    *schedule.get_mut() =
        RetainedConsensusSchedule::admit(&graph, &state.ivm_execution_budget()).unwrap();
    schedule.commit();

    // Publication of the first successor block has not yet shifted the latest-commit cell.
    let roster = |keys: &[KeyPair]| {
        canonical_committee(public_keys(keys).into_iter().map(PeerId::new)).unwrap()
    };
    let old = scheduled_committee(&state.world.view(), BOUNDARY).unwrap();
    assert_eq!(old, roster(&incumbent()));
    if outcome != Boundary::Pending {
        let seated = if outcome == Boundary::Rotate {
            roster(&successor())
        } else {
            old.clone()
        };
        for height in [HANDOFF, HANDOFF + 1] {
            assert_eq!(
                scheduled_committee(&state.world.view(), height).unwrap(),
                seated
            );
        }
    }
    let mut topology = state.commit_topology.block();
    *topology.get_mut() = old;
    topology.commit();
}

fn schedule_change(
    state: &State,
    network: NetworkId,
    due: u64,
    signers: &[KeyPair],
) -> ChangeSetV1 {
    let change = test_support::deprecate_baseline_bundle(network, due);
    let mut scheduled = record(change.clone());
    for pair in signers {
        record_attestation(&mut scheduled, attest(&change, pair));
    }
    let mut changes = state.world.runtime_change_sets.block();
    changes.insert(change.id().unwrap(), scheduled);
    changes.commit();
    change
}

fn check_activation(signers: &[KeyPair], expected: ChangeSetStatusV1) {
    let (state, network) = handoff_state(true);
    let change = schedule_change(&state, network, HANDOFF, signers);
    let id = change.id().unwrap();
    let latest = state.commit_topology_snapshot();
    let selected = if expected == ChangeSetStatusV1::Activated(HANDOFF) {
        change.successor
    } else {
        change.predecessor
    };
    // Re-executing from the same committed parent must reproduce both effects.
    for _ in 0..2 {
        let block = state
            .try_block(header_at(HANDOFF))
            .expect("first successor block");
        assert_eq!(
            block.world.runtime_change_sets.get(&id).unwrap().status,
            expected
        );
        assert_eq!(block.world.runtime_selection.get().id().unwrap(), selected);
        assert_eq!(block.commit_topology().get(), &latest);
    }
}

#[test]
fn incumbent_support_alone_lapses_at_handoff() {
    check_activation(&incumbent(), ChangeSetStatusV1::Lapsed(HANDOFF));
}

#[test]
fn successor_support_activates_at_handoff() {
    // Isolate block-start selection with preloaded signatures. A newly seated validator's
    // first actual submission can only contribute to a later block start.
    check_activation(&successor(), ChangeSetStatusV1::Activated(HANDOFF));
}

#[test]
fn first_carrier_rejects_departed_and_admits_new_validator() {
    let (state, network) = handoff_state(true);
    let change = schedule_change(&state, network, HANDOFF + 1, &[]);
    let mut block = state.try_block(header_at(HANDOFF)).unwrap();
    let mut tx = block.transaction();
    let old = incumbent();
    let new = successor();
    let departed = attest(&change, &old[3]);
    let joined = attest(&change, &new[3]);
    let accepted_old = submit(&mut tx, departed).is_ok();
    let accepted_new = submit(&mut tx, joined.clone()).is_ok();
    assert_eq!((accepted_old, accepted_new), (false, true));
    let row = tx
        .world
        .runtime_change_sets
        .get(&change.id().unwrap())
        .unwrap();
    assert_eq!(row.attestations, [joined]);
}

#[test]
fn pending_boundary_cannot_fall_back_to_commit_topology() {
    let (state, network) = handoff_state(false);
    let change = schedule_change(&state, network, HANDOFF, &incumbent());
    assert!(matches!(
        state.try_block(header_at(HANDOFF)),
        Err(StateBlockStartError::Policy(_))
    ));
    let changes = state.world.runtime_change_sets.view();
    assert_eq!(
        changes.get(&change.id().unwrap()).unwrap().status,
        ChangeSetStatusV1::Scheduled
    );
}

#[test]
fn relay_requires_a_ready_carrier_even_if_no_change_is_due() {
    let (state, network) = handoff_state(false);
    let change = schedule_change(&state, network, HANDOFF + 1, &[]);
    let mut block = state
        .try_block(header_at(HANDOFF))
        .expect("nothing activates yet");
    let mut tx = block.transaction();
    let old = incumbent();
    let statement = attest(&change, &old[0]);
    assert!(submit(&mut tx, statement).is_err());
    let row = tx
        .world
        .runtime_change_sets
        .get(&change.id().unwrap())
        .unwrap();
    assert!(row.attestations.is_empty());
}

#[test]
fn block_start_activates_with_support_retained_across_a_rotation() {
    let (state, network) = handoff_state(true);
    let due = HANDOFF + 1;
    let change = schedule_change(&state, network, due, &incumbent());
    let id = change.id().unwrap();
    let mut carrier = state.try_block(header_at(HANDOFF)).unwrap();
    let mut tx = carrier.transaction();
    let new = successor();
    let committee = public_keys(&new);
    let original = tx.world.runtime_change_sets.get(&id).unwrap();
    assert_eq!(
        missing_supporters(&committee, &original.attestations, id, due),
        public_keys(&new[2..]),
        "only the newly seated keys need to submit"
    );
    for joining in &new[2..] {
        submit(&mut tx, attest(&change, joining)).expect("new member's support");
    }
    tx.apply();
    carrier.commit_world_overlay_for_testing().unwrap();
    let block = state.try_block(header_at(due)).expect("effective block");
    let record = block.world.runtime_change_sets.get(&id).unwrap();
    assert_eq!(record.attestations.len(), 6);
    assert_eq!(record.status, ChangeSetStatusV1::Activated(due));
    assert_eq!(
        block.world.runtime_selection.get().id().unwrap(),
        change.successor
    );
}

#[test]
fn older_attestation_cannot_shrink_coverage() {
    let (state, network) = handoff_state(true);
    let due = HANDOFF + 1;
    let change = schedule_change(&state, network, due, &[]);
    let id = change.id().unwrap();
    let mut block = state.try_block(header_at(HANDOFF)).unwrap();
    let mut tx = block.transaction();
    let members = successor();
    let signer = &members[0];
    let sign = |valid_until, tested_checkpoint| {
        let mut support = attest(&change, signer).attestation;
        support.valid_until = valid_until;
        support.tested_checkpoint = tested_checkpoint;
        support.sign(signer.private_key()).unwrap()
    };
    let first = sign(due + 1, 98);
    let longer = sign(due + 2, 96);
    let latest = sign(due + 2, 97);
    submit(&mut tx, first.clone()).unwrap();
    submit(&mut tx, longer.clone()).expect("a longer interval takes precedence");
    submit(&mut tx, latest.clone()).expect("a newer checkpoint at the same expiry");
    submit(&mut tx, latest.clone()).expect("an identical relay remains admissible");

    // Both old statements still cover the scheduled height and have valid signatures.
    for old in [first, longer] {
        let error = submit(&mut tx, old).expect_err("older signed support");
        assert!(error.to_string().contains("older"), "{error}");
        let row = tx.world.runtime_change_sets.get(&id).unwrap();
        assert_eq!(row.attestations, [latest.clone()]);
    }
    let mut forged = latest.clone();
    forged.attestation.valid_until += 1;
    assert!(submit(&mut tx, forged).is_err());
    let mut other = attest(&change, &members[2]).attestation;
    other.valid_until = due + 1;
    let joining = other.sign(members[2].private_key()).unwrap();
    submit(&mut tx, joining.clone()).expect("a distinct key has independent support");
    let row = tx.world.runtime_change_sets.get(&id).unwrap();
    assert_eq!(row.attestations.len(), 2);
    assert!(row.attestations.contains(&latest));
    assert!(row.attestations.contains(&joining));
}

#[test]
fn first_carrier_can_complete_support_for_a_due_change() {
    let (state, network) = handoff_state(true);
    let change = schedule_change(&state, network, HANDOFF, &incumbent());
    let id = change.id().unwrap();
    let mut changes = state.world.runtime_change_sets.block();
    changes.get_mut(&id).unwrap().support_window_blocks = NonZeroU64::new(2).unwrap();
    changes.commit();

    let mut carrier = state.try_block(header_at(HANDOFF)).unwrap();
    let mut tx = carrier.transaction();
    let members = successor();
    let waiting = tx.world.runtime_change_sets.get(&id).unwrap();
    assert_eq!(waiting.status, ChangeSetStatusV1::Scheduled);
    assert_eq!(
        tx.world.runtime_selection.get().id().unwrap(),
        change.predecessor
    );
    assert_eq!(
        missing_supporters(&public_keys(&members), &waiting.attestations, id, HANDOFF),
        public_keys(&members[2..])
    );
    for joining in &members[2..] {
        submit(&mut tx, attest(&change, joining)).expect("new member's support");
    }
    tx.apply();
    carrier.commit_world_overlay_for_testing().unwrap();
    let block = state.try_block(header_at(HANDOFF + 1)).unwrap();
    let row = block.world.runtime_change_sets.get(&id).unwrap();
    assert_eq!(row.attestations.len(), 6);
    assert_eq!(row.status, ChangeSetStatusV1::Activated(HANDOFF + 1));
    assert_eq!(
        block.world.runtime_selection.get().id().unwrap(),
        change.successor
    );
}

#[test]
fn withholding_incumbent_cannot_block_a_fully_supported_successor() {
    for joined_count in 1..=2 {
        let (state, network) = handoff_state(true);
        let old = incumbent();
        let seated = successor();
        let change = schedule_change(&state, network, HANDOFF, &old[..3]);
        let id = change.id().unwrap();
        let mut changes = state.world.runtime_change_sets.block();
        let row = changes.get_mut(&id).unwrap();
        row.support_window_blocks = NonZeroU64::new(2).unwrap();
        assert!(!ready(row, id, HANDOFF, 10_000, &public_keys(&old)));
        assert!(
            check_attestation(row, id, &attest(&change, &seated[2]), &public_keys(&old)).is_err()
        );
        changes.commit();

        let mut carrier = state.try_block(header_at(HANDOFF)).unwrap();
        let mut tx = carrier.transaction();
        assert!(submit(&mut tx, attest(&change, &old[3])).is_err());
        for joined in &seated[2..2 + joined_count] {
            let signed = attest(&change, joined);
            submit(&mut tx, signed.clone()).unwrap();
            submit(&mut tx, signed).unwrap();
        }
        tx.apply();
        assert_eq!(
            carrier.world.runtime_selection.get().id().unwrap(),
            change.predecessor
        );
        assert_eq!(
            carrier.world.runtime_change_sets.get(&id).unwrap().status,
            ChangeSetStatusV1::Scheduled
        );
        carrier.commit_world_overlay_for_testing().unwrap();

        // Discard the first attempt to exercise a retry from the identical committed parent.
        for _ in 0..2 {
            let next = state.try_block(header_at(HANDOFF + 1)).unwrap();
            let row = next.world.runtime_change_sets.get(&id).unwrap();
            assert_eq!(row.attestations.len(), 3 + joined_count);
            let (status, selected) = if joined_count == 2 {
                (ChangeSetStatusV1::Activated(HANDOFF + 1), change.successor)
            } else {
                (ChangeSetStatusV1::Lapsed(HANDOFF + 1), change.predecessor)
            };
            assert_eq!(row.status, status);
            assert_eq!(next.world.runtime_selection.get().id().unwrap(), selected);
        }
    }
}

#[test]
fn two_new_seats_need_full_coverage_and_returning_withholder_still_needs_support() {
    let old: Vec<_> = (1..=7)
        .map(|seed| KeyPair::from_seed(vec![seed; 32], Algorithm::BlsNormal))
        .collect();
    let joining = [8, 9].map(|seed| KeyPair::from_seed(vec![seed; 32], Algorithm::BlsNormal));
    let before = public_keys(&old);
    let mut after = public_keys(&old[..5]);
    after.extend(public_keys(&joining));
    let change = add_instruction(200);
    let id = change.id().unwrap();
    let mut row = record(change.clone());
    row.support_window_blocks = NonZeroU64::new(3).unwrap();
    for member in &old[..5] {
        let signed = attest(&change, member);
        check_attestation(&row, id, &signed, &before).unwrap();
        record_attestation(&mut row, signed);
    }
    assert!(!ready(&row, id, 200, 10_000, &before));
    for (index, newcomer) in joining.iter().enumerate() {
        let mut partial = attest(&change, newcomer).attestation;
        partial.valid_until = 202;
        let stale = partial.sign(newcomer.private_key()).unwrap();
        assert!(check_attestation(&row, id, &stale, &after).is_err());
        let signed = attest(&change, newcomer);
        assert!(check_attestation(&row, id, &signed, &before).is_err());
        check_attestation(&row, id, &signed, &after).unwrap();
        record_attestation(&mut row, signed);
        assert_eq!(ready(&row, id, 201, 10_000, &after), index == 1);
    }
    assert!(!ready(&row, id, 202, 10_000, &before));
    assert_eq!(
        missing_supporters(&before, &row.attestations, id, 202),
        public_keys(&old[5..])
    );
    assert!(!ready(&row, id, 203, 10_000, &after));
}

#[test]
fn lapse_and_activation_at_handoff_are_terminal_for_later_relays() {
    for support in [3, 4] {
        let (state, network) = handoff_state(true);
        let seated = successor();
        let change = schedule_change(&state, network, HANDOFF, &seated[..support]);
        let id = change.id().unwrap();
        let expected = if support == 4 {
            ChangeSetStatusV1::Activated(HANDOFF)
        } else {
            ChangeSetStatusV1::Lapsed(HANDOFF)
        };
        let carrier = state.try_block(header_at(HANDOFF)).unwrap();
        let row = carrier.world.runtime_change_sets.get(&id).unwrap();
        assert_eq!(row.status, expected);
        carrier.commit_world_overlay_for_testing().unwrap();
        let mut next = state.try_block(header_at(HANDOFF + 1)).unwrap();
        let mut tx = next.transaction();
        assert!(submit(&mut tx, attest(&change, &seated[3])).is_err());
        let row = tx.world.runtime_change_sets.get(&id).unwrap();
        assert_eq!(row.status, expected);
        assert_eq!(row.attestations.len(), support);
        assert_eq!(
            tx.world.runtime_selection.get().id().unwrap(),
            if support == 4 {
                change.successor
            } else {
                change.predecessor
            }
        );
    }
}
