//! Rules of the revocation store, on disk and in memory.
use super::*;
use crate::runtime::tests::secure_test_tempdir;
use iroha_crypto::{Algorithm, KeyPair, PrivateKey};
use iroha_data_model::soranet::kaigi_route::{
    KAIGI_ROUTE_REVOCATION_MAX_BYTES_V1, KAIGI_ROUTE_REVOKED_SESSIONS_MAX_V1,
    KaigiRouteRevocationBodyV1, route_public_key,
};

const RELAY: RelayId = [0x33; 32];
const NOW: u64 = 1_800_000_000_000;
const HOUR: u64 = 3_600_000;

fn key(seed: u8) -> PrivateKey {
    KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)
        .expect("fixture key")
        .private_key()
        .clone()
}
fn public(seed: u8) -> [u8; 32] {
    route_public_key(&key(seed)).expect("Ed25519 fixture")
}
fn channel_id(channel: u16) -> Digest32 {
    let mut channel_id = [0x11; 32];
    channel_id[..2].copy_from_slice(&channel.to_be_bytes());
    channel_id
}
fn grant(channel: u16, expires_at_ms: u64) -> KaigiRouteGrantBodyV1 {
    KaigiRouteGrantBodyV1 {
        hub_public_key: public(1),
        channel_id: channel_id(channel),
        issuer_public_key: public(2),
        max_sessions: 8,
        max_session_bytes: 1,
        valid_after_ms: NOW - HOUR,
        expires_at_ms,
    }
}
fn ticket(grant: &KaigiRouteGrantBodyV1, session: u8, generation: u64) -> KaigiRouteTicketBodyV1 {
    KaigiRouteTicketBodyV1 {
        channel_id: grant.channel_id,
        relay_id: RELAY,
        route_id: [0x44; 32],
        session_id: [session; 32],
        renews: None,
        holder_public_key: public(4),
        generation,
        may_broadcast: false,
        max_bytes: 1,
        valid_after_ms: NOW,
        open_before_ms: NOW + 1,
        expires_at_ms: grant.expires_at_ms,
    }
}
/// The store trusts its caller to verify signatures, so the fixture carries none.
fn revocation(
    grant: &KaigiRouteGrantBodyV1,
    sequence: u64,
    min_generation: u64,
    revoked_sessions: Vec<Digest32>,
) -> KaigiRouteRevocationV1 {
    KaigiRouteRevocationV1 {
        body: KaigiRouteRevocationBodyV1 {
            channel_id: grant.channel_id,
            sequence,
            min_generation,
            revoked_sessions,
            issued_at_ms: NOW,
        },
        signature: [0x77; 64],
    }
}
const REVOKED: Result<(), KaigiRouteError> = Err(KaigiRouteError::Revoked);

#[tokio::test]
async fn the_highest_sequence_holds_and_survives_reopening() {
    let directory = secure_test_tempdir();
    let path = directory.path().join("revocations.norito");
    let grant = grant(0, NOW + HOUR);
    let store = Revocations::open(&path, RELAY, 4, NOW).expect("open");
    assert_eq!(store.admit(&grant, &ticket(&grant, 5, 1)), Ok(()));

    let mut follower = store.subscribe();
    assert!(store.apply(&grant, &revocation(&grant, 3, 0, vec![[5; 32]]), NOW));
    assert!(follower.has_changed().expect("live store"));
    assert_eq!(
        follower
            .borrow_and_update()
            .check(&grant, &ticket(&grant, 5, 1)),
        REVOKED
    );
    // An older and an equal one change nothing, and wake nobody.
    for sequence in [2, 3] {
        assert!(store.apply(&grant, &revocation(&grant, sequence, 9, Vec::new()), NOW));
    }
    assert!(!follower.has_changed().expect("live store"));
    assert_eq!(store.admit(&grant, &ticket(&grant, 5, 1)), REVOKED);
    assert_eq!(store.admit(&grant, &ticket(&grant, 6, 1)), Ok(()));
    let renewal = KaigiRouteTicketBodyV1 {
        renews: Some([5; 32]),
        ..ticket(&grant, 6, 1)
    };
    assert_eq!(store.admit(&grant, &renewal), REVOKED);
    store.ensure_durable().await.expect("write");
    drop((store, follower));

    let store = Revocations::open(&path, RELAY, 4, NOW).expect("reopen");
    assert_eq!(store.admit(&grant, &ticket(&grant, 5, 1)), REVOKED);
    assert!(store.apply(&grant, &revocation(&grant, 4, 7, Vec::new()), NOW));
    assert_eq!(store.admit(&grant, &ticket(&grant, 5, 6)), REVOKED);
    assert_eq!(store.admit(&grant, &ticket(&grant, 5, 7)), Ok(()));
}

#[test]
fn a_revocation_holds_for_one_issuer_at_one_hub() {
    let directory = secure_test_tempdir();
    let path = directory.path().join("revocations.norito");
    let own = grant(0, NOW + HOUR);
    let store = Revocations::open(&path, RELAY, 4, NOW).expect("open");
    let mut others = [own.clone(), own.clone(), grant(1, NOW + HOUR)];
    others[0].hub_public_key = public(9);
    others[1].issuer_public_key = public(9);
    for other in &others {
        assert!(store.apply(other, &revocation(other, 1, 9, Vec::new()), NOW));
        assert_eq!(store.admit(other, &ticket(other, 5, 1)), REVOKED);
        assert_eq!(store.admit(&own, &ticket(&own, 5, 1)), Ok(()));
    }
    assert_eq!(store.len(), others.len());
}

#[tokio::test]
async fn an_entry_lives_as_long_as_the_latest_grant() {
    let directory = secure_test_tempdir();
    let path = directory.path().join("revocations.norito");
    let store = Revocations::open(&path, RELAY, 4, NOW).expect("open");
    let (short, long) = (grant(0, NOW + 10), grant(0, NOW + 30));
    assert!(store.apply(&short, &revocation(&short, 1, 9, Vec::new()), NOW));
    // A session under a later grant of the channel keeps the entry.
    assert_eq!(store.admit(&long, &ticket(&long, 5, 1)), REVOKED);
    let trigger = grant(1, NOW + HOUR);
    assert!(store.apply(&trigger, &revocation(&trigger, 1, 9, Vec::new()), NOW + 29));
    assert_eq!(store.len(), 2);
    store.ensure_durable().await.expect("write");
    drop(store);

    let store = Revocations::open(&path, RELAY, 4, NOW + 30).expect("reopen");
    assert_eq!(store.len(), 1, "both grants have ended");
    // The ended grants stay refused even when the clock moves back.
    for ended in [&short, &long] {
        assert_eq!(
            store.admit(ended, &ticket(ended, 5, 99)),
            Err(KaigiRouteError::Expired)
        );
    }
    drop(store);
    let store = Revocations::open(&path, RELAY, 4, NOW).expect("reopen with an earlier clock");
    assert_eq!(
        store.admit(&long, &ticket(&long, 5, 99)),
        Err(KaigiRouteError::Expired)
    );
}

#[tokio::test]
async fn a_store_from_a_clock_far_ahead_is_not_opened() {
    let directory = secure_test_tempdir();
    let path = directory.path().join("revocations.norito");
    let grant = grant(0, NOW + HOUR);
    let store = Revocations::open(&path, RELAY, 4, NOW).expect("open");
    assert!(store.apply(&grant, &revocation(&grant, 1, 9, Vec::new()), NOW));
    store.ensure_durable().await.expect("write");
    drop(store);
    // Opened a day ahead, the store drops the entry and refuses every grant that ends by then.
    drop(Revocations::open(&path, RELAY, 4, NOW + 24 * HOUR).expect("a clock ahead"));

    let open = |now_ms| Revocations::open(&path, RELAY, 4, now_ms).map(drop);
    let refused = open(NOW).expect_err("grants that hold would count as ended");
    assert!(
        refused.to_string().contains("Kaigi revocation store"),
        "{refused}"
    );
    open(NOW + 24 * HOUR - 30_000).expect("an ordinary correction");
}

#[test]
fn a_full_store_keeps_what_it_has() {
    let directory = secure_test_tempdir();
    let path = directory.path().join("revocations.norito");
    let store = Revocations::open(&path, RELAY, 2, NOW).expect("open");
    let grants: Vec<_> = (0..3).map(|channel| grant(channel, NOW + HOUR)).collect();
    let apply =
        |grant, sequence, now| store.apply(grant, &revocation(grant, sequence, 9, Vec::new()), now);
    assert!(apply(&grants[0], 1, NOW) && apply(&grants[1], 1, NOW));
    assert!(!apply(&grants[2], 1, NOW), "a third channel");
    assert_eq!(store.admit(&grants[2], &ticket(&grants[2], 5, 1)), Ok(()));
    assert!(apply(&grants[0], 2, NOW), "a newer one of a known channel");
    assert_eq!(store.admit(&grants[1], &ticket(&grants[1], 5, 1)), REVOKED);
    let later = grant(2, NOW + 2 * HOUR);
    assert!(apply(&later, 1, NOW + HOUR), "expired entries make room");
}

/// No ticket outlives its longest lease, so a later one cannot be for a session that ended before.
#[tokio::test]
async fn named_sessions_make_room_once_their_tickets_have_ended() {
    const LEASE: u64 = KAIGI_ROUTE_SESSION_MAX_MS_V1;
    let directory = secure_test_tempdir();
    let path = directory.path().join("revocations.norito");
    let store = Revocations::open(&path, RELAY, 128, NOW).expect("open");
    let full = u16::try_from(REVOKED_SESSIONS_MAX / KAIGI_ROUTE_REVOKED_SESSIONS_MAX_V1)
        .expect("channel number");
    let apply = |channel, sequence, names, now| {
        let grant = grant(channel, NOW + HOUR);
        store.apply(&grant, &revocation(&grant, sequence, 4, names), now)
    };
    for channel in 0..full {
        assert!(apply(
            channel,
            1,
            sessions(KAIGI_ROUTE_REVOKED_SESSIONS_MAX_V1),
            NOW
        ));
    }
    assert!(!apply(full, 1, sessions(1), NOW + LEASE - 1), "no room");
    assert!(apply(full, 1, sessions(1), NOW + LEASE));
    assert_eq!(store.len(), usize::from(full) + 1);

    // What outlives the names: the lowest generation, and that an older revocation changes nothing.
    let first = grant(0, NOW + HOUR);
    let named = |expires_at_ms| KaigiRouteTicketBodyV1 {
        session_id: sessions(1)[0],
        expires_at_ms,
        ..ticket(&first, 0, 4)
    };
    assert_eq!(store.admit(&first, &ticket(&first, 5, 3)), REVOKED);
    assert!(apply(0, 1, sessions(1), NOW + LEASE));
    assert_eq!(store.admit(&first, &named(NOW + HOUR)), Ok(()));
    // If the clock was ahead, the tickets that were named still hold. They stay refused.
    let refused = Err(KaigiRouteError::Expired);
    assert_eq!(store.admit(&first, &named(NOW + LEASE)), refused);
    store.ensure_durable().await.expect("write");
    drop(store);
    let store = Revocations::open(&path, RELAY, 128, NOW + LEASE).expect("reopen");
    assert_eq!(store.admit(&first, &named(NOW + LEASE)), refused);
    assert_eq!(store.admit(&first, &ticket(&first, 5, 3)), REVOKED);
}

fn sessions(count: usize) -> Vec<Digest32> {
    (0..count)
        .map(|index| {
            let mut session = [0xEE; 32];
            session[..8].copy_from_slice(&index.to_be_bytes());
            session
        })
        .collect()
}

#[tokio::test]
async fn the_largest_store_fits_its_file() {
    let directory = secure_test_tempdir();
    let path = directory.path().join("revocations.norito");
    let capacity = crate::config::KaigiStreamRoutingConfig {
        revocation_store_capacity: 16_384,
        ..Default::default()
    };
    capacity.validate().expect("the largest capacity");
    let capacity = capacity.revocation_store_capacity;
    let store = Revocations::open(&path, RELAY, capacity, NOW).expect("open");
    let full = REVOKED_SESSIONS_MAX / KAIGI_ROUTE_REVOKED_SESSIONS_MAX_V1;
    let list = sessions(KAIGI_ROUTE_REVOKED_SESSIONS_MAX_V1);
    let first = grant(0, NOW + HOUR);
    let grant = |channel: usize| KaigiRouteGrantBodyV1 {
        channel_id: channel_id(u16::try_from(channel).expect("channel number")),
        ..first.clone()
    };
    for channel in 0..capacity {
        let grant = grant(channel);
        let list = if channel < full {
            list.clone()
        } else {
            Vec::new()
        };
        let revocation = revocation(&grant, 1, 0, list);
        assert!(
            channel > 0
                || revocation.encode_wire().expect("wire").len()
                    <= KAIGI_ROUTE_REVOCATION_MAX_BYTES_V1
        );
        assert!(store.apply(&grant, &revocation, NOW));
    }
    // No room for one more session, also not in a channel that is already here.
    let last = grant(capacity - 1);
    assert!(!store.apply(&last, &revocation(&last, 2, 0, sessions(1)), NOW));
    store.ensure_durable().await.expect("the snapshot fits");
    drop(store);
    let store = Revocations::open(&path, RELAY, capacity, NOW).expect("reopen");
    assert_eq!(store.len(), capacity);
    let revoked = KaigiRouteTicketBodyV1 {
        session_id: list[list.len() - 1],
        ..ticket(&grant(0), 5, 1)
    };
    assert_eq!(store.admit(&grant(0), &revoked), REVOKED);
    drop(store);
    let error = Revocations::open(&path, RELAY, capacity - 1, NOW).map(|_| ());
    assert!(error.is_err(), "a smaller capacity must not drop entries");
}

#[test]
fn the_file_belongs_to_one_relay_and_is_read_strictly() {
    let directory = secure_test_tempdir();
    let path = directory.path().join("revocations.norito");
    let open = |relay| Revocations::open(&path, relay, 4, NOW).map(|_| ());
    open(RELAY).expect("create");
    open([0x34; 32]).expect_err("another relay's file");
    let bytes = std::fs::read(&path).expect("read snapshot");
    std::fs::write(&path, [&bytes[..], &[0]].concat()).expect("append a byte");
    open(RELAY).expect_err("trailing bytes");
    std::fs::write(&path, &bytes).expect("restore");
    open(RELAY).expect("the unchanged file");

    let entry = |channel: u16| {
        let grant = grant(channel, NOW + HOUR);
        Entry {
            channel: Channel::of(&grant),
            expires_at_ms: NOW + HOUR,
            sessions_until_ms: NOW,
            revocation: revocation(&grant, 1, 0, Vec::new()),
        }
    };
    let snapshot = |version, entries| Snapshot {
        version,
        relay_id: RELAY,
        pruned_through_ms: 0,
        entries,
    };
    let mut misfiled = entry(0);
    misfiled.revocation = entry(1).revocation;
    let check = |snapshot| {
        load(
            &norito::encode_canonical(&snapshot).expect("encode"),
            &RELAY,
            4,
        )
        .map(|_| ())
    };
    check(snapshot(1, vec![entry(0), entry(1)])).expect("ordered entries");
    for broken in [
        snapshot(2, Vec::new()),
        snapshot(1, vec![entry(1), entry(0)]),
        snapshot(1, vec![entry(0), entry(0)]),
        snapshot(1, vec![misfiled]),
    ] {
        check(broken).expect_err("a snapshot this relay never wrote");
    }
}

#[tokio::test]
async fn a_failed_write_is_reported_until_one_succeeds() {
    let directory = secure_test_tempdir();
    let path = directory.path().join("revocations.norito");
    let store = Revocations::open(&path, RELAY, 4, NOW).expect("open");
    store.ensure_durable().await.expect("nothing to write");
    std::fs::remove_file(&path).expect("remove the published file");
    store
        .ensure_durable()
        .await
        .expect("still nothing to write");
    let grant = grant(0, NOW + HOUR);
    assert!(store.apply(&grant, &revocation(&grant, 1, 9, Vec::new()), NOW));
    for _ in 0..2 {
        store
            .ensure_durable()
            .await
            .expect_err("the file vanished under its owner");
    }
    assert_eq!(store.admit(&grant, &ticket(&grant, 5, 1)), REVOKED);
}
