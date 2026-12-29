//! Integration tests covering settlement admission and overlay execution paths.
#![allow(clippy::all, clippy::pedantic, clippy::nursery, clippy::restriction)]
#![allow(clippy::unwrap_used)]

use std::str::FromStr as _;

use iroha_core::{
    kura::Kura,
    pipeline::overlay::TxOverlay,
    query::store::LiveQueryStore,
    state::{State, World, WorldReadOnly},
};
use iroha_data_model::{
    Registrable,
    account::Account,
    asset::{
        Asset, AssetDefinition,
        prelude::{AssetDefinitionId, AssetId},
    },
    block::BlockHeader,
    domain::{Domain, DomainId},
    isi::{
        Grant, InstructionBox,
        settlement::{
            DvpIsi, PvpIsi, SettlementAtomicity, SettlementExecutionOrder, SettlementId,
            SettlementLeg, SettlementPlan,
        },
    },
    metadata::Metadata,
    permission::Permission,
    prelude::{AccountId, NumericSpec, Quantity, ValidationFail},
};
use iroha_executor_data_model::permission::settlement::CanExecuteSettlement;
use iroha_test_samples::{ALICE_ID, BOB_ID};
use mv::storage::StorageReadOnly;
use nonzero_ext::nonzero;

fn settlement_state() -> (State, AssetDefinitionId, AssetDefinitionId) {
    settlement_state_with_balances(NumericSpec::default(), NumericSpec::default(), 10, 1_000)
}

fn settlement_state_with_payment_spec(
    payment_spec: NumericSpec,
) -> (State, AssetDefinitionId, AssetDefinitionId) {
    settlement_state_with_balances(NumericSpec::integer(), payment_spec, 5, 2)
}

fn settlement_state_with_balances(
    delivery_spec: NumericSpec,
    payment_spec: NumericSpec,
    delivery_balance: u32,
    payment_balance: u32,
) -> (State, AssetDefinitionId, AssetDefinitionId) {
    let domain_id: DomainId = DomainId::try_new("wonderland", "universal").unwrap();
    let domain = Domain::new(domain_id.clone()).build(&ALICE_ID);

    let alice = Account::new(ALICE_ID.clone()).build(&ALICE_ID);
    let bob = Account::new(BOB_ID.clone()).build(&ALICE_ID);

    let delivery_def_id: AssetDefinitionId = iroha_data_model::asset::AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").unwrap(),
        "bond".parse().unwrap(),
    );
    let payment_def_id: AssetDefinitionId = iroha_data_model::asset::AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").unwrap(),
        "usd".parse().unwrap(),
    );

    let delivery_def =
        AssetDefinition::new(delivery_def_id.clone(), delivery_spec).build(&ALICE_ID);
    let payment_def = AssetDefinition::new(payment_def_id.clone(), payment_spec).build(&ALICE_ID);

    let alice_delivery = Asset::new(
        AssetId::new(delivery_def_id.clone(), ALICE_ID.clone()),
        Quantity::from(delivery_balance),
    );
    let bob_payment = Asset::new(
        AssetId::new(payment_def_id.clone(), BOB_ID.clone()),
        Quantity::from(payment_balance),
    );

    let world = World::with_assets(
        [domain],
        [alice, bob],
        [delivery_def, payment_def],
        [alice_delivery, bob_payment],
        [],
    );

    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    let state = State::new_for_testing(world, kura, query);

    (state, delivery_def_id, payment_def_id)
}

fn apply_overlay(
    stx: &mut iroha_core::state::StateTransaction<'_, '_>,
    authority: &AccountId,
    instructions: Vec<InstructionBox>,
) -> Result<(), ValidationFail> {
    TxOverlay::from_instructions(instructions).apply(stx, authority)
}

fn asset_balance(
    stx: &iroha_core::state::StateTransaction<'_, '_>,
    definition: &AssetDefinitionId,
    account: &AccountId,
) -> Quantity {
    WorldReadOnly::assets(&stx.world)
        .get(&AssetId::new(definition.clone(), account.clone()))
        .map_or_else(Quantity::zero, |owned| owned.0.clone())
}

fn grant_exact_settlement_consent(
    stx: &mut iroha_core::state::StateTransaction<'_, '_>,
    debited_asset: AssetId,
    instruction_id: &SettlementId,
    intent_hash: iroha_data_model::prelude::Hash,
) {
    let permission = Permission::from(CanExecuteSettlement {
        debited_asset,
        settlement_id: instruction_id.clone(),
        intent_hash,
    });
    apply_overlay(
        stx,
        &BOB_ID,
        vec![InstructionBox::from(Grant::account_permission(
            permission,
            ALICE_ID.clone(),
        ))],
    )
    .expect("counterparty should grant exact settlement consent");
}

enum PartialCommitBalanceAssertion {
    FixedBalances,
    PreservePriorBalances,
}

fn assert_partial_commit_rejected(
    settlement_id: &str,
    atomicity: SettlementAtomicity,
    balance_assertion: PartialCommitBalanceAssertion,
) {
    let (state, delivery_definition, payment_definition) =
        settlement_state_with_payment_spec(NumericSpec::fractional(2));
    let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
    let mut block = state.block(header);
    let mut transaction = block.transaction();

    let prior_balances =
        if let PartialCommitBalanceAssertion::PreservePriorBalances = &balance_assertion {
            Some((
                asset_balance(&transaction, &delivery_definition, &ALICE_ID),
                asset_balance(&transaction, &delivery_definition, &BOB_ID),
                asset_balance(&transaction, &payment_definition, &BOB_ID),
            ))
        } else {
            None
        };
    let instruction = DvpIsi {
        settlement_id: settlement_id.parse().unwrap(),
        delivery_leg: SettlementLeg::new(
            delivery_definition.clone(),
            Quantity::from(5u32),
            ALICE_ID.clone(),
            BOB_ID.clone(),
        ),
        payment_leg: SettlementLeg::new(
            payment_definition.clone(),
            Quantity::from_str("1.001").expect("numeric"),
            BOB_ID.clone(),
            ALICE_ID.clone(),
        ),
        plan: SettlementPlan::new(SettlementExecutionOrder::DeliveryThenPayment, atomicity),
        metadata: Metadata::default(),
    };
    grant_exact_settlement_consent(
        &mut transaction,
        AssetId::new(payment_definition.clone(), BOB_ID.clone()),
        instruction.settlement_id(),
        instruction.intent_hash(),
    );

    let error = apply_overlay(
        &mut transaction,
        &ALICE_ID,
        vec![InstructionBox::from(instruction)],
    )
    .expect_err("partial-commit DvP must fail admission");
    match error {
        ValidationFail::InstructionFailed(execution_error)
            if execution_error.to_string().contains("AllOrNothing") => {}
        ValidationFail::InstructionFailed(execution_error) => {
            panic!("unexpected error: {execution_error:?}")
        }
        other => panic!("unexpected validation error: {other:?}"),
    }

    match balance_assertion {
        PartialCommitBalanceAssertion::FixedBalances => {
            assert_eq!(
                asset_balance(&transaction, &delivery_definition, &ALICE_ID),
                Quantity::from(5u32)
            );
            assert_eq!(
                asset_balance(&transaction, &delivery_definition, &BOB_ID),
                Quantity::zero()
            );
            assert_eq!(
                asset_balance(&transaction, &payment_definition, &ALICE_ID),
                Quantity::zero()
            );
            assert_eq!(
                asset_balance(&transaction, &payment_definition, &BOB_ID),
                Quantity::from(2u32)
            );
        }
        PartialCommitBalanceAssertion::PreservePriorBalances => {
            let (alice_delivery, bob_delivery, bob_cash) =
                prior_balances.expect("prior balances captured");
            assert_eq!(
                asset_balance(&transaction, &delivery_definition, &ALICE_ID),
                alice_delivery,
                "delivery leg should roll back",
            );
            assert_eq!(
                asset_balance(&transaction, &delivery_definition, &BOB_ID),
                bob_delivery,
                "buyer delivery balance should remain unchanged",
            );
            assert_eq!(
                asset_balance(&transaction, &payment_definition, &BOB_ID),
                bob_cash,
                "payer cash balance should stay intact",
            );
        }
    }
}

#[test]
fn dvp_overlay_rejects_underfunded_leg() {
    let (state, delivery_def_id, payment_def_id) = settlement_state();
    let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
    let mut block = state.block(header);
    let mut stx = block.transaction();

    let instruction = DvpIsi {
        settlement_id: "overlay_underfunded".parse().unwrap(),
        delivery_leg: SettlementLeg::new(
            delivery_def_id.clone(),
            Quantity::from(5u32),
            ALICE_ID.clone(),
            BOB_ID.clone(),
        ),
        payment_leg: SettlementLeg::new(
            payment_def_id.clone(),
            Quantity::from(2_000u32),
            BOB_ID.clone(),
            ALICE_ID.clone(),
        ),
        plan: SettlementPlan::new(
            SettlementExecutionOrder::PaymentThenDelivery,
            SettlementAtomicity::AllOrNothing,
        ),
        metadata: Metadata::default(),
    };
    grant_exact_settlement_consent(
        &mut stx,
        AssetId::new(payment_def_id.clone(), BOB_ID.clone()),
        instruction.settlement_id(),
        instruction.intent_hash(),
    );

    let err = apply_overlay(&mut stx, &ALICE_ID, vec![InstructionBox::from(instruction)])
        .expect_err("insufficient payment leg should fail admission");
    match err {
        ValidationFail::InstructionFailed(exec_err) => {
            let msg = exec_err.to_string();
            assert!(msg.contains("available"), "unexpected error message: {msg}");
        }
        other => panic!("unexpected validation error: {other:?}"),
    }
    // Ensure balances remain unchanged
    let alice_bond = AssetId::new(delivery_def_id, ALICE_ID.clone());
    let bob_cash = AssetId::new(payment_def_id, BOB_ID.clone());
    let alice_balance = WorldReadOnly::assets(&stx.world)
        .get(&alice_bond)
        .map_or_else(Quantity::zero, |owned| owned.0.clone());
    let bob_balance = WorldReadOnly::assets(&stx.world)
        .get(&bob_cash)
        .map_or_else(Quantity::zero, |owned| owned.0.clone());
    assert_eq!(alice_balance, Quantity::from(10u32));
    assert_eq!(bob_balance, Quantity::from(1_000u32));
}

#[test]
fn pvp_overlay_executes_when_funded() {
    let (state, primary_def_id, counter_def_id) = settlement_state();
    let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
    let mut block = state.block(header);
    let mut stx = block.transaction();

    let instruction = PvpIsi {
        settlement_id: "overlay_funded_fx".parse().unwrap(),
        primary_leg: SettlementLeg::new(
            primary_def_id.clone(),
            Quantity::from(5u32),
            ALICE_ID.clone(),
            BOB_ID.clone(),
        ),
        counter_leg: SettlementLeg::new(
            counter_def_id.clone(),
            Quantity::from(500u32),
            BOB_ID.clone(),
            ALICE_ID.clone(),
        ),
        plan: SettlementPlan::default(),
        metadata: Metadata::default(),
    };
    grant_exact_settlement_consent(
        &mut stx,
        AssetId::new(counter_def_id.clone(), BOB_ID.clone()),
        instruction.settlement_id(),
        instruction.intent_hash(),
    );

    apply_overlay(&mut stx, &ALICE_ID, vec![InstructionBox::from(instruction)])
        .expect("funded PvP overlay should succeed");

    assert_eq!(
        asset_balance(&stx, &primary_def_id, &ALICE_ID),
        Quantity::from(5u32)
    );
    assert_eq!(
        asset_balance(&stx, &primary_def_id, &BOB_ID),
        Quantity::from(5u32)
    );
    assert_eq!(
        asset_balance(&stx, &counter_def_id, &ALICE_ID),
        Quantity::from(500u32)
    );
    assert_eq!(
        asset_balance(&stx, &counter_def_id, &BOB_ID),
        Quantity::from(500u32)
    );
}

#[test]
fn dvp_overlay_rejects_commit_first_without_moving_assets() {
    assert_partial_commit_rejected(
        "overlay_commit_first",
        SettlementAtomicity::CommitFirstLeg,
        PartialCommitBalanceAssertion::FixedBalances,
    );
}

#[test]
fn dvp_overlay_rejects_commit_second_without_moving_assets() {
    assert_partial_commit_rejected(
        "overlay_commit_second",
        SettlementAtomicity::CommitSecondLeg,
        PartialCommitBalanceAssertion::PreservePriorBalances,
    );
}
