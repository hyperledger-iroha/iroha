use super::*;
use crate::kaigi::NewKaigi;
use iroha_crypto::KeyPair;
use norito::json::JsonKeyCodec as _;

const CREATED: u64 = 1_000_000;

fn network() -> NetworkId {
    NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
        b"kaigi-session-test",
    )))
}

fn key(seed: u8) -> KeyPair {
    KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519)
}

fn account(seed: u8) -> AccountId {
    AccountId::new(key(seed).public_key().clone())
}

fn call_id() -> KaigiId {
    KaigiId::new(
        iroha_model_base::domain::DomainId::try_new("kaigi", "universal").expect("domain"),
        "standup".parse().expect("name"),
    )
}

fn tariff() -> KaigiTariffV1 {
    KaigiTariffV1 {
        asset: AssetDefinitionId::derive_from_components(
            iroha_model_base::domain::DomainId::try_new("kaigi", "universal").expect("domain"),
            "credit".parse().expect("name"),
        ),
        price_per_minute: "0.10".parse().expect("price"),
        claim_window_ms: KAIGI_CLAIM_WINDOW_MIN_MS_V1,
    }
}

fn call() -> KaigiCallV1 {
    let template = NewKaigi::with_defaults(call_id(), account(1));
    KaigiCallV1 {
        instance: kaigi_instance_v1(&network(), &template.id, &template.host, CREATED),
        id: template.id,
        host: template.host,
        host_media_key: None,
        host_commitment: None,
        title: None,
        description: None,
        metadata: Metadata::default(),
        scheduled_start_ms: None,
        max_participants: 4_096,
        gas_rate_per_minute: 0,
        privacy_mode: KaigiPrivacyMode::Transparent,
        room_policy: KaigiRoomPolicy::Authenticated,
        relay_route: None,
        status: KaigiStatus::Active,
        created_at_ms: CREATED,
        ended_at_ms: None,
        epoch: 0,
        pages: Vec::new(),
        retained_seats: 0,
        total_duration_ms: 0,
        total_billed_gas: 0,
        segments_recorded: 0,
        tariff: None,
        next_deposit: 0,
        open_deposits: 0,
    }
}

fn seat(seed: u8) -> KaigiLiveSeatV1 {
    KaigiLiveSeatV1 {
        owner: account(seed),
        media_key: Some(KaigiMediaKeyIdV1::new(key(seed).public_key())),
        commitment: None,
        sequence: 1,
        epoch: 1,
    }
}

fn deposit() -> KaigiDepositV1 {
    KaigiDepositV1 {
        serial: 0,
        voucher_key: [0; 32],
        funded: Quantity::one(),
        paid: Quantity::zero(),
        claimed_ms: 0,
        metered_ms: 0,
        present_since_ms: Some(CREATED + 100),
        departed_at_ms: None,
    }
}

#[test]
fn a_full_room_fits_one_certified_read() {
    let pages = KAIGI_ROSTER_MAX_PAGES_V1;
    assert_eq!(
        pages * KAIGI_ROSTER_PAGE_SEATS_V1,
        KAIGI_MAX_PARTICIPANTS_V1
    );
    // One header row and every page.
    assert!(pages + 1 <= crate::sumeragi_finality::MAX_STATE_PROOF_ROWS_V1);
}

#[test]
fn an_instance_names_one_run_of_a_call() {
    let first = kaigi_instance_v1(&network(), &call_id(), &account(1), CREATED);
    assert_eq!(
        first,
        kaigi_instance_v1(&network(), &call_id(), &account(1), CREATED)
    );
    for other in [
        kaigi_instance_v1(&network(), &call_id(), &account(1), CREATED + 1),
        kaigi_instance_v1(&network(), &call_id(), &account(2), CREATED),
        kaigi_instance_v1(
            &NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(b"other"))),
            &call_id(),
            &account(1),
            CREATED,
        ),
    ] {
        assert_ne!(first, other);
    }
}

#[test]
fn a_header_is_checked_as_a_whole() {
    let valid = call();
    assert_eq!(valid.check(&network()), Ok(()));
    type Change = fn(&mut KaigiCallV1);
    let broken: [Change; 18] = [
        |c| c.created_at_ms += 1,
        |c| c.host = account(9),
        |c| c.max_participants = 0,
        |c| c.max_participants = 4_097,
        |c| c.title = Some("t".repeat(KAIGI_CALL_PROFILE_MAX_BYTES_V1 + 1)),
        |c| c.privacy_mode = KaigiPrivacyMode::ZkRosterV1,
        |c| c.pages = vec![0],
        |c| c.pages = vec![257],
        |c| c.pages = vec![1; KAIGI_ROSTER_MAX_PAGES_V1 + 1],
        // Two live seats, of which only one is retained.
        |c| {
            c.pages = vec![2];
            c.retained_seats = 1;
        },
        |c| c.retained_seats = KAIGI_RETAINED_SEATS_MAX_V1 + 1,
        |c| c.status = KaigiStatus::Ended,
        |c| c.ended_at_ms = Some(CREATED),
        |c| {
            c.status = KaigiStatus::Ended;
            c.ended_at_ms = Some(CREATED + KAIGI_CALL_LIFETIME_MS_V1 + 1);
        },
        |c| c.total_duration_ms = KAIGI_CALL_LIFETIME_MS_V1 + 1,
        |c| c.total_billed_gas = 1,
        |c| c.next_deposit = 1,
        |c| {
            c.tariff = Some(tariff());
            c.open_deposits = 1;
        },
    ];
    for (index, change) in broken.into_iter().enumerate() {
        let mut candidate = valid.clone();
        change(&mut candidate);
        assert!(candidate.check(&network()).is_err(), "change {index}");
    }
    let mut closed = valid;
    closed.status = KaigiStatus::Ended;
    closed.ended_at_ms = Some(CREATED + 5);
    assert_eq!(closed.check(&network()), Ok(()));
    closed.pages = vec![1];
    closed.retained_seats = 1;
    assert!(
        closed.check(&network()).is_err(),
        "a closed call has no roster"
    );
}

#[test]
fn a_call_is_open_from_creation_until_expiry() {
    let mut call = call();
    assert!(!call.is_open_at(CREATED - 1));
    assert!(call.is_open_at(CREATED));
    assert!(call.is_open_at(call.expires_at_ms() - 1));
    assert!(!call.is_open_at(call.expires_at_ms()));
    assert_eq!(call.closes_at_ms(), call.expires_at_ms());
    call.status = KaigiStatus::Ended;
    call.ended_at_ms = Some(CREATED + 7);
    assert!(!call.is_open_at(CREATED + 1));
    assert_eq!(call.closes_at_ms(), CREATED + 7);
}

#[test]
fn a_page_must_match_its_header() {
    let mut call = call();
    let mut page = KaigiRosterPageV1::default();
    for seed in [4, 2, 3] {
        page.insert(seat(seed)).expect("room on the page");
    }
    assert!(
        page.seats
            .windows(2)
            .all(|pair| pair[0].owner < pair[1].owner)
    );
    call.pages = vec![3];
    call.retained_seats = 3;
    call.epoch = 3;
    assert_eq!(page.check(&call, 0), Ok(()));
    assert!(page.check(&call, 1).is_err(), "an unlisted page");

    let mut short = page.clone();
    short.seats.pop();
    assert!(short.check(&call, 0).is_err(), "a page that was cut short");
    let mut unsorted = page.clone();
    unsorted.seats.swap(0, 1);
    assert!(unsorted.check(&call, 0).is_err());
    let mut host = page.clone();
    host.seats[0].owner = call.host.clone();
    host.seats
        .sort_by(|left, right| left.owner.cmp(&right.owner));
    assert!(host.check(&call, 0).is_err(), "the host holds no seat");
    let mut future = page.clone();
    future.seats[0].epoch = 4;
    assert!(future.check(&call, 0).is_err());
    let mut private = page.clone();
    private.seats[0].commitment = KaigiAuthorizationScalarV1::from_le_bytes([1; 32]);
    assert!(
        private.check(&call, 0).is_err(),
        "a commitment in an open room"
    );

    assert_eq!(
        page.insert(seat(2)),
        Err(KaigiSessionError::Page("the owner already has a seat"))
    );
    page.seat_mut(&account(2)).expect("seat").media_key = None;
    assert_eq!(page.seat(&account(2)).expect("seat").media_key, None);
    assert!(page.remove(&account(2)).is_some());
    assert!(page.remove(&account(2)).is_none());
}

#[test]
fn a_page_refuses_the_seat_after_its_last() {
    let mut page = KaigiRosterPageV1::default();
    for index in 0..=KAIGI_ROSTER_PAGE_SEATS_V1 {
        let mut seed = [0; 32];
        seed[..8].copy_from_slice(&(index as u64 + 1).to_le_bytes());
        let mut seat = seat(1);
        seat.owner = AccountId::new(
            KeyPair::from_seed(seed.to_vec(), Algorithm::Ed25519)
                .public_key()
                .clone(),
        );
        assert_eq!(
            page.insert(seat).is_ok(),
            index < KAIGI_ROSTER_PAGE_SEATS_V1
        );
    }
}

#[test]
fn only_a_row_without_information_is_vacant() {
    use KaigiPrivacyMode::{Transparent, ZkRosterV1};
    let fresh = KaigiSeatV1::default();
    assert!(fresh.is_vacant(ZkRosterV1) && fresh.is_vacant(Transparent));
    let returned = KaigiSeatV1 {
        sequence: 2,
        ..fresh
    };
    // Forgetting a private sequence would let an old proof fit again.
    assert!(!returned.is_vacant(ZkRosterV1));
    assert!(returned.is_vacant(Transparent));
    for admission in [KaigiAdmissionV1::Invited, KaigiAdmissionV1::Banned] {
        assert!(!KaigiSeatV1 { admission, ..fresh }.is_vacant(Transparent));
    }
    assert!(
        !KaigiSeatV1 {
            page: Some(0),
            ..fresh
        }
        .is_vacant(Transparent)
    );
}

#[test]
fn a_charge_is_cumulative_and_never_rounds_up() {
    let tariff = tariff();
    let quantity = |text: &str| text.parse::<Quantity>().expect("quantity");
    assert_eq!(tariff.charge(60_000, 2).unwrap(), quantity("0.1"));
    assert_eq!(tariff.charge(5_999, 2).unwrap(), quantity("0"));
    assert_eq!(tariff.charge(6_000, 2).unwrap(), quantity("0.01"));
    // Many small claims together never exceed one claim for the whole time.
    let mut paid = Quantity::zero();
    for step in 1..=1_000_u64 {
        let owed = tariff.charge(step * 777, 2).unwrap();
        let delta = owed.checked_sub(&paid).expect("charges never fall");
        paid = paid.checked_add(&delta).unwrap();
        assert_eq!(paid, owed);
    }
    assert_eq!(paid, tariff.charge(777_000, 2).unwrap());
    assert!(tariff.charge(u64::MAX, 2).is_ok());
}

#[test]
fn a_tariff_needs_a_price_and_a_bounded_window() {
    assert_eq!(tariff().check(), Ok(()));
    let mut free = tariff();
    free.price_per_minute = Quantity::zero();
    assert!(free.check().is_err());
    for window in [
        KAIGI_CLAIM_WINDOW_MIN_MS_V1 - 1,
        KAIGI_CLAIM_WINDOW_MAX_MS_V1 + 1,
    ] {
        let mut candidate = tariff();
        candidate.claim_window_ms = window;
        assert!(candidate.check().is_err());
    }
}

#[test]
fn a_deposit_meters_presence_and_opens_its_refund_after_departure() {
    let mut call = call();
    call.tariff = Some(tariff());
    let mut deposit = deposit();
    assert_eq!(deposit.metered_until(&call, CREATED + 600), 500);
    deposit.depart(&call, CREATED + 600);
    assert_eq!(deposit.metered_until(&call, CREATED + 9_000), 500);
    assert_eq!(
        deposit.refundable_at_ms(&call),
        CREATED + 600 + KAIGI_CLAIM_WINDOW_MIN_MS_V1
    );
    deposit.resume(CREATED + 1_000);
    assert_eq!(deposit.metered_until(&call, CREATED + 1_250), 750);
    // The end of the call bounds the meter and the claim window.
    call.status = KaigiStatus::Ended;
    call.ended_at_ms = Some(CREATED + 1_100);
    assert_eq!(deposit.metered_until(&call, CREATED + 9_000), 600);
    assert_eq!(
        deposit.refundable_at_ms(&call),
        CREATED + 1_100 + KAIGI_CLAIM_WINDOW_MIN_MS_V1
    );
}

#[test]
fn a_call_counts_its_open_deposits_up_to_a_bound() {
    let mut call = KaigiCallV1 {
        tariff: Some(tariff()),
        ..call()
    };
    let (open, next) = (call.open_deposits, call.next_deposit);
    call.count_deposit().expect("room for one more");
    assert_eq!(
        (call.open_deposits, call.next_deposit),
        (open + 1, next + 1)
    );

    call.open_deposits = KAIGI_OPEN_DEPOSITS_MAX_V1;
    call.next_deposit = u64::from(KAIGI_OPEN_DEPOSITS_MAX_V1) + 1;
    call.check_bounds().expect("the bound itself is valid");
    let full = call.clone();
    assert!(call.count_deposit().is_err());
    assert_eq!(call, full, "a refusal changes nothing");
    call.open_deposits += 1;
    assert!(call.check_bounds().is_err());
}

#[test]
fn a_tariff_whose_longest_call_fits_can_still_be_refused() {
    let priced = |zeros: usize| KaigiTariffV1 {
        price_per_minute: format!("1{}", "0".repeat(zeros)).parse().expect("price"),
        ..tariff()
    };
    let steep = priced(150);
    // A day is a whole number of minutes. One millisecond less needs all the decimal places.
    steep
        .charge(KAIGI_CALL_LIFETIME_MS_V1, 2)
        .expect("a whole day fits");
    assert_eq!(
        steep.charge(KAIGI_CALL_LIFETIME_MS_V1 - 1, 2),
        Err(KaigiSessionError::Charge)
    );
    assert_eq!(steep.check_charges(2), Err(KaigiSessionError::Charge));

    let high = priced(140);
    high.check_charges(2).expect("every charge fits");
    for ms in [1, 59_999, 60_001, KAIGI_CALL_LIFETIME_MS_V1 - 1] {
        high.charge(ms, 2).expect("in range");
    }
    assert_eq!(high.check_charges(29), Err(KaigiSessionError::Charge));
}

#[test]
fn a_host_earns_the_least_of_acknowledged_metered_and_funded() {
    let call = call();
    let price = KaigiTariffV1 {
        price_per_minute: Quantity::from(60_000_u32),
        ..tariff()
    };
    // The fixture deposit is metered from `CREATED + 100`. One unit pays one millisecond here.
    let mut deposit = KaigiDepositV1 {
        funded: Quantity::from(400_u32),
        ..deposit()
    };
    let earned = |deposit: &KaigiDepositV1, cumulative, now| {
        deposit
            .earned(&call, &price, cumulative, now, 0)
            .expect("in range")
    };
    // The member acknowledged less than it was present.
    assert_eq!(
        earned(&deposit, 50, CREATED + 600),
        (50, Quantity::from(50_u32))
    );
    // The ledger saw it for 200 milliseconds only.
    assert_eq!(
        earned(&deposit, 350, CREATED + 300),
        (200, Quantity::from(200_u32))
    );
    // The deposit limits the price and not the credited time.
    assert_eq!(
        earned(&deposit, 450, CREATED + 600),
        (450, Quantity::from(400_u32))
    );
    deposit.depart(&call, CREATED + 300);
    assert_eq!(earned(&deposit, u64::MAX, CREATED + 9_000).0, 200);
}

#[test]
fn a_voucher_binds_its_whole_body_and_its_key() {
    let signer = key(5);
    let (_, bytes) = signer.public_key().try_to_bytes().expect("key bytes");
    let voucher_key: [u8; 32] = bytes.try_into().expect("Ed25519 key");
    let body = KaigiUsageVoucherBodyV1 {
        network: network(),
        instance: call().instance,
        payer: account(2),
        serial: 3,
        cumulative_ms: NonZeroU64::new(60_000).expect("nonzero"),
    };
    let voucher = body.clone().sign(signer.private_key()).expect("sign");
    assert_eq!(voucher.verify(&voucher_key), Ok(()));
    type Change = fn(&mut KaigiUsageVoucherBodyV1);
    let changes: [Change; 5] = [
        |b| {
            b.network =
                NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(b"x")))
        },
        |b| b.instance = Hash::new(b"another run"),
        |b| b.payer = account(3),
        |b| b.serial += 1,
        |b| b.cumulative_ms = NonZeroU64::MAX,
    ];
    for change in changes {
        let mut forged = voucher.clone();
        change(&mut forged.body);
        assert_eq!(forged.verify(&voucher_key), Err(KaigiSessionError::Voucher));
    }
    let other = key(6);
    let (_, bytes) = other.public_key().try_to_bytes().expect("key bytes");
    assert!(
        voucher
            .verify(&bytes.try_into().expect("Ed25519 key"))
            .is_err()
    );
    assert!(voucher.verify(&[0; 32]).is_err(), "a small-order key");
    let bls = KeyPair::from_seed(vec![1; 32], Algorithm::BlsNormal);
    assert!(body.sign(bls.private_key()).is_err());
}

#[test]
fn storage_keys_order_by_call_first_and_roundtrip() {
    let next = KaigiId::new(call_id().domain_id, "standup2".parse().expect("name"));
    let row = |call: &KaigiId, seed| KaigiSeatKeyV1 {
        call: call.clone(),
        owner: account(seed),
    };
    let mut rows = vec![
        row(&next, 1),
        row(&call_id(), 2),
        row(&call_id(), 3),
        row(&next, 4),
    ];
    rows.sort();
    assert_eq!(rows[0].call, call_id());
    assert_eq!(rows[1].call, call_id());
    assert_eq!(rows[2].call, next);
    for key in rows {
        let mut json = String::new();
        key.encode_json_key(&mut json);
        assert_eq!(
            KaigiSeatKeyV1::decode_json_key(json.trim_matches('"')).expect("key"),
            key
        );
    }
}

#[test]
fn rows_roundtrip_through_norito_and_json() {
    let mut call = call();
    call.tariff = Some(tariff());
    call.next_deposit = 2;
    call.open_deposits = 1;
    call.pages = vec![1];
    call.retained_seats = 1;
    call.epoch = 1;
    let bytes = norito::encode_canonical(&call).expect("encode");
    assert_eq!(
        norito::decode_canonical::<KaigiCallV1>(&bytes).unwrap(),
        call
    );
    let json = norito::json::to_json(&call).expect("JSON");
    assert_eq!(norito::json::from_str::<KaigiCallV1>(&json).unwrap(), call);
    let deposit = deposit();
    let bytes = norito::encode_canonical(&deposit).expect("encode");
    assert_eq!(
        norito::decode_canonical::<KaigiDepositV1>(&bytes).unwrap(),
        deposit
    );
    assert_eq!(deposit.held().unwrap(), Quantity::one());
}
