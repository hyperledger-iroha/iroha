//! A funded ordinary redemption crosses an NPoS handoff. The schedule uses the wallet
//! fixture's network and an explicit boundary outcome. The wallet fixture supplies its
//! package verifier. Neither the boundary certificate nor the proof is qualified here.

use iroha_data_model::{
    events::{
        EventBox,
        data::{
            DataEvent,
            runtime_upgrade::{RuntimeUpgradeActivated, RuntimeUpgradeEvent, RuntimeUpgradeLapsed},
        },
    },
    isi::kagemusha_wallet::{KagemushaWalletLedgerActionV1 as Action, KagemushaWalletLedgerV1},
    sumeragi::epoch::ValidatorEpochAuthorizationV1,
};

use super::*;
use crate::{kagemusha_wallet_v1::with_funded_redemption, state::WorldReadOnly};

const LAST: u64 = HANDOFF + 1;

fn schedule_restriction(state: &State, restriction: RestrictionKindV1, due: u64) -> ChangeSetV1 {
    let view = state.view();
    let published = PublishedDefinitions(view.world.runtime_definitions());
    let current = view.world.runtime_selection();
    let pending = view
        .world
        .runtime_change_sets()
        .iter()
        .map(|(id, row)| (*id, row.clone()))
        .collect();
    let (before, added) = projected_selection(current, &pending, due, &published).unwrap();
    assert!(added.is_empty());
    let wire = KagemushaWalletLedgerV1::WIRE_ID;
    let interface = before
        .bindings
        .iter()
        .find(|b| b.wire_id == wire)
        .unwrap()
        .interface;
    let mut after = before.clone();
    after
        .restrictions
        .retain(|entry| entry.definition != interface);
    after.restrictions.push(RestrictionEntryV1 {
        definition: interface,
        restriction: restriction.at(due),
    });
    after.restrictions.sort_by_key(|entry| entry.definition);
    let change = ChangeSetV1 {
        network: state.network_id,
        root: RootScopeV1::Universal,
        predecessor: before.id().unwrap(),
        successor: after.id().unwrap(),
        effective_height: due,
        publish: Vec::new(),
        transitions: vec![SelectionTransitionV1::Restrict {
            definition: interface,
            restriction,
        }],
        qualification: [0x35; 32],
    };
    let mut scheduled = record(change.clone());
    scheduled.proposed_ms = 2_500;
    scheduled.approved_ms = 3_000;
    scheduled.support_window_blocks =
        checked_support_window(&change, NonZeroU64::new(LAST + 1 - BOUNDARY).unwrap()).unwrap();
    let id = change.id().unwrap();
    let (admitted, spartan) = admit_projection(
        &change,
        &state.network_id,
        scheduled.approved_height,
        scheduled.notice,
        current,
        &pending,
        &published,
        EngineRule::Committed,
    )
    .unwrap();
    assert_eq!(admitted, id);
    assert!(!spartan);
    assert_eq!(change.apply(&before, &published).unwrap().selection, after);
    drop(view);
    // Governance's approved row is an input. Every attestation below uses the actual
    // carrier's scheduled committee and the production signature checks.
    let mut changes = state.world.runtime_change_sets.block();
    changes.insert(id, scheduled);
    changes.commit();
    change
}

fn submit_incumbents(state: &State, change: &ChangeSetV1) -> Vec<SignedSupportAttestationV1> {
    let id = change.id().unwrap();
    let old = incumbent();
    let mut block = state.try_block(header_at(BOUNDARY)).unwrap();
    let mut tx = block.transaction();
    assert!(submit(&mut tx, attest(change, &successor()[2])).is_err());
    let mut evidence = Vec::new();
    for signer in &old[..3] {
        let signed = attest(change, signer);
        submit(&mut tx, signed.clone()).unwrap();
        evidence.push(signed);
    }
    let row = tx.world.runtime_change_sets.get(&id).unwrap();
    assert_eq!(row.status, ChangeSetStatusV1::Scheduled);
    assert_eq!(
        missing_supporters(&public_keys(&old), &row.attestations, id, BOUNDARY),
        public_keys(&old[3..])
    );
    assert!(!ready(row, id, BOUNDARY, 10_000, &public_keys(&old)));
    tx.apply();
    block.commit_world_overlay_for_testing().unwrap();
    evidence
}

fn relay_after_handoff(
    state: &State,
    change: &ChangeSetV1,
    joining: usize,
    evidence: &mut Vec<SignedSupportAttestationV1>,
) -> Option<String> {
    let id = change.id().unwrap();
    let mut block = state.try_block(header_at(HANDOFF)).unwrap();
    let mut tx = block.transaction();
    let seated = activation_committee(&tx.world, LAST).unwrap();
    let new = successor();
    if joining == 0 {
        assert!(submit(&mut tx, attest(change, &new[2])).is_err());
    } else {
        assert!(submit(&mut tx, attest(change, &incumbent()[3])).is_err());
        for signer in &new[2..2 + joining] {
            let signed = attest(change, signer);
            submit(&mut tx, signed.clone()).unwrap();
            evidence.push(signed);
        }
    }
    evidence.sort_by(|a, b| a.attestation.validator.cmp(&b.attestation.validator));
    let row = tx.world.runtime_change_sets.get(&id).unwrap();
    assert_eq!(row.attestations.as_slice(), evidence.as_slice());
    assert_eq!(row.status, ChangeSetStatusV1::Scheduled);
    assert_eq!(
        tx.world.runtime_selection.get().id().unwrap(),
        change.predecessor
    );
    assert_eq!(ready(row, id, LAST, 10_000, &seated), joining == 2);
    let reason = lapse_reason(&tx.world, id, LAST, 10_000, &seated);
    tx.apply();
    block.commit_world_overlay_for_testing().unwrap();
    reason
}

fn terminal(
    state: &State,
    change: &ChangeSetV1,
    evidence: &[SignedSupportAttestationV1],
    activates: bool,
    header: iroha_data_model::block::BlockHeader,
) {
    let height = header.height().get();
    let id = change.id().unwrap();
    let (status, selection, event) = if activates {
        (
            ChangeSetStatusV1::Activated(height),
            change.successor,
            RuntimeUpgradeEvent::Activated(RuntimeUpgradeActivated {
                id,
                height,
                successor: change.successor,
            }),
        )
    } else {
        (
            ChangeSetStatusV1::Lapsed(height),
            change.predecessor,
            RuntimeUpgradeEvent::Lapsed(RuntimeUpgradeLapsed { id, height }),
        )
    };
    // Discard an initial attempt. Only the second execution publishes the World overlay.
    for publish in [false, true] {
        let mut block = state.try_block(header).unwrap();
        let row = block.world.runtime_change_sets.get(&id).unwrap();
        assert_eq!(row.status, status);
        assert_eq!(row.attestations, evidence);
        assert_eq!(block.world.runtime_selection.get().id().unwrap(), selection);
        let events = block
            .world
            .pending_external_events()
            .iter()
            .filter_map(|e| match e {
                EventBox::Data(data) => match data.as_ref() {
                    DataEvent::RuntimeUpgrade(event) => Some(event),
                    _ => None,
                },
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(events, [&event]);
        if publish {
            let mut tx = block.transaction();
            assert!(submit(&mut tx, attest(change, &successor()[3])).is_err());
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
            assert_eq!(
                crate::runtime::resolve_executing(&tx, &new_load).is_err(),
                activates
            );
            drop(tx);
            block.commit_world_overlay_for_testing().unwrap();
        }
    }
    let view = state.view();
    assert_eq!(view.world.runtime_selection().id().unwrap(), selection);
    assert_eq!(
        view.world.runtime_change_sets().get(&id).unwrap().status,
        status
    );
}

fn install_wallet_schedule(state: &State, outcome: Boundary) {
    // Only the roster, PoPs and layout come from the signed test genesis. Construct
    // the component schedule for the network already bound into the wallet claim.
    let mut initial = genesis_epoch();
    initial.network_id = state.network_id;
    initial.authorization =
        ValidatorEpochAuthorizationV1::genesis(&initial.generation(), EPOCH).unwrap();
    initial.validate().unwrap();
    install_schedule(state, &initial, outcome);
}

fn run(restriction: RestrictionKindV1, joining: usize) {
    let handoff = |state: &State| {
        let outcome = if joining == 0 {
            Boundary::Retain
        } else {
            Boundary::Rotate
        };
        install_wallet_schedule(state, outcome);
        let change = schedule_restriction(state, restriction, BOUNDARY);
        let mut evidence = submit_incumbents(state, &change);
        let reason = relay_after_handoff(state, &change, joining, &mut evidence);
        match (joining, restriction) {
            (0 | 1, _) => {
                let missing = if joining == 0 {
                    incumbent()
                } else {
                    successor()
                };
                let key = missing[3].public_key();
                assert_eq!(
                    reason,
                    Some(format!("these committee members have not attested: {key}"))
                );
            }
            (2, RestrictionKindV1::Disabled) => {
                let reason = reason.expect("funded liability");
                assert!(reason.contains("held for KAGEMUSHA redemption"), "{reason}");
            }
            (2, RestrictionKindV1::CompletionOnly) => assert_eq!(reason, None),
            _ => panic!("unexpected test case"),
        }
        terminal(
            state,
            &change,
            &evidence,
            joining == 2 && restriction == RestrictionKindV1::CompletionOnly,
            header_at(LAST),
        );
        state.view().world.runtime_selection().id().unwrap()
    };
    with_funded_redemption(LAST + 1, handoff, |state, selection| {
        // Neither payout nor its exact retry can change the terminal selection.
        assert_eq!(
            state.view().world.runtime_selection().id().unwrap(),
            selection
        );
    });
}

#[test]
fn funded_redemption_blocks_disable_despite_full_successor_support() {
    run(RestrictionKindV1::Disabled, 2);
}

#[test]
fn funded_redemption_survives_completion_only_activation_after_rotation() {
    run(RestrictionKindV1::CompletionOnly, 2);
}

#[test]
fn funded_redemption_survives_lapse_when_no_spare_is_seated() {
    run(RestrictionKindV1::CompletionOnly, 0);
}

#[test]
fn funded_redemption_survives_lapse_with_one_missing_successor() {
    run(RestrictionKindV1::CompletionOnly, 1);
}

// The wallet fixture commits World overlays only. Advance the authenticated window using
// ordinary unchanged slots of the installed successor epoch, without another boundary.
fn advance_successor(state: &State, through: u64) {
    let mut retained = state.world.consensus_schedule.block();
    let mut graph = retained.get().canonical().clone();
    for height in graph.tip().unwrap() + 1..=through {
        let current = graph.ready(height).unwrap().epoch.clone();
        let next = graph.ready(height + 1).unwrap().clone();
        assert_eq!(current, next.epoch);
        graph = graph
            .advanced(&ScheduleOutcome {
                height,
                current,
                boundary: None,
                next: ScheduledSlot::Ready(next.clone()),
                after_next: ScheduledSlot::Ready(ScheduledConfig {
                    height: height + 2,
                    ..next
                }),
            })
            .unwrap();
    }
    *retained.get_mut() =
        RetainedConsensusSchedule::admit(&graph, &state.ivm_execution_budget()).unwrap();
    retained.commit();
}

#[test]
fn completion_only_allows_a_separately_supported_disable_after_redemption() {
    use crate::runtime::obligations::{LiveObligations, stranded};
    const DISABLE: u64 = LAST + 3;
    let handoff = |state: &State| {
        install_wallet_schedule(state, Boundary::Rotate);
        // Both approvals are fixture inputs. The second must name the projected selection,
        // use its own identity and collect fresh support from the seated committee.
        let first = schedule_restriction(state, RestrictionKindV1::CompletionOnly, BOUNDARY);
        let second = schedule_restriction(state, RestrictionKindV1::Disabled, DISABLE);
        assert_eq!(first.successor, second.predecessor);
        let id = second.id().unwrap();
        let mut evidence = submit_incumbents(state, &first);
        assert_eq!(relay_after_handoff(state, &first, 2, &mut evidence), None);

        let mut block = state.try_block(header_at(LAST)).unwrap();
        let mut tx = block.transaction();
        let activated = tx
            .world
            .runtime_change_sets
            .get(&first.id().unwrap())
            .unwrap();
        assert_eq!(activated.status, ChangeSetStatusV1::Activated(LAST));
        assert_eq!(activated.attestations, evidence);
        let committee = crate::runtime::attestation::support_committee(&tx.world, LAST).unwrap();
        assert!(submit(&mut tx, attest(&second, &incumbent()[3])).is_err());
        for signer in successor() {
            submit(&mut tx, attest(&second, &signer)).unwrap();
        }
        let row = tx.world.runtime_change_sets.get(&id).unwrap().clone();
        assert_eq!(row.status, ChangeSetStatusV1::Scheduled);
        assert_eq!(row.attestations.len(), 4);
        assert!(check_attestation(&row, id, &attest(&first, &successor()[0]), &committee).is_err());
        assert!(!ready(&row, id, LAST, 10_000, &committee));

        // The next selection is structurally closed but would strand this very Load.
        let current = tx.world.runtime_selection.get();
        let published = PublishedDefinitions(&tx.world.runtime_definitions);
        let disabled = second.apply(current, &published).unwrap().selection;
        let funded = LiveObligations::of(&tx.world).with_registered(&tx.world, 10_000);
        let reason = stranded(current, &disabled, &published, &funded).unwrap();
        assert!(reason.contains("held for KAGEMUSHA redemption"), "{reason}");
        tx.apply();
        block.commit_world_overlay_for_testing().unwrap();
        advance_successor(state, LAST);
        (first, second, row)
    };
    with_funded_redemption(LAST + 1, handoff, |state, (first, second, row)| {
        // The charged Unload and its exact retry left the original registration in place.
        // Re-evaluate the identical candidate from the actual drained parent.
        advance_successor(state, DISABLE - 1);
        let id = second.id().unwrap();
        let now_ms = DISABLE * 1_000;
        {
            let mut parent = state.world.block();
            let tx = parent.transaction_without_telemetry(Default::default(), 0);
            assert_eq!(tx.runtime_selection.get().id().unwrap(), first.successor);
            assert_eq!(tx.runtime_change_sets.get(&id), Some(&row));
            let seated = activation_committee(&tx, DISABLE).unwrap();
            assert!(ready(&row, id, DISABLE, now_ms, &seated));
            assert_eq!(lapse_reason(&tx, id, DISABLE, now_ms, &seated), None);
        }
        let header = iroha_data_model::block::BlockHeader::new(
            DISABLE.try_into().unwrap(),
            None,
            None,
            now_ms,
            0,
        );
        let ledger = || {
            state
                .view()
                .world
                .kagemusha_wallet_ledger()
                .iter()
                .map(|(key, value)| (*key, value.clone()))
                .collect::<BTreeMap<_, _>>()
        };
        let settled = ledger();
        terminal(state, &second, &row.attestations, true, header);
        assert!(
            ledger() == settled,
            "disable must retain the registration and payout history"
        );
        let view = state.view();
        assert_eq!(
            view.world
                .runtime_change_sets()
                .get(&first.id().unwrap())
                .unwrap()
                .status,
            ChangeSetStatusV1::Activated(LAST)
        );
        crate::kagemusha_wallet_v1::redemption::validate_generation(view.world()).unwrap();
    });
}
