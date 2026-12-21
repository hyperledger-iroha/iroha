//! Re-evaluate waiting changes against the actual activation block.

use super::*;
use crate::state::State;

fn set_width(state: &State, id: ChangeSetId, width: u64) {
    let mut rows = state.world.runtime_change_sets.block();
    rows.get_mut(&id).unwrap().support_window_blocks = NonZeroU64::new(width).unwrap();
    rows.commit();
}

#[test]
fn support_must_cover_the_frozen_interval_including_its_last_height() {
    let change = test_support::deprecate_baseline_bundle(network(), 150);
    let id = change.id().unwrap();
    let mut row = record(change.clone());
    row.support_window_blocks = NonZeroU64::new(3).unwrap();
    let members = validators();
    let signer = &members[0];
    let committee = keys(&[signer]);
    let sign = |start, end| {
        let mut statement = attest(&change, signer).attestation;
        statement.valid_from = start;
        statement.valid_until = end;
        statement.sign(signer.private_key()).unwrap()
    };
    for rejected in [sign(151, 153), sign(150, 152)] {
        assert!(check_attestation(&row, id, &rejected, &committee).is_err());
    }
    let full = sign(150, 153);
    check_attestation(&row, id, &full, &committee).unwrap();
    record_attestation(&mut row, full);
    for height in 149..=153 {
        assert_eq!(
            ready(&row, id, height, 10_000, &committee),
            (150..153).contains(&height)
        );
    }
    row.support_window_blocks = NonZeroU64::MAX;
    assert!(check_attestation(&row, id, &sign(100, u64::MAX), &committee).is_err());
    assert!(!ready(&row, id, 150, 10_000, &committee));
}

#[test]
fn missing_member_waits_then_lapses_on_the_last_height() {
    let change = test_support::deprecate_baseline_bundle(network(), 150);
    let id = change.id().unwrap();
    let members = validators();
    let state = scheduled_state(&change, &members, 3);
    set_width(&state, id, 3);
    for height in 150..=152 {
        let mut block = state.try_block(header_at(height)).unwrap();
        assert_eq!(*block.world.runtime_selection.get(), baseline());
        let row = block.world.runtime_change_sets.get(&id).unwrap();
        assert_eq!(row.attestations.len(), 3);
        if height == 152 {
            assert_eq!(row.status, ChangeSetStatusV1::Lapsed(height));
        } else {
            assert_eq!(row.status, ChangeSetStatusV1::Scheduled);
            let tx = block.transaction();
            let committee = activation_committee(&tx.world, height).unwrap();
            assert_eq!(committee.len(), 4);
            let reason = lapse_reason(&tx.world, id, height, 10_000, &committee).unwrap();
            assert!(reason.contains(&members[3].public_key().to_string()));
            assert!(
                lapse_reason(&tx.world, id, 153, 10_000, &committee)
                    .unwrap()
                    .contains("outside")
            );
        }
        block.commit_world_overlay_for_testing().unwrap();
    }
}

#[test]
fn later_change_set_waits_behind_a_pending_predecessor_even_after_an_intervening_lapse() {
    // All three share the same effective height and predecessor. Their canonical
    // identities alone decide the order, independently of insertion order.
    let mut changes = [1, 2, 3].map(|byte| {
        let mut change = test_support::deprecate_baseline_bundle(network(), 150);
        change.qualification = [byte; 32];
        change
    });
    changes.sort_by_key(|change| change.id().unwrap());
    let members = validators();
    let state = scheduled_state(&changes[0], &members, 3);
    set_width(&state, changes[0].id().unwrap(), 2);
    let mut rows = state.world.runtime_change_sets.block();
    for (i, width) in [(2, 3), (1, 1)] {
        let mut row = record(changes[i].clone());
        row.support_window_blocks = NonZeroU64::new(width).unwrap();
        for signer in &members {
            record_attestation(&mut row, attest(&changes[i], signer));
        }
        rows.insert(changes[i].id().unwrap(), row);
    }
    rows.commit();
    let block = state.try_block(header_at(150)).unwrap();
    let status = |idx: usize| {
        block
            .world
            .runtime_change_sets
            .get(&changes[idx].id().unwrap())
            .unwrap()
            .status
    };
    assert_eq!(status(0), ChangeSetStatusV1::Scheduled);
    assert_eq!(status(1), ChangeSetStatusV1::Lapsed(150));
    assert_eq!(status(2), ChangeSetStatusV1::Scheduled);
    assert_eq!(*block.world.runtime_selection.get(), baseline());
    block.commit_world_overlay_for_testing().unwrap();
    let next = state.try_block(header_at(151)).unwrap();
    let status = |idx: usize| {
        next.world
            .runtime_change_sets
            .get(&changes[idx].id().unwrap())
            .unwrap()
            .status
    };
    assert_eq!(status(0), ChangeSetStatusV1::Lapsed(151));
    assert_eq!(status(1), ChangeSetStatusV1::Lapsed(150));
    assert_eq!(status(2), ChangeSetStatusV1::Activated(151));
}

#[test]
fn an_impossible_predecessor_does_not_wait_for_support() {
    let mut change = test_support::deprecate_baseline_bundle(network(), 150);
    std::mem::swap(&mut change.predecessor, &mut change.successor);
    let id = change.id().unwrap();
    let state = scheduled_state(&change, &validators(), 0);
    set_width(&state, id, 3);
    let block = state.try_block(header_at(150)).unwrap();
    assert_eq!(
        block.world.runtime_change_sets.get(&id).unwrap().status,
        ChangeSetStatusV1::Lapsed(150)
    );
}

#[test]
fn waiting_for_notice_rechecks_atomic_bundles_at_the_actual_activation_height() {
    use iroha_data_model::isi::private_settlement::FinalizeAtomicPrivateSettlementV1;
    let change = test_support::restrict_baseline_interface(
        network(),
        150,
        FinalizeAtomicPrivateSettlementV1::WIRE_ID,
        RestrictionKindV1::Disabled,
    );
    let id = change.id().unwrap();
    for registered in [false, true] {
        let state = scheduled_state(&change, &validators(), 4);
        let mut rows = state.world.runtime_change_sets.block();
        let row = rows.get_mut(&id).unwrap();
        row.support_window_blocks = NonZeroU64::new(3).unwrap();
        row.approved_ms = 9_501;
        rows.commit();
        let block = state.try_block(header_at(150)).unwrap();
        assert_eq!(
            block.world.runtime_change_sets.get(&id).unwrap().status,
            ChangeSetStatusV1::Scheduled
        );
        block.commit_world_overlay_for_testing().unwrap();
        if registered {
            let mut counts = state.world.private_settlement_lock_counts.block();
            counts.insert(Hash::new(b"bundle acquired while waiting"), 1);
            counts.commit();
        }
        let next = state
            .try_block(iroha_data_model::block::BlockHeader::new(
                NonZeroU64::new(151).unwrap(),
                None,
                None,
                10_001,
                0,
            ))
            .unwrap();
        let row = next.world.runtime_change_sets.get(&id).unwrap();
        if registered {
            assert_eq!(row.status, ChangeSetStatusV1::Lapsed(151));
            assert_eq!(*next.world.runtime_selection.get(), baseline());
        } else {
            assert_eq!(row.status, ChangeSetStatusV1::Activated(151));
            assert_eq!(
                next.world.runtime_selection.get().id().unwrap(),
                change.successor
            );
        }
    }
}

// Notice delays the first row by one block. Both signed changes become due at 151.
fn delayed_pair(
    first: &ChangeSetV1,
    second: &ChangeSetV1,
) -> (State, iroha_data_model::block::BlockHeader) {
    let members = validators();
    let state = scheduled_state(first, &members, members.len());
    let mut rows = state.world.runtime_change_sets.block();
    let first_id = first.id().unwrap();
    let head = rows.get_mut(&first_id).unwrap();
    head.support_window_blocks = NonZeroU64::new(2).unwrap();
    head.approved_ms = 9_501;
    let mut tail = record(second.clone());
    for signer in &members {
        record_attestation(&mut tail, attest(second, signer));
    }
    rows.insert(second.id().unwrap(), tail);
    rows.commit();

    let block = state.try_block(header_at(150)).unwrap();
    assert_eq!(
        block
            .world
            .runtime_change_sets
            .get(&first_id)
            .unwrap()
            .status,
        ChangeSetStatusV1::Scheduled
    );
    block.commit_world_overlay_for_testing().unwrap();
    (
        state,
        iroha_data_model::block::BlockHeader::new(
            NonZeroU64::new(151).unwrap(),
            None,
            None,
            10_001,
            0,
        ),
    )
}

#[test]
fn a_supported_final_selection_cannot_mask_an_unsupported_intermediate_one() {
    // A -> B adds an instruction this release cannot execute. B -> C removes
    // that instruction and deprecates the baseline bundle. C alone is supported.
    let first = add_instruction(150);
    let mut second = test_support::deprecate_baseline_bundle(network(), 151);
    second.predecessor = first.successor;
    let Some(SelectionTransitionV1::Bind(binding)) = first.transitions.last() else {
        panic!("the added instruction has a binding");
    };
    second
        .transitions
        .push(SelectionTransitionV1::Unbind(binding.wire_id.clone()));
    for definition in [binding.implementation, binding.interface] {
        second.transitions.extend([
            SelectionTransitionV1::Restrict {
                definition,
                restriction: RestrictionKindV1::Disabled,
            },
            SelectionTransitionV1::Deactivate(definition),
        ]);
    }
    let catalog = release_catalog().unwrap();
    let middle = first.apply(&baseline(), &catalog.definitions).unwrap();
    assert!(catalog.unsupported(&middle.selection).is_some());
    let mut definitions = catalog.definitions.clone();
    definitions.extend(middle.published);
    let last = second.apply(&middle.selection, &definitions).unwrap();
    assert!(catalog.unsupported(&last.selection).is_none());

    let (state, header) = delayed_pair(&first, &second);
    let error = state
        .try_block(header)
        .err()
        .expect("stop at the unsupported intermediate selection");
    let crate::state::StateBlockStartError::Storage(
        crate::state::StateStorageAdmissionError::UnsupportedRuntime {
            height: 151,
            reason,
        },
    ) = error
    else {
        panic!("expected an unsupported release, got {error:?}")
    };
    assert!(reason.contains(&first.successor.to_string()), "{reason}");
    assert_eq!(*state.world.runtime_selection.view().get(), baseline());
    for id in [first.id().unwrap(), second.id().unwrap()] {
        assert_eq!(
            state
                .world
                .runtime_change_sets
                .view()
                .get(&id)
                .unwrap()
                .status,
            ChangeSetStatusV1::Scheduled
        );
    }
}

#[test]
fn closing_c10_in_the_same_block_cannot_mask_insufficient_intermediate_output_capacity() {
    use crate::runtime::{catalog::additions, lifecycle_support::projected_output_support};
    use SelectionTransitionV1 as Step;

    let catalog = release_catalog().unwrap();
    let definitions = published();
    let view = definitions.view();
    let published = PublishedDefinitions(&view);
    let open = catalog
        .activation(
            additions::IVM_C10.module,
            &catalog.baseline,
            &published,
            network(),
            150,
            [0xc1; 32],
        )
        .unwrap();
    let middle = open.apply(&catalog.baseline, &published).unwrap().selection;
    assert!(catalog.unsupported(&middle).is_none());

    // Rebind the original services with no outstanding C10 registrations.
    // Installed storage and all published descriptors survive the closure.
    let mut closed = baseline();
    closed
        .installed_storage
        .clone_from(&middle.installed_storage);
    let mut transitions = vec![Step::SetServicesProfile(closed.services_profile)];
    for &definition in &middle.active {
        if closed.active.binary_search(&definition).is_err() {
            transitions.extend([
                Step::Restrict {
                    definition,
                    restriction: RestrictionKindV1::Disabled,
                },
                Step::Deactivate(definition),
            ]);
        }
    }
    for &definition in &closed.active {
        if middle.active.binary_search(&definition).is_err() {
            transitions.push(Step::Activate(definition));
        }
    }
    for binding in &middle.bindings {
        if closed
            .bindings
            .binary_search_by(|old| old.wire_id.cmp(&binding.wire_id))
            .is_err()
        {
            transitions.push(Step::Unbind(binding.wire_id.clone()));
        }
    }
    transitions.extend(closed.bindings.iter().cloned().map(Step::Bind));
    let close = ChangeSetV1 {
        network: open.network,
        root: open.root,
        predecessor: open.successor,
        successor: closed.id().unwrap(),
        effective_height: 151,
        publish: Vec::new(),
        transitions,
        qualification: [0xc2; 32],
    };
    let ids = [open.id().unwrap(), close.id().unwrap()];
    let (control, header) = delayed_pair(&open, &close);
    let block = control.try_block(header).unwrap();
    assert_eq!(*block.world.runtime_selection.get(), closed);
    for id in ids {
        assert_eq!(
            block.world.runtime_change_sets.get(&id).unwrap().status,
            ChangeSetStatusV1::Activated(151)
        );
    }
    drop(block);

    let (state, header) = delayed_pair(&open, &close);
    install_tight_output_policy(&state);
    let expected = {
        let world = state.world.view();
        projected_output_support(&world, &closed).unwrap();
        projected_output_support(&world, &middle).unwrap_err()
    };
    let error = state
        .try_block(header)
        .err()
        .expect("stop at the C10 opening");
    let crate::state::StateBlockStartError::Storage(
        crate::state::StateStorageAdmissionError::UnsupportedRuntime {
            height: 151,
            reason,
        },
    ) = error
    else {
        panic!("expected an unsupported release, got {error:?}")
    };
    assert_eq!(reason, format!("selection {}: {expected}", open.successor));
    assert_eq!(
        *state.world.runtime_selection.view().get(),
        catalog.baseline
    );
    let rows = state.world.runtime_change_sets.view();
    for id in ids {
        assert_eq!(rows.get(&id).unwrap().status, ChangeSetStatusV1::Scheduled);
    }
    let definitions = state.world.runtime_definitions.view();
    assert!(
        open.publish
            .iter()
            .all(|descriptor| definitions.get(&descriptor.id().unwrap()).is_none())
    );
}
