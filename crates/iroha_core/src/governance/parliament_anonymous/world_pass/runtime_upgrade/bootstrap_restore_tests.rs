//! Restore a bootstrap ballot during casting, after G3 scheduling and at the activation boundary.

use super::super::tests::header;
use super::*;
use crate::{
    governance::parliament_anonymous::{
        AnonymousBallotDecisionV1,
        credentials_tests::{JURY, close_invitations, jury_effect, jury_invitations},
        interface_tests::{create_bootstrap_driver, state, world},
        test_driver::{Answer, anchor, lifecycle_parameters, network},
        world_tests::{arm_at, signed},
    },
    runtime::catalog::additions,
    smartcontracts::Execute,
    state::{
        State, World, deserialize,
        parliament_anonymous_tables::{store_attempt, store_board},
    },
};
use iroha_data_model::{
    governance::anonymous_ballot::{
        AdmissionNonceV1, AdmissionStampV1, AnonymousBallotCorpusEntryV1, BallotChoiceV1,
        Digest512, NullifierV1, ParliamentBallotPurposeV1, ParliamentNetworkBootstrapV1,
        ProofProfileIdV1, RegisterParliamentCredentialV1, VoteAuthorizationV1,
    },
    runtime::lifecycle::{ChangeSetStatusV1, ChangeSetV1, RootScopeV1, RuntimeUpgradeActionV1},
};
use iroha_parliament_ballot::{
    board::BallotBoardV1,
    wallet::{CredentialHandleV1, prepare_registration_v1},
};

fn roundtrip(state: &State, height: u64) -> World {
    let restored = deserialize::decode_world_component_for_testing(&state.world)
        .expect("decode both original snapshot cuts");
    let budget = restored.sccp_committee_generations.allocation_budget();
    deserialize::validate_parliament_anonymous_tables(
        &restored,
        &state.chain_id,
        &network(),
        height,
        budget,
    )
    .expect("validate current and rollback cuts with their own retained authority");
    restored
}

fn on_snapshot_stack(check: fn()) {
    // The fixture holds the before/after Worlds and decodes both snapshot cuts by value.
    let worker = std::thread::Builder::new()
        .name("parliament-bootstrap-restore".into())
        .stack_size(16 * 1024 * 1024)
        .spawn(check)
        .expect("spawn the full World snapshot fixture");
    if let Err(panic) = worker.join() {
        std::panic::resume_unwind(panic);
    }
}

/// Exercise the signed creator and the selected G3 owner with a fixture bootstrap certificate
/// and compact ballot records. No validator has attested the resulting schedule yet.
fn scheduled_addition(
    module: &str,
    window: u64,
) -> (State, GovernanceAnchorV1, GovernanceAttemptId, ChangeSetV1) {
    let state = state(world(false, None));
    let mut block = state.block(header(5, 1_000_000));
    let mut tx = block.transaction();
    let change = crate::runtime::draft_addition(&*tx.world, network(), module, 900_010, [0x59; 32])
        .expect("node draft after Parliament activation");
    assert_eq!(change.root, RootScopeV1::Universal);
    let mut parameters = lifecycle_parameters();
    for sizing in &mut parameters.body_sizes {
        if sizing.body == JURY {
            sizing.target_seats = 3;
            sizing.alternate_cap = 0;
        }
    }
    let mut driver = create_bootstrap_driver(
        &mut tx,
        RuntimeUpgradeActionV1::Schedule(change.clone()),
        &parameters,
    );
    tx.apply();
    block.commit_world_overlay_for_testing().unwrap();
    driver.qualify();
    driver.register_initial();
    driver.advance_to_slot();

    let (election, invited) = jury_invitations(&driver);
    let context = driver
        .state
        .binding_body_context(&network(), election)
        .unwrap();
    let id = driver.id();
    let mut block = state.block(header(driver.height, driver.now_ms));
    let mut tx = block.transaction();
    store_attempt(&mut tx.world, id, driver.state.clone());
    for (index, (assignment, member)) in invited.iter().enumerate() {
        let handle =
            CredentialHandleV1::import_v1(context, &[0x40 + index as u8; 48], None).unwrap();
        let input = RegisterParliamentCredentialV1 {
            governance_attempt_id: driver.id(),
            election_attempt_id: election,
            registration: prepare_registration_v1(&handle, member, assignment).unwrap(),
        };
        if index == 0 {
            let mut wrong = driver.state.clone();
            wrong.purpose = ParliamentBallotPurposeV1::NetworkBootstrap(
                ParliamentNetworkBootstrapV1::taira_v1([0x55; 32]),
            );
            store_attempt(&mut tx.world, id, wrong);
            arm_at(&mut tx, &signed(member, input.clone()), 0);
            assert!(input.clone().execute(member, &mut tx).is_err());
            assert!(!tx.is_execution_deferred());
            assert!(
                tx.world
                    .parliament_anonymous_registrations
                    .get(assignment)
                    .is_none()
            );
            store_attempt(&mut tx.world, id, driver.state.clone());
        }
        arm_at(&mut tx, &signed(member, input.clone()), index as u64);
        input
            .execute(member, &mut tx)
            .expect("the signed invited seat registers under its frozen activated plan");
    }
    driver.state = tx
        .world
        .parliament_anonymous_attempts
        .get(&id)
        .unwrap()
        .clone();
    let records = tx
        .world
        .parliament_anonymous_registrations
        .iter()
        .map(|(assignment, record)| (*assignment, *record))
        .collect();
    tx.apply();
    block.commit_world_overlay_for_testing().unwrap();
    let public: Vec<_> = driver
        .state
        .policy()
        .required_bodies
        .iter()
        .map(|required| required.body)
        .filter(|body| *body != JURY && *body != ParliamentBody::ConfirmationJury)
        .collect();
    for &body in &public {
        driver.answer(body, Answer::Primaries);
    }
    let outcomes = close_invitations(&mut driver, &records);
    let mut ballot =
        BallotBoardV1::restore(jury_effect(&outcomes).board.as_ref().unwrap().board.clone())
            .unwrap();
    for body in public {
        driver.conclude_public(body);
    }
    driver.deliberate(JURY);
    let opening = ballot.schedule_opening(driver.now_ms).unwrap();
    ballot.open(anchor(driver.height + 1, 0, opening)).unwrap();
    let casting_height = driver.height + 2;
    ballot
        .establish_casting_clock(casting_height, opening + 1)
        .unwrap();
    let scope = *ballot.scope();
    // Snapshots store compact accepted entries. Signature, stamp and proof execution against
    // the original envelopes have their own block-input and history tests.
    let mut board_record = ballot.record();
    for i in 0_u8..3 {
        board_record.entries.push(AnonymousBallotCorpusEntryV1 {
            scope,
            vote: BallotChoiceV1::Aye,
            nullifier: NullifierV1::new([i + 1; 128]),
            auth_v: VoteAuthorizationV1::new([i + 4; 64]),
            profile_id: ProofProfileIdV1::V1,
            stamp: AdmissionStampV1 {
                nonce: AdmissionNonceV1::new([i; 32]),
            },
            envelope_digest: Digest512::new([i + 7; 64]),
            height: casting_height,
            input_index: u32::from(i),
        });
    }

    let mut block = state.block(header(casting_height, opening + 1));
    let mut tx = block.transaction();
    store_attempt(&mut tx.world, id, driver.state.clone());
    store_board(&mut tx.world, scope, board_record.clone());
    tx.apply();
    block.commit_world_overlay_for_testing().unwrap();
    let voting = roundtrip(&state, casting_height);
    assert_eq!(
        voting.view().parliament_anonymous_boards.get(&scope),
        Some(&board_record)
    );

    let mut ballot = BallotBoardV1::restore(board_record).unwrap();
    let closed_at = anchor(casting_height + 1, 0, ballot.closing_ms().unwrap());
    ballot.close(closed_at).unwrap();
    assert_eq!(
        driver
            .state
            .close_ballot(id, *ballot.closure().unwrap(), &network(), Vec::new),
        Ok(AnonymousBallotDecisionV1::Certified)
    );
    let mut block = state.block(header(closed_at.height, closed_at.timestamp_ms));
    let mut tx = block.transaction();
    store_attempt(&mut tx.world, id, driver.state);
    store_board(&mut tx.world, scope, ballot.record());
    // A real closed board authenticates its original opening independently of the
    // proposal kind. This runtime-only purpose can never authorize an SCCP action.
    let attempt = stored_attempt(&tx, id).unwrap();
    let certificate = attempt.certificate().unwrap();
    let original = ballot.record().opening.unwrap();
    assert_eq!(
        sccp::policy_opening(&tx, &attempt, certificate).unwrap(),
        original
    );
    let mut wrong = ballot.record();
    wrong.opening.as_mut().unwrap().position += 1;
    store_board(&mut tx.world, scope, wrong);
    assert!(sccp::policy_opening(&tx, &attempt, certificate).is_err());
    store_board(&mut tx.world, scope, ballot.record());
    // The proposal froze notice with a one-height policy. G3 must take the window
    // from the policy committed at scheduling, even if it changed during voting.
    if window != 1 {
        use crate::runtime::change_set::test_support;
        let mut policy = test_support::short_policy(1);
        policy.support_window_blocks = std::num::NonZeroU64::new(window).unwrap();
        test_support::commit_policy(&mut tx, &policy);
    }
    tx.apply();
    block.commit_world_overlay_for_testing().unwrap();

    let now = state
        .world
        .view()
        .parliament_anonymous_attempts
        .get(&id)
        .unwrap()
        .enactment_due_ms()
        .unwrap();
    let at = anchor(closed_at.height + 1, 0, now);
    let mut block = state.block(header(at.height, at.timestamp_ms));
    apply(
        &mut block,
        id,
        at,
        &mut RuntimeEnactmentResultsV1::new(at.height, now),
    )
    .unwrap();
    block.commit_world_overlay_for_testing().unwrap();
    (state, at, id, change)
}

#[test]
fn bootstrap_voting_and_enacted_snapshots_authenticate_both_cuts() {
    on_snapshot_stack(check_bootstrap_snapshots);
}

fn check_bootstrap_snapshots() {
    let (state, at, id, change) = scheduled_addition(additions::KAGEMUSHA_SPARTAN.module, 3);
    let target = change.id().unwrap();
    let enacted = roundtrip(&state, at.height);
    assert_eq!(
        enacted
            .view()
            .parliament_anonymous_runtime_enactments
            .get(&id)
            .unwrap()
            .status,
        GovernanceAttemptStatusV1::Enacted
    );
    assert_eq!(
        enacted
            .view()
            .runtime_change_sets
            .get(&target)
            .unwrap()
            .support_window_blocks
            .get(),
        1,
        "the Spartan cutover retains its single eligible height"
    );
    assert_eq!(
        enacted
            .view()
            .runtime_change_sets
            .get(&target)
            .unwrap()
            .status,
        ChangeSetStatusV1::Scheduled
    );

    // Break only the certificate row in the rollback cut. Reinstating its original bytes
    // in the current cut must not authorize rollback into the intervening corrupted state.
    let path: iroha_model_base::state_path::StatePath =
        "runtime/taira_parliament_bootstrap/certificate"
            .parse()
            .unwrap();
    let bytes = enacted
        .view()
        .smart_contract_state
        .get(&path)
        .unwrap()
        .clone();
    let mut cut = enacted.block();
    cut.smart_contract_state.remove(path.clone());
    cut.commit();
    let mut cut = enacted.block();
    cut.smart_contract_state.insert(path, bytes);
    cut.commit();
    let decoded = deserialize::decode_world_component_for_testing(&enacted).unwrap();
    let err = deserialize::validate_parliament_anonymous_tables(
        &decoded,
        &state.chain_id,
        &network(),
        at.height + 2,
        decoded.sccp_committee_generations.allocation_budget(),
    )
    .unwrap_err();
    assert!(
        err.to_string()
            .contains("predecessor anonymous Parliament tables"),
        "{err}"
    );
    assert!(
        err.to_string()
            .contains("activated network-bootstrap certificate"),
        "{err}"
    );
}

/// Check the actual selected handlers and tables independently of the change-set status.
fn assert_selection(world: &impl WorldReadOnly, expected: Option<&str>) {
    use crate::{
        runtime::{
            catalog::{ivm_c10, parliament_runtime_enactment},
            migration, multisig_registration, release_catalog,
        },
        smartcontracts::ivm::profile::{ResolvedIvmProfile, activates, is_selected},
    };

    let catalog = release_catalog().unwrap();
    let selection = world.runtime_selection();
    parliament_runtime_enactment::require_production_support(selection).unwrap();
    for (addition, selected) in [
        (additions::IVM_C10, ivm_c10::selected(selection)),
        (
            additions::RUNTIME_LIFECYCLE,
            migration::lifecycle_installed(selection),
        ),
        (
            additions::MULTISIG_REGISTRATION,
            multisig_registration::selected(selection),
        ),
        (
            additions::ACCOUNT_SIGNING_KEYS,
            selection.active.iter().any(|id| {
                catalog.native_module(id) == Some(additions::ACCOUNT_SIGNING_KEYS.module)
            }),
        ),
    ] {
        assert_eq!(
            selected,
            expected == Some(addition.module),
            "{}",
            addition.module
        );
        for wire in addition.instructions.iter().chain(addition.rebinds) {
            let owner = selection
                .bindings
                .iter()
                .find(|binding| binding.wire_id == *wire)
                .and_then(|binding| catalog.native_module(&binding.implementation));
            assert_eq!(owner == Some(addition.module), selected, "{wire}");
        }
        for storage in addition.storage {
            let field = storage.field();
            assert_eq!(
                selection
                    .installed_storage
                    .contains(&catalog.world_storage[field]),
                selected,
                "{field}"
            );
        }
    }
    // C10 opens a service on the existing ABI V1 host. Both the three-statement
    // lapse and four-statement activation must preserve its published definition.
    // The service, instruction bindings and storage are checked independently above.
    let host = ResolvedIvmProfile::of_id(ivm::IvmProfileId::C10_ABI_V1);
    assert_eq!(host, ResolvedIvmProfile::interface_default());
    assert!(selection.active.contains(&host.definition_id()));
    assert!(activates(world, &host.definition_id(), host));
    assert!(is_selected(world, host));
}

fn check_governed_activation(module: &str) {
    use crate::runtime::{attestation, change_set};
    use iroha_data_model::isi::runtime_upgrade::AttestRuntimeSupportV1;

    let (original, at, attempt, change) = scheduled_addition(module, 1);
    let target = change.id().unwrap();
    let height = change.effective_height;
    let support_height = height.checked_sub(1).expect("height before activation");
    assert!(support_height > at.height);
    // Two independent restores of the very same G3 approval. A consensus quorum cannot
    // substitute for the missing fourth release statement.
    for count in [3, 4] {
        let branch = state(roundtrip(&original, at.height));
        // The signed genesis fixture's ready slots cover both the support block
        // and the following activation boundary. Neither reads commit topology.
        let validators =
            change_set::test_support::install_support_committee(&branch, support_height);
        let (statements, activation_ms) = {
            let world = branch.world.view();
            let committee = attestation::support_committee(&world, support_height).unwrap();
            assert_eq!(committee.len(), 4);
            assert_eq!(
                attestation::support_committee(&world, height).unwrap(),
                committee
            );
            let record = world.runtime_change_sets.get(&target).unwrap();
            assert_eq!(record.change_set, change);
            assert_eq!(record.status, ChangeSetStatusV1::Scheduled);
            assert_eq!(record.approved_height, at.height);
            assert_eq!(record.support_window_end(), Some(height + 1));
            assert!(record.attestations.is_empty());
            assert_eq!(
                world.runtime_selection.get().id().unwrap(),
                change.predecessor
            );
            assert_selection(&world, None);
            let activation_ms = (record.proposed_ms + record.notice.ms)
                .max(record.approved_ms + record.notice.approval_cushion_ms)
                .max(at.timestamp_ms + 2);
            assert!(record.notice_elapsed(activation_ms));
            let statements: Vec<_> = validators[..count]
                .iter()
                .map(|key| {
                    attestation::sign_support(
                        &world, &committee, at.height, target, key, [0x51; 32],
                    )
                    .expect("the release resolves the approved successor from restored World")
                })
                .collect();
            (statements, activation_ms)
        };
        let mut block = branch.block(header(support_height, at.timestamp_ms + 1));
        let mut tx = block.transaction();
        for attestation in statements {
            AttestRuntimeSupportV1 { attestation }
                .execute(&iroha_test_samples::ALICE_ID, &mut tx)
                .unwrap();
        }
        tx.apply();
        block.commit_world_overlay_for_testing().unwrap();
        let boundary = branch.try_block(header(height, activation_ms)).unwrap();
        assert!(SelectedResultOwner::of(&boundary).unwrap().is_some());
        boundary.commit_world_overlay_for_testing().unwrap();
        let restored = roundtrip(&branch, height);
        let world = restored.view();
        let receipt = world
            .parliament_anonymous_runtime_enactments
            .get(&attempt)
            .unwrap();
        assert_eq!(receipt.status, GovernanceAttemptStatusV1::Enacted);
        assert_eq!(receipt.anchor, at);
        let record = world.runtime_change_sets.get(&target).unwrap();
        assert_eq!(record.attestations.len(), count);
        let (status, expected) = if count == 4 {
            (ChangeSetStatusV1::Activated(height), change.successor)
        } else {
            (ChangeSetStatusV1::Lapsed(height), change.predecessor)
        };
        assert_eq!(record.status, status);
        assert_eq!(world.runtime_selection.get().id().unwrap(), expected);
        assert_selection(&world, (count == 4).then_some(module));
        eprintln!(
            "N14_G3 root=universal fixture=bootstrap module={module} change={target} statements={count}/4 status={status:?} predecessor={} selection={expected}",
            change.predecessor
        );
    }
}

#[test]
fn universal_g3_multisig_schedule_needs_all_four_validators_after_restore() {
    on_snapshot_stack(|| check_governed_activation(additions::MULTISIG_REGISTRATION.module));
}

#[test]
fn universal_g3_signing_keys_need_all_four_validators_after_restore() {
    on_snapshot_stack(|| check_governed_activation(additions::ACCOUNT_SIGNING_KEYS.module));
}

#[test]
fn universal_g3_c10_schedule_needs_all_four_validators_after_restore() {
    on_snapshot_stack(|| check_governed_activation(additions::IVM_C10.module));
}

#[test]
fn universal_g3_c10_restores_waiting_support_then_activates_or_lapses_at_deadline() {
    on_snapshot_stack(|| {
        use crate::runtime::{attestation, change_set::test_support};
        use iroha_data_model::{
            isi::runtime_upgrade::AttestRuntimeSupportV1, runtime::lifecycle::missing_supporters,
        };

        let module = additions::IVM_C10.module;
        let (scheduled, at, attempt, change) = scheduled_addition(module, 3);
        let target = change.id().unwrap();
        let first = change.effective_height;
        let last = first + 2;
        let validators = test_support::install_support_committee(&scheduled, first);
        let (committee, start_ms, statements) = {
            let world = scheduled.world.view();
            let row = world.runtime_change_sets.get(&target).unwrap();
            assert_eq!(row.support_window_end(), Some(last + 1));
            assert!(row.notice.ms > 0, "the original proposal notice is frozen");
            let start_ms = (row.proposed_ms + row.notice.ms)
                .max(row.approved_ms + row.notice.approval_cushion_ms)
                .max(at.timestamp_ms + 1);
            let committee = attestation::support_committee(&world, first).unwrap();
            let statements: Vec<_> = validators[..3]
                .iter()
                .map(|key| {
                    attestation::sign_support(
                        &world, &committee, at.height, target, key, [0x51; 32],
                    )
                    .unwrap()
                })
                .collect();
            (committee, start_ms, statements)
        };
        let mut carrier = scheduled.try_block(header(first, start_ms)).unwrap();
        let mut tx = carrier.transaction();
        for attestation in &statements {
            AttestRuntimeSupportV1 {
                attestation: attestation.clone(),
            }
            .execute(&iroha_test_samples::ALICE_ID, &mut tx)
            .unwrap();
        }
        // A new one-height policy cannot narrow the scheduled change's window.
        test_support::commit_policy(&mut tx, &test_support::short_policy(1));
        tx.apply();
        carrier.commit_world_overlay_for_testing().unwrap();

        for finish in [false, true] {
            // Recover the original schedule and statements without reinstalling the committee.
            let branch = state(roundtrip(&scheduled, first));
            let fourth = {
                let world = branch.world.view();
                let row = world.runtime_change_sets.get(&target).unwrap();
                assert_eq!(row.status, ChangeSetStatusV1::Scheduled);
                assert_eq!(row.support_window_end(), Some(last + 1));
                assert_eq!(row.attestations, statements);
                assert_eq!(
                    attestation::support_committee(&world, first + 1).unwrap(),
                    committee
                );
                assert_eq!(
                    attestation::support_committee(&world, last).unwrap(),
                    committee
                );
                assert_eq!(
                    missing_supporters(&committee, &row.attestations, target, last),
                    [validators[3].public_key().clone()]
                );
                assert_selection(&world, None);
                finish.then(|| {
                    attestation::sign_support(
                        &world,
                        &committee,
                        first,
                        target,
                        &validators[3],
                        [0x51; 32],
                    )
                    .unwrap()
                })
            };
            let mut carrier = branch.try_block(header(first + 1, start_ms + 1)).unwrap();
            if let Some(attestation) = fourth {
                let mut tx = carrier.transaction();
                AttestRuntimeSupportV1 { attestation }
                    .execute(&iroha_test_samples::ALICE_ID, &mut tx)
                    .unwrap();
                tx.apply();
            }
            // Transactions cannot activate their own block.
            assert_eq!(
                carrier.world.runtime_selection.get().id().unwrap(),
                change.predecessor
            );
            assert_eq!(
                carrier
                    .world
                    .runtime_change_sets
                    .get(&target)
                    .unwrap()
                    .status,
                ChangeSetStatusV1::Scheduled
            );
            carrier.commit_world_overlay_for_testing().unwrap();
            let boundary = branch.try_block(header(last, start_ms + 2)).unwrap();
            boundary.commit_world_overlay_for_testing().unwrap();
            let restored = roundtrip(&branch, last);
            let world = restored.view();
            let row = world.runtime_change_sets.get(&target).unwrap();
            let (status, expected) = if finish {
                (ChangeSetStatusV1::Activated(last), change.successor)
            } else {
                (ChangeSetStatusV1::Lapsed(last), change.predecessor)
            };
            assert_eq!(row.status, status);
            assert_eq!(world.runtime_selection.get().id().unwrap(), expected);
            assert_selection(&world, finish.then_some(module));
            let receipt = world
                .parliament_anonymous_runtime_enactments
                .get(&attempt)
                .unwrap();
            assert_eq!(receipt.anchor, at);
            assert_eq!(receipt.status, GovernanceAttemptStatusV1::Enacted);
            eprintln!(
                "N14_G3 root=universal fixture=waiting module={module} change={target} statements={}/4 status={status:?} predecessor={} selection={expected}",
                row.attestations.len(),
                change.predecessor
            );
        }
    });
}

#[test]
fn universal_g3_lifecycle_schedule_needs_all_four_validators_after_restore() {
    on_snapshot_stack(|| check_governed_activation(additions::RUNTIME_LIFECYCLE.module));
}
