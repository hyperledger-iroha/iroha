//! Regression for a failed fixed invoice paid on its next wake.
use super::*;

#[test]
#[allow(clippy::too_many_lines)]
fn subscription_bill_funded_retry_preserves_the_nominal_period() {
    use crate::smartcontracts::ivm::subscription_billing as fixed;
    let nft_id: NftId = "sub-fail$subscriptions.universal".parse().unwrap();
    let provider = fixture_account_in_domain("acme", "commerce");
    let subscriber = fixture_account_in_domain("alice", "users");
    let plan_id: AssetDefinitionId =
        iroha_data_model::asset::AssetDefinitionId::derive_from_components(
            DomainId::try_new("commerce", "universal").unwrap(),
            "fixed_plan".parse().unwrap(),
        );
    let charge_asset_id: AssetDefinitionId =
        iroha_data_model::asset::AssetDefinitionId::derive_from_components(
            DomainId::try_new("pay", "universal").unwrap(),
            "usd".parse().unwrap(),
        );
    let period_ms = 1_000_u64;
    let scheduled_at_ms = 10_000_u64;
    let trigger_id: TriggerId = "sub-bill-fail".parse().unwrap();
    let amount = Quantity::from(120_u32);
    let retry_backoff_ms = 500_u64;
    let plan = SubscriptionPlan {
        provider: provider.clone(),
        billing: SubscriptionBilling {
            cadence: SubscriptionCadence::FixedPeriod(SubscriptionFixedPeriodCadence { period_ms }),
            bill_for: SubscriptionBillFor::PreviousPeriod,
            retry_backoff_ms,
            max_failures: 3,
            grace_ms: 0,
        },
        pricing: SubscriptionPricing::Fixed(SubscriptionFixedPricing {
            amount: amount.clone(),
            asset_definition: charge_asset_id.clone(),
        }),
    };
    let mut plan_def = AssetDefinition::new(
        plan_id.clone(),
        "fixed_plan".to_owned(),
        NumericSpec::integer(),
        iroha_data_model::asset::AssetBalancePolicy::Global,
        None,
    )
    .build(&provider);
    let plan_key: Name = SUBSCRIPTION_PLAN_METADATA_KEY.parse().unwrap();
    plan_def.metadata.insert(plan_key, Json::new(plan.clone()));
    let charge_def = AssetDefinition::new(
        charge_asset_id.clone(),
        "usd".to_owned(),
        NumericSpec::integer(),
        iroha_data_model::asset::AssetBalancePolicy::Global,
        None,
    )
    .build(&provider);
    let asset_id = AssetId::of(charge_asset_id.clone(), subscriber.clone());
    let asset = Asset::new(asset_id.clone(), Quantity::from(50_u32));
    let mut subscription_state = SubscriptionState {
        plan_id: plan_id.clone(),
        provider: provider.clone(),
        subscriber: subscriber.clone(),
        status: SubscriptionStatus::Active,
        current_period_start_ms: scheduled_at_ms - period_ms,
        current_period_end_ms: scheduled_at_ms,
        next_charge_ms: scheduled_at_ms,
        cancel_at_period_end: false,
        cancel_at_ms: None,
        failure_count: 0,
        usage_accumulated: BTreeMap::new(),
        billing_trigger_id: trigger_id.clone(),
    };
    let trigger_id =
        fixed::trigger_id(&nft_id, &subscription_state, &plan, scheduled_at_ms).unwrap();
    assert!(fixed::is_anchored(&trigger_id));
    subscription_state.billing_trigger_id = trigger_id.clone();
    let mut nft_meta = Metadata::default();
    let subscription_key: Name = SUBSCRIPTION_METADATA_KEY.parse().unwrap();
    nft_meta.insert(
        subscription_key.clone(),
        Json::new(subscription_state.clone()),
    );
    let nft = Nft::new(nft_id.clone(), nft_meta).build(&subscriber);
    let bytecode = fixed::executable();
    let profile = fixed::PROFILE;
    let mut vm = IVM::new(1_000_000);
    vm.load_program_for_profile(bytecode.as_ref(), profile)
        .unwrap();
    let mut cache = crate::smartcontracts::ivm::cache::IvmCache::new();
    for _ in 0..2 {
        let summary = cache
            .summarize_generic_for_profile(bytecode.as_ref(), profile)
            .unwrap();
        assert_eq!(summary.profile().id(), profile);
        assert!(cache.summarize_generic_program(bytecode.as_ref()).is_err());
    }
    let mut trigger_metadata = Metadata::default();
    let trigger_ref_key: Name = SUBSCRIPTION_TRIGGER_REF_METADATA_KEY.parse().unwrap();
    trigger_metadata.insert(
        trigger_ref_key,
        Json::new(SubscriptionTriggerRef {
            subscription_nft_id: nft_id.clone(),
        }),
    );
    let schedule = Schedule {
        start_ms: scheduled_at_ms,
        period_ms: None,
    };
    let mut action = SpecializedAction::new(
        Executable::Ivm(bytecode.clone()),
        Repeats::Exactly(1),
        subscriber.clone(),
        TimeEventFilter(ExecutionTime::Schedule(schedule)),
    )
    .expect("test scheduled trigger action satisfies its authority invariant");
    action.metadata = trigger_metadata.clone();
    let trigger = SpecializedTrigger::new(trigger_id.clone(), action);
    let billing_state = |asset, nft, trigger| {
        let domains = vec![
            Domain::new(DomainId::try_new("commerce", "universal").unwrap()).build(&provider),
            Domain::new(DomainId::try_new("users", "universal").unwrap()).build(&provider),
            Domain::new(DomainId::try_new("pay", "universal").unwrap()).build(&provider),
            Domain::new(DomainId::try_new("subscriptions", "universal").unwrap()).build(&provider),
        ];
        let accounts = vec![
            build_fixture_account(&provider, &provider),
            build_fixture_account(&subscriber, &provider),
        ];
        let mut world = World::with_assets(
            domains,
            accounts,
            [plan_def.clone(), charge_def.clone()],
            [asset],
            [nft],
        );
        crate::smartcontracts::isi::domain::monetary_test_support::install(&mut world);
        {
            let mut block = world.triggers.block();
            let mut tx = block.transaction();
            assert!(tx.add_time_trigger(trigger).expect("add trigger"));
            tx.apply();
            block.commit();
        }
        {
            let descriptor = fixed::definition();
            let id = descriptor.id().unwrap();
            assert!(!fixed::selected(&world.view()));
            let mut definitions = world.runtime_definitions.block();
            definitions.insert(id, descriptor);
            definitions.commit();
            let mut selection = world.runtime_selection.block();
            selection.get_mut().active.push(id);
            selection.get_mut().active.sort();
            selection.commit();
            assert!(fixed::matches(&world.view(), bytecode.as_ref()));
            assert_eq!(
                crate::smartcontracts::ivm::profile::resolve_raw_artifact(
                    &world.view(),
                    bytecode.as_ref()
                )
                .id(),
                ivm::IvmProfileId::BASELINE_ABI_V1
            );
        }
        let kura = Kura::blank_kura_for_testing();
        let query = LiveQueryStore::start_test();
        State::new_for_testing(world, kura, query)
    };
    let state = billing_state(asset, nft, trigger);
    let view = state.view();
    let mut host = CoreHostImpl::new(subscriber.clone());
    host.set_query_state(&view);
    host.set_trigger_id(trigger_id.clone());
    let failed_at_ms = scheduled_at_ms + 1;
    let retry_at_ms = failed_at_ms + retry_backoff_ms;
    host.set_block_time_ms(failed_at_ms);
    host.set_block_height(5);
    let gas = host
        .syscall(ivm_sys::SYSCALL_SUBSCRIPTION_BILL, &mut vm)
        .expect("billing");
    let mut expected_state = subscription_state.clone();
    expected_state.failure_count = 1;
    expected_state.status = SubscriptionStatus::PastDue;
    let retry_id = fixed::trigger_id(&nft_id, &expected_state, &plan, retry_at_ms).unwrap();
    assert_ne!(trigger_id, retry_id);
    expected_state.billing_trigger_id = retry_id.clone();
    assert_eq!(expected_state.next_charge_ms, scheduled_at_ms);
    let mut replaced = plan.clone();
    replaced.billing.grace_ms = 1;
    assert_ne!(
        fixed::trigger_id(&nft_id, &expected_state, &replaced, retry_at_ms).unwrap(),
        retry_id
    );
    assert!(fixed::trigger_id(&nft_id, &expected_state, &plan, scheduled_at_ms).is_err());
    let expected_set = InstructionBox::from(SetKeyValue::nft(
        nft_id.clone(),
        subscription_key.clone(),
        Json::new(expected_state.clone()),
    ));
    let expected_invoice = SubscriptionInvoice {
        subscription_nft_id: nft_id.clone(),
        period_start_ms: scheduled_at_ms - period_ms,
        period_end_ms: scheduled_at_ms,
        attempted_at_ms: failed_at_ms,
        amount: amount.clone(),
        asset_definition: charge_asset_id.clone(),
        status: SubscriptionInvoiceStatus::Failed,
        tx_hash: None,
    };
    let invoice_key: Name = SUBSCRIPTION_INVOICE_METADATA_KEY.parse().unwrap();
    let expected_invoice_set = InstructionBox::from(SetKeyValue::nft(
        nft_id.clone(),
        invoice_key.clone(),
        Json::new(expected_invoice.clone()),
    ));
    let expected_unregister = InstructionBox::from(Unregister::trigger(trigger_id.clone()));
    let registration = |id: &TriggerId, start_ms| {
        let schedule = Schedule {
            start_ms,
            period_ms: None,
        };
        let action = iroha_data_model::trigger::action::Action::new(
            Executable::Ivm(bytecode.clone()),
            Repeats::Exactly(1),
            subscriber.clone(),
            TimeEventFilter(ExecutionTime::Schedule(schedule)),
        )
        .expect("trigger action fixture satisfies validation invariants")
        .with_metadata(trigger_metadata.clone());
        InstructionBox::from(Register::trigger(Trigger::new(id.clone(), action)))
    };
    let expected_register = registration(&retry_id, retry_at_ms);
    assert_eq!(
        host.queued,
        vec![
            expected_set.clone(),
            expected_invoice_set.clone(),
            expected_unregister.clone(),
            expected_register.clone()
        ]
    );
    let expected_gas = crate::gas::meter_instruction(&expected_set, &crate::gas::DEFAULT_ZK_GAS)
        .expect("completed fixture gas quote")
        .saturating_add(
            crate::gas::meter_instruction(&expected_invoice_set, &crate::gas::DEFAULT_ZK_GAS)
                .expect("completed fixture gas quote"),
        )
        .saturating_add(
            crate::gas::meter_instruction(&expected_unregister, &crate::gas::DEFAULT_ZK_GAS)
                .expect("completed fixture gas quote"),
        )
        .saturating_add(
            crate::gas::meter_instruction(&expected_register, &crate::gas::DEFAULT_ZK_GAS)
                .expect("completed fixture gas quote"),
        );
    assert_eq!(gas, expected_gas);

    // This host test models two query snapshots. Derive both NFT fields and
    // the replacement trigger from the exact failed outputs checked above.
    let failed = host.drain_instructions().expect("failed billing outputs");
    let [update, invoice, unregister, register] = failed.as_slice() else {
        panic!("expected two NFT writes and one trigger replacement");
    };
    let mut retry_meta = Metadata::default();
    for write in [update, invoice] {
        let Some(SetKeyValueBox::Nft(field)) = write.as_any().downcast_ref::<SetKeyValueBox>()
        else {
            panic!("expected the failed billing NFT write");
        };
        assert_eq!(field.object, nft_id);
        retry_meta.insert(field.key.clone(), field.value.clone());
    }
    assert_eq!(unregister, &expected_unregister);
    let Some(RegisterBox::Trigger(replacement)) = register.as_any().downcast_ref::<RegisterBox>()
    else {
        panic!("expected the failed billing replacement trigger");
    };
    let retry_trigger = SpecializedTrigger::<TimeEventFilter>::try_from(replacement.object.clone())
        .expect("the replacement must be a time trigger");
    let funded = billing_state(
        Asset::new(asset_id.clone(), Quantity::from(240_u32)),
        Nft::new(nft_id.clone(), retry_meta).build(&subscriber),
        retry_trigger,
    );
    let view = funded.view();
    let mut retry = CoreHostImpl::new(subscriber.clone());
    retry.set_query_state(&view);
    retry.set_block_height(6);
    retry.set_trigger_id(retry_id.clone());
    retry.set_block_time_ms(retry_at_ms - 1);
    assert!(
        retry
            .syscall(ivm_sys::SYSCALL_SUBSCRIPTION_BILL, &mut vm)
            .is_err()
    );
    assert!(retry.queued.is_empty());
    let paid_at_ms = retry_at_ms + 1;
    retry.set_block_time_ms(paid_at_ms);
    retry
        .syscall(ivm_sys::SYSCALL_SUBSCRIPTION_BILL, &mut vm)
        .expect("funded retry");

    // Backoff changes the attempt time, never the period owed or the next cadence boundary.
    let paid = retry.drain_instructions().expect("paid billing outputs");
    let [transfer, update, invoice, unregister, register] = paid.as_slice() else {
        panic!("expected exactly one payment, two NFT writes and one trigger replacement");
    };
    let network = *view.network_id();
    let payment = fixed::settlement(
        network,
        std::num::NonZeroU64::new(6).unwrap(),
        &nft_id,
        &expected_state,
        &plan,
    )
    .unwrap();
    let first = fixed::settlement(
        network,
        std::num::NonZeroU64::new(5).unwrap(),
        &nft_id,
        &subscription_state,
        &plan,
    )
    .unwrap();
    assert_eq!(first.settlement_id(), payment.settlement_id());
    assert_eq!(transfer, &InstructionBox::from(payment.clone()));
    let Some(SetKeyValueBox::Nft(invoice)) = invoice.as_any().downcast_ref::<SetKeyValueBox>()
    else {
        panic!("expected a subscription invoice");
    };
    assert_eq!(invoice.object, nft_id);
    assert_eq!(invoice.key, invoice_key);
    let paid_invoice = invoice
        .value
        .try_into_any_norito::<SubscriptionInvoice>()
        .unwrap();
    let next_due_ms = scheduled_at_ms + period_ms;
    let mut resumed = SubscriptionState {
        current_period_start_ms: scheduled_at_ms,
        current_period_end_ms: next_due_ms,
        next_charge_ms: next_due_ms,
        ..subscription_state
    };
    resumed.billing_trigger_id = fixed::trigger_id(&nft_id, &resumed, &plan, next_due_ms).unwrap();
    let next_id = resumed.billing_trigger_id.clone();
    let next = fixed::settlement(
        network,
        std::num::NonZeroU64::new(7).unwrap(),
        &nft_id,
        &resumed,
        &plan,
    )
    .unwrap();
    assert_ne!(first.settlement_id(), next.settlement_id());
    let Some(SetKeyValueBox::Nft(state_write)) = update.as_any().downcast_ref::<SetKeyValueBox>()
    else {
        panic!("expected the paid billing state");
    };
    let paid_state = state_write
        .value
        .try_into_any_norito::<SubscriptionState>()
        .unwrap();
    assert_eq!(
        (
            paid_invoice.period_start_ms,
            paid_invoice.period_end_ms,
            paid_state.next_charge_ms
        ),
        (
            expected_invoice.period_start_ms,
            expected_invoice.period_end_ms,
            next_due_ms
        ),
        "a funded retry must retain the original invoice period and cadence"
    );
    assert_eq!(
        paid_invoice,
        SubscriptionInvoice {
            attempted_at_ms: paid_at_ms,
            status: SubscriptionInvoiceStatus::Paid,
            ..expected_invoice
        }
    );
    assert_eq!(
        update,
        &InstructionBox::from(SetKeyValue::nft(
            nft_id.clone(),
            subscription_key,
            Json::new(resumed)
        ))
    );
    assert_eq!(
        unregister,
        &InstructionBox::from(Unregister::trigger(retry_id))
    );
    assert_eq!(register, &registration(&next_id, next_due_ms));

    // Give the payer enough to cover two charges. The immutable receipt must
    // refuse the second carrier even though its debit would be affordable.
    drop(retry);
    drop(view);
    let mut block = funded.block(BlockHeader::new(nonzero!(6_u64), None, None, paid_at_ms, 0));
    block.admit_fastpq_source_for_testing(Hash::new(b"other-subscription-retry"));
    let mut tx = block.transaction_for_fastpq_testing(Hash::new(b"subscription-retry"));
    let receipts_before = tx.world.settlement_receipts.iter().count();
    let transfers_before = tx.pending_transfer_transcript_count_for_testing();
    payment
        .clone()
        .execute(&subscriber, &mut tx)
        .expect("pay one invoice");
    assert_eq!(
        tx.world
            .settlement_receipts
            .get(payment.settlement_id())
            .unwrap()
            .authority,
        subscriber
    );
    let other =
        fixed::settlement(network, nonzero!(6_u64), &nft_id, &expected_state, &plan).unwrap();
    assert_eq!(other.settlement_id(), payment.settlement_id());
    tx.tx_call_hash = Some(Hash::new(b"other-subscription-retry"));
    assert!(
        other
            .execute(&subscriber, &mut tx)
            .expect_err("duplicate invoice")
            .to_string()
            .contains("already been committed")
    );
    assert_eq!(
        tx.world.settlement_receipts.iter().count(),
        receipts_before + 1
    );
    assert_eq!(
        tx.pending_transfer_transcript_count_for_testing(),
        transfers_before + 1
    );
    for id in [asset_id, AssetId::of(charge_asset_id, provider)] {
        assert_eq!(tx.world.assets.get(&id).unwrap().as_ref(), &amount);
    }
}
