#[test]
fn matching_rejects_late_channel_marker_before_any_multi_fill_mutation() {
    let settlement = keypair(0xAD);
    let buyer = keypair(0xAE);
    let provider = keypair(0xAF);
    let treasury = keypair(0xB0);
    let settlement_id = account(&settlement);
    let buyer_id = account(&buyer);
    let provider_id = account(&provider);
    let state = state_with_settlement_accounts(&settlement, &buyer, &provider, &treasury, 100_000);
    let mut block = state.block(block_header());
    let mut stx = block.transaction();
    seed_test_call_hash(&mut stx, 0xB1);
    let fixture = seed_two_fill_match(
        &mut stx,
        &settlement_id,
        &buyer_id,
        &provider_id,
        &buyer,
        &provider,
    );

    let second_child = orderbook_settlement_escrow_id(fixture.channel_ids[1]);
    crate::smartcontracts::isi::escrow::mark_orderbook_channel_lock(&mut stx, &second_child)
        .expect("seed a late conflicting channel marker");
    let before = snapshot_two_fill_match(&stx, &fixture);

    let error = MatchSorafsOrderbook::new(fixture.policy_digest, 4, 2)
        .execute(&settlement_id, &mut stx)
        .expect_err("late second marker must reject the entire two-fill batch");
    assert!(
        error
            .to_string()
            .contains("derived orderbook settlement channel custody marker already exists"),
        "unexpected duplicate-marker error: {error}"
    );
    assert_two_fill_match_unchanged(&stx, &fixture, &before, [false, true]);
}

#[test]
fn maintenance_expires_signed_orders_with_bounded_revision_cas() {
    let operator = keypair(0x38);
    let buyer = keypair(0x39);
    let attacker = keypair(0x3A);
    let operator_id = account(&operator);
    let buyer_id = account(&buyer);
    let attacker_id = account(&attacker);
    let state = state_with_accounts(&[&operator, &buyer, &attacker]);
    let mut block = state.block(block_header());
    let mut stx = block.transaction();
    let policy_digest = activate_policy(&mut stx, &operator_id);

    let mut expired = order(&buyer, 1);
    expired.expiry_unix = NOW;
    let expired = sign_order(expired, &buyer);
    let initial_xor_locked = bid_order_escrow_requirement_v1(
        &expired,
        policy().max_maker_fee_bps,
        policy().max_taker_fee_bps,
    )
    .expect("derive expired bid custody");
    let binding = OrderbookBidEscrowBindingV1 {
        escrow_id: orderbook_order_escrow_id(expired.order_id),
        asset_definition: settlement_asset_definition(),
        initial_xor_locked: initial_xor_locked.clone(),
    };
    crate::smartcontracts::isi::escrow::open_orderbook_order_asset_lock(
        &mut stx,
        binding.escrow_id,
        &buyer_id,
        binding.asset_definition.clone(),
        initial_xor_locked.into_quantity(),
        NOW * 1_000,
    )
    .expect("seed expired bid custody");
    let record = OrderbookOrderRecord {
        order_id: expired.order_id,
        owner: buyer_id,
        canonical_order: encode(&expired),
        admitted_policy_digest: policy_digest,
        admitted_at_unix: NOW - 1,
        admission_sequence: 1,
        remaining_gib: expired.quantity_gib,
        bid_escrow: Some(binding),
        provider_id: None,
        status: OrderbookOrderStatusV1::Open,
        updated_at_unix: NOW - 1,
        canonical_cancel: None,
        cancelled_at_unix: None,
        cancelled_policy_digest: None,
    };
    stx.world
        .smart_contract_state
        .insert(order_key(expired.order_id), encode(&record));
    let mut status = read_status(stx.world())
        .expect("read status")
        .expect("status");
    status.open_orders = 1;
    status.book_revision = 1;
    status.next_admission_sequence = 2;
    stx.world
        .smart_contract_state
        .insert(status_key().clone(), encode(&status));

    assert!(
        MaintainSorafsOrderbook::new(policy_digest, 1, 1)
            .execute(&attacker_id, &mut stx)
            .is_err(),
        "an account outside the governed matcher role must not maintain the book"
    );
    assert_eq!(
        read_order(stx.world(), expired.order_id)
            .expect("read order after unauthorized maintenance")
            .expect("order"),
        record
    );
    assert_eq!(
        read_status(stx.world())
            .expect("read status after unauthorized maintenance")
            .expect("status"),
        status
    );
    assert!(
        MaintainSorafsOrderbook::new(policy_digest, 1, 0)
            .execute(&operator_id, &mut stx)
            .is_err(),
        "zero maintenance budget must be rejected"
    );
    MaintainSorafsOrderbook::new(policy_digest, 1, 1)
        .execute(&operator_id, &mut stx)
        .expect("expire order");
    let stored = read_order(stx.world(), expired.order_id)
        .expect("read expired order")
        .expect("expired order");
    assert_eq!(stored.status, OrderbookOrderStatusV1::Expired);
    let status = read_status(stx.world())
        .expect("read status")
        .expect("status");
    assert_eq!(status.open_orders, 0);
    assert_eq!(status.expired_orders, 1);
    assert_eq!(status.book_revision, 2);
    assert!(
        MaintainSorafsOrderbook::new(policy_digest, 1, 1)
            .execute(&operator_id, &mut stx)
            .is_err(),
        "a stale maintenance revision must be rejected"
    );
}

#[test]
fn receipt_recording_is_bounded_non_overlapping_and_replay_safe() {
    let settlement = keypair(0x41);
    let buyer = keypair(0x42);
    let provider = keypair(0x43);
    let treasury = keypair(0x44);
    let authority = account(&settlement);
    let buyer_id = account(&buyer);
    let provider_id = account(&provider);
    let treasury_id = account(&treasury);
    let mut state =
        state_with_settlement_accounts(&settlement, &buyer, &provider, &treasury, 1_000);
    let mut block = state.block(block_header());
    let mut stx = block.transaction();
    seed_test_call_hash(&mut stx, 0xA1);
    let policy_digest = activate_policy(&mut stx, &authority);
    let first = receipt(&provider, 1, 9, 8, 0, 10);
    open_settlement_lock(&mut stx, &buyer_id, &provider_id, &authority, &first, 1_000);
    RecordSorafsOrderbookSettlementReceipt::new(encode(&first), policy_digest)
        .execute(&authority, &mut stx)
        .expect("first receipt");
    assert!(
        read_receipt(stx.world(), first.receipt_id)
            .expect("read receipt")
            .is_some()
    );
    assert_eq!(
        asset_balance(&stx, &provider_id),
        first.provider_credit.clone().into_quantity()
    );
    assert_eq!(
        asset_balance(&stx, &treasury_id),
        first.fee_amount.clone().into_quantity()
    );

    assert!(
        RecordSorafsOrderbookSettlementReceipt::new(encode(&first), policy_digest)
            .execute(&authority, &mut stx)
            .is_err()
    );
    let overlap = receipt(&provider, 2, 9, 8, 5, 15);
    assert!(
        RecordSorafsOrderbookSettlementReceipt::new(encode(&overlap), policy_digest)
            .execute(&authority, &mut stx)
            .is_err()
    );
    let wrong_trade = receipt(&provider, 3, 9, 7, 10, 20);
    assert!(
        RecordSorafsOrderbookSettlementReceipt::new(encode(&wrong_trade), policy_digest)
            .execute(&authority, &mut stx)
            .is_err()
    );
    assert_eq!(
        asset_balance(&stx, &provider_id),
        first.provider_credit.clone().into_quantity()
    );
    assert_eq!(
        asset_balance(&stx, &treasury_id),
        first.fee_amount.clone().into_quantity()
    );
    let second = receipt(&provider, 4, 9, 8, 10, 20);
    RecordSorafsOrderbookSettlementReceipt::new(encode(&second), policy_digest)
        .execute(&authority, &mut stx)
        .expect("second receipt");
    assert_eq!(
        asset_balance(&stx, &provider_id),
        first
            .provider_credit
            .clone()
            .into_quantity()
            .checked_add(&second.provider_credit.clone().into_quantity())
            .expect("fixture provider credits fit")
    );
    assert_eq!(
        asset_balance(&stx, &treasury_id),
        first
            .fee_amount
            .clone()
            .into_quantity()
            .checked_add(&second.fee_amount.clone().into_quantity())
            .expect("fixture fees fit")
    );
    let third = receipt(&provider, 5, 9, 8, 20, 30);
    assert!(
        RecordSorafsOrderbookSettlementReceipt::new(encode(&third), policy_digest)
            .execute(&authority, &mut stx)
            .is_err()
    );

    let index = read_receipt_index(stx.world(), first.channel_id)
        .expect("read index")
        .expect("index");
    assert_eq!(index.ranges.len(), 2);
    assert_eq!(index.ranges[0].receipt_id, first.receipt_id);
    assert_eq!(index.ranges[1].receipt_id, second.receipt_id);
    assert!(
        read_receipt(stx.world(), third.receipt_id)
            .expect("read receipt")
            .is_none()
    );
    let escrow = stx
        .world
        .asset_escrows
        .get(&orderbook_settlement_escrow_id(first.channel_id))
        .expect("settlement lock");
    let expected_remaining = micro_quantity(1_000)
        .checked_sub(&first.xor_debited.clone().into_quantity())
        .and_then(|remaining| remaining.checked_sub(&second.xor_debited.clone().into_quantity()))
        .expect("fixture channel debits fit");
    assert_eq!(escrow.remaining_amount, expected_remaining);
    assert_eq!(asset_balance(&stx, &escrow.custody), expected_remaining);

    let queried = FindSorafsOrderbookReceiptById::new(first.receipt_id)
        .execute(&stx)
        .expect("query receipt by id");
    assert_eq!(queried.receipt_id, first.receipt_id);
    stx.apply();
    block.commit().expect("commit receipt query fixture");
    state.push_block_hash_for_testing(iroha_crypto::HashOf::new(&block_header()));
    let view = state.view();
    let first_page = FindSorafsOrderbookReceipts::new(None, Some(first.channel_id), None, 1)
        .execute(&view)
        .expect("query first receipt page");
    assert_eq!(first_page.receipts.len(), 1);
    assert!(first_page.has_more);
    let finalized_cursor = first_page.finalized_cursor;
    let second_page = FindSorafsOrderbookReceipts::new(
        Some(finalized_cursor),
        Some(first.channel_id),
        first_page.next_after_receipt_id,
        1,
    )
    .execute(&view)
    .expect("query second receipt page");
    assert_eq!(second_page.finalized_cursor, finalized_cursor);
    assert_eq!(second_page.receipts.len(), 1);
    assert!(!second_page.has_more);
    let trades = FindSorafsOrderbookTrades::new(Some(finalized_cursor), None, 10)
        .execute(&view)
        .expect("query committed trade page");
    assert_eq!(trades.trades.len(), 1);
    assert_eq!(trades.trades[0].trade_id, first.trade_id);
    let channels = FindSorafsOrderbookChannels::new(Some(finalized_cursor), None, None, 10)
        .execute(&view)
        .expect("query committed channel page");
    assert_eq!(channels.channels.len(), 1);
    assert_eq!(channels.channels[0].channel_id, first.channel_id);
    let status = FindSorafsOrderbookStatus
        .execute(&view)
        .expect("query receipt counters");
    assert_eq!(status.settlement_receipts, 2);
    assert_eq!(status.settlement_channels, 1);
}

#[test]
fn trade_and_channel_queries_are_bounded_filtered_and_cursor_stable() {
    let settlement = keypair(0x4A);
    let buyer = keypair(0x4B);
    let provider = keypair(0x4C);
    let treasury = keypair(0x4D);
    let authority = account(&settlement);
    let buyer_id = account(&buyer);
    let provider_id = account(&provider);
    let mut state = state_with_settlement_accounts(&settlement, &buyer, &provider, &treasury, 0);
    let first = receipt(&provider, 1, 1, 8, 0, 10);
    let second = receipt(&provider, 2, 2, 9, 0, 10);
    transact(&mut state, 1, NOW, |transaction| {
        activate_policy(transaction, &authority);
        seed_settlement_channel(
            transaction,
            &buyer_id,
            &provider_id,
            &authority,
            &first,
            100,
        );
        seed_settlement_channel(
            transaction,
            &buyer_id,
            &provider_id,
            &authority,
            &second,
            100,
        );
        let mut status = read_status(transaction.world())
            .expect("read fixture status")
            .expect("configured status");
        status.trades = 2;
        status.settlement_channels = 2;
        status.open_settlement_channels = 2;
        transaction
            .world
            .smart_contract_state
            .insert(status_key().clone(), encode(&status));
        Ok(())
    })
    .expect("commit trade/channel query fixture");

    let view = state.view();
    let first_trades = FindSorafsOrderbookTrades::new(None, None, 1)
        .execute(&view)
        .expect("query first trade page");
    assert_eq!(first_trades.trades.len(), 1);
    assert!(first_trades.has_more);
    let anchor = first_trades.finalized_cursor;
    let second_trades =
        FindSorafsOrderbookTrades::new(Some(anchor), first_trades.next_after_trade_id, 1)
            .execute(&view)
            .expect("query second trade page");
    assert_eq!(second_trades.trades.len(), 1);
    assert!(!second_trades.has_more);
    let mut trade_ids = first_trades
        .trades
        .iter()
        .chain(&second_trades.trades)
        .map(|trade| trade.trade_id)
        .collect::<Vec<_>>();
    trade_ids.sort_unstable();
    assert_eq!(trade_ids, vec![first.trade_id, second.trade_id]);

    let first_channels = FindSorafsOrderbookChannels::new(
        Some(anchor),
        Some(OrderbookSettlementChannelStatusV1::Open),
        None,
        1,
    )
    .execute(&view)
    .expect("query first open-channel page");
    assert_eq!(first_channels.channels.len(), 1);
    assert!(first_channels.has_more);
    let second_channels = FindSorafsOrderbookChannels::new(
        Some(anchor),
        Some(OrderbookSettlementChannelStatusV1::Open),
        first_channels.next_after_channel_id,
        1,
    )
    .execute(&view)
    .expect("query second open-channel page");
    assert_eq!(second_channels.channels.len(), 1);
    assert!(!second_channels.has_more);
    assert!(
        FindSorafsOrderbookChannels::new(
            Some(anchor),
            Some(OrderbookSettlementChannelStatusV1::Closed),
            None,
            10,
        )
        .execute(&view)
        .expect("query closed-channel filter")
        .channels
        .is_empty()
    );
}

#[test]
fn receipt_rejects_policy_signer_time_and_canonical_abuse_but_accepts_untrusted_relayer() {
    let settlement = keypair(0x45);
    let attacker = keypair(0x46);
    let buyer = keypair(0x47);
    let provider = keypair(0x48);
    let treasury = keypair(0x49);
    let relayer = keypair(0x4A);
    let authority = account(&settlement);
    let buyer_id = account(&buyer);
    let provider_id = account(&provider);
    let treasury_id = account(&treasury);
    let relayer_id = account(&relayer);
    let mut state =
        state_with_settlement_accounts(&settlement, &buyer, &provider, &treasury, 1_000);
    let attacker_id = account(&attacker);
    let (attacker_key, attacker_value) = Account::new(attacker_id.clone())
        .build(&attacker_id)
        .into_key_value();
    state.world.accounts.insert(attacker_key, attacker_value);
    let (relayer_key, relayer_value) = Account::new(relayer_id.clone())
        .build(&relayer_id)
        .into_key_value();
    state.world.accounts.insert(relayer_key, relayer_value);
    let mut block = state.block(block_header());
    let mut stx = block.transaction();
    seed_test_call_hash(&mut stx, 0xA2);
    let policy_digest = activate_policy(&mut stx, &authority);
    let base = receipt(&provider, 1, 6, 7, 0, 10);
    open_settlement_lock(&mut stx, &buyer_id, &provider_id, &authority, &base, 1_000);

    let mut noncanonical = encode(&base);
    noncanonical.push(0);
    assert!(
        RecordSorafsOrderbookSettlementReceipt::new(noncanonical, policy_digest)
            .execute(&authority, &mut stx)
            .is_err()
    );
    assert!(
        RecordSorafsOrderbookSettlementReceipt::new(encode(&base), [0x99; 32])
            .execute(&authority, &mut stx)
            .is_err()
    );
    let wrong_signer = sign_receipt(base.clone(), &attacker);
    assert!(
        RecordSorafsOrderbookSettlementReceipt::new(encode(&wrong_signer), policy_digest)
            .execute(&authority, &mut stx)
            .is_err()
    );

    let mut stale = base.clone();
    stale.issued_at_unix = NOW - policy().max_receipt_age_secs - 1;
    let stale = sign_receipt(stale, &provider);
    assert!(
        RecordSorafsOrderbookSettlementReceipt::new(encode(&stale), policy_digest)
            .execute(&authority, &mut stx)
            .is_err()
    );
    let mut future = base.clone();
    future.issued_at_unix = NOW + policy().max_clock_skew_secs + 1;
    let future = sign_receipt(future, &provider);
    assert!(
        RecordSorafsOrderbookSettlementReceipt::new(encode(&future), policy_digest)
            .execute(&authority, &mut stx)
            .is_err()
    );

    assert_receipt_absent(&stx, &base);
    assert_eq!(asset_balance(&stx, &provider_id), Quantity::zero());
    assert_eq!(asset_balance(&stx, &treasury_id), Quantity::zero());
    let escrow = stx
        .world
        .asset_escrows
        .get(&orderbook_settlement_escrow_id(base.channel_id))
        .expect("settlement lock");
    assert_eq!(escrow.remaining_amount, micro_quantity(1_000));
    assert_eq!(asset_balance(&stx, &escrow.custody), micro_quantity(1_000));
    assert_no_receipt_status_mutation(&stx);

    let active_policy = read_policy(stx.world())
        .expect("read active policy")
        .expect("active policy");
    let mut rotated = active_policy.policy;
    rotated.revision += 1;
    rotated.predecessor_policy_digest = Some(active_policy.policy_digest);
    rotated.settlement_authority = attacker_id;
    let rotated_digest = rotated.digest().expect("rotated policy digest");
    SetSorafsOrderbookPolicy::new(rotated)
        .execute(&authority, &mut stx)
        .expect("rotate authority while the immutable channel remains open");

    RecordSorafsOrderbookSettlementReceipt::new(encode(&base), rotated_digest)
        .execute(&relayer_id, &mut stx)
        .expect("an unrelated outer relayer may submit the provider-signed receipt");
    let recorded = read_receipt(stx.world(), base.receipt_id)
        .expect("read relayed receipt")
        .expect("relayed receipt committed");
    assert_eq!(
        recorded.recorded_by, relayer_id,
        "audit attribution preserves the actually committed outer relayer"
    );
    assert_eq!(
        asset_balance(&stx, &provider_id),
        base.provider_credit.clone().into_quantity()
    );
    assert_eq!(
        asset_balance(&stx, &treasury_id),
        base.fee_amount.clone().into_quantity()
    );
}

#[test]
fn receipt_rejects_misauthorized_expired_unregistered_and_untraced_locks_atomically() {
    let settlement = keypair(0x53);
    let buyer = keypair(0x54);
    let provider = keypair(0x55);
    let treasury = keypair(0x56);
    let authority = account(&settlement);
    let buyer_id = account(&buyer);
    let provider_id = account(&provider);
    let treasury_id = account(&treasury);
    let state = state_with_settlement_accounts(&settlement, &buyer, &provider, &treasury, 1_000);
    let mut block = state.block(block_header());
    let mut stx = block.transaction();
    seed_test_call_hash(&mut stx, 0xA6);
    let policy_digest = activate_policy(&mut stx, &authority);
    let candidate = receipt(&provider, 1, 16, 17, 0, 10);
    open_settlement_lock(
        &mut stx,
        &buyer_id,
        &provider_id,
        &authority,
        &candidate,
        1_000,
    );
    let escrow_id = orderbook_settlement_escrow_id(candidate.channel_id);
    let custody = stx
        .world
        .asset_escrows
        .get(&escrow_id)
        .expect("settlement lock")
        .custody
        .clone();

    let configured_asset = stx.gov.sorafs_pin_fee_asset_id.clone();
    stx.gov.sorafs_pin_fee_asset_id = AssetDefinitionId::new(
        configured_asset.domain().clone(),
        "not_xor".parse().expect("wrong asset name"),
    );
    assert!(
        RecordSorafsOrderbookSettlementReceipt::new(encode(&candidate), policy_digest)
            .execute(&authority, &mut stx)
            .is_err()
    );
    stx.gov.sorafs_pin_fee_asset_id = configured_asset;

    stx.world
        .asset_escrows
        .get_mut(&escrow_id)
        .expect("settlement lock")
        .remaining_amount = micro_quantity(999);
    assert!(
        RecordSorafsOrderbookSettlementReceipt::new(encode(&candidate), policy_digest)
            .execute(&authority, &mut stx)
            .is_err()
    );

    stx.world
        .asset_escrows
        .get_mut(&escrow_id)
        .expect("settlement lock")
        .remaining_amount = micro_quantity(1_000);
    stx.world
        .asset_escrows
        .get_mut(&escrow_id)
        .expect("settlement lock")
        .release_authority = Some(buyer_id.clone());
    assert!(
        RecordSorafsOrderbookSettlementReceipt::new(encode(&candidate), policy_digest)
            .execute(&authority, &mut stx)
            .is_err()
    );

    {
        let escrow = stx
            .world
            .asset_escrows
            .get_mut(&escrow_id)
            .expect("settlement lock");
        escrow.release_authority = Some(authority.clone());
        escrow.expires_at_ms = Some(NOW * 1_000);
    }
    assert!(
        RecordSorafsOrderbookSettlementReceipt::new(encode(&candidate), policy_digest)
            .execute(&authority, &mut stx)
            .is_err()
    );

    stx.world
        .asset_escrows
        .get_mut(&escrow_id)
        .expect("settlement lock")
        .expires_at_ms = None;
    assert!(
        RecordSorafsOrderbookSettlementReceipt::new(encode(&candidate), policy_digest)
            .execute(&authority, &mut stx)
            .is_err(),
        "a settlement lock without the channel expiry must fail closed"
    );
    stx.world
        .asset_escrows
        .get_mut(&escrow_id)
        .expect("settlement lock")
        .expires_at_ms = Some((NOW + 100) * 1_000);

    stx.world
        .provider_owners
        .remove(ProviderId::new([0x71; 32]));
    stx.world
        .provider_owners
        .insert(ProviderId::new([0x72; 32]), provider_id.clone());
    assert!(
        RecordSorafsOrderbookSettlementReceipt::new(encode(&candidate), policy_digest)
            .execute(&authority, &mut stx)
            .is_err(),
        "an unrelated provider id for the same signer must not revive a revoked channel binding"
    );
    stx.world
        .provider_owners
        .remove(ProviderId::new([0x72; 32]));
    stx.world
        .provider_owners
        .insert(ProviderId::new([0x71; 32]), buyer_id.clone());
    assert!(
        RecordSorafsOrderbookSettlementReceipt::new(encode(&candidate), policy_digest)
            .execute(&authority, &mut stx)
            .is_err(),
        "reassigning the channel provider id must revoke the original provider signer"
    );
    stx.world
        .provider_owners
        .remove(ProviderId::new([0x71; 32]));
    assert!(
        RecordSorafsOrderbookSettlementReceipt::new(encode(&candidate), policy_digest)
            .execute(&authority, &mut stx)
            .is_err()
    );

    stx.world
        .provider_owners
        .insert(ProviderId::new([0x71; 32]), provider_id.clone());
    stx.tx_call_hash = None;
    assert!(
        RecordSorafsOrderbookSettlementReceipt::new(encode(&candidate), policy_digest)
            .execute(&authority, &mut stx)
            .is_err()
    );
    assert_eq!(asset_balance(&stx, &provider_id), Quantity::zero());
    assert_eq!(asset_balance(&stx, &treasury_id), Quantity::zero());
    assert_eq!(asset_balance(&stx, &custody), micro_quantity(1_000));
    assert_eq!(
        stx.world
            .asset_escrows
            .get(&escrow_id)
            .expect("settlement lock")
            .remaining_amount,
        micro_quantity(1_000)
    );
    assert_receipt_absent(&stx, &candidate);
    assert_no_receipt_status_mutation(&stx);

    seed_test_call_hash(&mut stx, 0xA7);
    RecordSorafsOrderbookSettlementReceipt::new(encode(&candidate), policy_digest)
        .execute(&authority, &mut stx)
        .expect("restored valid lock settles");
    assert_eq!(
        asset_balance(&stx, &provider_id),
        candidate.provider_credit.clone().into_quantity()
    );
    assert_eq!(
        asset_balance(&stx, &treasury_id),
        candidate.fee_amount.clone().into_quantity()
    );
}

#[test]
fn receipt_without_funded_lock_fails_closed() {
    let settlement = keypair(0x4A);
    let buyer = keypair(0x4B);
    let provider = keypair(0x4C);
    let treasury = keypair(0x4D);
    let authority = account(&settlement);
    let buyer_id = account(&buyer);
    let provider_id = account(&provider);
    let state = state_with_settlement_accounts(&settlement, &buyer, &provider, &treasury, 1_000);
    let mut block = state.block(block_header());
    let mut stx = block.transaction();
    seed_test_call_hash(&mut stx, 0xA3);
    let policy_digest = activate_policy(&mut stx, &authority);
    let candidate = receipt(&provider, 1, 10, 11, 0, 10);
    seed_settlement_channel(
        &mut stx,
        &buyer_id,
        &provider_id,
        &authority,
        &candidate,
        1_000,
    );

    assert!(
        RecordSorafsOrderbookSettlementReceipt::new(encode(&candidate), policy_digest)
            .execute(&authority, &mut stx)
            .is_err()
    );
    assert_receipt_absent(&stx, &candidate);
    assert_no_receipt_status_mutation(&stx);
}

#[test]
fn receipt_overdraw_rejects_without_asset_or_audit_mutation() {
    let settlement = keypair(0x4B);
    let buyer = keypair(0x4C);
    let provider = keypair(0x4D);
    let treasury = keypair(0x4E);
    let authority = account(&settlement);
    let buyer_id = account(&buyer);
    let provider_id = account(&provider);
    let treasury_id = account(&treasury);
    let state = state_with_settlement_accounts(&settlement, &buyer, &provider, &treasury, 50);
    let mut block = state.block(block_header());
    let mut stx = block.transaction();
    seed_test_call_hash(&mut stx, 0xA4);
    let policy_digest = activate_policy(&mut stx, &authority);
    let candidate = receipt(&provider, 1, 12, 13, 0, 10);
    open_settlement_lock(
        &mut stx,
        &buyer_id,
        &provider_id,
        &authority,
        &candidate,
        50,
    );
    let escrow_id = orderbook_settlement_escrow_id(candidate.channel_id);
    let custody = stx
        .world
        .asset_escrows
        .get(&escrow_id)
        .expect("settlement lock")
        .custody
        .clone();

    assert!(
        RecordSorafsOrderbookSettlementReceipt::new(encode(&candidate), policy_digest)
            .execute(&authority, &mut stx)
            .is_err()
    );
    assert_eq!(asset_balance(&stx, &provider_id), Quantity::zero());
    assert_eq!(asset_balance(&stx, &treasury_id), Quantity::zero());
    assert_eq!(asset_balance(&stx, &custody), micro_quantity(50));
    assert_eq!(
        stx.world
            .asset_escrows
            .get(&escrow_id)
            .expect("settlement lock")
            .remaining_amount,
        micro_quantity(50)
    );
    assert_receipt_absent(&stx, &candidate);
    assert_no_receipt_status_mutation(&stx);
}

#[test]
fn receipt_destination_overflow_rejects_without_partial_fee_or_custody_mutation() {
    let settlement = keypair(0x4F);
    let buyer = keypair(0x50);
    let provider = keypair(0x51);
    let treasury = keypair(0x52);
    let authority = account(&settlement);
    let buyer_id = account(&buyer);
    let provider_id = account(&provider);
    let treasury_id = account(&treasury);
    let state = state_with_settlement_accounts(&settlement, &buyer, &provider, &treasury, 1_000);
    let mut block = state.block(block_header());
    let mut stx = block.transaction();
    seed_test_call_hash(&mut stx, 0xA5);
    let policy_digest = activate_policy(&mut stx, &authority);
    let candidate = receipt(&provider, 1, 14, 15, 0, 10);
    open_settlement_lock(
        &mut stx,
        &buyer_id,
        &provider_id,
        &authority,
        &candidate,
        1_000,
    );
    let escrow_id = orderbook_settlement_escrow_id(candidate.channel_id);
    let custody = stx
        .world
        .asset_escrows
        .get(&escrow_id)
        .expect("settlement lock")
        .custody
        .clone();
    let mut maximum_bytes = vec![0xFF; iroha_primitives::numeric::MAX_MANTISSA_BYTES];
    *maximum_bytes.last_mut().expect("non-empty mantissa") = 0x7F;
    let maximum_mantissa =
        BigInt::from_twos_bytes(&maximum_bytes).expect("maximum signed 512-bit positive mantissa");
    let mut maximum_source = maximum_mantissa.to_string();
    let decimal_index = maximum_source
        .len()
        .checked_sub(6)
        .expect("maximum mantissa has at least six decimal digits");
    maximum_source.insert(decimal_index, '.');
    let maximum: Quantity = maximum_source
        .parse()
        .expect("positive maximum is a valid quantity");
    assert!(
        maximum
            .checked_add(&candidate.provider_credit.clone().into_quantity())
            .is_err()
    );
    let provider_asset = Asset::new(
        AssetId::of(settlement_asset_definition(), provider_id.clone()),
        maximum.clone(),
    );
    let (provider_asset_id, provider_asset_value) = provider_asset.into_key_value();
    stx.world
        .assets
        .insert(provider_asset_id, provider_asset_value);

    assert!(
        RecordSorafsOrderbookSettlementReceipt::new(encode(&candidate), policy_digest)
            .execute(&authority, &mut stx)
            .is_err()
    );
    assert_eq!(asset_balance(&stx, &provider_id), maximum);
    assert_eq!(asset_balance(&stx, &treasury_id), Quantity::zero());
    assert_eq!(asset_balance(&stx, &custody), micro_quantity(1_000));
    assert_eq!(
        stx.world
            .asset_escrows
            .get(&escrow_id)
            .expect("settlement lock")
            .remaining_amount,
        micro_quantity(1_000)
    );
    assert_receipt_absent(&stx, &candidate);
    assert_no_receipt_status_mutation(&stx);
}

#[test]
fn corrupted_authoritative_state_fails_closed_before_new_mutation() {
    let buyer = keypair(0x51);
    let authority = account(&buyer);
    let mut state = state_with_accounts(&[&buyer]);
    let mut block = state.block(block_header());
    let mut stx = block.transaction();
    let policy_digest = activate_policy(&mut stx, &authority);
    let order = order(&buyer, 1);
    stx.world
        .smart_contract_state
        .insert(order_key(order.order_id), vec![0xFF; 16]);

    assert!(
        SubmitSorafsOrderbookOrder::new(encode(&order), policy_digest)
            .execute(&authority, &mut stx)
            .is_err()
    );
    assert!(
        read_nonce(stx.world(), &authority)
            .expect("read nonce")
            .is_none()
    );
    assert_eq!(
        stx.world
            .smart_contract_state
            .get(&order_key(order.order_id))
            .expect("corrupt state remains"),
        &vec![0xFF; 16]
    );
    stx.apply();
    block.commit().expect("commit corrupt order query fixture");
    state.push_block_hash_for_testing(iroha_crypto::HashOf::new(&block_header()));
    assert!(
        FindSorafsOrderbookOrders::new(None, None, None, 10)
            .execute(&state.view())
            .is_err(),
        "typed listings must fail closed on corrupt committed records"
    );
}

#[test]
fn missing_or_corrupt_status_fails_closed_before_order_mutation() {
    let buyer = keypair(0x57);
    let authority = account(&buyer);
    let state = state_with_accounts(&[&buyer]);
    let mut block = state.block(block_header());
    let mut stx = block.transaction();
    let policy_digest = activate_policy(&mut stx, &authority);
    let order = order(&buyer, 1);

    stx.world.smart_contract_state.remove(status_key().clone());
    assert!(
        SubmitSorafsOrderbookOrder::new(encode(&order), policy_digest)
            .execute(&authority, &mut stx)
            .is_err()
    );
    assert!(
        read_order(stx.world(), order.order_id)
            .expect("read order")
            .is_none()
    );
    assert!(
        read_nonce(stx.world(), &authority)
            .expect("read nonce")
            .is_none()
    );

    let corrupt = OrderbookLedgerStatusV1 {
        open_orders: 0,
        partially_filled_orders: 0,
        filled_orders: 0,
        cancelled_orders: 0,
        expired_orders: 0,
        provider_revoked_orders: 0,
        trades: 0,
        settlement_receipts: 0,
        settlement_channels: 1,
        open_settlement_channels: 2,
        book_revision: 0,
        last_match_scan_book_revision: 0,
        next_admission_sequence: 1,
        next_trade_sequence: 1,
        updated_at_unix: NOW,
    };
    stx.world
        .smart_contract_state
        .insert(status_key().clone(), encode(&corrupt));
    assert!(FindSorafsOrderbookStatus.execute(&stx).is_err());
    assert!(
        SubmitSorafsOrderbookOrder::new(encode(&order), policy_digest)
            .execute(&authority, &mut stx)
            .is_err()
    );
    assert!(
        read_order(stx.world(), order.order_id)
            .expect("read order")
            .is_none()
    );
    assert!(
        read_nonce(stx.world(), &authority)
            .expect("read nonce")
            .is_none()
    );

    let saturated = OrderbookLedgerStatusV1 {
        open_orders: u64::MAX,
        partially_filled_orders: 0,
        filled_orders: 0,
        cancelled_orders: 0,
        expired_orders: 0,
        provider_revoked_orders: 0,
        trades: 0,
        settlement_receipts: 0,
        settlement_channels: 0,
        open_settlement_channels: 0,
        book_revision: 0,
        last_match_scan_book_revision: 0,
        next_admission_sequence: 1,
        next_trade_sequence: 1,
        updated_at_unix: NOW,
    };
    stx.world
        .smart_contract_state
        .insert(status_key().clone(), encode(&saturated));
    assert!(
        SubmitSorafsOrderbookOrder::new(encode(&order), policy_digest)
            .execute(&authority, &mut stx)
            .is_err(),
        "saturated counters must reject rather than wrap"
    );
    assert!(
        read_order(stx.world(), order.order_id)
            .expect("read order")
            .is_none()
    );
    assert!(
        read_nonce(stx.world(), &authority)
            .expect("read nonce")
            .is_none()
    );
}
