//! Compiled fixed-argument scheduled callbacks through the real output owner.
//!
//! These are component execution and trigger-storage recovery tests. They do
//! not claim a validator process restart, certified public route or BOI release.

use super::*;
use crate::smartcontracts::isi::triggers::{
    set::{Set, SetDto},
    specialized::TimeTriggerRetryState,
};
use iroha_data_model::{
    events::time::Schedule,
    permission::Permission,
    smart_contract::{ContractAddress, ContractArtifactId},
    transaction::{
        ExecutableBatchItem,
        executable::{ContractArgumentRecord, ContractInvocation},
    },
    trigger::action::TimeTriggerRetryPolicy,
};
use iroha_model_base::{
    state_path::StatePath,
    topology::{DataSpaceId, LaneId},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

fn permission(address: &ContractAddress, name: &str) -> Permission {
    iroha_executor_data_model::permission::smart_contract::CanUseContractPermission {
        contract: address.clone(),
        permission: name.parse().unwrap(),
    }
    .into()
}

fn source_at(state: &State, time_ms: u64) -> SignedBlock {
    let parent = state.view().latest_block().unwrap().unwrap();
    source_after(state, &parent, time_ms, plain_network())
}

fn source_after(
    state: &State,
    parent: &SignedBlock,
    time_ms: u64,
    instructions: Vec<InstructionBox>,
) -> SignedBlock {
    let header = BlockHeader::new(
        NonZeroU64::new(parent.header().height().get() + 1).unwrap(),
        Some(parent.hash()),
        None,
        time_ms,
        0,
    );
    let mut transaction = TransactionBuilder::new(
        state.network_id,
        ALICE_ID.clone(),
        FeePaymentIntent::authority(vec![], None),
    );
    transaction.set_creation_time(Duration::from_millis(time_ms - 1));
    let signed = transaction
        .with_instructions(instructions)
        .sign(ALICE_KEYPAIR.private_key());
    let mut builder = BlockBuilder::new(header);
    builder.set_execution_context(Some(
        iroha_data_model::block::BlockExecutionContextBundle::new(vec![
            iroha_data_model::block::ExternalExecutionContext::new(
                signed.hash_as_entrypoint(),
                LaneId::SINGLE,
                DataSpaceId::UNIVERSAL,
            ),
        ]),
    ));
    builder.push_transaction(signed);
    builder.build_with_signature(0, ALICE_KEYPAIR.private_key())
}

fn compiled_fixture() -> (State, SignedBlock, ContractAddress, Permission) {
    let signing = crate::manifest_signing_test_support::ManifestSigningFixture::new();
    let (program, manifest) = kotodama_lang::compiler::Compiler::new()
        .compile_source_with_manifest(
            r"
seiyaku ScheduledFixture {
    permission Run;
    permission RetryRun;
    error enum JobError { Refused = 1, }
    state StateMap<int, int> Applied;
    kotoage fn run(int job) authorize(Run) {
        Applied[job] = Applied.get(job).unwrap_or(0) + 1;
    }
    kotoage fn retry_run(int job) authorize(RetryRun) {
        Applied[job] = Applied.get(job).unwrap_or(0) + 1;
    }
    kotoage fn reject(int job) authorize(Run) {
        Applied[job] = 99;
        require(false, JobError::Refused);
    }
}
",
        )
        .expect("compile current native callback fixture");
    let code_hash = ivm::contract_code_hash(&program);
    let (state, source) = fixture(1_048_576, 3, vec![], plain_network());
    let address = ContractAddress::derive(
        state.network_id_ref(),
        &ALICE_ID,
        97,
        DataSpaceId::UNIVERSAL,
    )
    .unwrap();
    let retry_permission = permission(&address, "RetryRun");
    let due_ms = output_fixture_parent_time(&state) + 1;
    let mut triggers = Vec::new();
    for (id, entrypoint, job) in [
        ("a_retry", "retry_run", "1"),
        ("b_refused", "reject", "2"),
        ("z_ready", "run", "3"),
    ] {
        let descriptor = manifest
            .entrypoints
            .as_ref()
            .unwrap()
            .iter()
            .find(|entry| entry.name == entrypoint)
            .unwrap();
        let encoded = ivm_abi::arguments::encode_argument_record_from_json(
            descriptor.argument_schema.as_ref().unwrap(),
            &Json::new(norito::json!({"job": job})),
        )
        .unwrap();
        let call = ContractInvocation {
            contract_address: address.clone(),
            expected_code_hash: code_hash,
            entrypoint: entrypoint.into(),
            arguments: Some(ContractArgumentRecord::try_new(encoded).unwrap()),
        };
        let action = Action::new(
            Executable::Batch(vec![ExecutableBatchItem::ContractCall(call)].into()),
            Repeats::Exactly(1),
            ALICE_ID.clone(),
            TimeEventFilter::new(ExecutionTime::Schedule(
                Schedule::starting_at(Duration::from_millis(due_ms))
                    .with_period(Duration::from_millis(5)),
            )),
        )
        .unwrap()
        .with_retry_policy(TimeTriggerRetryPolicy {
            max_retries: NonZeroU32::new(1).unwrap(),
            retry_after_ms: NonZeroU64::new(5).unwrap(),
        })
        .unwrap();
        triggers.push(Trigger::new(id.parse().unwrap(), action));
    }
    {
        let (mut setup, _recording) = output_fixture_setup(&state);
        let mut transaction = setup.transaction_for_callback_testing();
        let artifact = ContractArtifactId::new(DataSpaceId::UNIVERSAL, code_hash);
        transaction.world.contract_code.insert(artifact, program);
        transaction.world.contract_manifests.insert(
            artifact,
            manifest
                .try_signed(signing.context(), signing.max_frame_bytes(), &ALICE_KEYPAIR)
                .unwrap(),
        );
        // The active binding materializes its controllerless protocol account.
        transaction
            .world
            .bind_active_contract_subject_for_testing(address.clone(), code_hash);
        let subject = address.subject_id();
        assert!(transaction.world.account(&subject).is_ok());
        assert!(transaction.world.account_controller(&subject).is_none());
        let mut permissions = transaction
            .world
            .account_permissions
            .get(&ALICE_ID)
            .cloned()
            .unwrap_or_default();
        permissions.insert(permission(&address, "Run"));
        permissions.insert(retry_permission.clone());
        transaction
            .world
            .account_permissions
            .insert(ALICE_ID.clone(), permissions.clone());
        for trigger in triggers {
            Register::trigger(trigger)
                .execute(&ALICE_ID, &mut transaction)
                .unwrap();
        }
        // Permissions are rechecked at firing; registration does not grant a
        // lasting exception. Only the independent retry job loses its role.
        permissions.remove(&retry_permission);
        transaction
            .world
            .account_permissions
            .insert(ALICE_ID.clone(), permissions);
        transaction.apply_callback_for_testing().unwrap();
        setup.commit_world_overlay_for_testing().unwrap();
    }
    (state, source, address, retry_permission)
}

fn run_and_capture(state: &State, source: &SignedBlock) -> Vec<(String, bool)> {
    let (mut block, recording) = recorded_component_block(state, source.header());
    block.reserve_ordinary_execution_outputs(source).unwrap();
    block
        .produce_ordinary_execution_outputs(source, |producer| {
            execute_network(producer)?;
            producer.execute_scheduled_time_outputs()
        })
        .unwrap();
    let statuses = retained(&block)
        .rows
        .iter()
        .filter_map(|row| {
            if let ExecutionOutputV1::Time(output) = row {
                Some((
                    output.invocation.trigger.trigger_id.to_string(),
                    output.result.is_ok(),
                ))
            } else {
                None
            }
        })
        .collect();
    drop(recording);
    // Explicit component overlay publication, not consensus/finality.
    block.commit_world_overlay_for_testing().unwrap();
    statuses
}

fn encoded_state_int(value: i128) -> Vec<u8> {
    use ivm_abi::state_value::{
        StateValueAtomV1, StateValueRecordV1, state_value_schema_for_embedded_type_v1,
        state_value_schema_hash_v1,
    };

    let schema = state_value_schema_for_embedded_type_v1(&ivm::EmbeddedStateType::Int)
        .expect("fixture Int state schema");
    let schema_bytes = norito::encode_canonical(&schema).unwrap();
    let envelope =
        ivm_abi::numeric_tlv::encode_int(&iroha_primitives::bigint::BigInt::from_i128(value))
            .unwrap();
    norito::encode_canonical(&StateValueRecordV1 {
        schema_hash: state_value_schema_hash_v1(&schema_bytes),
        atoms: vec![StateValueAtomV1::Pointer(envelope)],
    })
    .unwrap()
}

fn assert_applied_state(state: &State, address: &ContractAddress, expected: &[(i128, i128)]) {
    let scope = hex::encode(iroha_crypto::Hash::new(address.to_string().as_bytes()).as_ref());
    let prefix = format!("sc/{scope}/");
    let path = |job| -> StatePath {
        let logical = ivm::host::canonical_state_map_path(
            &"Applied".parse().unwrap(),
            &encoded_state_int(job),
        )
        .unwrap();
        format!("{prefix}{logical}").parse().unwrap()
    };
    let view = state.view();
    let stored = view.world.smart_contract_state();
    assert!(
        stored.get(&path(2)).is_none(),
        "the rejected callback's Applied[2] = 99 must always roll back"
    );
    let actual: BTreeMap<_, _> = stored
        .iter()
        .filter(|(key, _)| key.as_ref().starts_with(&prefix))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    let expected: BTreeMap<_, _> = expected
        .iter()
        .map(|&(job, value)| (path(job), encoded_state_int(value)))
        .collect();
    assert_eq!(
        actual, expected,
        "the exact contract namespace must contain only successful fixed-argument writes"
    );
}

#[test]
fn scheduled_batch_fixed_arguments_isolate_rejections_and_rollback_callback_state() {
    let (state, source, address, _) = compiled_fixture();
    assert_applied_state(&state, &address, &[]);
    assert_eq!(
        run_and_capture(&state, &source),
        vec![
            ("a_retry".into(), false),
            ("b_refused".into(), false),
            ("z_ready".into(), true),
        ]
    );
    assert_applied_state(&state, &address, &[(3, 1)]);
    let view = state.view();
    assert!(
        view.world
            .triggers()
            .ids()
            .get(&"z_ready".parse().unwrap())
            .is_none()
    );
    for id in ["a_retry", "b_refused"] {
        let action = view
            .world
            .triggers()
            .time_triggers()
            .get(&id.parse().unwrap())
            .unwrap();
        assert_eq!(action.repeats, Repeats::Exactly(1));
        assert_eq!(
            action.retry_state,
            Some(TimeTriggerRetryState {
                retries_used: 1,
                next_retry_at_ms: u64::try_from(source.header().creation_time().as_millis())
                    .unwrap()
                    + 5,
            })
        );
    }
}

#[test]
fn scheduled_callback_retry_survives_trigger_snapshot_and_executes_once_after_role_restore() {
    let (mut state, source, address, retry_permission) = compiled_fixture();
    assert_applied_state(&state, &address, &[]);
    run_and_capture(&state, &source);
    assert_applied_state(&state, &address, &[(3, 1)]);
    let saved = SetDto::from(&state.world.triggers).encode().unwrap();
    state.world.triggers = Set::try_from(SetDto::decode(&saved).unwrap()).unwrap();
    assert_applied_state(&state, &address, &[(3, 1)]);
    {
        let (mut setup, _recording) = output_fixture_setup(&state);
        let mut transaction = setup.transaction_for_callback_testing();
        let mut permissions = transaction
            .world
            .account_permissions
            .get(&ALICE_ID)
            .cloned()
            .unwrap_or_else(BTreeSet::new);
        permissions.insert(retry_permission);
        transaction
            .world
            .account_permissions
            .insert(ALICE_ID.clone(), permissions);
        transaction.apply_callback_for_testing().unwrap();
        setup.commit_world_overlay_for_testing().unwrap();
    }
    let first_ms = u64::try_from(source.header().creation_time().as_millis()).unwrap();
    let before_retry = source_at(&state, first_ms + 4);
    assert!(
        run_and_capture(&state, &before_retry).is_empty(),
        "no early retry after rehydration"
    );
    assert_applied_state(&state, &address, &[(3, 1)]);
    let due_retry = source_at(&state, first_ms + 6);
    assert_eq!(
        run_and_capture(&state, &due_retry),
        vec![("a_retry".into(), true), ("b_refused".into(), false),]
    );
    assert_applied_state(&state, &address, &[(1, 1), (3, 1)]);
    {
        let view = state.view();
        assert!(
            view.world
                .triggers()
                .ids()
                .get(&"a_retry".parse().unwrap())
                .is_none()
        );
        assert!(
            view.world
                .triggers()
                .ids()
                .get(&"b_refused".parse().unwrap())
                .is_none(),
            "the permanently rejected job exhausts its own bounded retry budget"
        );
    }
    let later = source_at(&state, first_ms + 20);
    assert!(run_and_capture(&state, &later).is_empty());
    assert_applied_state(&state, &address, &[(1, 1), (3, 1)]);
}

#[test]
fn subscription_scheduled_retry_uses_selected_profile_and_replaces_only_its_own_trigger() {
    run_scheduled_subscription(BillingScenario::ArrearsWithStaleCancellation);
}

#[test]
fn subscription_advance_cancellation_retains_paid_period_until_cutoff() {
    run_scheduled_subscription(BillingScenario::AdvancePaid);
}

#[test]
fn subscription_advance_cancellation_allows_funded_retry_before_cutoff() {
    run_scheduled_subscription(BillingScenario::AdvanceRetried);
}

#[test]
fn subscription_advance_cancellation_skips_expired_first_charge() {
    run_scheduled_subscription(BillingScenario::DelayedFirstCharge);
}

#[test]
fn subscription_advance_cancellation_skips_retry_at_and_after_cutoff() {
    for delay_ms in [0, 1] {
        run_scheduled_subscription(BillingScenario::DelayedRetry { delay_ms });
    }
}

#[test]
fn subscription_arrears_cancellation_collects_the_completed_period_once() {
    run_scheduled_subscription(BillingScenario::ArrearsPaid);
}

#[derive(Clone, Copy)]
enum BillingScenario {
    ArrearsPaid,
    ArrearsWithStaleCancellation,
    AdvancePaid,
    AdvanceRetried,
    DelayedFirstCharge,
    DelayedRetry { delay_ms: u64 },
}

#[allow(clippy::too_many_lines)]
fn run_scheduled_subscription(scenario: BillingScenario) {
    use crate::smartcontracts::ivm::subscription_billing as billing;
    use iroha_data_model::{
        ValidationFail,
        asset::{AssetBalancePolicy, AssetDefinition, AssetDefinitionId, AssetId},
        domain::Domain,
        isi::Mint,
        nft::{Nft, NftId},
        runtime::lifecycle::SelectionTransitionV1,
        subscription::{
            SUBSCRIPTION_INVOICE_METADATA_KEY, SUBSCRIPTION_METADATA_KEY,
            SUBSCRIPTION_PLAN_METADATA_KEY, SUBSCRIPTION_TRIGGER_REF_METADATA_KEY, prelude::*,
        },
        transaction::error::TransactionRejectionReason,
    };
    use iroha_model_base::{domain::DomainId, metadata::Metadata};
    use iroha_primitives::numeric::Quantity;
    use iroha_test_samples::BOB_ID;

    let (mut state, _) = fixture(1_048_576, 1, vec![], plain_network());
    let due = output_fixture_parent_time(&state) + 10_000;
    let cancelling = !matches!(scenario, BillingScenario::ArrearsWithStaleCancellation);
    let advance = cancelling && !matches!(scenario, BillingScenario::ArrearsPaid);
    let delayed_first = matches!(scenario, BillingScenario::DelayedFirstCharge);
    let funded = delayed_first
        || matches!(
            scenario,
            BillingScenario::AdvancePaid | BillingScenario::ArrearsPaid
        );
    let (start, end, bill_for) = if advance {
        (due, due + 1_000, SubscriptionBillFor::NextPeriod)
    } else {
        (due - 1_000, due, SubscriptionBillFor::PreviousPeriod)
    };
    let first = source_at(&state, if delayed_first { end + 1 } else { due + 1 });
    let wake = due + 501;
    let domain = DomainId::try_new("renewals", "universal").unwrap();
    let asset = AssetDefinitionId::derive_from_components(domain.clone(), "cash".parse().unwrap());
    let plan_id =
        AssetDefinitionId::derive_from_components(domain.clone(), "membership".parse().unwrap());
    let plan = SubscriptionPlan {
        provider: BOB_ID.clone(),
        billing: SubscriptionBilling {
            cadence: SubscriptionCadence::FixedPeriod(SubscriptionFixedPeriodCadence {
                period_ms: 1_000,
            }),
            bill_for,
            retry_backoff_ms: 500,
            max_failures: 3,
            grace_ms: 0,
        },
        pricing: SubscriptionPricing::Fixed(SubscriptionFixedPricing {
            asset_definition: asset.clone(),
            amount: Quantity::from(120_u32),
        }),
    };
    let nft: NftId = "sub$renewals.universal".parse().unwrap();
    let mut row = SubscriptionState {
        plan_id: plan_id.clone(),
        provider: BOB_ID.clone(),
        subscriber: ALICE_ID.clone(),
        current_period_start_ms: start,
        current_period_end_ms: end,
        next_charge_ms: due,
        status: SubscriptionStatus::Active,
        failure_count: 0,
        cancel_at_period_end: cancelling,
        cancel_at_ms: cancelling.then_some(end),
        usage_accumulated: BTreeMap::new(),
        billing_trigger_id: "pending".parse().unwrap(),
    };
    let initial_id = billing::trigger_id(&nft, &row, &plan, due).unwrap();
    row.billing_trigger_id = initial_id.clone();
    let row_key: Name = SUBSCRIPTION_METADATA_KEY.parse().unwrap();
    let invoice_key: Name = SUBSCRIPTION_INVOICE_METADATA_KEY.parse().unwrap();
    let failed = SubscriptionInvoice {
        subscription_nft_id: nft.clone(),
        period_start_ms: start,
        period_end_ms: end,
        attempted_at_ms: due + 1,
        amount: Quantity::from(120_u32),
        asset_definition: asset.clone(),
        status: SubscriptionInvoiceStatus::Failed,
        tx_hash: None,
    };
    {
        let (mut setup, _recording) = output_fixture_setup(&state);
        let mut tx = setup.transaction_for_callback_testing();
        Register::account(Account::new(BOB_ID.clone()))
            .execute(&ALICE_ID, &mut tx)
            .unwrap();
        crate::state::tests::seed_trigger_domain_name_lease(&mut tx, &ALICE_ID, &domain);
        Register::domain(Domain::new(domain))
            .execute(&ALICE_ID, &mut tx)
            .unwrap();
        Register::asset_definition(AssetDefinition::numeric(
            asset.clone(),
            "cash".to_owned(),
            AssetBalancePolicy::Global,
            None,
        ))
        .execute(&ALICE_ID, &mut tx)
        .unwrap();
        Register::asset_definition(AssetDefinition::numeric(
            plan_id.clone(),
            "membership".to_owned(),
            AssetBalancePolicy::Global,
            None,
        ))
        .execute(&BOB_ID, &mut tx)
        .unwrap();
        SetKeyValue::asset_definition(
            plan_id,
            SUBSCRIPTION_PLAN_METADATA_KEY.parse().unwrap(),
            Json::new(plan.clone()),
        )
        .execute(&BOB_ID, &mut tx)
        .unwrap();
        Mint::asset_quantity(
            Quantity::from(if funded { 240_u32 } else { 50 }),
            AssetId::of(asset.clone(), ALICE_ID.clone()),
        )
        .execute(&ALICE_ID, &mut tx)
        .unwrap();
        let mut metadata = Metadata::default();
        metadata.insert(row_key.clone(), Json::new(row.clone()));
        Register::nft(Nft::new(nft.clone(), metadata))
            .execute(&ALICE_ID, &mut tx)
            .unwrap();
        let mut reference = Metadata::default();
        reference.insert(
            SUBSCRIPTION_TRIGGER_REF_METADATA_KEY.parse().unwrap(),
            Json::new(SubscriptionTriggerRef {
                subscription_nft_id: nft.clone(),
            }),
        );
        let trigger = Trigger::new(
            initial_id.clone(),
            Action::new(
                Executable::Ivm(billing::executable()),
                Repeats::Exactly(1),
                ALICE_ID.clone(),
                TimeEventFilter(ExecutionTime::Schedule(Schedule {
                    start_ms: due,
                    period_ms: None,
                })),
            )
            .unwrap()
            .with_metadata(reference),
        );
        assert!(!billing::selected(&tx.world));
        assert!(
            Register::trigger(trigger.clone())
                .execute(&ALICE_ID, &mut tx)
                .is_err()
        );
        let descriptor = billing::definition();
        let profile = descriptor.id().unwrap();
        let module = ivm::syscalls::SUBSCRIPTION_BILLING_HOST_PROFILE;
        assert!(
            crate::runtime::draftable_modules()
                .unwrap()
                .contains(&module)
        );
        let change =
            crate::runtime::draft_addition(&tx.world, state.network_id, module, 2, [0x51; 32])
                .unwrap();
        assert_eq!(
            change.transitions,
            vec![SelectionTransitionV1::Activate(profile)]
        );
        tx.world
            .apply_runtime_change_set_for_testing(&change)
            .unwrap();
        assert!(
            crate::runtime::draft_addition(&tx.world, state.network_id, module, 3, [0x51; 32])
                .is_err()
        );
        assert!(billing::selected(&tx.world));
        assert!(
            Register::trigger(trigger.clone())
                .execute(&BOB_ID, &mut tx)
                .is_err()
        );
        Register::trigger(trigger)
            .execute(&ALICE_ID, &mut tx)
            .unwrap();
        tx.apply_callback_for_testing().unwrap();
        setup.commit_world_overlay_for_testing().unwrap();
    }
    // An insufficient balance must produce a successful callback with a
    // failed invoice. Only the callback can write the pending row and retry.
    let run_bill = |state: &State, source: &SignedBlock, trigger: &TriggerId| {
        let (mut block, recording) = recorded_component_block(state, source.header());
        block.reserve_ordinary_execution_outputs(source).unwrap();
        block
            .produce_ordinary_execution_outputs(source, |producer| {
                execute_network(producer)?;
                producer.execute_scheduled_time_outputs()
            })
            .unwrap();
        assert_eq!(
            retained(&block).rows.len(),
            2,
            "one Network and one Time output"
        );
        let output = time_row(&block);
        assert_eq!(&output.invocation.trigger.trigger_id, trigger);
        assert!(
            output.result.is_ok(),
            "scheduled invoice failed: {:?}",
            output.result
        );
        if source.header().height() == first.header().height()
            || (advance && source.header().creation_time() < Duration::from_millis(end))
        {
            // World-only publication skips native schedule advancement. Retain
            // the original epoch and caps at H2-H4 for the H3 policy check.
            crate::state::tests::seed_trigger_component_window(&mut block)
                .expect("same signed epoch covers the cancellation and its successor");
        }
        drop(recording);
        block.commit_world_overlay_for_testing().unwrap();
    };
    run_bill(&state, &first, &initial_id);
    let stored = SetDto::from(&state.world.triggers).encode().unwrap();
    state.world.triggers = Set::try_from(SetDto::decode(&stored).unwrap()).unwrap();
    let payer = AssetId::of(asset.clone(), ALICE_ID.clone());
    // A delayed block can arrive after the entire advance period. Preserve
    // the prior invoice, if any, and consume the one-shot without a debit.
    let check_expired = |mut expected: SubscriptionState, prior: Option<&SubscriptionInvoice>| {
        let view = state.view();
        let world = view.world();
        let content = &world.nfts().get(&nft).unwrap().content;
        expected.status = SubscriptionStatus::Canceled;
        expected.cancel_at_period_end = false;
        expected.cancel_at_ms = None;
        assert_eq!(
            world.asset(&payer).unwrap().value().as_ref(),
            &Quantity::from(240_u32)
        );
        assert!(
            world
                .assets()
                .get(&AssetId::of(asset.clone(), BOB_ID.clone()))
                .is_none()
        );
        assert_eq!(world.settlement_receipts.iter().count(), 0);
        assert_eq!(
            content.get(&invoice_key),
            prior.cloned().map(Json::new).as_ref()
        );
        assert_eq!(content.get(&row_key), Some(&Json::new(expected.clone())));
        assert!(
            world
                .triggers()
                .time_triggers()
                .get(&expected.billing_trigger_id)
                .is_none()
        );
    };
    if delayed_first {
        check_expired(row, None);
        return;
    }
    // Schedule cancellation before the first advance bill. Fund two periods
    // so a second debit would succeed if the cutoff check were missing.
    let check_cutoff = |paid: &SignedBlock, paid_at: u64| {
        let mut expected = row.clone();
        expected.next_charge_ms = due + 1_000;
        let invoice = SubscriptionInvoice {
            attempted_at_ms: paid_at,
            status: SubscriptionInvoiceStatus::Paid,
            ..failed.clone()
        };
        let check_payment = |expected: &SubscriptionState| {
            let view = state.view();
            let world = view.world();
            let content = &world.nfts().get(&nft).unwrap().content;
            let current = content
                .get(&row_key)
                .unwrap()
                .try_into_any_norito::<SubscriptionState>()
                .unwrap();
            assert_eq!(&current, expected);
            assert_eq!(content.get(&invoice_key), Some(&Json::new(invoice.clone())));
            for account in [ALICE_ID.clone(), BOB_ID.clone()] {
                let id = AssetId::of(asset.clone(), account);
                assert_eq!(
                    world.asset(&id).unwrap().value().as_ref(),
                    &Quantity::from(120_u32)
                );
            }
            let mut receipts = world.settlement_receipts.iter();
            let (_, receipt) = receipts.next().unwrap();
            assert!(receipts.next().is_none());
            assert_eq!(receipt.block_hash, paid.header().hash());
            assert_eq!(receipt.executed_at_ms, paid_at);
        };
        if advance {
            expected.billing_trigger_id = billing::trigger_id(&nft, &expected, &plan, end).unwrap();
            check_payment(&expected);
            {
                let view = state.view();
                let triggers = view.world().triggers().time_triggers();
                let successor = triggers.get(&expected.billing_trigger_id).unwrap();
                assert_eq!(successor.repeats, Repeats::Exactly(1));
                assert_eq!(
                    successor.filter,
                    TimeEventFilter(ExecutionTime::Schedule(Schedule {
                        start_ms: end,
                        period_ms: None,
                    }))
                );
            }
            let cutoff = source_after(&state, paid, end + 1, plain_network());
            run_bill(&state, &cutoff, &expected.billing_trigger_id);
        } else {
            // The charge just settled the completed period in arrears.
            // The original one-shot closes without a successor.
            expected.current_period_start_ms = due;
            expected.current_period_end_ms = due + 1_000;
        }
        expected.status = SubscriptionStatus::Canceled;
        expected.cancel_at_period_end = false;
        expected.cancel_at_ms = None;
        check_payment(&expected);
        assert!(
            state
                .view()
                .world()
                .triggers()
                .time_triggers()
                .get(&expected.billing_trigger_id)
                .is_none()
        );
    };
    if funded {
        check_cutoff(&first, due + 1);
        return;
    }
    let (pending, original_content) = {
        let view = state.view();
        let world = view.world();
        let content = &world.nfts().get(&nft).unwrap().content;
        let pending = content
            .get(&row_key)
            .unwrap()
            .try_into_any_norito::<SubscriptionState>()
            .unwrap();
        assert_eq!(
            content
                .get(&invoice_key)
                .unwrap()
                .try_into_any_norito::<SubscriptionInvoice>()
                .unwrap(),
            failed
        );
        let mut expected = row.clone();
        expected.status = SubscriptionStatus::PastDue;
        expected.failure_count = 1;
        expected.billing_trigger_id = billing::trigger_id(&nft, &expected, &plan, wake).unwrap();
        assert_eq!(pending, expected);
        assert_eq!(
            world.asset(&payer).unwrap().value().as_ref(),
            &Quantity::from(50_u32)
        );
        let provider = AssetId::of(asset.clone(), BOB_ID.clone());
        assert!(world.assets().get(&provider).is_none());
        assert_eq!(world.settlement_receipts.iter().count(), 0);
        let triggers = world.triggers().time_triggers();
        assert!(triggers.get(&initial_id).is_none());
        let retry = triggers.get(&pending.billing_trigger_id).unwrap();
        assert_eq!(retry.repeats, Repeats::Exactly(1));
        assert_eq!(
            retry.filter,
            TimeEventFilter(ExecutionTime::Schedule(Schedule {
                start_ms: wake,
                period_ms: None,
            }))
        );
        (pending, content.clone())
    };

    if advance {
        let retry_at = match scenario {
            BillingScenario::DelayedRetry { delay_ms } => end + delay_ms,
            _ => wake + 1,
        };
        let retry = source_after(
            &state,
            &first,
            retry_at,
            vec![Mint::asset_quantity(Quantity::from(190_u32), payer.clone()).into()],
        );
        run_bill(&state, &retry, &pending.billing_trigger_id);
        if retry_at >= end {
            check_expired(pending, Some(&failed));
        } else {
            check_cutoff(&retry, retry_at);
        }
        return;
    }

    // Both signed requests start from the same post-callback World. Discard
    // the fresh cancellation control and publish only the stale attempt.
    let cancel = |snapshot: &SubscriptionState| {
        let mut cancelled = snapshot.clone();
        cancelled.cancel_at_period_end = true;
        cancelled.cancel_at_ms = Some(snapshot.current_period_end_ms);
        let source = source_after(
            &state,
            &first,
            due + 2,
            vec![
                SetKeyValue::nft(nft.clone(), row_key.clone(), Json::new(cancelled.clone())).into(),
                SetKeyValue::trigger(
                    snapshot.billing_trigger_id.clone(),
                    SUBSCRIPTION_TRIGGER_REF_METADATA_KEY.parse().unwrap(),
                    Json::new(SubscriptionTriggerRef {
                        subscription_nft_id: nft.clone(),
                    }),
                )
                .into(),
            ],
        );
        let (mut block, recording) = state
            .block_with_recorded_pristine_carrier_stage(
                &source,
                |block| {
                    crate::smartcontracts::ivm::active_host_abi_hashes(&block.world)
                        .map(|_| ())
                        .map_err(|error| error.to_string())
                },
                |error| error,
            )
            .unwrap();
        block.reserve_ordinary_execution_outputs(&source).unwrap();
        block
            .produce_ordinary_execution_outputs(&source, |producer| {
                producer.execute_network_sources(None)?;
                producer.execute_scheduled_time_outputs()
            })
            .unwrap();
        let [ExecutionOutputV1::Network(output)] = retained(&block).rows.as_slice() else {
            panic!("expected only the signed cancellation before the retry is due");
        };
        let content = &block.world.nfts().get(&nft).unwrap().content;
        if snapshot.billing_trigger_id == initial_id {
            // The second instruction references the spent trigger. Its
            // ownership check must roll back the preceding NFT write.
            let Err(TransactionRejectionReason::Validation(ValidationFail::NotPermitted(message))) =
                output.result.as_ref()
            else {
                panic!("expected stale trigger rejection, got {:?}", output.result);
            };
            assert_eq!(
                message,
                &format!("permission references unknown trigger `{initial_id}`")
            );
            assert_eq!(
                content, &original_content,
                "retain the pending row and failed invoice"
            );
            crate::state::tests::seed_trigger_component_window(&mut block)
                .expect("same signed epoch covers H3-H5");
            drop(recording);
            block.commit_world_overlay_for_testing().unwrap();
        } else {
            assert!(output.result.is_ok(), "{:?}", output.result);
            let mut expected = original_content.clone();
            expected.insert(row_key.clone(), Json::new(cancelled));
            assert_eq!(content, &expected);
        }
        source
    };
    drop(cancel(&pending));
    let stale = cancel(&row);
    assert_eq!(
        state.view().world().nfts().get(&nft).unwrap().content,
        original_content,
        "publishing the rejected request must preserve the row and invoice"
    );
    let id = pending.billing_trigger_id;

    // Overlay publication leaves Kura at the fixture parent. Chain the
    // component sources explicitly so the replacement predates this block.
    // Its Network phase funds the subscriber before the Time phase runs.
    let source = source_after(
        &state,
        &stale,
        wake + 1,
        vec![Mint::asset_quantity(Quantity::from(190_u32), payer).into()],
    );
    run_bill(&state, &source, &id);
    let view = state.view();
    let world = view.world();
    let content = &world.nfts().get(&nft).unwrap().content;
    let updated = content
        .get(&row_key)
        .unwrap()
        .try_into_any_norito::<SubscriptionState>()
        .unwrap();
    let invoice = content
        .get(&invoice_key)
        .unwrap()
        .try_into_any_norito::<SubscriptionInvoice>()
        .unwrap();
    assert_eq!(
        invoice,
        SubscriptionInvoice {
            attempted_at_ms: wake + 1,
            status: SubscriptionInvoiceStatus::Paid,
            ..failed
        }
    );
    assert_eq!(updated.current_period_start_ms, due);
    assert_eq!(updated.current_period_end_ms, due + 1_000);
    assert_eq!(updated.next_charge_ms, due + 1_000);
    let mut receipts = world.settlement_receipts.iter();
    let (_, receipt) = receipts.next().expect("one funded settlement");
    assert!(receipts.next().is_none());
    assert_eq!(receipt.authority, *ALICE_ID);
    assert_eq!(receipt.block_height, source.header().height().get());
    assert_eq!(receipt.block_hash, source.header().hash());
    assert_eq!(receipt.executed_at_ms, wake + 1);
    assert_eq!(updated.failure_count, 0);
    assert_eq!(updated.status, SubscriptionStatus::Active);
    assert!(!updated.cancel_at_period_end);
    assert_eq!(updated.cancel_at_ms, None);
    assert_eq!(
        updated.billing_trigger_id,
        billing::trigger_id(&nft, &updated, &plan, due + 1_000).unwrap()
    );
    assert!(world.triggers().time_triggers().get(&id).is_none());
    let successor = world
        .triggers()
        .time_triggers()
        .get(&updated.billing_trigger_id)
        .unwrap();
    assert_eq!(successor.repeats, Repeats::Exactly(1));
    assert_eq!(
        successor.filter,
        TimeEventFilter(ExecutionTime::Schedule(Schedule {
            start_ms: due + 1_000,
            period_ms: None,
        }))
    );
    for account in [ALICE_ID.clone(), BOB_ID.clone()] {
        let asset_id = AssetId::of(asset.clone(), account);
        let balance = world.asset(&asset_id).unwrap();
        assert_eq!(balance.value().as_ref(), &Quantity::from(120_u32));
    }
}

#[test]
fn subscription_billing_requires_global_scope_and_defers_local_read_refusal() {
    use crate::{
        execution_attempt::ExecutionAttemptError,
        smartcontracts::ivm::subscription_billing::require_global_root,
        sumeragi::lanes::routing::test_support,
    };
    use iroha_data_model::block::consensus::SumeragiRootScope;
    let global = test_support::world(SumeragiRootScope::Global);
    let view = global.view();
    require_global_root(&view).unwrap();
    let refusing = norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, 64);
    let refusal = norito::with_decode_limits_scope(refusing, || require_global_root(&view));
    assert!(matches!(
        refusal,
        Err(ExecutionAttemptError::Deferred(reason)) if reason.decode_refusal().is_some()
    ));
    require_global_root(&view).unwrap();

    let parent = iroha_data_model::NetworkId::from_genesis_hash(
        iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::new(b"billing-parent")),
    );
    let private = test_support::world(SumeragiRootScope::Dataspace {
        parent_network_id: parent,
        dataspace_id: DataSpaceId::new(17),
    });
    let unbound = crate::state::World::new();
    for world in [&private, &unbound] {
        let view = world.view();
        assert!(matches!(
            require_global_root(&view),
            Err(ExecutionAttemptError::Rejected(_))
        ));
        let err = crate::runtime::draft_addition(
            &view,
            parent,
            ivm::syscalls::SUBSCRIPTION_BILLING_HOST_PROFILE,
            2,
            [0x51; 32],
        )
        .unwrap_err();
        assert!(err.to_string().contains("requires a committed global root"));
    }
}
