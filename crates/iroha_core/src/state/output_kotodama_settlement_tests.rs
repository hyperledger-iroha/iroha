//! Real deployed Kotodama bytecode, signed Network execution and sealed fee-bearing results.
use super::*;
use crate::executor::kotodama_settlement::{Outcome, Payment, verify_payment};
use iroha_data_model::{
    asset::{AssetDefinitionId, AssetId},
    block::lane_admission::RoutingDecision,
    isi::Mint,
    nexus::{
        FeeSponsorAssetBudget, FeeSponsorContractSelector, FeeSponsorEligibility,
        FeeSponsorEnrollment, FeeSponsorEnrollmentKey, FeeSponsorProgram, FeeSponsorProgramId,
        FeeSponsorProgramLifecycle, FeeSponsorProgramRevision, FeeSponsorProgramRevisionKey,
        FeeSponsorRule, FeeSponsorRuleEffect, FeeSponsorRuleSelector, FeeSponsorVault,
        FeeSponsorVaultKey,
    },
    transaction::{FeeChargeKind, FeeChargeLimit},
};
use iroha_primitives::numeric::Quantity;
use iroha_test_samples::BOB_ID;

// The source proof concerns principal only. The receiver is also the ordinary fee payer.
// The second transfer in fail() is deliberately unfunded after the first succeeds.
const PAYMENT: &str = r#"
seiyaku Payout {
    error enum Fault { Alias = 1 }
    kotoage fn pay() authorize(anyone)
        requires(context::authority() != context::seiyaku_subject(), Fault::Alias)
        ensures(ledger::asset::balance(account: context::authority(), asset_definition: AssetDefinitionId::parse("@XOR@")) ==
            old(ledger::asset::balance(account: context::authority(), asset_definition: AssetDefinitionId::parse("@XOR@"))) + 3)
    {
        ledger::asset::transfer(source: context::seiyaku_subject(), destination: context::authority(),
            asset_definition: AssetDefinitionId::parse("@XOR@"), amount: 3);
    }
    kotoage fn fail() authorize(anyone) {
        ledger::asset::transfer(source: context::seiyaku_subject(), destination: context::authority(),
            asset_definition: AssetDefinitionId::parse("@XOR@"), amount: 3);
        ledger::asset::transfer(source: context::seiyaku_subject(), destination: context::authority(),
            asset_definition: AssetDefinitionId::parse("@XOR@"), amount: 100);
    }
}
"#;

fn sponsor_fixture(
    tx: &mut StateTransaction<'_, '_>,
    address: &ContractAddress,
    hash: Hash,
    asset: &AssetDefinitionId,
    cap: u64,
) -> FeeSponsorProgramId {
    let custody = tx
        .world
        .parameters()
        .root_fees()
        .unwrap()
        .sponsor_vault_custody_account_id
        .clone();
    if tx.world.accounts.get(&custody).is_none() {
        Register::account(Account::new(custody.clone()))
            .execute(&ALICE_ID, tx)
            .unwrap();
    }
    Mint::asset_quantity(cap + 6, AssetId::of(asset.clone(), custody))
        .execute(&ALICE_ID, tx)
        .unwrap();
    let id = FeeSponsorProgramId::new(BOB_ID.clone(), "payout".parse().unwrap());
    let mut program = FeeSponsorProgram::new(id.clone(), BOB_ID.clone());
    program.lifecycle = FeeSponsorProgramLifecycle::Active;
    program.active_revision = Some(1);
    tx.world.fee_sponsor_programs.insert(id.clone(), program);
    tx.world.fee_sponsor_program_revisions.insert(
        FeeSponsorProgramRevisionKey::new(id.clone(), 1),
        FeeSponsorProgramRevision {
            program_id: id.clone(),
            revision: 1,
            eligibility: FeeSponsorEligibility::EnrolledOnly,
            rules: vec![FeeSponsorRule {
                id: "payout".parse().unwrap(),
                effect: FeeSponsorRuleEffect::Allow,
                selectors: vec![FeeSponsorRuleSelector::ContractCall(
                    FeeSponsorContractSelector {
                        contract_address: address.clone(),
                        code_hash: hash,
                        entrypoints: vec!["fail".to_owned(), "pay".to_owned()],
                    },
                )],
            }],
            asset_budgets: vec![FeeSponsorAssetBudget {
                asset_definition_id: asset.clone(),
                per_transaction: cap.into(),
                per_block: (cap + 1).into(),
                per_program_epoch: (cap + 2).into(),
                per_beneficiary_epoch: (cap + 2).into(),
                reserve_floor: Quantity::one(),
                epoch_length_blocks: NonZeroU64::new(10).unwrap(),
            }],
        },
    );
    let enrollment = FeeSponsorEnrollmentKey {
        program_id: id.clone(),
        beneficiary: ALICE_ID.clone(),
    };
    tx.world.fee_sponsor_enrollments.insert(
        enrollment.clone(),
        FeeSponsorEnrollment {
            key: enrollment,
            enrolled_at_height: 1,
        },
    );
    let vault = FeeSponsorVaultKey {
        program_id: id.clone(),
        asset_definition_id: asset.clone(),
    };
    tx.world.fee_sponsor_vaults.insert(
        vault.clone(),
        FeeSponsorVault {
            key: vault,
            balance: (cap + 6).into(),
        },
    );
    id
}

// Price a direct call at one base unit plus one per unit of work.
// The first-use controller is part of the quote outside the VM limit.
fn price_gas(tx: &mut StateTransaction<'_, '_>, gas_limit: u64) -> u64 {
    let mut fees = tx.world.parameters().root_fees().unwrap().clone();
    fees.per_gas_unit_fee = Quantity::one();
    tx.world
        .set_parameter_for_testing(Parameter::Custom(fees.into_custom_parameter().unwrap()))
        .unwrap();
    1 + gas_limit + alice_controller_record_gas(&tx.world)
}

fn fund(
    state: &State,
    address: &ContractAddress,
    hash: Hash,
    asset: &AssetDefinitionId,
    gas_limit: u64,
    sponsor_revision: Option<u64>,
    instruction_only: bool,
) -> (Quantity, FeePaymentIntent) {
    let (mut setup, _recording) = output_fixture_setup(state);
    let mut tx = setup.transaction_for_callback_testing();
    Mint::asset_quantity(10_u32, AssetId::of(asset.clone(), address.subject_id()))
        .execute(&ALICE_ID, &mut tx)
        .unwrap();
    let gas = NonZeroU64::new(gas_limit);
    let cap = |maximum: &Quantity| {
        vec![FeeChargeLimit::new(
            FeeChargeKind::Nexus,
            asset.clone(),
            maximum.clone(),
        )]
    };
    let pair = if instruction_only {
        assert!(sponsor_revision.is_none());
        let mut fees = tx.world.parameters().root_fees().unwrap().clone();
        fees.base_fee = Quantity::zero();
        fees.per_byte_fee = Quantity::zero();
        fees.per_instruction_fee = Quantity::one();
        fees.per_gas_unit_fee = Quantity::zero();
        tx.world
            .set_parameter_for_testing(Parameter::Custom(fees.into_custom_parameter().unwrap()))
            .unwrap();
        (Quantity::zero(), FeePaymentIntent::authority(vec![], gas))
    } else if let Some(revision) = sponsor_revision {
        // Price the controller-only rejection identically for both payer modes.
        // Other sponsor cases exercise the flat fee and a four-unit reservation.
        let limit = if gas_limit == 1 {
            price_gas(&mut tx, gas_limit)
        } else {
            4
        };
        let maximum = Quantity::from(limit);
        let id = sponsor_fixture(&mut tx, address, hash, asset, limit);
        let payment = FeePaymentIntent::sponsor(id, revision, cap(&maximum), gas);
        (maximum, payment)
    } else {
        let maximum = Quantity::from(price_gas(&mut tx, gas_limit));
        Mint::asset_quantity(
            maximum.clone(),
            AssetId::of(asset.clone(), ALICE_ID.clone()),
        )
        .execute(&ALICE_ID, &mut tx)
        .unwrap();
        let payment = FeePaymentIntent::authority(cap(&maximum), gas);
        (maximum, payment)
    };
    tx.apply();
    setup.commit_world_overlay_for_testing().unwrap();
    pair
}

fn metered_charge(
    source: &SignedBlock,
    before: &impl WorldReadOnly,
    gas_limit: u64,
    block_gas: u64,
) -> Quantity {
    let (_, output) = source.network_execution_output_at(0).unwrap();
    let receipt = output.result().nexus_fee_receipt().unwrap();
    assert_eq!(receipt.schedule.per_gas_unit_fee, Quantity::one());
    if gas_limit == 1 {
        use iroha_data_model::{
            ValidationFail, executor::fault::IvmFaultKindV1,
            transaction::error::TransactionRejectionReason,
        };
        let result = output.result().baseline().expect("baseline output fixture");
        assert!(matches!(
            result.as_ref(),
            Err(TransactionRejectionReason::Validation(ValidationFail::IvmFault(fault)))
                if fault.kind == IvmFaultKindV1::OutOfGas
        ));
        // One unit cannot pay the first opcode. The only gas in this block
        // must be the first-use controller retained by fee settlement.
        let record = alice_controller_record_gas(before);
        assert!(record > gas_limit);
        assert_eq!(block_gas, record);
    }
    // Independent completed block counter on this single-input carrier.
    assert_eq!(receipt.schedule.gas_used, block_gas);
    Quantity::from(1 + block_gas)
}

#[inline(never)]
fn settle(selector: &str, sponsor_revision: Option<u64>, gas_limit: u64, expected: Outcome) {
    settle_with_schedule(selector, sponsor_revision, gas_limit, expected, false);
}

#[inline(never)]
fn settle_with_schedule(
    selector: &str,
    sponsor_revision: Option<u64>,
    gas_limit: u64,
    expected: Outcome,
    instruction_only: bool,
) {
    let asset = AssetDefinitionId::parse_address_literal(
        &iroha_config::parameters::defaults::nexus::fees::fee_asset_id(),
    )
    .unwrap();
    let state = Box::new(fixture_with_fee_asset(65_536, None, Some(asset.clone())));
    let (address, hash) = install(&state, &PAYMENT.replace("@XOR@", &asset.to_string()));
    let (maximum, payment) = fund(
        &state,
        &address,
        hash,
        &asset,
        gas_limit,
        sponsor_revision,
        instruction_only,
    );
    let mut builder = TransactionBuilder::new(state.network_id, ALICE_ID.clone(), payment);
    builder.set_creation_time(output_fixture_input_time(&state));
    let input = TransactionEntrypoint::External(
        builder
            .with_executable(Executable::ContractCall(invocation(
                &address, hash, selector,
            )))
            .sign(ALICE_KEYPAIR.private_key()),
    );
    let mut claim = Payment {
        input: input.hash(),
        image_hash: Hash::new(
            state
                .world
                .view()
                .contract_code()
                .get(&ContractArtifactId::for_address(&address, hash).unwrap())
                .unwrap(),
        ),
        route: RoutingDecision::default(),
        source: AssetId::of(asset.clone(), address.subject_id()),
        destination: AssetId::of(asset.clone(), ALICE_ID.clone()),
        amount: 3_u32.into(),
    };
    let mut source = carrier(&state, vec![input]);
    let (mut block, _recording) = recorded_network_block(&state, &source);
    block
        .execute_and_seal_ordinary_outputs(&mut source, None, seal::metadata)
        .unwrap();
    block.verified_execution_output(&source).unwrap();
    let before = state.world.view();
    let actual = verify_payment(&before, &block.world, &source, 0, &claim).unwrap();
    assert_eq!(
        actual.outcome,
        expected,
        "{:?}",
        source.network_execution_output_at(0)
    );
    assert!(verify_payment(&before, &block.world, &source, 1, &claim).is_err());
    if instruction_only {
        let (_, output) = source.network_execution_output_at(0).unwrap();
        assert!(output.result().is_ok());
        assert!(output.result().nexus_fee_receipt().is_none());
        assert!(block.gas_used_in_block > alice_controller_record_gas(&before));
        assert_eq!(actual.payer, None);
        assert_eq!(actual.charge, Quantity::zero());
        assert_eq!(actual.unused_limit, Quantity::zero());
        assert!(verify_payment(&before, &before, &source, 0, &claim).is_err());
    } else if expected == Outcome::UnchargedRejection {
        assert_eq!(actual.payer, None);
        assert_eq!(actual.charge, Quantity::zero());
        assert_eq!(actual.unused_limit, maximum);
        assert_eq!(block.gas_used_in_block, 0);
        assert!(block.world.account_controller(&ALICE_ID).is_none());
    } else {
        let payer = if sponsor_revision.is_some() {
            before
                .parameters()
                .root_fees()
                .unwrap()
                .sponsor_vault_custody_account_id
                .clone()
        } else {
            ALICE_ID.clone()
        };
        assert_eq!(actual.payer, Some(AssetId::of(asset, payer)));
        let charge = if sponsor_revision.is_some() && gas_limit != 1 {
            Quantity::one()
        } else {
            metered_charge(&source, &before, gas_limit, block.gas_used_in_block)
        };
        assert_eq!(actual.charge, charge);
        assert_eq!(actual.unused_limit, maximum.checked_sub(&charge).unwrap());
        if gas_limit == 1 {
            assert!(block.world.account_controller(&ALICE_ID).is_some());
            assert_eq!(actual.unused_limit, Quantity::one());
        } else {
            assert!(!actual.unused_limit.is_zero());
        }
        // A valid receipt on its own must not confirm a payment or a burn.
        assert!(verify_payment(&before, &before, &source, 0, &claim).is_err());
    }
    if expected == Outcome::Applied {
        claim.amount = 2_u32.into();
        assert!(verify_payment(&before, &block.world, &source, 0, &claim).is_err());
        claim.amount = 3_u32.into();
        std::mem::swap(&mut claim.source, &mut claim.destination);
        assert!(verify_payment(&before, &block.world, &source, 0, &claim).is_err());
        std::mem::swap(&mut claim.source, &mut claim.destination);
    }
    let original_image = claim.image_hash;
    claim.image_hash = Hash::new(b"another complete .to image");
    assert!(verify_payment(&before, &block.world, &source, 0, &claim).is_err());
    claim.image_hash = original_image;
    claim.route.dataspace_id = DataSpaceId::new(33);
    assert!(verify_payment(&before, &block.world, &source, 0, &claim).is_err());
}

#[test]
fn paid_contract_credits_the_receiver_then_burns_only_the_actual_fee() {
    let _guard = crate::status::operator_status_test_guard();
    settle("pay", None, 1_000_000, Outcome::Applied);
}

#[test]
fn direct_contract_payment_owes_no_instruction_only_fee() {
    let _guard = crate::status::operator_status_test_guard();
    settle_with_schedule("pay", None, 1_000_000, Outcome::Applied, true);
}

#[test]
fn failed_second_transfer_rolls_back_principal_but_retains_the_burn() {
    let _guard = crate::status::operator_status_test_guard();
    settle("fail", None, 1_000_000, Outcome::ChargedRejection);
}

#[test]
fn out_of_gas_burn_includes_first_use_controller_outside_the_vm_cap() {
    let _guard = crate::status::operator_status_test_guard();
    settle("pay", None, 1, Outcome::ChargedRejection);
    settle("pay", Some(1), 1, Outcome::ChargedRejection);
}

#[test]
fn sponsored_execution_debits_exact_custody_vault_and_three_windows() {
    let _guard = crate::status::operator_status_test_guard();
    settle("pay", Some(1), 1_000_000, Outcome::Applied);
    settle("fail", Some(1), 1_000_000, Outcome::ChargedRejection);
}

#[test]
fn stale_sponsor_revision_cannot_debit_the_signer_as_fallback() {
    let _guard = crate::status::operator_status_test_guard();
    settle("pay", Some(2), 1_000_000, Outcome::UnchargedRejection);
}

/// Both signed calls share the controller, payer and contract inventory. Each
/// has its own signed fee limit. No intermediate credit or mint is available.
#[inline(never)]
fn charged_retry(first_selector: &str, shortfall: u64) {
    use iroha_data_model::{
        ValidationFail,
        executor::fault::IvmFaultKindV1,
        isi::error::{InstructionExecutionError, MathError},
        nexus::FeeDebitSource,
        transaction::error::TransactionRejectionReason,
    };

    // Each leg can be funded individually. Omitting either debit would
    // make the rejected batch succeed. Together the legs cost one too much.
    const INVENTORY: u64 = 102;
    const WORK: u64 = 1_000_000;
    let asset = AssetDefinitionId::parse_address_literal(
        &iroha_config::parameters::defaults::nexus::fees::fee_asset_id(),
    )
    .unwrap();
    let state = Box::new(fixture_with_fee_asset(65_536, None, Some(asset.clone())));
    let (address, hash) = install(&state, &PAYMENT.replace("@XOR@", &asset.to_string()));
    let receiver = AssetId::of(asset.clone(), ALICE_ID.clone());
    let sender = AssetId::of(asset.clone(), address.subject_id());
    let first_work = match (first_selector, shortfall) {
        ("pay", 0..=2) => 1,
        ("fail", 0) => WORK,
        _ => panic!("unexpected retry fixture"),
    };
    let retry_limit = 1 + WORK;
    let (first_limit, opening) = {
        let (mut setup, _recording) = output_fixture_setup(&state);
        let mut tx = setup.transaction_for_callback_testing();
        let limit = price_gas(&mut tx, first_work);
        // The exact first-use controller burn leaves one unused unit on
        // out-of-gas. The artifact failure instead uses a full upper bound.
        let opening = limit + retry_limit - shortfall;
        let initial = tx.world.assets().get(&receiver).unwrap().0.clone();
        assert_eq!(initial, Quantity::from(10_u32));
        let top_up = Quantity::from(opening).checked_sub(&initial).unwrap();
        Mint::asset_quantity(top_up, receiver.clone())
            .execute(&ALICE_ID, &mut tx)
            .unwrap();
        Mint::asset_quantity(INVENTORY, sender.clone())
            .execute(&ALICE_ID, &mut tx)
            .unwrap();
        tx.apply();
        setup.commit_world_overlay_for_testing().unwrap();
        (limit, opening)
    };
    let signed = |selector: &str, limit: u64, work: u64| {
        let intent = FeePaymentIntent::authority(
            vec![FeeChargeLimit::new(
                FeeChargeKind::Nexus,
                asset.clone(),
                limit.into(),
            )],
            NonZeroU64::new(work),
        );
        let mut builder = TransactionBuilder::new(state.network_id, ALICE_ID.clone(), intent);
        builder.set_creation_time(output_fixture_input_time(&state));
        TransactionEntrypoint::External(
            builder
                .with_executable(Executable::ContractCall(invocation(
                    &address, hash, selector,
                )))
                .sign(ALICE_KEYPAIR.private_key()),
        )
    };
    let first = signed(first_selector, first_limit, first_work);
    let retry = signed("pay", retry_limit, WORK);
    assert_ne!(first.hash(), retry.hash());
    let mut source = carrier(&state, vec![first, retry]);
    let (mut block, _recording) = recorded_network_block(&state, &source);
    let record = alice_controller_record_gas(&block.world);
    assert_eq!(first_limit, 1 + first_work + record);
    assert_eq!(
        block.world.assets().get(&receiver).unwrap().0,
        Quantity::from(opening)
    );
    let route = RoutingDecision::default();
    block
        .execute_and_seal_ordinary_outputs::<String>(&mut source, None, |block, source, routes| {
            assert_eq!(routes.len(), 2);
            for actual in routes {
                assert_eq!(actual.lane_id, route.lane_id);
                assert_eq!(actual.dataspace_id, route.dataspace_id);
            }
            Ok(crate::state::ExecutionOutputSealMetadata {
                sccp_finality_header:
                    iroha_data_model::sumeragi_finality::SccpFinalityHeaderV1::inactive(
                        *block.network_id().as_bytes(),
                        source.header().height().get(),
                        source.header().creation_time_ms,
                    )
                    .expect("nonzero fixture height"),
                committed_fragment_count: u64::try_from(block.committed_fragment_count()).unwrap(),
            })
        })
        .unwrap();
    block.verified_execution_output(&source).unwrap();

    for index in 0..2 {
        let (_, output) = source.network_execution_output_at(index).unwrap();
        assert!(output.completions().is_empty());
        let result = output.result();
        assert!(result.batch_transfer_outcomes().is_empty());
        if let Some(fee) = result.nexus_fee_receipt() {
            fee.validate_for_network_input(
                source.network_entrypoint_at(index as usize).unwrap(),
                source.header().height().get(),
            )
            .unwrap();
            assert_eq!(fee.lane_id, route.lane_id);
            assert_eq!(fee.dataspace_id, route.dataspace_id);
            assert_eq!(fee.fee_asset_id, asset);
            assert_eq!(fee.debit_source, FeeDebitSource::Account(ALICE_ID.clone()));
            assert_eq!(fee.schedule.base_fee, Quantity::one());
            assert_eq!(fee.schedule.per_gas_unit_fee, Quantity::one());
            assert!(fee.schedule.per_instruction_fee.is_zero());
            assert!(fee.schedule.per_byte_fee.is_zero());
            assert_eq!(fee.schedule.instruction_count, 0);
            assert_eq!(fee.fee_amount, Quantity::from(1 + fee.schedule.gas_used));
        }
    }
    let (_, rejected) = source.network_execution_output_at(0).unwrap();
    let result = rejected.result();
    assert!(result.is_err());
    let receipt = result.nexus_fee_receipt().unwrap();
    let first_gas = receipt.schedule.gas_used;
    if first_work == 1 {
        assert!(matches!(
            result.baseline().unwrap().as_ref(),
            Err(TransactionRejectionReason::Validation(ValidationFail::IvmFault(fault)))
                if fault.kind == IvmFaultKindV1::OutOfGas
        ));
        assert_eq!(first_gas, record);
    } else {
        assert_eq!(
            result.baseline().unwrap().as_ref().unwrap_err(),
            &TransactionRejectionReason::Validation(ValidationFail::InstructionFailed(
                InstructionExecutionError::Math(MathError::NotEnoughQuantity),
            ))
        );
        assert!(first_gas > record && first_gas < record + first_work);
    }
    assert!(block.world.account_controller(&ALICE_ID).is_some());
    let remaining = opening - (1 + first_gas);
    let (_, second) = source.network_execution_output_at(1).unwrap();
    let retry_result = second.result();
    // A pre-meter refusal must not rely on principal from the pending credit.
    let (paid, retry_gas, retry_fee) = if shortfall < 2 {
        assert!(remaining >= retry_limit);
        assert!(retry_result.is_ok(), "{retry_result:?}");
        let gas = retry_result.nexus_fee_receipt().unwrap().schedule.gas_used;
        assert!(gas > 0 && gas <= WORK);
        (3, gas, 1 + gas)
    } else {
        assert_eq!(remaining + 1, retry_limit);
        assert_eq!(
            retry_result.baseline().unwrap().as_ref().unwrap_err(),
            &TransactionRejectionReason::Validation(ValidationFail::NotPermitted(format!(
                "fee balance `{receiver}` for authority `{}` is insufficient: requires {retry_limit}, available {remaining}",
                *ALICE_ID
            )))
        );
        assert!(retry_result.nexus_fee_receipt().is_none());
        (0, 0, 0)
    };
    assert_eq!(block.gas_used_in_block, first_gas + retry_gas);
    assert_eq!(
        block.world.assets().get(&sender).unwrap().0,
        Quantity::from(INVENTORY - paid)
    );
    assert_eq!(
        block.world.assets().get(&receiver).unwrap().0,
        Quantity::from(remaining + paid - retry_fee)
    );
    assert_eq!(
        block
            .world
            .asset_definition(&asset)
            .unwrap()
            .total_quantity(),
        &Quantity::from(INVENTORY + remaining - retry_fee)
    );
}

#[test]
fn charged_exhaustion_leaves_only_the_actual_fee_unavailable_for_retry() {
    let _guard = crate::status::operator_status_test_guard();
    // Two signed caps, then exactly the first burn plus the second cap, then one short.
    for shortfall in 0..=2 {
        charged_retry("pay", shortfall);
    }
}

#[test]
fn rejected_transfer_batch_and_retry_burn_twice_but_pay_once() {
    let _guard = crate::status::operator_status_test_guard();
    charged_retry("fail", 0);
}
