//! Snapshot restore of a bootstrap ballot during casting and after its G3 scheduling receipt.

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
    runtime::lifecycle::{ChangeSetStatusV1, RuntimeUpgradeActionV1},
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

#[test]
fn bootstrap_voting_and_enacted_snapshots_authenticate_both_cuts() {
    // The fixture holds the before/after Worlds and decodes both snapshot cuts by value.
    let worker = std::thread::Builder::new()
        .name("parliament-bootstrap-restore".into())
        .stack_size(16 * 1024 * 1024)
        .spawn(check_bootstrap_snapshots)
        .expect("spawn the full World snapshot fixture");
    if let Err(panic) = worker.join() {
        std::panic::resume_unwind(panic);
    }
}

fn check_bootstrap_snapshots() {
    let state = state(world(false, None));
    let mut block = state.block(header(5, 1_000_000));
    let mut tx = block.transaction();
    let change = crate::runtime::draft_addition(
        &*tx.world,
        network(),
        crate::runtime::catalog::additions::KAGEMUSHA_SPARTAN.module,
        900_010,
        [0x59; 32],
    )
    .expect("node draft after Parliament activation");
    let target = change.id().unwrap();
    let mut parameters = lifecycle_parameters();
    for sizing in &mut parameters.body_sizes {
        if sizing.body == JURY {
            sizing.target_seats = 3;
            sizing.alternate_cap = 0;
        }
    }
    let mut driver = create_bootstrap_driver(
        &mut tx,
        RuntimeUpgradeActionV1::Schedule(change),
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
