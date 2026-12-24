//! What a host can and cannot be paid for.

use super::{
    super::session::test_support::{
        BALANCE, CLAIM_WINDOW_MS, Room, account, end, join, key, leave, quantity,
    },
    super::session::view::KaigiSessionView,
    *,
};
use core::num::NonZeroU64;
use iroha_data_model::{
    IntoKeyValue as _,
    asset::AssetDefinition,
    isi::{
        InstructionBox, Mint, Register, SetAssetHoldingLimit, Transfer, Unregister,
        kaigi_session::PruneKaigiV1,
    },
    kaigi::{
        KaigiRoomPolicy,
        session::{
            KAIGI_CLAIM_WINDOW_MIN_MS_V1, KAIGI_CLOSED_RETENTION_MS_V1, KaigiAdmissionV1,
            KaigiTariffV1, KaigiUsageVoucherBodyV1, KaigiUsageVoucherV1,
        },
    },
};

const MINUTE_MS: u64 = 60_000;
/// Seed of the first member's voucher key.
const VOUCHER_SEED: u8 = 90;

fn voucher_key(seed: u8) -> [u8; 32] {
    let pair = key(seed);
    let (_, bytes) = pair.public_key().try_to_bytes().expect("fixture key");
    bytes.try_into().expect("Ed25519 key length")
}

fn tariff(room: &Room, price: &str) -> KaigiTariffV1 {
    KaigiTariffV1 {
        asset: room.asset.clone(),
        price_per_minute: quantity(price),
        claim_window_ms: CLAIM_WINDOW_MS,
    }
}

/// A public room with one member, at `price` for one minute.
fn paid_room(price: &str) -> (Room, AccountId) {
    open_paid_room(Room::new(2), price)
}

fn open_paid_room(mut room: Room, price: &str) -> (Room, AccountId) {
    let ann = room.members[0].clone();
    room.create(|call| call.room_policy = KaigiRoomPolicy::Public);
    let host = room.host.clone();
    let tariff = tariff(&room, price);
    room.ok(
        &host,
        SetKaigiTariffV1 {
            call_id: room.call.clone(),
            tariff,
        },
    );
    room.ok(&ann, join(&room.call.clone(), &ann));
    (room, ann)
}

fn fund(room: &Room, amount: &str) -> FundKaigiUsageV1 {
    let call = room.header();
    FundKaigiUsageV1 {
        call_id: call.id,
        instance: call.instance,
        tariff: call.tariff.expect("the call has a tariff"),
        voucher_key: voucher_key(VOUCHER_SEED),
        amount: quantity(amount),
    }
}

fn voucher(room: &Room, payer: &AccountId, serial: u64, cumulative_ms: u64) -> KaigiUsageVoucherV1 {
    KaigiUsageVoucherBodyV1 {
        network: room.state.network_id,
        instance: room.header().instance,
        payer: payer.clone(),
        serial,
        cumulative_ms: NonZeroU64::new(cumulative_ms).expect("positive time"),
    }
    .sign(key(VOUCHER_SEED).private_key())
    .expect("sign voucher")
}

fn claim(room: &Room, voucher: KaigiUsageVoucherV1) -> ClaimKaigiUsageV1 {
    ClaimKaigiUsageV1 {
        call_id: room.call.clone(),
        voucher,
    }
}

fn refund(room: &Room, payer: &AccountId) -> RefundKaigiUsageV1 {
    RefundKaigiUsageV1 {
        call_id: room.call.clone(),
        payer: payer.clone(),
    }
}

fn deposit(room: &Room, payer: &AccountId) -> Option<KaigiDepositV1> {
    room.state
        .world
        .view()
        .kaigi_deposits()
        .get(&seat_key(&room.call, payer))
        .cloned()
}

/// All money of the test ledger, which no step may change.
fn total(room: &Room) -> Quantity {
    let world = room.state.world.view();
    world
        .assets()
        .iter()
        .fold(Quantity::zero(), |sum, (_, balance)| {
            sum.checked_add(balance.as_ref()).expect("bounded test sum")
        })
}

#[test]
fn a_member_pays_for_acknowledged_time_and_gets_the_rest_back() {
    let (mut room, ann) = paid_room("1.50");
    let host = room.host.clone();
    let all = total(&room);
    room.ok(&ann, fund(&room, "20"));
    assert_eq!(room.custody(), quantity("20"));
    assert_eq!(room.balance(&ann), quantity("80"));

    room.now_ms += 10 * MINUTE_MS;
    // Someone else can submit the voucher. The money still goes to the host.
    let courier = room.members[1].clone();
    room.ok(
        &courier,
        claim(&room, voucher(&room, &ann, 0, 4 * MINUTE_MS)),
    );
    assert_eq!(room.balance(&host), quantity("6"));
    // A later voucher states the total, so it pays only for the difference.
    room.ok(&host, claim(&room, voucher(&room, &ann, 0, 10 * MINUTE_MS)));
    assert_eq!(room.balance(&host), quantity("15"));
    assert_eq!(room.balance(&courier), quantity(BALANCE));

    room.ok(&ann, leave(&room.call.clone(), &ann));
    room.now_ms += CLAIM_WINDOW_MS;
    room.ok(&courier, refund(&room, &ann));
    assert_eq!(room.balance(&ann), quantity("85"));
    assert_eq!(room.custody(), Quantity::zero());
    assert_eq!(total(&room), all);
    assert_eq!(room.header().open_deposits, 0);
}

#[test]
fn a_voucher_cannot_claim_more_time_than_the_ledger_saw() {
    let (mut room, ann) = paid_room("1");
    let host = room.host.clone();
    room.ok(&ann, fund(&room, "50"));
    // A member who signs for the whole day still pays only for the time in the call.
    let whole_day = voucher(&room, &ann, 0, 24 * 60 * MINUTE_MS);
    room.ok(&host, claim(&room, whole_day.clone()));
    assert_eq!(room.balance(&host), Quantity::zero());
    room.now_ms += 3 * MINUTE_MS;
    room.ok(&host, claim(&room, whole_day.clone()));
    assert_eq!(room.balance(&host), quantity("3"));

    // Time away does not count, and coming back continues the same deposit.
    room.ok(&ann, leave(&room.call.clone(), &ann));
    room.now_ms += 30 * MINUTE_MS;
    room.ok(&host, claim(&room, whole_day.clone()));
    assert_eq!(room.balance(&host), quantity("3"));
    room.ok(&ann, join(&room.call.clone(), &ann));
    room.now_ms += 2 * MINUTE_MS;
    room.ok(&host, claim(&room, whole_day.clone()));
    assert_eq!(room.balance(&host), quantity("5"));

    // The end of the call stops the clock.
    room.ok(&host, end(&room.call.clone()));
    room.now_ms += 30 * MINUTE_MS;
    room.ok(&host, claim(&room, whole_day));
    assert_eq!(room.balance(&host), quantity("5"));
}

#[test]
fn a_claim_never_exceeds_the_deposit() {
    let (mut room, ann) = paid_room("2");
    let host = room.host.clone();
    room.ok(&ann, fund(&room, "3"));
    room.now_ms += 10 * MINUTE_MS;
    let long = voucher(&room, &ann, 0, 10 * MINUTE_MS);
    room.ok(&host, claim(&room, long.clone()));
    assert_eq!(room.balance(&host), quantity("3"));
    assert_eq!(room.custody(), Quantity::zero());
    // A top-up pays for service that the member already acknowledged.
    room.ok(&ann, fund(&room, "4"));
    room.ok(&host, claim(&room, long));
    assert_eq!(room.balance(&host), quantity("7"));
    // An empty deposit closes without moving anything.
    room.ok(&host, refund(&room, &ann));
    assert_eq!(room.balance(&ann), quantity("93"));
}

#[test]
fn presenting_a_voucher_again_pays_nothing() {
    let (mut room, ann) = paid_room("1");
    let host = room.host.clone();
    room.ok(&ann, fund(&room, "10"));
    room.now_ms += 5 * MINUTE_MS;
    let newest = voucher(&room, &ann, 0, 5 * MINUTE_MS);
    room.ok(&host, claim(&room, newest.clone()));
    room.ok(&host, claim(&room, newest));
    room.ok(&host, claim(&room, voucher(&room, &ann, 0, 2 * MINUTE_MS)));
    assert_eq!(room.balance(&host), quantity("5"));
    assert_eq!(deposit(&room, &ann).unwrap().claimed_ms, 5 * MINUTE_MS);
}

#[test]
fn many_small_claims_round_like_one() {
    let (mut room, ann) = paid_room("0.07");
    let host = room.host.clone();
    room.ok(&ann, fund(&room, "1"));
    for second in 1..=60 {
        room.now_ms += 1_000;
        room.ok(&host, claim(&room, voucher(&room, &ann, 0, second * 1_000)));
    }
    assert_eq!(room.balance(&host), quantity("0.07"));
}

#[test]
fn only_the_named_deposit_and_key_can_be_drawn_on() {
    let (mut room, ann) = paid_room("1");
    let host = room.host.clone();
    let ben = room.members[1].clone();
    room.ok(&ann, fund(&room, "10"));
    room.now_ms += 5 * MINUTE_MS;
    let good = voucher(&room, &ann, 0, MINUTE_MS);
    let signed = |body: KaigiUsageVoucherBodyV1, seed| {
        body.sign(key(seed).private_key()).expect("sign voucher")
    };
    let other_instance = signed(
        KaigiUsageVoucherBodyV1 {
            instance: Hash::new(b"another run"),
            ..good.body.clone()
        },
        VOUCHER_SEED,
    );
    room.refused(&host, claim(&room, other_instance), "another run");
    let other_network = signed(
        KaigiUsageVoucherBodyV1 {
            network: iroha_data_model::NetworkId::from_genesis_hash(
                iroha_crypto::HashOf::from_untyped_unchecked(Hash::new(b"another network")),
            ),
            ..good.body.clone()
        },
        VOUCHER_SEED,
    );
    room.refused(&host, claim(&room, other_network), "another run");
    room.refused(
        &host,
        claim(&room, voucher(&room, &ann, 1, MINUTE_MS)),
        "another Kaigi deposit",
    );
    room.refused(
        &host,
        claim(&room, voucher(&room, &ben, 0, MINUTE_MS)),
        "no open Kaigi deposit",
    );
    // The host cannot sign for the member.
    room.refused(
        &host,
        claim(&room, signed(good.body.clone(), 1)),
        "not authentic",
    );
    let mut longer = good;
    longer.body.cumulative_ms = NonZeroU64::new(5 * MINUTE_MS).unwrap();
    room.refused(&host, claim(&room, longer), "not authentic");
    assert_eq!(room.balance(&host), Quantity::zero());
}

#[test]
fn a_refund_waits_for_the_claim_window_unless_the_host_gives_it() {
    let (mut room, ann) = paid_room("1");
    let host = room.host.clone();
    room.ok(&ann, fund(&room, "10"));
    room.refused(&ann, refund(&room, &ann), "only the host may return");
    room.now_ms += 5 * MINUTE_MS;
    room.ok(&ann, leave(&room.call.clone(), &ann));
    let left_ms = room.now_ms;
    room.now_ms = left_ms + CLAIM_WINDOW_MS - 1;
    room.refused(&ann, refund(&room, &ann), "only the host may return");
    // The host can still claim what the member acknowledged before leaving.
    room.ok(&host, claim(&room, voucher(&room, &ann, 0, 5 * MINUTE_MS)));
    assert_eq!(room.balance(&host), quantity("5"));
    room.now_ms = left_ms + CLAIM_WINDOW_MS;
    let old = voucher(&room, &ann, 0, 5 * MINUTE_MS);
    room.ok(&ann, refund(&room, &ann));
    room.refused(&ann, refund(&room, &ann), "no open Kaigi deposit");

    // A new deposit has a new number, so an old voucher cannot draw on it.
    room.ok(&ann, join(&room.call.clone(), &ann));
    room.ok(&ann, fund(&room, "10"));
    assert_eq!(deposit(&room, &ann).unwrap().serial, 1);
    room.now_ms += 5 * MINUTE_MS;
    room.refused(&host, claim(&room, old), "another Kaigi deposit");
    // The host can return it at once.
    room.ok(&host, refund(&room, &ann));
    assert_eq!(room.balance(&ann), quantity("95"));
}

#[test]
fn a_deposit_repeats_what_the_member_agreed_to() {
    let (mut room, ann) = paid_room("2");
    let ben = room.members[1].clone();
    let good = fund(&room, "10");
    let refuse = |room: &mut Room, change: fn(&mut FundKaigiUsageV1), reason: &str| {
        let mut instruction = good.clone();
        change(&mut instruction);
        room.refused(&ann, instruction, reason);
    };
    refuse(
        &mut room,
        |fund| fund.instance = Hash::new(b"other"),
        "another run",
    );
    refuse(
        &mut room,
        |fund| fund.tariff.price_per_minute = quantity("1"),
        "not the one the member agreed to",
    );
    refuse(
        &mut room,
        |fund| fund.voucher_key = [0; 32],
        "not authentic",
    );
    refuse(
        &mut room,
        |fund| fund.amount = quantity("1.99"),
        "at least one minute",
    );
    refuse(
        &mut room,
        |fund| fund.amount = Quantity::zero(),
        "must be positive",
    );
    refuse(&mut room, |fund| fund.amount = quantity("2.001"), "");
    refuse(&mut room, |fund| fund.amount = quantity("101"), "");
    room.refused(&ben, good.clone(), "ailed to find");
    assert_eq!(room.custody(), Quantity::zero());

    room.ok(&ann, good.clone());
    refuse(
        &mut room,
        |fund| fund.voucher_key = voucher_key(91),
        "another voucher key",
    );
    // A top-up can be smaller than a minute.
    let mut small = good;
    small.amount = quantity("0.01");
    room.ok(&ann, small);
    assert_eq!(room.custody(), quantity("10.01"));
}

#[test]
fn a_tariff_is_set_once_by_the_host() {
    let mut room = Room::new(1);
    let (host, ann) = (room.host.clone(), room.members[0].clone());
    room.create(|call| call.room_policy = KaigiRoomPolicy::Public);
    let set = |room: &Room, tariff| SetKaigiTariffV1 {
        call_id: room.call.clone(),
        tariff,
    };
    let good = tariff(&room, "1");
    room.refused(&ann, set(&room, good.clone()), "only the host");
    room.refused(
        &host,
        set(&room, tariff(&room, "0")),
        "price must be positive",
    );
    room.refused(&host, set(&room, tariff(&room, "0.001")), "");
    let mut hasty = good.clone();
    hasty.claim_window_ms = KAIGI_CLAIM_WINDOW_MIN_MS_V1 - 1;
    room.refused(&host, set(&room, hasty), "claim window");
    let mut unknown = good.clone();
    unknown.asset = AssetDefinitionId::derive_from_components(
        room.call.domain_id.clone(),
        "unknown".parse().unwrap(),
    );
    room.refused(&host, set(&room, unknown), "ailed to find");
    let scoped = AssetDefinitionId::derive_from_components(
        room.call.domain_id.clone(),
        "scoped".parse().unwrap(),
    );
    room.ok(
        &host,
        Register::asset_definition(AssetDefinition::new(
            scoped.clone(),
            "Scoped",
            NumericSpec::fractional(2),
            AssetBalancePolicy::DataspaceRestricted,
            Some(room.call.domain_id.clone()),
        )),
    );
    let mut local = good.clone();
    local.asset = scoped;
    room.refused(&host, set(&room, local), "across all data spaces");
    // Some charge of this price would not fit, although a whole day does.
    let steep = tariff(&room, &format!("1{}", "0".repeat(150)));
    room.refused(&host, set(&room, steep), "not representable");

    room.ok(&host, set(&room, good.clone()));
    room.ok(&host, set(&room, good));
    room.refused(&host, set(&room, tariff(&room, "2")), "cannot change");
}

#[test]
fn money_follows_both_parties_to_their_new_account_ids() {
    let (mut room, ann) = paid_room("1");
    let host = room.host.clone();
    room.ok(&ann, fund(&room, "10"));
    room.now_ms += 4 * MINUTE_MS;
    let (host_now, ann_now) = (account(60), account(61));
    let spent = voucher(&room, &ann, 0, 4 * MINUTE_MS);
    room.rekey("host", &host, &host_now);
    room.rekey("ann", &ann, &ann_now);
    let courier = room.members[1].clone();
    room.ok(&courier, claim(&room, spent));
    assert_eq!(room.balance(&host_now), quantity("4"));
    // The new ID tops up the deposit that the first ID opened.
    let asset = room.asset.clone();
    room.block(|stx| {
        let (id, value) = iroha_data_model::asset::Asset::new(
            AssetId::new(asset, ann_now.clone()),
            quantity("5"),
        )
        .into_key_value();
        stx.world.assets.insert(id, value);
        Ok(())
    })
    .unwrap();
    room.ok(&ann_now, fund(&room, "5"));
    assert_eq!(deposit(&room, &ann).unwrap().funded, quantity("15"));
    room.ok(&host_now, refund(&room, &ann));
    assert_eq!(room.balance(&ann_now), quantity("11"));
}

#[test]
fn a_former_key_gets_no_money() {
    let (mut room, ann) = paid_room("1");
    let host = room.host.clone();
    room.ok(&ann, fund(&room, "10"));
    room.now_ms += 4 * MINUTE_MS;
    let (host_now, ann_now) = (account(60), account(61));
    room.rekey("host", &host, &host_now);
    room.rekey("ann", &ann, &ann_now);
    let before = (room.balance(&host), room.balance(&ann));
    // Somebody holds the former keys, and their IDs are registered again.
    room.register(&host);
    room.register(&ann);
    let earned = voucher(&room, &ann, 0, 4 * MINUTE_MS);
    room.ok(&ann, claim(&room, earned));
    room.ok(&host_now, refund(&room, &ann));
    assert_eq!(room.balance(&host_now), quantity("4"));
    assert_eq!(room.balance(&ann_now), quantity("6"));
    assert_eq!((room.balance(&host), room.balance(&ann)), before);
}

#[test]
fn a_member_returns_to_the_deposit_under_a_new_account_id() {
    let (mut room, ann) = paid_room("1");
    let (host, call) = (room.host.clone(), room.call.clone());
    room.ok(&ann, fund(&room, "10"));
    room.now_ms += 2 * MINUTE_MS;
    room.ok(&ann, leave(&call, &ann));
    let ann_now = account(60);
    room.rekey("ann", &ann, &ann_now);
    room.now_ms += MINUTE_MS;
    {
        let world = room.state.world.view();
        let view = KaigiSessionView::find(&world, &call).unwrap();
        let (standing, admitted) = view.participation(&ann_now).unwrap();
        assert_eq!(
            view.deposit(&standing.original_account),
            deposit(&room, &ann).as_ref()
        );
        assert!(view.deposit(&ann).is_some() && view.deposit(&ann_now).is_none());
        assert_eq!((standing.original_account, admitted), (ann.clone(), true));
    }
    room.ok(&ann_now, join(&call, &ann_now));
    assert_eq!(
        room.roster()[0].owner,
        ann,
        "seat and deposit stay together"
    );
    assert_eq!(deposit(&room, &ann).unwrap().departed_at_ms, None);
    // The meter goes on, and the minute of absence is free.
    room.now_ms += 3 * MINUTE_MS;
    room.ok(
        &host,
        claim(&room, voucher(&room, &ann, 0, u64::from(u32::MAX))),
    );
    assert_eq!(room.balance(&host), quantity("5"));
    // The host may ban a payer who left. The rest still goes back to the payer.
    room.ok(&ann_now, leave(&call, &ann_now));
    room.ok(&host, leave(&call, &ann_now));
    assert_eq!(
        room.seat(&ann).map(|seat| seat.admission),
        Some(KaigiAdmissionV1::Banned)
    );
    room.ok(&host, refund(&room, &ann));
    assert_eq!(room.balance(&ann_now), quantity("5"));
    assert_eq!(room.header().open_deposits, 0);
}

#[test]
fn a_payer_whose_history_is_too_long_cannot_keep_the_call() {
    // While the payer's account exists, it gets its money whatever its aliases went through.
    let (mut room, ann) = paid_room("1");
    let (host, call) = (room.host.clone(), room.call.clone());
    room.ok(&ann, fund(&room, "10"));
    room.bury(&ann);
    room.ok(&host, refund(&room, &ann));
    assert_eq!(room.balance(&ann), quantity(BALANCE));

    // Once the account has a new ID that nobody can find, there is no one to pay.
    let ben = room.members[1].clone();
    room.ok(&ben, join(&call, &ben));
    room.ok(&ben, fund(&room, "10"));
    let ben_now = account(60);
    room.rekey("ben", &ben, &ben_now);
    room.bury(&ben_now);
    room.ok(&host, end(&call));
    room.now_ms += KAIGI_CLOSED_RETENTION_MS_V1 - 1;
    room.refused(&host, refund(&room, &ben), "work limit");
    room.now_ms += 1;
    room.ok(&host, refund(&room, &ben));
    assert_eq!(room.custody(), quantity("10"));
    room.ok(&host, PruneKaigiV1 { call_id: call });
    assert!(room.state.world.view().kaigi_calls().is_empty());
}

#[test]
fn a_payers_own_limits_cannot_hold_its_deposit_open() {
    let (mut room, ann) = paid_room("1");
    let host = room.host.clone();
    let limit = |room: &Room, account: &AccountId, limit: Option<&str>| {
        SetAssetHoldingLimit::new(account.clone(), room.asset.clone(), limit.map(quantity))
    };
    room.ok(&ann, fund(&room, "10"));
    room.ok(&host, limit(&room, &ann, Some("90")));
    room.now_ms += 3 * MINUTE_MS;
    // A host's own limit does stop its earnings. It has to make room before the window ends.
    let earned = voucher(&room, &ann, 0, 3 * MINUTE_MS);
    room.ok(&host, limit(&room, &host, Some("2")));
    room.refused(&host, claim(&room, earned.clone()), "HoldingLimitExceeded");
    room.ok(&host, limit(&room, &host, None));
    room.ok(&host, claim(&room, earned));
    room.ok(&host, refund(&room, &ann));
    assert_eq!(room.balance(&ann), quantity("97"));
    // It is a return and no general exception.
    let transfer = Transfer::asset_quantity(
        AssetId::new(room.asset.clone(), host.clone()),
        quantity("1"),
        ann,
    );
    room.refused(&host, transfer, "HoldingLimitExceeded");
}

#[test]
fn a_claim_that_came_too_early_can_be_repeated() {
    let (mut room, ann) = paid_room("1");
    let host = room.host.clone();
    room.ok(&ann, fund(&room, "10"));
    let ahead = voucher(&room, &ann, 0, 5 * MINUTE_MS);
    room.now_ms += 2 * MINUTE_MS;
    room.ok(&host, claim(&room, ahead.clone()));
    assert_eq!(room.balance(&host), quantity("2"));
    room.now_ms += 5 * MINUTE_MS;
    room.ok(&host, claim(&room, ahead));
    assert_eq!(room.balance(&host), quantity("5"));
}

#[test]
fn custody_moves_only_through_kaigi_instructions() {
    let (mut room, ann) = paid_room("1");
    let host = room.host.clone();
    room.ok(&ann, fund(&room, "10"));
    let custody = kaigi_usage_custody_account_id(&room.state.network_id);
    room.refused(
        &custody,
        Transfer::asset_quantity(
            AssetId::new(room.asset.clone(), custody.clone()),
            quantity("1"),
            host.clone(),
        ),
        "custody",
    );
    room.refused(&custody, Unregister::account(custody.clone()), "custody");
    room.refused(
        &host,
        Unregister::asset_definition(room.asset.clone()),
        "still holds 1 deposits",
    );
    // A closed call stays while it holds money.
    room.ok(&host, end(&room.call.clone()));
    room.now_ms += KAIGI_CLOSED_RETENTION_MS_V1;
    let prune = PruneKaigiV1 {
        call_id: room.call.clone(),
    };
    // This removes the seats. The deposit keeps the header.
    room.ok(&ann, prune.clone());
    room.refused(&ann, prune.clone(), "before its deposits are returned");
    room.ok(&ann, refund(&room, &ann));
    room.ok(&ann, prune);
    assert_eq!(room.balance(&ann), quantity(BALANCE));
}

#[test]
fn deposits_of_two_calls_share_custody_but_no_money() {
    let (mut room, ann) = paid_room("1");
    let (host, first) = (room.host.clone(), room.call.clone());
    room.ok(&ann, fund(&room, "10"));
    room.call = KaigiId::new(first.domain_id.clone(), "weekly".parse().unwrap());
    room.create(|call| call.room_policy = KaigiRoomPolicy::Public);
    let tariff = tariff(&room, "1");
    room.ok(
        &host,
        SetKaigiTariffV1 {
            call_id: room.call.clone(),
            tariff,
        },
    );
    room.ok(&ann, join(&room.call.clone(), &ann));
    room.ok(&ann, fund(&room, "2"));
    room.now_ms += 60 * MINUTE_MS;
    room.ok(&host, claim(&room, voucher(&room, &ann, 0, 60 * MINUTE_MS)));
    assert_eq!(room.balance(&host), quantity("2"));
    assert_eq!(room.custody(), quantity("10"));
}

#[test]
fn a_transfer_that_does_not_match_its_deposit_is_refused() {
    let (mut room, ann) = paid_room("1");
    let host = room.host.clone();
    room.ok(&ann, fund(&room, "10"));
    let custody = kaigi_usage_custody_account_id(&room.state.network_id);
    let (instance, asset, call) = (
        room.header().instance,
        room.asset.clone(),
        room.call.clone(),
    );
    let good = || VerifiedKaigiUsageTransfer {
        purpose: KaigiUsagePurpose::Claim,
        submitter: host.clone(),
        deposit: seat_key(&call, &ann),
        instance,
        serial: 0,
        source: AssetId::new(asset.clone(), custody.clone()),
        destination: AssetId::new(asset.clone(), host.clone()),
        amount: quantity("10"),
    };
    room.block(|stx| {
        assert!(good().redeem(stx).is_ok());
        let wrong = [
            VerifiedKaigiUsageTransfer {
                amount: quantity("10.01"),
                ..good()
            },
            VerifiedKaigiUsageTransfer {
                amount: Quantity::zero(),
                ..good()
            },
            VerifiedKaigiUsageTransfer {
                serial: 1,
                ..good()
            },
            VerifiedKaigiUsageTransfer {
                instance: Hash::new(b"other"),
                ..good()
            },
            VerifiedKaigiUsageTransfer {
                source: AssetId::new(asset.clone(), ann.clone()),
                ..good()
            },
            // A refund returns all that is left, never a part of it.
            VerifiedKaigiUsageTransfer {
                purpose: KaigiUsagePurpose::Refund,
                amount: quantity("9"),
                ..good()
            },
            // Only the signer's own money goes into custody.
            VerifiedKaigiUsageTransfer {
                purpose: KaigiUsagePurpose::Fund,
                source: AssetId::new(asset.clone(), ann.clone()),
                destination: AssetId::new(asset.clone(), custody.clone()),
                ..good()
            },
        ];
        for transfer in wrong {
            assert!(transfer.redeem(stx).is_err());
        }
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_restart_refuses_deposits_that_custody_does_not_cover() {
    let (mut room, ann) = paid_room("1");
    room.ok(&ann, fund(&room, "10"));
    let key = seat_key(&room.call, &ann);
    let custody = kaigi_usage_custody_account_id(&room.state.network_id);
    let stored = deposit(&room, &ann).unwrap();
    let edit = |room: &Room, change: &dyn Fn(&mut KaigiDepositV1)| {
        let mut deposit = stored.clone();
        change(&mut deposit);
        let mut block = room.state.world.block();
        block.kaigi_deposits.insert(key.clone(), deposit);
        block.commit();
    };
    let cases: [(&str, &dyn Fn(&mut KaigiDepositV1)); 6] = [
        ("less than the", &|deposit| deposit.funded = quantity("11")),
        ("paid out more", &|deposit| deposit.paid = quantity("11")),
        ("never issued", &|deposit| deposit.serial = 1),
        ("no valid presence", &|deposit| {
            deposit.present_since_ms = None
        }),
        ("more time than", &|deposit| deposit.claimed_ms = 1),
        ("who is present", &|deposit| {
            deposit.departed_at_ms = deposit.present_since_ms.take();
        }),
    ];
    for (reason, change) in cases {
        edit(&room, change);
        let error = room.check_restart().expect_err(reason);
        assert!(error.contains(reason), "expected `{reason}`, got `{error}`");
    }
    // A node restores the last block and the one before it, so both have to be sound.
    edit(&room, &|_| {});
    assert!(room.check_restart().is_err());
    edit(&room, &|_| {});
    room.check_restart().expect("the stored deposit is sound");
    let mut block = room.state.world.block();
    block
        .assets
        .remove(AssetId::new(room.asset.clone(), custody));
    block.commit();
    assert!(
        room.check_restart()
            .unwrap_err()
            .contains("custody holds 0")
    );
}

#[test]
fn deposits_of_very_different_size_can_all_be_read_back() {
    // The finest amount there is, and one so large that no sum with a fine one is a quantity.
    let (fine, large) = (&format!("0.{:0>28}", 1), &format!("1{:0>126}", 0));
    let mut room = Room::with_fine_asset(3);
    // Deposits are added in the order of their payers.
    room.members.sort();
    let (mut room, ann) = open_paid_room(room, &format!("0.{:0>24}", 6));
    let (host, bob, eve) = (
        room.host.clone(),
        room.members[1].clone(),
        room.members[2].clone(),
    );
    let mint = |room: &Room, amount: &str, account: &AccountId| {
        let to = AssetId::new(room.asset.clone(), account.clone());
        Mint::asset_quantity(quantity(amount), to)
    };
    let rest = quantity("1").checked_sub(&quantity(fine)).unwrap();
    room.ok(&host, mint(&room, fine, &eve));
    room.ok(&host, mint(&room, &rest.to_string(), &host));
    room.ok(&host, mint(&room, large, &ann));
    room.ok(&host, mint(&room, large, &bob));
    for member in [&bob, &eve] {
        room.ok(member, join(&room.call.clone(), member));
    }

    room.ok(&ann, fund(&room, "1"));
    room.now_ms += 1;
    room.ok(&host, claim(&room, voucher(&room, &ann, 0, 1)));
    assert_eq!(deposit(&room, &ann).unwrap().paid, quantity(fine));
    // Custody is a whole number again, so nothing in the balances speaks against a large top-up.
    let eves = quantity("1").checked_add(&quantity(fine)).unwrap();
    room.ok(&eve, fund(&room, &eves.to_string()));
    assert_eq!(room.custody(), quantity("2"));
    room.refused(&ann, fund(&room, large), "deposit overflows");
    // Nor could Ann take fine change back next to so much money.
    let own = AssetId::new(room.asset.clone(), ann.clone());
    room.ok(
        &ann,
        Transfer::asset_quantity(own, quantity(large), bob.clone()),
    );
    room.ok(&ann, fund(&room, "1"));

    // Somebody else's large deposit is fine, although it has no exact sum with Ann's.
    room.ok(&bob, fund(&room, large));
    let held = |payer| deposit(&room, payer).unwrap().held().unwrap();
    assert!(held(&ann).checked_add(&held(&bob)).is_err());
    let custody = room.custody();
    assert_eq!(
        custody,
        quantity(large).checked_add(&quantity("3")).unwrap()
    );

    // The comparison with custody is exact to the last decimal place.
    let mut owed = Owed::new(&held(&ann)).unwrap();
    owed.add(&held(&bob)).unwrap();
    assert!(owed.is_covered_by(&custody).unwrap());
    owed.add(&held(&eve)).unwrap();
    assert!(owed.is_covered_by(&custody).unwrap());
    owed.add(&quantity(fine)).unwrap();
    assert!(!owed.is_covered_by(&custody).unwrap());
    let too_much = Owed::new(&quantity(large)).unwrap();
    assert!(!too_much.is_covered_by(&room.balance(&host)).unwrap());

    // Everybody gets the rest back once the large deposit is out of the way.
    for payer in [&bob, &eve, &ann] {
        room.ok(&host, refund(&room, payer));
    }
    assert_eq!(room.custody(), Quantity::zero());
}

#[test]
fn payments_need_the_addition() {
    let mut room = Room::before_selection(1);
    let ann = room.members[0].clone();
    let tariff = tariff(&room, "1");
    let host = room.host.clone();
    let instruction = InstructionBox::from(SetKaigiTariffV1 {
        call_id: room.call.clone(),
        tariff,
    });
    room.refused(&host, instruction, "not");
    let refund = refund(&room, &ann);
    room.refused(&ann, refund, "not");
}
