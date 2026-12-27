//! Custody, fee and scan rules that only the reliability selection changes.
use super::*;
use crate::runtime::{activate_additions_for_testing, catalog::additions::SORAFS_RELIABILITY};
use iroha_data_model::{escrow::EscrowId, isi::Transfer};

const BUYER_MICRO: u128 = 1_000_000;

struct Market {
    state: State,
    settler: AccountId,
    buyer: KeyPair,
    buyer_id: AccountId,
    provider: KeyPair,
    provider_id: AccountId,
}

fn market(seed: u8) -> Market {
    let [settler, buyer, provider, treasury] = [seed, seed + 1, seed + 2, seed + 3].map(keypair);
    let state = state_with_settlement_accounts(&settler, &buyer, &provider, &treasury, BUYER_MICRO);
    seed_component_crypto_policy(&state);
    activate_additions_for_testing(&state.world, SORAFS_RELIABILITY.module)
        .expect("select the reliability rules");
    Market {
        state,
        settler: account(&settler),
        buyer_id: account(&buyer),
        provider_id: account(&provider),
        buyer,
        provider,
    }
}

/// Anyone can send funds to a lock's public custody address with an ordinary transfer.
pub(super) fn donate(
    tx: &mut StateTransaction<'_, '_>,
    from: &AccountId,
    lock: &EscrowId,
) -> Result<(), InstructionExecutionError> {
    let custody = tx
        .world
        .asset_escrows
        .get(lock)
        .expect("funded lock")
        .custody
        .clone();
    Transfer::asset_quantity(
        AssetId::of(settlement_asset_definition(), from.clone()),
        micro_quantity(1),
        custody,
    )
    .execute(from, tx)
}

fn status(tx: &StateTransaction<'_, '_>) -> OrderbookLedgerStatusV1 {
    read_status(tx.world())
        .expect("read status")
        .expect("active status")
}

#[test]
fn donations_to_public_custody_never_stop_matching_or_refunds() {
    let mut m = market(0x51);
    let mut policy_digest = [0; 32];
    transact(&mut m.state, 1, NOW, |tx| {
        let fixture = seed_two_fill_match(
            tx,
            &m.settler,
            &m.buyer_id,
            &m.provider_id,
            &m.buyer,
            &m.provider,
        );
        assert_eq!(active::orders(tx.world())?.len(), 4);
        for bid in &fixture.parent_ids {
            donate(tx, &m.buyer_id, bid)?;
        }
        MatchSorafsOrderbook::new(fixture.policy_digest, 4, 2).execute(&m.settler, tx)?;
        assert_eq!(status(tx).trades, 2);
        assert!(active::orders(tx.world())?.is_empty());
        for channel in fixture.channel_ids {
            donate(tx, &m.buyer_id, &orderbook_settlement_escrow_id(channel))?;
        }
        policy_digest = fixture.policy_digest;
        Ok(())
    })
    .expect("a surplus in custody leaves the market open");
    transact(&mut m.state, 2, NOW + 200, |tx| {
        assert!(active::expired_channels(tx.world(), NOW + 99, 8)?.is_empty());
        assert_eq!(
            active::expired_channels(tx.world(), NOW + 200, 1)?.len(),
            1,
            "a bounded pass reads no more channels than it may close"
        );
        let revision = status(tx).book_revision;
        MaintainSorafsOrderbook::new(policy_digest, revision, 8).execute(&m.settler, tx)?;
        assert_eq!(status(tx).open_settlement_channels, 0);
        assert!(active::expired_channels(tx.world(), u64::MAX, 8)?.is_empty());
        ensure_settlement_drained(tx.world()).expect("nothing stays locked");
        assert_eq!(
            asset_balance(tx, &m.buyer_id),
            micro_quantity(BUYER_MICRO - 4),
            "only the four donated units are missing"
        );
        Ok(())
    })
    .expect("a surplus in custody leaves refunds open");
}

#[test]
fn cancellation_ignores_a_donation_but_refuses_missing_custody() {
    let mut m = market(0x59);
    transact(&mut m.state, 1, NOW, |tx| {
        let policy_digest = activate_policy(tx, &m.settler);
        for (submitted, cancelled, missing) in [(1, 2, false), (3, 4, true)] {
            let bid = order(&m.buyer, submitted);
            let lock = orderbook_order_escrow_id(bid.order_id);
            SubmitSorafsOrderbookOrder::new(encode(&bid), policy_digest)
                .execute(&m.buyer_id, tx)?;
            let request = CancelSorafsOrderbookOrder::new(
                encode(&cancel(&m.buyer, bid.order_id, cancelled)),
                policy_digest,
            );
            if !missing {
                donate(tx, &m.buyer_id, &lock)?;
                request.execute(&m.buyer_id, tx)?;
                assert_eq!(
                    asset_balance(tx, &m.buyer_id),
                    micro_quantity(BUYER_MICRO - 1)
                );
                assert!(active::orders(tx.world())?.is_empty());
                continue;
            }
            let custody = tx.world.asset_escrows.get(&lock).unwrap().custody.clone();
            let (id, value) = Asset::new(
                AssetId::of(settlement_asset_definition(), custody),
                micro_quantity(1),
            )
            .into_key_value();
            tx.world.assets.insert(id, value);
            let error = request
                .execute(&m.buyer_id, tx)
                .expect_err("a lock without its funds cannot be refunded");
            assert!(
                error
                    .to_string()
                    .contains("custody balance does not match its asset-lock record"),
                "unexpected error: {error}"
            );
        }
        Ok(())
    })
    .expect("exercise both cancellations");
}

#[test]
fn an_order_expires_and_refunds_despite_a_donation() {
    let mut m = market(0x55);
    let mut bid = order(&m.buyer, 1);
    bid.expiry_unix = NOW + 50;
    let bid = sign_order(bid, &m.buyer);
    let mut policy_digest = [0; 32];
    transact(&mut m.state, 1, NOW, |tx| {
        policy_digest = activate_policy(tx, &m.settler);
        SubmitSorafsOrderbookOrder::new(encode(&bid), policy_digest).execute(&m.buyer_id, tx)?;
        donate(tx, &m.buyer_id, &orderbook_order_escrow_id(bid.order_id))?;
        assert!(asset_balance(tx, &m.buyer_id) < micro_quantity(BUYER_MICRO - 1));
        Ok(())
    })
    .expect("open the bid");
    transact(&mut m.state, 2, NOW + 60, |tx| {
        let revision = status(tx).book_revision;
        MaintainSorafsOrderbook::new(policy_digest, revision, 1).execute(&m.settler, tx)?;
        assert_eq!(
            read_order(tx.world(), bid.order_id)?.unwrap().status,
            OrderbookOrderStatusV1::Expired
        );
        assert!(active::orders(tx.world())?.is_empty());
        assert_eq!(
            asset_balance(tx, &m.buyer_id),
            micro_quantity(BUYER_MICRO - 1)
        );
        Ok(())
    })
    .expect("a surplus in custody leaves the expiry refund open");
}

#[test]
fn an_older_bid_matches_within_its_lock_after_fee_ceilings_rise() {
    let mut m = market(0x61);
    transact(&mut m.state, 1, NOW, |tx| {
        let mut first = policy();
        first.matcher_authority = m.settler.clone();
        first.settlement_authority = m.settler.clone();
        first.max_maker_fee_bps = 0;
        first.max_taker_fee_bps = 0;
        let first_digest = first.digest().expect("digest first policy");
        SetSorafsOrderbookPolicy::new(first.clone()).execute(&m.settler, tx)?;
        let provider = ProviderId::new([0x72; 32]);
        tx.world
            .provider_owners
            .insert(provider, m.provider_id.clone());
        activate_reserve_account(tx, &m.settler, provider, &m.provider_id);
        let mut bid = order(&m.buyer, 1);
        bid.maker_fee_bps = 0;
        bid.taker_fee_bps = 0;
        let bid = sign_order(bid, &m.buyer);
        SubmitSorafsOrderbookOrder::new(encode(&bid), first_digest).execute(&m.buyer_id, tx)?;

        let mut second = first;
        second.revision = 2;
        second.predecessor_policy_digest = Some(first_digest);
        second.max_taker_fee_bps = 200;
        let second_digest = second.digest().expect("digest second policy");
        SetSorafsOrderbookPolicy::new(second).execute(&m.settler, tx)?;
        let mut ask = ask_order(&m.provider, 1, 100, 10);
        ask.maker_fee_bps = 0;
        ask.taker_fee_bps = 200;
        let ask = sign_order(ask, &m.provider);
        SubmitSorafsOrderbookOrder::new(encode(&ask), second_digest).execute(&m.provider_id, tx)?;
        let trade_id = derive_orderbook_trade_id_v1(1, &bid, &ask, NOW);
        let signed = match_orders_v1(&bid, &ask, trade_id, NOW).expect("signed terms");
        assert_eq!(signed.trade.taker_fee, xor_micro(20));

        let revision = status(tx).book_revision;
        MatchSorafsOrderbook::new(second_digest, revision, 1).execute(&m.settler, tx)?;
        let trade = read_trade(tx.world(), trade_id)?.expect("the pair trades");
        let trade: TradeEventV1 = decode_orderbook_payload(
            &trade.canonical_trade,
            decode_trade_event_v1_with_limits,
            |error| corrupt_state(error.to_string()),
        )?;
        assert!(trade.taker_fee.is_zero(), "the bid locked no fee");
        assert_eq!(trade.price_per_gib, xor_micro(100));
        assert_eq!(
            asset_balance(tx, &m.buyer_id),
            micro_quantity(BUYER_MICRO - 1_000)
        );
        Ok(())
    })
    .expect("a later policy cannot stop an admitted bid");
}

#[test]
fn trade_fees_use_only_what_the_rest_of_the_bid_leaves() {
    let buyer = keypair(0x69);
    let provider = keypair(0x6A);
    let mut bid = order(&buyer, 1);
    bid.taker_fee_bps = 100;
    let bid = sign_order(bid, &buyer);
    let mut ask = ask_order(&provider, 1, 90, 4);
    ask.maker_fee_bps = 1_500;
    let ask = sign_order(ask, &provider);
    let fitted = |unspent: u128| {
        let mut outcome = match_orders_v1(&ask, &bid, [7; 32], NOW).expect("crossing pair");
        fit_trade_fees(&mut outcome, &bid, false, &micro_quantity(unspent))
            .map(|()| (outcome.trade.maker_fee, outcome.trade.taker_fee))
    };
    // The trade is worth 4 * 90 and the other 6 GiB stay reserved at 100 each.
    let signed = match_orders_v1(&ask, &bid, [7; 32], NOW).unwrap().trade;
    assert_eq!(
        fitted(1_100).unwrap(),
        (signed.maker_fee, signed.taker_fee.clone())
    );
    let left = xor_micro(40).checked_sub(&signed.taker_fee).unwrap();
    assert_eq!(fitted(1_000).unwrap(), (left, signed.taker_fee));
    assert_eq!(
        fitted(960).unwrap(),
        (XorQuantity::zero(), XorQuantity::zero())
    );
    fitted(959).expect_err("the lock must fund the remaining quantity");
}

#[test]
fn matching_reads_no_closed_order() {
    let mut m = market(0x71);
    transact(&mut m.state, 1, NOW, |tx| {
        let fixture = seed_two_fill_match(
            tx,
            &m.settler,
            &m.buyer_id,
            &m.provider_id,
            &m.buyer,
            &m.provider,
        );
        assert_eq!(load_active_orders(tx.world())?.len(), 4);
        MatchSorafsOrderbook::new(fixture.policy_digest, 4, 1).execute(&m.settler, tx)?;
        for closed in [fixture.order_ids[0], fixture.order_ids[2]] {
            tx.world
                .smart_contract_state
                .insert(order_key(closed), b"unread".to_vec());
        }
        assert_eq!(load_active_orders(tx.world())?.len(), 2);
        // An index entry must name an order that can still trade.
        active::add_order(tx, &[9; 32])?;
        load_active_orders(tx.world())
            .err()
            .expect("an unknown indexed order is corrupt state");
        active::add_order(tx, &[9; 32]).expect_err("one entry per order");
        active::remove_order(tx, &[9; 32])?;
        active::remove_order(tx, &[9; 32]).expect_err("an entry is removed once");
        Ok(())
    })
    .expect("history does not take part in matching");
}
