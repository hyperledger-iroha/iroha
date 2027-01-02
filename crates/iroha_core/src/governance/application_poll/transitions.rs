//! Pending application ballots are bound to their original board and parent view.

use super::*;
use crate::{queue::Queue, state::State};
use iroha_primitives::time::MockTimeHandle;
use std::{num::NonZeroUsize, sync::Arc, time::Duration};

pub(super) fn check_queue(
    state: &State,
    queue: &Arc<Queue>,
    clock: &MockTimeHandle,
    envelope: &Envelope,
) {
    let offered = || {
        queue
            .bounded_pending_inputs(&state.view(), NonZeroUsize::new(8).unwrap())
            .expect("healthy queue")
            .len()
    };
    let scope = &envelope.ballot.scope;
    // The enrollment-time setting survives a change to future polls.
    let mut changed = state.world.block();
    changed.set_parameter_for_testing(test_stamp(20)).unwrap();
    changed.commit();
    assert_eq!(stamp(state.view().world()), Some(20));
    let poll = lookup(state.view().world(), scope).unwrap().unwrap();
    assert_eq!(poll.bits, 22);
    assert!(poll.precheck(&envelope.network_id, envelope).is_ok());
    assert_eq!(offered(), 1);
    // Even when the parent time lags the local clock, an expired poll is
    // never proposed. Restore the local clock to isolate removal below.
    clock.set(Duration::from_millis(1_900_000));
    assert_eq!(offered(), 0);
    clock.set(Duration::from_millis(1_700_000));
    assert_eq!(offered(), 1);
    let mut removed = state.world.block();
    let record = removed
        .smart_contract_state
        .remove(scope_key(scope))
        .unwrap();
    removed.commit();
    assert_eq!(offered(), 0);
    let mut restored = state.world.block();
    restored
        .smart_contract_state
        .insert(scope_key(scope), record);
    restored.commit();
}

#[derive(Clone, Copy)]
pub(super) enum Change {
    Close,
    Rebind,
}

fn exercise_change(change: Change) {
    // The fixture nests block construction and the support committee on
    // top of the proof setup. Give that test the web worker stack budget.
    std::thread::Builder::new()
        .stack_size(8 * 1024 * 1024)
        .spawn(move || {
            for from_genesis in [true, false] {
                super::tests::exercise_ballot(from_genesis, Some(change));
            }
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn block_start_closes_polls_after_a_valid_ballot_was_offered() {
    exercise_change(Change::Close);
}

#[test]
fn block_start_rebinds_set_key_value_after_a_valid_ballot_was_offered() {
    exercise_change(Change::Rebind);
}

// Give the actual block-start hook an all-validator scheduled change, using
// the same signed support fixture as runtime/change_set/tests.rs.
pub(super) fn check_change(
    state: &State,
    queue: &Arc<Queue>,
    frame: &CanonicalAnonymousBallotEnvelopeV1,
    action: Change,
    from_genesis: bool,
) {
    use crate::{
        governance::parliament_anonymous::ballot_input::execute_ballot_input,
        runtime::{
            catalog::additions::APPLICATION_POLLS,
            change_set::{record_attestation, test_support::install_support_committee},
            release_catalog,
        },
    };
    use iroha_data_model::{
        block::BlockHeader,
        runtime::{
            definition::RestrictionEntryV1,
            lifecycle::{
                ChangeSetRecordV1, ChangeSetStatusV1, ChangeSetV1, RestrictionKindV1, RootScopeV1,
                RuntimeNoticeV1, SelectionTransitionV1, SupportAttestationV1,
            },
        },
    };
    let height = 200;
    let current = state.world.runtime_selection.view().get().clone();
    let mut next = current.clone();
    let wire = APPLICATION_POLLS.rebinds[0];
    let binding = next
        .bindings
        .iter_mut()
        .find(|b| b.wire_id == wire)
        .unwrap();
    let transition = match action {
        Change::Close => {
            let definition = binding.implementation;
            let restriction = RestrictionKindV1::AdmissionClosed;
            next.restrictions.push(RestrictionEntryV1 {
                definition,
                restriction: restriction.at(height),
            });
            next.restrictions.sort_unstable();
            SelectionTransitionV1::Restrict {
                definition,
                restriction,
            }
        }
        Change::Rebind => {
            use iroha_data_model::runtime::definition::{DefinitionDescriptorV1, EntrypointV1};
            // A composed services profile may have a different ordinary owner
            // from the catalog baseline. Restore a published active owner of
            // this exact interface on the selected profile.
            let catalog = release_catalog().unwrap();
            let ordinary = current
                .active
                .iter()
                .copied()
                .find(|id| {
                    if catalog.native_module(id) == Some(APPLICATION_POLLS.module) {
                        return false;
                    }
                    let Some(DefinitionDescriptorV1::Implementation(owner)) =
                        catalog.definitions.get(id)
                    else {
                        return false;
                    };
                    owner.services_profile == current.services_profile
                        && matches!(&owner.entrypoint, EntrypointV1::Instructions(ids)
                        if ids.binary_search(&binding.interface).is_ok())
                })
                .expect("ordinary owner of the metadata instruction in the active profile");
            assert_ne!(binding.implementation, ordinary);
            binding.implementation = ordinary;
            SelectionTransitionV1::Bind(binding.clone())
        }
    };
    let change = ChangeSetV1 {
        network: *state.network_id_ref(),
        root: RootScopeV1::Universal,
        predecessor: current.id().unwrap(),
        successor: next.id().unwrap(),
        effective_height: height,
        publish: Vec::new(),
        transitions: vec![transition],
        qualification: [0x34; 32],
    };
    let id = change.id().unwrap();
    let mut scheduled = ChangeSetRecordV1 {
        change_set: change.clone(),
        support_window_blocks: std::num::NonZeroU64::MIN,
        status: ChangeSetStatusV1::Scheduled,
        proposed_ms: 0,
        approved_height: 100,
        approved_ms: 0,
        notice: RuntimeNoticeV1 {
            blocks: 100,
            ms: 1_000,
            approval_cushion_ms: 500,
        },
        attestations: Vec::new(),
    };
    for pair in install_support_committee(state, height) {
        let attestation = SupportAttestationV1 {
            network: change.network,
            root: change.root,
            change_set: id,
            predecessor: change.predecessor,
            successor: change.successor,
            tested_checkpoint: 90,
            valid_from: 100,
            valid_until: 1_000,
            release: [0x44; 32],
            validator: pair.public_key().clone(),
        }
        .sign(pair.private_key())
        .unwrap();
        record_attestation(&mut scheduled, attestation);
    }
    let mut changes = state.world.runtime_change_sets.block();
    changes.insert(id, scheduled);
    changes.commit();
    let offered = || {
        queue
            .bounded_pending_inputs(&state.view(), NonZeroUsize::new(8).unwrap())
            .unwrap()
            .len()
    };
    assert_eq!(offered(), 1);
    let header = |n: u64| BlockHeader::new(n.try_into().unwrap(), None, None, 1_700_000 + n, 0);
    // This component carrier has no signed schedule capture. Supply the
    // global chain's governance pass at the pristine stage, as the Network
    // ballot fixture does. The ordinary block start then activates the
    // supported change set before execution sees the selected input.
    let mut block = state
        .block_with_pristine_stage(header(height), |block| {
            assert!(selected(&block.world));
            crate::state::governance_start::run_on_global_chain::<()>(block, |_| Ok(()))
        })
        .expect("real block start");
    assert_eq!(block.world.runtime_selection.get(), &next);
    assert!(!selected(&block.world));
    let parliament = block.parliament_pass_ran();
    assert_eq!(parliament, !from_genesis);
    let mut tx = block.try_transaction().unwrap();
    assert_eq!(
        execute_ballot_input(&mut tx, frame, 0, parliament),
        Ok(Outcome::Rejected(Reject::OutsideCastingWindow))
    );
    drop(tx);
    block.commit_world_overlay_for_testing().unwrap();
    assert_eq!(offered(), 0);
    let following = state
        .try_block(header(height + 1))
        .expect("normal next block");
    assert!(!selected(&following.world));
}
