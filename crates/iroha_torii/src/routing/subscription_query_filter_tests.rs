use iroha_executor_data_model::permission::nft::{CanModifyNftMetadata, CanRegisterNft};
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
    // The subscriber owns these NFTs in the provider's domain. Give it the
    // exact metadata grants for those rows, without domain registration rights.
    let metadata_grants = nfts
        .iter()
        .map(|nft| {
            Permission::from(CanModifyNftMetadata {
                nft: nft.id.clone(),
            })
        })
        .collect::<std::collections::BTreeSet<_>>();
    let mut world = World::with_assets([domain], accounts, asset_definitions, [], nfts);
    if !metadata_grants.is_empty() {
        world
            .account_permissions_mut_for_testing()
            .insert(subscriber.clone(), metadata_grants);
    }
    // Plan and usage drafts carry no key. Quote each against the controller
    // recorded by the corresponding fixture account's earlier transactions.
    world.record_account_controllers_for_tests([provider, subscriber].map(|id| {
        iroha_data_model::account::AccountController::single(
            iroha_test_samples::sample_account_key(id).expect("subscription fixture account key"),
        )
    }));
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
async fn subscription_draft_witnesses_require_recorded_controllers() {
    let state = state_with_plans_and_subscriptions(&ALICE_ID, &BOB_ID, Vec::new(), Vec::new());
    for authority in [&*ALICE_ID, &*BOB_ID] {
        let witness = app_api_authority_witness(&state, authority, None, "/v1/subscriptions")
            .expect("recorded subscription authority");
        assert_eq!(
            witness,
            iroha_test_samples::sample_account_witness(authority)
        );
    }
    let unrecorded = &*iroha_test_samples::CARPENTER_ID;
    assert!(matches!(
        app_api_authority_witness(&state, unrecorded, None, "/v1/subscriptions"),
        Err(Error::Query(iroha_data_model::ValidationFail::QueryFailed(
            iroha_data_model::query::error::QueryExecutionFail::Conversion(message),
        ))) if message.contains("no controller record")
    ));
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
    let resp = handle_v1_subscription_get(
        state,
        DataspaceReadVisibility::all(),
        subscription_id.clone(),
    )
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
fn change_subscription_grants(state: &CoreState, change: impl iroha_core::smartcontracts::Execute) {
    let mut block = state.block(BlockHeader::new(NonZeroU64::MIN, None, None, 0, 0));
    let mut tx = block.transaction();
    change.execute(&ALICE_ID, &mut tx).unwrap();
    tx.apply();
    block.commit_world_overlay_for_testing().unwrap();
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
    change_subscription_grants(
        &state,
        Grant::account_permission(
            CanRegisterNft {
                domain: subscription_id.domain().clone(),
            },
            subscriber.clone(),
        ),
    );
    change_subscription_grants(
        &state,
        Grant::account_permission(
            CanModifyNftMetadata {
                nft: subscription_id.clone(),
            },
            subscriber.clone(),
        ),
    );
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
async fn subscription_creation_checks_both_permissions_in_the_selected_domain() {
    let plan_id = test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554400f9");
    let state = state_with_plans_and_subscriptions(
        &ALICE_ID,
        &BOB_ID,
        vec![(plan_id.clone(), sample_plan(ALICE_ID.clone()))],
        Vec::new(),
    );
    let id: NftId = "selected$wonderland.universal".parse().unwrap();
    let request = SubscriptionCreateRequest {
        authority: BOB_ID.clone(),
        subscription_id: id.clone(),
        plan_id,
        billing_trigger_id: None,
        usage_trigger_id: None,
        first_charge_ms: Some(1_000),
        grant_usage_to_provider: None,
    };
    let create = |req| handle_post_v1_subscription_create(state.clone(), NoritoJson(req));
    assert!(matches!(
        create(request.clone()).await,
        Err(Error::Query(iroha_data_model::ValidationFail::NotPermitted(reason)))
            if reason == "subscription creation requires CanRegisterNft for the NFT domain"
    ));
    assert!(
        create(SubscriptionCreateRequest {
            authority: ALICE_ID.clone(),
            ..request.clone()
        })
        .await
        .is_ok()
    );
    assert!(matches!(
        create(SubscriptionCreateRequest {
            subscription_id: "selected$unknown.universal".parse().unwrap(),
            ..request.clone()
        }).await,
        Err(Error::Query(iroha_data_model::ValidationFail::NotPermitted(reason)))
            if reason == "subscription creation requires CanRegisterNft for the NFT domain"
    ));
    // Without these permissions nothing tells whether a plan exists.
    assert!(matches!(
        create(SubscriptionCreateRequest {
            plan_id: test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554400aa"),
            ..request.clone()
        }).await,
        Err(Error::Query(iroha_data_model::ValidationFail::NotPermitted(reason)))
            if reason == "subscription creation requires CanRegisterNft for the NFT domain"
    ));

    // The role permits registration and changes to a different NFT only.
    let role = Role::new("subscription_creator".parse().unwrap(), BOB_ID.clone())
        .add_permission(CanRegisterNft {
            domain: id.domain().clone(),
        })
        .add_permission(CanModifyNftMetadata {
            nft: "other$wonderland.universal".parse().unwrap(),
        });
    change_subscription_grants(&state, Register::role(role));
    assert!(matches!(
        create(request.clone()).await,
        Err(Error::Query(iroha_data_model::ValidationFail::NotPermitted(reason)))
            if reason == "subscription updates require CanModifyNftMetadata for this NFT"
    ));
    change_subscription_grants(
        &state,
        Grant::account_permission(CanModifyNftMetadata { nft: id.clone() }, BOB_ID.clone()),
    );
    assert!(create(request).await.is_ok());
    assert!(state.world_view().nfts().get(&id).is_none());
}

#[tokio::test]
async fn subscription_owner_actions_recheck_direct_and_role_metadata_grants() {
    let plan_id = test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554400fa");
    let id: NftId = "existing$wonderland.universal".parse().unwrap();
    let row = sample_subscription_state(
        plan_id.clone(),
        ALICE_ID.clone(),
        BOB_ID.clone(),
        SubscriptionStatus::Active,
        "existing_subscription_bill".parse().unwrap(),
    );
    let state = state_with_plans_and_subscriptions(
        &ALICE_ID,
        &BOB_ID,
        vec![(plan_id, sample_plan(ALICE_ID.clone()))],
        vec![(id.clone(), row, None)],
    );
    let pause_id = |id, authority| {
        handle_post_v1_subscription_pause(
            state.clone(),
            id,
            NoritoJson(SubscriptionActionRequest {
                authority,
                charge_at_ms: None,
                cancel_mode: None,
            }),
        )
    };
    let pause = |authority| pause_id(id.clone(), authority);
    // Alice owns the domain. Only Bob owns this subscription. Alice gets the answer of a
    // subscription that was never registered.
    for id in [id.clone(), "missing$wonderland.universal".parse().unwrap()] {
        assert!(matches!(
            pause_id(id, ALICE_ID.clone()).await,
            Err(Error::Query(iroha_data_model::ValidationFail::QueryFailed(
                QueryExecutionFail::Conversion(reason)
            ))) if reason == "authority owns no subscription with this ID"
        ));
    }
    assert!(pause(BOB_ID.clone()).await.is_ok());
    let metadata = CanModifyNftMetadata { nft: id.clone() };
    change_subscription_grants(
        &state,
        Revoke::account_permission(metadata.clone(), BOB_ID.clone()),
    );
    assert!(matches!(
        pause(BOB_ID.clone()).await,
        Err(Error::Query(iroha_data_model::ValidationFail::NotPermitted(reason)))
            if reason == "subscription updates require CanModifyNftMetadata for this NFT"
    ));
    let role_id: RoleId = "subscription_editor".parse().unwrap();
    let role = Role::new(role_id.clone(), BOB_ID.clone()).add_permission(metadata);
    change_subscription_grants(&state, Register::role(role));
    assert!(pause(BOB_ID.clone()).await.is_ok());
    change_subscription_grants(&state, Revoke::account_role(role_id, BOB_ID.clone()));
    assert!(matches!(
        pause(BOB_ID.clone()).await,
        Err(Error::Query(iroha_data_model::ValidationFail::NotPermitted(reason)))
            if reason == "subscription updates require CanModifyNftMetadata for this NFT"
    ));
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

fn register_interface_billing(state: &CoreState, id: &NftId, row: &SubscriptionState) {
    use iroha_core::smartcontracts::Execute;
    use iroha_data_model::block::BlockHeader;

    let trigger = build_billing_trigger(
        row.billing_trigger_id.clone(),
        row.subscriber.clone(),
        id.clone(),
        Some(row.next_charge_ms),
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
        SubscriptionStatus::Active,
        "bill_last".parse().unwrap(),
    );
    let last = SubscriptionRevision {
        number: u64::MAX,
        paused: false,
    };
    let draft = |immediate| {
        let mut content = Metadata::default();
        content.insert(last.key(), IrohaJson::new(true));
        content.insert((*SUBSCRIPTION_KEY).clone(), IrohaJson::new(row.clone()));
        let mut updated = row.clone();
        updated.status = SubscriptionStatus::Paused;
        if immediate {
            updated.status = SubscriptionStatus::Canceled;
        }
        subscription_action_draft_response(
            BOB_ID.clone(),
            if immediate { "cancel" } else { "pause" },
            id.clone(),
            (updated, last, content),
            (false, false),
            (None, immediate.then_some(SubscriptionCancelMode::Immediate)),
            Vec::new(),
        )
    };
    assert!(draft(false).is_err());
    let terminal = draft(true).unwrap().0;
    assert_eq!(terminal.tx_instructions.len(), 3);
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

#[test]
fn subscription_trigger_programs_match_sdk() {
    use iroha_torii_shared::subscriptions::{SUBSCRIPTION_BILLING_PROGRAM, usage};
    assert_eq!(
        ivm_syscall_program(ivm::syscalls::SYSCALL_SUBSCRIPTION_BILL).as_ref(),
        SUBSCRIPTION_BILLING_PROGRAM
    );
    let id = "usage$wonderland.universal".parse().unwrap();
    let trigger = build_usage_trigger("meter".parse().unwrap(), BOB_ID.clone(), &id).unwrap();
    let Executable::Ivm(program) = trigger.action().executable() else {
        panic!("expected subscription usage program");
    };
    assert_eq!(usage::inspect(program.as_ref()), Some(id));
    assert!(
        usage::inspect(
            ivm_syscall_program(ivm::syscalls::SYSCALL_SUBSCRIPTION_RECORD_USAGE).as_ref()
        )
        .is_none()
    );
}

#[tokio::test]
async fn subscription_resume_requires_recorded_subscriber_and_plan_provider() {
    let id: NftId = "sub-identity$wonderland.universal".parse().unwrap();
    let plan_id = test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554405fa");
    for (subscriber, provider, message) in [
        (
            ALICE_ID.clone(),
            ALICE_ID.clone(),
            "subscription owner must be the recorded subscriber",
        ),
        (
            BOB_ID.clone(),
            BOB_ID.clone(),
            "subscription provider must match the plan",
        ),
    ] {
        let row = sample_subscription_state(
            plan_id.clone(),
            provider,
            subscriber,
            SubscriptionStatus::Paused,
            "bill_identity".parse().unwrap(),
        );
        let state = state_with_plans_and_subscriptions(
            &ALICE_ID,
            &BOB_ID,
            vec![(plan_id.clone(), sample_plan(ALICE_ID.clone()))],
            vec![(id.clone(), row, None)],
        );
        let result = handle_post_v1_subscription_resume(
            state,
            id.clone(),
            NoritoJson(SubscriptionActionRequest {
                authority: BOB_ID.clone(),
                charge_at_ms: Some(5_000),
                cancel_mode: None,
            }),
        )
        .await;
        assert!(matches!(result,
            Err(Error::Query(iroha_data_model::ValidationFail::QueryFailed(
                iroha_data_model::query::error::QueryExecutionFail::Conversion(reason),
            ))) if reason == message
        ));
    }
}

#[tokio::test]
async fn subscription_rescheduling_requires_current_plan_ownership() {
    let plan_id = test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554405fa");
    let id: NftId = "sub-plan-owner$wonderland.universal".parse().unwrap();
    for (plan_provider, reason) in [
        (
            BOB_ID.clone(),
            "subscription plan owner does not match provider",
        ),
        (
            ALICE_ID.clone(),
            "subscription provider must match the plan",
        ),
    ] {
        let row = sample_subscription_state(
            plan_id.clone(),
            BOB_ID.clone(),
            BOB_ID.clone(),
            SubscriptionStatus::Active,
            "bill_provider".parse().unwrap(),
        );
        let state = state_with_plans_and_subscriptions(
            &ALICE_ID,
            &BOB_ID,
            vec![(plan_id.clone(), sample_plan(plan_provider))],
            vec![(id.clone(), row, None)],
        );
        let result = handle_post_v1_subscription_charge_now(
            state,
            id.clone(),
            NoritoJson(SubscriptionActionRequest {
                authority: BOB_ID.clone(),
                charge_at_ms: Some(5_000),
                cancel_mode: None,
            }),
        )
        .await;
        assert!(matches!(result,
            Err(Error::Query(iroha_data_model::ValidationFail::QueryFailed(
                iroha_data_model::query::error::QueryExecutionFail::Conversion(message),
            ))) if reason == message
        ));
    }
}

#[tokio::test]
async fn subscription_trigger_ids_must_be_distinct_and_unoccupied() {
    use iroha_core::smartcontracts::Execute;
    use iroha_data_model::block::BlockHeader;
    use iroha_data_model::subscription::SubscriptionUsagePricing;
    let plan_id = test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554405fa");
    let id: NftId = "sub-collision$wonderland.universal".parse().unwrap();
    let mut plan = sample_plan(ALICE_ID.clone());
    plan.pricing = SubscriptionPricing::Usage(SubscriptionUsagePricing {
        unit_price: Quantity::from(1_u32),
        unit_key: "calls".parse().unwrap(),
        asset_definition: test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554400f1"),
    });
    let taken: TriggerId = "taken_by_usage".parse().unwrap();
    let paused = sample_subscription_state(
        plan_id.clone(),
        ALICE_ID.clone(),
        BOB_ID.clone(),
        SubscriptionStatus::Paused,
        taken.clone(),
    );
    let state = state_with_plans_and_subscriptions(
        &ALICE_ID,
        &BOB_ID,
        vec![(plan_id.clone(), plan)],
        vec![(id.clone(), paused, None)],
    );
    {
        let mut block = state.block(BlockHeader::new(NonZeroU64::MIN, None, None, 0, 0));
        let mut tx = block.transaction();
        Register::trigger(build_usage_trigger(taken.clone(), BOB_ID.clone(), &id).unwrap())
            .execute(&BOB_ID, &mut tx)
            .unwrap();
        tx.apply();
        block.commit_world_overlay_for_testing().unwrap();
    }
    let other: TriggerId = "another_billing".parse().unwrap();
    for (bill, usage, expected) in [
        (
            other.clone(),
            other.clone(),
            "billing and usage require distinct trigger IDs",
        ),
        (
            taken.clone(),
            other.clone(),
            "subscription trigger ID already registered",
        ),
        (other, taken, "subscription trigger ID already registered"),
    ] {
        // The domain owner: trigger IDs are looked at only for an authority that may register.
        let req = SubscriptionCreateRequest {
            authority: ALICE_ID.clone(),
            subscription_id: "sub-new$wonderland.universal".parse().unwrap(),
            plan_id: plan_id.clone(),
            billing_trigger_id: Some(bill),
            usage_trigger_id: Some(usage),
            first_charge_ms: Some(5_000),
            grant_usage_to_provider: None,
        };
        assert!(matches!(
            handle_post_v1_subscription_create(state.clone(), NoritoJson(req)).await,
            Err(Error::Query(iroha_data_model::ValidationFail::QueryFailed(
                QueryExecutionFail::Conversion(reason)
            ))) if reason == expected
        ));
    }
    let request = SubscriptionActionRequest {
        authority: BOB_ID.clone(),
        charge_at_ms: Some(5_000),
        cancel_mode: None,
    };
    assert!(
        handle_post_v1_subscription_resume(state, id, NoritoJson(request))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn subscription_period_end_requires_the_live_schedule_but_immediate_cancel_can_exit() {
    use iroha_core::smartcontracts::Execute;
    use iroha_data_model::block::BlockHeader;
    let plan_id = test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554405fa");
    let id: NftId = "sub-schedule$wonderland.universal".parse().unwrap();
    let row = sample_subscription_state(
        plan_id.clone(),
        ALICE_ID.clone(),
        BOB_ID.clone(),
        SubscriptionStatus::Active,
        "bill_schedule".parse().unwrap(),
    );
    for disabled in [false, true] {
        let state = state_with_plans_and_subscriptions(
            &ALICE_ID,
            &BOB_ID,
            vec![(plan_id.clone(), sample_plan(ALICE_ID.clone()))],
            vec![(id.clone(), row.clone(), None)],
        );
        let mut registered = row.clone();
        if !disabled {
            registered.next_charge_ms += 1;
        }
        register_interface_billing(&state, &id, &registered);
        if disabled {
            let mut block = state.block(BlockHeader::new(
                NonZeroU64::new(2).unwrap(),
                None,
                None,
                1,
                0,
            ));
            let mut tx = block.transaction();
            SetKeyValue::trigger(
                row.billing_trigger_id.clone(),
                "__enabled".parse().unwrap(),
                IrohaJson::new(false),
            )
            .execute(&BOB_ID, &mut tx)
            .unwrap();
            tx.apply();
            block.commit_world_overlay_for_testing().unwrap();
        }
        let world = state.world_view();
        assert!(subscription_billing_trigger_exists(&world, &id, &row, &BOB_ID, false).is_err());
        assert!(subscription_billing_trigger_exists(&world, &id, &row, &BOB_ID, true).unwrap());
    }
}
