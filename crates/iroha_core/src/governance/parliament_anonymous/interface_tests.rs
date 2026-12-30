//! The anonymous family's attempt-creation and transition interfaces executed against World
//! (design §8.1, §9 and §12.3): what Core derives at creation, the admission cap, the retry
//! rule, and the account-signed facts and intents with their authorities.

use std::num::NonZeroU64;

use iroha_data_model::{
    account::AccountId,
    block::BlockHeader,
    governance::{
        anonymous_ballot::{
            AnonymousParliamentTransitionV1 as Transition, CreateAnonymousParliamentAttemptV1,
            ParliamentBallotParametersV1, ParliamentCandidateTestingPolicyV1,
            SubmitAnonymousParliamentTransitionV1, digests::proposal_digest_v1,
        },
        types::{
            AbiVersion, ContractAbiHash, ContractCodeHash, DeployContractProposal,
            GovernanceExpectedHeadAbsentV1, GovernanceExpectedHeadV1, ProposalKind, RiskTierV1,
        },
    },
    isi::governance::{
        ParliamentEscalateRiskV1, ParliamentInvitationDecisionV1,
        ParliamentRecordInvitationResponseV1,
    },
    parameter::Parameter,
    permission::Permission,
};
use iroha_executor_data_model::permission::governance::CanManageParliament;
use iroha_model_base::chain::ChainId;
use iroha_primitives::numeric::Quantity;
use iroha_test_samples::ALICE_ID;
use mv::storage::StorageReadOnly;

use super::{
    AnonymousLifecycleItemV1,
    test_driver::{Driver, candidate, network},
};
use crate::{
    runtime::catalog::additions::PARLIAMENT_ANONYMOUS,
    smartcontracts::Execute,
    state::{CitizenshipRecord, State, StateTransaction, World},
};

/// Height and time of the block every creation test executes in.
const HEIGHT: u64 = 5;
const NOW_MS: u64 = 1_700_000;

/// A World on which the anonymous family is active, optionally with the candidate-testing
/// selection and a committed admission cap.
pub(super) fn world(candidate_selected: bool, limit: Option<u16>) -> World {
    let world = World::new();
    crate::runtime::activate_additions_for_testing(&world, PARLIAMENT_ANONYMOUS.module)
        .expect("activate the anonymous family");
    let mut block = world.block();
    if candidate_selected {
        block
            .set_parameter_for_testing(Parameter::Custom(
                ParliamentCandidateTestingPolicyV1::CANDIDATE_V1
                    .to_custom_parameter()
                    .expect("candidate policy"),
            ))
            .expect("select candidate testing");
    }
    if let Some(limit) = limit {
        let ballot = ParliamentBallotParametersV1 {
            max_nonterminal_attempts: limit,
            ..ParliamentBallotParametersV1::default()
        };
        block
            .set_parameter_for_testing(Parameter::Custom(
                ballot.to_custom_parameter().expect("ballot parameters"),
            ))
            .expect("commit the ballot parameters");
    }
    block.commit();
    world
}

pub(super) fn state(world: World) -> State {
    State::new_with_chain_and_network_id_for_testing(
        world,
        crate::kura::Kura::blank_kura_for_testing(),
        crate::query::store::LiveQueryStore::start_test(),
        ChainId::from("parliament-anonymous-interface-tests"),
        network(),
    )
}

fn header(height: u64, timestamp_ms: u64) -> BlockHeader {
    BlockHeader::new(
        NonZeroU64::new(height).expect("nonzero height"),
        None,
        None,
        timestamp_ms,
        0,
    )
}

/// A contract-deployment proposal, distinct for every `byte`.
fn proposal(byte: u8) -> ProposalKind {
    ProposalKind::DeployContract(DeployContractProposal {
        proposal_operator: ALICE_ID.clone(),
        contract_address: "irohac1qyqqqqqqqqqqqq95fes93ygegsv5enq9mqsz6x4lv4vp9gg4yxgjw"
            .parse()
            .expect("contract address"),
        code_hash: ContractCodeHash::new([byte; 32]),
        abi_hash: ContractAbiHash::new([0x41; 32]),
        abi_version: AbiVersion::new(1),
        manifest_provenance: None,
    })
}

fn create(byte: u8, attempt_sequence: u32) -> CreateAnonymousParliamentAttemptV1 {
    CreateAnonymousParliamentAttemptV1 {
        proposal: proposal(byte),
        attempt_sequence,
    }
}

/// Execute `instruction` as `authority`, returning the refusal's text.
fn run<I: Execute>(
    tx: &mut StateTransaction<'_, '_>,
    authority: &AccountId,
    instruction: I,
) -> Result<(), String> {
    instruction
        .execute(authority, tx)
        .map_err(|error| format!("{error:?}"))
}

#[test]
fn creation_records_what_core_derives_and_nothing_the_caller_chose() {
    let state = state(world(true, None));
    let mut block = state.block(header(HEIGHT, NOW_MS));
    let mut tx = block.transaction();
    crate::governance::parliament::seed_npos_sortition_cadence_for_tests(&mut tx, 100);
    let instruction = create(0x31, 0);
    run(&mut tx, &ALICE_ID, instruction.clone()).expect("any signer creates an attempt");

    let stored = tx
        .world
        .parliament_anonymous_attempts
        .get(&instruction.governance_attempt_id())
        .expect("the attempt is stored under the family's identifier")
        .clone();
    // The due index lists the new attempt, which has no board yet.
    assert_eq!(
        tx.world
            .parliament_anonymous_due
            .get(&instruction.governance_attempt_id()),
        Some(&Vec::new())
    );
    assert_eq!(stored.purpose(), &candidate());
    // The attempt stores the admitted proposal itself.
    assert_eq!(stored.proposal(), &instruction.proposal);
    assert_eq!(
        stored.attempt(),
        &instruction.canonical_attempt(RiskTierV1::Standard)
    );
    assert_eq!(
        stored.proposal_digest(),
        &proposal_digest_v1(&instruction.proposal).expect("digest")
    );
    assert_eq!(
        stored.effect_preimage_hash(),
        instruction.proposal.effect_preimage_hash_v1()
    );
    // The head Core read governs the proposal's subject: a contract nothing deployed yet.
    assert_eq!(
        stored.expected_head(),
        GovernanceExpectedHeadV1::Absent(GovernanceExpectedHeadAbsentV1 {
            subject_id: instruction
                .proposal
                .governed_subject_id_v1()
                .expect("a contract subject"),
        })
    );
    assert_eq!(stored.randomness_redraws_before_attempt(), 0);
    // The binding pipeline ends in the conditional Confirmation Jury.
    let bodies: Vec<_> = stored
        .policy()
        .required_bodies
        .iter()
        .map(|required| required.body)
        .collect();
    assert_eq!(
        bodies.last(),
        Some(&iroha_data_model::governance::types::ParliamentBody::ConfirmationJury)
    );
    assert!(bodies.contains(&iroha_data_model::governance::types::ParliamentBody::PolicyJury));
    assert!(stored.policy().binding.is_some());
    assert_eq!(stored.qualification().created_at_ms(), NOW_MS);
    // `StartQualification` is due at the creating block's time.
    let items = stored.lifecycle_items().expect("items");
    assert_eq!(items[0].item, AnonymousLifecycleItemV1::StartQualification);
    assert_eq!(items[0].due_ms, NOW_MS);
    stored
        .validate(&network())
        .expect("the stored attempt restores");
}

#[test]
fn sccp_candidate_cannot_admit_a_binding_attempt_or_take_a_casting_slot() {
    use crate::smartcontracts::isi::sccp::test_support::sample_proposal;
    use iroha_data_model::governance::types::SccpRouteGovernanceProposal;

    let state = state(world(true, Some(1)));
    let mut block = state.block(header(HEIGHT, NOW_MS));
    let mut tx = block.transaction();
    crate::governance::parliament::seed_npos_sortition_cadence_for_tests(&mut tx, 100);
    let proposal = ProposalKind::SccpRouteGovernance(SccpRouteGovernanceProposal {
        proposal: Box::new(sample_proposal(network())),
    });
    for attempt_sequence in [0, 1] {
        let instruction = CreateAnonymousParliamentAttemptV1 {
            proposal: proposal.clone(),
            attempt_sequence,
        };
        let error = run(&mut tx, &ALICE_ID, instruction).expect_err("candidate is unqualified");
        assert!(error.contains("ParliamentBallotUnavailable"), "{error}");
        assert_eq!(tx.world.parliament_anonymous_attempts.iter().count(), 0);
        assert_eq!(tx.world.parliament_anonymous_due.iter().count(), 0);
    }
    run(&mut tx, &ALICE_ID, create(0x31, 0)).expect("the candidate's one slot remains available");
}

#[test]
fn creation_without_a_candidate_selection_or_with_a_bad_retry_stores_nothing() {
    // An unqualified release on a network whose genesis selected no candidate testing.
    let state = state(world(false, None));
    let mut block = state.block(header(HEIGHT, NOW_MS));
    let mut tx = block.transaction();
    crate::governance::parliament::seed_npos_sortition_cadence_for_tests(&mut tx, 100);
    let error = run(&mut tx, &ALICE_ID, create(0x31, 0)).expect_err("no purpose");
    assert!(
        error.contains("no anonymous Parliament attempt may be created"),
        "{error}"
    );
    assert_eq!(tx.world.parliament_anonymous_attempts.iter().count(), 0);
    drop(tx);
    drop(block);

    let state = self::state(world(true, None));
    let mut block = state.block(header(HEIGHT, NOW_MS));
    let mut tx = block.transaction();
    crate::governance::parliament::seed_npos_sortition_cadence_for_tests(&mut tx, 100);
    // A retry needs its exact predecessor.
    let error = run(&mut tx, &ALICE_ID, create(0x31, 1)).expect_err("no predecessor");
    assert!(error.contains("requires its exact predecessor"), "{error}");
    run(&mut tx, &ALICE_ID, create(0x31, 0)).expect("first attempt");
    // The same attempt again.
    let error = run(&mut tx, &ALICE_ID, create(0x31, 0)).expect_err("duplicate");
    assert!(error.contains("already exists"), "{error}");
    // A retry while its predecessor is still active.
    let error = run(&mut tx, &ALICE_ID, create(0x31, 1)).expect_err("active predecessor");
    assert!(
        error.contains("terminal non-enacted predecessor"),
        "{error}"
    );
    assert_eq!(tx.world.parliament_anonymous_attempts.iter().count(), 1);
}

#[test]
fn a_candidate_contract_retry_keeps_its_frozen_purpose_after_bootstrap() {
    use super::{AnonymousBallotDecisionV1, test_driver::proposal};
    use iroha_data_model::{
        block::consensus::SumeragiRootScope, governance::types::ParliamentBody,
        runtime::lifecycle::ChangeSetStatusV1,
    };
    let mut driver = Driver::at_policy_reflection(RiskTierV1::Standard);
    assert!(matches!(
        driver
            .close_ballot(ParliamentBody::PolicyJury, (5, 20, 0))
            .unwrap(),
        AnonymousBallotDecisionV1::Rejected(_)
    ));
    let state = state(world(true, None));
    let height = driver.height + 1;
    let mut block = state.block(header(height, driver.now_ms + 1));
    let mut tx = block.transaction();
    crate::governance::parliament::seed_npos_sortition_cadence_for_tests(&mut tx, height + 2);
    tx.world
        .set_parameter_for_testing(crate::sumeragi::lanes::routing::test_support::metadata(
            SumeragiRootScope::Global,
        ))
        .unwrap();
    crate::state::parliament_anonymous_tables::store_attempt(
        &mut tx.world,
        driver.id(),
        driver.state,
    );
    crate::runtime::taira_parliament_bootstrap::retain_for_test(
        &mut tx,
        ALICE_ID.clone(),
        ChangeSetStatusV1::Activated(2),
    );
    let retry = CreateAnonymousParliamentAttemptV1 {
        proposal: proposal(),
        attempt_sequence: 1,
    };
    let id = retry.governance_attempt_id();
    run(&mut tx, &ALICE_ID, retry)
        .expect("retry inherits candidate authority for its original proposal");
    assert_eq!(
        tx.world
            .parliament_anonymous_attempts
            .get(&id)
            .unwrap()
            .purpose(),
        &candidate()
    );
}

#[test]
fn retries_can_only_tighten_the_frozen_proposal_redraw_ceiling() {
    use super::{
        AnonymousParliamentErrorV1,
        test_driver::{attempt, lifecycle_parameters, policy_with, proposal},
    };

    for (initial, current) in [(0, 16), (16, 0), (1, 16), (16, 1), (1, 1)] {
        // With fewer than three citizens and no sortition retries, the initial
        // generation ends the attempt without spending any proposal redraws.
        let mut parameters = lifecycle_parameters();
        parameters.sortition.max_sortition_retries = 0;
        parameters.sortition.max_randomness_redraws = initial;
        let mut first = Driver::with(
            candidate(),
            attempt(0, RiskTierV1::Standard),
            policy_with(&parameters),
            0,
            2,
        );
        first.qualify();
        first.register_initial();
        first.step();
        first.assert_restores();
        assert!(first.state.is_terminal());
        assert_eq!(first.state.randomness_redraws_used(), Ok(0));

        let state = state(world(true, None));
        let height = first.height + 1;
        let mut block = state.block(header(height, first.now_ms + 1));
        let mut tx = block.transaction();
        crate::governance::parliament::seed_npos_sortition_cadence_for_tests(&mut tx, height + 2);
        parameters.sortition.max_randomness_redraws = current;
        tx.world
            .set_parameter_for_testing(Parameter::Custom(parameters.to_custom_parameter().unwrap()))
            .unwrap();
        crate::state::parliament_anonymous_tables::store_attempt(
            &mut tx.world,
            first.id(),
            first.state.clone(),
        );
        let retry = CreateAnonymousParliamentAttemptV1 {
            proposal: proposal(),
            attempt_sequence: 1,
        };
        let id = retry.governance_attempt_id();
        let result = run(&mut tx, &ALICE_ID, retry);
        let stored = tx.world.parliament_anonymous_attempts.get(&id);
        let ceiling = initial.min(current);
        if ceiling == 0 {
            let error = result.expect_err("no redraw available for a successor");
            assert!(error.contains("lineage"), "{error}");
            assert!(stored.is_none());
            assert!(tx.world.parliament_anonymous_due.get(&id).is_none());
            continue;
        }
        result.expect("a redraw is available");
        let next = stored.expect("successor");
        assert_eq!(
            next.policy().sortition_policy.max_randomness_redraws,
            ceiling
        );
        next.validate_restored_retry_v1(|_| Some(&first.state))
            .unwrap();
        if initial < current {
            let mut raised = next.clone();
            raised.policy.sortition_policy.max_randomness_redraws = current;
            raised.validate(&network()).expect("valid in isolation");
            assert_eq!(
                raised.validate_restored_retry_v1(|_| Some(&first.state)),
                Err(AnonymousParliamentErrorV1::RedrawLineage)
            );
        }
    }
}

#[test]
fn the_admission_cap_refuses_an_attempt_beyond_k_nonterminal_ones() {
    let state = state(world(true, Some(2)));
    let mut block = state.block(header(HEIGHT, NOW_MS));
    let mut tx = block.transaction();
    crate::governance::parliament::seed_npos_sortition_cadence_for_tests(&mut tx, 100);
    run(&mut tx, &ALICE_ID, create(0x31, 0)).expect("first of two");
    run(&mut tx, &ALICE_ID, create(0x32, 0)).expect("second of two");
    let error = run(&mut tx, &ALICE_ID, create(0x33, 0)).expect_err("beyond the cap");
    assert!(error.contains("admission cap of 2"), "{error}");
    assert_eq!(tx.world.parliament_anonymous_attempts.iter().count(), 2);
    assert_eq!(
        crate::state::parliament_anonymous_tables::nonterminal_attempts(
            &tx.world.parliament_anonymous_due
        ),
        2
    );
}

#[test]
fn ballot_policy_updates_protect_every_live_attempt_and_its_frozen_window() {
    use iroha_data_model::isi::SetParameter;

    let state = state(world(true, None));
    let mut block = state.block(header(HEIGHT, NOW_MS));
    let mut tx = block.transaction();
    crate::governance::parliament::seed_npos_sortition_cadence_for_tests(&mut tx, 100);
    let update = |ballot: ParliamentBallotParametersV1| {
        SetParameter(Parameter::Custom(
            ballot.to_custom_parameter().expect("ballot policy"),
        ))
    };
    // Exactly 500 opportunities at two verifications per block.
    let tight = ParliamentBallotParametersV1 {
        max_nonterminal_attempts: 1,
        casting_window_ms: 501_000,
        ..ParliamentBallotParametersV1::default()
    };
    run(&mut tx, &ALICE_ID, update(tight)).expect("exact capacity");
    run(&mut tx, &ALICE_ID, create(0x31, 0)).expect("one reserved attempt");

    let long = ParliamentBallotParametersV1 {
        max_nonterminal_attempts: 2,
        ..ParliamentBallotParametersV1::default()
    };
    let before = tx.world.parameters.get().clone();
    let internal = tx.world.internal_event_buf.len();
    let external = tx.world.external_event_buf.len();
    for (proposed, reason) in [
        (long, "frozen Parliament casting window"),
        (
            ParliamentBallotParametersV1 {
                max_verification_reservations_per_block: 1,
                ..long
            },
            "lose its reserved capacity",
        ),
        (
            ParliamentBallotParametersV1 {
                max_verifier_input_bytes_per_block: long.max_verifier_input_bytes_per_block - 1,
                ..long
            },
            "lose its reserved capacity",
        ),
    ] {
        proposed
            .validate(1_000)
            .expect("valid for new attempts alone");
        let error = run(&mut tx, &ALICE_ID, update(proposed)).expect_err("live reservation");
        assert!(error.contains(reason), "{error}");
        assert_eq!(*tx.world.parameters.get(), before);
        assert_eq!(tx.world.internal_event_buf.len(), internal);
        assert_eq!(tx.world.external_event_buf.len(), external);
    }
    let doubled = ParliamentBallotParametersV1 {
        max_verification_reservations_per_block: 4,
        max_verifier_input_bytes_per_block: 2 * long.max_verifier_input_bytes_per_block,
        ..long
    };
    run(&mut tx, &ALICE_ID, update(doubled)).expect("both windows fit the new cap");
    run(&mut tx, &ALICE_ID, create(0x32, 0)).expect("second reserved attempt");
    let error = run(
        &mut tx,
        &ALICE_ID,
        update(ParliamentBallotParametersV1 {
            max_nonterminal_attempts: 1,
            ..doubled
        }),
    )
    .expect_err("both reservations remain live");
    assert!(
        error.contains("below the number of live attempts"),
        "{error}"
    );
    assert_eq!(
        super::ballot_capacity::validated_parameters(&*tx.world).unwrap(),
        doubled
    );
}

#[test]
fn ballot_capacity_cross_checks_input_slots_and_both_effective_wire_caps() {
    use super::ballot_capacity::validated_successor;
    use crate::state::WorldReadOnly;
    use iroha_data_model::{
        governance::anonymous_ballot::BallotCapacityCommitmentV1,
        isi::SetParameter,
        parameter::{
            BlockParameter, SumeragiParameter, system::BLOCK_PAYLOAD_NON_TRANSACTION_RESERVE_BYTES,
        },
    };

    let state = state(world(true, None));
    let mut block = state.block(header(HEIGHT, NOW_MS));
    let mut tx = block.transaction();
    let slot_limit = |slots| {
        SetParameter(Parameter::Block(BlockParameter::MaxTransactions(
            NonZeroU64::new(slots).unwrap(),
        )))
    };
    let error = run(&mut tx, &ALICE_ID, slot_limit(1)).expect_err("two slots by default");
    assert!(error.contains("effective input cap"), "{error}");
    run(&mut tx, &ALICE_ID, slot_limit(2)).expect("exactly the reserved two slots");
    let policy = ParliamentBallotParametersV1::default();
    let held = BallotCapacityCommitmentV1::from_parameters(&policy, 1_000);
    let exact = u32::try_from(held.reserved_ballot_wire_bytes_per_block).unwrap()
        + BLOCK_PAYLOAD_NON_TRANSACTION_RESERVE_BYTES;
    let parameters = tx.world.parameters();
    validated_successor(&*tx.world, parameters, Some(exact)).expect("h+1 wire boundary");
    assert!(validated_successor(&*tx.world, parameters, Some(exact - 1)).is_err());
    let block_cap = SetParameter(Parameter::Sumeragi(SumeragiParameter::MaxBlockBytes(
        (exact - 1).try_into().unwrap(),
    )));
    let error = run(&mut tx, &ALICE_ID, block_cap).expect_err("h+2 must also cover ballots");
    assert!(error.contains("effective wire cap"), "{error}");
}

#[test]
fn ballot_policy_publication_rejects_invalid_values_and_defers_local_codec_refusal() {
    use iroha_data_model::{isi::SetParameter, parameter::CustomParameter};
    use iroha_primitives::json::Json;

    let state = state(world(true, None));
    let mut block = state.block(header(HEIGHT, NOW_MS));
    let mut tx = block.transaction();
    let before = tx.world.parameters.get().clone();
    let internal = tx.world.internal_event_buf.len();
    let external = tx.world.external_event_buf.len();
    for payload in [
        Json::from_str_norito("{}").unwrap(),
        Json::try_new("x".repeat(512)).unwrap(),
        Json::try_new(ParliamentBallotParametersV1 {
            casting_window_ms: 500_999,
            max_nonterminal_attempts: 1,
            ..ParliamentBallotParametersV1::default()
        })
        .unwrap(),
    ] {
        let invalid = CustomParameter::new(
            ParliamentBallotParametersV1::parameter_id().clone(),
            payload,
        );
        let error = run(&mut tx, &ALICE_ID, SetParameter(Parameter::Custom(invalid)))
            .expect_err("malformed or insufficient policy");
        assert!(error.contains("InvalidParameter"), "{error}");
        assert!(!tx.is_execution_deferred());
    }
    let custom = ParliamentBallotParametersV1::default()
        .to_custom_parameter()
        .unwrap();
    let valid = SetParameter(Parameter::Custom(custom));
    let limits = norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX);
    norito::with_decode_limits_scope(limits, || run(&mut tx, &ALICE_ID, valid.clone()))
        .expect_err("local decode budget");
    assert!(
        tx.borrow_execution_deferral()
            .unwrap()
            .decode_refusal()
            .is_some()
    );
    assert_eq!(*tx.world.parameters.get(), before);
    assert_eq!(tx.world.internal_event_buf.len(), internal);
    assert_eq!(tx.world.external_event_buf.len(), external);
    drop(tx);
    run(&mut block.transaction(), &ALICE_ID, valid).expect("valid unchanged policy on retry");
}

/// A World holding `driver`'s attempt, with every driver citizen bonded at the policy's
/// minimum and one more citizen bonded below it.
fn world_with(driver: &Driver) -> (World, AccountId) {
    let world = world(true, None);
    let minimum = driver
        .state
        .policy()
        .sortition_policy
        .minimum_citizenship_bond
        .clone();
    let count = u32::try_from(driver.citizens.len()).expect("few citizens") + 1;
    let below = super::test_driver::citizens(count)
        .into_iter()
        .find(|account| !driver.citizens.contains(account))
        .expect("one more citizen");
    let mut block = world.block();
    block
        .parliament_anonymous_attempts
        .insert(driver.id(), driver.state.clone());
    crate::state::parliament_anonymous_tables::seed_due_index(&mut block);
    for citizen in &driver.citizens {
        block.citizens.insert(
            citizen.clone(),
            CitizenshipRecord::new(citizen.clone(), minimum.clone(), 1),
        );
    }
    let short = minimum
        .clone()
        .try_sub(&Quantity::from(1_u64))
        .expect("a positive minimum bond");
    block.citizens.insert(
        below.clone(),
        CitizenshipRecord::new(below.clone(), short, 1),
    );
    block.commit();
    (world, below)
}

fn submit(driver: &Driver, transition: Transition) -> SubmitAnonymousParliamentTransitionV1 {
    SubmitAnonymousParliamentTransitionV1 {
        governance_attempt_id: driver.id(),
        transition,
    }
}

#[test]
fn anonymous_bond_guard_observes_the_transaction_and_rolls_back_with_the_request() {
    use crate::state::parliament_anonymous_tables::retains_citizenship_bond;
    use iroha_data_model::isi::governance::UnregisterCitizen;

    let mut driver = Driver::new(RiskTierV1::Standard, 40);
    driver.qualify();
    let (world, below) = world_with(&driver);
    let state = state(world);
    let mut block = state.block(header(driver.height + 1, driver.now_ms + 1));
    let owner = &driver.citizens[0];
    {
        let mut tx = block.transaction();
        assert!(!retains_citizenship_bond(&tx.world, owner));
        run(
            &mut tx,
            &below,
            submit(&driver, Transition::RegisterInitialSortition),
        )
        .expect("freeze the entire eligible snapshot");
        assert!(retains_citizenship_bond(&tx.world, owner));
        assert!(!retains_citizenship_bond(&tx.world, &below));
        let original = tx.world.citizens.get(owner).unwrap().clone();
        let error = run(
            &mut tx,
            owner,
            UnregisterCitizen {
                owner: owner.clone(),
            },
        )
        .expect_err("pending sortition retains the bond");
        assert!(
            error.contains("retained by an active or certified Parliament attempt"),
            "{error}"
        );
        assert_eq!(tx.world.citizens.get(owner), Some(&original));
    }
    let mut tx = block.transaction();
    assert!(
        !retains_citizenship_bond(&tx.world, owner),
        "the dropped request holds no bond"
    );
    tx.world.parliament_anonymous_attempts.remove(driver.id());
    assert!(
        retains_citizenship_bond(&tx.world, owner),
        "a dangling live row cannot release a bond"
    );
}

#[test]
fn transitions_record_facts_and_intents_under_their_authorities() {
    let mut driver = Driver::new(RiskTierV1::Standard, 40);
    driver.qualify();
    let (world, below) = world_with(&driver);
    let state = state(world);
    let height = driver.height + 1;
    let now_ms = driver.now_ms + 1;
    let mut block = state.block(header(height, now_ms));
    let mut tx = block.transaction();

    // Risk escalation is a manager's intent, and only before the tier locks.
    let escalate = submit(
        &driver,
        Transition::EscalateRisk(ParliamentEscalateRiskV1 {
            target: RiskTierV1::Constitutional,
        }),
    );
    let error = run(&mut tx, &ALICE_ID, escalate.clone()).expect_err("no permission");
    assert!(error.contains("CanManageParliament"), "{error}");
    tx.world.account_permissions.insert(
        ALICE_ID.clone(),
        std::collections::BTreeSet::from([Permission::from(CanManageParliament)]),
    );
    run(&mut tx, &ALICE_ID, escalate).expect("the manager escalates the tier");
    let stored = |tx: &StateTransaction<'_, '_>| {
        tx.world
            .parliament_anonymous_attempts
            .get(&driver.id())
            .expect("stored attempt")
            .clone()
    };
    assert_eq!(stored(&tx).attempt().risk_tier, RiskTierV1::Constitutional);

    // The initial registration is permissionless and derives its snapshot from committed
    // State: every citizen at or above the frozen bond, never the one below it.
    let mut expected = stored(&tx);
    let mut candidates = driver.citizens.clone();
    candidates.sort_unstable();
    expected
        .register_initial_sortition(driver.id(), &network(), height, now_ms, candidates)
        .expect("the reducer registers");
    run(
        &mut tx,
        &below,
        submit(&driver, Transition::RegisterInitialSortition),
    )
    .expect("any signer registers the initial generation");
    assert_eq!(stored(&tx), expected);
    let error = run(
        &mut tx,
        &ALICE_ID,
        submit(
            &driver,
            Transition::EscalateRisk(ParliamentEscalateRiskV1 {
                target: RiskTierV1::Emergency,
            }),
        ),
    )
    .expect_err("the registration locked the tier");
    assert!(error.contains("refused"), "{error}");

    // After the draw, an invited member answers its own invitation of a public body.
    driver.state = stored(&tx);
    drop(tx);
    drop(block);
    driver.height = height;
    driver.now_ms = now_ms;
    driver.advance_to_slot();
    let body = driver.state.policy().required_bodies[0].body;
    let (generation, election) = driver
        .state
        .active_election(body)
        .expect("the first body's election");
    let election = &driver.state.generations()[generation].elections()[election];
    let election_attempt_id = election.id();
    let member = election.primaries()[0].member.clone();
    let mut block = state.block(header(driver.height + 1, driver.now_ms + 1));
    let mut tx = block.transaction();
    crate::state::parliament_anonymous_tables::store_attempt(
        &mut tx.world,
        driver.id(),
        driver.state.clone(),
    );
    let response = submit(
        &driver,
        Transition::RecordInvitationResponse(ParliamentRecordInvitationResponseV1 {
            election_attempt_id,
            body,
            decision: ParliamentInvitationDecisionV1::Accept,
        }),
    );
    let error = run(&mut tx, &below, response.clone()).expect_err("not this signer's seat");
    assert!(error.contains("refused"), "{error}");
    run(&mut tx, &member, response.clone()).expect("the invited member accepts");
    let error = run(&mut tx, &member, response).expect_err("one response per assignment");
    assert!(error.contains("refused"), "{error}");

    // A binding seat is never accepted by a bare response.
    let jury = iroha_data_model::governance::types::ParliamentBody::PolicyJury;
    let error = run(
        &mut tx,
        &member,
        submit(
            &driver,
            Transition::RecordInvitationResponse(ParliamentRecordInvitationResponseV1 {
                election_attempt_id,
                body: jury,
                decision: ParliamentInvitationDecisionV1::Accept,
            }),
        ),
    )
    .expect_err("a binding seat needs its credential");
    assert!(error.contains("credential"), "{error}");
}

#[test]
fn an_unknown_attempt_and_an_early_close_without_permission_are_refused() {
    let driver = Driver::new(RiskTierV1::Standard, 40);
    let (world, _) = world_with(&driver);
    let state = state(world);
    let mut block = state.block(header(driver.height + 1, driver.now_ms + 1));
    let mut tx = block.transaction();
    let unknown = SubmitAnonymousParliamentTransitionV1 {
        governance_attempt_id: iroha_data_model::governance::types::GovernanceAttemptId::new(
            [0x99; 32],
        ),
        transition: Transition::RegisterInitialSortition,
    };
    let error = run(&mut tx, &ALICE_ID, unknown).expect_err("unknown attempt");
    assert!(
        error.contains("unknown anonymous Parliament attempt"),
        "{error}"
    );
    let error = run(
        &mut tx,
        &ALICE_ID,
        submit(&driver, Transition::CloseQualificationEarly),
    )
    .expect_err("a manager's intent");
    assert!(error.contains("CanManageParliament"), "{error}");
    assert_eq!(
        tx.world
            .parliament_anonymous_attempts
            .get(&driver.id())
            .expect("unchanged attempt"),
        &driver.state
    );
}

#[path = "runtime_interface_tests.rs"]
mod runtime_upgrade;
pub(super) use runtime_upgrade::create_bootstrap_driver;
