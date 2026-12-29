use super::*;
use http_body_util::BodyExt as _;
use iroha_config::parameters::actual::Queue as QueueConfig;
use iroha_core::{
    EventsSender, kura::Kura, query::store::LiveQueryStore, queue::Queue, state::World,
};
use iroha_test_samples::{ALICE_ID, BOB_ID};
use std::sync::Arc;
#[test]
fn derive_trigger_id_is_deterministic() {
    let subscription_id: NftId = "sub1$wonderland.universal".parse().unwrap();
    let bill = derive_trigger_id("sub_bill_", &subscription_id).unwrap();
    let bill2 = derive_trigger_id("sub_bill_", &subscription_id).unwrap();
    let usage = derive_trigger_id("sub_usage_", &subscription_id).unwrap();
    assert_eq!(bill, bill2);
    assert_ne!(bill, usage);
}
#[test]
fn default_charge_ms_fixed_period_respects_bill_for() {
    let billing = SubscriptionBilling {
        cadence: SubscriptionCadence::FixedPeriod(SubscriptionFixedPeriodCadence {
            period_ms: 1_000,
        }),
        bill_for: SubscriptionBillFor::PreviousPeriod,
        retry_backoff_ms: 0,
        max_failures: 0,
        grace_ms: 0,
    };
    assert_eq!(default_charge_ms(10_000, billing).unwrap(), 11_000);
    let billing_next = SubscriptionBilling {
        bill_for: SubscriptionBillFor::NextPeriod,
        ..billing
    };
    assert_eq!(default_charge_ms(10_000, billing_next).unwrap(), 10_000);
}
#[test]
fn initial_period_fixed_period_matches_charge_window() {
    let billing = SubscriptionBilling {
        cadence: SubscriptionCadence::FixedPeriod(SubscriptionFixedPeriodCadence {
            period_ms: 2_000,
        }),
        bill_for: SubscriptionBillFor::PreviousPeriod,
        retry_backoff_ms: 0,
        max_failures: 0,
        grace_ms: 0,
    };
    let (start, end) = initial_period_for_charge(billing, 10_000).unwrap();
    assert_eq!(start, 8_000);
    assert_eq!(end, 10_000);
    let billing_next = SubscriptionBilling {
        bill_for: SubscriptionBillFor::NextPeriod,
        ..billing
    };
    let (start, end) = initial_period_for_charge(billing_next, 10_000).unwrap();
    assert_eq!(start, 10_000);
    assert_eq!(end, 12_000);
}
#[test]
fn parse_subscription_status_filter_accepts_known_values() {
    assert_eq!(
        parse_subscription_status_filter("active").unwrap(),
        SubscriptionStatus::Active
    );
    assert_eq!(
        parse_subscription_status_filter("past_due").unwrap(),
        SubscriptionStatus::PastDue
    );
    assert!(parse_subscription_status_filter("unknown").is_err());
}
#[test]
fn subscription_plan_from_metadata_roundtrips() {
    let plan = sample_plan_with(ALICE_ID.clone(), 10, "550e8400e29b41d4a7164466554400f1");
    let mut metadata = Metadata::default();
    metadata.insert(
        (*SUBSCRIPTION_PLAN_KEY).clone(),
        IrohaJson::new(plan.clone()),
    );
    let parsed = subscription_plan_from_metadata(&metadata).unwrap().unwrap();
    assert_eq!(parsed, plan);
}
#[test]
fn subscription_state_and_invoice_from_metadata_roundtrip() {
    let billing_trigger_id: TriggerId = "billing_trigger".parse().unwrap();
    let subscription = SubscriptionState {
        plan_id: test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554400f3"),
        provider: ALICE_ID.clone(),
        subscriber: ALICE_ID.clone(),
        status: SubscriptionStatus::Active,
        current_period_start_ms: 1_000,
        current_period_end_ms: 2_000,
        next_charge_ms: 2_000,
        cancel_at_period_end: false,
        cancel_at_ms: None,
        failure_count: 0,
        usage_accumulated: std::collections::BTreeMap::new(),
        billing_trigger_id,
    };
    let invoice = SubscriptionInvoice {
        subscription_nft_id: "sub1$wonderland.universal".parse().unwrap(),
        period_start_ms: 1_000,
        period_end_ms: 2_000,
        attempted_at_ms: 2_000,
        amount: Quantity::from(5_u32),
        asset_definition: test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554400f1"),
        status: SubscriptionInvoiceStatus::Paid,
        tx_hash: None,
    };
    let mut metadata = Metadata::default();
    metadata.insert(
        (*SUBSCRIPTION_KEY).clone(),
        IrohaJson::new(subscription.clone()),
    );
    metadata.insert(
        (*SUBSCRIPTION_INVOICE_KEY).clone(),
        IrohaJson::new(invoice.clone()),
    );
    let parsed_state = subscription_state_from_metadata(&metadata)
        .unwrap()
        .unwrap();
    let parsed_invoice = subscription_invoice_from_metadata(&metadata)
        .unwrap()
        .unwrap();
    assert_eq!(parsed_state, subscription);
    assert_eq!(parsed_invoice, invoice);
}
#[test]
fn resolve_charge_ms_prefers_explicit() {
    let billing = SubscriptionBilling {
        cadence: SubscriptionCadence::FixedPeriod(SubscriptionFixedPeriodCadence {
            period_ms: 1_000,
        }),
        bill_for: SubscriptionBillFor::NextPeriod,
        retry_backoff_ms: 0,
        max_failures: 0,
        grace_ms: 0,
    };
    assert_eq!(resolve_charge_ms(billing, Some(42_000)).unwrap(), 42_000);
}
#[test]
fn resolve_trigger_id_prefers_explicit() {
    let subscription_id: NftId = "sub2$wonderland.universal".parse().unwrap();
    let explicit: TriggerId = "explicit_trigger".parse().unwrap();
    let resolved =
        resolve_trigger_id("sub_bill_", &subscription_id, Some(explicit.clone())).unwrap();
    assert_eq!(resolved, explicit);
}
#[test]
fn network_time_ms_is_nonzero() {
    let now = network_time_ms().unwrap();
    assert!(now > 0);
}
#[test]
fn ivm_syscall_program_emits_bytecode() {
    let configured_limit = NonZeroU64::new(17).unwrap();
    let program = ivm_syscall_program(ivm::syscalls::SYSCALL_SUBSCRIPTION_BILL, configured_limit);
    assert!(!program.as_ref().is_empty());
    assert_eq!(
        ivm::ProgramMetadata::parse(program.as_ref())
            .unwrap()
            .metadata
            .max_cycles,
        configured_limit.get()
    );
    let admitted = iroha_core::smartcontracts::ivm::cache::IvmCache::new()
        .summarize_executable(program.as_ref())
        .unwrap();
    assert!(matches!(
        admitted,
        iroha_core::smartcontracts::ivm::cache::ExecutableProgramSummary::Generic(_)
    ));
}
#[test]
fn build_billing_trigger_attaches_metadata_and_schedule() {
    use iroha_data_model::events::{EventFilterBox, time::ExecutionTime};
    let trigger_id: TriggerId = "bill_trigger".parse().unwrap();
    let subscription_id: NftId = "sub3$wonderland.universal".parse().unwrap();
    let authority = ALICE_ID.clone();
    let trigger = build_billing_trigger(
        trigger_id.clone(),
        authority.clone(),
        subscription_id.clone(),
        55,
        defaults::pipeline::IVM_MAX_CYCLES_UPPER_BOUND,
    );
    assert_eq!(trigger.id(), &trigger_id);
    let meta = trigger.metadata();
    let ref_value = meta.get(&*SUBSCRIPTION_TRIGGER_REF_KEY).unwrap();
    let parsed: SubscriptionTriggerRef = ref_value.try_into_any_norito().unwrap();
    assert_eq!(parsed.subscription_nft_id, subscription_id);
    match trigger.action().filter() {
        EventFilterBox::Time(filter) => match filter.0 {
            ExecutionTime::Schedule(schedule) => {
                assert_eq!(schedule.start_ms, 55);
                assert_eq!(schedule.period_ms, None);
            }
            _ => panic!("expected schedule execution time"),
        },
        _ => panic!("expected time filter"),
    }
    assert_eq!(trigger.action().authority(), &authority);
}
#[test]
fn build_usage_trigger_uses_execute_filter() {
    use iroha_data_model::events::{EventFilterBox, execute_trigger::ExecuteTriggerEventFilter};
    let trigger_id: TriggerId = "usage_trigger".parse().unwrap();
    let authority = ALICE_ID.clone();
    let trigger = build_usage_trigger(
        trigger_id.clone(),
        authority.clone(),
        defaults::pipeline::IVM_MAX_CYCLES_UPPER_BOUND,
    );
    match trigger.action().filter() {
        EventFilterBox::ExecuteTrigger(filter) => {
            let expected = ExecuteTriggerEventFilter::new()
                .for_trigger(trigger_id.clone())
                .under_authority(authority.clone());
            assert_eq!(filter, &expected);
        }
        _ => panic!("expected execute trigger filter"),
    }
}
fn test_queue_components() -> (Arc<Queue>, Arc<ChainId>, MaybeTelemetry) {
    let events: EventsSender = tokio::sync::broadcast::channel(8).0;
    let queue_cfg = QueueConfig::default();
    let queue = Arc::new(Queue::from_config(queue_cfg, events));
    let chain_id: Arc<ChainId> = Arc::new("subscriptions-test".parse().unwrap());
    let telemetry = MaybeTelemetry::disabled();
    (queue, chain_id, telemetry)
}
fn sample_plan_with(
    provider: AccountId,
    amount: u32,
    asset_definition_hex: &str,
) -> SubscriptionPlan {
    SubscriptionPlan {
        provider,
        billing: SubscriptionBilling {
            cadence: SubscriptionCadence::FixedPeriod(SubscriptionFixedPeriodCadence {
                period_ms: 1_000,
            }),
            bill_for: SubscriptionBillFor::NextPeriod,
            retry_backoff_ms: 0,
            max_failures: 0,
            grace_ms: 0,
        },
        pricing: SubscriptionPricing::Fixed(SubscriptionFixedPricing {
            amount: Quantity::from(amount),
            asset_definition: test_asset_definition_id_from_hex(asset_definition_hex),
        }),
    }
}
fn sample_plan(provider: AccountId) -> SubscriptionPlan {
    sample_plan_with(provider, 10, "550e8400e29b41d4a7164466554400f1")
}
fn sample_subscription_state(
    plan_id: AssetDefinitionId,
    provider: AccountId,
    subscriber: AccountId,
    status: SubscriptionStatus,
    billing_trigger_id: TriggerId,
) -> SubscriptionState {
    SubscriptionState {
        plan_id,
        provider,
        subscriber,
        status,
        current_period_start_ms: 0,
        current_period_end_ms: 1_000,
        next_charge_ms: 1_000,
        cancel_at_period_end: false,
        cancel_at_ms: None,
        failure_count: 0,
        usage_accumulated: std::collections::BTreeMap::new(),
        billing_trigger_id,
    }
}
async fn response_json(resp: Response) -> Value {
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    norito::json::from_slice(&body).unwrap()
}
async fn subscription_plan_list_json(state: Arc<CoreState>, provider: String) -> Value {
    let response = handle_v1_subscription_plans(
        state,
        crate::NoritoQuery(SubscriptionPlanListParams {
            provider: Some(provider),
            limit: None,
            offset: 0,
            count_mode: Some("exact".to_owned()),
        }),
    )
    .await
    .unwrap()
    .into_response();
    response_json(response).await
}
async fn subscription_list_json(
    state: Arc<CoreState>,
    owned_by: String,
    provider: Option<String>,
) -> Value {
    let response = handle_v1_subscriptions(
        state,
        crate::NoritoQuery(SubscriptionListParams {
            owned_by: Some(owned_by),
            provider,
            status: Some("paused".to_owned()),
            limit: None,
            offset: 0,
            count_mode: None,
        }),
    )
    .await
    .unwrap()
    .into_response();
    response_json(response).await
}
async fn assert_action_draft(
    resp: Response,
    expected_id: &NftId,
    expected_authority: &AccountId,
    expected_action: &str,
    expected_trigger_operation: &str,
) -> Value {
    assert_eq!(resp.status(), StatusCode::OK);
    let json = response_json(resp).await;
    assert_eq!(
        json["version"].as_u64(),
        Some(u64::from(SUBSCRIPTION_MUTATION_DRAFT_VERSION_V1))
    );
    let id_str = expected_id.to_string();
    assert_eq!(json["subscription_id"].as_str(), Some(id_str.as_str()));
    let authority = expected_authority.to_string();
    assert_eq!(json["authority"].as_str(), Some(authority.as_str()));
    assert_eq!(json["action"].as_str(), Some(expected_action));
    assert_eq!(
        json["details"]["billing_trigger_operation"].as_str(),
        Some(expected_trigger_operation)
    );
    assert!(
        json["tx_instructions"]
            .as_array()
            .is_some_and(|instructions| !instructions.is_empty())
    );
    assert!(json.get("ok").is_none());
    assert!(json.get("tx_hash_hex").is_none());
    json
}
fn state_with_plans_and_subscriptions(
    provider: AccountId,
    subscriber: AccountId,
    plans: Vec<(AssetDefinitionId, SubscriptionPlan)>,
    subscriptions: Vec<(NftId, SubscriptionState, Option<SubscriptionInvoice>)>,
) -> Arc<CoreState> {
    let asset_definitions: Vec<AssetDefinition> = plans
        .into_iter()
        .map(|(plan_id, plan)| {
            let mut def = AssetDefinition::new(plan_id, NumericSpec::integer()).build(&provider);
            def.metadata
                .insert((*SUBSCRIPTION_PLAN_KEY).clone(), IrohaJson::new(plan));
            def
        })
        .collect();
    let nfts: Vec<Nft> = subscriptions
        .into_iter()
        .map(|(nft_id, state, invoice)| {
            let mut metadata = Metadata::default();
            metadata.insert((*SUBSCRIPTION_KEY).clone(), IrohaJson::new(state));
            if let Some(invoice) = invoice {
                metadata.insert((*SUBSCRIPTION_INVOICE_KEY).clone(), IrohaJson::new(invoice));
            }
            Nft::new(nft_id, metadata).build(&subscriber)
        })
        .collect();
    state_with_asset_definitions_and_nfts(provider, subscriber, asset_definitions, nfts)
}
fn state_with_asset_definitions_and_nfts(
    provider: AccountId,
    subscriber: AccountId,
    asset_definitions: Vec<AssetDefinition>,
    nfts: Vec<Nft>,
) -> Arc<CoreState> {
    let domain_id: DomainId = DomainId::try_new("wonderland", "universal").unwrap();
    let domain = Domain::new(domain_id).build(&provider);
    let provider_account = provider.clone();
    let subscriber_account = subscriber.clone();
    let accounts = vec![
        Account::new(provider_account.account().clone()).build(&provider),
        Account::new(subscriber_account.account().clone()).build(&subscriber),
    ];
    let world = World::with_assets([domain], accounts, asset_definitions, [], nfts);
    Arc::new(CoreState::new_for_testing(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    ))
}
#[tokio::test]
async fn handle_v1_subscription_plans_filters_canonical_and_alias_providers() {
    let provider = ALICE_ID.clone();
    let other = BOB_ID.clone();
    let plan_primary_id: AssetDefinitionId =
        test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554400f4");
    let plan_secondary_id: AssetDefinitionId =
        test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554400f5");
    let plan_a = sample_plan_with(provider.clone(), 10, "550e8400e29b41d4a7164466554400f1");
    let plan_b = SubscriptionPlan {
        provider: other.clone(),
        ..plan_a.clone()
    };
    let state = state_with_plans_and_subscriptions(
        provider.clone(),
        other,
        vec![
            (plan_primary_id.clone(), plan_a),
            (plan_secondary_id, plan_b),
        ],
        Vec::new(),
    );
    bind_account_alias_for_test(&state, &provider, "billing@universal");
    let plan_id = plan_primary_id.to_string();
    for selector in [provider.to_string(), "billing@universal".to_owned()] {
        let json = subscription_plan_list_json(Arc::clone(&state), selector).await;
        let items = json["items"].as_array().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(json["total"].as_u64(), Some(1));
        assert_eq!(items[0]["plan_id"].as_str(), Some(plan_id.as_str()));
    }
}
#[tokio::test]
async fn handle_v1_subscriptions_filters_status_with_canonical_and_alias_accounts() {
    let provider = ALICE_ID.clone();
    let subscriber = BOB_ID.clone();
    let plan_id: AssetDefinitionId =
        test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554400f6");
    let plan = sample_plan_with(provider.clone(), 1, "550e8400e29b41d4a7164466554400f1");
    let active_id: NftId = "sub-active$wonderland.universal".parse().unwrap();
    let paused_id: NftId = "sub-paused$wonderland.universal".parse().unwrap();
    let active_state = sample_subscription_state(
        plan_id.clone(),
        provider.clone(),
        subscriber.clone(),
        SubscriptionStatus::Active,
        "bill_active".parse().unwrap(),
    );
    let paused_state = SubscriptionState {
        status: SubscriptionStatus::Paused,
        billing_trigger_id: "bill_paused".parse().unwrap(),
        ..active_state.clone()
    };
    let state = state_with_plans_and_subscriptions(
        provider.clone(),
        subscriber.clone(),
        vec![(plan_id, plan)],
        vec![
            (active_id.clone(), active_state, None),
            (paused_id.clone(), paused_state, None),
        ],
    );
    bind_account_alias_for_test(&state, &provider, "billing@universal");
    bind_account_alias_for_test(&state, &subscriber, "member@universal");
    let paused_id_str = paused_id.to_string();
    for (owned_by, provider) in [
        (subscriber.to_string(), None),
        (
            "member@universal".to_owned(),
            Some("billing@universal".to_owned()),
        ),
    ] {
        let json = subscription_list_json(Arc::clone(&state), owned_by, provider).await;
        let items = json["items"].as_array().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(
            items[0]["subscription_id"].as_str(),
            Some(paused_id_str.as_str())
        );
        let decoded_state: SubscriptionState =
            norito::json::from_value(items[0]["subscription"].clone()).unwrap();
        assert_eq!(decoded_state.status, SubscriptionStatus::Paused);
    }
}
#[tokio::test]
async fn handle_v1_subscription_get_includes_invoice() {
    let provider = ALICE_ID.clone();
    let subscriber = BOB_ID.clone();
    let plan_id: AssetDefinitionId =
        test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554400f7");
    let plan = sample_plan_with(provider.clone(), 1, "550e8400e29b41d4a7164466554400f1");
    let subscription_id: NftId = "sub-invoice$wonderland.universal".parse().unwrap();
    let subscription_state = sample_subscription_state(
        plan_id.clone(),
        provider.clone(),
        subscriber.clone(),
        SubscriptionStatus::Active,
        "bill_invoice".parse().unwrap(),
    );
    let invoice = SubscriptionInvoice {
        subscription_nft_id: subscription_id.clone(),
        period_start_ms: 0,
        period_end_ms: 1_000,
        attempted_at_ms: 1_000,
        amount: Quantity::from(1_u32),
        asset_definition: test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554400f1"),
        status: SubscriptionInvoiceStatus::Paid,
        tx_hash: None,
    };
    let state = state_with_plans_and_subscriptions(
        provider,
        subscriber,
        vec![(plan_id, plan)],
        vec![(
            subscription_id.clone(),
            subscription_state,
            Some(invoice.clone()),
        )],
    );
    let resp = handle_v1_subscription_get(state, subscription_id.clone())
        .await
        .unwrap()
        .into_response();
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    let json: Value = norito::json::from_slice(&body).unwrap();
    let sub_id = subscription_id.to_string();
    assert_eq!(json["subscription_id"].as_str(), Some(sub_id.as_str()));
    let parsed_invoice: SubscriptionInvoice =
        norito::json::from_value(json["invoice"].clone()).unwrap();
    assert_eq!(parsed_invoice, invoice);
}
#[tokio::test]
async fn handle_post_v1_subscription_plan_returns_unsigned_transaction_draft() {
    let provider = ALICE_ID.clone();
    let subscriber = BOB_ID.clone();
    let state =
        state_with_plans_and_subscriptions(provider.clone(), subscriber, Vec::new(), Vec::new());
    let (queue, chain_id, _telemetry) = test_queue_components();
    let plan_id: AssetDefinitionId =
        test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554400f8");
    let plan = sample_plan(provider.clone());
    let req = SubscriptionPlanCreateDto {
        authority: provider,
        plan_id: plan_id.clone(),
        plan,
    };
    let resp = handle_post_v1_subscription_plan(chain_id, queue.clone(), state, NoritoJson(req))
        .await
        .unwrap()
        .into_response();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(queue.queued_len(), 0);
    let json = response_json(resp).await;
    assert_eq!(json["submitted"].as_bool(), Some(false));
    let plan_id_str = plan_id.to_string();
    assert_eq!(json["plan_id"].as_str(), Some(plan_id_str.as_str()));
    assert!(json["transaction_payload_b64"].as_str().is_some());
    assert!(json["signing_message_b64"].as_str().is_some());
    assert!(json.get("private_key").is_none());
    assert!(json.get("tx_hash_hex").is_none());
}
#[tokio::test]
async fn handle_post_v1_subscription_create_returns_exact_unsigned_draft() {
    let provider = ALICE_ID.clone();
    let subscriber = BOB_ID.clone();
    let plan_id: AssetDefinitionId =
        test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554400f9");
    let plan = sample_plan(provider.clone());
    let state = state_with_plans_and_subscriptions(
        provider.clone(),
        subscriber.clone(),
        vec![(plan_id.clone(), plan)],
        Vec::new(),
    );
    let subscription_id: NftId = "sub-create$wonderland.universal".parse().unwrap();
    let req = SubscriptionCreateDto {
        authority: subscriber.clone(),
        subscription_id: subscription_id.clone(),
        plan_id: plan_id.clone(),
        billing_trigger_id: None,
        usage_trigger_id: None,
        first_charge_ms: Some(1_000),
        grant_usage_to_provider: None,
    };
    let resp = handle_post_v1_subscription_create(state, NoritoJson(req))
        .await
        .unwrap()
        .into_response();
    assert_eq!(resp.status(), StatusCode::OK);
    let json = response_json(resp).await;
    assert_eq!(json["version"].as_u64(), Some(1));
    assert_eq!(json["action"].as_str(), Some("create"));
    assert_eq!(
        json["authority"].as_str(),
        Some(subscriber.to_string().as_str())
    );
    let sub_id_str = subscription_id.to_string();
    assert_eq!(json["subscription_id"].as_str(), Some(sub_id_str.as_str()));
    assert_eq!(json["plan_id"].as_str(), Some(plan_id.to_string().as_str()));
    assert_eq!(json["first_charge_ms"].as_u64(), Some(1_000));
    assert_eq!(json["provider_usage_grant_included"].as_bool(), Some(false));
    assert_eq!(
        json["resulting_subscription"]["subscriber"].as_str(),
        Some(subscriber.to_string().as_str())
    );
    assert!(
        json["tx_instructions"]
            .as_array()
            .is_some_and(|instructions| instructions.len() == 2)
    );
    assert!(json.get("ok").is_none());
    assert!(json.get("tx_hash_hex").is_none());
}
#[tokio::test]
async fn handle_post_v1_subscription_actions_return_exact_unsigned_drafts() {
    let provider = ALICE_ID.clone();
    let subscriber = BOB_ID.clone();
    let plan_id: AssetDefinitionId =
        test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554400fa");
    let plan = sample_plan(provider.clone());
    let active_id: NftId = "sub-active-actions$wonderland.universal".parse().unwrap();
    let paused_id: NftId = "sub-paused-actions$wonderland.universal".parse().unwrap();
    let active_state = sample_subscription_state(
        plan_id.clone(),
        provider.clone(),
        subscriber.clone(),
        SubscriptionStatus::Active,
        "bill_active_actions".parse().unwrap(),
    );
    let paused_state = sample_subscription_state(
        plan_id.clone(),
        provider.clone(),
        subscriber.clone(),
        SubscriptionStatus::Paused,
        "bill_paused_actions".parse().unwrap(),
    );
    let keep_id: NftId = "sub-keep-actions$wonderland.universal".parse().unwrap();
    let mut keep_state = sample_subscription_state(
        plan_id.clone(),
        provider.clone(),
        subscriber.clone(),
        SubscriptionStatus::Active,
        "bill_keep_actions".parse().unwrap(),
    );
    keep_state.cancel_at_period_end = true;
    keep_state.cancel_at_ms = Some(keep_state.current_period_end_ms);
    let state = state_with_plans_and_subscriptions(
        provider,
        subscriber.clone(),
        vec![(plan_id, plan)],
        vec![
            (active_id.clone(), active_state, None),
            (paused_id.clone(), paused_state, None),
            (keep_id.clone(), keep_state, None),
        ],
    );
    let pause_req = SubscriptionActionDto {
        authority: subscriber.clone(),
        charge_at_ms: None,
        cancel_mode: None,
    };
    let resp =
        handle_post_v1_subscription_pause(state.clone(), active_id.clone(), NoritoJson(pause_req))
            .await
            .unwrap()
            .into_response();
    let pause = assert_action_draft(resp, &active_id, &subscriber, "pause", "none").await;
    assert_eq!(
        pause["details"]["resulting_subscription"]["status"]["status"].as_str(),
        Some("paused")
    );
    let resume_req = SubscriptionActionDto {
        authority: subscriber.clone(),
        charge_at_ms: Some(5_000),
        cancel_mode: None,
    };
    let resp = handle_post_v1_subscription_resume(
        state.clone(),
        paused_id.clone(),
        NoritoJson(resume_req),
    )
    .await
    .unwrap()
    .into_response();
    let resume = assert_action_draft(resp, &paused_id, &subscriber, "resume", "register").await;
    assert_eq!(
        resume["details"]["effective_charge_ms"].as_u64(),
        Some(5_000)
    );
    let cancel_req = SubscriptionActionDto {
        authority: subscriber.clone(),
        charge_at_ms: None,
        cancel_mode: Some(SubscriptionCancelMode::Immediate),
    };
    let resp = handle_post_v1_subscription_cancel(
        state.clone(),
        active_id.clone(),
        NoritoJson(cancel_req),
    )
    .await
    .unwrap()
    .into_response();
    let cancel = assert_action_draft(resp, &active_id, &subscriber, "cancel", "none").await;
    assert_eq!(
        cancel["details"]["resulting_subscription"]["status"]["status"].as_str(),
        Some("canceled")
    );
    let keep_req = SubscriptionActionDto {
        authority: subscriber.clone(),
        charge_at_ms: None,
        cancel_mode: None,
    };
    let resp =
        handle_post_v1_subscription_keep(state.clone(), keep_id.clone(), NoritoJson(keep_req))
            .await
            .unwrap()
            .into_response();
    assert_action_draft(resp, &keep_id, &subscriber, "keep", "none").await;
    let charge_req = SubscriptionActionDto {
        authority: subscriber.clone(),
        charge_at_ms: Some(9_000),
        cancel_mode: None,
    };
    let resp = handle_post_v1_subscription_charge_now(
        state.clone(),
        active_id.clone(),
        NoritoJson(charge_req),
    )
    .await
    .unwrap()
    .into_response();
    let charge = assert_action_draft(resp, &active_id, &subscriber, "charge_now", "register").await;
    assert_eq!(
        charge["details"]["effective_charge_ms"].as_u64(),
        Some(9_000)
    );
    let (queue, chain_id, _telemetry) = test_queue_components();
    let usage_req = SubscriptionUsageRequestDto {
        authority: subscriber,
        unit_key: "requests".parse().unwrap(),
        delta: Quantity::from(5_u32),
        usage_trigger_id: None,
    };
    let resp = handle_post_v1_subscription_usage(
        chain_id,
        queue.clone(),
        state,
        active_id.clone(),
        NoritoJson(usage_req),
    )
    .await
    .unwrap()
    .into_response();
    assert_eq!(queue.queued_len(), 0);
    assert_eq!(resp.status(), StatusCode::OK);
    let usage = response_json(resp).await;
    assert_eq!(usage["submitted"].as_bool(), Some(false));
    assert_eq!(
        usage["subscription_id"].as_str(),
        Some(active_id.to_string().as_str())
    );
    assert!(usage["transaction_payload_b64"].as_str().is_some());
    assert!(usage["signing_message_b64"].as_str().is_some());
    assert!(usage.get("private_key").is_none());
    assert!(usage.get("tx_hash_hex").is_none());
}
#[tokio::test]
async fn handle_post_v1_subscription_cancel_period_end_marks_cancellation_window() {
    let provider = ALICE_ID.clone();
    let subscriber = BOB_ID.clone();
    let plan_id: AssetDefinitionId =
        test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554403fa");
    let plan = sample_plan(provider.clone());
    let subscription_id: NftId = "sub-cancel-period-end$wonderland.universal"
        .parse()
        .unwrap();
    let subscription_state = sample_subscription_state(
        plan_id.clone(),
        provider.clone(),
        subscriber.clone(),
        SubscriptionStatus::Active,
        "bill_cancel_period_end".parse().unwrap(),
    );
    let expected_cancel_at_ms = subscription_state.current_period_end_ms;
    let state = state_with_plans_and_subscriptions(
        provider,
        subscriber.clone(),
        vec![(plan_id, plan)],
        vec![(subscription_id.clone(), subscription_state, None)],
    );
    let req = SubscriptionActionDto {
        authority: subscriber.clone(),
        charge_at_ms: None,
        cancel_mode: Some(SubscriptionCancelMode::PeriodEnd),
    };
    let resp =
        handle_post_v1_subscription_cancel(state.clone(), subscription_id.clone(), NoritoJson(req))
            .await
            .unwrap()
            .into_response();
    let draft = assert_action_draft(resp, &subscription_id, &subscriber, "cancel", "none").await;
    assert_eq!(
        draft["details"]["resulting_subscription"]["cancel_at_period_end"].as_bool(),
        Some(true)
    );
    assert_eq!(
        draft["details"]["resulting_subscription"]["cancel_at_ms"].as_u64(),
        Some(expected_cancel_at_ms)
    );
    let view = state.view();
    let nft = view.world().nft(&subscription_id).unwrap();
    let updated_state = subscription_state_from_metadata(&nft.content)
        .unwrap()
        .unwrap();
    assert_eq!(updated_state.status, SubscriptionStatus::Active);
    assert!(!updated_state.cancel_at_period_end);
    assert_eq!(updated_state.cancel_at_ms, None);
}
#[test]
fn subscription_mutation_requests_reject_private_key_and_unknown_fields() {
    let plan = SubscriptionPlanCreateDto {
        authority: ALICE_ID.clone(),
        plan_id: test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554404f9"),
        plan: sample_plan(ALICE_ID.clone()),
    };
    let mut plan_value = norito::json::to_value(&plan)
        .unwrap()
        .as_object()
        .cloned()
        .unwrap();
    plan_value.insert(
        "private_key".to_owned(),
        Value::String("forbidden".to_owned()),
    );
    assert!(
        norito::json::from_value::<SubscriptionPlanCreateDto>(Value::Object(plan_value)).is_err()
    );
    let create = SubscriptionCreateDto {
        authority: BOB_ID.clone(),
        subscription_id: "sub-strict-create$wonderland.universal".parse().unwrap(),
        plan_id: test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554404fa"),
        billing_trigger_id: None,
        usage_trigger_id: None,
        first_charge_ms: Some(1_000),
        grant_usage_to_provider: None,
    };
    let mut create_value = norito::json::to_value(&create)
        .unwrap()
        .as_object()
        .cloned()
        .unwrap();
    create_value.insert(
        "private_key".to_owned(),
        Value::String("forbidden".to_owned()),
    );
    assert!(
        norito::json::from_value::<SubscriptionCreateDto>(Value::Object(create_value)).is_err()
    );
    let action = SubscriptionActionDto {
        authority: BOB_ID.clone(),
        charge_at_ms: None,
        cancel_mode: None,
    };
    let mut action_value = norito::json::to_value(&action)
        .unwrap()
        .as_object()
        .cloned()
        .unwrap();
    action_value.insert(
        "legacy_action".to_owned(),
        Value::String("pause".to_owned()),
    );
    assert!(
        norito::json::from_value::<SubscriptionActionDto>(Value::Object(action_value)).is_err()
    );
    let usage = SubscriptionUsageRequestDto {
        authority: BOB_ID.clone(),
        unit_key: "requests".parse().unwrap(),
        delta: Quantity::from(1_u32),
        usage_trigger_id: None,
    };
    let mut usage_value = norito::json::to_value(&usage)
        .unwrap()
        .as_object()
        .cloned()
        .unwrap();
    usage_value.insert(
        "private_key".to_owned(),
        Value::String("forbidden".to_owned()),
    );
    assert!(
        norito::json::from_value::<SubscriptionUsageRequestDto>(Value::Object(usage_value))
            .is_err()
    );
}
#[test]
fn subscription_cancel_mode_has_one_exact_tagged_shape() {
    assert_eq!(
        norito::json::to_value(&SubscriptionCancelMode::PeriodEnd).unwrap(),
        norito::json!({
            "mode": "period_end",
            "value": null
        })
    );
    assert!(norito::json::from_str::<SubscriptionCancelMode>(r#""period_end""#).is_err());
}
#[tokio::test]
async fn subscription_action_routes_reject_irrelevant_or_defaulted_options() {
    let provider = ALICE_ID.clone();
    let subscriber = BOB_ID.clone();
    let plan_id = test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554405fa");
    let subscription_id: NftId = "sub-strict-action$wonderland.universal".parse().unwrap();
    let state = state_with_plans_and_subscriptions(
        provider.clone(),
        subscriber.clone(),
        vec![(plan_id.clone(), sample_plan(provider.clone()))],
        vec![(
            subscription_id.clone(),
            sample_subscription_state(
                plan_id,
                provider,
                subscriber.clone(),
                SubscriptionStatus::Active,
                "bill_strict_action".parse().unwrap(),
            ),
            None,
        )],
    );
    let pause = handle_post_v1_subscription_pause(
        state.clone(),
        subscription_id.clone(),
        NoritoJson(SubscriptionActionDto {
            authority: subscriber.clone(),
            charge_at_ms: Some(1_000),
            cancel_mode: None,
        }),
    )
    .await;
    assert!(pause.is_err());
    let cancel = handle_post_v1_subscription_cancel(
        state,
        subscription_id,
        NoritoJson(SubscriptionActionDto {
            authority: subscriber,
            charge_at_ms: None,
            cancel_mode: None,
        }),
    )
    .await;
    assert!(cancel.is_err());
}
