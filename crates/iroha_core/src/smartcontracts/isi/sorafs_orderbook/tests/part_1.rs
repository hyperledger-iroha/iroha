use iroha_crypto::{Hash, KeyPair, PrivateKey, Signature};
use iroha_data_model::{
    IntoKeyValue, Registrable,
    account::{Account, AccountId},
    asset::{Asset, AssetDefinition, AssetDefinitionId, AssetId},
    block::BlockHeader,
    domain::{Domain, DomainId},
    isi::{
        escrow::{CancelAssetLock, DrawdownAssetLock, ExpireAssetLock},
        sorafs::{
            AdvanceSorafsReserveLifecycle, DecideSorafsReserveAppeal, RegisterSorafsReserveAccount,
            SetSorafsReservePolicy, SubmitSorafsReserveAppeal,
        },
    },
    permission::{Permission, Permissions},
    sorafs::{
        capacity::ProviderId,
        orderbook::{
            ORDERBOOK_ADMISSION_POLICY_VERSION_V1, OrderbookAdmissionPolicyV1,
            OrderbookOrderStatusV1, orderbook_order_escrow_id, orderbook_settlement_escrow_id,
        },
        pin_registry::StorageClass,
        reserve::{
            RESERVE_AUTHORITY_POLICY_VERSION_V1, RESERVE_RENT_BILLING_PERIOD_SECONDS_V1,
            ReserveAuthorityPolicyV1, ReserveDuration, ReserveLifecycleStage, ReservePolicyV1,
            ReserveProviderTermsV1, ReserveTier,
        },
    },
};
use iroha_primitives::{bigint::BigInt, json::Json, numeric::Quantity};
use sorafs_manifest::{
    XorQuantity,
    orderbook::{
        ByteRangeV1, ORDERBOOK_CANCEL_VERSION_V1, ORDERBOOK_ORDER_VERSION_V1,
        ORDERBOOK_TRADE_EVENT_VERSION_V1, OrderCancelReasonV1, OrderCancelV1, OrderRequestV1,
        OrderSideV1, OrderTierV1, OrderbookSignatureV1, SETTLEMENT_RECEIPT_VERSION_V1,
        SettlementReceiptV1, derive_orderbook_order_id_v1, order_cancel_signature_digest_v1,
        order_request_signature_digest_v1, settlement_receipt_signature_digest_v1,
    },
    provider_advert::SignatureAlgorithm,
};

use super::*;
use crate::{
    kura::Kura,
    query::store::LiveQueryStore,
    state::{State, World},
};

const NOW: u64 = 10_000;

fn keypair(seed: u8) -> KeyPair {
    let private = PrivateKey::from_bytes(Algorithm::Ed25519, &[seed; 32])
        .expect("valid deterministic Ed25519 seed");
    KeyPair::from_private_key(private).expect("derive deterministic keypair")
}

fn account(keypair: &KeyPair) -> AccountId {
    AccountId::new(keypair.public_key().clone())
}

fn empty_signature(keypair: &KeyPair) -> OrderbookSignatureV1 {
    let (_, public_key) = keypair
        .public_key()
        .try_to_bytes()
        .expect("valid fixture public key");
    OrderbookSignatureV1 {
        algorithm: SignatureAlgorithm::Ed25519,
        public_key: public_key.to_vec(),
        signature: Vec::new(),
    }
}

fn sign_digest(keypair: &KeyPair, digest: [u8; 32]) -> Vec<u8> {
    Signature::try_new(keypair.private_key(), &digest)
        .expect("sign fixture digest")
        .payload()
        .to_vec()
}

fn xor_micro(value: u128) -> XorQuantity {
    XorQuantity::try_from_micro(value).expect("micro-XOR fixture fits exact XOR quantity")
}

fn sign_order(mut order: OrderRequestV1, keypair: &KeyPair) -> OrderRequestV1 {
    order.signature = empty_signature(keypair);
    let digest = order_request_signature_digest_v1(&order).expect("digest order");
    order.signature.signature = sign_digest(keypair, digest);
    verify_order_request_signature_v1(&order).expect("signed order verifies");
    order
}

fn sign_cancel(mut cancel: OrderCancelV1, keypair: &KeyPair) -> OrderCancelV1 {
    cancel.signature = empty_signature(keypair);
    let digest = order_cancel_signature_digest_v1(&cancel).expect("digest cancellation");
    cancel.signature.signature = sign_digest(keypair, digest);
    verify_order_cancel_signature_v1(&cancel).expect("signed cancellation verifies");
    cancel
}

fn sign_receipt(mut receipt: SettlementReceiptV1, keypair: &KeyPair) -> SettlementReceiptV1 {
    receipt.settlement_signature = empty_signature(keypair);
    let digest = settlement_receipt_signature_digest_v1(&receipt).expect("digest receipt");
    receipt.settlement_signature.signature = sign_digest(keypair, digest);
    verify_settlement_receipt_signature_v1(&receipt).expect("signed receipt verifies");
    receipt
}

fn policy() -> OrderbookAdmissionPolicyV1 {
    OrderbookAdmissionPolicyV1 {
        version: ORDERBOOK_ADMISSION_POLICY_VERSION_V1,
        revision: 1,
        predecessor_policy_digest: None,
        market_id: [0xA5; 32],
        matcher_authority: account(&keypair(0xA1)),
        settlement_authority: account(&keypair(0xA2)),
        paused: false,
        min_order_gib: 2,
        max_order_gib: 1_024,
        price_tick_micro_xor: 10,
        max_maker_fee_bps: 100,
        max_taker_fee_bps: 200,
        max_order_lifetime_secs: 3_600,
        max_receipt_age_secs: 300,
        max_clock_skew_secs: 5,
        max_receipt_bytes: 1_024,
        max_receipts_per_channel: 2,
    }
}

fn order(keypair: &KeyPair, nonce: u64) -> OrderRequestV1 {
    let owner_account = account(keypair).to_string().into_bytes();
    sign_order(
        OrderRequestV1 {
            version: ORDERBOOK_ORDER_VERSION_V1,
            order_id: derive_orderbook_order_id_v1(&owner_account, nonce),
            side: OrderSideV1::Bid,
            tier: OrderTierV1::Hot,
            price_per_gib: xor_micro(100),
            quantity_gib: 10,
            remaining_gib: 10,
            owner_account,
            provider_id: None,
            expiry_unix: NOW + 100,
            nonce,
            maker_fee_bps: 10,
            taker_fee_bps: 20,
            signature: empty_signature(keypair),
        },
        keypair,
    )
}

fn ask_order(
    keypair: &KeyPair,
    nonce: u64,
    price_micro: u128,
    quantity_gib: u64,
) -> OrderRequestV1 {
    let mut ask = order(keypair, nonce);
    ask.side = OrderSideV1::Ask;
    ask.price_per_gib = xor_micro(price_micro);
    ask.quantity_gib = quantity_gib;
    ask.remaining_gib = quantity_gib;
    ask.provider_id = Some([0x72; 32]);
    sign_order(ask, keypair)
}

fn working_order(order: OrderRequestV1, owner: &AccountId, sequence: u64) -> WorkingLedgerOrder {
    WorkingLedgerOrder {
        record: OrderbookOrderRecord {
            order_id: order.order_id,
            owner: owner.clone(),
            canonical_order: encode(&order),
            admitted_policy_digest: [0xA5; 32],
            admitted_at_unix: NOW - 1,
            admission_sequence: sequence,
            remaining_gib: order.remaining_gib,
            bid_escrow: None,
            provider_id: order.provider_id.map(ProviderId::new),
            status: OrderbookOrderStatusV1::Open,
            updated_at_unix: NOW - 1,
            canonical_cancel: None,
            cancelled_at_unix: None,
            cancelled_policy_digest: None,
        },
        order,
    }
}

fn cancel(keypair: &KeyPair, order_id: [u8; 32], nonce: u64) -> OrderCancelV1 {
    sign_cancel(
        OrderCancelV1 {
            version: ORDERBOOK_CANCEL_VERSION_V1,
            order_id,
            owner_account: account(keypair).to_string().into_bytes(),
            reason: OrderCancelReasonV1::OwnerRequested,
            nonce,
            signature: empty_signature(keypair),
        },
        keypair,
    )
}

fn test_trade(trade_id: [u8; 32]) -> TradeEventV1 {
    TradeEventV1 {
        version: ORDERBOOK_TRADE_EVENT_VERSION_V1,
        trade_id,
        maker_order_id: [trade_id[0].wrapping_add(1); 32],
        taker_order_id: [trade_id[0].wrapping_add(2); 32],
        tier: OrderTierV1::Hot,
        price_per_gib: xor_micro(1_000),
        filled_gib: 1,
        maker_fee: XorQuantity::zero(),
        taker_fee: XorQuantity::zero(),
        timestamp_unix: NOW - 2,
    }
}

fn receipt(
    keypair: &KeyPair,
    receipt_id: u8,
    _channel_id: u8,
    trade_id: u8,
    start: u64,
    end: u64,
) -> SettlementReceiptV1 {
    let length = end - start;
    let trade = test_trade([trade_id; 32]);
    let mut remaining_xor = trade_escrow_requirement_v1(&trade).expect("fixture trade escrow");
    let mut remaining_fee = trade_fee_requirement_v1(&trade).expect("fixture trade fee");
    let mut remaining_bytes = BYTES_PER_GIB;
    let mut prefix = start;
    while prefix > 0 {
        let delivered = prefix.min(10);
        let split = deterministic_settlement_split_v1(
            &remaining_xor,
            &remaining_fee,
            delivered,
            remaining_bytes,
        )
        .expect("fixture prefix split");
        remaining_xor = remaining_xor
            .checked_sub(&split.xor_debited)
            .expect("fixture prefix debit");
        remaining_fee = remaining_fee
            .checked_sub(&split.fee_amount)
            .expect("fixture prefix fee");
        remaining_bytes -= delivered;
        prefix -= delivered;
    }
    let split =
        deterministic_settlement_split_v1(&remaining_xor, &remaining_fee, length, remaining_bytes)
            .expect("fixture receipt split");
    sign_receipt(
        SettlementReceiptV1 {
            version: SETTLEMENT_RECEIPT_VERSION_V1,
            receipt_id: [receipt_id; 32],
            channel_id: derive_orderbook_settlement_channel_id_v1(&trade)
                .expect("derive fixture channel"),
            trade_id: trade.trade_id,
            range: ByteRangeV1 { start, end },
            chunk_hash: [0xC1; 32],
            bytes_delivered: length,
            xor_debited: split.xor_debited,
            provider_credit: split.provider_credit,
            fee_amount: split.fee_amount,
            issued_at_unix: NOW - 1,
            settlement_signature: empty_signature(keypair),
        },
        keypair,
    )
}

fn block_header_at(height: u64, now_unix: u64) -> BlockHeader {
    BlockHeader::new(
        height.try_into().expect("nonzero fixture block height"),
        None,
        None,
        None,
        now_unix * 1_000,
        0,
    )
}

fn block_header() -> BlockHeader {
    block_header_at(1, NOW)
}

fn transact(
    state: &mut State,
    height: u64,
    now_unix: u64,
    operation: impl FnOnce(&mut StateTransaction<'_, '_>) -> Result<(), InstructionExecutionError>,
) -> Result<(), InstructionExecutionError> {
    let header = block_header_at(height, now_unix);
    let mut block = state.block(header.clone());
    let mut transaction = block.transaction();
    operation(&mut transaction)?;
    transaction.apply();
    block.commit().expect("commit orderbook test block");
    state.push_block_hash_for_testing(iroha_crypto::HashOf::new(&header));
    Ok(())
}

fn state_with_accounts(keypairs: &[&KeyPair]) -> State {
    let authority = account(keypairs[0]);
    let asset_definition = settlement_asset_definition();
    let domain = Domain::new(asset_definition.domain().clone()).build(&authority);
    let definition = AssetDefinition::numeric(asset_definition.clone())
        .with_name("XOR".to_owned())
        .build(&authority);
    let accounts = keypairs
        .iter()
        .map(|keypair| {
            let id = account(keypair);
            Account::new(id.clone()).build(&id)
        })
        .collect::<Vec<_>>();
    let assets = keypairs
        .iter()
        .map(|keypair| {
            Asset::new(
                AssetId::of(asset_definition.clone(), account(keypair)),
                micro_quantity(1_000_000_000),
            )
        })
        .collect::<Vec<_>>();
    let mut world = World::with_assets([domain], accounts, [definition], assets, []);
    let mut permissions = Permissions::new();
    permissions.insert(Permission::new(
        "CanSetSorafsPricing".to_owned(),
        Json::new(()),
    ));
    world.account_permissions.insert(authority, permissions);
    let mut state = State::new_for_testing(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    );
    state.gov.sorafs_pin_fee_asset_id = asset_definition;
    state
}

fn settlement_asset_definition() -> AssetDefinitionId {
    AssetDefinitionId::new(
        DomainId::try_new("sorafs", "universal").expect("settlement domain"),
        "xor".parse().expect("settlement asset name"),
    )
}

fn micro_quantity(micro: u128) -> Quantity {
    XorQuantity::try_from_micro(micro)
        .expect("micro-XOR fixture is a valid quantity")
        .into_quantity()
}

fn state_with_settlement_accounts(
    settlement: &KeyPair,
    buyer: &KeyPair,
    provider: &KeyPair,
    treasury: &KeyPair,
    buyer_balance_micro: u128,
) -> State {
    let settlement_id = account(settlement);
    let buyer_id = account(buyer);
    let provider_id = account(provider);
    let treasury_id = account(treasury);
    let asset_definition = settlement_asset_definition();
    let domain = Domain::new(asset_definition.domain().clone()).build(&buyer_id);
    let definition = AssetDefinition::numeric(asset_definition.clone())
        .with_name("XOR".to_owned())
        .build(&buyer_id);
    let buyer_asset = Asset::new(
        AssetId::of(asset_definition.clone(), buyer_id.clone()),
        micro_quantity(buyer_balance_micro),
    );
    let mut world = World::with_assets(
        [domain],
        [
            Account::new(settlement_id.clone()).build(&settlement_id),
            Account::new(buyer_id.clone()).build(&buyer_id),
            Account::new(provider_id.clone()).build(&provider_id),
            Account::new(treasury_id.clone()).build(&treasury_id),
        ],
        [definition],
        [buyer_asset],
        [],
    );
    let mut permissions = Permissions::new();
    permissions.insert(Permission::new(
        "CanSetSorafsPricing".to_owned(),
        Json::new(()),
    ));
    world.account_permissions.insert(settlement_id, permissions);
    let mut state = State::new_for_testing(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    );
    state.gov.sorafs_pin_fee_asset_id = asset_definition;
    state.gov.sorafs_pin_fee_treasury_account = treasury_id;
    state
}

fn open_settlement_lock(
    state_transaction: &mut StateTransaction<'_, '_>,
    buyer: &AccountId,
    provider: &AccountId,
    settlement: &AccountId,
    receipt: &SettlementReceiptV1,
    amount_micro: u128,
) {
    let escrow_id = orderbook_settlement_escrow_id(receipt.channel_id);
    let parent_id = orderbook_order_escrow_id(receipt.trade_id);
    let amount = micro_quantity(amount_micro);
    let expires_at_ms = (NOW + 100) * 1_000;
    crate::smartcontracts::isi::escrow::open_orderbook_order_asset_lock(
        state_transaction,
        parent_id,
        buyer,
        settlement_asset_definition(),
        amount.clone(),
        expires_at_ms,
    )
    .expect("open native orderbook parent lock");
    crate::smartcontracts::isi::escrow::partition_orderbook_asset_lock(
        state_transaction,
        &parent_id,
        escrow_id,
        provider.clone(),
        settlement.clone(),
        amount.clone(),
        expires_at_ms,
    )
    .expect("partition funded settlement lock");
    crate::smartcontracts::isi::escrow::close_filled_orderbook_order_asset_lock(
        state_transaction,
        &parent_id,
        settlement,
        buyer,
        &settlement_asset_definition(),
        &amount,
        expires_at_ms,
    )
    .expect("close fully partitioned test parent");
    seed_settlement_channel(
        state_transaction,
        buyer,
        provider,
        settlement,
        receipt,
        amount_micro,
    );
}

fn seed_settlement_channel(
    state_transaction: &mut StateTransaction<'_, '_>,
    buyer: &AccountId,
    provider: &AccountId,
    settlement: &AccountId,
    receipt: &SettlementReceiptV1,
    amount_micro: u128,
) {
    state_transaction
        .world
        .provider_owners
        .insert(ProviderId::new([0x71; 32]), provider.clone());

    let trade = test_trade(receipt.trade_id);
    assert_eq!(
        derive_orderbook_settlement_channel_id_v1(&trade).expect("derive fixture channel"),
        receipt.channel_id
    );
    let trade_record = OrderbookTradeRecord {
        trade_id: trade.trade_id,
        maker_order_id: trade.maker_order_id,
        taker_order_id: trade.taker_order_id,
        trade_sequence: 1,
        canonical_trade: encode(&trade),
        channel_id: receipt.channel_id,
        book_revision: 1,
        recorded_at_unix: trade.timestamp_unix,
    };
    let locked = XorQuantity::try_from_micro(amount_micro).expect("channel lock amount");
    let channel = OrderbookSettlementChannelRecord {
        channel_id: receipt.channel_id,
        trade_id: receipt.trade_id,
        buyer: buyer.clone(),
        provider: provider.clone(),
        provider_id: ProviderId::new([0x71; 32]),
        settlement_authority: settlement.clone(),
        total_bytes: BYTES_PER_GIB,
        remaining_bytes: BYTES_PER_GIB,
        initial_xor_locked: locked.clone(),
        remaining_xor_locked: locked,
        initial_fee_xor_locked: XorQuantity::zero(),
        remaining_fee_xor_locked: XorQuantity::zero(),
        status: OrderbookSettlementChannelStatusV1::Open,
        opened_at_unix: NOW - 2,
        expires_at_unix: NOW + 100,
        updated_at_unix: NOW - 2,
    };
    state_transaction
        .world
        .smart_contract_state
        .insert(trade_key(receipt.trade_id), encode(&trade_record));
    state_transaction
        .world
        .smart_contract_state
        .insert(channel_key(receipt.channel_id), encode(&channel));
    let mut status = read_status(state_transaction.world())
        .expect("read orderbook status")
        .expect("active policy status");
    status.trades = 1;
    status.settlement_channels = 1;
    status.open_settlement_channels = 1;
    status.book_revision = 1;
    status.next_trade_sequence = 2;
    status.updated_at_unix = NOW;
    state_transaction
        .world
        .smart_contract_state
        .insert(status_key().clone(), encode(&status));
}

fn seed_test_call_hash(state_transaction: &mut StateTransaction<'_, '_>, byte: u8) {
    state_transaction.tx_call_hash = Some(Hash::prehashed([byte; Hash::LENGTH]));
}

fn asset_balance(state_transaction: &StateTransaction<'_, '_>, account: &AccountId) -> Quantity {
    state_transaction
        .world
        .assets
        .get(&AssetId::of(settlement_asset_definition(), account.clone()))
        .map(|value| value.as_ref().clone())
        .unwrap_or_else(Quantity::zero)
}

fn assert_no_receipt_status_mutation(state_transaction: &StateTransaction<'_, '_>) {
    let status = read_status(state_transaction.world())
        .expect("read orderbook status")
        .expect("active policy status");
    assert_eq!(status.settlement_receipts, 0);
    assert_eq!(status.settlement_channels, 1);
    assert_eq!(status.open_settlement_channels, 1);
}

fn assert_receipt_absent(
    state_transaction: &StateTransaction<'_, '_>,
    receipt: &SettlementReceiptV1,
) {
    assert!(
        read_receipt(state_transaction.world(), receipt.receipt_id)
            .expect("read receipt")
            .is_none()
    );
    assert!(
        read_receipt_index(state_transaction.world(), receipt.channel_id)
            .expect("read index")
            .is_none()
    );
}

fn assert_order_status(
    state_transaction: &StateTransaction<'_, '_>,
    open_orders: u64,
    cancelled_orders: u64,
) {
    let status = read_status(state_transaction.world())
        .expect("read orderbook status")
        .expect("active policy status");
    assert_eq!(status.open_orders, open_orders);
    assert_eq!(status.cancelled_orders, cancelled_orders);
}

fn activate_policy(
    state_transaction: &mut StateTransaction<'_, '_>,
    authority: &AccountId,
) -> [u8; 32] {
    let mut policy = policy();
    policy.matcher_authority = authority.clone();
    policy.settlement_authority = authority.clone();
    let digest = policy.digest().expect("digest policy");
    SetSorafsOrderbookPolicy::new(policy)
        .execute(authority, state_transaction)
        .expect("activate policy");
    digest
}

fn orderbook_reserve_policy(
    authority: &AccountId,
    custody: AccountId,
    treasury: AccountId,
) -> ReserveAuthorityPolicyV1 {
    ReserveAuthorityPolicyV1 {
        version: RESERVE_AUTHORITY_POLICY_VERSION_V1,
        revision: 1,
        predecessor_policy_digest: None,
        economics: ReservePolicyV1::default(),
        asset_definition: settlement_asset_definition(),
        custody_account: custody,
        treasury_account: treasury,
        operations_authority: authority.clone(),
        decision_authority: authority.clone(),
        grace_period_days: 7,
        default_after_days: 30,
        max_provider_debt: xor_micro(1_000_000_000),
        max_pending_movements_per_provider: 4,
        max_open_appeals_per_provider: 2,
    }
}

fn activate_reserve_account(
    state_transaction: &mut StateTransaction<'_, '_>,
    authority: &AccountId,
    provider_id: ProviderId,
    provider: &AccountId,
) -> [u8; 32] {
    state_transaction
        .world
        .account_permissions
        .get_mut(authority)
        .expect("orderbook governance permissions")
        .insert(Permission::new(
            "CanSetSorafsReservePolicy".to_owned(),
            Json::new(()),
        ));
    let reserve_policy = orderbook_reserve_policy(
        authority,
        authority.clone(),
        state_transaction
            .gov
            .sorafs_pin_fee_treasury_account
            .clone(),
    );
    let policy_digest = reserve_policy.digest().expect("reserve policy digest");
    SetSorafsReservePolicy::new(reserve_policy)
        .execute(authority, state_transaction)
        .expect("activate reserve policy");
    RegisterSorafsReserveAccount::new(
        ReserveProviderTermsV1 {
            provider_id,
            provider_account: provider.clone(),
            tier: ReserveTier::TierA,
            storage_class: StorageClass::Hot,
            duration: ReserveDuration::Monthly,
            capacity_gib: 10,
        },
        policy_digest,
    )
    .execute(authority, state_transaction)
    .expect("register authoritative reserve account");
    policy_digest
}

struct TwoFillMatchFixture {
    policy_digest: [u8; 32],
    order_ids: [[u8; 32]; 4],
    parent_ids: [iroha_data_model::escrow::EscrowId; 2],
    trade_ids: [[u8; 32]; 2],
    channel_ids: [[u8; 32]; 2],
}

struct TwoFillMatchSnapshot {
    status: OrderbookLedgerStatusV1,
    orders: [OrderbookOrderRecord; 4],
    parents: [iroha_data_model::escrow::AssetEscrowRecord; 2],
    custody_balances: [Quantity; 2],
}

fn seed_two_fill_match(
    state_transaction: &mut StateTransaction<'_, '_>,
    settlement_id: &AccountId,
    buyer_id: &AccountId,
    provider_id: &AccountId,
    buyer: &KeyPair,
    provider: &KeyPair,
) -> TwoFillMatchFixture {
    let policy_digest = activate_policy(state_transaction, settlement_id);
    state_transaction
        .world
        .provider_owners
        .insert(ProviderId::new([0x72; 32]), provider_id.clone());
    activate_reserve_account(
        state_transaction,
        settlement_id,
        ProviderId::new([0x72; 32]),
        provider_id,
    );

    let mut bid_one = order(buyer, 1);
    bid_one.quantity_gib = 5;
    bid_one.remaining_gib = 5;
    let bid_one = sign_order(bid_one, buyer);
    let mut bid_two = order(buyer, 2);
    bid_two.quantity_gib = 5;
    bid_two.remaining_gib = 5;
    let bid_two = sign_order(bid_two, buyer);
    let ask_one = ask_order(provider, 1, 90, 5);
    let ask_two = ask_order(provider, 2, 90, 5);

    SubmitSorafsOrderbookOrder::new(encode(&bid_one), policy_digest)
        .execute(buyer_id, state_transaction)
        .expect("admit first bid");
    SubmitSorafsOrderbookOrder::new(encode(&bid_two), policy_digest)
        .execute(buyer_id, state_transaction)
        .expect("admit second bid");
    SubmitSorafsOrderbookOrder::new(encode(&ask_one), policy_digest)
        .execute(provider_id, state_transaction)
        .expect("admit first ask");
    SubmitSorafsOrderbookOrder::new(encode(&ask_two), policy_digest)
        .execute(provider_id, state_transaction)
        .expect("admit second ask");

    let parent_one = orderbook_order_escrow_id(bid_one.order_id);
    let parent_two = orderbook_order_escrow_id(bid_two.order_id);

    let trade_one_id = derive_orderbook_trade_id_v1(1, &bid_one, &ask_one, NOW);
    let trade_one = match_orders_v1(&bid_one, &ask_one, trade_one_id, NOW)
        .expect("derive first deterministic fill")
        .trade;
    let trade_two_id = derive_orderbook_trade_id_v1(2, &bid_two, &ask_two, NOW);
    let trade_two = match_orders_v1(&bid_two, &ask_two, trade_two_id, NOW)
        .expect("derive second deterministic fill")
        .trade;
    let channel_one = derive_orderbook_settlement_channel_id_v1(&trade_one)
        .expect("derive first deterministic channel");
    let channel_two = derive_orderbook_settlement_channel_id_v1(&trade_two)
        .expect("derive second deterministic channel");

    TwoFillMatchFixture {
        policy_digest,
        order_ids: [
            bid_one.order_id,
            bid_two.order_id,
            ask_one.order_id,
            ask_two.order_id,
        ],
        parent_ids: [parent_one, parent_two],
        trade_ids: [trade_one_id, trade_two_id],
        channel_ids: [channel_one, channel_two],
    }
}

fn snapshot_two_fill_match(
    state_transaction: &StateTransaction<'_, '_>,
    fixture: &TwoFillMatchFixture,
) -> TwoFillMatchSnapshot {
    TwoFillMatchSnapshot {
        status: read_status(state_transaction.world())
            .expect("read two-fill status")
            .expect("active two-fill status"),
        orders: core::array::from_fn(|index| {
            read_order(state_transaction.world(), fixture.order_ids[index])
                .expect("read two-fill order")
                .expect("stored two-fill order")
        }),
        parents: core::array::from_fn(|index| {
            state_transaction
                .world
                .asset_escrows
                .get(&fixture.parent_ids[index])
                .expect("stored two-fill parent custody")
                .clone()
        }),
        custody_balances: core::array::from_fn(|index| {
            let custody = &state_transaction
                .world
                .asset_escrows
                .get(&fixture.parent_ids[index])
                .expect("stored two-fill parent custody")
                .custody;
            asset_balance(state_transaction, custody)
        }),
    }
}

fn assert_two_fill_match_unchanged(
    state_transaction: &StateTransaction<'_, '_>,
    fixture: &TwoFillMatchFixture,
    before: &TwoFillMatchSnapshot,
    expected_markers: [bool; 2],
) {
    assert_eq!(
        read_status(state_transaction.world())
            .expect("read unchanged two-fill status")
            .expect("active unchanged two-fill status"),
        before.status
    );
    for (index, order_id) in fixture.order_ids.iter().enumerate() {
        assert_eq!(
            read_order(state_transaction.world(), *order_id)
                .expect("read unchanged two-fill order")
                .expect("stored unchanged two-fill order"),
            before.orders[index]
        );
    }
    for (index, parent_id) in fixture.parent_ids.iter().enumerate() {
        let parent = state_transaction
            .world
            .asset_escrows
            .get(parent_id)
            .expect("unchanged two-fill parent custody");
        assert_eq!(parent, &before.parents[index]);
        assert_eq!(
            asset_balance(state_transaction, &parent.custody),
            before.custody_balances[index]
        );
    }
    for index in 0..2 {
        assert!(
            read_trade(state_transaction.world(), fixture.trade_ids[index])
                .expect("read absent two-fill trade")
                .is_none()
        );
        assert!(
            read_channel(state_transaction.world(), fixture.channel_ids[index])
                .expect("read absent two-fill channel")
                .is_none()
        );
        let child_id = orderbook_settlement_escrow_id(fixture.channel_ids[index]);
        assert!(
            state_transaction
                .world
                .asset_escrows
                .get(&child_id)
                .is_none()
        );
        assert_eq!(
            crate::smartcontracts::isi::escrow::is_orderbook_channel_lock(
                state_transaction.world(),
                &child_id,
            )
            .expect("read two-fill channel marker"),
            expected_markers[index]
        );
    }
}

fn encode<T: norito::core::NoritoSerialize>(value: &T) -> Vec<u8> {
    norito::to_bytes(value).expect("encode canonical fixture")
}

#[test]
fn policy_activation_is_permissioned_and_exactly_chained() {
    let operator = keypair(0x11);
    let authority = account(&operator);
    let state = state_with_accounts(&[&operator]);
    let mut block = state.block(block_header());
    let mut stx = block.transaction();

    let first = policy();
    let first_digest = first.digest().expect("digest first policy");
    SetSorafsOrderbookPolicy::new(first.clone())
        .execute(&authority, &mut stx)
        .expect("first policy activates");
    let stored = read_policy(stx.world())
        .expect("read policy")
        .expect("policy");
    assert_eq!(stored.policy_digest, first_digest);
    assert_eq!(stored.activated_at_unix, NOW);

    for invalid in {
        let mut gap = first.clone();
        gap.revision = 3;
        gap.predecessor_policy_digest = Some(first_digest);
        let mut branch = first.clone();
        branch.revision = 2;
        branch.predecessor_policy_digest = Some([0x44; 32]);
        let mut market_swap = first.clone();
        market_swap.revision = 2;
        market_swap.predecessor_policy_digest = Some(first_digest);
        market_swap.market_id = [0xB5; 32];
        [gap, branch, market_swap]
    } {
        assert!(
            SetSorafsOrderbookPolicy::new(invalid.clone())
                .execute(&authority, &mut stx)
                .is_err()
        );
        assert_eq!(
            read_policy(stx.world())
                .expect("read unchanged policy")
                .expect("policy")
                .policy_digest,
            first_digest
        );
    }

    let mut second = first;
    second.revision = 2;
    second.predecessor_policy_digest = Some(first_digest);
    second.paused = true;
    SetSorafsOrderbookPolicy::new(second.clone())
        .execute(&authority, &mut stx)
        .expect("exact successor activates");
    assert_eq!(
        read_policy(stx.world())
            .expect("read successor")
            .expect("policy")
            .policy_digest,
        second.digest().expect("digest successor")
    );
}

#[test]
fn policy_activation_rejects_missing_permission_without_state_mutation() {
    let operator = keypair(0x12);
    let authority = account(&operator);
    let state = state_with_accounts(&[&operator]);
    let mut block = state.block(block_header());
    let mut stx = block.transaction();
    stx.world
        .account_permissions
        .get_mut(&authority)
        .expect("permissions")
        .retain(|permission| permission.name() != "CanSetSorafsPricing");

    assert!(
        SetSorafsOrderbookPolicy::new(policy())
            .execute(&authority, &mut stx)
            .is_err()
    );
    assert!(read_policy(stx.world()).expect("read policy").is_none());
}

#[test]
fn signed_order_submission_persists_authoritative_record_and_nonce() {
    let buyer = keypair(0x21);
    let authority = account(&buyer);
    let state = state_with_accounts(&[&buyer]);
    let mut block = state.block(block_header());
    let mut stx = block.transaction();
    let policy_digest = activate_policy(&mut stx, &authority);
    let order = order(&buyer, 1);
    let initial_balance = asset_balance(&stx, &authority);
    let required = bid_order_escrow_requirement_v1(
        &order,
        policy().max_maker_fee_bps,
        policy().max_taker_fee_bps,
    )
    .expect("derive full-order bid custody");

    SubmitSorafsOrderbookOrder::new(encode(&order), policy_digest)
        .execute(&authority, &mut stx)
        .expect("submit order");

    let stored = read_order(stx.world(), order.order_id)
        .expect("read order")
        .expect("stored order");
    assert_eq!(stored.owner, authority);
    assert_eq!(stored.status, OrderbookOrderStatusV1::Open);
    assert_eq!(stored.admitted_policy_digest, policy_digest);
    let binding = stored.bid_escrow.expect("bid custody binding");
    assert_eq!(binding.escrow_id, orderbook_order_escrow_id(order.order_id));
    assert_eq!(binding.asset_definition, settlement_asset_definition());
    assert_eq!(binding.initial_xor_locked, required);
    let escrow = stx
        .world
        .asset_escrows
        .get(&binding.escrow_id)
        .expect("funded bid custody");
    assert_eq!(escrow.amount, required.clone().into_quantity());
    assert_eq!(escrow.remaining_amount, required.clone().into_quantity());
    assert_eq!(
        asset_balance(&stx, &escrow.custody),
        required.clone().into_quantity()
    );
    assert_eq!(
        asset_balance(&stx, &authority),
        initial_balance
            .checked_sub(&required.into_quantity())
            .expect("buyer lock subtraction")
    );
    assert!(
        crate::smartcontracts::isi::escrow::is_orderbook_order_lock(
            stx.world(),
            &binding.escrow_id,
        )
        .expect("read bid custody marker")
    );
    assert_eq!(
        read_nonce(stx.world(), &authority)
            .expect("read nonce")
            .expect("stored nonce")
            .highest_nonce,
        1
    );
}

#[test]
fn underfunded_bid_admission_is_atomic() {
    let settlement = keypair(0x1B);
    let buyer = keypair(0x1C);
    let provider = keypair(0x1D);
    let treasury = keypair(0x1E);
    let settlement_id = account(&settlement);
    let buyer_id = account(&buyer);
    let state = state_with_settlement_accounts(&settlement, &buyer, &provider, &treasury, 1_000);
    let mut block = state.block(block_header());
    let mut stx = block.transaction();
    let policy_digest = activate_policy(&mut stx, &settlement_id);
    let bid = order(&buyer, 1);
    let escrow_id = orderbook_order_escrow_id(bid.order_id);
    let initial_balance = asset_balance(&stx, &buyer_id);

    SubmitSorafsOrderbookOrder::new(encode(&bid), policy_digest)
        .execute(&buyer_id, &mut stx)
        .expect_err("full gross plus conservative fees exceed the buyer balance");

    assert_eq!(asset_balance(&stx, &buyer_id), initial_balance);
    assert!(stx.world.asset_escrows.get(&escrow_id).is_none());
    assert!(
        !crate::smartcontracts::isi::escrow::is_orderbook_order_lock(stx.world(), &escrow_id,)
            .expect("read absent bid marker")
    );
    assert!(
        read_order(stx.world(), bid.order_id)
            .expect("read absent bid")
            .is_none()
    );
    assert!(
        read_nonce(stx.world(), &buyer_id)
            .expect("read absent nonce")
            .is_none()
    );
    assert_order_status(&stx, 0, 0);
}

#[test]
fn order_rejects_malformed_noncanonical_and_oversized_payloads_atomically() {
    let buyer = keypair(0x22);
    let authority = account(&buyer);
    let state = state_with_accounts(&[&buyer]);
    let mut block = state.block(block_header());
    let mut stx = block.transaction();
    let policy_digest = activate_policy(&mut stx, &authority);
    let order = order(&buyer, 1);
    let mut noncanonical = encode(&order);
    noncanonical.push(0);

    for payload in [vec![0xFF; 32], noncanonical, vec![0; 64 * 1024 + 1]] {
        assert!(
            SubmitSorafsOrderbookOrder::new(payload, policy_digest)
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
    }
}

#[test]
fn order_policy_failures_do_not_advance_nonce() {
    let buyer = keypair(0x23);
    let authority = account(&buyer);
    let state = state_with_accounts(&[&buyer]);
    let mut block = state.block(block_header());
    let mut stx = block.transaction();
    let policy_digest = activate_policy(&mut stx, &authority);
    let base = order(&buyer, 1);

    let mut candidates = Vec::new();
    let mut candidate = base.clone();
    candidate.remaining_gib = 9;
    candidates.push(candidate);
    let mut candidate = base.clone();
    candidate.quantity_gib = 1;
    candidate.remaining_gib = 1;
    candidates.push(candidate);
    let mut candidate = base.clone();
    candidate.price_per_gib = xor_micro(101);
    candidates.push(candidate);
    let mut candidate = base.clone();
    candidate.price_per_gib = "0.000100001"
        .parse()
        .expect("canonical sub-micro XOR fixture");
    candidates.push(candidate);
    let mut candidate = base.clone();
    candidate.maker_fee_bps = 101;
    candidates.push(candidate);
    let mut candidate = base.clone();
    candidate.expiry_unix = NOW;
    candidates.push(candidate);
    let mut candidate = base.clone();
    candidate.expiry_unix = NOW + policy().max_order_lifetime_secs + 1;
    candidates.push(candidate);

    for candidate in candidates {
        let candidate = sign_order(candidate, &buyer);
        assert!(
            SubmitSorafsOrderbookOrder::new(encode(&candidate), policy_digest)
                .execute(&authority, &mut stx)
                .is_err()
        );
        assert!(
            read_order(stx.world(), base.order_id)
                .expect("read order")
                .is_none()
        );
        assert!(
            read_nonce(stx.world(), &authority)
                .expect("read nonce")
                .is_none()
        );
    }

    assert!(
        SubmitSorafsOrderbookOrder::new(encode(&base), [0x99; 32])
            .execute(&authority, &mut stx)
            .is_err()
    );
    assert!(
        read_nonce(stx.world(), &authority)
            .expect("read nonce")
            .is_none()
    );
    assert_order_status(&stx, 0, 0);
}

#[test]
fn order_rejects_wrong_owner_signer_and_tampering_atomically() {
    let buyer = keypair(0x24);
    let attacker = keypair(0x25);
    let authority = account(&buyer);
    let state = state_with_accounts(&[&buyer, &attacker]);
    let mut block = state.block(block_header());
    let mut stx = block.transaction();
    let policy_digest = activate_policy(&mut stx, &authority);
    let base = order(&buyer, 1);

    let wrong_signer = sign_order(base.clone(), &attacker);
    assert!(
        SubmitSorafsOrderbookOrder::new(encode(&wrong_signer), policy_digest)
            .execute(&authority, &mut stx)
            .is_err()
    );

    let wrong_owner = order(&attacker, 1);
    assert!(
        SubmitSorafsOrderbookOrder::new(encode(&wrong_owner), policy_digest)
            .execute(&authority, &mut stx)
            .is_err()
    );

    let mut tampered = base.clone();
    tampered.quantity_gib += 1;
    tampered.remaining_gib += 1;
    assert!(
        SubmitSorafsOrderbookOrder::new(encode(&tampered), policy_digest)
            .execute(&authority, &mut stx)
            .is_err()
    );
    assert!(
        read_nonce(stx.world(), &authority)
            .expect("read nonce")
            .is_none()
    );
    assert!(
        read_order(stx.world(), base.order_id)
            .expect("read order")
            .is_none()
    );
}

#[test]
fn ask_admission_requires_non_default_reserve_while_bids_remain_unaffected() {
    let settlement = keypair(0x26);
    let buyer = keypair(0x27);
    let provider = keypair(0x28);
    let treasury = keypair(0x29);
    let settlement_id = account(&settlement);
    let buyer_id = account(&buyer);
    let provider_account = account(&provider);
    let provider_id = ProviderId::new([0x72; 32]);
    let mut state =
        state_with_settlement_accounts(&settlement, &buyer, &provider, &treasury, 100_000);
    let mut orderbook_policy_digest = [0; 32];
    let mut reserve_policy_digest = [0; 32];

    transact(&mut state, 1, NOW, |transaction| {
        orderbook_policy_digest = activate_policy(transaction, &settlement_id);
        transaction
            .world
            .provider_owners
            .insert(provider_id, provider_account.clone());
        let ask_without_reserve = ask_order(&provider, 1, 90, 5);
        assert!(
            SubmitSorafsOrderbookOrder::new(encode(&ask_without_reserve), orderbook_policy_digest,)
                .execute(&provider_account, transaction)
                .is_err(),
            "registry ownership alone cannot replace an authoritative reserve account"
        );
        reserve_policy_digest =
            activate_reserve_account(transaction, &settlement_id, provider_id, &provider_account);
        Ok(())
    })
    .expect("configure authoritative orderbook and reserve state");

    let default_at = NOW + RESERVE_RENT_BILLING_PERIOD_SECONDS_V1 + 31 * 86_400;
    transact(&mut state, 2, default_at, |transaction| {
        AdvanceSorafsReserveLifecycle::new(provider_id, 1, 31, reserve_policy_digest)
            .execute(&settlement_id, transaction)?;
        let mut ask = ask_order(&provider, 1, 90, 5);
        ask.expiry_unix = default_at + 100;
        let ask = sign_order(ask, &provider);
        assert!(
            SubmitSorafsOrderbookOrder::new(encode(&ask), orderbook_policy_digest)
                .execute(&provider_account, transaction)
                .is_err(),
            "reserve Default disables new asks"
        );

        let mut bid = order(&buyer, 1);
        bid.expiry_unix = default_at + 100;
        let bid = sign_order(bid, &buyer);
        SubmitSorafsOrderbookOrder::new(encode(&bid), orderbook_policy_digest)
            .execute(&buyer_id, transaction)
            .expect("bid admission is independent of provider reserve state");

        SubmitSorafsReserveAppeal::new(
            [0x81; 32],
            provider_id,
            2,
            ReserveLifecycleStage::Active,
            "restore advert eligibility".to_owned(),
            Some([0x82; 32]),
            reserve_policy_digest,
        )
        .execute(&provider_account, transaction)?;
        DecideSorafsReserveAppeal::new(
            [0x81; 32],
            3,
            reserve_policy_digest,
            true,
            "reserve evidence accepted".to_owned(),
        )
        .execute(&settlement_id, transaction)?;
        assert_eq!(
            super::super::sorafs_reserve::read_provider(transaction.world(), provider_id)?
                .expect("reserve provider")
                .lifecycle_stage,
            ReserveLifecycleStage::Active
        );
        SubmitSorafsOrderbookOrder::new(encode(&ask), orderbook_policy_digest)
            .execute(&provider_account, transaction)
            .expect("accepted lifecycle appeal restores new-ask eligibility");
        Ok(())
    })
    .expect("default, bid, and accepted-appeal admission transitions");
}

#[test]
fn order_replay_and_nonce_rollback_are_rejected() {
    let buyer = keypair(0x27);
    let authority = account(&buyer);
    let state = state_with_accounts(&[&buyer]);
    let mut block = state.block(block_header());
    let mut stx = block.transaction();
    let policy_digest = activate_policy(&mut stx, &authority);
    let first = order(&buyer, 1);
    SubmitSorafsOrderbookOrder::new(encode(&first), policy_digest)
        .execute(&authority, &mut stx)
        .expect("first order");
    assert!(
        SubmitSorafsOrderbookOrder::new(encode(&first), policy_digest)
            .execute(&authority, &mut stx)
            .is_err()
    );

    let third = order(&buyer, 3);
    SubmitSorafsOrderbookOrder::new(encode(&third), policy_digest)
        .execute(&authority, &mut stx)
        .expect("higher nonce order");
    let second = order(&buyer, 2);
    assert!(
        SubmitSorafsOrderbookOrder::new(encode(&second), policy_digest)
            .execute(&authority, &mut stx)
            .is_err()
    );
    assert!(
        read_order(stx.world(), second.order_id)
            .expect("read order")
            .is_none()
    );
    assert_eq!(
        read_nonce(stx.world(), &authority)
            .expect("read nonce")
            .expect("nonce")
            .highest_nonce,
        3
    );
}

#[test]
fn typed_order_queries_return_policy_cancellation_status_and_cursor_pages() {
    let buyer = keypair(0x28);
    let authority = account(&buyer);
    let mut state = state_with_accounts(&[&buyer]);
    let mut block = state.block(block_header());
    let mut stx = block.transaction();
    let policy_digest = activate_policy(&mut stx, &authority);
    let first = order(&buyer, 1);
    let second = order(&buyer, 2);
    let third = order(&buyer, 3);
    for candidate in [&first, &second, &third] {
        SubmitSorafsOrderbookOrder::new(encode(candidate), policy_digest)
            .execute(&authority, &mut stx)
            .expect("submit query fixture order");
    }
    let cancellation = cancel(&buyer, second.order_id, 4);
    CancelSorafsOrderbookOrder::new(encode(&cancellation), policy_digest)
        .execute(&authority, &mut stx)
        .expect("cancel query fixture order");

    let found_policy = FindSorafsOrderbookPolicy
        .execute(&stx)
        .expect("query active policy");
    assert_eq!(found_policy.policy_digest, policy_digest);
    let found_order = FindSorafsOrderbookOrderById::new(first.order_id)
        .execute(&stx)
        .expect("query order by id");
    assert_eq!(found_order.order_id, first.order_id);
    let found_cancellation = FindSorafsOrderbookCancellationByOrderId::new(second.order_id)
        .execute(&stx)
        .expect("query cancellation by order id");
    assert_eq!(found_cancellation.canonical_cancel, encode(&cancellation));
    assert_eq!(found_cancellation.cancelled_policy_digest, policy_digest);
    assert!(
        FindSorafsOrderbookCancellationByOrderId::new(first.order_id)
            .execute(&stx)
            .is_err(),
        "an open order must not be exposed as a cancellation"
    );

    let status = FindSorafsOrderbookStatus
        .execute(&stx)
        .expect("query orderbook status");
    assert_eq!(status.open_orders, 2);
    assert_eq!(status.cancelled_orders, 1);
    assert_eq!(status.settlement_receipts, 0);
    assert_eq!(status.settlement_channels, 0);

    stx.apply();
    block.commit().expect("commit order query fixture");
    state.push_block_hash_for_testing(iroha_crypto::HashOf::new(&block_header()));
    let view = state.view();
    let first_page = FindSorafsOrderbookOrders::new(None, None, None, 2)
        .execute(&view)
        .expect("query first order page");
    assert_eq!(first_page.finalized_cursor.height, 1);
    assert_eq!(first_page.orders.len(), 2);
    assert!(first_page.has_more);
    let finalized_cursor = first_page.finalized_cursor;
    let cursor = first_page.next_after_order_id.expect("next cursor");
    let second_page = FindSorafsOrderbookOrders::new(Some(finalized_cursor), None, Some(cursor), 2)
        .execute(&view)
        .expect("query second order page");
    assert_eq!(second_page.finalized_cursor, finalized_cursor);
    assert_eq!(second_page.orders.len(), 1);
    assert!(!second_page.has_more);
    assert!(second_page.next_after_order_id.is_none());

    let mut returned_ids = first_page
        .orders
        .iter()
        .chain(&second_page.orders)
        .map(|record| record.order_id)
        .collect::<Vec<_>>();
    assert!(returned_ids.windows(2).all(|ids| ids[0] < ids[1]));
    returned_ids.sort_unstable();
    let mut expected_ids = vec![first.order_id, second.order_id, third.order_id];
    expected_ids.sort_unstable();
    assert_eq!(returned_ids, expected_ids);

    let cancelled_page = FindSorafsOrderbookOrders::new(
        Some(finalized_cursor),
        Some(OrderbookOrderStatusV1::Cancelled),
        None,
        10,
    )
    .execute(&view)
    .expect("query cancelled order page");
    assert_eq!(cancelled_page.orders.len(), 1);
    assert_eq!(cancelled_page.orders[0].order_id, second.order_id);

    let mut stale_cursor = finalized_cursor;
    stale_cursor.block_hash[0] ^= 0xFF;
    assert_eq!(
        FindSorafsOrderbookOrders::new(Some(stale_cursor), None, None, 1).execute(&view),
        Err(QueryExecutionFail::Expired)
    );

    let first_events = FindSorafsOrderbookEvents::new(Some(finalized_cursor), None, 2)
        .execute(&view)
        .expect("query first committed-event page");
    assert_eq!(first_events.finalized_cursor, finalized_cursor);
    assert_eq!(first_events.events.len(), 2);
    assert!(first_events.has_more);
    for (index, event) in first_events.events.iter().enumerate() {
        assert_eq!(
            event.sequence,
            u64::try_from(index + 1).expect("small index")
        );
        assert_eq!(event.block_height, 1);
        assert_eq!(event.block_hash, finalized_cursor.block_hash);
        assert_eq!(
            event.event_index,
            u32::try_from(index).expect("small index")
        );
    }
    let event_cursor = first_events.next_after.expect("event continuation cursor");
    let second_events =
        FindSorafsOrderbookEvents::new(Some(finalized_cursor), Some(event_cursor), 10)
            .execute(&view)
            .expect("query second committed-event page");
    assert_eq!(second_events.events.len(), 3);
    assert!(!second_events.has_more);
    assert_eq!(
        second_events
            .events
            .iter()
            .map(|event| event.sequence)
            .collect::<Vec<_>>(),
        vec![3, 4, 5]
    );
    assert!(
        second_events
            .events
            .iter()
            .enumerate()
            .all(|(offset, event)| {
                event.block_height == 1
                    && event.block_hash == finalized_cursor.block_hash
                    && event.event_index == u32::try_from(offset + 2).expect("small event index")
            })
    );
    let mut tampered_event_cursor = event_cursor;
    tampered_event_cursor.event_index += 1;
    assert_eq!(
        FindSorafsOrderbookEvents::new(Some(finalized_cursor), Some(tampered_event_cursor), 1,)
            .execute(&view),
        Err(QueryExecutionFail::Expired)
    );
}

#[test]
fn typed_queries_reject_not_found_and_invalid_limits() {
    let operator = keypair(0x29);
    let authority = account(&operator);
    let mut state = state_with_accounts(&[&operator]);
    let mut block = state.block(block_header());
    let mut stx = block.transaction();

    assert_eq!(
        FindSorafsOrderbookPolicy.execute(&stx),
        Err(QueryExecutionFail::Find(FindError::SorafsOrderbookPolicy))
    );
    assert_eq!(
        FindSorafsOrderbookStatus.execute(&stx),
        Err(QueryExecutionFail::Find(FindError::SorafsOrderbookStatus))
    );
    assert_eq!(
        FindSorafsOrderbookOrderById::new([0xE1; 32]).execute(&stx),
        Err(QueryExecutionFail::Find(FindError::SorafsOrderbookOrder(
            [0xE1; 32]
        )))
    );
    assert_eq!(
        FindSorafsOrderbookCancellationByOrderId::new([0xE2; 32]).execute(&stx),
        Err(QueryExecutionFail::Find(
            FindError::SorafsOrderbookCancellation([0xE2; 32])
        ))
    );
    assert_eq!(
        FindSorafsOrderbookReceiptById::new([0xE3; 32]).execute(&stx),
        Err(QueryExecutionFail::Find(FindError::SorafsOrderbookReceipt(
            [0xE3; 32]
        )))
    );

    activate_policy(&mut stx, &authority);
    stx.apply();
    block.commit().expect("commit configured orderbook");
    state.push_block_hash_for_testing(iroha_crypto::HashOf::new(&block_header()));
    let view = state.view();
    for limit in [0, ORDERBOOK_QUERY_MAX_ITEMS_V1 + 1] {
        assert!(
            FindSorafsOrderbookOrders::new(None, None, None, limit)
                .execute(&view)
                .is_err()
        );
        assert!(
            FindSorafsOrderbookReceipts::new(None, None, None, limit)
                .execute(&view)
                .is_err()
        );
        assert!(
            FindSorafsOrderbookTrades::new(None, None, limit)
                .execute(&view)
                .is_err()
        );
        assert!(
            FindSorafsOrderbookChannels::new(None, None, None, limit)
                .execute(&view)
                .is_err()
        );
        assert!(
            FindSorafsOrderbookEvents::new(None, None, limit)
                .execute(&view)
                .is_err()
        );
    }
    assert!(
        FindSorafsOrderbookOrders::new(None, None, None, 1)
            .execute(&view)
            .expect("empty configured orderbook query")
            .orders
            .is_empty()
    );
    let event_page = FindSorafsOrderbookEvents::new(None, None, 1)
        .execute(&view)
        .expect("query initial committed orderbook event");
    assert_eq!(event_page.events.len(), 1);
    assert_eq!(
        event_page.events[0].event.kind,
        SorafsOrderbookLedgerEventKind::PolicyActivated
    );
}

#[test]
fn query_scan_budget_is_inclusive_and_fails_closed() {
    let limits = OrderbookQueryScanLimitsV1 {
        max_inspected_records: 2,
        max_read_bytes: 3,
    };
    let mut budget = OrderbookQueryScanBudgetV1::new(limits);
    budget
        .inspect(1, "fixture page")
        .expect("first inspected record is within both bounds");
    budget
        .inspect(2, "fixture page")
        .expect("exact record and byte bounds are inclusive");
    assert_eq!(
        budget.inspect(0, "fixture page"),
        Err(QueryExecutionFail::Conversion(
            "SoraFS orderbook fixture page query exceeded inspected-record budget 2".to_owned()
        ))
    );

    let mut byte_budget = OrderbookQueryScanBudgetV1::new(limits);
    assert_eq!(
        byte_budget.inspect(4, "fixture page"),
        Err(QueryExecutionFail::Conversion(
            "SoraFS orderbook fixture page query exceeded encoded-read-byte budget 3".to_owned()
        ))
    );
}

#[test]
fn filtered_pages_fail_closed_before_sparse_or_absent_match_beyond_scan_budget() {
    let settlement = keypair(0x2C);
    let buyer = keypair(0x2D);
    let provider = keypair(0x2E);
    let authority = account(&settlement);
    let buyer_id = account(&buyer);
    let provider_id = account(&provider);
    let mut state = state_with_accounts(&[&settlement, &buyer, &provider]);

    transact(&mut state, 1, NOW, |transaction| {
        let policy_digest = activate_policy(transaction, &authority);

        let fixture_provider_id = ProviderId::new([0x72; 32]);
        transaction
            .world
            .provider_owners
            .insert(fixture_provider_id, authority.clone());
        let mut orders = vec![
            ask_order(&settlement, 1, 100, 10),
            ask_order(&settlement, 2, 100, 10),
        ];
        orders.sort_unstable_by_key(|candidate| candidate.order_id);
        for (index, candidate) in orders.into_iter().enumerate() {
            let is_sparse_match = index == 1;
            let record = OrderbookOrderRecord {
                order_id: candidate.order_id,
                owner: authority.clone(),
                canonical_order: encode(&candidate),
                admitted_policy_digest: policy_digest,
                admitted_at_unix: NOW,
                admission_sequence: u64::try_from(index + 1)
                    .expect("two-record fixture sequence fits u64"),
                remaining_gib: if is_sparse_match {
                    0
                } else {
                    candidate.quantity_gib
                },
                bid_escrow: None,
                provider_id: Some(fixture_provider_id),
                status: if is_sparse_match {
                    OrderbookOrderStatusV1::Filled
                } else {
                    OrderbookOrderStatusV1::Open
                },
                updated_at_unix: NOW,
                canonical_cancel: None,
                cancelled_at_unix: None,
                cancelled_policy_digest: None,
            };
            transaction
                .world
                .smart_contract_state
                .insert(order_key(record.order_id), encode(&record));
        }

        let first_receipt = receipt(&provider, 1, 0, 8, 0, 10);
        let second_receipt = receipt(&provider, 2, 0, 8, 10, 20);
        let other_channel_receipt = receipt(&provider, 3, 0, 9, 0, 10);
        seed_settlement_channel(
            transaction,
            &buyer_id,
            &provider_id,
            &authority,
            &first_receipt,
            1_000,
        );
        seed_settlement_channel(
            transaction,
            &buyer_id,
            &provider_id,
            &authority,
            &other_channel_receipt,
            1_000,
        );

        let mut channel_ids = [first_receipt.channel_id, other_channel_receipt.channel_id];
        channel_ids.sort_unstable();
        let closed_channel_id = channel_ids[1];
        let mut closed_channel = read_channel(transaction.world(), closed_channel_id)
            .expect("read sparse-match channel")
            .expect("sparse-match channel exists");
        closed_channel.remaining_bytes = 0;
        closed_channel.remaining_xor_locked = XorQuantity::zero();
        closed_channel.remaining_fee_xor_locked = XorQuantity::zero();
        closed_channel.status = OrderbookSettlementChannelStatusV1::Closed;
        closed_channel.updated_at_unix = NOW;
        transaction
            .world
            .smart_contract_state
            .insert(channel_key(closed_channel_id), encode(&closed_channel));

        let receipt_index = OrderbookSettlementIndexRecord {
            channel_id: first_receipt.channel_id,
            trade_id: first_receipt.trade_id,
            ranges: vec![
                OrderbookSettlementRangeRecord {
                    receipt_id: first_receipt.receipt_id,
                    start: first_receipt.range.start,
                    end: first_receipt.range.end,
                    issued_at_unix: first_receipt.issued_at_unix,
                },
                OrderbookSettlementRangeRecord {
                    receipt_id: second_receipt.receipt_id,
                    start: second_receipt.range.start,
                    end: second_receipt.range.end,
                    issued_at_unix: second_receipt.issued_at_unix,
                },
            ],
        };
        transaction.world.smart_contract_state.insert(
            receipt_index_key(first_receipt.channel_id),
            encode(&receipt_index),
        );
        for candidate in [&first_receipt, &second_receipt] {
            let record = OrderbookSettlementReceiptRecord {
                receipt_id: candidate.receipt_id,
                channel_id: candidate.channel_id,
                trade_id: candidate.trade_id,
                canonical_receipt: encode(candidate),
                admitted_policy_digest: policy_digest,
                admitted_at_unix: NOW,
                recorded_by: authority.clone(),
            };
            transaction
                .world
                .smart_contract_state
                .insert(receipt_key(record.receipt_id), encode(&record));
        }
        Ok(())
    })
    .expect("commit sparse filtered-query fixture");

    let view = state.view();
    let finalized_cursor =
        resolve_finalized_cursor(&view).expect("resolve committed fixture cursor");
    let test_limits = OrderbookQueryScanLimitsV1 {
        max_inspected_records: 1,
        max_read_bytes: ORDERBOOK_QUERY_MAX_READ_BYTES_V1,
    };

    let mut order_budget = OrderbookQueryScanBudgetV1::new(test_limits);
    assert_eq!(
        query_order_page_with_budget(
            &FindSorafsOrderbookOrders::new(None, Some(OrderbookOrderStatusV1::Filled), None, 1,),
            &view,
            finalized_cursor,
            &mut order_budget,
        ),
        Err(QueryExecutionFail::Conversion(
            "SoraFS orderbook order page query exceeded inspected-record budget 1".to_owned()
        ))
    );

    let mut receipt_budget = OrderbookQueryScanBudgetV1::new(test_limits);
    assert_eq!(
        query_receipt_page_with_budget(
            &FindSorafsOrderbookReceipts::new(None, Some([0xFF; 32]), None, 1),
            &view,
            finalized_cursor,
            &mut receipt_budget,
        ),
        Err(QueryExecutionFail::Conversion(
            "SoraFS orderbook receipt page query exceeded inspected-record budget 1".to_owned()
        ))
    );

    let mut channel_budget = OrderbookQueryScanBudgetV1::new(test_limits);
    assert_eq!(
        query_channel_page_with_budget(
            &FindSorafsOrderbookChannels::new(
                None,
                Some(OrderbookSettlementChannelStatusV1::Closed),
                None,
                1,
            ),
            &view,
            finalized_cursor,
            &mut channel_budget,
        ),
        Err(QueryExecutionFail::Conversion(
            "SoraFS orderbook channel page query exceeded inspected-record budget 1".to_owned()
        ))
    );
}

#[test]
fn committed_event_journal_resolves_immutable_hashes_and_block_indexes() {
    let buyer = keypair(0x2A);
    let authority = account(&buyer);
    let mut state = state_with_accounts(&[&buyer]);
    let mut policy_digest = [0; 32];
    transact(&mut state, 1, NOW, |transaction| {
        policy_digest = activate_policy(transaction, &authority);
        Ok(())
    })
    .expect("commit policy block");
    let first = order(&buyer, 1);
    let second = order(&buyer, 2);
    transact(&mut state, 2, NOW + 1, |transaction| {
        SubmitSorafsOrderbookOrder::new(encode(&first), policy_digest)
            .execute(&authority, transaction)?;
        SubmitSorafsOrderbookOrder::new(encode(&second), policy_digest)
            .execute(&authority, transaction)
    })
    .expect("commit two-order block");

    let view = state.view();
    let page = FindSorafsOrderbookEvents::new(None, None, 10)
        .execute(&view)
        .expect("query committed event journal");
    assert_eq!(page.finalized_cursor.height, 2);
    assert_eq!(page.events.len(), 3);
    assert_eq!(
        page.events
            .iter()
            .map(|event| (event.sequence, event.block_height, event.event_index))
            .collect::<Vec<_>>(),
        vec![(1, 1, 0), (2, 2, 0), (3, 2, 1)]
    );
    let first_hash = *iroha_crypto::HashOf::new(&block_header_at(1, NOW)).as_ref();
    let second_hash = *iroha_crypto::HashOf::new(&block_header_at(2, NOW + 1)).as_ref();
    assert_eq!(page.events[0].block_hash, first_hash);
    assert_eq!(page.events[1].block_hash, second_hash);
    assert_eq!(page.events[2].block_hash, second_hash);
    assert_eq!(page.finalized_cursor.block_hash, second_hash);

    for (sequence, expected_height, expected_index) in [(1, 1, 0), (2, 2, 0), (3, 2, 1)] {
        let persisted = read_persisted_event(view.world(), sequence)
            .expect("read persisted event")
            .expect("persisted event exists");
        assert_eq!(persisted.sequence, sequence);
        assert_eq!(persisted.target_block_height, expected_height);
        assert_eq!(persisted.event_index, expected_index);
    }

    let stale_anchor = OrderbookFinalizedCursorV1 {
        height: 1,
        block_hash: first_hash,
    };
    assert_eq!(
        FindSorafsOrderbookEvents::new(Some(stale_anchor), None, 10).execute(&view),
        Err(QueryExecutionFail::Expired)
    );
}

#[test]
fn committed_event_queries_fail_closed_on_corrupt_journals() {
    let operator = keypair(0x2B);
    let authority = account(&operator);

    let mut missing_head = state_with_accounts(&[&operator]);
    transact(&mut missing_head, 1, NOW, |transaction| {
        activate_policy(transaction, &authority);
        transaction
            .world
            .smart_contract_state
            .remove(event_journal_head_key().clone());
        Ok(())
    })
    .expect("commit missing-head fixture");
    assert!(matches!(
        FindSorafsOrderbookEvents::new(None, None, 10).execute(&missing_head.view()),
        Err(QueryExecutionFail::Conversion(_))
    ));

    let mut malformed_event = state_with_accounts(&[&operator]);
    transact(&mut malformed_event, 1, NOW, |transaction| {
        activate_policy(transaction, &authority);
        transaction
            .world
            .smart_contract_state
            .insert(event_key(1), vec![0xFF; 16]);
        Ok(())
    })
    .expect("commit malformed-event fixture");
    assert!(matches!(
        FindSorafsOrderbookEvents::new(None, None, 10).execute(&malformed_event.view()),
        Err(QueryExecutionFail::Conversion(_))
    ));

    let mut orphan_event = state_with_accounts(&[&operator]);
    transact(&mut orphan_event, 1, NOW, |transaction| {
        activate_policy(transaction, &authority);
        let mut orphan = read_persisted_event(transaction.world(), 1)
            .expect("read initial event")
            .expect("initial event exists");
        orphan.sequence = 2;
        orphan.event_index = 1;
        transaction
            .world
            .smart_contract_state
            .insert(event_key(2), encode(&orphan));
        Ok(())
    })
    .expect("commit orphan-event fixture");
    assert!(matches!(
        FindSorafsOrderbookEvents::new(None, None, 10).execute(&orphan_event.view()),
        Err(QueryExecutionFail::Conversion(_))
    ));

    let mut missing_middle = state_with_accounts(&[&operator]);
    let mut policy_digest = [0; 32];
    transact(&mut missing_middle, 1, NOW, |transaction| {
        policy_digest = activate_policy(transaction, &authority);
        Ok(())
    })
    .expect("commit missing-middle policy");
    let first = order(&operator, 1);
    let second = order(&operator, 2);
    transact(&mut missing_middle, 2, NOW + 1, |transaction| {
        SubmitSorafsOrderbookOrder::new(encode(&first), policy_digest)
            .execute(&authority, transaction)?;
        SubmitSorafsOrderbookOrder::new(encode(&second), policy_digest)
            .execute(&authority, transaction)?;
        transaction.world.smart_contract_state.remove(event_key(2));
        Ok(())
    })
    .expect("commit missing-middle fixture");
    assert!(matches!(
        FindSorafsOrderbookEvents::new(None, None, 10).execute(&missing_middle.view()),
        Err(QueryExecutionFail::Conversion(_))
    ));
}

#[test]
fn signed_cancellation_updates_order_and_shared_nonce() {
    let buyer = keypair(0x31);
    let authority = account(&buyer);
    let state = state_with_accounts(&[&buyer]);
    let mut block = state.block(block_header());
    let mut stx = block.transaction();
    let policy_digest = activate_policy(&mut stx, &authority);
    let order = order(&buyer, 1);
    let initial_balance = asset_balance(&stx, &authority);
    let escrow_id = orderbook_order_escrow_id(order.order_id);
    SubmitSorafsOrderbookOrder::new(encode(&order), policy_digest)
        .execute(&authority, &mut stx)
        .expect("order");
    assert!(asset_balance(&stx, &authority) < initial_balance);
    let cancel = cancel(&buyer, order.order_id, 2);
    CancelSorafsOrderbookOrder::new(encode(&cancel), policy_digest)
        .execute(&authority, &mut stx)
        .expect("cancel");

    let stored = read_order(stx.world(), order.order_id)
        .expect("read order")
        .expect("order");
    assert_eq!(stored.status, OrderbookOrderStatusV1::Cancelled);
    assert!(stored.canonical_cancel.is_some());
    assert_eq!(stored.cancelled_at_unix, Some(NOW));
    assert_eq!(stored.cancelled_policy_digest, Some(policy_digest));
    assert_eq!(asset_balance(&stx, &authority), initial_balance);
    let escrow = stx
        .world
        .asset_escrows
        .get(&escrow_id)
        .expect("closed bid custody");
    assert_eq!(
        escrow.status,
        iroha_data_model::escrow::AssetEscrowStatus::Cancelled
    );
    assert_eq!(escrow.remaining_amount, Quantity::zero());
    assert!(
        !crate::smartcontracts::isi::escrow::is_orderbook_order_lock(stx.world(), &escrow_id,)
            .expect("read removed bid marker")
    );
    assert_eq!(
        read_nonce(stx.world(), &authority)
            .expect("read nonce")
            .expect("nonce")
            .highest_nonce,
        2
    );
    assert!(
        CancelSorafsOrderbookOrder::new(encode(&cancel), policy_digest)
            .execute(&authority, &mut stx)
            .is_err()
    );
}

#[test]
fn cancellation_rejects_unknown_wrong_owner_wrong_policy_and_stale_nonce() {
    let buyer = keypair(0x32);
    let attacker = keypair(0x33);
    let authority = account(&buyer);
    let state = state_with_accounts(&[&buyer, &attacker]);
    let mut block = state.block(block_header());
    let mut stx = block.transaction();
    let policy_digest = activate_policy(&mut stx, &authority);
    let order = order(&buyer, 2);
    SubmitSorafsOrderbookOrder::new(encode(&order), policy_digest)
        .execute(&authority, &mut stx)
        .expect("order");

    let unknown = cancel(&buyer, [0xFE; 32], 3);
    assert!(
        CancelSorafsOrderbookOrder::new(encode(&unknown), policy_digest)
            .execute(&authority, &mut stx)
            .is_err()
    );
    let wrong_owner = cancel(&attacker, order.order_id, 3);
    assert!(
        CancelSorafsOrderbookOrder::new(encode(&wrong_owner), policy_digest)
            .execute(&authority, &mut stx)
            .is_err()
    );
    let stale = cancel(&buyer, order.order_id, 1);
    assert!(
        CancelSorafsOrderbookOrder::new(encode(&stale), policy_digest)
            .execute(&authority, &mut stx)
            .is_err()
    );
    let valid = cancel(&buyer, order.order_id, 3);
    assert!(
        CancelSorafsOrderbookOrder::new(encode(&valid), [0xDD; 32])
            .execute(&authority, &mut stx)
            .is_err()
    );
    assert_eq!(
        read_order(stx.world(), order.order_id)
            .expect("read order")
            .expect("order")
            .status,
        OrderbookOrderStatusV1::Open
    );
    assert_eq!(
        read_nonce(stx.world(), &authority)
            .expect("read nonce")
            .expect("nonce")
            .highest_nonce,
        2
    );
    assert_order_status(&stx, 1, 0);
}

#[test]
fn candidate_scan_is_linear_and_sorting_is_n_log_n_for_adversarial_same_owner_books() {
    let owner = keypair(0x31);
    let other = keypair(0x32);
    let owner_id = account(&owner);
    let other_id = account(&other);
    let mut orders = Vec::with_capacity(ORDERBOOK_MAX_OPEN_ORDERS_V1 as usize);
    let ask_count = 2_048_u64;
    let self_bid_count = 2_047_u64;

    for offset in 0..ask_count {
        orders.push(working_order(
            ask_order(&owner, offset + 1, 100, 1),
            &owner_id,
            offset + 1,
        ));
    }
    for offset in 0..self_bid_count {
        let mut bid = order(&owner, ask_count + offset + 1);
        bid.price_per_gib = xor_micro(200);
        let bid = sign_order(bid, &owner);
        orders.push(working_order(bid, &owner_id, ask_count + offset + 1));
    }

    let excluded = BTreeSet::new();
    let mut no_match_work = MatchCandidateWorkV1::default();
    assert_eq!(
        best_crossing_pair_with_work(&orders, &excluded, NOW, &mut no_match_work),
        None,
        "a same-owner-only crossing book is exhaustively proven ineligible"
    );
    assert!(
        no_match_work.order_filter_visits <= orders.len() * 3,
        "each tier may inspect each order once"
    );
    assert!(
        no_match_work.alternative_ask_visits <= ask_count as usize,
        "the alternative ask is precomputed once"
    );
    assert!(
        no_match_work.bid_candidate_visits <= self_bid_count as usize,
        "each sorted bid is considered once"
    );
    assert!(
        no_match_work
            .bid_sort_comparisons
            .saturating_add(no_match_work.ask_sort_comparisons)
            <= orders.len() * 32,
        "sorting comparisons stay within an O(N log N) ceiling at the admitted V1 book bound"
    );

    let mut external_bid = order(&other, 1);
    external_bid.price_per_gib = xor_micro(200);
    let external_bid = sign_order(external_bid, &other);
    orders.push(working_order(
        external_bid,
        &other_id,
        ask_count + self_bid_count + 1,
    ));
    assert_eq!(orders.len(), ORDERBOOK_MAX_OPEN_ORDERS_V1 as usize);

    let mut match_work = MatchCandidateWorkV1::default();
    let (bid, ask) = best_crossing_pair_with_work(&orders, &excluded, NOW, &mut match_work)
        .expect("the unrelated final bid crosses the first ask");
    assert_eq!(orders[bid].record.owner, other_id);
    assert_eq!(orders[ask].record.owner, owner_id);
    assert!(
        match_work.order_filter_visits
            + match_work.alternative_ask_visits
            + match_work.bid_candidate_visits
            <= orders.len() * 3,
        "candidate work remains linear at the maximum admitted book size"
    );
    assert!(
        match_work
            .bid_sort_comparisons
            .saturating_add(match_work.ask_sort_comparisons)
            <= orders.len() * 32,
        "sorting comparisons stay within an O(N log N) ceiling at the admitted V1 book bound"
    );
}

#[test]
fn zero_fill_match_seals_the_unchanged_revision_and_rejects_replay() {
    let settlement = keypair(0x27);
    let buyer = keypair(0x28);
    let provider = keypair(0x29);
    let treasury = keypair(0x2A);
    let settlement_id = account(&settlement);
    let buyer_id = account(&buyer);
    let provider_id = account(&provider);
    let state = state_with_settlement_accounts(&settlement, &buyer, &provider, &treasury, 100_000);
    let mut block = state.block(block_header());
    let mut stx = block.transaction();
    seed_test_call_hash(&mut stx, 0x2B);
    let policy_digest = activate_policy(&mut stx, &settlement_id);
    stx.world
        .provider_owners
        .insert(ProviderId::new([0x72; 32]), provider_id.clone());
    activate_reserve_account(
        &mut stx,
        &settlement_id,
        ProviderId::new([0x72; 32]),
        &provider_id,
    );

    let bid = order(&buyer, 1);
    let ask = ask_order(&provider, 1, 110, 5);
    SubmitSorafsOrderbookOrder::new(encode(&bid), policy_digest)
        .execute(&buyer_id, &mut stx)
        .expect("admit non-crossing bid");
    SubmitSorafsOrderbookOrder::new(encode(&ask), policy_digest)
        .execute(&provider_id, &mut stx)
        .expect("admit non-crossing ask");

    MatchSorafsOrderbook::new(policy_digest, 2, 1)
        .execute(&settlement_id, &mut stx)
        .expect("complete exhaustive no-fill scan");
    let sealed = read_status(stx.world())
        .expect("read status")
        .expect("status");
    assert_eq!(sealed.book_revision, 2);
    assert_eq!(sealed.last_match_scan_book_revision, 2);
    assert_eq!(sealed.trades, 0);
    assert!(
        MatchSorafsOrderbook::new(policy_digest, 2, 1)
            .execute(&settlement_id, &mut stx)
            .is_err(),
        "the exact unchanged revision may be exhaustively scanned only once"
    );
}

#[test]
fn matching_seals_only_when_exhausted_below_the_fill_cap() {
    let settlement = keypair(0x2C);
    let buyer = keypair(0x2D);
    let provider = keypair(0x2E);
    let treasury = keypair(0x2F);
    let settlement_id = account(&settlement);
    let buyer_id = account(&buyer);
    let provider_id = account(&provider);

    let capped_state =
        state_with_settlement_accounts(&settlement, &buyer, &provider, &treasury, 100_000);
    let mut capped_block = capped_state.block(block_header());
    let mut capped = capped_block.transaction();
    seed_test_call_hash(&mut capped, 0x30);
    let capped_fixture = seed_two_fill_match(
        &mut capped,
        &settlement_id,
        &buyer_id,
        &provider_id,
        &buyer,
        &provider,
    );
    MatchSorafsOrderbook::new(capped_fixture.policy_digest, 4, 1)
        .execute(&settlement_id, &mut capped)
        .expect("execute exactly one capped fill");
    let capped_status = read_status(capped.world())
        .expect("read capped status")
        .expect("capped status");
    assert_eq!(capped_status.book_revision, 5);
    assert_eq!(capped_status.last_match_scan_book_revision, 0);
    assert_eq!(capped_status.trades, 1);

    let exhausted_state =
        state_with_settlement_accounts(&settlement, &buyer, &provider, &treasury, 100_000);
    let mut exhausted_block = exhausted_state.block(block_header());
    let mut exhausted = exhausted_block.transaction();
    seed_test_call_hash(&mut exhausted, 0x31);
    let exhausted_fixture = seed_two_fill_match(
        &mut exhausted,
        &settlement_id,
        &buyer_id,
        &provider_id,
        &buyer,
        &provider,
    );
    MatchSorafsOrderbook::new(exhausted_fixture.policy_digest, 4, 4)
        .execute(&settlement_id, &mut exhausted)
        .expect("fill the crossing book below the cap and prove exhaustion");
    let exhausted_status = read_status(exhausted.world())
        .expect("read exhausted status")
        .expect("exhausted status");
    assert_eq!(exhausted_status.book_revision, 5);
    assert_eq!(exhausted_status.last_match_scan_book_revision, 5);
    assert_eq!(exhausted_status.trades, 2);
    for parent_id in exhausted_fixture.parent_ids {
        let parent = exhausted
            .world
            .asset_escrows
            .get(&parent_id)
            .expect("closed fully filled bid custody");
        assert_eq!(
            parent.status,
            iroha_data_model::escrow::AssetEscrowStatus::DrawnDown
        );
        assert_eq!(parent.remaining_amount, Quantity::zero());
        assert_eq!(
            asset_balance(&exhausted, &parent.custody),
            Quantity::zero(),
            "conservative limit-price/fee surplus is refunded on the final fill"
        );
    }
}

#[test]
fn matching_is_price_time_deterministic_revisioned_and_custody_backed() {
    let settlement = keypair(0x34);
    let buyer = keypair(0x35);
    let provider = keypair(0x36);
    let treasury = keypair(0x37);
    let attacker = keypair(0x38);
    let settlement_id = account(&settlement);
    let buyer_id = account(&buyer);
    let provider_id = account(&provider);
    let attacker_id = account(&attacker);
    let mut state =
        state_with_settlement_accounts(&settlement, &buyer, &provider, &treasury, 100_000);
    let (attacker_key, attacker_value) = Account::new(attacker_id.clone())
        .build(&attacker_id)
        .into_key_value();
    state.world.accounts.insert(attacker_key, attacker_value);
    let mut block = state.block(block_header());
    let mut stx = block.transaction();
    seed_test_call_hash(&mut stx, 0x90);
    let policy_digest = activate_policy(&mut stx, &settlement_id);
    stx.world
        .provider_owners
        .insert(ProviderId::new([0x72; 32]), provider_id.clone());
    activate_reserve_account(
        &mut stx,
        &settlement_id,
        ProviderId::new([0x72; 32]),
        &provider_id,
    );
    stx.world
        .provider_owners
        .insert(ProviderId::new([0x73; 32]), provider_id.clone());
    stx.world
        .provider_owners
        .remove(ProviderId::new([0x73; 32]));
    assert!(
        provider_binding_is_current(stx.world(), ProviderId::new([0x72; 32]), &provider_id,),
        "removing another id owned by the same provider must not revoke the exact ask binding"
    );
    assert!(
        !provider_binding_is_current(stx.world(), ProviderId::new([0x73; 32]), &provider_id,),
        "provider identity is selected by exact id, never an owner-wide lookup"
    );

    let bid = order(&buyer, 1);
    let revoked_ask = ask_order(&provider, 1, 90, 5);
    SubmitSorafsOrderbookOrder::new(encode(&bid), policy_digest)
        .execute(&buyer_id, &mut stx)
        .expect("admit bid");
    SubmitSorafsOrderbookOrder::new(encode(&revoked_ask), policy_digest)
        .execute(&provider_id, &mut stx)
        .expect("admit ask");

    let before_match = read_status(stx.world())
        .expect("read status")
        .expect("status");
    assert!(
        MatchSorafsOrderbook::new(policy_digest, before_match.book_revision, 1)
            .execute(&attacker_id, &mut stx)
            .is_err(),
        "an account outside the governed matcher role must be rejected"
    );
    assert_eq!(
        read_status(stx.world())
            .expect("read status after unauthorized match")
            .expect("status"),
        before_match
    );
    stx.world
        .provider_owners
        .remove(ProviderId::new([0x72; 32]));
    let revoked_match = MatchSorafsOrderbook::new(policy_digest, 2, 1)
        .execute(&settlement_id, &mut stx)
        .expect_err("revoked exact ask binding blocks matching until maintenance");
    assert!(
        revoked_match
            .to_string()
            .contains("run orderbook maintenance"),
        "unexpected revoked-provider match error: {revoked_match}"
    );
    assert_eq!(
        read_status(stx.world())
            .expect("read status")
            .expect("status"),
        before_match
    );
    MaintainSorafsOrderbook::new(policy_digest, 2, 1)
        .execute(&settlement_id, &mut stx)
        .expect("retire the exact revoked ask binding");
    assert_eq!(
        read_order(stx.world(), revoked_ask.order_id)
            .expect("read provider-revoked ask")
            .expect("provider-revoked ask")
            .status,
        OrderbookOrderStatusV1::ProviderRevoked
    );
    let revocation_event = read_persisted_event(stx.world(), 4)
        .expect("read provider-revocation event")
        .expect("provider-revocation event");
    assert_eq!(
        revocation_event.event.kind,
        SorafsOrderbookLedgerEventKind::OrderProviderRevoked
    );
    assert_eq!(revocation_event.event.order_id, Some(revoked_ask.order_id));
    assert_eq!(
        revocation_event.event.provider_id,
        Some(ProviderId::new([0x72; 32]))
    );
    stx.world
        .provider_owners
        .insert(ProviderId::new([0x72; 32]), provider_id.clone());
    assert_eq!(
        read_order(stx.world(), revoked_ask.order_id)
            .expect("read stale ask after provider re-registration")
            .expect("stale ask remains terminal")
            .status,
        OrderbookOrderStatusV1::ProviderRevoked,
        "provider re-registration must not resurrect an admitted stale ask"
    );

    let ask = ask_order(&provider, 2, 90, 5);
    SubmitSorafsOrderbookOrder::new(encode(&ask), policy_digest)
        .execute(&provider_id, &mut stx)
        .expect("admit ask with a fresh exact provider binding");
    let parent_id = orderbook_order_escrow_id(bid.order_id);
    MatchSorafsOrderbook::new(policy_digest, 4, 1)
        .execute(&settlement_id, &mut stx)
        .expect("match crossing orders");

    let stored_bid = read_order(stx.world(), bid.order_id)
        .expect("read bid")
        .expect("stored bid");
    let stored_ask = read_order(stx.world(), ask.order_id)
        .expect("read ask")
        .expect("stored ask");
    assert_eq!(stored_bid.status, OrderbookOrderStatusV1::PartiallyFilled);
    assert_eq!(stored_bid.remaining_gib, 5);
    assert_eq!(stored_ask.status, OrderbookOrderStatusV1::Filled);
    assert_eq!(stored_ask.remaining_gib, 0);

    let trade_id = derive_orderbook_trade_id_v1(1, &bid, &ask, NOW);
    let trade = FindSorafsOrderbookTradeById::new(trade_id)
        .execute(&stx)
        .expect("query trade");
    let channel = FindSorafsOrderbookChannelById::new(trade.channel_id)
        .execute(&stx)
        .expect("query channel");
    assert_eq!(channel.buyer, buyer_id);
    assert_eq!(channel.provider, provider_id);
    assert_eq!(channel.provider_id, ProviderId::new([0x72; 32]));
    assert_eq!(&channel.settlement_authority, &settlement_id);
    assert_eq!(channel.remaining_bytes, 5 * BYTES_PER_GIB);
    stx.world
        .provider_owners
        .remove(ProviderId::new([0x72; 32]));
    assert_eq!(
        FindSorafsOrderbookChannelById::new(channel.channel_id)
            .execute(&stx)
            .expect("channel remains authoritative after provider unregister"),
        channel
    );

    let child_id = orderbook_settlement_escrow_id(channel.channel_id);
    let child = stx
        .world
        .asset_escrows
        .get(&child_id)
        .expect("channel custody");
    let child_remaining = child.remaining_amount.clone();
    assert_eq!(
        child_remaining,
        channel.remaining_xor_locked.clone().into_quantity()
    );
    let parent = stx
        .world
        .asset_escrows
        .get(&parent_id)
        .expect("remaining bid custody");
    let parent_remaining = parent.remaining_amount.clone();
    let initial_parent = stored_bid
        .bid_escrow
        .as_ref()
        .expect("stored bid custody binding")
        .initial_xor_locked
        .clone()
        .into_quantity();
    assert_eq!(
        parent.remaining_amount,
        initial_parent
            .checked_sub(&child_remaining)
            .expect("parent remainder")
    );
    assert!(
        CancelAssetLock::new(child_id, child_remaining.clone())
            .execute(&buyer_id, &mut stx)
            .is_err(),
        "buyer cannot bypass authoritative settlement by cancelling channel custody"
    );
    assert!(
        DrawdownAssetLock::new(child_id, child_remaining.clone(), child_remaining)
            .execute(&settlement_id, &mut stx)
            .is_err(),
        "matcher cannot bypass authoritative receipt settlement with generic drawdown"
    );
    assert!(
        ExpireAssetLock::new(child_id)
            .execute(&attacker_id, &mut stx)
            .is_err(),
        "an arbitrary caller cannot bypass channel maintenance with generic expiry"
    );
    assert!(
        CancelAssetLock::new(parent_id, parent_remaining.clone())
            .execute(&buyer_id, &mut stx)
            .is_err(),
        "buyer cannot bypass order cancellation by cancelling parent custody directly"
    );
    assert!(
        DrawdownAssetLock::new(parent_id, parent_remaining.clone(), parent_remaining)
            .execute(&settlement_id, &mut stx)
            .is_err(),
        "matcher cannot draw down the remaining parent custody directly"
    );
    assert!(
        ExpireAssetLock::new(parent_id)
            .execute(&attacker_id, &mut stx)
            .is_err(),
        "an arbitrary caller cannot bypass order maintenance with generic expiry"
    );

    let status = read_status(stx.world())
        .expect("read status")
        .expect("status");
    assert_eq!(status.book_revision, 5);
    assert_eq!(status.partially_filled_orders, 1);
    assert_eq!(status.filled_orders, 1);
    assert_eq!(status.provider_revoked_orders, 1);
    assert_eq!(status.trades, 1);
    assert_eq!(status.open_settlement_channels, 1);
    assert!(
        MatchSorafsOrderbook::new(policy_digest, 4, 1)
            .execute(&settlement_id, &mut stx)
            .is_err(),
        "a stale matcher revision must fail closed"
    );
    assert_eq!(
        read_status(stx.world())
            .expect("read status")
            .expect("status"),
        status
    );
    let active_policy = read_policy(stx.world())
        .expect("read active policy")
        .expect("active policy");
    let mut rotated = active_policy.policy.clone();
    rotated.revision = rotated
        .revision
        .checked_add(1)
        .expect("fixture policy revision");
    rotated.predecessor_policy_digest = Some(active_policy.policy_digest);
    rotated.settlement_authority = attacker_id.clone();
    let rotated_digest = rotated.digest().expect("rotated policy digest");
    let expected_rotated_policy = rotated.clone();
    SetSorafsOrderbookPolicy::new(rotated)
        .execute(&settlement_id, &mut stx)
        .expect("settlement authority rotation affects only newly opened channels");
    let rotated_record = read_policy(stx.world())
        .expect("read rotated active policy")
        .expect("active policy");
    assert_eq!(rotated_record.policy, expected_rotated_policy);
    assert_eq!(rotated_record.policy_digest, rotated_digest);
    assert_eq!(rotated_record.activated_at_unix, NOW);
    assert_eq!(rotated_record.activated_by, settlement_id);
    assert_eq!(
        FindSorafsOrderbookChannelById::new(channel.channel_id)
            .execute(&stx)
            .expect("existing channel survives authority rotation")
            .settlement_authority,
        channel.settlement_authority,
        "existing channels retain their immutable custody authority"
    );
}

#[test]
fn reserve_default_terminalizes_open_ask_once_and_appeal_requires_a_new_ask() {
    let settlement = keypair(0xB2);
    let buyer = keypair(0xB3);
    let provider = keypair(0xB4);
    let treasury = keypair(0xB5);
    let settlement_id = account(&settlement);
    let buyer_id = account(&buyer);
    let provider_account = account(&provider);
    let provider_id = ProviderId::new([0x72; 32]);
    let state = state_with_settlement_accounts(&settlement, &buyer, &provider, &treasury, 100_000);
    let mut block = state.block(block_header());
    let mut stx = block.transaction();
    seed_test_call_hash(&mut stx, 0xB6);
    let policy_digest = activate_policy(&mut stx, &settlement_id);
    stx.world
        .provider_owners
        .insert(provider_id, provider_account.clone());
    let reserve_digest =
        activate_reserve_account(&mut stx, &settlement_id, provider_id, &provider_account);

    let stale_ask = ask_order(&provider, 1, 90, 5);
    SubmitSorafsOrderbookOrder::new(encode(&stale_ask), policy_digest)
        .execute(&provider_account, &mut stx)
        .expect("non-default provider admits ask");
    SubmitSorafsReserveAppeal::new(
        [0xB7; 32],
        provider_id,
        1,
        ReserveLifecycleStage::Default,
        "enter governed default".to_owned(),
        Some([0xB8; 32]),
        reserve_digest,
    )
    .execute(&provider_account, &mut stx)
    .expect("submit default transition appeal");
    DecideSorafsReserveAppeal::new(
        [0xB7; 32],
        2,
        reserve_digest,
        true,
        "default evidence accepted".to_owned(),
    )
    .execute(&settlement_id, &mut stx)
    .expect("accept default transition");

    let bid = order(&buyer, 1);
    SubmitSorafsOrderbookOrder::new(encode(&bid), policy_digest)
        .execute(&buyer_id, &mut stx)
        .expect("admit crossing bid");
    let bid_escrow_id = orderbook_order_escrow_id(bid.order_id);
    let locked_before = stx
        .world
        .asset_escrows
        .get(&bid_escrow_id)
        .expect("bid custody")
        .clone();
    let custody_balance_before = asset_balance(&stx, &locked_before.custody);

    assert!(
        MatchSorafsOrderbook::new(policy_digest, 2, 1)
            .execute(&settlement_id, &mut stx)
            .is_err(),
        "a crossing ask whose provider entered reserve Default must never trade"
    );
    assert_eq!(
        read_status(stx.world())
            .expect("read pre-maintenance status")
            .expect("status")
            .trades,
        0
    );
    MaintainSorafsOrderbook::new(policy_digest, 2, 1)
        .execute(&settlement_id, &mut stx)
        .expect("terminalize the now-ineligible ask");
    let terminal = read_order(stx.world(), stale_ask.order_id)
        .expect("read terminal ask")
        .expect("terminal ask");
    assert_eq!(terminal.status, OrderbookOrderStatusV1::ProviderRevoked);
    let status_after_terminal = read_status(stx.world())
        .expect("read terminal status")
        .expect("terminal status");
    assert_eq!(status_after_terminal.book_revision, 3);
    assert_eq!(status_after_terminal.provider_revoked_orders, 1);
    assert_eq!(
        read_persisted_event(stx.world(), 4)
            .expect("read revocation event")
            .expect("revocation event")
            .event
            .kind,
        SorafsOrderbookLedgerEventKind::OrderProviderRevoked
    );

    MaintainSorafsOrderbook::new(policy_digest, 3, 1)
        .execute(&settlement_id, &mut stx)
        .expect("idempotent retry has no additional eligible work");
    assert_eq!(
        read_status(stx.world())
            .expect("read retry status")
            .expect("retry status"),
        status_after_terminal
    );
    assert!(
        read_persisted_event(stx.world(), 5)
            .expect("read absent duplicate event")
            .is_none(),
        "maintenance retry must not duplicate provider-revocation events"
    );
    assert_eq!(
        stx.world
            .asset_escrows
            .get(&bid_escrow_id)
            .expect("unchanged bid custody"),
        &locked_before
    );
    assert_eq!(
        asset_balance(&stx, &locked_before.custody),
        custody_balance_before,
        "failed matching and maintenance retry must not refund or duplicate bid custody"
    );

    SubmitSorafsReserveAppeal::new(
        [0xB9; 32],
        provider_id,
        3,
        ReserveLifecycleStage::Active,
        "restore advert eligibility".to_owned(),
        Some([0xBA; 32]),
        reserve_digest,
    )
    .execute(&provider_account, &mut stx)
    .expect("submit restoration appeal");
    DecideSorafsReserveAppeal::new(
        [0xB9; 32],
        4,
        reserve_digest,
        true,
        "restoration evidence accepted".to_owned(),
    )
    .execute(&settlement_id, &mut stx)
    .expect("accept restoration appeal");
    assert_eq!(
        read_order(stx.world(), stale_ask.order_id)
            .expect("read stale ask")
            .expect("stale ask")
            .status,
        OrderbookOrderStatusV1::ProviderRevoked,
        "reserve recovery never resurrects a terminal order"
    );

    let fresh_ask = ask_order(&provider, 2, 90, 5);
    SubmitSorafsOrderbookOrder::new(encode(&fresh_ask), policy_digest)
        .execute(&provider_account, &mut stx)
        .expect("restored provider must submit a fresh ask");
    MatchSorafsOrderbook::new(policy_digest, 4, 2)
        .execute(&settlement_id, &mut stx)
        .expect("fresh ask can trade after reserve restoration");
    assert_eq!(
        read_status(stx.world())
            .expect("read final status")
            .expect("final status")
            .trades,
        1
    );
}

#[test]
fn matching_rejects_divergent_parent_custody_before_any_multi_fill_mutation() {
    let settlement = keypair(0xA8);
    let buyer = keypair(0xA9);
    let provider = keypair(0xAA);
    let treasury = keypair(0xAB);
    let settlement_id = account(&settlement);
    let buyer_id = account(&buyer);
    let provider_id = account(&provider);
    let state = state_with_settlement_accounts(&settlement, &buyer, &provider, &treasury, 100_000);
    let mut block = state.block(block_header());
    let mut stx = block.transaction();
    seed_test_call_hash(&mut stx, 0xAC);
    let fixture = seed_two_fill_match(
        &mut stx,
        &settlement_id,
        &buyer_id,
        &provider_id,
        &buyer,
        &provider,
    );

    let second_parent = stx
        .world
        .asset_escrows
        .get(&fixture.parent_ids[1])
        .expect("second parent custody")
        .clone();
    let poisoned_asset = Asset::new(
        AssetId::of(
            second_parent.asset_definition.clone(),
            second_parent.custody.clone(),
        ),
        micro_quantity(1),
    );
    let (poisoned_asset_id, poisoned_asset_value) = poisoned_asset.into_key_value();
    stx.world
        .assets
        .insert(poisoned_asset_id, poisoned_asset_value);
    let before = snapshot_two_fill_match(&stx, &fixture);

    let error = MatchSorafsOrderbook::new(fixture.policy_digest, 4, 2)
        .execute(&settlement_id, &mut stx)
        .expect_err("divergent second custody must reject the entire two-fill batch");
    assert!(
        error
            .to_string()
            .contains("bid order custody balance does not match authoritative escrow record"),
        "unexpected custody-divergence error: {error}"
    );
    assert_two_fill_match_unchanged(&stx, &fixture, &before, [false, false]);
}
