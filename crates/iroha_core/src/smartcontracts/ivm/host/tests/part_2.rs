#[test]
fn core_query_page_respects_user_executor_denial_for_every_entity() {
    crate::test_alias::ensure();
    let authority: AccountId = fixture_account("alice");
    let account = build_fixture_account(&authority, &authority);
    let world = World::with([], [account], []);
    {
        let mut executor_block = world.executor.block();
        *executor_block.get_mut() =
            crate::executor::denying_executor_for_testing("queries disabled");
        executor_block.commit();
    }
    let state = test_state(world);
    let view = state.view();
    let mut host = CoreHostImpl::new(authority.clone());
    host.set_query_state(&view);

    for tag in [
        CoreQueryEntityTagV1::Account,
        CoreQueryEntityTagV1::Asset,
        CoreQueryEntityTagV1::AssetDefinition,
        CoreQueryEntityTagV1::Domain,
        CoreQueryEntityTagV1::Nft,
    ] {
        let mut vm = IVM::new(1_000_000);
        vm.set_register(10, tag.as_u64());
        vm.set_register(11, 0);
        vm.set_register(12, 1);

        let error = host
            .syscall(ivm_sys::SYSCALL_CORE_QUERY_PAGE, &mut vm)
            .expect_err("deny-all executor must reject typed page reads");

        assert_eq!(error, ivm::VMError::PermissionDenied, "entity {tag:?}");
        assert_eq!(
            vm.register(10),
            tag.as_u64(),
            "denied {tag:?} page must not publish a list handle",
        );
        assert_eq!(
            vm.register(11),
            0,
            "denied {tag:?} page must preserve its offset input",
        );
        assert_eq!(
            vm.register(12),
            1,
            "denied {tag:?} page must preserve its limit input",
        );
    }
}

#[test]
fn core_query_page_is_bounded_ordered_and_validates_arguments() {
    crate::test_alias::ensure();
    let authority = fixture_account("alice");
    let ids = [
        authority.clone(),
        fixture_account("bob"),
        fixture_account("carol"),
    ];
    let mut expected_ids = ids.to_vec();
    expected_ids.sort();
    let accounts = ids
        .iter()
        .map(|id| build_fixture_account(id, &authority))
        .collect::<Vec<_>>();
    let world = World::with([], accounts, []);
    let state = test_state(world);
    let view = state.view();
    let mut host = CoreHostImpl::new(authority.clone());
    host.set_query_state(&view);
    host.enable_core_query_page_metrics();
    let mut vm = IVM::new(1_000_000);

    vm.set_register(10, CoreQueryEntityTagV1::Account.as_u64());
    vm.set_register(11, 0);
    vm.set_register(12, 1);
    let gas = host
        .syscall(ivm_sys::SYSCALL_CORE_QUERY_PAGE, &mut vm)
        .expect("first account page");
    let list_layout = ivm::list::ListLayoutV1::try_new(
        QUERY_PAGE_CAPACITY_V1 as u64,
        CoreHost::ACCOUNT_VIEW_WORDS,
    )
    .expect("account page layout");
    let first = ivm::list::read_words(&vm, vm.register(10), list_layout).expect("read first page");
    assert_eq!(first.len(), 1);
    let first_id: AccountId = decode_typed_leaf(&vm, first[0][0], PointerType::AccountId);
    assert_eq!(first_id, expected_ids[0]);
    assert_eq!(read_option_int(&vm, vm.register(11)), Some(1));
    let request = CoreHost::core_query_page_request(CoreQueryEntityTagV1::Account, 0, 1)
        .expect("page request");
    let gas_ctx = QueryGasContext::from_request(&request);
    let expected_execution = execute_bounded_query_on_state_with_budget(
        &view,
        &authority,
        request,
        Some(
            CoreHost::query_execution_budget(&gas_ctx, 1_000_000).expect("query execution budget"),
        ),
    )
    .expect("measure bounded query execution");
    let metrics = host
        .core_query_page_metrics()
        .expect("typed page metrics enabled");
    assert_eq!(
        gas,
        CoreHost::query_gas_cost(
            &gas_ctx,
            expected_execution.processed_items,
            expected_execution
                .processed_bytes
                .saturating_add(metrics.projection_payload_bytes)
                .saturating_add(metrics.leaf_tlv_bytes),
        ),
        "one-item pages must charge the returned item, one lookahead, and every encoded leaf"
    );

    vm.set_register(10, CoreQueryEntityTagV1::Account.as_u64());
    vm.set_register(11, 1);
    vm.set_register(12, 1);
    host.syscall(ivm_sys::SYSCALL_CORE_QUERY_PAGE, &mut vm)
        .expect("second account page");
    let second =
        ivm::list::read_words(&vm, vm.register(10), list_layout).expect("read second page");
    let second_id: AccountId = decode_typed_leaf(&vm, second[0][0], PointerType::AccountId);
    assert_eq!(second_id, expected_ids[1]);
    assert_eq!(read_option_int(&vm, vm.register(11)), Some(2));

    vm.set_register(10, CoreQueryEntityTagV1::Account.as_u64());
    vm.set_register(11, 2);
    vm.set_register(12, 1);
    host.syscall(ivm_sys::SYSCALL_CORE_QUERY_PAGE, &mut vm)
        .expect("final account page");
    let final_page =
        ivm::list::read_words(&vm, vm.register(10), list_layout).expect("read final page");
    let final_id: AccountId = decode_typed_leaf(&vm, final_page[0][0], PointerType::AccountId);
    assert_eq!(final_id, expected_ids[2]);
    assert_eq!(read_option_int(&vm, vm.register(11)), None);

    vm.set_register(10, CoreQueryEntityTagV1::Account.as_u64());
    vm.set_register(11, 0);
    vm.set_register(12, QUERY_PAGE_CAPACITY_V1 as u64);
    host.syscall(ivm_sys::SYSCALL_CORE_QUERY_PAGE, &mut vm)
        .expect("maximum-capacity account page");
    let maximum_page = ivm::list::read_words(&vm, vm.register(10), list_layout)
        .expect("read maximum-capacity page");
    assert_eq!(maximum_page.len(), expected_ids.len());
    assert_eq!(read_option_int(&vm, vm.register(11)), None);

    for (tag, offset_bits, limit) in [
        (0, 0, 1),
        (CoreQueryEntityTagV1::Account.as_u64(), (-1_i64) as u64, 1),
        (
            CoreQueryEntityTagV1::Account.as_u64(),
            (i64::MAX - 1) as u64,
            2,
        ),
        (CoreQueryEntityTagV1::Account.as_u64(), 0, 0),
        (CoreQueryEntityTagV1::Account.as_u64(), 0, 65),
    ] {
        vm.set_register(10, tag);
        vm.set_register(11, offset_bits);
        vm.set_register(12, limit);
        assert!(matches!(
            host.syscall(ivm_sys::SYSCALL_CORE_QUERY_PAGE, &mut vm),
            Err(ivm::VMError::DecodeError)
        ));
    }
}

#[test]
fn every_core_query_page_family_uses_canonical_id_order_and_next_offset() {
    crate::test_alias::ensure();
    let authority = fixture_account("alice");
    let second_account = fixture_account("bob");
    let domain_ids = [
        DomainId::try_new("alpha", "universal").expect("alpha domain"),
        DomainId::try_new("beta", "universal").expect("beta domain"),
    ];
    let domains = domain_ids
        .iter()
        .rev()
        .cloned()
        .map(|id| Domain::new(id).build(&authority))
        .collect::<Vec<_>>();
    let asset_definition_ids = [
        AssetDefinitionId::new(domain_ids[0].clone(), "coin".parse().expect("asset name")),
        AssetDefinitionId::new(domain_ids[1].clone(), "coin".parse().expect("asset name")),
    ];
    let asset_definitions = asset_definition_ids
        .iter()
        .rev()
        .cloned()
        .map(|id| AssetDefinition::numeric(id).build(&authority))
        .collect::<Vec<_>>();
    let asset_ids = asset_definition_ids
        .iter()
        .cloned()
        .map(|definition| AssetId::of(definition, authority.clone()))
        .collect::<Vec<_>>();
    let assets = asset_ids
        .iter()
        .rev()
        .cloned()
        .enumerate()
        .map(|(index, id)| {
            let amount = u32::try_from(index)
                .expect("two-asset fixture index")
                .saturating_add(1);
            Asset::new(id, Quantity::from(amount))
        })
        .collect::<Vec<_>>();
    let nft_ids = [
        "ticket$alpha.universal"
            .parse::<NftId>()
            .expect("alpha NFT"),
        "ticket$beta.universal".parse::<NftId>().expect("beta NFT"),
    ];
    let nfts = nft_ids
        .iter()
        .rev()
        .cloned()
        .map(|id| Nft::new(id, Metadata::default()).build(&authority))
        .collect::<Vec<_>>();
    let accounts = [
        build_fixture_account(&second_account, &authority),
        build_fixture_account(&authority, &authority),
    ];
    let world = World::with_assets(domains, accounts, asset_definitions, assets, nfts);
    let state = test_state(world);
    let view = state.view();
    let mut host = CoreHostImpl::new(authority.clone());
    host.set_query_state(&view);
    host.enable_core_query_page_metrics();
    let mut vm = IVM::new(2_000_000);

    let mut account_ids = vec![authority, second_account];
    account_ids.sort();
    let mut sorted_domain_ids = domain_ids.to_vec();
    sorted_domain_ids.sort();
    let mut sorted_definition_ids = asset_definition_ids.to_vec();
    sorted_definition_ids.sort();
    let mut sorted_asset_ids = asset_ids;
    sorted_asset_ids.sort();
    let mut sorted_nft_ids = nft_ids.to_vec();
    sorted_nft_ids.sort();
    let families = [
        (
            CoreQueryEntityTagV1::Account,
            CoreHost::ACCOUNT_VIEW_WORDS,
            PointerType::AccountId,
            account_ids.iter().map(norito_blob).collect::<Vec<_>>(),
        ),
        (
            CoreQueryEntityTagV1::Asset,
            CoreHost::ASSET_VIEW_WORDS,
            PointerType::AssetId,
            sorted_asset_ids.iter().map(norito_blob).collect::<Vec<_>>(),
        ),
        (
            CoreQueryEntityTagV1::AssetDefinition,
            CoreHost::ASSET_DEFINITION_VIEW_WORDS,
            PointerType::AssetDefinitionId,
            sorted_definition_ids
                .iter()
                .map(norito_blob)
                .collect::<Vec<_>>(),
        ),
        (
            CoreQueryEntityTagV1::Domain,
            CoreHost::DOMAIN_VIEW_WORDS,
            PointerType::DomainId,
            sorted_domain_ids
                .iter()
                .map(norito_blob)
                .collect::<Vec<_>>(),
        ),
        (
            CoreQueryEntityTagV1::Nft,
            CoreHost::NFT_VIEW_WORDS,
            PointerType::NftId,
            sorted_nft_ids.iter().map(norito_blob).collect::<Vec<_>>(),
        ),
    ];

    for (tag, words_per_item, id_type, expected_ids) in families {
        assert_eq!(expected_ids.len(), 2, "two-item {tag:?} fixture");
        let layout =
            ivm::list::ListLayoutV1::try_new(QUERY_PAGE_CAPACITY_V1 as u64, words_per_item)
                .expect("typed page list layout");
        for (offset, expected) in expected_ids.iter().enumerate() {
            host.reset_core_query_page_metrics();
            vm.set_register(10, tag.as_u64());
            vm.set_register(11, u64::try_from(offset).expect("offset"));
            vm.set_register(12, 1);
            host.syscall(ivm_sys::SYSCALL_CORE_QUERY_PAGE, &mut vm)
                .unwrap_or_else(|error| panic!("{tag:?} page {offset}: {error:?}"));
            let page =
                ivm::list::read_words(&vm, vm.register(10), layout).expect("read typed page");
            assert_eq!(page.len(), 1, "{tag:?} page {offset}");
            let id = vm
                .memory
                .validate_tlv(page[0][0])
                .expect("typed page ID leaf");
            assert_eq!(id.type_id, id_type, "{tag:?} page {offset}");
            assert_eq!(id.payload, expected, "{tag:?} page {offset}");
            let metrics = host
                .core_query_page_metrics()
                .expect("typed page metrics enabled");
            assert_eq!(metrics.host_queries, 1, "{tag:?} page {offset}");
            assert_eq!(metrics.projection_decodes, 1, "{tag:?} page {offset}");
            assert!(
                metrics.projection_payload_bytes > 0 && metrics.leaf_tlv_bytes > 0,
                "{tag:?} page {offset} must encode one projection and its typed leaves once"
            );
            assert_eq!(
                read_option_int(&vm, vm.register(11)),
                if offset == 0 { Some(1) } else { None },
                "{tag:?} next_offset at page {offset}"
            );
        }
    }
}

#[test]
fn v1_core_query_gas_schedule_golden() {
    let context = QueryGasContext {
        base: CoreHost::QUERY_GAS_BASE_ITERABLE,
        per_item: CoreHost::QUERY_GAS_PER_ITEM,
        offset_items: 3,
    };
    assert_eq!(
        CoreHost::query_gas_cost(&context, 2, 100),
        3_950,
        "V1 core-query gas charges base, processed and offset items, then encoded bytes"
    );
}

#[test]
fn block_height_sysvar_uses_attached_transaction_context() {
    crate::test_alias::ensure();
    let authority: AccountId = fixture_account("alice");
    let world = World::new();
    let state = test_state(world);
    let header = BlockHeader::new(nonzero!(9_u64), None, None, None, 0, 0);
    let mut block = state.block(header);
    let tx = block.transaction();
    let mut host = CoreHostImpl::new(authority);
    host.set_query_state(&tx);
    let mut vm = IVM::new(10_000);

    assert_eq!(
        host.syscall(ivm_sys::SYSCALL_SYSVAR_BLOCK_HEIGHT, &mut vm),
        Ok(CoreHost::sysvar_gas(0))
    );
    assert_eq!(vm.register(10), 9);
}

fn assert_sorted_query_syscall(offset: u64, measurement: &str, assert_output_type: bool) {
    crate::test_alias::ensure();
    let authority: AccountId = fixture_account("alice");
    let domain: Domain =
        Domain::new(DomainId::try_new("wonderland", "universal").unwrap()).build(&authority);
    let accounts = vec![
        build_fixture_account(&authority, &authority),
        build_fixture_account(&fixture_account("bob"), &authority),
        build_fixture_account(&fixture_account("carol"), &authority),
    ];
    let world = World::with([domain], accounts, []);
    let state = test_state(world);
    let view = state.view();
    let mut host = CoreHostImpl::new(authority.clone());
    host.set_query_state(&view);
    let mut vm = IVM::new(1_000_000);

    let sort_key: Name = "rank".parse().unwrap();
    let params = QueryParams {
        pagination: Pagination::new(Some(nonzero!(1_u64)), offset),
        sorting: Sorting::by_metadata_key(sort_key),
        fetch_size: FetchSize::new(Some(nonzero!(1_u64))),
    };
    let query_box = {
        #[cfg(not(feature = "fast_dsl"))]
        {
            let query = QueryWithFilter::<Account>::new_with_query(
                Box::new(FindAccounts),
                CompoundPredicate::PASS,
                SelectorTuple::default(),
            );
            QueryBox::from(query)
        }
        #[cfg(feature = "fast_dsl")]
        {
            let query = QueryWithFilter::<Account>::new_with_query(
                (),
                CompoundPredicate::PASS,
                SelectorTuple::default(),
            );
            QueryBox::from(query)
        }
    };
    let request = QueryRequest::Start({
        #[cfg(feature = "fast_dsl")]
        {
            QueryWithParams::new(&query_box, params)
        }
        #[cfg(not(feature = "fast_dsl"))]
        {
            QueryWithParams::new(query_box, params)
        }
    });
    let gas_ctx = QueryGasContext::from_request(&request);
    let request_bytes = norito::to_bytes(&request).expect("encode query request");
    let expected_execution = execute_query_on_state_with_budget(
        &view,
        &authority,
        request,
        Some(
            CoreHost::query_execution_budget(&gas_ctx, 1_000_000).expect("query execution budget"),
        ),
    )
    .expect(measurement);
    let ptr = store_tlv(&mut vm, PointerType::NoritoBytes, &request_bytes);
    vm.set_register(10, ptr);

    let gas = host
        .syscall(ivm_sys::SYSCALL_SMARTCONTRACT_EXECUTE_QUERY, &mut vm)
        .expect("query syscall");
    let out_ptr = vm.register(10);
    let tlv = vm.memory.validate_tlv(out_ptr).expect("output tlv");
    if assert_output_type {
        assert_eq!(tlv.type_id, PointerType::NoritoBytes);
    }
    let response: QueryResponse = norito::decode_from_bytes(tlv.payload).expect("decode response");
    let QueryResponse::Iterable(output) = response else {
        panic!("expected iterable query response");
    };
    assert_eq!(output.batch.len(), 1);
    assert_eq!(output.remaining_items, Some(0));

    let expected = CoreHost::query_gas_cost(
        &gas_ctx,
        expected_execution.processed_items,
        expected_execution.processed_bytes,
    );
    assert_eq!(gas, expected);
}

#[test]
fn execute_query_syscall_charges_sorted_queries_by_scanned_items() {
    assert_sorted_query_syscall(0, "measure sorted query execution", false);
}

#[test]
fn execute_query_syscall_sorted_offset_ignores_offset_penalty() {
    assert_sorted_query_syscall(2, "measure sorted-offset query execution", true);
}

#[test]
fn execute_query_syscall_out_of_gas_when_budget_exhausted() {
    crate::test_alias::ensure();
    let world = World::new();
    let state = test_state(world);
    let authority: AccountId = fixture_account("alice");
    let view = state.view();
    let mut host = CoreHostImpl::new(authority);
    host.set_query_state(&view);
    let mut vm = IVM::new(CoreHost::QUERY_GAS_BASE_SINGULAR - 1);

    let request = QueryRequest::Singular(SingularQueryBox::FindParameters(FindParameters));
    let request_bytes = norito::to_bytes(&request).expect("encode query request");
    let ptr = store_tlv(&mut vm, PointerType::NoritoBytes, &request_bytes);
    vm.set_register(10, ptr);

    let err = host
        .syscall(ivm_sys::SYSCALL_SMARTCONTRACT_EXECUTE_QUERY, &mut vm)
        .expect_err("query should run out of gas");
    assert!(matches!(err, ivm::VMError::OutOfGas));
}

#[test]
fn execute_query_syscall_out_of_gas_when_response_bytes_exceed_budget() {
    crate::test_alias::ensure();
    let world = World::new();
    let state = test_state(world);
    let authority: AccountId = fixture_account("alice");
    let view = state.view();
    let mut host = CoreHostImpl::new(authority);
    host.set_query_state(&view);
    let mut vm = IVM::new(CoreHost::QUERY_GAS_BASE_SINGULAR + CoreHost::QUERY_GAS_PER_ITEM);

    let request = QueryRequest::Singular(SingularQueryBox::FindParameters(FindParameters));
    let request_bytes = norito::to_bytes(&request).expect("encode query request");
    let ptr = store_tlv(&mut vm, PointerType::NoritoBytes, &request_bytes);
    vm.set_register(10, ptr);

    let err = host
        .syscall(ivm_sys::SYSCALL_SMARTCONTRACT_EXECUTE_QUERY, &mut vm)
        .expect_err("query should run out of gas on response bytes");
    assert!(matches!(err, ivm::VMError::OutOfGas));
}

#[test]
fn execute_query_syscall_rejects_continue_request() {
    crate::test_alias::ensure();
    let world = World::new();
    let state = test_state(world);
    let authority: AccountId = fixture_account("alice");
    let view = state.view();
    let mut host = CoreHostImpl::new(authority);
    host.set_query_state(&view);
    let mut vm = IVM::new(1_000_000);

    let cursor = ForwardCursor {
        query: "ivm-cursor".to_string(),
        cursor: nonzero!(1_u64),
        gas_budget: None,
    };
    let request = QueryRequest::Continue(cursor);
    let request_bytes = norito::to_bytes(&request).expect("encode query request");
    let ptr = store_tlv(&mut vm, PointerType::NoritoBytes, &request_bytes);
    vm.set_register(10, ptr);

    let err = host
        .syscall(ivm_sys::SYSCALL_SMARTCONTRACT_EXECUTE_QUERY, &mut vm)
        .expect_err("continue should be rejected");
    assert!(matches!(err, ivm::VMError::PermissionDenied));
}

#[test]
fn dispatched_failed_query_consumes_its_fail_closed_reserve() {
    crate::test_alias::ensure();
    let state = test_state(World::new());
    let view = state.view();
    let mut host = CoreHostImpl::new(fixture_account("alice"));
    host.set_query_state(&view);
    let code = syscall_then_halt(ivm_sys::SYSCALL_SMARTCONTRACT_EXECUTE_QUERY, "syscall fits");
    let mut vm = IVM::new(10_000);
    vm.load_program(&build_program(&code, 0))
        .expect("load query program");
    let request = QueryRequest::Continue(ForwardCursor {
        query: "ivm-cursor".to_owned(),
        cursor: nonzero!(1_u64),
        gas_budget: None,
    });
    let request_bytes = norito::to_bytes(&request).expect("encode query request");
    let request_ptr = store_tlv(&mut vm, PointerType::NoritoBytes, &request_bytes);
    vm.set_register(10, request_ptr);

    let error = vm
        .run_with_host(&mut host)
        .expect_err("continuation queries are rejected");

    assert_eq!(error, ivm::VMError::PermissionDenied);
    assert_eq!(
        vm.remaining_gas(),
        0,
        "an unmetered query failure must not refund host work"
    );
    assert_eq!(vm.register(10), request_ptr, "no output may be published");
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FixedSubscriptionBillingOutcome {
    Paid,
    Failed,
    Suspended,
}
#[allow(clippy::too_many_lines)]
fn assert_fixed_subscription_billing(outcome: FixedSubscriptionBillingOutcome) {
    crate::test_alias::ensure();
    let (trigger, nft, asset_balance, max_failures, grace_ms, failure_count) = match outcome {
        FixedSubscriptionBillingOutcome::Paid => (
            "sub-bill",
            "sub-0$subscriptions.universal",
            Some(500_u32),
            3,
            5_000,
            0,
        ),
        FixedSubscriptionBillingOutcome::Failed => (
            "sub-bill-fail",
            "sub-fail$subscriptions.universal",
            Some(50_u32),
            3,
            0,
            0,
        ),
        FixedSubscriptionBillingOutcome::Suspended => (
            "sub-bill-suspend",
            "sub-suspend$subscriptions.universal",
            None,
            2,
            0,
            2,
        ),
    };
    let provider = fixture_account_in_domain("acme", "commerce");
    let subscriber = fixture_account_in_domain("alice", "users");
    let plan_id = AssetDefinitionId::new(
        DomainId::try_new("commerce", "universal").unwrap(),
        "fixed_plan".parse().unwrap(),
    );
    let charge_asset_id = AssetDefinitionId::new(
        DomainId::try_new("pay", "universal").unwrap(),
        "usd".parse().unwrap(),
    );
    let period_ms = 1_000_u64;
    let scheduled_at_ms = 10_000_u64;
    let retry_backoff_ms = 500_u64;
    let trigger_id: TriggerId = trigger.parse().unwrap();
    let nft_id: NftId = nft.parse().unwrap();
    let amount = Quantity::from(120_u32);
    let plan = SubscriptionPlan {
        provider: provider.clone(),
        billing: SubscriptionBilling {
            cadence: SubscriptionCadence::FixedPeriod(SubscriptionFixedPeriodCadence { period_ms }),
            bill_for: SubscriptionBillFor::PreviousPeriod,
            retry_backoff_ms,
            max_failures,
            grace_ms,
        },
        pricing: SubscriptionPricing::Fixed(SubscriptionFixedPricing {
            amount: amount.clone(),
            asset_definition: charge_asset_id.clone(),
        }),
    };
    let mut plan_definition =
        AssetDefinition::new(plan_id.clone(), NumericSpec::integer()).build(&provider);
    plan_definition.metadata.insert(
        SUBSCRIPTION_PLAN_METADATA_KEY.parse().unwrap(),
        Json::new(plan),
    );
    let charge_definition =
        AssetDefinition::new(charge_asset_id.clone(), NumericSpec::integer()).build(&provider);
    let asset_id = AssetId::of(charge_asset_id.clone(), subscriber.clone());
    let assets: Vec<_> = asset_balance
        .map(|balance| Asset::new(asset_id.clone(), Quantity::from(balance)))
        .into_iter()
        .collect();
    let subscription_state = SubscriptionState {
        plan_id,
        provider: provider.clone(),
        subscriber: subscriber.clone(),
        status: SubscriptionStatus::Active,
        current_period_start_ms: scheduled_at_ms - period_ms,
        current_period_end_ms: scheduled_at_ms,
        next_charge_ms: scheduled_at_ms,
        cancel_at_period_end: false,
        cancel_at_ms: None,
        failure_count,
        usage_accumulated: BTreeMap::new(),
        billing_trigger_id: trigger_id.clone(),
    };
    let subscription_key: Name = SUBSCRIPTION_METADATA_KEY.parse().unwrap();
    let mut nft_metadata = Metadata::default();
    nft_metadata.insert(
        subscription_key.clone(),
        Json::new(subscription_state.clone()),
    );
    let subscription_nft = Nft::new(nft_id.clone(), nft_metadata).build(&subscriber);
    let domains = ["commerce", "users", "pay", "subscriptions"].map(|domain| {
        Domain::new(DomainId::try_new(domain, "universal").unwrap()).build(&provider)
    });
    let world = World::with_assets(
        domains,
        [
            build_fixture_account(&provider, &provider),
            build_fixture_account(&subscriber, &provider),
        ],
        [plan_definition, charge_definition],
        assets,
        [subscription_nft],
    );
    let bytecode = IvmBytecode::from_compiled(ivm::ProgramMetadata::default().encode());
    let mut trigger_metadata = Metadata::default();
    trigger_metadata.insert(
        SUBSCRIPTION_TRIGGER_REF_METADATA_KEY.parse().unwrap(),
        Json::new(SubscriptionTriggerRef {
            subscription_nft_id: nft_id.clone(),
        }),
    );
    if outcome == FixedSubscriptionBillingOutcome::Paid {
        // Real trigger registration metadata must be stripped before re-registering.
        trigger_metadata.insert(
            "__registered_block_height".parse().unwrap(),
            Json::from(42_u64),
        );
        trigger_metadata.insert(
            "__registered_at_ms".parse().unwrap(),
            Json::from(12_345_u64),
        );
    }
    let mut action = SpecializedAction::new(
        Executable::Ivm(bytecode.clone()),
        Repeats::Exactly(1),
        subscriber.clone(),
        TimeEventFilter(ExecutionTime::Schedule(Schedule {
            start_ms: scheduled_at_ms,
            period_ms: None,
        })),
    );
    action.metadata = trigger_metadata.clone();
    {
        let mut block = world.triggers.block();
        let mut transaction = block.transaction();
        transaction
            .add_time_trigger(SpecializedTrigger::new(trigger_id.clone(), action))
            .expect("add trigger");
        transaction.apply();
        block.commit();
    }
    let state = test_state(world);
    let view = state.view();
    let mut host = CoreHostImpl::new(subscriber.clone());
    #[cfg(feature = "telemetry")]
    let metrics = (outcome == FixedSubscriptionBillingOutcome::Paid)
        .then(|| Arc::new(iroha_telemetry::metrics::Metrics::default()));
    #[cfg(feature = "telemetry")]
    if let Some(metrics) = &metrics {
        host.set_telemetry(StateTelemetry::new(Arc::clone(metrics), true));
    }
    host.set_query_state(&view);
    host.set_trigger_id(trigger_id.clone());
    host.set_block_time_ms(scheduled_at_ms);
    let gas = host
        .syscall(ivm_sys::SYSCALL_SUBSCRIPTION_BILL, &mut IVM::new(1_000_000))
        .expect("billing");
    let mut expected_state = subscription_state;
    match outcome {
        FixedSubscriptionBillingOutcome::Paid => {
            expected_state.current_period_start_ms = scheduled_at_ms;
            expected_state.current_period_end_ms = scheduled_at_ms + period_ms;
            expected_state.next_charge_ms = scheduled_at_ms + period_ms;
            expected_state.failure_count = 0;
            expected_state.status = SubscriptionStatus::Active;
        }
        FixedSubscriptionBillingOutcome::Failed => {
            expected_state.failure_count = 1;
            expected_state.status = SubscriptionStatus::PastDue;
            expected_state.next_charge_ms = scheduled_at_ms + retry_backoff_ms;
        }
        FixedSubscriptionBillingOutcome::Suspended => {
            expected_state.failure_count = 3;
            expected_state.status = SubscriptionStatus::Suspended;
        }
    }
    let expected_set = InstructionBox::from(SetKeyValue::nft(
        nft_id.clone(),
        subscription_key,
        Json::new(expected_state),
    ));
    let expected_invoice = InstructionBox::from(SetKeyValue::nft(
        nft_id.clone(),
        SUBSCRIPTION_INVOICE_METADATA_KEY.parse().unwrap(),
        Json::new(SubscriptionInvoice {
            subscription_nft_id: nft_id,
            period_start_ms: scheduled_at_ms - period_ms,
            period_end_ms: scheduled_at_ms,
            attempted_at_ms: scheduled_at_ms,
            amount: amount.clone(),
            asset_definition: charge_asset_id,
            status: if outcome == FixedSubscriptionBillingOutcome::Paid {
                SubscriptionInvoiceStatus::Paid
            } else {
                SubscriptionInvoiceStatus::Failed
            },
            tx_hash: None,
        }),
    ));
    let expected_unregister = InstructionBox::from(Unregister::trigger(trigger_id.clone()));
    let mut expected = Vec::with_capacity(5);
    if outcome == FixedSubscriptionBillingOutcome::Paid {
        expected.push(InstructionBox::from(Transfer::asset_quantity(
            asset_id, amount, provider,
        )));
    }
    expected.extend([expected_set, expected_invoice, expected_unregister]);
    if outcome != FixedSubscriptionBillingOutcome::Suspended {
        if outcome == FixedSubscriptionBillingOutcome::Paid {
            trigger_metadata.remove(
                &"__registered_block_height"
                    .parse::<Name>()
                    .expect("registered height key"),
            );
            trigger_metadata.remove(
                &"__registered_at_ms"
                    .parse::<Name>()
                    .expect("registered time key"),
            );
        }
        let action = iroha_data_model::trigger::action::Action::new(
            Executable::Ivm(bytecode),
            Repeats::Exactly(1),
            subscriber,
            TimeEventFilter(ExecutionTime::Schedule(Schedule {
                start_ms: scheduled_at_ms
                    + if outcome == FixedSubscriptionBillingOutcome::Paid {
                        period_ms
                    } else {
                        retry_backoff_ms
                    },
                period_ms: None,
            })),
        )
        .with_metadata(trigger_metadata);
        expected.push(InstructionBox::from(Register::trigger(Trigger::new(
            trigger_id, action,
        ))));
    }
    assert_eq!(host.queued, expected);
    assert_eq!(
        gas,
        expected.iter().fold(0_u64, |total, instruction| {
            total.saturating_add(crate::gas::meter_instruction(instruction))
        })
    );
    #[cfg(feature = "telemetry")]
    if let Some(metrics) = metrics {
        assert_eq!(
            metrics
                .subscription_billing_attempts_total
                .with_label_values(&["fixed"])
                .get(),
            1
        );
        assert_eq!(
            metrics
                .subscription_billing_outcomes_total
                .with_label_values(&["fixed", "paid"])
                .get(),
            1
        );
    }
}
#[test]
#[allow(clippy::too_many_lines)]
fn subscription_bill_fixed_plan_transfers_and_reschedules() {
    assert_fixed_subscription_billing(FixedSubscriptionBillingOutcome::Paid);
}

#[test]
#[allow(clippy::too_many_lines)]
fn subscription_usage_recording_and_billing_use_nominal_quantities() {
    crate::test_alias::ensure();
    let provider = fixture_account_in_domain("acme", "commerce");
    let subscriber = fixture_account_in_domain("alice", "users");
    let plan_id: AssetDefinitionId = iroha_data_model::asset::AssetDefinitionId::new(
        DomainId::try_new("commerce", "universal").unwrap(),
        "usage_plan".parse().unwrap(),
    );
    let charge_asset_id: AssetDefinitionId = iroha_data_model::asset::AssetDefinitionId::new(
        DomainId::try_new("pay", "universal").unwrap(),
        "usd".parse().unwrap(),
    );
    let unit_key: Name = "compute_ms".parse().unwrap();
    let trigger_id: TriggerId = "sub-usage".parse().unwrap();

    let plan = SubscriptionPlan {
        provider: provider.clone(),
        billing: SubscriptionBilling {
            cadence: SubscriptionCadence::FixedPeriod(SubscriptionFixedPeriodCadence {
                period_ms: 1_000,
            }),
            bill_for: SubscriptionBillFor::PreviousPeriod,
            retry_backoff_ms: 100,
            max_failures: 3,
            grace_ms: 500,
        },
        pricing: SubscriptionPricing::Usage(SubscriptionUsagePricing {
            unit_price: Quantity::from(2_u32),
            unit_key: unit_key.clone(),
            asset_definition: charge_asset_id.clone(),
        }),
    };

    let mut plan_def =
        AssetDefinition::new(plan_id.clone(), NumericSpec::integer()).build(&provider);
    let plan_key: Name = SUBSCRIPTION_PLAN_METADATA_KEY.parse().unwrap();
    plan_def.metadata.insert(plan_key, Json::new(plan.clone()));
    let charge_def =
        AssetDefinition::new(charge_asset_id.clone(), NumericSpec::integer()).build(&provider);
    let subscriber_asset_id = AssetId::of(charge_asset_id.clone(), subscriber.clone());
    let subscriber_asset = Asset::new(subscriber_asset_id.clone(), Quantity::from(100_u32));

    let mut usage_accumulated = BTreeMap::new();
    usage_accumulated.insert(unit_key.clone(), Quantity::from(10_u32));
    let subscription_state = SubscriptionState {
        plan_id,
        provider: provider.clone(),
        subscriber: subscriber.clone(),
        status: SubscriptionStatus::Active,
        current_period_start_ms: 0,
        current_period_end_ms: 1_000,
        next_charge_ms: 1_000,
        cancel_at_period_end: false,
        cancel_at_ms: None,
        failure_count: 0,
        usage_accumulated,
        billing_trigger_id: trigger_id.clone(),
    };
    let mut nft_meta = Metadata::default();
    let subscription_key: Name = SUBSCRIPTION_METADATA_KEY.parse().unwrap();
    nft_meta.insert(
        subscription_key.clone(),
        Json::new(subscription_state.clone()),
    );
    let nft_id: NftId = "sub-usage$subscriptions.universal".parse().unwrap();
    let nft = Nft::new(nft_id.clone(), nft_meta).build(&subscriber);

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
    let world = World::with_assets(
        domains,
        accounts,
        [plan_def, charge_def],
        [subscriber_asset],
        [nft],
    );

    let bytecode = IvmBytecode::from_compiled(ivm::ProgramMetadata::default().encode());
    let mut trigger_metadata = Metadata::default();
    let trigger_ref_key: Name = SUBSCRIPTION_TRIGGER_REF_METADATA_KEY.parse().unwrap();
    trigger_metadata.insert(
        trigger_ref_key,
        Json::new(SubscriptionTriggerRef {
            subscription_nft_id: nft_id.clone(),
        }),
    );
    let mut action = SpecializedAction::new(
        Executable::Ivm(bytecode),
        Repeats::Exactly(1),
        subscriber.clone(),
        TimeEventFilter(ExecutionTime::Schedule(Schedule {
            start_ms: 1_000,
            period_ms: None,
        })),
    );
    action.metadata = trigger_metadata;
    let trigger = SpecializedTrigger::new(trigger_id.clone(), action);
    {
        let mut block = world.triggers.block();
        let mut transaction = block.transaction();
        transaction
            .add_time_trigger(trigger)
            .expect("add usage billing trigger");
        transaction.apply();
        block.commit();
    }

    let state = test_state(world);
    let view = state.view();

    let mut billing_host = CoreHostImpl::new(subscriber.clone());
    billing_host.set_query_state(&view);
    billing_host.set_trigger_id(trigger_id);
    billing_host.set_block_time_ms(1_000);
    let mut billing_vm = IVM::new(1_000_000);
    let billing_gas = billing_host
        .syscall(ivm_sys::SYSCALL_SUBSCRIPTION_BILL, &mut billing_vm)
        .expect("usage billing");

    let billed_amount = Quantity::from(20_u32);
    let expected_transfer = InstructionBox::from(Transfer::asset_quantity(
        subscriber_asset_id,
        billed_amount.clone(),
        provider.clone(),
    ));
    assert_eq!(
        billing_host
            .queued
            .first()
            .map(|queued| &queued.instruction),
        Some(&expected_transfer),
        "ten accumulated units at two units of price must bill exactly twenty"
    );
    assert_eq!(billing_host.queued.len(), 5);
    assert_eq!(
        billing_gas,
        billing_host.queued.iter().fold(0_u64, |gas, instruction| {
            gas.saturating_add(crate::gas::meter_instruction(&instruction.instruction))
        })
    );

    let mut expected_billed_state = subscription_state.clone();
    expected_billed_state.current_period_start_ms = 1_000;
    expected_billed_state.current_period_end_ms = 2_000;
    expected_billed_state.next_charge_ms = 2_000;
    expected_billed_state.usage_accumulated.remove(&unit_key);
    let expected_billed_set = InstructionBox::from(SetKeyValue::nft(
        nft_id.clone(),
        subscription_key.clone(),
        Json::new(expected_billed_state),
    ));
    assert_eq!(
        billing_host.queued.get(1).map(|queued| &queued.instruction),
        Some(&expected_billed_set)
    );

    let expected_invoice = SubscriptionInvoice {
        subscription_nft_id: nft_id.clone(),
        period_start_ms: 0,
        period_end_ms: 1_000,
        attempted_at_ms: 1_000,
        amount: billed_amount,
        asset_definition: charge_asset_id,
        status: SubscriptionInvoiceStatus::Paid,
        tx_hash: None,
    };
    let invoice_key: Name = SUBSCRIPTION_INVOICE_METADATA_KEY.parse().unwrap();
    let expected_invoice_set = InstructionBox::from(SetKeyValue::nft(
        nft_id.clone(),
        invoice_key,
        Json::new(expected_invoice),
    ));
    assert_eq!(
        billing_host.queued.get(2).map(|queued| &queued.instruction),
        Some(&expected_invoice_set)
    );

    let delta = SubscriptionUsageDelta {
        subscription_nft_id: nft_id.clone(),
        unit_key: unit_key.clone(),
        delta: Quantity::from(5_u32),
    };
    let args = Json::new(delta);
    let mut host = CoreHostImpl::with_accounts_and_args(
        subscriber.clone(),
        Arc::new(vec![provider, subscriber]),
        args,
    );
    host.set_query_state(&view);
    let mut vm = IVM::new(1_000_000);

    let gas = host
        .syscall(ivm_sys::SYSCALL_SUBSCRIPTION_RECORD_USAGE, &mut vm)
        .expect("usage record");

    let mut expected_state = subscription_state;
    expected_state
        .usage_accumulated
        .insert(unit_key, Quantity::from(15_u32));
    let expected_set = InstructionBox::from(SetKeyValue::nft(
        nft_id,
        subscription_key,
        Json::new(expected_state),
    ));
    assert_eq!(host.queued, vec![expected_set.clone()]);
    assert_eq!(gas, crate::gas::meter_instruction(&expected_set));
}

#[test]
fn subscription_plan_metadata_rejects_negative_usage_unit_price() {
    crate::test_alias::ensure();
    let provider = fixture_account_in_domain("acme", "commerce");
    let plan_id: AssetDefinitionId = iroha_data_model::asset::AssetDefinitionId::new(
        DomainId::try_new("commerce", "universal").unwrap(),
        "usage_plan".parse().unwrap(),
    );
    let charge_asset_id: AssetDefinitionId = iroha_data_model::asset::AssetDefinitionId::new(
        DomainId::try_new("pay", "universal").unwrap(),
        "usd".parse().unwrap(),
    );
    let plan = SubscriptionPlan {
        provider: provider.clone(),
        billing: SubscriptionBilling {
            cadence: SubscriptionCadence::FixedPeriod(SubscriptionFixedPeriodCadence {
                period_ms: 1_000,
            }),
            bill_for: SubscriptionBillFor::PreviousPeriod,
            retry_backoff_ms: 100,
            max_failures: 3,
            grace_ms: 500,
        },
        pricing: SubscriptionPricing::Usage(SubscriptionUsagePricing {
            unit_price: Quantity::from(2_u32),
            unit_key: "compute_ms".parse().unwrap(),
            asset_definition: charge_asset_id,
        }),
    };
    let valid_json = Json::new(plan);
    let forged_text = valid_json
        .get()
        .replacen("\"unit_price\":\"2\"", "\"unit_price\":\"-2\"", 1);
    assert_ne!(
        forged_text.as_str(),
        valid_json.get().as_str(),
        "fixture must replace the encoded nominal unit price"
    );

    let mut plan_definition =
        AssetDefinition::new(plan_id.clone(), NumericSpec::integer()).build(&provider);
    let plan_key: Name = SUBSCRIPTION_PLAN_METADATA_KEY.parse().unwrap();
    plan_definition.metadata.insert(
        plan_key,
        Json::from_str_norito(&forged_text).expect("syntactically valid forged JSON"),
    );
    let world = World::with_assets(
        [Domain::new(DomainId::try_new("commerce", "universal").unwrap()).build(&provider)],
        [build_fixture_account(&provider, &provider)],
        [plan_definition],
        Vec::<Asset>::new(),
        Vec::<Nft>::new(),
    );
    let state = test_state(world);
    let view = state.view();

    assert!(matches!(
        CoreHostImpl::<NoQueryState>::subscription_plan(&view, &plan_id),
        Err(ivm::VMError::NoritoInvalid)
    ));
}

#[test]
#[allow(clippy::too_many_lines)]
fn subscription_bill_failed_reschedules_and_records_invoice() {
    assert_fixed_subscription_billing(FixedSubscriptionBillingOutcome::Failed);
}

#[test]
#[allow(clippy::too_many_lines)]
fn subscription_bill_suspends_after_max_failures() {
    assert_fixed_subscription_billing(FixedSubscriptionBillingOutcome::Suspended);
}

#[test]
fn queue_instructions_accumulates_gas_and_enqueues() {
    let authority = (*ALICE_ID).clone();
    let mut host = CoreHost::new(authority);
    let instr_one = InstructionBox::from(Log::new(iroha_logger::Level::INFO, "one".to_string()));
    let instr_two = InstructionBox::from(Log::new(iroha_logger::Level::WARN, "two".to_string()));
    let expected = crate::gas::meter_instruction(&instr_one)
        .saturating_add(crate::gas::meter_instruction(&instr_two));

    let gas = host.queue_instructions(vec![instr_one.clone(), instr_two.clone()]);

    assert_eq!(gas, expected);
    assert_eq!(host.queued, vec![instr_one, instr_two]);
}

#[test]
fn bounded_host_stops_queue_growth_before_push() {
    let authority = (*ALICE_ID).clone();
    let mut host = CoreHost::new(authority);
    host.restrict_output_limits(HostOutputLimits::new(2, 1024 * 1024));
    let instruction =
        InstructionBox::from(Log::new(iroha_logger::Level::INFO, "bounded".to_owned()));

    for _ in 0..10_000 {
        host.queue_instruction(instruction.clone());
    }

    assert_eq!(host.queued.len(), 2);
    assert!(matches!(
        host.output_budget_violation(),
        Some(HostOutputBudgetViolation::ItemCount {
            attempted: 3,
            limit: 2
        })
    ));
}

#[test]
fn tooling_output_limit_cannot_widen_consensus_budget() {
    let authority = (*ALICE_ID).clone();
    let mut host = CoreHost::new(authority);
    let mut parameters = SmartContractParameters::default();
    parameters.max_output_items = NonZeroU64::new(7).expect("non-zero item limit");
    parameters.max_output_bytes = NonZeroU64::new(4096).expect("non-zero byte limit");
    host.set_output_limits_from_parameters(parameters);

    host.restrict_output_limits(HostOutputLimits::new(70, 40_960));

    assert_eq!(
        host.instruction_queue_limits,
        HostOutputLimits::new(7, 4096)
    );
}

#[test]
fn bounded_host_stops_unique_durable_state_growth_before_insert() {
    let authority = (*ALICE_ID).clone();
    let mut host = CoreHost::new(authority);
    host.restrict_output_limits(HostOutputLimits::new(3, 1024 * 1024));

    for index in 0..10_000 {
        let key: StatePath = format!("bounded_state_{index}")
            .parse()
            .expect("valid state path");
        if host.try_reserve_durable_state_update(&key, 32) {
            host.durable_state_overlay.insert(key, Some(vec![0; 32]));
        }
    }

    assert_eq!(host.durable_state_overlay.len(), 3);
    assert!(matches!(
        host.output_budget_violation(),
        Some(HostOutputBudgetViolation::ItemCount {
            attempted: 4,
            limit: 3
        })
    ));
}

fn bind_sccp_test_contract(host: &mut CoreHost, nonce: u64) {
    let authority = host.authority.clone();
    let contract_address = derive_fixture_contract_address(&authority, nonce)
        .expect("derive SCCP test contract address");
    let authorization = ContractEntrypointAuthorizationSnapshot::new(
        authority,
        "dispatch_sccp_message".to_owned(),
        None,
        &crate::smartcontracts::code::BoundContractIdentity {
            contract_address: contract_address.clone(),
            contract_alias: None,
            contract_alias_binding: None,
            code_hash: Hash::new(b"SCCP proved host test contract"),
        },
    );
    host.bind_contract_runtime_context(contract_address.subject_id(), authorization);
}

fn enable_sccp_test_proved_execution(host: &mut CoreHost, nonce: u64) {
    bind_sccp_test_contract(host, nonce);
    host.enable_sccp_recording_for_ivm_proved_execution()
        .expect("authenticated root contract can enter IvmProved execution scope");
}

fn assert_sccp_record_syscall_rejected(mut host: CoreHost, expected: ivm::VMError) {
    let mut vm = ivm::IVM::new(1_000_000);
    let instruction =
        InstructionBox::from(crate::bridge::test_record_sccp_message(vec![1, 2, 3, 4]));
    let payload = norito::to_bytes(&instruction).expect("encode instruction");
    let ptr = store_tlv(&mut vm, PointerType::NoritoBytes, &payload);
    vm.set_register(10, ptr);
    vm.set_register(
        11,
        ivm_sys::SMARTCONTRACT_INSTRUCTION_TAG_RECORD_SCCP_MESSAGE,
    );

    assert_eq!(
        host.syscall(ivm_sys::SYSCALL_SMARTCONTRACT_EXECUTE_INSTRUCTION, &mut vm),
        Err(expected)
    );
    assert!(host.queued.is_empty());
}

#[test]
fn execute_instruction_syscall_allows_sccp_record_message() {
    let authority = (*ALICE_ID).clone();
    let mut host = CoreHost::new(authority);
    enable_sccp_test_proved_execution(&mut host, 301);
    let mut vm = ivm::IVM::new(1_000_000);
    let instruction =
        InstructionBox::from(crate::bridge::test_record_sccp_message(vec![1, 2, 3, 4]));
    let payload = norito::to_bytes(&instruction).expect("encode instruction");
    let ptr = store_tlv(&mut vm, PointerType::NoritoBytes, &payload);
    vm.set_register(10, ptr);
    vm.set_register(
        11,
        ivm_sys::SMARTCONTRACT_INSTRUCTION_TAG_RECORD_SCCP_MESSAGE,
    );

    let gas = host
        .syscall(ivm_sys::SYSCALL_SMARTCONTRACT_EXECUTE_INSTRUCTION, &mut vm)
        .expect("SCCP record instruction should be queued");

    assert_eq!(gas, crate::gas::meter_instruction(&instruction));
    assert_eq!(host.queued.len(), 1);
    assert_eq!(host.queued[0].instruction, instruction);
    assert!(host.queued[0].contract_runtime_context.is_some());
    assert!(host.queued[0].entrypoint_authorization.is_some());
}

#[test]
fn execute_instruction_syscall_rejects_sccp_without_proved_contract_scope() {
    let authority = (*ALICE_ID).clone();
    assert_sccp_record_syscall_rejected(
        local_contract_host(authority.clone()),
        ivm::VMError::PermissionDenied,
    );

    let mut ordinary_contract = CoreHost::new(authority);
    bind_sccp_test_contract(&mut ordinary_contract, 302);
    assert_sccp_record_syscall_rejected(ordinary_contract, ivm::VMError::PermissionDenied);
}

#[test]
fn generic_execution_rejects_sccp_before_operation_specific_admission() {
    let mut host = CoreHost::new((*ALICE_ID).clone());
    host.set_generic_execution();
    assert_sccp_record_syscall_rejected(
        host,
        ivm::VMError::GenericSyscallNotAllowed {
            syscall: ivm_sys::SYSCALL_SMARTCONTRACT_EXECUTE_INSTRUCTION,
        },
    );
}

#[test]
fn execute_instruction_syscall_rejects_retired_blob_payload_forms() {
    let authority = (*ALICE_ID).clone();
    let instruction =
        InstructionBox::from(crate::bridge::test_record_sccp_message(vec![1, 2, 3, 4]));
    let payload = norito::to_bytes(&instruction).expect("encode instruction");
    let retired_payloads = [payload.clone(), hex::encode(payload).into_bytes()];

    for retired_payload in retired_payloads {
        let mut host = CoreHost::new(authority.clone());
        enable_sccp_test_proved_execution(&mut host, 304);
        let mut vm = ivm::IVM::new(1_000_000);
        let ptr = store_tlv(&mut vm, PointerType::Blob, &retired_payload);
        vm.set_register(10, ptr);
        vm.set_register(
            11,
            ivm_sys::SMARTCONTRACT_INSTRUCTION_TAG_RECORD_SCCP_MESSAGE,
        );

        assert_eq!(
            host.syscall(ivm_sys::SYSCALL_SMARTCONTRACT_EXECUTE_INSTRUCTION, &mut vm),
            Err(ivm::VMError::NoritoInvalid)
        );
        assert_eq!(vm.register(10), ptr);
        assert!(host.queued.is_empty());
    }
}

#[test]
fn execute_instruction_syscall_rejects_zero_unknown_and_mismatched_tags() {
    let authority = (*ALICE_ID).clone();
    let instruction =
        InstructionBox::from(crate::bridge::test_record_sccp_message(vec![1, 2, 3, 4]));
    let payload = norito::to_bytes(&instruction).expect("encode instruction");

    for operation_tag in [
        0,
        ivm_sys::SMARTCONTRACT_INSTRUCTION_TAG_SUBMIT_BALLOT,
        ivm_sys::SMARTCONTRACT_INSTRUCTION_TAG_UNSHIELD,
        u64::MAX,
    ] {
        let mut host = local_contract_host(authority.clone());
        let mut vm = ivm::IVM::new(1_000_000);
        let ptr = store_tlv(&mut vm, PointerType::NoritoBytes, &payload);
        vm.set_register(10, ptr);
        vm.set_register(11, operation_tag);

        assert_eq!(
            host.syscall(ivm_sys::SYSCALL_SMARTCONTRACT_EXECUTE_INSTRUCTION, &mut vm),
            Err(ivm::VMError::PermissionDenied),
        );
        assert!(
            host.queued.is_empty(),
            "rejected tag must not enqueue an ISI"
        );
    }
}

#[test]
fn execute_instruction_syscall_rejects_retired_generic_instruction_types() {
    let authority = (*ALICE_ID).clone();
    let instruction = InstructionBox::from(Log::new(
        iroha_logger::Level::INFO,
        "opaque generic instruction".to_owned(),
    ));
    let payload = norito::to_bytes(&instruction).expect("encode generic instruction");
    let mut host = CoreHost::new(authority);
    enable_sccp_test_proved_execution(&mut host, 305);
    let mut vm = ivm::IVM::new(1_000_000);
    let ptr = store_tlv(&mut vm, PointerType::NoritoBytes, &payload);
    vm.set_register(10, ptr);
    vm.set_register(
        11,
        ivm_sys::SMARTCONTRACT_INSTRUCTION_TAG_RECORD_SCCP_MESSAGE,
    );

    assert_eq!(
        host.syscall(ivm_sys::SYSCALL_SMARTCONTRACT_EXECUTE_INSTRUCTION, &mut vm),
        Err(ivm::VMError::PermissionDenied),
    );
    assert!(host.queued.is_empty());
}

#[test]
fn unaffordable_proof_instruction_preserves_queue_and_verification_latch() {
    let _gas_lock = crate::gas::lock_confidential_gas_for_tests();
    struct ResetConfidentialGas;
    impl Drop for ResetConfidentialGas {
        fn drop(&mut self) {
            crate::gas::configure_confidential_gas(crate::gas::ConfidentialGasSchedule::default());
        }
    }
    let _reset = ResetConfidentialGas;
    crate::gas::configure_confidential_gas(crate::gas::ConfidentialGasSchedule {
        base_verify: u64::MAX,
        per_public_input: u64::MAX,
        per_proof_byte: u64::MAX,
        per_nullifier: u64::MAX,
        per_commitment: u64::MAX,
    });

    let backend: iroha_schema::Ident = "halo2/ipa".into();
    let proof = ProofAttachment::new_ref(
        backend.clone(),
        ProofBox::new(backend.clone(), vec![0xa5]),
        VerifyingKeyId::new(backend.as_str(), "extreme-gas-ballot"),
    );
    let instruction = InstructionBox::from(DMZk::SubmitBallot {
        election_id: "election".to_owned(),
        ciphertext: vec![0x11; 32],
        ballot_proof: proof,
        nullifier: [0x22; 32],
    });
    let payload = norito::to_bytes(&instruction).expect("encode proof instruction");
    let code = syscall_then_halt(
        ivm_sys::SYSCALL_SMARTCONTRACT_EXECUTE_INSTRUCTION,
        "syscall fits",
    );
    let mut vm = IVM::new(10_000);
    vm.load_program(&build_authenticated_test_contract_program(&code, 0, true))
        .expect("load proof instruction program");
    let instruction_ptr = store_tlv(&mut vm, PointerType::NoritoBytes, &payload);
    vm.set_register(10, instruction_ptr);
    vm.set_register(11, ivm_sys::SMARTCONTRACT_INSTRUCTION_TAG_SUBMIT_BALLOT);
    let pending_hash = [0x42; 32];
    let mut host = local_contract_host((*ALICE_ID).clone());
    Arc::make_mut(&mut host.zk_last_env_hash_ballot).push_back(pending_hash);

    let error = vm
        .run_with_host(&mut host)
        .expect_err("extreme proof gas exceeds the reserved budget");

    assert_eq!(error, ivm::VMError::OutOfGas);
    assert_eq!(
        vm.remaining_gas(),
        0,
        "a state-dependent proof failure consumes its fail-closed reserve"
    );
    assert!(host.queued.is_empty(), "no instruction may be published");
    assert_eq!(
        host.zk_last_env_hash_ballot.front(),
        Some(&pending_hash),
        "failed affordability must not consume the proof latch"
    );
    assert_eq!(vm.register(10), instruction_ptr);

    let escrow_name = Name::from_str("extreme_gas_escrow").expect("escrow name");
    let escrow = OpenAnonymousAssetEscrow::with_evidence_hashes(
        CoreHost::escrow_id_from_name(&escrow_name),
        AssetDefinitionId::new(
            DomainId::try_new("wonderland", "universal").expect("domain"),
            "xor".parse().expect("asset name"),
        ),
        vec![[0x51; 32]],
        [0x52; 32],
        ProofAttachment::new_ref(
            backend.clone(),
            ProofBox::new(backend.clone(), vec![0x53]),
            VerifyingKeyId::new(backend.as_str(), "extreme-gas-escrow"),
        ),
        Some([0x54; 32]),
        Vec::new(),
    );
    let escrow_payload = norito::to_bytes(&escrow).expect("encode anonymous escrow");
    let escrow_code = [
        ivm::encoding::wide::encode_sys(
            ivm::instruction::wide::system::SCALL,
            u8::try_from(ivm_sys::SYSCALL_ANONYMOUS_ESCROW_OPEN_OFFER).expect("syscall fits"),
        )
        .to_le_bytes(),
        ivm::encoding::wide::encode_halt().to_le_bytes(),
    ]
    .concat();
    let mut escrow_vm = IVM::new(10_000);
    escrow_vm
        .load_program(&build_authenticated_test_contract_program(
            &escrow_code,
            0,
            true,
        ))
        .expect("load anonymous escrow program");
    let escrow_ptr = store_tlv(&mut escrow_vm, PointerType::NoritoBytes, &escrow_payload);
    escrow_vm.set_register(10, escrow_ptr);
    let mut escrow_host = local_contract_host((*ALICE_ID).clone());

    let error = escrow_vm
        .run_with_host(&mut escrow_host)
        .expect_err("extreme proof gas exceeds the escrow reserve");

    assert_eq!(error, ivm::VMError::OutOfGas);
    assert_eq!(
        escrow_vm.remaining_gas(),
        0,
        "a state-dependent escrow failure consumes its fail-closed reserve"
    );
    assert!(
        escrow_host.queued.is_empty(),
        "unaffordable native proof instruction must not be queued"
    );
    assert_eq!(escrow_vm.register(10), escrow_ptr);
}

#[test]
fn by_call_bytes_param_can_coexist_with_canonical_asset_operation() {
    crate::test_alias::ensure();
    let authority = (*ALICE_ID).clone();
    let source =
        include_str!("../../../../../../../fixtures/kotodama/ivm_host/burn_with_memo_8b14da79.ko");
    let compiler =
        ivm::KotodamaCompiler::new_with_options(ivm::kotodama::compiler::CompilerOptions {
            force_zk: true,
            mode: ivm::kotodama::compiler::CompilerMode::Production,
            ..ivm::kotodama::compiler::CompilerOptions::default()
        });
    let (code, _manifest) = compiler
        .compile_source_with_manifest(source)
        .expect("compile by-call contract");
    let parsed = ivm::ProgramMetadata::parse(&code).expect("parse contract metadata");
    let descriptor = parsed
        .contract_interface
        .as_ref()
        .expect("contract interface")
        .entrypoints
        .iter()
        .find(|candidate| candidate.name == "burn_with_memo")
        .expect("burn_with_memo entrypoint");
    let argument_schema = descriptor
        .argument_schema
        .as_ref()
        .expect("burn_with_memo argument schema");
    let entry_pc = parsed.prefix_len() as u64 + descriptor.entry_pc;

    let settlement_asset_def = AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").unwrap(),
        "rose".parse().unwrap(),
    );
    let authority_literal = authority
        .canonical_i105()
        .expect("canonical authority literal");
    let settlement_asset_literal = settlement_asset_def.canonical_address();
    let memo_hex = format!("0x{}", hex::encode([1_u8, 2, 3, 4]));
    let args = Json::from_str_norito(&format!(
        r#"{{"sender":"{authority_literal}","settlement_asset":"{settlement_asset_literal}","amount":"1","memo":"{memo_hex}"}}"#,
    ))
    .expect("memo payload JSON");
    let canonical = ivm::encode_argument_record_from_json(argument_schema, &args)
        .expect("encode canonical burn_with_memo arguments");
    let prepared = ivm::prepare_argument_record_with_gas_limit(
        argument_schema,
        Arc::from(canonical),
        50_000_000,
    )
    .expect("prepare gas-aware burn_with_memo arguments");
    let mut host: CoreHost = CoreHostImpl::with_accounts_and_argument_record(
        authority.clone(),
        Arc::new(vec![authority.clone()]),
        Some(prepared.clone()),
    );
    let mut vm = ivm::IVM::new(50_000_000);
    vm.load_program(&code).expect("load contract");
    vm.set_register(1, vm.memory.code_len());
    vm.set_program_counter(entry_pc).expect("seek entrypoint");
    prepared
        .precharge_vm(&mut vm)
        .expect("precharge canonical burn_with_memo arguments");

    vm.run_with_host(&mut host)
        .expect("bytes-bearing burn entrypoint should run");

    let burn = InstructionBox::from(BurnBox::from(Burn::asset_quantity(
        1_u32,
        AssetId::of(settlement_asset_def, authority),
    )));
    assert_eq!(host.queued, vec![burn]);
}

#[test]
fn kotodama_source_rejects_opaque_instruction_submission() {
    let source = include_str!(
        "../../../../../../../fixtures/kotodama/ivm_host/opaque_instruction_submission_4e2d5de2.ko"
    );
    // This is intentionally the non-deployable local harness profile: the
    // retired opaque-instruction escape must remain outside the public language surface.
    let error = ivm::KotodamaCompiler::new_with_options(ivm::kotodama::compiler::CompilerOptions {
        mode: ivm::kotodama::compiler::CompilerMode::Test,
        ..ivm::kotodama::compiler::CompilerOptions::default()
    })
    .compile_source_with_manifest(source)
    .expect_err("opaque instruction submission must remain source-inaccessible");

    let rendered = error.to_string();
    assert!(
        rendered.contains("error[K2002]")
            && rendered.contains("unknown function or builtin `execute_instruction`"),
        "unexpected compile error: {error}"
    );
}

#[test]
fn execute_instruction_syscall_accepts_code_literal_sccp_record_message() {
    let authority = (*ALICE_ID).clone();
    let mut host = CoreHost::new(authority);
    enable_sccp_test_proved_execution(&mut host, 303);
    let instruction =
        InstructionBox::from(crate::bridge::test_record_sccp_message(vec![1, 2, 3, 4]));
    let payload = norito::to_bytes(&instruction).expect("encode instruction");
    let tlv = make_tlv(PointerType::NoritoBytes as u16, &payload);
    let contract_interface = ivm::EmbeddedContractInterfaceV1 {
        seiyaku_name: "CodeLiteralSccpHarness".to_owned(),
        compiler_fingerprint: "iroha-core-host-tests".to_owned(),
        abi_hash: ivm_sys::compute_abi_hash(ivm::SyscallPolicy::AbiV1),
        features_bitmap: ivm::CONTRACT_FEATURE_BIT_ZK,
        access_set_hints: None,
        kotoba: Vec::new(),
        entrypoints: vec![ivm::EmbeddedEntrypointDescriptor {
            name: "dispatch_sccp_message".to_owned(),
            kind: iroha_data_model::smart_contract::manifest::EntryPointKind::Kotoage,
            params: Vec::new(),
            argument_schema: None,
            return_type: None,
            return_schema: None,
            permission: Some("CanRecordSccpMessage".to_owned()),
            read_keys: Vec::new(),
            write_keys: Vec::new(),
            access_hints_complete: None,
            access_hints_skipped: Vec::new(),
            triggers: Vec::new(),
            entry_pc: 0,
        }],
        states: Vec::new(),
        error_codes: Vec::new(),
    };
    let contract_section = contract_interface.encode_section();
    let literal_descriptor_len = core::mem::size_of::<u64>();
    let literal_data_offset = 16 + literal_descriptor_len;
    let post_pad = (4 - ((contract_section.len() + literal_data_offset + tlv.len()) % 4)) % 4;

    let mut program = ivm::ProgramMetadata {
        max_cycles: 1_000_000,
        mode: ivm::ivm_mode::ZK,
        vector_length: 4,
        ..Default::default()
    }
    .encode();
    program.extend_from_slice(&contract_section);
    program.extend_from_slice(b"LTLB");
    program.extend_from_slice(&1u32.to_le_bytes());
    program.extend_from_slice(&(post_pad as u32).to_le_bytes());
    program.extend_from_slice(&(tlv.len() as u32).to_le_bytes());
    let literal_descriptor = ivm::encode_literal_descriptor(
        ivm::LiteralKindV1::PointerTlv,
        u64::try_from(literal_data_offset).expect("literal offset fits u64"),
    )
    .expect("encode pointer literal descriptor");
    program.extend_from_slice(&literal_descriptor.to_le_bytes());
    program.extend_from_slice(&tlv);
    program.extend(std::iter::repeat_n(0u8, post_pad));
    program.extend_from_slice(
        &ivm::encoding::wide::encode_literal(ivm::instruction::wide::memory::LDLIT, 10, 0)
            .to_le_bytes(),
    );
    program.extend_from_slice(
        &ivm::encoding::wide::encode_ri(
            ivm::instruction::wide::arithmetic::ADDI,
            11,
            0,
            i8::try_from(ivm_sys::SMARTCONTRACT_INSTRUCTION_TAG_RECORD_SCCP_MESSAGE)
                .expect("operation tag fits in ADDI immediate"),
        )
        .to_le_bytes(),
    );
    program.extend_from_slice(
        &ivm::encoding::wide::encode_sys(
            ivm::instruction::wide::system::SCALL,
            ivm_sys::SYSCALL_SMARTCONTRACT_EXECUTE_INSTRUCTION as u8,
        )
        .to_le_bytes(),
    );
    program.extend_from_slice(&ivm::encoding::wide::encode_halt().to_le_bytes());

    let mut vm = ivm::IVM::new(50_000_000);
    vm.load_program(&program).expect("load program");
    vm.run_with_host(&mut host)
        .expect("code literal SCCP record instruction should be queued");

    assert_eq!(host.queued.len(), 1);
    assert_eq!(host.queued[0].instruction, instruction);
    assert!(host.queued[0].contract_runtime_context.is_some());
    assert!(host.queued[0].entrypoint_authorization.is_some());
}

#[test]
fn execute_instruction_syscall_rejects_unindexed_literal_data_without_host_effects() {
    let authority = (*ALICE_ID).clone();
    let host = CoreHost::new(authority);
    let instruction =
        InstructionBox::from(crate::bridge::test_record_sccp_message(vec![1, 2, 3, 4]));
    let payload = norito::to_bytes(&instruction).expect("encode instruction");
    let tlv = make_tlv(PointerType::NoritoBytes as u16, &payload);
    let post_pad = (4 - ((16 + tlv.len()) % 4)) % 4;

    let mut program = ivm::ProgramMetadata {
        max_cycles: 1_000_000,
        mode: ivm::ivm_mode::ZK,
        vector_length: 4,
        ..Default::default()
    }
    .encode();
    program.extend_from_slice(b"LTLB");
    program.extend_from_slice(&0u32.to_le_bytes());
    program.extend_from_slice(&(post_pad as u32).to_le_bytes());
    program.extend_from_slice(&(tlv.len() as u32).to_le_bytes());
    program.extend_from_slice(&tlv);
    program.extend(std::iter::repeat_n(0u8, post_pad));
    program.extend_from_slice(&ivm::encoding::wide::encode_halt().to_le_bytes());

    let mut vm = ivm::IVM::new(50_000_000);
    assert!(matches!(
        vm.load_program(&program),
        Err(ivm::VMError::InvalidMetadata)
    ));
    assert!(host.queued.is_empty());
}

#[test]
fn create_nfts_for_all_noop_syscall_charges_declared_gas() {
    let authority = (*ALICE_ID).clone();
    let mut host = CoreHost::with_accounts(authority, Arc::new(Vec::new()));
    let mut vm = ivm::IVM::new(1_000);

    let quote = host
        .prepare_syscall(ivm_sys::SYSCALL_CREATE_NFTS_FOR_ALL_USERS, &vm)
        .expect("quote create nfts for all");
    let exact = host.create_nfts_for_all_gas_quote();
    let gas = host
        .syscall(ivm_sys::SYSCALL_CREATE_NFTS_FOR_ALL_USERS, &mut vm)
        .expect("create nfts for all");

    assert_eq!(gas, CoreHost::create_nfts_for_all_gas());
    assert_eq!(exact, gas);
    assert_eq!(quote, vm.remaining_gas());
    assert!(gas <= quote);
    assert!(host.queued.is_empty());
}

#[test]
fn create_nfts_for_all_syscall_charges_at_least_declared_gas() {
    let authority = (*ALICE_ID).clone();
    let mut host = CoreHost::with_accounts(authority.clone(), Arc::new(vec![authority]));
    let mut vm = ivm::IVM::new(1_000);

    let quote = host
        .prepare_syscall(ivm_sys::SYSCALL_CREATE_NFTS_FOR_ALL_USERS, &vm)
        .expect("quote create nfts for all");
    let exact = host.create_nfts_for_all_gas_quote();
    let gas = host
        .syscall(ivm_sys::SYSCALL_CREATE_NFTS_FOR_ALL_USERS, &mut vm)
        .expect("create nfts for all");

    assert!(gas >= CoreHost::create_nfts_for_all_gas());
    assert_eq!(exact, gas);
    assert_eq!(quote, vm.remaining_gas());
    assert!(gas <= quote);
    assert_eq!(host.queued.len(), 2);
}

#[test]
fn create_nfts_for_all_supports_multisig_accounts_without_unwinding() {
    let authority = (*ALICE_ID).clone();
    let member =
        MultisigMember::new(ALICE_KEYPAIR.public_key().clone(), 1).expect("valid multisig member");
    let multisig =
        AccountId::new_multisig(MultisigPolicy::new(1, vec![member]).expect("valid policy"));
    let mut host = CoreHost::with_accounts(authority, Arc::new(vec![multisig]));
    let mut vm = ivm::IVM::new(1_000);

    host.syscall(ivm_sys::SYSCALL_CREATE_NFTS_FOR_ALL_USERS, &mut vm)
        .expect("multisig account identity must produce a deterministic NFT target");

    assert_eq!(host.queued.len(), 2);
}

#[test]
fn create_nfts_for_all_preflights_exact_gas_before_queue_mutation() {
    let authority = (*ALICE_ID).clone();
    let mut host = CoreHost::with_accounts(authority.clone(), Arc::new(vec![authority]));
    let code = syscall_then_halt(
        ivm_sys::SYSCALL_CREATE_NFTS_FOR_ALL_USERS,
        "syscall id fits in u8",
    );
    let mut vm = IVM::new(u64::MAX);
    vm.load_program(&build_program(&code, 0))
        .expect("load create-NFTs program");
    vm.set_gas_limit(20);

    let error = vm
        .run_with_host(&mut host)
        .expect_err("NFT fan-out exceeds the syscall reserve");

    assert_eq!(error, ivm::VMError::OutOfGas);
    assert_eq!(vm.remaining_gas(), 0);
    assert!(host.queued.is_empty(), "must not queue partial fan-out");
    assert_eq!(host.nft_seq, 0, "must not advance the NFT sequence");
}

#[test]
fn create_nfts_for_all_quote_caps_cardinality_and_handles_sequence_exhaustion() {
    let authority = fixture_account("alice");
    let accounts = (0..300)
        .map(|index| fixture_account_in_domain(&format!("account-{index}"), "fanout"))
        .collect();
    let mut host = CoreHost::with_accounts(authority.clone(), Arc::new(accounts));
    let mut vm = IVM::new(u64::MAX);
    let quote = host
        .prepare_syscall(ivm_sys::SYSCALL_CREATE_NFTS_FOR_ALL_USERS, &vm)
        .expect("quote capped NFT fan-out");
    let exact = host.create_nfts_for_all_gas_quote();
    let actual = host
        .syscall(ivm_sys::SYSCALL_CREATE_NFTS_FOR_ALL_USERS, &mut vm)
        .expect("execute capped NFT fan-out");
    assert_eq!(exact, actual);
    assert_eq!(quote, vm.remaining_gas());
    assert!(actual <= quote);
    assert_eq!(host.queued.len(), 512, "at most 256 NFT pairs are queued");
    assert_eq!(host.next_nft_sequence(), 256);

    let mut exhausted = CoreHost::with_accounts(
        authority,
        Arc::new(vec![
            fixture_account_in_domain("last-a", "fanout"),
            fixture_account_in_domain("last-b", "fanout"),
        ]),
    );
    exhausted.nft_seq = u64::MAX - 1;
    let quote = exhausted
        .prepare_syscall(ivm_sys::SYSCALL_CREATE_NFTS_FOR_ALL_USERS, &vm)
        .expect("quote final sequence value");
    let exact = exhausted.create_nfts_for_all_gas_quote();
    let actual = exhausted
        .syscall(ivm_sys::SYSCALL_CREATE_NFTS_FOR_ALL_USERS, &mut vm)
        .expect("execute final sequence value");
    assert_eq!(exact, actual);
    assert!(actual <= quote);
    assert_eq!(exhausted.queued.len(), 2);
    assert_eq!(exhausted.next_nft_sequence(), u64::MAX);

    exhausted.queued.clear();
    let quote = exhausted
        .prepare_syscall(ivm_sys::SYSCALL_CREATE_NFTS_FOR_ALL_USERS, &vm)
        .expect("quote exhausted sequence");
    let exact = exhausted.create_nfts_for_all_gas_quote();
    let actual = exhausted
        .syscall(ivm_sys::SYSCALL_CREATE_NFTS_FOR_ALL_USERS, &mut vm)
        .expect("exhausted sequence is a safe no-op");
    assert_eq!(exact, CoreHost::create_nfts_for_all_gas());
    assert_eq!(exact, actual);
    assert!(actual <= quote);
    assert!(exhausted.queued.is_empty());
}

#[test]
fn smartcontract_depth_noop_syscall_charges_declared_gas() {
    let authority = (*ALICE_ID).clone();
    let mut host = CoreHost::new(authority);
    let mut vm = ivm::IVM::new(1_000);
    vm.set_register(10, 0);

    let quote = host
        .prepare_syscall(ivm_sys::SYSCALL_SET_SMARTCONTRACT_EXECUTION_DEPTH, &vm)
        .expect("quote depth syscall");
    let gas = host
        .syscall(ivm_sys::SYSCALL_SET_SMARTCONTRACT_EXECUTION_DEPTH, &mut vm)
        .expect("depth syscall");

    assert_eq!(gas, CoreHost::smartcontract_depth_gas());
    assert!(gas <= quote);
    assert!(host.queued.is_empty());
}

#[test]
fn smartcontract_depth_update_syscall_charges_at_least_declared_gas() {
    let authority = (*ALICE_ID).clone();
    let mut host = CoreHost::new(authority);
    let mut vm = ivm::IVM::new(1_000);
    vm.set_register(10, 3);

    let quote = host
        .prepare_syscall(ivm_sys::SYSCALL_SET_SMARTCONTRACT_EXECUTION_DEPTH, &vm)
        .expect("quote depth syscall");
    let gas = host
        .syscall(ivm_sys::SYSCALL_SET_SMARTCONTRACT_EXECUTION_DEPTH, &mut vm)
        .expect("depth syscall");

    assert!(gas >= CoreHost::smartcontract_depth_gas());
    assert!(gas <= quote);
    assert_eq!(host.queued.len(), 1);
}

#[test]
fn queued_instruction_budget_exhaustion_is_an_immediate_vm_error() {
    let authority = (*ALICE_ID).clone();
    let mut host = CoreHost::new(authority);
    host.restrict_output_limits(HostOutputLimits::new(0, u64::MAX));
    let mut vm = ivm::IVM::new(1_000);
    vm.set_register(10, 3);

    assert_eq!(
        host.syscall(ivm_sys::SYSCALL_SET_SMARTCONTRACT_EXECUTION_DEPTH, &mut vm,),
        Err(ivm::VMError::HostOutputBudgetExceeded {
            resource: ivm::HostOutputResource::Items,
            attempted: 1,
            limit: 0,
        })
    );
    assert!(
        host.queued.is_empty(),
        "a rejected instruction must not be retained"
    );
}

#[test]
fn fastpq_batch_entry_syscall_returns_transfer_gas() {
    let authority: AccountId = fixture_account("alice");
    let mut host = CoreHost::new(authority.clone());
    host.restrict_output_limits(HostOutputLimits::new(1, 1024 * 1024));
    let mut vm = metadata_only_vm(1_000);

    host.syscall(ivm_sys::SYSCALL_TRANSFER_V1_BATCH_BEGIN, &mut vm)
        .expect("begin batch");

    let from = authority.clone();
    let to: AccountId = fixture_account("bob");
    let asset_def: AssetDefinitionId = iroha_data_model::asset::AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").unwrap(),
        "xor".parse().unwrap(),
    );
    let amount = 7_u64;

    let from_payload = norito::to_bytes(&from).expect("encode from account");
    let to_payload = norito::to_bytes(&to).expect("encode to account");
    let asset_payload = norito::to_bytes(&asset_def).expect("encode asset definition");
    let from_tlv = make_tlv(PointerType::AccountId as u16, &from_payload);
    let to_tlv = make_tlv(PointerType::AccountId as u16, &to_payload);
    let asset_tlv = make_tlv(PointerType::AssetDefinitionId as u16, &asset_payload);
    let amount_tlv = make_tlv(
        PointerType::Quantity as u16,
        &quantity_frame(&Quantity::from(amount)),
    );
    let amount_offset = 768u64;
    vm.memory.preload_input(0, &from_tlv).expect("preload from");
    vm.memory.preload_input(256, &to_tlv).expect("preload to");
    vm.memory
        .preload_input(512, &asset_tlv)
        .expect("preload asset");
    vm.memory
        .preload_input(amount_offset, &amount_tlv)
        .expect("preload amount");
    vm.set_register(10, ivm::Memory::INPUT_START);
    vm.set_register(11, ivm::Memory::INPUT_START + 256);
    vm.set_register(12, ivm::Memory::INPUT_START + 512);
    vm.set_register(13, ivm::Memory::INPUT_START + amount_offset);

    let gas = host
        .syscall(ivm_sys::SYSCALL_TRANSFER_V1, &mut vm)
        .expect("batch entry");
    for _ in 0..10_000 {
        host.syscall(ivm_sys::SYSCALL_TRANSFER_V1, &mut vm)
            .expect("over-limit batch entry remains metered");
    }
    let asset_id = AssetId::of(asset_def, from.clone());
    let isi = Transfer::asset_quantity(asset_id, amount, to);
    let expected = crate::gas::meter_instruction(&InstructionBox::from(TransferBox::from(isi)));
    assert_eq!(gas, expected);
    assert!(host.queued.is_empty());
    assert_eq!(host.fastpq_batch_entries.as_ref().map(Vec::len), Some(1));
    assert!(matches!(
        host.output_budget_violation(),
        Some(HostOutputBudgetViolation::ItemCount {
            attempted: 2,
            limit: 1
        })
    ));
}

fn scoped_transfer_state(
    authority: &AccountId,
    destination: &AccountId,
    asset_def: AssetDefinitionId,
    balance_policy: AssetBalancePolicy,
) -> State {
    let domain_id = asset_def
        .try_domain()
        .cloned()
        .unwrap_or_else(fixture_domain_id);
    let domain = Domain::new(domain_id).build(authority);
    let source_account = build_fixture_account(authority, authority);
    let destination_account = build_fixture_account(destination, authority);
    let asset_def = AssetDefinition::numeric(asset_def)
        .with_balance_scope_policy(balance_policy)
        .build(authority);
    let world = World::with([domain], [source_account, destination_account], [asset_def]);
    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    State::new_for_testing(world, kura, query)
}

fn prepare_scoped_transfer_syscall(
    vm: &mut IVM,
    from: &AccountId,
    to: &AccountId,
    asset_def: &AssetDefinitionId,
    amount: &Quantity,
    dataspace: DataSpaceId,
) {
    let from_ptr = store_tlv(vm, PointerType::AccountId, &norito_blob(from));
    let to_ptr = store_tlv(vm, PointerType::AccountId, &norito_blob(to));
    let asset_ptr = store_tlv(vm, PointerType::AssetDefinitionId, &norito_blob(asset_def));
    let amount_ptr = store_quantity(vm, amount);
    let dataspace_ptr = store_tlv(
        vm,
        PointerType::DataSpaceId,
        &norito::to_bytes(&dataspace).expect("encode dataspace"),
    );
    vm.set_register(10, from_ptr);
    vm.set_register(11, to_ptr);
    vm.set_register(12, asset_ptr);
    vm.set_register(13, amount_ptr);
    vm.set_register(14, dataspace_ptr);
}

enum GlobalTransferSyscall {
    Scoped,
    Legacy,
}

fn assert_global_transfer_syscall_queues_source(case: GlobalTransferSyscall) {
    let authority: AccountId = fixture_account("alice");
    let destination: AccountId = fixture_account("bob");
    let asset_def = AssetDefinitionId::new(fixture_domain_id(), "xor".parse().unwrap());
    let state = scoped_transfer_state(
        &authority,
        &destination,
        asset_def.clone(),
        AssetBalancePolicy::Global,
    );
    let view = state.view();
    let mut host = CoreHostImpl::new(authority.clone());
    host.set_query_state(&view);
    let mut vm = IVM::new(1_000);
    let amount = Quantity::from(5_u32);

    prepare_scoped_transfer_syscall(
        &mut vm,
        &authority,
        &destination,
        &asset_def,
        &amount,
        DataSpaceId::new(7),
    );
    match case {
        GlobalTransferSyscall::Scoped => host
            .syscall(ivm_sys::SYSCALL_TRANSFER_ASSET_SCOPED, &mut vm)
            .expect("global transfer should enqueue"),
        GlobalTransferSyscall::Legacy => host
            .syscall(ivm_sys::SYSCALL_TRANSFER_V1, &mut vm)
            .expect("legacy global transfer should enqueue"),
    };

    let expected = InstructionBox::from(TransferBox::from(Transfer::asset_quantity(
        AssetId::of(asset_def, authority),
        amount,
        destination,
    )));
    assert_eq!(host.queued, vec![expected]);
}

#[test]
fn transfer_asset_scoped_syscall_queues_global_source_for_global_definition() {
    assert_global_transfer_syscall_queues_source(GlobalTransferSyscall::Scoped);
}

#[test]
fn legacy_transfer_v1_syscall_queues_global_source_for_global_definition() {
    assert_global_transfer_syscall_queues_source(GlobalTransferSyscall::Legacy);
}

#[derive(Clone, Copy)]
enum RestrictedTransferCase {
    LegacyDefinitionHome,
    Scoped,
    InvalidDataspacePointer,
}

fn assert_restricted_transfer_syscall(case: RestrictedTransferCase) {
    let authority: AccountId = fixture_account("alice");
    let destination: AccountId = fixture_account("bob");
    let (dataspace, asset_def, catalog) = match case {
        RestrictedTransferCase::LegacyDefinitionHome => {
            let (paynet, catalog) = retail_dataspace_catalog();
            (
                paynet,
                AssetDefinitionId::new(
                    DomainId::try_new("wonderland", "paynet").unwrap(),
                    "rose".parse().unwrap(),
                ),
                Some(catalog),
            )
        }
        RestrictedTransferCase::Scoped | RestrictedTransferCase::InvalidDataspacePointer => (
            DataSpaceId::new(7),
            AssetDefinitionId::new(fixture_domain_id(), "rose".parse().unwrap()),
            None,
        ),
    };
    let state = scoped_transfer_state(
        &authority,
        &destination,
        asset_def.clone(),
        AssetBalancePolicy::DataspaceRestricted,
    );
    if let Some(catalog) = catalog {
        state.nexus.write().dataspace_catalog = catalog;
    }
    let view = state.view();
    let mut host = CoreHostImpl::new(authority.clone());
    host.set_query_state(&view);
    let mut vm = IVM::new(1_000);
    let amount = Quantity::from(5_u32);

    prepare_scoped_transfer_syscall(
        &mut vm,
        &authority,
        &destination,
        &asset_def,
        &amount,
        DataSpaceId::new(7),
    );
    match case {
        RestrictedTransferCase::LegacyDefinitionHome => {
            host.syscall(ivm_sys::SYSCALL_TRANSFER_V1, &mut vm)
                .expect("legacy restricted transfer should infer definition home dataspace");
        }
        RestrictedTransferCase::Scoped => {
            host.syscall(ivm_sys::SYSCALL_TRANSFER_ASSET_SCOPED, &mut vm)
                .expect("restricted transfer should enqueue");
        }
        RestrictedTransferCase::InvalidDataspacePointer => {
            let wrong_dataspace_ptr = store_tlv(&mut vm, PointerType::Name, b"not-a-dataspace");
            vm.set_register(14, wrong_dataspace_ptr);
            let error = host
                .syscall(ivm_sys::SYSCALL_TRANSFER_ASSET_SCOPED, &mut vm)
                .expect_err("wrong r14 pointer type should reject before queueing");
            assert!(matches!(error, ivm::VMError::NoritoInvalid));
            assert!(host.queued.is_empty());
            return;
        }
    }
    let expected = InstructionBox::from(TransferBox::from(Transfer::asset_quantity(
        AssetId::with_scope(
            asset_def,
            authority,
            AssetBalanceScope::Dataspace(dataspace),
        ),
        amount,
        destination,
    )));
    assert_eq!(host.queued, vec![expected]);
}

#[test]
fn legacy_transfer_v1_syscall_uses_definition_home_dataspace_for_restricted_definition() {
    assert_restricted_transfer_syscall(RestrictedTransferCase::LegacyDefinitionHome);
}

#[test]
fn transfer_asset_scoped_syscall_queues_dataspace_source_for_restricted_definition() {
    assert_restricted_transfer_syscall(RestrictedTransferCase::Scoped);
}

#[test]
fn transfer_asset_scoped_syscall_rejects_non_dataspace_r14() {
    assert_restricted_transfer_syscall(RestrictedTransferCase::InvalidDataspacePointer);
}

#[test]
fn fastpq_batch_apply_syscall_returns_batch_gas() {
    let authority: AccountId = fixture_account("alice");
    let mut host = CoreHost::new(authority.clone());
    let mut vm = metadata_only_vm(1_000);

    let from = authority;
    let to: AccountId = fixture_account("bob");
    let asset_def: AssetDefinitionId = iroha_data_model::asset::AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").unwrap(),
        "xor".parse().unwrap(),
    );
    let entries = vec![
        TransferAssetBatchEntry::new(from.clone(), to.clone(), asset_def.clone(), 1_u64),
        TransferAssetBatchEntry::new(from.clone(), to.clone(), asset_def.clone(), 2_u64),
    ];
    let batch = TransferAssetBatch::new(entries);
    let payload = norito::to_bytes(&batch).expect("encode batch");
    let tlv = make_tlv(PointerType::NoritoBytes as u16, &payload);
    vm.memory.preload_input(0, &tlv).expect("preload batch");
    vm.set_register(10, ivm::Memory::INPUT_START);

    let gas = host
        .syscall(ivm_sys::SYSCALL_TRANSFER_V1_BATCH_APPLY, &mut vm)
        .expect("apply batch");
    let expected = InstructionBox::from(batch.clone());
    let expected_gas = crate::gas::meter_instruction(&expected);
    assert_eq!(gas, expected_gas);
    assert_eq!(host.queued, vec![expected]);
}

#[test]
fn fastpq_batch_apply_rejects_noncanonical_amount() {
    #[derive(norito::Encode)]
    struct NonCanonicalNumeric {
        #[codec(compact)]
        mantissa: iroha_primitives::bigint::BigInt,
        #[codec(compact)]
        scale: u32,
    }

    #[derive(norito::Encode)]
    struct ForgedTransferAssetBatchEntry {
        from: AccountId,
        to: AccountId,
        asset_definition: AssetDefinitionId,
        amount: NonCanonicalNumeric,
    }

    #[derive(norito::Encode)]
    struct ForgedTransferAssetBatch {
        entries: Vec<ForgedTransferAssetBatchEntry>,
    }

    let authority: AccountId = fixture_account("alice");
    let mut host = CoreHost::new(authority.clone());
    let mut vm = IVM::new(1_000);
    let batch = ForgedTransferAssetBatch {
        entries: vec![ForgedTransferAssetBatchEntry {
            from: authority,
            to: fixture_account("bob"),
            asset_definition: AssetDefinitionId::new(fixture_domain_id(), "xor".parse().unwrap()),
            amount: NonCanonicalNumeric {
                mantissa: 10_u32.into(),
                scale: 1,
            },
        }],
    };
    let payload = norito::to_bytes(&batch).expect("encode batch");
    let ptr = store_tlv(&mut vm, PointerType::NoritoBytes, &payload);
    vm.set_register(10, ptr);

    assert!(matches!(
        host.syscall(ivm_sys::SYSCALL_TRANSFER_V1_BATCH_APPLY, &mut vm),
        Err(ivm::VMError::DecodeError)
    ));
    assert!(host.queued.is_empty());
}

pub(super) fn make_policy_snapshot(
    dsid: DataSpaceId,
    manifest_root: [u8; 32],
    current_slot: u64,
) -> AxtPolicySnapshot {
    let binding = AxtPolicyBinding {
        dsid,
        policy: AxtPolicyEntry {
            manifest_root,
            target_lane: LaneId::new(1),
            min_handle_era: 1,
            min_sub_nonce: 1,
            current_slot,
        },
    };
    AxtPolicySnapshot {
        version: AxtPolicySnapshot::compute_version(&[binding]),
        entries: vec![binding],
    }
}

pub(super) fn proof_blob_for(
    dsid: DataSpaceId,
    manifest_root: [u8; 32],
    proof_seed: &[u8],
    expiry_slot: u64,
) -> ProofBlob {
    let source_tx_commitment = test_digest(b"axt-host-test:source-tx", &[proof_seed]);
    let claim_digest = test_digest(b"axt-host-test:claim", &[proof_seed]);
    let witness_commitment = test_digest(b"axt-host-test:witness", &[proof_seed]);
    let policy_commitment = test_digest(b"axt-host-test:policy", &[&manifest_root[..]]);
    let binding = iroha_data_model::nexus::AxtFastpqBinding {
        parameter: fastpq_prover::AXT_DEFAULT_PARAMETER.to_owned(),
        source_dsid: dsid.as_u64(),
        source_dataspace: format!("test-dataspace-{}", dsid.as_u64()),
        source_receipt_id: format!("receipt-{}", hex::encode(source_tx_commitment.as_ref())),
        source_tx_commitment: hex::encode(source_tx_commitment.as_ref()),
        claim_type: "authorization".to_owned(),
        claim_digest: hex::encode(claim_digest.as_ref()),
        witness_commitment: hex::encode(witness_commitment.as_ref()),
        policy_commitment: hex::encode(policy_commitment.as_ref()),
        verified_effect_type: "test_effect".to_owned(),
        corridor: "test-corridor".to_owned(),
        verifier_id: "fastpq".to_owned(),
        verifier_version: "v1".to_owned(),
        target_dsids: vec![dsid.as_u64()],
        effect_binding: None,
    };

    let mut dsid_bytes = [0_u8; 16];
    dsid_bytes[..8].copy_from_slice(&dsid.as_u64().to_le_bytes());
    let mut batch = fastpq_prover::TransitionBatch::new(
        fastpq_prover::AXT_DEFAULT_PARAMETER,
        fastpq_prover::PublicInputs {
            dsid: dsid_bytes,
            slot: expiry_slot,
            old_root: test_digest(b"axt-host-test:old-root", &[proof_seed]).into(),
            new_root: manifest_root,
            perm_root: test_digest(b"axt-host-test:perm-root", &[proof_seed]).into(),
            tx_set_hash: test_digest(b"axt-host-test:tx-set", &[proof_seed]).into(),
        },
    );
    batch.push(fastpq_prover::StateTransition::new(
        b"axt/host/proof".to_vec(),
        proof_seed.to_vec(),
        manifest_root.to_vec(),
        fastpq_prover::OperationKind::MetaSet,
    ));
    batch.sort();
    batch.metadata.insert(
        "entry_hash".to_owned(),
        source_tx_commitment.as_ref().to_vec(),
    );
    fastpq_prover::bind_axt_batch(&mut batch, &binding).expect("bind AXT test batch");
    let proof = fastpq_prover::Prover::canonical(fastpq_prover::AXT_DEFAULT_PARAMETER)
        .expect("FASTPQ prover")
        .prove(&batch)
        .expect("FASTPQ proof");
    let fastpq_payload =
        fastpq_prover::encode_axt_fastpq_payload(&batch, proof).expect("AXT FASTPQ payload");
    let envelope = axt::AxtProofEnvelope {
        dsid,
        manifest_root,
        da_commitment: None,
        proof: fastpq_payload,
        fastpq_binding: Some(binding),
        committed_amount: None,
        amount_commitment: None,
    };
    ProofBlob {
        payload: norito::to_bytes(&envelope).expect("encode proof envelope"),
        expiry_slot: Some(expiry_slot),
    }
}

fn test_digest(domain: &[u8], parts: &[&[u8]]) -> iroha_crypto::Hash {
    let mut payload = Vec::new();
    payload.extend_from_slice(domain);
    for part in parts {
        payload.extend_from_slice(part);
    }
    iroha_crypto::Hash::new(payload)
}

#[cfg(feature = "zk-halo2-ipa")]
#[test]
fn compute_envelope_hash_rejects_invalid_payload() {
    let err = CoreHost::compute_envelope_hash(b"invalid envelope")
        .expect_err("invalid envelope should fail");
    assert!(matches!(err, ivm::VMError::NoritoInvalid));
}

#[cfg(feature = "zk-halo2-ipa")]
#[test]
fn compute_envelope_hash_accepts_norito_envelope() {
    let envelope = sample_open_verify_envelope();
    let payload = norito::to_bytes(&envelope).expect("encode envelope");
    let hash = CoreHost::compute_envelope_hash(&payload).expect("hash envelope");
    let expected: [u8; 32] = iroha_crypto::Hash::new(&payload).into();
    assert_eq!(hash, expected);
}

#[cfg(not(feature = "zk-halo2-ipa"))]
#[test]
fn compute_envelope_hash_accepts_bytes_without_feature_gate() {
    let payload = b"opaque bytes";
    let hash = CoreHost::compute_envelope_hash(payload).expect("hash payload");
    let expected: [u8; 32] = iroha_crypto::Hash::new(payload).into();
    assert_eq!(hash, expected);
}

#[test]
fn norito_blob_roundtrips_with_header_decoder() {
    let proof = ProofBlob {
        payload: vec![1, 2, 3],
        expiry_slot: Some(42),
    };
    let bytes = norito_blob(&proof);
    let decoded: ProofBlob = norito::decode_from_bytes(&bytes).expect("decode via header framing");
    assert_eq!(decoded, proof);
}

#[test]
fn get_authority_allocates_in_input_bump() {
    crate::test_alias::ensure();
    let authority: AccountId = fixture_account("alice");
    let mut host = CoreHost::new(authority.clone());
    let mut vm = metadata_only_vm(1_000_000);

    host.syscall(ivm::syscalls::SYSCALL_GET_AUTHORITY, &mut vm)
        .expect("authority syscall");
    let authority_ptr = vm.register(10);

    let marker: Name = "marker".parse().unwrap();
    let _marker_ptr = store_tlv(&mut vm, PointerType::Name, &norito_blob(&marker));

    let decoded: AccountId = CoreHost::decode_tlv_typed(&vm, authority_ptr, PointerType::AccountId)
        .expect("authority TLV should remain intact");
    assert_eq!(decoded, authority);
}

#[test]
fn get_authority_spills_to_owned_heap_after_input_exhaustion() {
    crate::test_alias::ensure();
    let authority: AccountId = fixture_account("alice");
    let mut host = CoreHost::new(authority.clone());
    let mut vm = metadata_only_vm(1_000_000);
    vm.alloc_input_tlv(&vec![0; ivm::Memory::INPUT_SIZE as usize])
        .expect("fill INPUT exactly");

    host.syscall(ivm::syscalls::SYSCALL_GET_AUTHORITY, &mut vm)
        .expect("authority syscall must spill");

    let authority_pointer = vm.register(10);
    assert!((ivm::Memory::HEAP_START..ivm::Memory::INPUT_START).contains(&authority_pointer));
    let decoded: AccountId =
        CoreHost::decode_tlv_typed(&vm, authority_pointer, PointerType::AccountId)
            .expect("decode HEAP-backed authority");
    assert_eq!(decoded, authority);
}

#[test]
fn current_time_syscall_uses_block_time() {
    crate::test_alias::ensure();
    let authority: AccountId = fixture_account("alice");
    let mut host = CoreHost::new(authority);
    host.set_block_time_ms(1_717_171_717_000);
    let mut vm = metadata_only_vm(1_000_000);

    assert_eq!(
        host.syscall(ivm::syscalls::SYSCALL_CURRENT_TIME_MS, &mut vm),
        Ok(CoreHost::sysvar_gas(0))
    );
    assert_eq!(vm.register(10), 1_717_171_717_000);
}

#[test]
fn resolve_account_alias_syscall_reads_current_alias_binding() {
    assert_alias_syscall_tracks_current_binding(AliasSyscallCurrentBindingCase {
        scope: AliasPayoutScope::Domainless,
        literal: "merchant@paynet",
        initial_call_hash: 0xA1,
        rebind_call_hash: Some(0xA2),
        assert_positive_gas: true,
    });
}

#[test]
fn resolve_account_alias_syscall_rejects_invalid_alias_literal_without_trimming() {
    let fixture = alias_payout_fixture(AliasPayoutScope::Domainless, false, false, false);
    commit_alias_payout_setup(
        &fixture,
        AliasPayoutSetup {
            call_hash: Some(0xA3),
            ..AliasPayoutSetup::default()
        },
    );
    assert!(matches!(
        resolve_alias_with_fixture(&fixture, " merchant@paynet "),
        Err(ivm::VMError::DecodeError)
    ));
}

#[test]
fn resolve_account_alias_syscall_requires_authoritative_alias_binding() {
    let fixture = alias_payout_fixture(AliasPayoutScope::Domainless, true, false, false);
    let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
    let mut block = fixture.state.block(header);
    let mut tx = block.transaction();
    seed_test_call_hash(&mut tx, 0xA4);
    tx.nexus.dataspace_catalog = fixture.state.nexus.read().dataspace_catalog.clone();
    tx.world.dataspace_catalog = fixture.state.nexus.read().dataspace_catalog.clone();
    let alias = alias_payout_alias(&fixture);
    add_alias_resolve_permission(
        &mut tx,
        &fixture.authority,
        AccountAliasPermissionScope::Dataspace(fixture.paynet),
    );
    tx.world_mut_for_testing()
        .account_mut(&fixture.merchant)
        .expect("merchant account exists")
        .set_label(Some(alias));
    tx.apply();
    block.commit().expect("commit label-only alias state");

    assert!(matches!(
        resolve_alias_with_fixture(&fixture, "merchant@paynet"),
        Err(ivm::VMError::DecodeError)
    ));
}

#[test]
fn resolve_account_alias_syscall_requires_dataspace_permission() {
    let fixture = alias_payout_fixture(AliasPayoutScope::Domainless, true, false, false);
    commit_alias_payout_setup(
        &fixture,
        AliasPayoutSetup {
            call_hash: Some(0xB1),
            binding_owner: Some(AliasFixtureAccount::Merchant),
            manage_dataspace: true,
            ..AliasPayoutSetup::default()
        },
    );
    assert!(matches!(
        resolve_alias_with_fixture(&fixture, "merchant@paynet"),
        Err(ivm::VMError::PermissionDenied)
    ));
}

#[test]
fn resolve_account_alias_syscall_reads_current_domain_qualified_binding() {
    assert_alias_syscall_tracks_current_binding(AliasSyscallCurrentBindingCase {
        scope: AliasPayoutScope::DomainQualified,
        literal: "merchant@bank.paynet",
        initial_call_hash: 0xF1,
        rebind_call_hash: None,
        assert_positive_gas: false,
    });
}

#[test]
fn resolve_account_alias_syscall_requires_domain_permission_for_domain_qualified_alias() {
    let fixture = alias_payout_fixture(AliasPayoutScope::DomainQualified, true, false, true);
    commit_alias_payout_setup(
        &fixture,
        AliasPayoutSetup {
            call_hash: Some(0xF2),
            lease_owner: Some(AliasFixtureAccount::Merchant),
            binding_owner: Some(AliasFixtureAccount::Merchant),
            resolve: AliasResolvePermissions::Dataspace,
            manage_dataspace: true,
            manage_domain: true,
            pregrant_domain_management: true,
            ..AliasPayoutSetup::default()
        },
    );
    assert!(matches!(
        resolve_alias_with_fixture(&fixture, "merchant@bank.paynet"),
        Err(ivm::VMError::PermissionDenied)
    ));
}

#[test]
fn resolve_account_alias_syscall_accepts_domain_permission_without_dataspace_permission() {
    let fixture = alias_payout_fixture(AliasPayoutScope::DomainQualified, true, false, true);
    commit_alias_payout_setup(
        &fixture,
        AliasPayoutSetup {
            call_hash: Some(0xF3),
            lease_owner: Some(AliasFixtureAccount::Merchant),
            binding_owner: Some(AliasFixtureAccount::Merchant),
            resolve: AliasResolvePermissions::Domain,
            manage_dataspace: true,
            manage_domain: true,
            pregrant_domain_management: true,
            ..AliasPayoutSetup::default()
        },
    );
    let (_, resolved) = resolve_alias_with_fixture(&fixture, "merchant@bank.paynet")
        .expect("exact domain permission should resolve without dataspace permission");
    assert_eq!(resolved, fixture.merchant);
}
