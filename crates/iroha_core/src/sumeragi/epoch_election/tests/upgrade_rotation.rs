//! One committed snapshot, the real funded preparation and member-only support.

use super::*;
use crate::{
    runtime::change_set::{check_attestation, ready, record_attestation, test_support},
    state::WorldStateSnapshot,
    sumeragi::schedule::{UpgradeRotation, UpgradeSeatSupport, assess_upgrade_rotation},
};
use iroha_data_model::runtime::lifecycle::{
    ChangeSetRecordV1, ChangeSetStatusV1, SignedSupportAttestationV1, SupportAttestationV1,
};

struct Snapshot<'a, W> {
    world: W,
    hashes: &'a dyn BlockHashRead,
}

impl<W: WorldReadOnly> WorldStateSnapshot for Snapshot<'_, W> {
    fn world(&self) -> &impl WorldReadOnly {
        &self.world
    }
    fn block_hashes(&self) -> &dyn BlockHashRead {
        self.hashes
    }
    fn commit_topology(&self) -> &[PeerId] {
        panic!("never use the latest commit as a schedule")
    }
    fn prev_commit_topology(&self) -> &[PeerId] {
        panic!("never use a past commit as a schedule")
    }
}

fn support(
    record: &ChangeSetRecordV1,
    signer: &KeyPair,
    checkpoint: u64,
) -> SignedSupportAttestationV1 {
    let change = &record.change_set;
    SupportAttestationV1 {
        network: change.network,
        root: change.root,
        change_set: change.id().unwrap(),
        predecessor: change.predecessor,
        successor: change.successor,
        tested_checkpoint: checkpoint,
        valid_from: change.effective_height,
        valid_until: record.support_window_end().unwrap(),
        release: [1; 32],
        validator: signer.public_key().clone(),
    }
    .sign(signer.private_key())
    .unwrap()
}

fn scheduled(width: u64, signers: &[KeyPair]) -> ChangeSetRecordV1 {
    let mut record = ChangeSetRecordV1 {
        support_window_blocks: NonZeroU64::new(width).unwrap(),
        change_set: test_support::deprecate_baseline_bundle(network(), 9),
        status: ChangeSetStatusV1::Scheduled,
        proposed_ms: 0,
        approved_height: 2,
        approved_ms: 1,
        notice: test_support::short_policy(1).activation,
        attestations: Vec::new(),
    };
    for signer in signers {
        let signed = support(&record, signer, 8);
        record_attestation(&mut record, signed);
    }
    record
}

fn request_exit(world: &mut World, validator: &KeyPair) {
    // An exit request ends eligibility for new elections. Only certified
    // replacement can set the deactivation height of a global validator.
    let exiting = (
        LaneId::SINGLE,
        AccountId::new(validator.public_key().clone()),
    );
    let mut seat = world
        .public_lane_validators
        .view()
        .get(&exiting)
        .unwrap()
        .clone();
    seat.status = PublicLaneValidatorStatus::Exiting(0);
    seat.election_exit_height = Some(20);
    world.public_lane_validators.insert(exiting, seat);
}

fn one_exit(world: &mut World) -> (Vec<KeyPair>, KeyPair) {
    let old = keys(4);
    let spare = keys(5)
        .into_iter()
        .find(|key| !old.iter().any(|p| p.public_key() == key.public_key()))
        .unwrap();
    // The ordinary election honors an existing exit. The support gap itself
    // confers no power to evict a key or to nominate this particular spare.
    request_exit(world, &old[3]);
    (old, spare)
}

fn install_preparation(
    state: &crate::state::State,
    native: &FrozenEpochBoundary,
    source: &impl WorldReadOnly,
) {
    use crate::sumeragi::schedule::{
        ChainParamsRecord, ConsensusSchedule, RetainedConsensusSchedule, ScheduledConfig,
        ScheduledSlot,
    };
    use iroha_data_model::sumeragi::epoch::ValidatorEpochDecisionV1;
    // Supply the ceremony result only in this component fixture. Validate the
    // resulting schedule with the precise native target, parent and commitment.
    assert_eq!(state.network_id, native.current().network_id);
    let preparation = native.boundary().preparation.as_ref().unwrap();
    let preparing = &native.boundary().next;
    let mut installed = preparing.clone();
    installed.committee.clone_from(&preparation.committee);
    installed.authorization.epoch = preparation.target_epoch;
    installed.authorization.first_height = preparation.first_height;
    installed.authorization.last_height = preparation.last_height;
    installed.authorization.authority_generation = preparation.authority_generation;
    installed.authorization.authority_id = installed.generation().generation_id().unwrap();
    installed.authorization.previous_authorization_id = preparation.preparing_authorization_id;
    installed.authorization.decision = ValidatorEpochDecisionV1::Activate;
    installed.authorization.transition_id = preparation.transition_id().unwrap();
    installed.authorization.beacon =
        BeaconEpochBindingV1::Installed(InstalledBeaconEpochBindingV1 {
            session_id: preparation.beacon_session_id().unwrap(),
            transcript_hash: [0x42; 32],
        });
    installed.leader_seed = [0x43; 32];
    installed.validate_successor(preparing).unwrap();
    let params = ChainParamsRecord::from_parameters(source.parameters().sumeragi());
    let slot = |height, epoch: &ValidatorEpochContextV1| {
        ScheduledSlot::Ready(ScheduledConfig {
            height,
            epoch: epoch.clone(),
            params,
        })
    };
    let graph = ConsensusSchedule::from_owned_entries(vec![
        slot(20, preparing),
        slot(21, &installed),
        slot(22, &installed),
    ])
    .unwrap();
    let mut schedule = state.world.consensus_schedule.block();
    *schedule.get_mut() =
        RetainedConsensusSchedule::admit(&graph, &state.ivm_execution_budget()).unwrap();
    schedule.commit();
}

#[test]
fn ordinary_rotation_matches_native_preparation_and_first_legal_support() {
    let (mut world, policy, current, hashes) = boundary_fixture(5);
    let (old, spare) = one_exit(&mut world);
    let row = scheduled(14, &old[..3]);
    let id = row.change_set.id().unwrap();
    world.runtime_change_sets.insert(id, row.clone());
    let snapshot = Snapshot {
        world: world.view(),
        hashes: &hashes,
    };
    let budget = AllocationBudget::new(1 << 20);
    let inspect = || assess_upgrade_rotation(&snapshot, id, 3, &budget).unwrap();
    let report = inspect();
    assert_eq!(report, inspect());
    assert_eq!(budget.reserved_bytes(), 0);
    let native = freeze_boundary(&snapshot.world, &hashes, &current, &policy, 10, &budget)
        .unwrap()
        .unwrap();
    let preparation = native.boundary().preparation.as_ref().unwrap();
    let expected = preparation
        .committee
        .iter()
        .map(|seat| {
            let status = if seat.validator.public_key() == spare.public_key() {
                UpgradeSeatSupport::Missing { first_carrier: 21 }
            } else {
                UpgradeSeatSupport::Retained
            };
            (seat.validator.clone(), status)
        })
        .collect();
    assert_eq!(
        report,
        UpgradeRotation::Target {
            change: id,
            transition_id: preparation.transition_id().unwrap(),
            first_height: 21,
            last_height: 30,
            target: expected,
            departing_without_support: vec![PeerId::new(old[3].public_key().clone())],
            earliest_possible_start: Some(22),
            last_handoff_carrier: Some(21),
        }
    );
    assert!(snapshot.world.consensus_schedule().ready(11).is_err());
    let incumbent = old
        .iter()
        .map(|p| p.public_key().clone())
        .collect::<Vec<_>>();
    assert!(!ready(&row, id, 10, 10_000, &incumbent));
    assert!(check_attestation(&row, id, &support(&row, &spare, 9), &incumbent).is_err());
    // Conditional on ordinary installation of this exact target, the first
    // eligible transaction still cannot contribute to its own block start.
    let state = crate::state::State::new_with_chain_and_network_id_for_testing(
        World::default(),
        crate::kura::Kura::blank_kura_for_testing(),
        crate::query::store::LiveQueryStore::start_test(),
        "ordinary-rotation".parse().unwrap(),
        network(),
    );
    install_preparation(&state, &native, &snapshot.world);
    let mut changes = state.world.runtime_change_sets.block();
    changes.insert(id, row.clone());
    changes.commit();
    let header = |h| BlockHeader::new(NonZeroU64::new(h).unwrap(), None, None, 10_000, 0);
    let mut carrier = state.try_block(header(21)).unwrap();
    let mut tx = carrier.transaction();
    crate::runtime::change_set::attest(&mut tx, support(&row, &spare, 20)).unwrap();
    tx.apply();
    assert_eq!(
        carrier.world.runtime_selection.get().id().unwrap(),
        row.change_set.predecessor
    );
    assert_eq!(
        carrier.world.runtime_change_sets.get(&id).unwrap().status,
        ChangeSetStatusV1::Scheduled
    );
    carrier.commit_world_overlay_for_testing().unwrap();
    let activated = state.try_block(header(22)).unwrap();
    let final_row = activated.world.runtime_change_sets.get(&id).unwrap();
    assert_eq!(final_row.status, ChangeSetStatusV1::Activated(22));
    assert_eq!(
        activated.world.runtime_selection.get().id().unwrap(),
        row.change_set.successor
    );
}

#[test]
fn ordinary_rotation_never_removes_an_incumbent_for_missing_support() {
    let (mut world, _, _, hashes) = boundary_fixture(4);
    let old = keys(4);
    let row = scheduled(13, &old[..2]);
    let id = row.change_set.id().unwrap();
    world.runtime_change_sets.insert(id, row);
    let budget = AllocationBudget::new(1 << 20);
    let inspect = |world: &World| {
        assess_upgrade_rotation(
            &Snapshot {
                world: world.view(),
                hashes: &hashes,
            },
            id,
            2,
            &budget,
        )
        .unwrap()
    };
    let UpgradeRotation::Target {
        target,
        departing_without_support,
        earliest_possible_start,
        last_handoff_carrier,
        ..
    } = inspect(&world)
    else {
        panic!("ordinary election must retain the four eligible seats")
    };
    assert!(departing_without_support.is_empty());
    assert_eq!(earliest_possible_start, Some(21));
    assert_eq!(last_handoff_carrier, None);
    for ((peer, status), key) in target.iter().zip(&old) {
        assert_eq!(peer.public_key(), key.public_key());
        assert_eq!(
            *status,
            if old[..2].iter().any(|k| k.public_key() == peer.public_key()) {
                UpgradeSeatSupport::Retained
            } else {
                UpgradeSeatSupport::Missing { first_carrier: 10 }
            }
        );
    }
    request_exit(&mut world, &old[3]);
    assert_eq!(inspect(&world), UpgradeRotation::NoPreparation);
    assert_eq!(budget.reserved_bytes(), 0);
}

#[test]
fn ordinary_rotation_refuses_bad_source_and_reports_local_work_limits() {
    let (mut world, _, _, hashes) = boundary_fixture(4);
    let old = keys(4);
    let row = scheduled(14, &old[..3]);
    let id = row.change_set.id().unwrap();
    let budget = AllocationBudget::new(1 << 20);
    let inspect = |world: &World, cap| {
        assess_upgrade_rotation(
            &Snapshot {
                world: world.view(),
                hashes: &hashes,
            },
            id,
            cap,
            &budget,
        )
    };
    assert!(inspect(&world, 3).is_err());
    for test in 0..6 {
        let mut invalid = row.clone();
        match test {
            0 => invalid.attestations[0] = support(&row, &old[0], 10),
            1 => invalid.attestations[0].attestation.release[0] ^= 1,
            2 => invalid.attestations[0] = invalid.attestations[1].clone(),
            3 => invalid.change_set.qualification[0] ^= 1,
            4 => invalid.status = ChangeSetStatusV1::Lapsed(9),
            _ => invalid.support_window_blocks = NonZeroU64::new(15).unwrap(),
        }
        world.runtime_change_sets.insert(id, invalid);
        assert!(inspect(&world, 3).is_err(), "control {test}");
    }
    world.runtime_change_sets.insert(id, row);
    assert_eq!(
        inspect(&world, 2).unwrap(),
        UpgradeRotation::SupportLimit { required: 3 }
    );
    let mut stale = hashes.clone();
    stale.pop();
    assert!(
        assess_upgrade_rotation(
            &Snapshot {
                world: world.view(),
                hashes: &stale
            },
            id,
            3,
            &budget
        )
        .is_err()
    );
    budget.set_limit_bytes(0);
    assert!(inspect(&world, 3).is_err());
    assert_eq!(budget.reserved_bytes(), 0);
}

#[test]
fn ordinary_rotation_preserves_funded_redemption_across_same_start_changes() {
    // The joined election, wallet and block overlays need the same host stack
    // as the certified runtime upgrade fixtures. Keep the worker capture-free.
    std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(funded_rotation)
        .expect("start funded rotation test")
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
}

fn rotation_header(height: u64) -> BlockHeader {
    BlockHeader::new(
        NonZeroU64::new(height).unwrap(),
        None,
        None,
        height * 1_000,
        0,
    )
}

fn funded_rotation() {
    use crate::{
        kagemusha_wallet_v1::{redemption, with_funded_redemption},
        runtime::{
            attestation::{sign_support, support_committee},
            change_set::{PublishedDefinitions, admit, attest, notice_for},
            obligations::{LiveObligations, stranded},
        },
    };
    use iroha_data_model::{
        isi::kagemusha_wallet::{KagemushaWalletLedgerActionV1 as Action, KagemushaWalletLedgerV1},
        runtime::{
            definition::RestrictionEntryV1,
            lifecycle::{ChangeSetV1, RestrictionKindV1, RootScopeV1, SelectionTransitionV1},
        },
    };

    // The wallet fixture checks the split payout at 23 and its exact retry at 24.
    // Keep its original network when signing the election pulse and every change.
    let handoff = |state: &crate::state::State| {
        let (mut source, policy, current, hashes) = boundary_fixture_for(5, state.network_id);
        let (old, joining) = one_exit(&mut source);
        let native = freeze_boundary(
            &source.view(),
            &hashes,
            &current,
            &policy,
            10,
            &AllocationBudget::new(1 << 20),
        )
        .unwrap()
        .unwrap();
        install_preparation(state, &native, &source.view());

        let initial = state.view().world.runtime_selection().clone();
        let binding = initial
            .bindings
            .iter()
            .find(|b| b.wire_id == KagemushaWalletLedgerV1::WIRE_ID)
            .unwrap();
        let producer = binding.implementation;
        let mut completing = initial.clone();
        completing.restrictions.push(RestrictionEntryV1 {
            definition: binding.interface,
            restriction: RestrictionKindV1::CompletionOnly.at(20),
        });
        completing.restrictions.sort_by_key(|e| e.definition);
        let mut disabled = completing.clone();
        disabled.restrictions.push(RestrictionEntryV1 {
            definition: producer,
            restriction: RestrictionKindV1::Disabled.at(21),
        });
        disabled.restrictions.sort_by_key(|e| e.definition);

        let mut drained_disable = completing.clone();
        drained_disable.restrictions.push(RestrictionEntryV1 {
            definition: producer,
            restriction: RestrictionKindV1::Disabled.at(25),
        });
        drained_disable.restrictions.sort_by_key(|e| e.definition);

        // A separately approved disable targets 25, after the payout and retry.
        // It has the same voters and producer but its own change identity.
        // A final-selection-only check would miss the middle disable entirely.
        let steps = [
            (
                20,
                &initial,
                &completing,
                SelectionTransitionV1::Restrict {
                    definition: binding.interface,
                    restriction: RestrictionKindV1::CompletionOnly,
                },
            ),
            (
                21,
                &completing,
                &disabled,
                SelectionTransitionV1::Restrict {
                    definition: producer,
                    restriction: RestrictionKindV1::Disabled,
                },
            ),
            (
                22,
                &disabled,
                &completing,
                SelectionTransitionV1::Lift(producer),
            ),
            (
                25,
                &completing,
                &drained_disable,
                SelectionTransitionV1::Restrict {
                    definition: producer,
                    restriction: RestrictionKindV1::Disabled,
                },
            ),
        ];
        let mut scheduled = BTreeMap::new();
        let ids = {
            let view = state.view();
            let published = PublishedDefinitions(view.world.runtime_definitions());
            steps.map(|(effective_height, before, after, step)| {
                let change = ChangeSetV1 {
                    network: state.network_id,
                    root: RootScopeV1::Universal,
                    predecessor: before.id().unwrap(),
                    successor: after.id().unwrap(),
                    effective_height,
                    publish: Vec::new(),
                    transitions: vec![step],
                    qualification: [0x35; 32],
                };
                let notice = notice_for(&test_support::short_policy(1), &change);
                let id = admit(
                    &change,
                    &state.network_id,
                    3,
                    notice,
                    &initial,
                    &scheduled,
                    &published,
                )
                .unwrap();
                scheduled.insert(
                    id,
                    ChangeSetRecordV1 {
                        change_set: change,
                        support_window_blocks: NonZeroU64::new(3).unwrap(),
                        status: ChangeSetStatusV1::Scheduled,
                        proposed_ms: 2_500,
                        approved_height: 3,
                        approved_ms: 3_000,
                        notice,
                        attestations: Vec::new(),
                    },
                );
                id
            })
        };
        let mut changes = state.world.runtime_change_sets.block();
        for (id, row) in scheduled {
            changes.insert(id, row);
        }
        changes.commit();

        for (height, voters, excluded) in [
            (20, &old[..3], &joining),
            (21, std::slice::from_ref(&joining), &old[3]),
        ] {
            let mut block = state.try_block(rotation_header(height)).unwrap();
            let mut tx = block.transaction();
            let seated = support_committee(&tx.world, height).unwrap();
            for &id in &ids {
                let row = tx.world.runtime_change_sets.get(&id).unwrap();
                assert_eq!(row.status, ChangeSetStatusV1::Scheduled);
                let invalid = support(row, excluded, height - 1);
                assert!(attest(&mut tx, invalid).is_err());
                for voter in voters {
                    let signed =
                        sign_support(&tx.world, &seated, height - 1, id, voter, [1; 32]).unwrap();
                    attest(&mut tx, signed).unwrap();
                }
                let recorded = tx.world.runtime_change_sets.get(&id).unwrap();
                let start = recorded.change_set.effective_height.max(22);
                assert_eq!(
                    ready(recorded, id, start, start * 1_000, &seated),
                    height == 21
                );
            }
            assert_eq!(tx.world.runtime_selection.get(), &initial);
            let live = LiveObligations::of(&tx.world);
            let published = PublishedDefinitions(&tx.world.runtime_definitions);
            let gap = stranded(&completing, &disabled, &published, &live).unwrap();
            assert!(gap.contains("held for KAGEMUSHA redemption"), "{gap}");
            assert!(gap.contains(&producer.to_string()), "{gap}");
            tx.apply();
            block.commit_world_overlay_for_testing().unwrap();
        }

        // A dropped block must not publish a partial transition. On retry, the
        // disable lapses despite four signatures, and its dependent lift also lapses.
        for publish in [false, true] {
            assert_eq!(state.view().world.runtime_selection(), &initial);
            let mut block = state.try_block(rotation_header(22)).unwrap();
            assert_eq!(block.world.runtime_selection.get(), &completing);
            for (&id, expected) in ids.iter().zip([
                ChangeSetStatusV1::Activated(22),
                ChangeSetStatusV1::Lapsed(22),
                ChangeSetStatusV1::Lapsed(22),
                ChangeSetStatusV1::Scheduled,
            ]) {
                let row = block.world.runtime_change_sets.get(&id).unwrap();
                assert_eq!(row.status, expected);
                assert_eq!(row.attestations.len(), 4);
            }
            let tx = block.transaction();
            assert!(redemption::live(&tx.world));
            let new_load = KagemushaWalletLedgerV1::new(
                [7; 32],
                Action::IssueLoad {
                    wallet: [4; 32],
                    asset: [5; 32],
                    ordinal: 1,
                    request_id: [6; 32],
                    amount: 1,
                    charge: None,
                },
            )
            .into();
            assert!(crate::runtime::resolve_executing(&tx, &new_load).is_err());
            drop(tx);
            if publish {
                block.commit_world_overlay_for_testing().unwrap();
            }
        }
        (ids, drained_disable)
    };
    with_funded_redemption(23, handoff, assert_drained_activation);
}

fn assert_drained_activation(
    state: &crate::state::State,
    (ids, drained_disable): (
        [iroha_data_model::runtime::lifecycle::ChangeSetId; 4],
        iroha_data_model::runtime::definition::RootSelectionV1,
    ),
) {
    use crate::{
        kagemusha_wallet_v1::redemption,
        runtime::attestation::support_committee,
        sumeragi::schedule::{
            RetainedConsensusSchedule, ScheduleOutcome, ScheduledConfig, ScheduledSlot,
        },
    };
    use iroha_data_model::events::{EventBox, data::DataEvent};

    // Advance the original lag-two graph, keeping the installed generation
    // and its parameters. These ordinary outcomes are fixture inputs.
    {
        let mut schedule = state.world.consensus_schedule.block();
        for height in 21..=24 {
            let graph = schedule.get();
            let current = graph.ready(height).unwrap();
            let next = graph.ready(height + 1).unwrap();
            let advanced = graph
                .advanced(&ScheduleOutcome {
                    height,
                    current: current.epoch.clone(),
                    boundary: None,
                    next: ScheduledSlot::Ready(next.clone()),
                    after_next: ScheduledSlot::Ready(ScheduledConfig {
                        height: height + 2,
                        ..next.clone()
                    }),
                })
                .unwrap();
            *schedule.get_mut() =
                RetainedConsensusSchedule::admit(&advanced, &state.ivm_execution_budget()).unwrap();
        }
        schedule.commit();
    }
    let count_events = |events: &[EventBox]| {
        events.iter().filter(|event| {
            matches!(event, EventBox::Data(data) if matches!(data.as_ref(), DataEvent::RuntimeUpgrade(_)))
        }).count()
    };
    let [_, blocked, _, later] = ids;
    assert_ne!(blocked, later);
    {
        let view = state.view();
        assert!(!redemption::live(view.world()));
        let row = view.world.runtime_change_sets().get(&later).unwrap();
        let seated = support_committee(view.world(), 25).unwrap();
        assert_eq!(row.status, ChangeSetStatusV1::Scheduled);
        assert!(!ready(row, later, 24, 24_000, &seated));
        assert!(ready(row, later, 25, 25_000, &seated));
        assert_eq!(
            row.change_set.predecessor,
            view.world.runtime_selection().id().unwrap()
        );
    }
    // Dropping this candidate must leave the parent eligible to retry. Once
    // committed, neither the lapsed change nor the new one may fire again.
    for publish in [false, true] {
        {
            let view = state.view();
            let row = view.world.runtime_change_sets().get(&later).unwrap();
            assert_eq!(row.status, ChangeSetStatusV1::Scheduled);
        }
        let block = state.try_block(rotation_header(25)).unwrap();
        assert_eq!(block.world.runtime_selection.get(), &drained_disable);
        let rows = &block.world.runtime_change_sets;
        assert_eq!(
            rows.get(&blocked).unwrap().status,
            ChangeSetStatusV1::Lapsed(22)
        );
        assert_eq!(
            rows.get(&later).unwrap().status,
            ChangeSetStatusV1::Activated(25)
        );
        assert_eq!(count_events(block.world.pending_external_events()), 1);
        if publish {
            block.commit_world_overlay_for_testing().unwrap();
        }
    }
    redemption::validate_generation(&state.world.view()).unwrap();
    let block = state.try_block(rotation_header(26)).unwrap();
    assert_eq!(block.world.runtime_selection.get(), &drained_disable);
    assert_eq!(
        block.world.runtime_change_sets.get(&later).unwrap().status,
        ChangeSetStatusV1::Activated(25)
    );
    assert_eq!(count_events(block.world.pending_external_events()), 0);
}
