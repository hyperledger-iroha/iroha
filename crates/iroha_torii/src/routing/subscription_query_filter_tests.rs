use iroha_torii_shared::list_query::ListQuery;
// Subscription route and query-filter adapter regressions.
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
    provider: &AccountId,
    subscriber: &AccountId,
    plans: Vec<(AssetDefinitionId, SubscriptionPlan)>,
    subscriptions: Vec<(NftId, SubscriptionState, Option<SubscriptionInvoice>)>,
) -> Arc<CoreState> {
    let asset_definitions: Vec<AssetDefinition> = plans
        .into_iter()
        .map(|(plan_id, plan)| {
            let mut def = AssetDefinition::new(
                plan_id,
                "subscription_plan".to_owned(),
                NumericSpec::integer(),
                iroha_data_model::asset::AssetBalancePolicy::Global,
                None,
            )
            .build(provider);
            def.metadata
                .insert((*SUBSCRIPTION_PLAN_KEY).clone(), IrohaJson::new(plan));
            def
        })
        .collect();
    let nfts: Vec<Nft> = subscriptions
        .into_iter()
        .map(|(nft_id, state, invoice)| {
            let mut metadata = Metadata::default();
            let revision = SubscriptionRevision {
                number: u64::from(state.status == SubscriptionStatus::Paused),
                paused: state.status == SubscriptionStatus::Paused,
            };
            metadata.insert(revision.key(), IrohaJson::new(true));
            metadata.insert((*SUBSCRIPTION_KEY).clone(), IrohaJson::new(state));
            if let Some(invoice) = invoice {
                metadata.insert((*SUBSCRIPTION_INVOICE_KEY).clone(), IrohaJson::new(invoice));
            }
            Nft::new(nft_id, metadata).build(subscriber)
        })
        .collect();
    state_with_asset_definitions_and_nfts(provider, subscriber, asset_definitions, nfts)
}
fn state_with_asset_definitions_and_nfts(
    provider: &AccountId,
    subscriber: &AccountId,
    asset_definitions: Vec<AssetDefinition>,
    nfts: Vec<Nft>,
) -> Arc<CoreState> {
    let domain_id: DomainId = DomainId::try_new("wonderland", "universal").unwrap();
    let domain = Domain::new(domain_id).build(provider);
    let provider_account = provider.clone();
    let subscriber_account = subscriber.clone();
    let accounts = vec![
        Account::new(provider_account.account().clone()).build(provider),
        Account::new(subscriber_account.account().clone()).build(subscriber),
    ];
    let mut world = World::with_assets([domain], accounts, asset_definitions, [], nfts);
    crate::test_utils::record_draft_controller(
        &mut world,
        provider,
        &iroha_test_samples::ALICE_KEYPAIR,
    );
    crate::test_utils::record_draft_controller(
        &mut world,
        subscriber,
        &iroha_test_samples::BOB_KEYPAIR,
    );
    crate::test_utils::bind_fixture_root(
        &mut world,
        iroha_data_model::block::consensus::SumeragiRootScope::Global,
    );
    Arc::new(CoreState::new_for_testing(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    ))
}
#[tokio::test]
async fn handle_v1_subscription_plans_filters_provider() {
    let provider = ALICE_ID.clone();
    let other = BOB_ID.clone();
    let plan_primary_id: AssetDefinitionId =
        test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554400f4");
    let plan_secondary_id: AssetDefinitionId =
        test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554400f5");
    let plan_a = SubscriptionPlan {
        provider: provider.clone(),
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
            amount: Quantity::from(10_u32),
            asset_definition: test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554400f1"),
        }),
    };
    let plan_b = SubscriptionPlan {
        provider: other.clone(),
        ..plan_a.clone()
    };
    let state = state_with_plans_and_subscriptions(
        &(provider),
        &(other),
        vec![
            (plan_primary_id.clone(), plan_a),
            (plan_secondary_id, plan_b),
        ],
        Vec::new(),
    );
    let params = ListQuery {
        filter: Some(FilterExpr::Eq(
            FieldPath("provider".to_owned()),
            Value::from(provider.to_string()),
        )),
        include_total: true,
        ..ListQuery::default()
    };
    let resp = handle_v1_subscription_plans(state, crate::NoritoQuery(params))
        .await
        .expect("handler ok")
        .into_response();
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    let json: Value = norito::json::from_slice(&body).unwrap();
    let items = json["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(json["total"].as_u64(), Some(1));
    let plan_id = plan_primary_id.to_string();
    assert_eq!(items[0]["id"].as_str(), Some(plan_id.as_str()));
}
#[tokio::test]
async fn handle_v1_subscription_plans_filters_provider_alias() {
    let provider = ALICE_ID.clone();
    let other = BOB_ID.clone();
    let plan_primary_id: AssetDefinitionId =
        test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554401f4");
    let plan_secondary_id: AssetDefinitionId =
        test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554401f5");
    let plan_a = SubscriptionPlan {
        provider: provider.clone(),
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
            amount: Quantity::from(10_u32),
            asset_definition: test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554401f1"),
        }),
    };
    let plan_b = SubscriptionPlan {
        provider: other.clone(),
        ..plan_a.clone()
    };
    let state = state_with_plans_and_subscriptions(
        &(provider),
        &(other),
        vec![
            (plan_primary_id.clone(), plan_a),
            (plan_secondary_id, plan_b),
        ],
        Vec::new(),
    );
    bind_account_alias_for_test(&state, &provider, "billing@universal");
    let params = ListQuery {
        filter: Some(FilterExpr::Eq(
            FieldPath("provider".to_owned()),
            Value::from("billing@universal".to_string()),
        )),
        include_total: true,
        ..ListQuery::default()
    };
    let rejected = match handle_v1_subscription_plans(state.clone(), crate::NoritoQuery(params))
        .await
    {
        Ok(_) => panic!("public provider filter must not perform unauthenticated alias resolution"),
        Err(error) => error,
    };
    assert!(matches!(
        rejected,
        Error::CollectionQuery(ref error) if error.code == "invalid_filter" && error.message.contains("canonical I105")
    ));
    let resolved =
        resolve_account_alias_with_exact_permission_for_test(&state, &other, "billing@universal");
    assert_eq!(resolved, provider);
    let params = ListQuery {
        filter: Some(FilterExpr::Eq(
            FieldPath("provider".to_owned()),
            Value::from(resolved.to_string()),
        )),
        include_total: true,
        ..ListQuery::default()
    };
    let resp = handle_v1_subscription_plans(state, crate::NoritoQuery(params))
        .await
        .expect("handler ok")
        .into_response();
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    let json: Value = norito::json::from_slice(&body).unwrap();
    let items = json["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(json["total"].as_u64(), Some(1));
    let plan_id = plan_primary_id.to_string();
    assert_eq!(items[0]["id"].as_str(), Some(plan_id.as_str()));
}
#[tokio::test]
async fn handle_v1_subscriptions_filters_status() {
    let provider = ALICE_ID.clone();
    let subscriber = BOB_ID.clone();
    let plan_id: AssetDefinitionId =
        test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554400f6");
    let plan = SubscriptionPlan {
        provider: provider.clone(),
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
            amount: Quantity::from(1_u32),
            asset_definition: test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554400f1"),
        }),
    };
    let active_id: NftId = "sub-active$wonderland.universal".parse().unwrap();
    let paused_id: NftId = "sub-paused$wonderland.universal".parse().unwrap();
    let active_state = SubscriptionState {
        plan_id: plan_id.clone(),
        provider: provider.clone(),
        subscriber: subscriber.clone(),
        status: SubscriptionStatus::Active,
        current_period_start_ms: 0,
        current_period_end_ms: 1_000,
        next_charge_ms: 1_000,
        cancel_at_period_end: false,
        cancel_at_ms: None,
        failure_count: 0,
        usage_accumulated: std::collections::BTreeMap::new(),
        billing_trigger_id: "bill_active".parse().unwrap(),
    };
    let paused_state = SubscriptionState {
        status: SubscriptionStatus::Paused,
        billing_trigger_id: "bill_paused".parse().unwrap(),
        ..active_state.clone()
    };
    let state = state_with_plans_and_subscriptions(
        &(provider),
        &(subscriber),
        vec![(plan_id, plan)],
        vec![
            (active_id.clone(), active_state, None),
            (paused_id.clone(), paused_state, None),
        ],
    );
    let params = ListQuery {
        filter: Some(FilterExpr::And(vec![
            FilterExpr::Eq(
                FieldPath("owned_by".to_owned()),
                Value::from(subscriber.to_string()),
            ),
            FilterExpr::Eq(
                FieldPath("status".to_owned()),
                Value::from("paused".to_string()),
            ),
        ])),
        include_total: false,
        ..ListQuery::default()
    };
    let resp = handle_v1_subscriptions(state, crate::NoritoQuery(params))
        .await
        .expect("handler ok")
        .into_response();
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    let json: Value = norito::json::from_slice(&body).unwrap();
    let items = json["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    let paused_id_str = paused_id.to_string();
    assert_eq!(items[0]["id"].as_str(), Some(paused_id_str.as_str()));
    assert_eq!(items[0]["status"].as_str(), Some("paused"));
}
#[tokio::test]
async fn handle_v1_subscriptions_filters_account_aliases() {
    let provider = ALICE_ID.clone();
    let subscriber = BOB_ID.clone();
    let plan_id: AssetDefinitionId =
        test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554401f6");
    let plan = SubscriptionPlan {
        provider: provider.clone(),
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
            amount: Quantity::from(1_u32),
            asset_definition: test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554401f1"),
        }),
    };
    let active_id: NftId = "sub-alias-active$wonderland.universal".parse().unwrap();
    let paused_id: NftId = "sub-alias-paused$wonderland.universal".parse().unwrap();
    let active_state = SubscriptionState {
        plan_id: plan_id.clone(),
        provider: provider.clone(),
        subscriber: subscriber.clone(),
        status: SubscriptionStatus::Active,
        current_period_start_ms: 0,
        current_period_end_ms: 1_000,
        next_charge_ms: 1_000,
        cancel_at_period_end: false,
        cancel_at_ms: None,
        failure_count: 0,
        usage_accumulated: std::collections::BTreeMap::new(),
        billing_trigger_id: "bill_alias_active".parse().unwrap(),
    };
    let paused_state = SubscriptionState {
        status: SubscriptionStatus::Paused,
        billing_trigger_id: "bill_alias_paused".parse().unwrap(),
        ..active_state.clone()
    };
    let state = state_with_plans_and_subscriptions(
        &(provider),
        &(subscriber),
        vec![(plan_id, plan)],
        vec![
            (active_id, active_state, None),
            (paused_id.clone(), paused_state, None),
        ],
    );
    bind_account_alias_for_test(&state, &provider, "billing@universal");
    bind_account_alias_for_test(&state, &subscriber, "member@universal");
    let params = ListQuery {
        filter: Some(FilterExpr::And(vec![
            FilterExpr::Eq(
                FieldPath("owned_by".to_owned()),
                Value::from("member@universal".to_string()),
            ),
            FilterExpr::Eq(
                FieldPath("provider".to_owned()),
                Value::from("billing@universal".to_string()),
            ),
            FilterExpr::Eq(
                FieldPath("status".to_owned()),
                Value::from("paused".to_string()),
            ),
        ])),
        include_total: false,
        ..ListQuery::default()
    };
    let rejected = match handle_v1_subscriptions(state.clone(), crate::NoritoQuery(params)).await {
        Ok(_) => {
            panic!("public subscriber filter must not perform unauthenticated alias resolution")
        }
        Err(error) => error,
    };
    assert!(matches!(
        rejected,
        Error::CollectionQuery(ref error) if error.code == "invalid_filter" && error.message.contains("canonical I105")
    ));
    let resolved_provider = resolve_account_alias_with_exact_permission_for_test(
        &state,
        &subscriber,
        "billing@universal",
    );
    let resolved_subscriber =
        resolve_account_alias_with_exact_permission_for_test(&state, &provider, "member@universal");
    assert_eq!(resolved_provider, provider);
    assert_eq!(resolved_subscriber, subscriber);
    let provider_alias_only = ListQuery {
        filter: Some(FilterExpr::And(vec![
            FilterExpr::Eq(
                FieldPath("owned_by".to_owned()),
                Value::from(resolved_subscriber.to_string()),
            ),
            FilterExpr::Eq(
                FieldPath("provider".to_owned()),
                Value::from("billing@universal".to_owned()),
            ),
            FilterExpr::Eq(
                FieldPath("status".to_owned()),
                Value::from("paused".to_owned()),
            ),
        ])),
        include_total: false,
        ..ListQuery::default()
    };
    let rejected =
        match handle_v1_subscriptions(state.clone(), crate::NoritoQuery(provider_alias_only)).await
        {
            Ok(_) => {
                panic!("public provider filter must not perform unauthenticated alias resolution")
            }
            Err(error) => error,
        };
    assert!(matches!(
        rejected,
        Error::CollectionQuery(ref error) if error.code == "invalid_filter" && error.message.contains("canonical I105")
    ));
    let params = ListQuery {
        filter: Some(FilterExpr::And(vec![
            FilterExpr::Eq(
                FieldPath("owned_by".to_owned()),
                Value::from(resolved_subscriber.to_string()),
            ),
            FilterExpr::Eq(
                FieldPath("provider".to_owned()),
                Value::from(resolved_provider.to_string()),
            ),
            FilterExpr::Eq(
                FieldPath("status".to_owned()),
                Value::from("paused".to_owned()),
            ),
        ])),
        include_total: false,
        ..ListQuery::default()
    };
    let resp = handle_v1_subscriptions(state, crate::NoritoQuery(params))
        .await
        .expect("handler ok")
        .into_response();
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    let json: Value = norito::json::from_slice(&body).unwrap();
    let items = json["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    let paused_id_str = paused_id.to_string();
    assert_eq!(items[0]["id"].as_str(), Some(paused_id_str.as_str()));
    assert_eq!(items[0]["status"].as_str(), Some("paused"));
}
#[tokio::test]
async fn handle_v1_subscription_get_includes_invoice() {
    let provider = ALICE_ID.clone();
    let subscriber = BOB_ID.clone();
    let plan_id: AssetDefinitionId =
        test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554400f7");
    let plan = SubscriptionPlan {
        provider: provider.clone(),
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
            amount: Quantity::from(1_u32),
            asset_definition: test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554400f1"),
        }),
    };
    let subscription_id: NftId = "sub-invoice$wonderland.universal".parse().unwrap();
    let subscription_state = SubscriptionState {
        plan_id: plan_id.clone(),
        provider: provider.clone(),
        subscriber: subscriber.clone(),
        status: SubscriptionStatus::Active,
        current_period_start_ms: 0,
        current_period_end_ms: 1_000,
        next_charge_ms: 1_000,
        cancel_at_period_end: false,
        cancel_at_ms: None,
        failure_count: 0,
        usage_accumulated: std::collections::BTreeMap::new(),
        billing_trigger_id: "bill_invoice".parse().unwrap(),
    };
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
        &(provider),
        &(subscriber),
        vec![(plan_id, plan)],
        vec![(
            subscription_id.clone(),
            subscription_state,
            Some(invoice.clone()),
        )],
    );
    let resp = handle_v1_subscription_get(state, subscription_id.clone())
        .await
        .expect("handler ok")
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
        state_with_plans_and_subscriptions(&(provider), &(subscriber), Vec::new(), Vec::new());
    let queue = test_queue();
    let plan_id: AssetDefinitionId =
        test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554400f8");
    let plan = sample_plan(provider.clone());
    let req = SubscriptionPlanCreateRequest {
        authority: provider,
        plan_id: plan_id.clone(),
        plan,
    };
    let resp = handle_post_v1_subscription_plan(queue.clone(), state, NoritoJson(req))
        .await
        .expect("handler ok")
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
        &(provider),
        &(subscriber),
        vec![(plan_id.clone(), plan)],
        Vec::new(),
    );
    let subscription_id: NftId = "sub-create$wonderland.universal".parse().unwrap();
    let req = SubscriptionCreateRequest {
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
        .expect("handler ok")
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
        &(provider),
        &(subscriber),
        vec![(plan_id, plan)],
        vec![
            (active_id.clone(), active_state, None),
            (paused_id.clone(), paused_state, None),
            (keep_id.clone(), keep_state.clone(), None),
        ],
    );
    let pause_req = SubscriptionActionRequest {
        authority: subscriber.clone(),
        charge_at_ms: None,
        cancel_mode: None,
    };
    let resp =
        handle_post_v1_subscription_pause(state.clone(), active_id.clone(), NoritoJson(pause_req))
            .await
            .expect("pause ok")
            .into_response();
    let pause = assert_action_draft(resp, &active_id, &subscriber, "pause", "none").await;
    assert_eq!(
        pause["details"]["resulting_subscription"]["status"]["status"].as_str(),
        Some("paused")
    );
    let resume_req = SubscriptionActionRequest {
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
    .expect("resume ok")
    .into_response();
    let resume = assert_action_draft(resp, &paused_id, &subscriber, "resume", "register").await;
    assert_eq!(
        resume["details"]["effective_charge_ms"].as_u64(),
        Some(5_000)
    );
    let cancel_req = SubscriptionActionRequest {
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
    .expect("cancel ok")
    .into_response();
    let cancel = assert_action_draft(resp, &active_id, &subscriber, "cancel", "none").await;
    assert_eq!(
        cancel["details"]["resulting_subscription"]["status"]["status"].as_str(),
        Some("canceled")
    );
    register_interface_billing(&state, &keep_id, &keep_state);
    let keep_req = SubscriptionActionRequest {
        authority: subscriber.clone(),
        charge_at_ms: None,
        cancel_mode: None,
    };
    let resp =
        handle_post_v1_subscription_keep(state.clone(), keep_id.clone(), NoritoJson(keep_req))
            .await
            .expect("keep ok")
            .into_response();
    assert_action_draft(resp, &keep_id, &subscriber, "keep", "none").await;
    let charge_req = SubscriptionActionRequest {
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
    .expect("charge-now ok")
    .into_response();
    let charge = assert_action_draft(resp, &active_id, &subscriber, "charge_now", "register").await;
    assert_eq!(
        charge["details"]["effective_charge_ms"].as_u64(),
        Some(9_000)
    );
    let queue = test_queue();
    let usage_req = SubscriptionUsageRequest {
        authority: subscriber,
        unit_key: "requests".parse().unwrap(),
        delta: Quantity::from(5_u32),
        usage_trigger_id: None,
    };
    let resp = handle_post_v1_subscription_usage(
        queue.clone(),
        state,
        active_id.clone(),
        NoritoJson(usage_req),
    )
    .await
    .expect("usage ok")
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
        &(provider),
        &(subscriber),
        vec![(plan_id, plan)],
        vec![(subscription_id.clone(), subscription_state.clone(), None)],
    );
    register_interface_billing(&state, &subscription_id, &subscription_state);
    let req = SubscriptionActionRequest {
        authority: subscriber.clone(),
        charge_at_ms: None,
        cancel_mode: Some(SubscriptionCancelMode::PeriodEnd),
    };
    let resp =
        handle_post_v1_subscription_cancel(state.clone(), subscription_id.clone(), NoritoJson(req))
            .await
            .expect("cancel at period end ok")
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
    let nft = view
        .world()
        .nft(&subscription_id)
        .expect("subscription nft should exist");
    let updated_state = subscription_state_from_metadata(&nft.content)
        .unwrap()
        .expect("subscription metadata present");
    assert_eq!(updated_state.status, SubscriptionStatus::Active);
    assert!(!updated_state.cancel_at_period_end);
    assert_eq!(updated_state.cancel_at_ms, None);
}
#[test]
fn subscription_mutation_requests_reject_private_key_and_unknown_fields() {
    let plan = SubscriptionPlanCreateRequest {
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
        norito::json::from_value::<SubscriptionPlanCreateRequest>(Value::Object(plan_value))
            .is_err()
    );
    let create = SubscriptionCreateRequest {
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
        norito::json::from_value::<SubscriptionCreateRequest>(Value::Object(create_value)).is_err()
    );
    let action = SubscriptionActionRequest {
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
        norito::json::from_value::<SubscriptionActionRequest>(Value::Object(action_value)).is_err()
    );
    let usage = SubscriptionUsageRequest {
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
        norito::json::from_value::<SubscriptionUsageRequest>(Value::Object(usage_value)).is_err()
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
    assert!(
        norito::json::from_str::<SubscriptionCancelMode>(r#""period_end""#).is_err(),
        "legacy string cancellation modes must not decode"
    );
}
#[tokio::test]
async fn subscription_action_routes_reject_irrelevant_or_defaulted_options() {
    let provider = ALICE_ID.clone();
    let subscriber = BOB_ID.clone();
    let plan_id = test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554405fa");
    let subscription_id: NftId = "sub-strict-action$wonderland.universal".parse().unwrap();
    let state = state_with_plans_and_subscriptions(
        &(provider),
        &(subscriber),
        vec![(plan_id.clone(), sample_plan(provider.clone()))],
        vec![(
            subscription_id.clone(),
            sample_subscription_state(
                plan_id,
                provider.clone(),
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
        NoritoJson(SubscriptionActionRequest {
            authority: subscriber.clone(),
            charge_at_ms: Some(1_000),
            cancel_mode: None,
        }),
    )
    .await;
    assert!(pause.is_err(), "pause must reject charge options");
    let cancel = handle_post_v1_subscription_cancel(
        state,
        subscription_id,
        NoritoJson(SubscriptionActionRequest {
            authority: subscriber,
            charge_at_ms: None,
            cancel_mode: None,
        }),
    )
    .await;
    assert!(
        cancel.is_err(),
        "cancel must not default an omitted cancellation mode"
    );
}

#[tokio::test]
async fn subscription_rescheduling_preserves_outstanding_invoices_and_fixed_mandates() {
    let provider = ALICE_ID.clone();
    let subscriber = BOB_ID.clone();
    let plan_id = test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554400fa");
    let plan = sample_plan(provider.clone());
    let id: NftId = "sub-retry$wonderland.universal".parse().unwrap();
    let mut row = sample_subscription_state(
        plan_id.clone(),
        provider.clone(),
        subscriber.clone(),
        SubscriptionStatus::Active,
        "bill_failed".parse().unwrap(),
    );
    let metadata = Metadata::default();
    assert!(ensure_no_pending_invoice(&row, &metadata, &provider).is_err());
    assert!(ensure_no_pending_invoice(&row, &metadata, &subscriber).is_ok());
    let request = || {
        NoritoJson(SubscriptionActionRequest {
            authority: subscriber.clone(),
            charge_at_ms: None,
            cancel_mode: None,
        })
    };
    let snapshot = |row: &SubscriptionState, invoice| {
        state_with_plans_and_subscriptions(
            &provider,
            &subscriber,
            vec![(plan_id.clone(), plan.clone())],
            vec![(id.clone(), row.clone(), invoice)],
        )
    };
    assert!(resolve_subscription_schedule(plan.billing, Some(1), true).is_err());
    assert_eq!(
        resolve_subscription_schedule(plan.billing, Some(1), false).unwrap(),
        1
    );
    // A first failure may still be inside grace with status Active.
    row.failure_count = 1;
    let state = snapshot(&row, None);
    assert!(
        handle_post_v1_subscription_pause(state.clone(), id.clone(), request())
            .await
            .is_err()
    );
    assert!(
        handle_post_v1_subscription_charge_now(state, id.clone(), request())
            .await
            .is_err()
    );
    row.failure_count = 0;
    row.status = SubscriptionStatus::PastDue;
    assert!(ensure_no_pending_invoice(&row, &metadata, &subscriber).is_err());
    row.status = SubscriptionStatus::Paused;
    let failed = SubscriptionInvoice {
        subscription_nft_id: id.clone(),
        period_start_ms: 0,
        period_end_ms: 1_000,
        attempted_at_ms: 1_001,
        amount: Quantity::from(10_u32),
        asset_definition: test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554400f1"),
        status: SubscriptionInvoiceStatus::Failed,
        tx_hash: None,
    };
    assert!(
        handle_post_v1_subscription_resume(snapshot(&row, Some(failed)), id.clone(), request())
            .await
            .is_err()
    );
    // A root without this profile cannot downgrade an existing mandate.
    row.billing_trigger_id = "sub_fixed_reserved".parse().unwrap();
    assert!(
        handle_post_v1_subscription_resume(snapshot(&row, None), id.clone(), request())
            .await
            .is_err()
    );
    row.status = SubscriptionStatus::Active;
    assert!(
        handle_post_v1_subscription_charge_now(snapshot(&row, None), id.clone(), request())
            .await
            .is_err()
    );
    assert_eq!(
        billing_program(true, NonZeroU64::MIN),
        fixed_billing::executable()
    );
    assert_ne!(
        billing_program(false, NonZeroU64::MIN),
        fixed_billing::executable()
    );
}

#[tokio::test]
async fn subscription_selected_fixed_draft_binds_the_signed_program_and_schedule() {
    use iroha_data_model::{block::BlockHeader, isi::decode_instruction_from_pair};
    let subscriber = BOB_ID.clone();
    let provider = ALICE_ID.clone();
    let plan_id = test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554400fa");
    let mut plan = sample_plan(provider.clone());
    plan.billing.max_failures = 3;
    plan.billing.retry_backoff_ms = 500;
    let state = state_with_plans_and_subscriptions(
        &provider,
        &subscriber,
        vec![(plan_id.clone(), plan.clone())],
        vec![],
    );
    let id: NftId = "sub-advance$wonderland.universal".parse().unwrap();
    let due = network_time_ms().unwrap().checked_add(86_400_000).unwrap();
    let request = |billing_trigger_id| {
        NoritoJson(SubscriptionCreateRequest {
            authority: subscriber.clone(),
            subscription_id: id.clone(),
            plan_id: plan_id.clone(),
            billing_trigger_id,
            usage_trigger_id: None,
            first_charge_ms: Some(due),
            grant_usage_to_provider: None,
        })
    };
    let baseline = handle_post_v1_subscription_create(state.clone(), request(None))
        .await
        .unwrap()
        .0;
    assert!(!fixed_billing::is_anchored(&baseline.billing_trigger_id));
    let change = iroha_core::runtime::draft_addition(
        &state.world_view(),
        state.network_id,
        ivm::syscalls::SUBSCRIPTION_BILLING_HOST_PROFILE,
        1,
        [0x51; 32],
    )
    .unwrap();
    {
        let mut block = state.block(BlockHeader::new(NonZeroU64::MIN, None, None, 0, 0));
        let mut tx = block.transaction();
        tx.world_mut_for_testing()
            .apply_runtime_change_set_for_testing(&change)
            .unwrap();
        tx.apply();
        block.commit_empty_block_for_testing().unwrap();
    }
    assert!(fixed_billing::selected(&state.world_view()));
    assert!(
        handle_post_v1_subscription_create(
            state.clone(),
            request(Some(baseline.billing_trigger_id))
        )
        .await
        .is_err()
    );
    let draft = handle_post_v1_subscription_create(state.clone(), request(None))
        .await
        .unwrap()
        .0;
    let row = &draft.resulting_subscription;
    assert_eq!(row.current_period_start_ms, due);
    assert_eq!(row.current_period_end_ms, due + 1_000);
    assert_eq!(row.next_charge_ms, due);
    let derived = fixed_billing::trigger_id(&id, row, &plan, due).unwrap();
    assert_eq!(row.billing_trigger_id, derived);
    assert_eq!(draft.billing_trigger_id, derived);
    let repeated = handle_post_v1_subscription_create(state, request(Some(derived.clone())))
        .await
        .unwrap()
        .0;
    let expected_trigger = build_billing_trigger(
        derived,
        subscriber.clone(),
        id.clone(),
        due,
        fixed_billing::executable(),
        Some(&plan),
    );
    assert_eq!(
        expected_trigger.metadata().get(&*SUBSCRIPTION_PLAN_KEY),
        Some(&IrohaJson::new(plan.clone()))
    );
    let mut metadata = Metadata::default();
    metadata.insert(SubscriptionRevision::INITIAL.key(), IrohaJson::new(true));
    metadata.insert((*SUBSCRIPTION_KEY).clone(), IrohaJson::new(row.clone()));
    let expected = [
        InstructionBox::from(Register::nft(Nft::new(id.clone(), metadata))),
        InstructionBox::from(Register::trigger(expected_trigger)),
    ];
    for instructions in [&draft.tx_instructions, &repeated.tx_instructions] {
        assert_eq!(instructions.len(), expected.len());
        for (wire, instruction) in instructions.iter().zip(&expected) {
            let bytes = hex::decode(&wire.payload_hex).unwrap();
            assert_eq!(
                &decode_instruction_from_pair(&wire.wire_id, &bytes).unwrap(),
                instruction
            );
        }
    }
}

#[test]
fn subscription_draft_plan_requires_current_ownership_and_global_scope() {
    let plan_id = test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554400fa");
    let state = |provider| {
        state_with_plans_and_subscriptions(
            &ALICE_ID,
            &BOB_ID,
            vec![(plan_id.clone(), sample_plan(provider))],
            vec![],
        )
    };
    let owned = state(ALICE_ID.clone());
    assert_eq!(
        subscription_draft_plan(&owned.world_view(), &plan_id).unwrap(),
        sample_plan(ALICE_ID.clone())
    );
    let rebound = state(BOB_ID.clone());
    let unbound = World::default();
    for (result, expected) in [
        (
            subscription_draft_plan(&rebound.world_view(), &plan_id),
            "subscription plan owner does not match provider",
        ),
        (
            subscription_draft_plan(&unbound.view(), &plan_id),
            "subscription billing requires a committed global root",
        ),
    ] {
        let Err(Error::Query(iroha_data_model::ValidationFail::QueryFailed(
            iroha_data_model::query::error::QueryExecutionFail::Conversion(message),
        ))) = result
        else {
            panic!("expected draft rejection for {expected}");
        };
        assert_eq!(message, expected);
    }
}

#[tokio::test]
async fn subscription_charge_now_rejects_a_different_enrolled_provider() {
    let id: NftId = "sub-provider$wonderland.universal".parse().unwrap();
    let plan_id = test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554400fa");
    let row = sample_subscription_state(
        plan_id.clone(),
        iroha_test_samples::CARPENTER_ID.clone(),
        BOB_ID.clone(),
        SubscriptionStatus::Active,
        "bill_provider".parse().unwrap(),
    );
    let state = state_with_plans_and_subscriptions(
        &ALICE_ID,
        &BOB_ID,
        vec![(plan_id, sample_plan(ALICE_ID.clone()))],
        vec![(id.clone(), row, None)],
    );
    let response = handle_post_v1_subscription_charge_now(
        state,
        id,
        NoritoJson(SubscriptionActionRequest {
            authority: BOB_ID.clone(),
            charge_at_ms: None,
            cancel_mode: None,
        }),
    )
    .await;
    assert!(matches!(
        response,
        Err(Error::Query(iroha_data_model::ValidationFail::QueryFailed(
            iroha_data_model::query::error::QueryExecutionFail::Conversion(message),
        ))) if message == "subscription mandate has a different provider"
    ));
}

fn sign_subscription_action(
    state: &CoreState,
    draft: &SubscriptionActionResponse,
    created_ms: u64,
) -> iroha_data_model::transaction::SignedTransaction {
    use iroha_data_model::{
        isi::decode_instruction_from_pair,
        transaction::{FeePaymentIntent, TransactionBuilder},
    };
    let instructions = draft
        .tx_instructions
        .iter()
        .map(|wire| {
            decode_instruction_from_pair(&wire.wire_id, &hex::decode(&wire.payload_hex).unwrap())
                .unwrap()
        })
        .collect::<Vec<_>>();
    let mut builder = TransactionBuilder::new(
        state.network_id,
        draft.authority.clone(),
        FeePaymentIntent::authority(Vec::new(), None),
    );
    builder.set_creation_time(std::time::Duration::from_millis(created_ms));
    builder
        .with_instructions(instructions)
        .sign(iroha_test_samples::BOB_KEYPAIR.private_key())
}

fn register_interface_billing(state: &CoreState, id: &NftId, row: &SubscriptionState) {
    use iroha_core::smartcontracts::Execute;
    use iroha_data_model::block::BlockHeader;

    let trigger = build_billing_trigger(
        row.billing_trigger_id.clone(),
        row.subscriber.clone(),
        id.clone(),
        row.next_charge_ms,
        billing_program(false, state.ivm_admission_cycle_limit()),
        None,
    );
    let mut block = state.block(BlockHeader::new(NonZeroU64::MIN, None, None, 0, 0));
    let mut tx = block.transaction();
    Register::trigger(trigger)
        .execute(&row.subscriber, &mut tx)
        .unwrap();
    tx.apply();
    block.commit_world_overlay_for_testing().unwrap();
}

#[test]
fn subscription_interface_guard_checks_the_exact_program_at_its_registered_limit() {
    for limit in [NonZeroU64::MIN, NonZeroU64::new(17).unwrap()] {
        let program = billing_program(false, limit);
        assert!(is_interface_billing_program(&program));
        let mut extended = program.as_ref().to_vec();
        extended.extend_from_slice(&[0; 4]);
        assert!(!is_interface_billing_program(&IvmBytecode::from_compiled(
            extended
        )));
        let usage = ivm_syscall_program(ivm::syscalls::SYSCALL_SUBSCRIPTION_RECORD_USAGE, limit);
        assert!(!is_interface_billing_program(&usage));
    }
    assert!(!is_interface_billing_program(&fixed_billing::executable()));
}

#[tokio::test]
async fn subscription_signed_keep_cannot_reopen_interface_billing_after_automatic_closure() {
    use iroha_core::smartcontracts::Execute;
    use iroha_data_model::{
        block::BlockHeader, isi::error::InstructionExecutionError, query::error::FindError,
    };
    let provider = ALICE_ID.clone();
    let subscriber = BOB_ID.clone();
    let id: NftId = "sub-interface-end$wonderland.universal".parse().unwrap();
    let plan_id = test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554400fa");
    let mut row = sample_subscription_state(
        plan_id.clone(),
        provider.clone(),
        subscriber.clone(),
        SubscriptionStatus::Active,
        "bill_interface_end".parse().unwrap(),
    );
    let invoice = SubscriptionInvoice {
        subscription_nft_id: id.clone(),
        period_start_ms: 0,
        period_end_ms: 1_000,
        attempted_at_ms: 0,
        amount: Quantity::from(10_u32),
        asset_definition: test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554400f1"),
        status: SubscriptionInvoiceStatus::Paid,
        tx_hash: None,
    };
    let state = state_with_plans_and_subscriptions(
        &provider,
        &subscriber,
        vec![(plan_id, sample_plan(provider.clone()))],
        vec![(id.clone(), row.clone(), Some(invoice.clone()))],
    );
    let request = |cancel_mode| {
        NoritoJson(SubscriptionActionRequest {
            authority: subscriber.clone(),
            charge_at_ms: None,
            cancel_mode,
        })
    };
    let schedule = || {
        handle_post_v1_subscription_cancel(
            state.clone(),
            id.clone(),
            request(Some(SubscriptionCancelMode::PeriodEnd)),
        )
    };
    let keep = || handle_post_v1_subscription_keep(state.clone(), id.clone(), request(None));
    assert!(schedule().await.is_err());
    register_interface_billing(&state, &id, &row);
    let header = |time| BlockHeader::new(NonZeroU64::MIN, None, None, time, 0);
    let guard = InstructionBox::from(SetKeyValue::trigger(
        row.billing_trigger_id.clone(),
        (*SUBSCRIPTION_TRIGGER_REF_KEY).clone(),
        IrohaJson::new(SubscriptionTriggerRef {
            subscription_nft_id: id.clone(),
        }),
    ));
    let cancel = schedule().await.unwrap().0;
    assert_eq!(cancel.details.billing_trigger_operation, "none");
    assert_eq!(cancel.tx_instructions.len(), 4);
    let scheduled = sign_subscription_action(&state, &cancel, 1);
    assert_eq!(
        scheduled.instructions().explicit_instructions().nth(3),
        Some(&guard)
    );
    scheduled.verify_signature().unwrap();
    assert_eq!(scheduled.authority(), &subscriber);
    {
        let mut block = state.block(header(1));
        let mut tx = block.transaction();
        for instruction in scheduled.instructions().explicit_instructions() {
            instruction
                .clone()
                .execute(scheduled.authority(), &mut tx)
                .unwrap();
        }
        tx.apply();
        block.commit_world_overlay_for_testing().unwrap();
    }
    row = cancel.details.resulting_subscription;
    assert!(row.cancel_at_period_end);
    let draft = keep().await.unwrap().0;
    assert_eq!(draft.details.billing_trigger_operation, "none");
    assert_eq!(draft.tx_instructions.len(), 4);
    let signed = sign_subscription_action(&state, &draft, 2);
    assert_eq!(
        signed.instructions().explicit_instructions().nth(3),
        Some(&guard)
    );
    signed.verify_signature().unwrap();
    assert_eq!(signed.authority(), &subscriber);
    // Apply the advance callback's terminal writes at the paid period's end.
    // The original invoice and the scheduled owner's revision remain intact.
    row.status = SubscriptionStatus::Canceled;
    row.cancel_at_period_end = false;
    row.cancel_at_ms = None;
    {
        let mut block = state.block(header(1_000));
        let mut tx = block.transaction();
        SetKeyValue::nft(
            id.clone(),
            (*SUBSCRIPTION_KEY).clone(),
            IrohaJson::new(row.clone()),
        )
        .execute(&subscriber, &mut tx)
        .unwrap();
        Unregister::trigger(row.billing_trigger_id.clone())
            .execute(&subscriber, &mut tx)
            .unwrap();
        tx.apply();
        block.commit_world_overlay_for_testing().unwrap();
    }
    {
        let mut block = state.block(header(1_001));
        let mut tx = block.transaction();
        let (index, error) = signed
            .instructions()
            .explicit_instructions()
            .enumerate()
            .find_map(|(i, instruction)| {
                instruction
                    .clone()
                    .execute(signed.authority(), &mut tx)
                    .err()
                    .map(|error| (i, error))
            })
            .expect("Keep signed before closure must fail");
        assert_eq!(index, 3);
        assert!(
            matches!(error, InstructionExecutionError::Find(FindError::Trigger(ref id)) if id == &row.billing_trigger_id),
            "{error:?}"
        );
    }
    assert!(keep().await.is_err());
    assert!(schedule().await.is_err());
    let world = state.world_view();
    let nft = world.nfts().get(&id).unwrap();
    assert_eq!(
        subscription_state_from_metadata(&nft.content)
            .unwrap()
            .unwrap(),
        row
    );
    assert_eq!(
        subscription_invoice_from_metadata(&nft.content)
            .unwrap()
            .unwrap(),
        invoice
    );
    assert_eq!(
        subscription_revision(&row, &nft.content).unwrap(),
        SubscriptionRevision::INITIAL.next(false).unwrap()
    );
    assert!(
        world
            .triggers()
            .time_triggers()
            .get(&row.billing_trigger_id)
            .is_none()
    );
}

#[tokio::test]
async fn subscription_fixed_cancellation_and_keep_require_the_exact_live_one_shot() {
    use iroha_core::smartcontracts::Execute;
    use iroha_data_model::{block::BlockHeader, isi::decode_instruction_from_pair};

    let provider = ALICE_ID.clone();
    let subscriber = BOB_ID.clone();
    let id: NftId = "sub-retain$wonderland.universal".parse().unwrap();
    let plan_id = test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554400fa");
    let mut plan = sample_plan(provider.clone());
    plan.billing.max_failures = 3;
    plan.billing.retry_backoff_ms = 500;
    let due = network_time_ms().unwrap() + 86_400_000;
    let mut row = sample_subscription_state(
        plan_id.clone(),
        provider.clone(),
        subscriber.clone(),
        SubscriptionStatus::Active,
        "pending".parse().unwrap(),
    );
    row.current_period_start_ms = due;
    row.current_period_end_ms = due + 1_000;
    row.next_charge_ms = due;
    row.billing_trigger_id = fixed_billing::trigger_id(&id, &row, &plan, due).unwrap();
    let request = |cancel_mode| {
        NoritoJson(SubscriptionActionRequest {
            authority: subscriber.clone(),
            charge_at_ms: None,
            cancel_mode,
        })
    };
    for keep in [false, true] {
        row.cancel_at_period_end = keep;
        row.cancel_at_ms = keep.then_some(row.current_period_end_ms);
        let state = state_with_plans_and_subscriptions(
            &provider,
            &subscriber,
            vec![(plan_id.clone(), plan.clone())],
            vec![(id.clone(), row.clone(), None)],
        );
        assert!(
            subscription_cancellation_guard(&state.world_view(), &id, &row, &subscriber).is_err()
        );
        let change = iroha_core::runtime::draft_addition(
            &state.world_view(),
            state.network_id,
            ivm::syscalls::SUBSCRIPTION_BILLING_HOST_PROFILE,
            1,
            [0x51; 32],
        )
        .unwrap();
        {
            let mut block = state.block(BlockHeader::new(NonZeroU64::MIN, None, None, 0, 0));
            let mut tx = block.transaction();
            tx.world_mut_for_testing()
                .apply_runtime_change_set_for_testing(&change)
                .unwrap();
            Register::trigger(build_billing_trigger(
                row.billing_trigger_id.clone(),
                subscriber.clone(),
                id.clone(),
                due,
                fixed_billing::executable(),
                Some(&plan),
            ))
            .execute(&subscriber, &mut tx)
            .unwrap();
            tx.apply();
            block.commit_empty_block_for_testing().unwrap();
        }
        assert!(
            subscription_cancellation_guard(&state.world_view(), &id, &row, &provider).is_err()
        );
        let other_id: NftId = "other$wonderland.universal".parse().unwrap();
        assert!(
            subscription_cancellation_guard(&state.world_view(), &other_id, &row, &subscriber)
                .is_err()
        );
        if keep {
            assert!(
                handle_post_v1_subscription_pause(state.clone(), id.clone(), request(None))
                    .await
                    .is_err()
            );
        }
        let draft = if keep {
            handle_post_v1_subscription_keep(state.clone(), id.clone(), request(None)).await
        } else {
            handle_post_v1_subscription_cancel(
                state.clone(),
                id.clone(),
                request(Some(SubscriptionCancelMode::PeriodEnd)),
            )
            .await
        }
        .unwrap()
        .0;
        assert_eq!(draft.details.billing_trigger_operation, "none");
        assert_eq!(
            draft.details.resulting_subscription.cancel_at_period_end,
            !keep
        );
        assert_eq!(draft.tx_instructions.len(), 4);
        let guard = &draft.tx_instructions[3];
        assert_eq!(
            decode_instruction_from_pair(&guard.wire_id, &hex::decode(&guard.payload_hex).unwrap())
                .unwrap(),
            InstructionBox::from(SetKeyValue::trigger(
                row.billing_trigger_id.clone(),
                (*SUBSCRIPTION_TRIGGER_REF_KEY).clone(),
                IrohaJson::new(SubscriptionTriggerRef {
                    subscription_nft_id: id.clone()
                }),
            ))
        );
    }
}

#[tokio::test]
async fn subscription_pause_can_only_be_consumed_once_even_after_another_pause() {
    use iroha_core::smartcontracts::Execute;
    use iroha_data_model::{
        block::BlockHeader, isi::error::InstructionExecutionError, query::error::FindError,
        transaction::SignedTransaction,
    };

    let provider = ALICE_ID.clone();
    let subscriber = BOB_ID.clone();
    let id: NftId = "sub-resume$wonderland.universal".parse().unwrap();
    let plan_id = test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554400fa");
    let mut plan = sample_plan(provider.clone());
    plan.billing.max_failures = 3;
    plan.billing.retry_backoff_ms = 500;
    let due = network_time_ms().unwrap() + 86_400_000;
    let mut row = sample_subscription_state(
        plan_id.clone(),
        provider.clone(),
        subscriber.clone(),
        SubscriptionStatus::Paused,
        "pending".parse().unwrap(),
    );
    row.current_period_start_ms = due;
    row.current_period_end_ms = due + 1_000;
    row.next_charge_ms = due;
    row.billing_trigger_id = fixed_billing::trigger_id(&id, &row, &plan, due).unwrap();
    let request = |charge_at_ms, cancel_mode| {
        NoritoJson(SubscriptionActionRequest {
            authority: subscriber.clone(),
            charge_at_ms,
            cancel_mode,
        })
    };
    let header = |height| BlockHeader::new(NonZeroU64::new(height).unwrap(), None, None, height, 0);
    for (cancel_first, duplicate_pause) in [(true, false), (false, false), (false, true)] {
        let state = state_with_plans_and_subscriptions(
            &provider,
            &subscriber,
            vec![(plan_id.clone(), plan.clone())],
            vec![(id.clone(), row.clone(), None)],
        );
        let change = iroha_core::runtime::draft_addition(
            &state.world_view(),
            state.network_id,
            ivm::syscalls::SUBSCRIPTION_BILLING_HOST_PROFILE,
            1,
            [0x52; 32],
        )
        .unwrap();
        {
            let mut block = state.block(header(1));
            let mut tx = block.transaction();
            tx.world_mut_for_testing()
                .apply_runtime_change_set_for_testing(&change)
                .unwrap();
            tx.apply();
            block.commit_empty_block_for_testing().unwrap();
        }
        let sign = |draft: &SubscriptionActionResponse, created_ms| {
            sign_subscription_action(&state, draft, created_ms)
        };
        // Verify the original signed carrier, then execute its instructions in
        // order in one Core overlay. Rejection must roll back the row write.
        let apply = |height, signed: &SignedTransaction| {
            signed.verify_signature().unwrap();
            assert_eq!(signed.authority(), &subscriber);
            let mut block = state.block(header(height));
            let mut tx = block.transaction();
            for (index, instruction) in signed.instructions().explicit_instructions().enumerate() {
                if let Err(error) = instruction.clone().execute(signed.authority(), &mut tx) {
                    let InstructionExecutionError::Find(FindError::MetadataKey(key)) = error else {
                        panic!("unexpected failure at instruction {index}: {error:?}");
                    };
                    assert_eq!(index, 1, "the revision removal must reject the draft");
                    return Err(key);
                }
            }
            tx.apply();
            block.commit_empty_block_for_testing().unwrap();
            Ok(())
        };
        let current = || {
            let world = state.world_view();
            let nft = world.nfts().get(&id).unwrap();
            subscription_state_from_metadata(&nft.content)
                .unwrap()
                .unwrap()
        };
        let stale = handle_post_v1_subscription_resume(
            state.clone(),
            id.clone(),
            request(Some(due + 10_000), None),
        )
        .await
        .unwrap()
        .0;
        let cancel = handle_post_v1_subscription_cancel(
            state.clone(),
            id.clone(),
            request(None, Some(SubscriptionCancelMode::Immediate)),
        )
        .await
        .unwrap()
        .0;
        let winner = if cancel_first {
            cancel.clone()
        } else {
            handle_post_v1_subscription_resume(state.clone(), id.clone(), request(Some(due), None))
                .await
                .unwrap()
                .0
        };
        let signed_stale = sign(&stale, 1);
        let signed_cancel = sign(&cancel, 2);
        let signed_winner = if cancel_first {
            signed_cancel.clone()
        } else {
            sign(&winner, 2)
        };
        assert!(signed_stale.creation_time() < signed_winner.creation_time());
        let paused = SubscriptionRevision::INITIAL.next(true).unwrap();
        apply(2, &signed_winner).unwrap();
        assert_eq!(apply(3, &signed_stale).unwrap_err(), paused.key());
        assert_eq!(current(), winner.details.resulting_subscription);
        assert!(
            state
                .world_view()
                .triggers()
                .time_triggers()
                .get(&stale.details.billing_trigger_id)
                .is_none()
        );
        if cancel_first {
            assert_eq!(current().status, SubscriptionStatus::Canceled);
            assert!(
                state
                    .world_view()
                    .triggers()
                    .time_triggers()
                    .get(&row.billing_trigger_id)
                    .is_none()
            );
            continue;
        }
        assert_eq!(apply(3, &signed_cancel).unwrap_err(), paused.key());
        let pause =
            handle_post_v1_subscription_pause(state.clone(), id.clone(), request(None, None))
                .await
                .unwrap()
                .0;
        // Independent draft requests may share a snapshot but be signed in
        // different transactions. Only one may consume this live generation.
        let concurrent_pause =
            handle_post_v1_subscription_pause(state.clone(), id.clone(), request(None, None))
                .await
                .unwrap()
                .0;
        let signed_pause = sign(&pause, 2);
        let signed_concurrent = sign(&concurrent_pause, 3);
        assert_ne!(
            signed_pause.hash_as_entrypoint(),
            signed_concurrent.hash_as_entrypoint()
        );
        apply(3, &signed_pause).unwrap();
        assert_eq!(current(), row);
        assert_eq!(apply(4, &signed_stale).unwrap_err(), paused.key());
        assert_eq!(apply(4, &signed_cancel).unwrap_err(), paused.key());
        assert_eq!(current(), row);
        let fresh = handle_post_v1_subscription_resume(
            state.clone(),
            id.clone(),
            request(Some(due + 10_000), None),
        )
        .await
        .unwrap()
        .0;
        let signed_fresh = sign(&fresh, 3);
        if duplicate_pause {
            let same_due = handle_post_v1_subscription_resume(
                state.clone(),
                id.clone(),
                request(Some(due), None),
            )
            .await
            .unwrap()
            .0;
            apply(4, &sign(&same_due, 4)).unwrap();
            let live = paused.next(false).unwrap();
            assert_eq!(
                apply(5, &signed_concurrent).unwrap_err(),
                live.key(),
                "a second pause for the previous live generation must not recreate its consumed marker"
            );
            assert_eq!(
                apply(5, &signed_fresh).unwrap_err(),
                live.next(true).unwrap().key()
            );
            assert_eq!(current(), same_due.details.resulting_subscription);
            assert!(
                state
                    .world_view()
                    .triggers()
                    .time_triggers()
                    .get(&same_due.details.billing_trigger_id)
                    .is_some()
            );
            continue;
        }
        apply(4, &signed_fresh).unwrap();
        assert_eq!(current(), fresh.details.resulting_subscription);
        assert!(
            state
                .world_view()
                .triggers()
                .time_triggers()
                .get(&fresh.details.billing_trigger_id)
                .is_some()
        );
    }
}

#[test]
fn subscription_revision_requires_one_matching_canonical_key() {
    let mut row = sample_subscription_state(
        test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554400fa"),
        ALICE_ID.clone(),
        BOB_ID.clone(),
        SubscriptionStatus::Active,
        "bill_revision".parse().unwrap(),
    );
    let mut metadata = Metadata::default();
    assert!(subscription_revision(&row, &metadata).is_err());
    let live = SubscriptionRevision::INITIAL;
    let pause = live.next(true).unwrap();
    metadata.insert(live.key(), IrohaJson::new(false));
    assert!(subscription_revision(&row, &metadata).is_err());
    metadata.insert(live.key(), IrohaJson::new(true));
    assert_eq!(subscription_revision(&row, &metadata).unwrap(), live);
    metadata.insert(pause.key(), IrohaJson::new(true));
    assert!(subscription_revision(&row, &metadata).is_err());
    metadata.remove(&live.key());
    assert!(subscription_revision(&row, &metadata).is_err());
    row.status = SubscriptionStatus::Paused;
    assert_eq!(subscription_revision(&row, &metadata).unwrap(), pause);
    metadata.insert(
        "subscription_pause_01".parse().unwrap(),
        IrohaJson::new(true),
    );
    assert!(subscription_revision(&row, &metadata).is_err());
}

#[test]
fn subscription_revision_exhaustion_still_allows_immediate_cancellation() {
    let id: NftId = "sub-last$wonderland.universal".parse().unwrap();
    let row = sample_subscription_state(
        test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554400fa"),
        ALICE_ID.clone(),
        BOB_ID.clone(),
        SubscriptionStatus::Paused,
        "bill_last".parse().unwrap(),
    );
    let last = SubscriptionRevision {
        number: u64::MAX,
        paused: false,
    };
    let draft = |immediate| {
        let mut updated = row.clone();
        if immediate {
            updated.status = SubscriptionStatus::Canceled;
        }
        let set = SetKeyValue::nft(
            id.clone(),
            (*SUBSCRIPTION_KEY).clone(),
            IrohaJson::new(updated.clone()),
        );
        subscription_action_draft_response(
            BOB_ID.clone(),
            if immediate { "cancel" } else { "pause" },
            id.clone(),
            (updated, last),
            (false, false),
            (None, immediate.then_some(SubscriptionCancelMode::Immediate)),
            vec![InstructionBox::from(set)],
        )
    };
    assert!(draft(false).is_err());
    let terminal = draft(true).unwrap().0;
    assert_eq!(terminal.tx_instructions.len(), 2);
    let remove = &terminal.tx_instructions[1];
    assert_eq!(
        iroha_data_model::isi::decode_instruction_from_pair(
            &remove.wire_id,
            &hex::decode(&remove.payload_hex).unwrap()
        )
        .unwrap(),
        InstructionBox::from(iroha_data_model::isi::RemoveKeyValue::nft(id, last.key())),
    );
}
