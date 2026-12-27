//! Final candidate, signed genesis batch, schedule, and rollback regressions.

use std::num::NonZeroU64;

use iroha_data_model::{
    Level, Registrable as _,
    account::Account,
    isi::{InstructionBox, Log, SetParameter, privacy::SchedulePrivacyConsensusPolicyUpdateV1},
    parameter::{
        ExecutionOutputPolicyV1, Parameter,
        execution_output::ExecutedWireCoherenceError,
        system::{
            BlockParameter, SumeragiConsensusMode, SumeragiParameter, TransactionParameter,
            resource_coherence::{
                MAX_TRANSACTION_SIGNER_BYTES, MAXIMAL_ACTION_TRANSACTION_FRAMING_BYTES,
                ResourceCoherenceError, maximal_action_transaction_bytes,
            },
        },
    },
    privacy::{PrivacyConsensusLimitsV1, PrivacyConsensusPolicyUpdateV1, PrivacyConsensusPolicyV1},
    transaction::Executable,
};
use iroha_executor_data_model::permission::{
    governance::CanEnactGovernance, parameter::CanSetParameters,
};
use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR};

use super::*;
fn validate_final_policy(
    world: &impl WorldReadOnly,
    height: u64,
) -> Result<(), PolicyCoherenceError> {
    super::validate_final_policy(world, height).map_err(completed_policy_rejection)
}
fn validate_restored_policy(
    world: &impl WorldReadOnly,
    height: u64,
) -> Result<(), PolicyCoherenceError> {
    super::validate_restored_policy(world, height).map_err(completed_policy_rejection)
}
fn completed_policy_rejection(
    error: ExecutionAttemptError<PolicyCoherenceError>,
) -> PolicyCoherenceError {
    match error {
        ExecutionAttemptError::Rejected(error) => error,
        ExecutionAttemptError::Deferred(original) => {
            panic!("unexpected local policy refusal: {original}")
        }
    }
}
use crate::{
    state::World,
    sumeragi::{
        schedule::{
            ChainParamsRecord, ConsensusSchedule, RetainedConsensusSchedule, ScheduledConfig,
            ScheduledSlot,
        },
        test_chain::{CertifiedTestChain, TestChainConfig},
    },
};

const MIB: u32 = 1024 * 1024;
// Resource fixtures retain their exact/one-over relationships above the fixed native
// private-payment cleanup floor; low transaction budgets are separately negative controls.

fn lower_limits(action: u32, block: u32) -> PrivacyConsensusLimitsV1 {
    PrivacyConsensusLimitsV1 {
        max_proof_bytes_per_action: action,
        max_action_bytes: action,
        max_privacy_bytes_per_transaction: action,
        max_privacy_bytes_per_block: block,
        ..PrivacyConsensusLimitsV1::taira_default()
    }
}

fn set_caps(world: &World, transaction: u64, block: u32) {
    let mut parameters = crate::state::parameter_cell_block_for_testing(world).unwrap();
    crate::state::set_parameter_cell_for_testing(
        &mut parameters,
        Parameter::Transaction(TransactionParameter::MaxTxBytes(
            NonZeroU64::new(transaction).unwrap(),
        )),
        world.sccp_committee_generations.allocation_budget(),
    )
    .unwrap();
    crate::state::set_parameter_cell_for_testing(
        &mut parameters,
        Parameter::Sumeragi(SumeragiParameter::MaxBlockBytes(
            NonZeroU32::new(block).unwrap(),
        )),
        world.sccp_committee_generations.allocation_budget(),
    )
    .unwrap();
    parameters.commit();
}

fn set_transaction(world: &World, parameter: TransactionParameter) {
    let mut parameters = crate::state::parameter_cell_block_for_testing(world).unwrap();
    crate::state::set_parameter_cell_for_testing(
        &mut parameters,
        Parameter::Transaction(parameter),
        world.sccp_committee_generations.allocation_budget(),
    )
    .unwrap();
    parameters.commit();
}

fn set_signatures(world: &World, signatures: u64) {
    set_transaction(
        world,
        TransactionParameter::MaxSignatures(NonZeroU64::new(signatures).unwrap()),
    );
}

/// Cap the aggregate raw attachment bytes that admission accepts.
fn expansion(bytes: u32) -> TransactionParameter {
    TransactionParameter::MaxDecompressedBytes(NonZeroU64::new(bytes.into()).unwrap())
}

/// The largest privacy action whose required context at the default signature cap fits
/// `transaction` bytes.
fn exact_action(transaction: u32) -> u32 {
    let context = maximal_action_transaction_bytes(
        0,
        iroha_data_model::parameter::Parameters::default()
            .transaction()
            .max_signatures(),
    )
    .unwrap();
    transaction - u32::try_from(context).unwrap()
}

/// The largest signature cap whose maximal privacy action context fits `transaction` bytes.
fn largest_signatures(transaction: u64, limits: &PrivacyConsensusLimitsV1) -> u64 {
    (transaction - u64::from(limits.max_action_bytes) - MAXIMAL_ACTION_TRANSACTION_FRAMING_BYTES)
        / MAX_TRANSACTION_SIGNER_BYTES
}

fn set_privacy(world: &World, policy: PrivacyConsensusPolicyV1) {
    let mut privacy = world.privacy_consensus_policy.block();
    *privacy.get_mut() = policy;
    privacy.commit();
}

fn scheduled_world(caps: [u32; 3]) -> World {
    let world = scheduled_world_without_staking(caps);
    set_staking_policy(&world);
    world
}

fn set_staking_policy(world: &World) {
    let mut parameters = crate::state::parameter_cell_block_for_testing(world).unwrap();
    crate::state::set_parameter_cell_for_testing(
        &mut parameters,
        crate::sumeragi::test_chain::authored_staking_fixture_parameter(),
        world.sccp_committee_generations.allocation_budget(),
    )
    .unwrap();
    parameters.commit();
}

fn scheduled_world_without_staking(caps: [u32; 3]) -> World {
    let signed = crate::sumeragi::epoch::tests::genesis_fixture(
        SumeragiConsensusMode::Permissioned,
        10,
        false,
    );
    let epoch = crate::sumeragi::epoch::authenticated_genesis(&signed)
        .unwrap()
        .into_parts()
        .0;
    let graph = ConsensusSchedule::from_owned_entries(
        caps.into_iter()
            .enumerate()
            .map(|(index, cap)| {
                let mut params = ChainParamsRecord::from_parameters(
                    &iroha_data_model::parameter::system::SumeragiParameters::default(),
                );
                params.max_block_bytes = cap;
                ScheduledSlot::Ready(ScheduledConfig {
                    height: index as u64 + 2,
                    epoch: epoch.clone(),
                    params,
                })
            })
            .collect(),
    )
    .unwrap();
    let world = World::new();
    let budget = iroha_allocation::AllocationBudget::new(1024 * 1024);
    let mut schedule = world.consensus_schedule.block();
    *schedule.get_mut() = RetainedConsensusSchedule::admit(&graph, &budget).unwrap();
    schedule.commit();
    world
}

#[test]
fn staking_successor_requires_the_original_policy_even_without_positions() {
    let world = scheduled_world_without_staking([16 * MIB; 3]);
    validate_restored_policy(&world.view(), 0).unwrap();
    for height in [1, 2] {
        assert_eq!(
            validate_restored_policy(&world.view(), height),
            Err(PolicyCoherenceError::MissingStakingPolicy),
            "a restored positive height must carry its own staking policy"
        );
    }
    assert_eq!(
        validate_final_policy(&world.view(), 1),
        Err(PolicyCoherenceError::MissingStakingPolicy)
    );
    set_staking_policy(&world);
    validate_final_policy(&world.view(), 1).unwrap();
    for height in [1, 2] {
        validate_restored_policy(&world.view(), height).unwrap();
    }
}

#[test]
fn original_successor_slots_control_final_candidates_and_restores() {
    let world = scheduled_world([16 * MIB; 3]);
    validate_final_policy(&world.view(), 2).unwrap();
    validate_restored_policy(&world.view(), 2).unwrap();
    set_caps(&world, u64::from(10 * MIB), 15 * MIB);
    assert_eq!(
        validate_restored_policy(&world.view(), 2),
        Err(PolicyCoherenceError::RestoredBlockCapMismatch {
            height: 4,
            parameter_max_block_bytes: 15 * MIB,
            scheduled_max_block_bytes: 16 * MIB,
        })
    );
    assert!(matches!(
        validate_final_policy(&world.view(), 2),
        Err(PolicyCoherenceError::Effective(
            SuccessorResourceCoherenceError::AtHeight {
                effective_height: 4,
                ..
            }
        ))
    ));
}

fn set_output(world: &World, policy: ExecutionOutputPolicyV1) {
    let mut parameters = crate::state::parameter_cell_block_for_testing(world).unwrap();
    crate::state::set_parameter_cell_for_testing(
        &mut parameters,
        Parameter::Block(BlockParameter::ExecutionOutput(policy)),
        world.sccp_committee_generations.allocation_budget(),
    )
    .unwrap();
    parameters.commit();
}

/// The bootstrap output profile whose executed-wire limit exactly holds a `block` cap.
fn exact_output(block: u32) -> ExecutionOutputPolicyV1 {
    let bootstrap = ExecutionOutputPolicyV1::bootstrap();
    ExecutionOutputPolicyV1 {
        max_executed_wire_bytes: u64::from(block)
            + bootstrap.max_total_output_bytes
            + bootstrap.executed_reserve_bytes(),
        ..bootstrap
    }
}

#[test]
fn successor_block_caps_must_fit_the_executed_wire_limit() {
    let world = scheduled_world([16 * MIB; 3]);
    set_output(&world, exact_output(16 * MIB));
    validate_final_policy(&world.view(), 2).unwrap();
    validate_restored_policy(&world.view(), 2).unwrap();
    let short = ExecutionOutputPolicyV1 {
        max_executed_wire_bytes: exact_output(16 * MIB).max_executed_wire_bytes - 1,
        ..exact_output(16 * MIB)
    };
    set_output(&world, short);
    let refused = PolicyCoherenceError::ExecutedWire {
        height: 3,
        error: ExecutedWireCoherenceError {
            max_block_bytes: 16 * MIB,
            max_total_output_bytes: short.max_total_output_bytes,
            reserve_bytes: short.executed_reserve_bytes(),
            max_executed_wire_bytes: short.max_executed_wire_bytes,
        },
    };
    assert_eq!(validate_final_policy(&world.view(), 2), Err(refused));
    assert_eq!(validate_restored_policy(&world.view(), 2), Err(refused));

    // A governed cap change is checked at the height it applies, not only the next one.
    // Lower privacy limits admit a block cap below the 16 MiB transport limit.
    let world = scheduled_world([16 * MIB, 15 * MIB, 16 * MIB]);
    set_privacy(
        &world,
        PrivacyConsensusPolicyV1 {
            current_limits: lower_limits(6 * MIB, 7 * MIB),
            pending_update: None,
        },
    );
    set_output(&world, exact_output(15 * MIB));
    for refused in [
        validate_final_policy(&world.view(), 2),
        validate_restored_policy(&world.view(), 2),
    ] {
        assert!(
            matches!(
                refused,
                Err(PolicyCoherenceError::ExecutedWire {
                    height: 4,
                    error: ExecutedWireCoherenceError {
                        max_block_bytes,
                        ..
                    },
                }) if max_block_bytes == 16 * MIB
            ),
            "{refused:?}"
        );
    }
    set_output(&world, exact_output(16 * MIB));
    validate_final_policy(&world.view(), 2).unwrap();
    validate_restored_policy(&world.view(), 2).unwrap();
}

#[test]
fn missing_authenticated_successor_never_uses_local_or_default_caps() {
    let world = World::new();
    validate_restored_policy(&world.view(), 0).unwrap();
    assert_eq!(
        validate_final_policy(&world.view(), 2),
        Err(PolicyCoherenceError::MissingScheduledParameters { height: 3 })
    );
    assert_eq!(
        validate_restored_policy(&world.view(), 2),
        Err(PolicyCoherenceError::MissingScheduledParameters { height: 4 })
    );
    assert_eq!(
        validate_final_policy(&world.view(), u64::MAX),
        Err(PolicyCoherenceError::HeightOverflow {
            committed_height: u64::MAX
        })
    );
}

#[test]
fn lower_genesis_caps_require_privacy_tightening_at_height_two() {
    let world = World::new();
    set_staking_policy(&world);
    set_caps(&world, u64::from(7 * MIB), 8 * MIB);
    let mut policy = PrivacyConsensusPolicyV1 {
        current_limits: PrivacyConsensusLimitsV1::taira_default(),
        pending_update: Some(PrivacyConsensusPolicyUpdateV1 {
            scheduled_at_height: 1,
            effective_at_height: 2,
            next_limits: lower_limits(6 * MIB, 7 * MIB),
        }),
    };
    set_privacy(&world, policy);
    validate_final_policy(&world.view(), 1).unwrap();
    policy.pending_update.as_mut().unwrap().effective_at_height = 3;
    set_privacy(&world, policy);
    assert!(matches!(
        validate_final_policy(&world.view(), 1),
        Err(PolicyCoherenceError::Effective(
            SuccessorResourceCoherenceError::AtHeight {
                effective_height: 2,
                ..
            }
        ))
    ));
}

#[test]
fn invocation_rejection_retains_exact_height_and_numeric_diagnostic() {
    let error = PolicyCoherenceError::RestoredBlockCapMismatch {
        height: 9,
        parameter_max_block_bytes: 123,
        scheduled_max_block_bytes: 456,
    };
    let expected = format!("incoherent final resource policy: {error}");
    assert_eq!(
        error.into_transaction_rejection(),
        iroha_data_model::transaction::error::TransactionRejectionReason::Validation(
            iroha_data_model::ValidationFail::NotPermitted(expected),
        )
    );
}

fn genesis_config(effective_at_height: Option<u64>) -> TestChainConfig {
    let mut world = World::with([], [Account::new(ALICE_ID.clone()).build(&ALICE_ID)], []);
    world.account_permissions.insert(
        ALICE_ID.clone(),
        [CanSetParameters.into(), CanEnactGovernance.into()]
            .into_iter()
            .collect(),
    );
    let mut config = TestChainConfig::new(world, 0);
    config.genesis_key = ALICE_KEYPAIR.clone();
    config.genesis_parameters.extend([
        Parameter::Transaction(TransactionParameter::MaxTxBytes(
            NonZeroU64::new(u64::from(7 * MIB)).unwrap(),
        )),
        Parameter::Sumeragi(SumeragiParameter::MaxBlockBytes(
            NonZeroU32::new(8 * MIB).unwrap(),
        )),
    ]);
    if let Some(height) = effective_at_height {
        config.genesis_instructions.push(
            SchedulePrivacyConsensusPolicyUpdateV1::new(height, lower_limits(6 * MIB, 7 * MIB))
                .into(),
        );
    }
    config
}

#[test]
fn split_signed_genesis_transactions_may_be_temporarily_incoherent() {
    let chain = CertifiedTestChain::start(genesis_config(Some(2)))
        .expect("complete signed genesis is coherent");
    let mut parameter_index = None;
    let mut privacy_index = None;
    for (index, transaction) in chain.genesis().external_transactions().enumerate() {
        if let Executable::Instructions(instructions) = transaction.instructions() {
            for instruction in instructions {
                if instruction.as_any().downcast_ref::<SetParameter>().is_some_and(|set| matches!(set.inner(), Parameter::Transaction(TransactionParameter::MaxTxBytes(value)) if value.get() == u64::from(7 * MIB))) {
                    parameter_index = Some(index);
                }
                if instruction
                    .as_any()
                    .is::<SchedulePrivacyConsensusPolicyUpdateV1>()
                {
                    privacy_index = Some(index);
                }
            }
        }
    }
    assert!(
        parameter_index.unwrap() < privacy_index.unwrap(),
        "the temporary inconsistency spans distinct authenticated transactions"
    );
    validate_restored_policy(chain.state().view().world(), 1).unwrap();
}

#[test]
fn executed_genesis_rejects_final_incoherence_and_an_uncovered_intervening_height() {
    for activation in [None, Some(3)] {
        let error = CertifiedTestChain::start(genesis_config(activation))
            .expect_err("final genesis must reject incoherent height two");
        assert!(
            format!("{error:?}").contains("incoherent resource policy at height 2"),
            "{error:?}"
        );
        assert_eq!(
            error.state.view().height(),
            0,
            "rejected genesis publishes no state"
        );
    }
}

#[test]
fn atomic_governance_transaction_checks_final_policy_in_either_instruction_order() {
    for reverse in [false, true] {
        let mut chain = CertifiedTestChain::start(genesis_config(Some(2))).unwrap();
        let mut instructions: Vec<InstructionBox> = vec![
            SetParameter::new(Parameter::Transaction(TransactionParameter::MaxTxBytes(
                NonZeroU64::new(u64::from(5 * MIB)).unwrap(),
            )))
            .into(),
            // Exactly the largest action whose required context fits the 5 MiB cap.
            SchedulePrivacyConsensusPolicyUpdateV1::new(
                3,
                lower_limits(exact_action(5 * MIB), 6 * MIB),
            )
            .into(),
        ];
        if reverse {
            instructions.reverse();
        }
        let transaction = chain.sign(&ALICE_KEYPAIR, instructions, 1);
        assert_eq!(chain.commit(vec![transaction]), vec![true]);
        validate_restored_policy(chain.state().view().world(), 2).unwrap();
        assert_eq!(
            chain
                .state()
                .view()
                .world()
                .parameters()
                .transaction()
                .max_tx_bytes()
                .get(),
            u64::from(5 * MIB)
        );
    }
}

#[test]
fn invalid_final_governance_transaction_rolls_back_without_poisoning_block() {
    let mut chain = CertifiedTestChain::start(genesis_config(Some(2))).unwrap();
    let invalid = chain.sign(
        &ALICE_KEYPAIR,
        [
            SetParameter::new(Parameter::Transaction(TransactionParameter::MaxTxBytes(
                NonZeroU64::new(u64::from(5 * MIB)).unwrap(),
            )))
            .into(),
        ],
        1,
    );
    let work = chain.sign(
        &ALICE_KEYPAIR,
        [Log::new(Level::INFO, "same block still executes".into()).into()],
        2,
    );
    assert_eq!(chain.commit(vec![invalid, work]), vec![false, true]);
    assert_eq!(
        chain
            .state()
            .view()
            .world()
            .parameters()
            .transaction()
            .max_tx_bytes()
            .get(),
        u64::from(7 * MIB)
    );
    assert!(
        format!("{:?}", chain.committed(2).block().output_error(0))
            .contains("incoherent final resource policy")
    );
    let next = chain.sign(
        &ALICE_KEYPAIR,
        [Log::new(Level::INFO, "next block still executes".into()).into()],
        1_001,
    );
    assert_eq!(chain.commit(vec![next]), vec![true]);
}

#[test]
fn internal_pipeline_candidate_rolls_back_incoherent_policy_before_publication() {
    use iroha_data_model::{
        block::execution_output::ExecutionOutputV1,
        events::pipeline::{BlockEventFilter, BlockStatus},
        isi::Register,
        trigger::{
            Trigger,
            action::{Action, Repeats},
        },
    };
    let mut config = genesis_config(Some(2));
    let invalid = SetParameter::new(Parameter::Transaction(TransactionParameter::MaxTxBytes(
        NonZeroU64::new(u64::from(5 * MIB)).unwrap(),
    )));
    config.genesis_instructions.push(
        Register::trigger(Trigger::new(
            "incoherent_resource_callback".parse().unwrap(),
            Action::new(
                vec![InstructionBox::from(invalid)],
                Repeats::Exactly(1),
                ALICE_ID.clone(),
                BlockEventFilter::new()
                    .for_status(BlockStatus::Approved)
                    .for_height(NonZeroU64::new(2).unwrap()),
            )
            .unwrap(),
        ))
        .into(),
    );
    let mut chain = CertifiedTestChain::start(config).unwrap();
    let work = chain.sign(
        &ALICE_KEYPAIR,
        [Log::new(Level::INFO, "invoke pipeline".into()).into()],
        1,
    );
    assert_eq!(chain.commit(vec![work]), vec![true]);
    let committed = chain.committed(2);
    let failure = committed
        .block()
        .execution_outputs()
        .iter()
        .find_map(|output| match output {
            ExecutionOutputV1::Pipeline(output) => output.result.as_ref().err(),
            _ => None,
        })
        .expect("actual pipeline callback is deterministically rejected");
    assert!(format!("{failure:?}").contains("incoherent final resource policy"));
    assert_eq!(
        chain
            .state()
            .view()
            .world()
            .parameters()
            .transaction()
            .max_tx_bytes()
            .get(),
        u64::from(7 * MIB)
    );
    validate_restored_policy(chain.state().view().world(), 2).unwrap();
}

#[test]
fn final_and_restored_policies_reserve_the_signed_x509_context_at_the_same_height() {
    // The ceiling-proof fixture charges the 827-byte request and 9 MiB proof.
    // Its complete signed frame also needs the X.509 attachment descriptor.
    // Keep these boundaries independent of the production sizing function.
    let world = scheduled_world([16 * MIB; 3]);
    let limits = PrivacyConsensusLimitsV1 {
        max_action_bytes: 9_438_011,
        max_privacy_bytes_per_transaction: 9_438_011,
        ..PrivacyConsensusLimitsV1::taira_default()
    };
    let required = 9_638_360;
    let mut policy = PrivacyConsensusPolicyV1 {
        current_limits: limits,
        pending_update: None,
    };
    for height in [3, 10] {
        if height == 10 {
            policy.current_limits.max_action_bytes -= 1;
            policy.pending_update = Some(PrivacyConsensusPolicyUpdateV1 {
                scheduled_at_height: 2,
                effective_at_height: height,
                next_limits: limits,
            });
        }
        set_privacy(&world, policy);
        set_caps(&world, required, 16 * MIB);
        validate_final_policy(&world.view(), 2).unwrap();
        validate_restored_policy(&world.view(), 2).unwrap();
        set_caps(&world, required - 1, 16 * MIB);
        let expected = PolicyCoherenceError::Effective(SuccessorResourceCoherenceError::AtHeight {
            effective_height: height,
            error: ResourceCoherenceError::PrivacyActionContextExceedsTransaction {
                max_action_bytes: limits.max_action_bytes,
                max_signatures: 16,
                required_transaction_bytes: required,
                max_transaction_bytes: required - 1,
            },
        });
        assert_eq!(validate_final_policy(&world.view(), 2), Err(expected));
        assert_eq!(validate_restored_policy(&world.view(), 2), Err(expected));
    }
}

#[test]
fn restore_checks_the_action_context_at_exact_and_one_over_signature_caps() {
    let world = scheduled_world([16 * MIB; 3]);
    let limits = PrivacyConsensusLimitsV1::taira_default();
    let transaction = u64::from(10 * MIB);
    let largest = largest_signatures(transaction, &limits);
    let required = |signatures: u64| {
        maximal_action_transaction_bytes(
            limits.max_action_bytes,
            NonZeroU64::new(signatures).unwrap(),
        )
        .unwrap()
    };
    assert!(required(largest) <= transaction && required(largest + 1) > transaction);
    set_signatures(&world, largest);
    validate_restored_policy(&world.view(), 2).unwrap();
    validate_final_policy(&world.view(), 2).unwrap();
    set_signatures(&world, largest + 1);
    let expected = PolicyCoherenceError::Effective(SuccessorResourceCoherenceError::AtHeight {
        effective_height: 3,
        error: ResourceCoherenceError::PrivacyActionContextExceedsTransaction {
            max_action_bytes: limits.max_action_bytes,
            max_signatures: largest + 1,
            required_transaction_bytes: required(largest + 1),
            max_transaction_bytes: transaction,
        },
    });
    assert_eq!(validate_restored_policy(&world.view(), 2), Err(expected));
    assert_eq!(validate_final_policy(&world.view(), 2), Err(expected));
}

#[test]
fn executed_genesis_checks_the_action_context_at_exact_and_one_over_signature_caps() {
    // Height two applies the genesis tightening: a 2 MiB action under the 3 MiB cap.
    let largest = largest_signatures(u64::from(7 * MIB), &lower_limits(6 * MIB, 7 * MIB));
    let config = |signatures: u64| {
        let mut config = genesis_config(Some(2));
        config.genesis_parameters.push(Parameter::Transaction(
            TransactionParameter::MaxSignatures(NonZeroU64::new(signatures).unwrap()),
        ));
        config
    };
    let chain = CertifiedTestChain::start(config(largest)).expect("exact signature cap fits");
    assert_eq!(
        chain
            .state()
            .view()
            .world()
            .parameters()
            .transaction()
            .max_signatures()
            .get(),
        largest
    );
    let error = CertifiedTestChain::start(config(largest + 1))
        .expect_err("one more signer than the cap carries is refused");
    let diagnostic = format!("{error:?}");
    assert!(
        diagnostic.contains("incoherent resource policy at height 2")
            && diagnostic.contains(&format!("with {} signers requires", largest + 1)),
        "{diagnostic}"
    );
    assert_eq!(
        error.state.view().height(),
        0,
        "rejected genesis publishes no state"
    );
}

#[test]
fn governance_checks_the_action_context_at_exact_and_one_over_signature_caps() {
    let mut chain = CertifiedTestChain::start(genesis_config(Some(2))).unwrap();
    let largest = largest_signatures(u64::from(7 * MIB), &lower_limits(6 * MIB, 7 * MIB));
    let set = |signatures: u64| -> InstructionBox {
        SetParameter::new(Parameter::Transaction(TransactionParameter::MaxSignatures(
            NonZeroU64::new(signatures).unwrap(),
        )))
        .into()
    };
    let exact = chain.sign(&ALICE_KEYPAIR, [set(largest)], 1);
    let over = chain.sign(&ALICE_KEYPAIR, [set(largest + 1)], 2);
    assert_eq!(chain.commit(vec![exact, over]), vec![true, false]);
    let signatures = || {
        chain
            .state()
            .view()
            .world()
            .parameters()
            .transaction()
            .max_signatures()
            .get()
    };
    assert_eq!(
        signatures(),
        largest,
        "the refused proposal changes nothing"
    );
    let failure = format!("{:?}", chain.committed(2).block().output_error(1));
    assert!(
        failure.contains("incoherent final resource policy")
            && failure.contains(&format!("with {} signers requires", largest + 1)),
        "{failure}"
    );
    validate_restored_policy(chain.state().view().world(), 2).unwrap();
}

/// Admission counts raw attachment bytes against this cap, so a lower value would refuse
/// proofs that the committed privacy profile still permits.
#[test]
fn final_and_restored_policies_admit_every_permitted_attachment() {
    let world = scheduled_world([16 * MIB; 3]);
    let proof = PrivacyConsensusLimitsV1::taira_default().max_proof_bytes_per_action;
    set_transaction(&world, expansion(proof));
    validate_final_policy(&world.view(), 2).unwrap();
    validate_restored_policy(&world.view(), 2).unwrap();
    set_transaction(&world, expansion(proof - 1));
    let expected = PolicyCoherenceError::Effective(SuccessorResourceCoherenceError::AtHeight {
        effective_height: 3,
        error: ResourceCoherenceError::PrivacyAttachmentExceedsExpansion {
            max_attachment_bytes: proof,
            max_decompressed_bytes: u64::from(proof - 1),
        },
    });
    assert_eq!(validate_final_policy(&world.view(), 2), Err(expected));
    assert_eq!(validate_restored_policy(&world.view(), 2), Err(expected));
}

#[test]
fn genesis_and_governance_admit_every_permitted_attachment() {
    // Height two applies the genesis tightening to a 6 MiB action and proof.
    let config = |bytes| {
        let mut config = genesis_config(Some(2));
        config
            .genesis_parameters
            .push(Parameter::Transaction(expansion(bytes)));
        config
    };
    let error = CertifiedTestChain::start(config(6 * MIB - 1))
        .expect_err("genesis cannot strand a permitted attachment");
    let diagnostic = format!("{error:?}");
    assert!(
        diagnostic.contains("incoherent resource policy at height 2")
            && diagnostic.contains("exceeds attachment expansion cap 6291455"),
        "{diagnostic}"
    );
    assert_eq!(error.state.view().height(), 0);

    let mut chain = CertifiedTestChain::start(config(7 * MIB)).unwrap();
    let set = |bytes| -> InstructionBox {
        SetParameter::new(Parameter::Transaction(expansion(bytes))).into()
    };
    let exact = chain.sign(&ALICE_KEYPAIR, [set(6 * MIB)], 1);
    let below = chain.sign(&ALICE_KEYPAIR, [set(6 * MIB - 1)], 2);
    assert_eq!(chain.commit(vec![exact, below]), vec![true, false]);
    let view = chain.state().view();
    assert_eq!(
        view.world()
            .parameters()
            .transaction()
            .max_decompressed_bytes()
            .get(),
        u64::from(6 * MIB),
        "the refused proposal changes nothing"
    );
    let failure = format!("{:?}", chain.committed(2).block().output_error(1));
    assert!(
        failure.contains("exceeds attachment expansion cap 6291455"),
        "{failure}"
    );
}

#[test]
fn later_privacy_increase_is_checked_by_final_candidates_and_restores() {
    let world = scheduled_world([8 * MIB; 3]);
    set_caps(&world, u64::from(7 * MIB), 8 * MIB);
    let current = lower_limits(6 * MIB, 7 * MIB);
    let reserve = iroha_data_model::parameter::system::BLOCK_PAYLOAD_NON_TRANSACTION_RESERVE_BYTES;
    let mut policy = PrivacyConsensusPolicyV1 {
        current_limits: current,
        pending_update: Some(PrivacyConsensusPolicyUpdateV1 {
            scheduled_at_height: 2,
            effective_at_height: 10,
            next_limits: lower_limits(6 * MIB, 8 * MIB),
        }),
    };
    set_privacy(&world, policy);
    let expected = PolicyCoherenceError::Effective(SuccessorResourceCoherenceError::AtHeight {
        effective_height: 10,
        error: ResourceCoherenceError::PrivacyBlockExceedsPayload {
            max_privacy_bytes_per_block: 8 * MIB,
            reserve_bytes: reserve,
            required_block_bytes: u64::from(8 * MIB + reserve),
            max_block_bytes: 8 * MIB,
        },
    });
    assert_eq!(validate_final_policy(&world.view(), 2), Err(expected));
    assert_eq!(validate_restored_policy(&world.view(), 2), Err(expected));
    assert_eq!(*world.view().privacy_consensus_policy(), policy);
    policy
        .pending_update
        .as_mut()
        .unwrap()
        .next_limits
        .max_privacy_bytes_per_block = 8 * MIB - reserve;
    set_privacy(&world, policy);
    validate_final_policy(&world.view(), 2).unwrap();
    validate_restored_policy(&world.view(), 2).unwrap();
    assert_eq!(*world.view().privacy_consensus_policy(), policy);
}

#[test]
fn later_private_carrier_increase_is_checked_by_final_candidates_and_restores() {
    use iroha_data_model::privacy::{PrivateSettlementPolicyUpdateV1, PrivateSettlementPolicyV1};

    // With no staged locks and no general privacy update, only the private
    // extension introduces a boundary beyond the two scheduled block caps.
    let world = scheduled_world([4 * MIB; 3]);
    set_privacy(
        &world,
        PrivacyConsensusPolicyV1 {
            current_limits: lower_limits(2 * MIB, 3 * MIB),
            pending_update: None,
        },
    );
    let mut policy = PrivateSettlementPolicyV1::protocol_default();
    policy.current_limits.max_carrier_bytes = u64::from(2 * MIB);
    let mut next_limits = policy.current_limits;
    next_limits.max_carrier_bytes = u64::from(3 * MIB);
    let effective_height = 3 + policy.current_limits.max_expiry_blocks;
    policy.pending_update = Some(PrivateSettlementPolicyUpdateV1 {
        scheduled_at_height: 2,
        effective_at_height: effective_height,
        next_limits,
    });
    let mut parameters = crate::state::parameter_cell_block_for_testing(&world).unwrap();
    crate::state::set_parameter_cell_for_testing(
        &mut parameters,
        Parameter::Custom(policy.to_custom_parameter().unwrap()),
        world.sccp_committee_generations.allocation_budget(),
    )
    .unwrap();
    parameters.commit();

    let required = next_limits.max_carrier_bytes;
    set_caps(&world, required, 4 * MIB);
    validate_final_policy(&world.view(), 2).unwrap();
    validate_restored_policy(&world.view(), 2).unwrap();
    set_caps(&world, required - 1, 4 * MIB);
    let expected = PolicyCoherenceError::Effective(SuccessorResourceCoherenceError::AtHeight {
        effective_height,
        error: ResourceCoherenceError::PrivateSettlementCarrierExceedsTransaction {
            max_carrier_bytes: required,
            max_transaction_bytes: required - 1,
        },
    });
    assert_eq!(validate_final_policy(&world.view(), 2), Err(expected));
    assert_eq!(validate_restored_policy(&world.view(), 2), Err(expected));
}

#[test]
fn later_privacy_increase_rolls_back_atomically_and_a_coherent_retry_applies() {
    let mut chain = CertifiedTestChain::start(genesis_config(Some(2))).unwrap();
    let current = lower_limits(6 * MIB, 7 * MIB);
    let next_limits = lower_limits(6 * MIB, 10 * MIB);
    let set_block = |cap| -> InstructionBox {
        SetParameter::new(Parameter::Sumeragi(SumeragiParameter::MaxBlockBytes(
            NonZeroU32::new(cap).unwrap(),
        )))
        .into()
    };
    let invalid = chain.sign(
        &ALICE_KEYPAIR,
        [
            set_block(9 * MIB),
            SchedulePrivacyConsensusPolicyUpdateV1::new(10, next_limits).into(),
        ],
        1,
    );
    let work = chain.sign(
        &ALICE_KEYPAIR,
        [Log::new(Level::INFO, "late increase rollback control".into()).into()],
        2,
    );
    assert_eq!(chain.commit(vec![invalid, work]), vec![false, true]);
    {
        let view = chain.state().view();
        assert_eq!(
            view.world().parameters().sumeragi().max_block_bytes().get(),
            8 * MIB
        );
        assert_eq!(
            *view.world().privacy_consensus_policy(),
            PrivacyConsensusPolicyV1 {
                current_limits: current,
                pending_update: None,
            }
        );
        validate_restored_policy(view.world(), 2).unwrap();
    }
    let failure = format!("{:?}", chain.committed(2).block().output_error(0));
    assert!(
        failure.contains("incoherent resource policy at height 10")
            && failure.contains("privacy block budget"),
        "{failure}"
    );
    let reserve = iroha_data_model::parameter::system::BLOCK_PAYLOAD_NON_TRANSACTION_RESERVE_BYTES;
    let exact_block = 10 * MIB + reserve;
    let retry = chain.sign(
        &ALICE_KEYPAIR,
        [
            SchedulePrivacyConsensusPolicyUpdateV1::new(10, next_limits).into(),
            set_block(exact_block),
        ],
        3,
    );
    assert_eq!(chain.commit(vec![retry]), vec![true]);
    {
        let view = chain.state().view();
        assert_eq!(
            *view.world().privacy_consensus_policy(),
            PrivacyConsensusPolicyV1 {
                current_limits: current,
                pending_update: Some(PrivacyConsensusPolicyUpdateV1 {
                    scheduled_at_height: 3,
                    effective_at_height: 10,
                    next_limits,
                }),
            }
        );
        validate_restored_policy(view.world(), 3).unwrap();
    }
    for height in 4..=10 {
        let carrier = chain.sign(
            &ALICE_KEYPAIR,
            [Log::new(Level::INFO, format!("advance to policy boundary {height}")).into()],
            100 + height,
        );
        assert_eq!(chain.commit(vec![carrier]), vec![true]);
        let view = chain.state().view();
        validate_restored_policy(view.world(), height).unwrap();
        let policy = view.world().privacy_consensus_policy();
        if height < 10 {
            assert_eq!(policy.current_limits, current);
            assert_eq!(policy.pending_update.unwrap().effective_at_height, 10);
        } else {
            assert_eq!(policy.current_limits, next_limits);
            assert!(policy.pending_update.is_none());
        }
    }
}

#[test]
fn governed_signer_tightening_cannot_strand_original_two_signer_cleanup() {
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_data_model::{
        account::{AccountId, MultisigMember, MultisigPolicy},
        isi::private_settlement::AbortAtomicPrivateSettlementV1,
        nexus::{AtomicPrivateSettlementV1, PrivateSettlementAbortReasonV1},
        transaction::TransactionBuilder,
    };
    let mut config = genesis_config(Some(2));
    let mut original_private =
        crate::private_settlement::global_state::tests::prepared_world_fixture();
    std::mem::swap(
        &mut config.world.private_settlement_governance,
        &mut original_private.private_settlement_governance,
    );
    std::mem::swap(
        &mut config.world.private_settlement_pools,
        &mut original_private.private_settlement_pools,
    );
    std::mem::swap(
        &mut config.world.private_settlement_roots,
        &mut original_private.private_settlement_roots,
    );
    std::mem::swap(
        &mut config.world.private_settlement_nullifiers,
        &mut original_private.private_settlement_nullifiers,
    );
    std::mem::swap(
        &mut config.world.private_settlement_outputs,
        &mut original_private.private_settlement_outputs,
    );
    std::mem::swap(
        &mut config.world.private_settlement_recipient_index,
        &mut original_private.private_settlement_recipient_index,
    );
    std::mem::swap(
        &mut config.world.private_settlement_staged_locks,
        &mut original_private.private_settlement_staged_locks,
    );
    std::mem::swap(
        &mut config.world.private_settlement_lock_counts,
        &mut original_private.private_settlement_lock_counts,
    );
    std::mem::swap(
        &mut config.world.private_settlement_lock_expiries,
        &mut original_private.private_settlement_lock_expiries,
    );
    std::mem::swap(
        &mut config.world.private_settlement_receipts,
        &mut original_private.private_settlement_receipts,
    );
    std::mem::swap(
        &mut config.world.private_settlement_aborts,
        &mut original_private.private_settlement_aborts,
    );
    let mut chain = CertifiedTestChain::start(config).unwrap();
    let original_cap = chain
        .state()
        .view()
        .world()
        .parameters()
        .transaction()
        .max_signatures();
    let (bundle, _) =
        crate::private_settlement::coordinator::tests::certified_commit_bundle_fixture();
    let keys: Vec<_> = (0..3)
        .map(|i| KeyPair::from_seed(vec![0x72 + i; 32], Algorithm::Ed25519))
        .collect();
    let sponsor_policy = MultisigPolicy::new(
        2,
        keys.iter()
            .map(|key| MultisigMember::new(key.public_key().clone(), 1).unwrap())
            .collect(),
    )
    .unwrap();
    let sponsor = AccountId::new_multisig(sponsor_policy.clone());
    // The manifest carries the multisig sponsor's policy with the sponsor
    // (`specs/account_id_commitment.md` section 6.2); `new` sets the pair, and the carrier
    // binding below refuses a multisig sponsor without it.
    let original = bundle.manifest;
    let mut manifest = AtomicPrivateSettlementV1::new(
        original.version,
        original.network_id,
        original.bundle_id,
        original.authority_context_height,
        original.expiry_height,
        sponsor.clone(),
        Some(sponsor_policy.clone()),
        original.public_fee_intent,
        original.fee_intent_digest,
        original.reimbursement_terms_commitment,
        original.reimbursement_leg_ordinal,
        original.legs,
    );
    manifest.bundle_id = manifest.computed_bundle_id().unwrap();
    let cleanup = TransactionBuilder::new(
        manifest.network_id,
        sponsor,
        manifest.public_fee_intent.clone(),
    )
    .with_instructions([AbortAtomicPrivateSettlementV1::new(
        manifest,
        PrivateSettlementAbortReasonV1::Expired,
    )])
    .sign_multisig_with_policy(
        &sponsor_policy,
        keys[..2].iter().map(iroha_crypto::KeyPair::private_key),
    );
    cleanup.verify_signature().unwrap();
    assert_eq!(cleanup.signature_count(), 2);
    let update = chain.sign(
        &ALICE_KEYPAIR,
        [
            SetParameter::new(Parameter::Transaction(TransactionParameter::MaxSignatures(
                NonZeroU64::new(1).unwrap(),
            )))
            .into(),
        ],
        1,
    );
    assert_eq!(chain.commit(vec![update]), vec![false]);
    assert_eq!(
        chain
            .state()
            .view()
            .world()
            .parameters()
            .transaction()
            .max_signatures(),
        original_cap
    );
    let failure = format!("{:?}", chain.committed(2).block().output_error(0));
    assert!(
        failure.contains("private-payment cleanup requires"),
        "{failure}"
    );
    cleanup.verify_signature().unwrap();
    crate::private_settlement::carrier::signed_private_settlement_carrier_binding_v1(&cleanup)
        .unwrap()
        .unwrap();
}

#[test]
fn signed_genesis_installs_initial_private_policy_at_the_first_successor() {
    use iroha_data_model::privacy::{PrivateSettlementPolicyUpdateV1, PrivateSettlementPolicyV1};
    use iroha_data_model::{
        isi::privacy::SchedulePrivacyProtocolLimitsUpdateV1,
        privacy::{
            IvmPrivateNoteLimitsV1, PrivacyProtocolPolicyKeyV1, PrivacyRuntimeProtocolIdV1,
            PrivacyRuntimeProtocolLimitsV1,
        },
    };
    // The reduced generic transaction cap needs its own privacy-policy successor;
    // the private extension does not rewrite that immutable policy owner.
    let mut config = genesis_config(Some(2));
    let mut limits = PrivateSettlementPolicyV1::protocol_default().current_limits;
    limits.max_participants = 16;
    config.genesis_parameters.push(Parameter::Custom(
        PrivateSettlementPolicyV1 {
            pending_update: Some(PrivateSettlementPolicyUpdateV1 {
                scheduled_at_height: 1,
                effective_at_height: 2,
                next_limits: limits,
            }),
            ..PrivateSettlementPolicyV1::protocol_default()
        }
        .to_custom_parameter()
        .unwrap(),
    ));
    let protocol = PrivacyRuntimeProtocolIdV1::IrohaIvmPrivateNoteStarkV1;
    config.genesis_instructions.push(
        SchedulePrivacyProtocolLimitsUpdateV1::new(
            (protocol).try_into().expect("frozen Exact12 test input"),
            2,
            (PrivacyRuntimeProtocolLimitsV1::IrohaIvmPrivateNoteStarkV1(IvmPrivateNoteLimitsV1 {
                max_input_count: 1,
                max_output_count: 1,
            }))
            .try_into()
            .expect("frozen Exact12 test input"),
        )
        .into(),
    );
    let mut chain =
        CertifiedTestChain::start(config).expect("authenticated initial private policy");
    let retained =
        PrivateSettlementPolicyV1::from_parameters(chain.state().view().world().parameters())
            .unwrap();
    assert_eq!(retained.pending_update.unwrap().next_limits, limits);
    assert_eq!(retained.pending_update.unwrap().effective_at_height, 2);
    assert_eq!(
        retained.protocol_closure_drain.unwrap().effective_at_height,
        2
    );
    assert_eq!(
        retained
            .protocol_closure_drain
            .unwrap()
            .original_max_expiry_blocks,
        PrivateSettlementPolicyV1::protocol_default()
            .current_limits
            .max_expiry_blocks
    );
    assert_eq!(
        iroha_data_model::privacy::private_settlement_admission_deadline_v1(&retained, None),
        Some(2)
    );
    let payment_free_work = chain.sign(
        &ALICE_KEYPAIR,
        [Log::new(Level::INFO, "activate original initial policy".into()).into()],
        1,
    );
    assert_eq!(chain.commit(vec![payment_free_work]), vec![true]);
    let activated =
        PrivateSettlementPolicyV1::from_parameters(chain.state().view().world().parameters())
            .unwrap();
    assert_eq!(activated.current_limits, limits);
    assert!(activated.pending_update.is_none());
    assert!(activated.protocol_closure_drain.is_none());
    let view = chain.state().view();
    let closed = view
        .world()
        .privacy_protocol_policies()
        .get(&PrivacyProtocolPolicyKeyV1::new(protocol))
        .unwrap();
    assert!(closed.pending_update.is_none());
    assert!(
        !iroha_data_model::privacy::private_settlement_protocol_admission_open_v1(
            &closed.current_limits
        )
    );
    activated.validate_protocol_policy(Some(closed)).unwrap();
}

#[test]
fn native_cleanup_reservation_uses_only_the_matching_cuts_outstanding_locks() {
    let mut world = scheduled_world([4 * MIB; 3]);
    set_caps(&world, u64::from(3 * MIB), 4 * MIB);
    set_signatures(&world, 1);
    world.privacy_consensus_policy = mv::cell::Cell::new(PrivacyConsensusPolicyV1 {
        current_limits: lower_limits(2 * MIB, 3 * MIB),
        pending_update: None,
    });
    assert!(
        !world
            .view()
            .parameters()
            .custom()
            .contains_key(iroha_data_model::privacy::PrivateSettlementPolicyV1::parameter_id(),)
    );
    validate_final_policy(&world.view(), 2)
        .expect("unchanged baseline accepts original smaller caps");
    validate_restored_policy(&world.view(), 2).unwrap();
    let mut prepared = crate::private_settlement::global_state::tests::prepared_world_fixture();
    std::mem::swap(
        &mut world.private_settlement_staged_locks,
        &mut prepared.private_settlement_staged_locks,
    );
    std::mem::swap(
        &mut world.private_settlement_lock_counts,
        &mut prepared.private_settlement_lock_counts,
    );
    std::mem::swap(
        &mut world.private_settlement_lock_expiries,
        &mut prepared.private_settlement_lock_expiries,
    );
    for result in [
        validate_final_policy(&world.view(), 2),
        validate_restored_policy(&world.view(), 2),
    ] {
        assert!(matches!(
            result,
            Err(PolicyCoherenceError::Effective(
                SuccessorResourceCoherenceError::AtHeight {
                    error: ResourceCoherenceError::PrivateSettlementCleanupSignatures { .. },
                    ..
                }
            ))
        ));
    }
    set_signatures(&world, 16);
    for result in [
        validate_final_policy(&world.view(), 2),
        validate_restored_policy(&world.view(), 2),
    ] {
        assert!(matches!(
            result,
            Err(PolicyCoherenceError::Effective(
                SuccessorResourceCoherenceError::AtHeight {
                    error: ResourceCoherenceError::PrivateSettlementCleanupExceedsTransaction { .. },
                    ..
                }
            ))
        ));
    }
}

/// R3 t3 through a parameter change (`specs/account_id_commitment.md` section 7.1): a
/// governance transaction lowering `max_tx_bytes` one byte under `MAX_TX_BYTES_FLOOR_V1`
/// is rejected by the final policy check and leaves the cap, while the same change to the
/// floor itself commits in the same block. Each change tightens privacy alongside, so the
/// floor is the only rule the first one breaks.
#[test]
fn governance_cannot_lower_the_transaction_cap_below_the_floor() {
    use iroha_data_model::parameter::system::MAX_TX_BYTES_FLOOR_V1;
    let floor = u32::try_from(MAX_TX_BYTES_FLOOR_V1).unwrap();
    let mut chain = CertifiedTestChain::start(genesis_config(Some(2))).unwrap();
    let change = |cap: u32| -> Vec<InstructionBox> {
        vec![
            SetParameter::new(Parameter::Transaction(TransactionParameter::MaxTxBytes(
                NonZeroU64::new(u64::from(cap)).unwrap(),
            )))
            .into(),
            SchedulePrivacyConsensusPolicyUpdateV1::new(
                3,
                lower_limits(exact_action(cap), 6 * MIB),
            )
            .into(),
        ]
    };
    let below = chain.sign(&ALICE_KEYPAIR, change(floor - 1), 1);
    let at = chain.sign(&ALICE_KEYPAIR, change(floor), 2);
    assert_eq!(chain.commit(vec![below, at]), vec![false, true]);
    let error = format!("{:?}", chain.committed(2).block().output_error(0));
    assert!(
        error.contains("incoherent final resource policy")
            && error.contains("transaction cap 1048575 is below the floor 1048576"),
        "{error}"
    );
    assert_eq!(
        chain
            .state()
            .view()
            .world()
            .parameters()
            .transaction()
            .max_tx_bytes()
            .get(),
        MAX_TX_BYTES_FLOOR_V1
    );
    validate_restored_policy(chain.state().view().world(), 2).unwrap();
}
