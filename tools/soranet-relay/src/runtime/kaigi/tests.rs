//! The Kaigi exit route over real circuits and a real hub socket.
//!
//! Every wait is for the event itself: a record, the end of a stream, or the relay's own end.
mod world;

use super::{End, now_ms, within};
use crate::{
    config::{KAIGI_CIRCUIT_SESSIONS_MAX_V1, KaigiStreamRoutingConfig},
    runtime::tests::{circuit::Member, secure_test_tempdir},
};
use bytes::Bytes;
use futures_util::SinkExt as _;
use iroha_crypto::soranet::certificate::CapabilityToggle;
use iroha_data_model::soranet::kaigi_route::{
    KAIGI_ROUTE_FRAME_MAX_BYTES_V1, KAIGI_ROUTE_REVOKED_SESSIONS_MAX_V1, KaigiCircuitBindingV1,
    KaigiRouteCloseV1 as Close, KaigiRouteGrantBodyV1, KaigiRouteGrantV1, KaigiRouteOpenV1,
    KaigiRoutePathV1, KaigiRouteRecordKindV1 as Kind, KaigiRouteTicketV1,
};
use norito::json::Value;
use std::time::Duration;
use tokio::time::sleep;
use tokio_tungstenite::tungstenite::Message;
use world::{
    Answer, CHANNEL, HUB, STRANGER, TestHub, World, key, prove, public, soon, startup_error,
    ticket, write_record,
};

/// Bytes that show any loss, reordering or change.
fn payload(length: usize, seed: usize) -> Vec<u8> {
    (0..length)
        .map(|index| (index * 31 + index / 251 + seed * 17) as u8)
        .collect()
}

#[tokio::test]
async fn records_pass_unchanged_in_both_directions() {
    let mut world = World::start(|_| ()).await;
    let member = world.member().await;
    let ticket = world.ticket(|_| ());
    let (mut stream, mut peer) = world.join(&member, &ticket).await;
    let lengths = [1, 5, 1_000, KAIGI_ROUTE_FRAME_MAX_BYTES_V1, 2];
    for (seed, length) in lengths.into_iter().enumerate() {
        let (up, down) = (payload(length, seed), payload(length, seed + 100));
        stream.write(Kind::Frame, &up).await;
        assert_eq!(peer.read().await, Some((Kind::Frame, up)));
        peer.write(Kind::Frame, &down).await;
        assert_eq!(stream.record().await, (Kind::Frame, down));
    }
    stream.write(Kind::Close, &[Close::Left as u8]).await;
    assert_eq!(peer.closed().await, Close::Left);
    assert_eq!(stream.closed().await, Close::Left);

    let counters = world.stop().await;
    let bytes = lengths.iter().sum::<usize>() as u64;
    assert_eq!((counters.opened, counters.active), (1, 0));
    assert_eq!(counters.closed[Close::Left as usize], 1);
    assert_eq!(
        (counters.to_hub_bytes, counters.to_member_bytes),
        (bytes, bytes)
    );
    assert_eq!(counters.refused.iter().sum::<u64>(), 0);
}

#[tokio::test]
async fn a_credential_opens_only_the_route_it_was_signed_for() {
    let mut world = World::start(|_| ()).await;
    let member = world.member().await;
    let now = now_ms();
    let grant = world.grant.clone();
    let foreign = |edit: fn(&mut KaigiRouteGrantBodyV1), hub| {
        let mut body = grant.body.clone();
        edit(&mut body);
        KaigiRouteGrantV1::sign(body, &key(hub)).expect("foreign grant")
    };
    let elsewhere = foreign(|body| body.channel_id = [0x12; 32], HUB);
    let other_hub = foreign(|body| body.hub_public_key = public(STRANGER), STRANGER);
    // A grant for the attacker's own issuer key, which the hub never signed.
    let forged = {
        let mut body = grant.body.clone();
        body.issuer_public_key = public(STRANGER);
        KaigiRouteGrantV1 {
            body,
            signature: grant.signature,
        }
    };
    let good = |binding: &KaigiCircuitBindingV1| prove(&grant, &world.ticket(|_| ()), binding);

    type Credential<'a> = Box<dyn Fn(&KaigiCircuitBindingV1) -> KaigiRouteOpenV1 + 'a>;
    let cases: [(&str, Close, [u8; 32], Credential<'_>); 12] = [
        (
            "another relay",
            Close::Refused,
            CHANNEL,
            Box::new(|binding| {
                let ticket = world.ticket(|body| {
                    body.relay_id = public(STRANGER);
                    body.route_id = grant.route_id(&public(STRANGER)).expect("route");
                });
                prove(&grant, &ticket, binding)
            }),
        ),
        (
            "another channel in the route frame",
            Close::Refused,
            [0x12; 32],
            Box::new(good),
        ),
        (
            "another channel in the credential",
            Close::Refused,
            CHANNEL,
            Box::new(|binding| prove(&elsewhere, &ticket(&elsewhere, 2, |_| ()), binding)),
        ),
        (
            "another circuit",
            Close::Refused,
            CHANNEL,
            Box::new(|binding| {
                good(&KaigiCircuitBindingV1 {
                    transcript_hash: [0x33; 32],
                    ..*binding
                })
            }),
        ),
        (
            "another stream",
            Close::Refused,
            CHANNEL,
            Box::new(|binding| {
                good(&KaigiCircuitBindingV1 {
                    path: match binding.path {
                        KaigiRoutePathV1::Stream(id) => KaigiRoutePathV1::Stream(id + 4),
                        _ => unreachable!(),
                    },
                    ..*binding
                })
            }),
        ),
        (
            "a strict exit with the same identifier as the stream",
            Close::Refused,
            CHANNEL,
            Box::new(|binding| {
                let KaigiRoutePathV1::Stream(id) = binding.path else {
                    unreachable!()
                };
                good(&KaigiCircuitBindingV1 {
                    path: KaigiRoutePathV1::StrictExit(id),
                    ..*binding
                })
            }),
        ),
        (
            "a ticket the issuer did not sign",
            Close::Refused,
            CHANNEL,
            Box::new(|binding| {
                let ticket = KaigiRouteTicketV1 {
                    signature: world.ticket(|_| ()).signature,
                    ..world.ticket(|_| ())
                };
                prove(&grant, &ticket, binding)
            }),
        ),
        (
            "an issuer the hub did not admit",
            Close::Refused,
            CHANNEL,
            Box::new(|binding| prove(&forged, &ticket(&forged, STRANGER, |_| ()), binding)),
        ),
        (
            "a hub the operator did not configure",
            Close::Refused,
            CHANNEL,
            Box::new(|binding| prove(&other_hub, &ticket(&other_hub, 2, |_| ()), binding)),
        ),
        (
            "a renewal without a session",
            Close::Refused,
            CHANNEL,
            Box::new(|binding| {
                let ticket = world.ticket(|body| body.renews = Some([0x44; 32]));
                prove(&grant, &ticket, binding)
            }),
        ),
        (
            "an open window that has passed",
            Close::Expired,
            CHANNEL,
            Box::new(|binding| {
                let ticket = world.ticket(|body| {
                    body.valid_after_ms = now - 100_000;
                    body.open_before_ms = now - 1;
                    body.expires_at_ms = now + 600_000;
                });
                prove(&grant, &ticket, binding)
            }),
        ),
        (
            "an open window that has not begun",
            Close::Expired,
            CHANNEL,
            Box::new(|binding| {
                let ticket = world.ticket(|body| {
                    body.valid_after_ms = now + 700_000;
                    body.open_before_ms = now + 750_000;
                });
                prove(&grant, &ticket, binding)
            }),
        ),
    ];
    let refused = cases.len() as u64;
    for (name, code, channel_id, credential) in &cases {
        let mut stream = member.stream().await;
        let open = credential(&stream.binding);
        stream.open(channel_id, &open).await;
        assert_eq!(stream.closed().await, *code, "{name}");
    }
    drop(cases);

    // Bytes that are no credential, and a record that cannot come first.
    let mut stream = member.stream().await;
    stream.route(&CHANNEL).await;
    stream.write(Kind::Open, b"no credential").await;
    assert_eq!(stream.closed().await, Close::Refused);
    let mut stream = member.stream().await;
    stream.route(&CHANNEL).await;
    stream.write(Kind::Frame, b"early").await;
    assert_eq!(stream.closed().await, Close::Refused);

    assert_eq!(world.hub.dials(), 0, "nothing was forwarded");
    let ticket = world.ticket(|_| ());
    let (_stream, _peer) = world.join(&member, &ticket).await;
    let counters = world.stop().await;
    assert_eq!(counters.opened, 1);
    assert_eq!(counters.refused.iter().sum::<u64>(), refused + 2);
    assert_eq!(counters.refused[Close::Expired as usize], 2);
}

#[tokio::test]
async fn a_ticket_opens_one_route_even_after_a_restart() {
    let mut world = World::start(|_| ()).await;
    let member = world.member().await;
    let spent = world.ticket(|_| ());
    let (mut stream, mut peer) = world.join(&member, &spent).await;
    assert_eq!(
        world.open(&member, &spent).await.closed().await,
        Close::Refused,
        "on the same circuit"
    );
    let second = world.member().await;
    assert_eq!(
        world.open(&second, &spent).await.closed().await,
        Close::Refused,
        "on another circuit"
    );
    // The live route does not notice.
    stream.write(Kind::Frame, b"still here").await;
    assert_eq!(
        peer.read().await,
        Some((Kind::Frame, b"still here".to_vec()))
    );

    world.restart().await;
    let member = world.member().await;
    assert_eq!(
        world.open(&member, &spent).await.closed().await,
        Close::Refused,
        "after a restart"
    );
    assert_eq!(world.hub.dials(), 1);
    let fresh = world.ticket(|_| ());
    world.join(&member, &fresh).await;
}

/// Present a ticket that the relay had no room for until the place that was given up is free.
async fn opens_once_there_is_room(world: &mut World, member: &Member, ticket: &KaigiRouteTicketV1) {
    loop {
        let mut stream = world.open(member, ticket).await;
        let (kind, body) = tokio::select! {
            record = stream.record() => record,
            mut peer = world.hub.accept() => {
                peer.admit().await;
                stream.accepted(&ticket.body.session_id).await;
                return;
            }
        };
        assert_eq!((kind, body), (Kind::Close, vec![Close::Busy as u8]));
    }
}

#[tokio::test]
async fn one_call_cannot_keep_another_from_opening() {
    // Any call gets half of the ledger and half of the places.
    for by_ledger in [true, false] {
        let mut world = World::start(|route| {
            if by_ledger {
                route.replay_store_capacity = 2;
            } else {
                route.max_sessions = 2;
            }
        })
        .await;
        let member = world.member().await;
        let first = world.ticket(|_| ());
        let (mut stream, _peer) = world.join(&member, &first).await;
        let refused = world.ticket(|_| ());
        assert_eq!(
            world.open(&member, &refused).await.closed().await,
            Close::Busy
        );
        assert_eq!(world.hub.dials(), 1, "the relay dialed for a full channel");

        let mut body = world.grant.body.clone();
        body.channel_id = [0x12; 32];
        let another = KaigiRouteGrantV1::sign(body, &key(HUB)).expect("another call");
        let grant = std::mem::replace(&mut world.grant, another);
        let ticket = world.ticket(|_| ());
        let (mut other, mut peer) = world.join(&member, &ticket).await;
        other.write(Kind::Frame, b"other call").await;
        assert_eq!(
            peer.read().await,
            Some((Kind::Frame, b"other call".to_vec()))
        );

        if !by_ledger {
            // A route that ends gives its place back to its own call. The other call keeps its own.
            world.grant = grant;
            stream.write(Kind::Close, &[Close::Left as u8]).await;
            assert_eq!(stream.closed().await, Close::Left);
            opens_once_there_is_room(&mut world, &member, &refused).await;
        }
    }
}

#[tokio::test]
async fn a_ticket_is_spent_even_when_the_hub_cannot_be_reached() {
    let mut world = World::with_hub(Answer::Reject(http("403 Forbidden", "")), |_| ()).await;
    let member = world.member().await;
    let ticket = world.ticket(|_| ());
    assert_eq!(
        world.open(&member, &ticket).await.closed().await,
        Close::Unavailable
    );
    assert_eq!(
        world.open(&member, &ticket).await.closed().await,
        Close::Refused
    );
    assert_eq!(world.hub.dials(), 1);
    let counters = world.stop().await;
    assert_eq!((counters.opened, counters.active), (1, 0));
    assert_eq!(counters.closed[Close::Unavailable as usize], 1);
}

#[cfg(unix)]
#[tokio::test]
async fn a_route_without_a_durable_record_never_opens() {
    use std::os::unix::fs::DirBuilderExt as _;
    let mut world = World::start(|_| ()).await;
    let spool = world.path().join("spool");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&spool)
        .expect("compliance spool");
    world
        .restart_with(|config| {
            let log = config.compliance.as_mut().expect("compliance log");
            log.pipeline_spool_dir = Some(spool.clone());
        })
        .await;
    let member = world.member().await;
    let first = world.ticket(|_| ());
    let (mut stream, mut peer) = world.join(&member, &first).await;
    // A route is open, so every record so far is on disk and none can come back to the spool.
    std::fs::remove_dir_all(&spool).expect("remove the spool");

    let ticket = world.ticket(|_| ());
    assert_eq!(
        world.open(&member, &ticket).await.closed().await,
        Close::Unavailable
    );
    assert_eq!(
        world.hub.dials(),
        1,
        "the first route alone reached the hub"
    );
    // The route with a record goes on.
    stream.write(Kind::Frame, b"still here").await;
    assert_eq!(
        peer.read().await,
        Some((Kind::Frame, b"still here".to_vec()))
    );
    let counters = world.stop().await;
    assert_eq!((counters.opened, counters.active), (1, 0));
    assert_eq!(counters.refused[Close::Unavailable as usize], 1);

    // The refusal cost the ticket.
    world.restart().await;
    let member = world.member().await;
    assert_eq!(
        world.open(&member, &ticket).await.closed().await,
        Close::Refused
    );
    assert_eq!(world.hub.dials(), 1);
}

#[tokio::test]
async fn a_disk_that_never_answers_does_not_hold_a_route() {
    let stuck = std::future::pending::<Result<(), End>>();
    assert_eq!(
        within(Duration::from_millis(1), End::STORE, stuck).await,
        Err(End::STORE)
    );
    let minute = Duration::from_secs(60);
    assert_eq!(within(minute, End::STORE, async { Ok(7) }).await, Ok(7));
    let failed = async { Err::<(), _>(End::BUSY) };
    assert_eq!(within(minute, End::STORE, failed).await, Err(End::BUSY));
}

#[tokio::test]
async fn a_revocation_ends_live_routes_and_refuses_later_ones() {
    let mut world = World::start(|_| ()).await;
    let (issuer, guest) = (world.member().await, world.member().await);
    let own = world.ticket(|_| ());
    let (mut issuer_stream, mut issuer_peer) = world.join(&issuer, &own).await;
    let live = world.ticket(|_| ());
    let (mut guest_stream, mut guest_peer) = world.join(&guest, &live).await;
    let unused = world.ticket(|_| ());

    let revocation = world.revocation(7, 0, vec![live.body.session_id, unused.body.session_id]);
    let wire = revocation.encode_wire().expect("revocation");
    issuer_stream.write(Kind::Revocation, &wire).await;
    assert_eq!(guest_stream.closed().await, Close::Revoked);
    assert_eq!(guest_peer.closed().await, Close::Revoked);
    assert_eq!(issuer_peer.read().await, Some((Kind::Revocation, wire)));
    let dials = world.hub.dials();
    assert_eq!(
        world.open(&guest, &unused).await.closed().await,
        Close::Revoked
    );

    // An older one cannot take it back. The frame behind it proves that the relay has seen it.
    let older = world.revocation(6, 0, Vec::new());
    let wire = older.encode_wire().expect("revocation");
    issuer_stream.write(Kind::Revocation, &wire).await;
    issuer_stream.write(Kind::Frame, b"after").await;
    assert_eq!(issuer_peer.read().await, Some((Kind::Revocation, wire)));
    assert_eq!(
        issuer_peer.read().await,
        Some((Kind::Frame, b"after".to_vec()))
    );
    assert_eq!(
        world.open(&guest, &unused).await.closed().await,
        Close::Revoked
    );

    world.restart().await;
    let guest = world.member().await;
    assert_eq!(
        world.open(&guest, &unused).await.closed().await,
        Close::Revoked,
        "after a restart"
    );
    assert_eq!(world.hub.dials(), dials, "refused before any dial");
    let other = world.ticket(|_| ());
    world.join(&guest, &other).await;
}

#[tokio::test]
async fn the_largest_revocation_passes_in_both_directions() {
    let mut world = World::start(|_| ()).await;
    let member = world.member().await;
    let own = world.ticket(|_| ());
    let (mut issuer_stream, mut issuer_peer) = world.join(&member, &own).await;
    for (sequence, from_hub) in [(1, false), (2, true)] {
        let guest = world.ticket(|_| ());
        let (mut guest_stream, _guest_peer) = world.join(&member, &guest).await;
        let others = (1..KAIGI_ROUTE_REVOKED_SESSIONS_MAX_V1).map(|index| {
            let mut session = [0xEE; 32];
            session[..8].copy_from_slice(&(index as u64).to_be_bytes());
            session
        });
        let revocation =
            world.revocation(sequence, 0, others.chain([guest.body.session_id]).collect());
        let wire = revocation.encode_wire().expect("revocation");
        assert!(wire.len() > KAIGI_ROUTE_FRAME_MAX_BYTES_V1);
        if from_hub {
            issuer_peer.write(Kind::Revocation, &wire).await;
        } else {
            issuer_stream.write(Kind::Revocation, &wire).await;
            assert_eq!(issuer_peer.read().await, Some((Kind::Revocation, wire)));
        }
        assert_eq!(guest_stream.closed().await, Close::Revoked);
    }
    // The routes that carried them are still open.
    issuer_stream.write(Kind::Frame, b"after").await;
    assert_eq!(
        issuer_peer.read().await,
        Some((Kind::Frame, b"after".to_vec()))
    );
}

#[tokio::test]
async fn a_revoked_generation_ends_with_its_issuer_and_a_foreign_revocation_does_nothing() {
    let mut world = World::start(|_| ()).await;
    let member = world.member().await;
    let removed = world.ticket(|body| body.generation = 4);
    let (mut removed_stream, _removed_peer) = world.join(&member, &removed).await;
    let kept = world.ticket(|body| body.generation = 5);
    let (mut kept_stream, mut kept_peer) = world.join(&member, &kept).await;

    // Signed by a member who is not the issuer: the sender loses its own route.
    let mut forged = world.revocation(9, 6, Vec::new());
    forged.signature[0] ^= 1;
    let liar = world.ticket(|_| ());
    let (mut liar_stream, mut liar_peer) = world.join(&member, &liar).await;
    liar_stream
        .write(Kind::Revocation, &forged.encode_wire().expect("revocation"))
        .await;
    assert_eq!(liar_stream.closed().await, Close::Refused);
    assert_eq!(liar_peer.closed().await, Close::Refused);

    let revocation = world.revocation(1, 5, Vec::new());
    kept_stream
        .write(
            Kind::Revocation,
            &revocation.encode_wire().expect("revocation"),
        )
        .await;
    assert_eq!(removed_stream.closed().await, Close::Revoked);
    assert_eq!(
        kept_peer.read().await.map(|record| record.0),
        Some(Kind::Revocation)
    );
    kept_stream.write(Kind::Frame, b"kept").await;
    assert_eq!(
        kept_peer.read().await,
        Some((Kind::Frame, b"kept".to_vec()))
    );
}

#[tokio::test]
async fn a_revocation_from_the_hub_is_kept_by_the_relay() {
    let mut world = World::start(|_| ()).await;
    let member = world.member().await;
    let live = world.ticket(|_| ());
    let (mut live_stream, _live_peer) = world.join(&member, &live).await;
    let next = world.ticket(|_| ());
    let mut stream = world.open(&member, &next).await;
    let mut peer = world.hub.accept().await;
    let nonce = peer.challenge().await;
    peer.request(&nonce).await;
    // The hub answers the opening with the revocation that forbids it.
    let revocation = world.revocation(1, 0, vec![live.body.session_id, next.body.session_id]);
    peer.write(
        Kind::Revocation,
        &revocation.encode_wire().expect("revocation"),
    )
    .await;
    assert_eq!(stream.closed().await, Close::Revoked);
    assert_eq!(live_stream.closed().await, Close::Revoked);

    world.restart().await;
    let member = world.member().await;
    let renewed = world.ticket(|body| body.session_id = next.body.session_id);
    assert_eq!(
        world.open(&member, &renewed).await.closed().await,
        Close::Revoked
    );
}

#[tokio::test]
async fn a_renewal_brings_a_new_budget_and_lease() {
    let mut world = World::start(|_| ()).await;
    let member = world.member().await;
    let mut ticket = world.ticket(|body| body.max_bytes = 10);
    let mut stream = world.open(&member, &ticket).await;
    let mut peer = world.hub.accept().await;
    let mut nonce = peer.challenge().await;
    peer.request(&nonce).await;
    peer.write(Kind::Accepted, &ticket.body.session_id).await;
    stream.accepted(&ticket.body.session_id).await;

    for round in 0..3 {
        let spent = payload(10, round);
        stream.write(Kind::Frame, &spent).await;
        assert_eq!(peer.read().await, Some((Kind::Frame, spent)));
        let renewal = world.ticket(|body| {
            body.max_bytes = 10;
            body.renews = Some(ticket.body.session_id);
        });
        let open = prove(&world.grant, &renewal, &stream.binding);
        stream
            .write(Kind::Open, &open.encode_wire().expect("renewal"))
            .await;
        assert_eq!(peer.request(&nonce).await.ticket, renewal);
        nonce = peer.challenge().await;
        peer.write(Kind::Accepted, &renewal.body.session_id).await;
        stream.accepted(&renewal.body.session_id).await;
        ticket = renewal;
    }
    stream.write(Kind::Frame, &payload(10, 9)).await;
    assert_eq!(peer.read().await, Some((Kind::Frame, payload(10, 9))));
    stream.write(Kind::Frame, b"x").await;
    assert_eq!(stream.closed().await, Close::Budget);
    let counters = world.stop().await;
    assert_eq!((counters.opened, counters.renewed), (1, 3));
    assert_eq!(world.hub.dials(), 1, "a renewal needs no new socket");
}

#[tokio::test]
async fn a_renewal_that_does_not_continue_its_own_route_ends_it() {
    let mut world = World::start(|route| {
        route.max_sessions_per_circuit = KAIGI_CIRCUIT_SESSIONS_MAX_V1;
    })
    .await;
    let member = world.member().await;
    let neighbour = world.ticket(|_| ());
    let (mut neighbour_stream, mut neighbour_peer) = world.join(&member, &neighbour).await;
    let stranger = public(STRANGER);
    for case in 0..4 {
        let ticket = world.ticket(|_| ());
        let (mut stream, mut peer) = world.join(&member, &ticket).await;
        let own = Some(ticket.body.session_id);
        let open = match case {
            // Another live session.
            0 => {
                let renewal = world.ticket(|body| body.renews = Some(neighbour.body.session_id));
                prove(&world.grant, &renewal, &stream.binding)
            }
            // A second opening on a live stream.
            1 => prove(&world.grant, &world.ticket(|_| ()), &stream.binding),
            // Another holder, who proves its own key.
            2 => {
                let renewal = world.ticket(|body| {
                    body.renews = own;
                    body.holder_public_key = stranger;
                });
                KaigiRouteOpenV1::sign(
                    world.grant.clone(),
                    renewal,
                    &stream.binding,
                    &key(STRANGER),
                )
                .expect("proof")
            }
            // A proof for another stream.
            _ => {
                let renewal = world.ticket(|body| body.renews = own);
                prove(&world.grant, &renewal, &neighbour_stream.binding)
            }
        };
        stream
            .write(Kind::Open, &open.encode_wire().expect("renewal"))
            .await;
        assert_eq!(stream.closed().await, Close::Refused, "case {case}");
        assert_eq!(peer.closed().await, Close::Refused, "case {case}");
    }
    neighbour_stream.write(Kind::Frame, b"untouched").await;
    assert_eq!(
        neighbour_peer.read().await,
        Some((Kind::Frame, b"untouched".to_vec()))
    );
}

#[tokio::test]
async fn a_renewal_ticket_is_spent_once_too() {
    let mut world = World::start(|_| ()).await;
    let member = world.member().await;
    let first = world.ticket(|_| ());
    let (mut stream, mut peer) = world.join(&member, &first).await;
    let renewal = world.ticket(|body| body.renews = Some(first.body.session_id));
    let open = prove(&world.grant, &renewal, &stream.binding)
        .encode_wire()
        .expect("renewal");
    stream.write(Kind::Open, &open).await;
    let (kind, _) = peer.read().await.expect("the relay's request");
    assert_eq!(kind, Kind::HubOpen);
    peer.challenge().await;
    peer.write(Kind::Accepted, &renewal.body.session_id).await;
    stream.accepted(&renewal.body.session_id).await;
    stream.write(Kind::Open, &open).await;
    assert_eq!(stream.closed().await, Close::Refused);
}

#[tokio::test]
async fn the_byte_budget_counts_both_directions() {
    let mut world = World::start(|_| ()).await;
    let member = world.member().await;
    let ticket = world.ticket(|body| body.max_bytes = 100);
    let (mut stream, mut peer) = world.join(&member, &ticket).await;
    stream.write(Kind::Frame, &payload(60, 0)).await;
    assert_eq!(peer.read().await, Some((Kind::Frame, payload(60, 0))));
    peer.write(Kind::Frame, &payload(40, 1)).await;
    assert_eq!(stream.record().await, (Kind::Frame, payload(40, 1)));
    peer.write(Kind::Frame, b"x").await;
    assert_eq!(stream.closed().await, Close::Budget);
    assert_eq!(peer.closed().await, Close::Budget);
}

#[tokio::test]
async fn a_route_ends_with_its_lease() {
    let mut world = World::start(|_| ()).await;
    let member = world.member().await;
    let ticket = world.ticket(|body| {
        body.expires_at_ms = now_ms() + 8_000;
        body.open_before_ms = body.expires_at_ms;
    });
    let expires_at_ms = ticket.body.expires_at_ms;
    let (mut stream, mut peer) = world.join(&member, &ticket).await;
    stream.write(Kind::Frame, b"in time").await;
    assert_eq!(peer.read().await, Some((Kind::Frame, b"in time".to_vec())));
    assert_eq!(stream.closed().await, Close::Expired);
    assert!(now_ms() >= expires_at_ms, "the lease was cut short");
    assert_eq!(peer.closed().await, Close::Expired);
}

#[tokio::test]
async fn a_route_that_stands_still_ends() {
    let mut world = World::start(|route| route.idle_timeout_millis = 4_000).await;
    let member = world.member().await;
    let ticket = world.ticket(|_| ());
    let (mut stream, mut peer) = world.join(&member, &ticket).await;
    assert_eq!(stream.closed().await, Close::Expired);
    assert_eq!(peer.closed().await, Close::Expired);

    // A hub that stops reading.
    let ticket = world.ticket(|_| ());
    let (mut stream, _peer) = world.join(&member, &ticket).await;
    let frame = payload(KAIGI_ROUTE_FRAME_MAX_BYTES_V1, 0);
    soon(async {
        while write_record(&mut stream.send, Kind::Frame, &frame)
            .await
            .is_ok()
        {}
    })
    .await;
    assert_eq!(stream.closed().await, Close::Unavailable);

    // A member that stops reading. It cannot be told, so its stream is reset.
    let ticket = world.ticket(|_| ());
    let (mut stream, mut peer) = world.join(&member, &ticket).await;
    let sender = tokio::spawn(async move {
        let mut message = vec![Kind::Frame as u8];
        message.extend(payload(KAIGI_ROUTE_FRAME_MAX_BYTES_V1, 0));
        let message = Message::Binary(message.into());
        while peer.socket.send(message.clone()).await.is_ok() {}
    });
    soon(sender).await.expect("the relay left the hub");
    while let Ok(record) = stream.read().await {
        assert_eq!(record.expect("no orderly end").0, Kind::Frame);
    }
    let counters = world.stop().await;
    assert_eq!(counters.closed[Close::Expired as usize], 1);
    assert_eq!(counters.closed[Close::Unavailable as usize], 1);
    assert_eq!(counters.closed[Close::Slow as usize], 1);
}

/// The machine of a hub can vanish without a word. This takes the 45 seconds of the protocol.
#[tokio::test]
async fn a_hub_that_falls_silent_is_given_up() {
    let mut world = World::start(|_| ()).await;
    let member = world.member().await;
    let ticket = world.ticket(|_| ());
    let (mut quiet, mut pinging) = world.join(&member, &ticket).await;
    let ticket = world.ticket(|_| ());
    let (mut deaf, _silent) = world.join(&member, &ticket).await;
    let pings = async {
        for _ in 0..20 {
            let ping = Message::Ping(Bytes::new());
            pinging.socket.send(ping).await.expect("a live route");
            sleep(Duration::from_secs(5)).await;
        }
    };
    let code = tokio::select! {
        code = deaf.closed() => code,
        () = pings => panic!("the relay waits for a silent hub"),
    };
    assert_eq!(code, Close::Unavailable);
    quiet.write(Kind::Frame, b"still here").await;
    assert_eq!(
        pinging.read().await,
        Some((Kind::Frame, b"still here".to_vec()))
    );
}

fn http(status: &str, headers: &str) -> String {
    format!("HTTP/1.1 {status}\r\n{headers}content-length: 0\r\nconnection: close\r\n\r\n")
}

#[tokio::test]
async fn a_relay_never_follows_a_redirect() {
    let directory = secure_test_tempdir();
    let target = TestHub::start(directory.path(), "target", Answer::Serve).await;
    let redirect = http(
        "307 Temporary Redirect",
        &format!("location: {}\r\n", target.url()),
    );
    let world = World::with_hub(Answer::Reject(redirect), |_| ()).await;
    let member = world.member().await;
    let mut stream = world.open(&member, &world.ticket(|_| ())).await;
    assert_eq!(stream.closed().await, Close::Unavailable);
    assert_eq!((world.hub.dials(), target.dials()), (1, 0));
}

#[tokio::test]
async fn a_hub_that_cannot_be_reached_makes_the_route_unavailable() {
    // Nobody listens.
    let free = std::net::TcpListener::bind("127.0.0.1:0").expect("free port");
    let address = free.local_addr().expect("address");
    drop(free);
    let world = World::start(|route| route.hubs[0].ws_url = format!("wss://{address}/")).await;
    let member = world.member().await;
    let mut stream = world.open(&member, &world.ticket(|_| ())).await;
    assert_eq!(stream.closed().await, Close::Unavailable);
    assert_eq!(world.hub.dials(), 0);

    // The certificate comes from another authority than the pinned one.
    let directory = secure_test_tempdir();
    let other = TestHub::start(directory.path(), "other", Answer::Serve).await;
    let anchor = other.config().trust_anchor_path;
    let world = World::start(|route| route.hubs[0].trust_anchor_path = anchor).await;
    let member = world.member().await;
    let mut stream = world.open(&member, &world.ticket(|_| ())).await;
    assert_eq!(stream.closed().await, Close::Unavailable);

    // The hub never completes the WebSocket handshake.
    let world = World::with_hub(Answer::Silent, |route| route.connect_timeout_millis = 1_000).await;
    let member = world.member().await;
    let mut stream = world.open(&member, &world.ticket(|_| ())).await;
    assert_eq!(stream.closed().await, Close::Unavailable);
}

#[tokio::test]
async fn hub_close_proofs_are_forwarded_once_only_on_their_original_route() {
    use iroha_data_model::soranet::kaigi_route::KaigiHubCloseV1;

    let mut world = World::start(|_| ()).await;
    let member = world.member().await;
    let ticket = world.ticket(|_| ());
    let (mut stream, mut peer) = world.join(&member, &ticket).await;
    let proof = KaigiHubCloseV1::sign(
        &ticket.digest().expect("opening"),
        [7; 32],
        Close::Slow,
        &key(HUB),
    )
    .expect("signed close")
    .encode_wire()
    .expect("encoded");
    peer.write(Kind::HubClose, &proof).await;
    assert_eq!(stream.record().await, (Kind::HubClose, proof.clone()));
    assert!(stream.read().await.expect("finished").is_none());
    assert_eq!(peer.closed().await, Close::Slow);
    let other = world.ticket(|_| ());
    let (mut stream, mut peer) = world.join(&member, &other).await;
    peer.write(Kind::HubClose, &proof).await;
    assert_eq!(stream.closed().await, Close::Unavailable);
    assert_eq!(peer.closed().await, Close::Unavailable);
    let counters = world.stop().await;
    assert_eq!(
        (counters.active, counters.closed[Close::Slow as usize]),
        (0, 1)
    );
}

#[tokio::test]
async fn a_hub_ends_a_route_and_its_faults_end_it_too() {
    // An ended route keeps its place until the hub has left, so allow for a slow machine.
    let mut world = World::start(|route| {
        route.max_sessions_per_circuit = KAIGI_CIRCUIT_SESSIONS_MAX_V1;
    })
    .await;
    let member = world.member().await;
    // Every code a hub sends reaches the member, before and after admission.
    for code in 0..8 {
        let code = Close::from_u8(code).expect("close code");
        let mut stream = world.open(&member, &world.ticket(|_| ())).await;
        let mut peer = world.hub.accept().await;
        let nonce = peer.challenge().await;
        peer.request(&nonce).await;
        peer.write(Kind::Close, &[code as u8]).await;
        assert_eq!(stream.closed().await, code);
    }
    let ticket = world.ticket(|_| ());
    let (mut stream, mut peer) = world.join(&member, &ticket).await;
    peer.write(Kind::Close, &[Close::Busy as u8]).await;
    assert_eq!(stream.closed().await, Close::Busy);

    for case in 0..5 {
        let mut stream = world.open(&member, &world.ticket(|_| ())).await;
        let mut peer = world.hub.accept().await;
        match case {
            // Media before admission.
            0 => peer.write(Kind::Frame, b"early").await,
            // Admission of a session nobody asked for.
            1 => {
                let nonce = peer.challenge().await;
                peer.request(&nonce).await;
                peer.write(Kind::Accepted, &[0x55; 32]).await;
            }
            // Admission before the request.
            2 => peer.write(Kind::Accepted, &[0x55; 32]).await,
            // A kind that only relays send.
            3 => peer.write(Kind::HubOpen, b"x").await,
            _ => drop(peer),
        }
        assert_eq!(stream.closed().await, Close::Unavailable, "case {case}");
    }
}

#[tokio::test]
async fn a_hub_that_never_admits_is_given_up() {
    let mut world = World::start(|route| route.handshake_timeout_millis = 4_000).await;
    let member = world.member().await;
    let mut stream = world.open(&member, &world.ticket(|_| ())).await;
    let mut peer = world.hub.accept().await;
    let nonce = peer.challenge().await;
    peer.request(&nonce).await;
    assert_eq!(stream.closed().await, Close::Unavailable);
    // A member that never presents a credential holds no place either.
    let mut stream = member.stream().await;
    stream.route(&CHANNEL).await;
    assert_eq!(stream.closed().await, Close::Expired);
}

#[tokio::test]
async fn a_stalled_hub_stops_its_member_and_nobody_else() {
    const FRAMES: usize = 128;
    let mut world = World::start(|_| ()).await;
    let member = world.member().await;
    let slow = world.ticket(|_| ());
    let (mut slow_stream, mut slow_peer) = world.join(&member, &slow).await;
    let fast = world.ticket(|_| ());
    let (mut fast_stream, mut fast_peer) = world.join(&member, &fast).await;

    // The slow hub reads nothing while its member sends eight megabytes.
    let writer = tokio::spawn(async move {
        for frame in 0..FRAMES {
            let body = payload(KAIGI_ROUTE_FRAME_MAX_BYTES_V1, frame);
            write_record(&mut slow_stream.send, Kind::Frame, &body)
                .await
                .expect("send frame");
        }
        slow_stream
    });
    for round in 0..200 {
        let body = payload(1_000, round);
        fast_stream.write(Kind::Frame, &body).await;
        assert_eq!(fast_peer.read().await, Some((Kind::Frame, body.clone())));
        fast_peer.write(Kind::Frame, &body).await;
        assert_eq!(fast_stream.record().await, (Kind::Frame, body));
    }
    // What the relay took from the slow member fits its one record, the socket buffers of both
    // ends and nothing else.
    let taken = world.counters().to_hub_bytes - 200 * 1_000;
    assert!(taken < 2 * 1_024 * 1_024, "the relay queued {taken} bytes");
    assert!(!writer.is_finished());

    for frame in 0..FRAMES {
        let expected = payload(KAIGI_ROUTE_FRAME_MAX_BYTES_V1, frame);
        let (kind, body) = slow_peer.read().await.expect("frame");
        assert!(
            kind == Kind::Frame && body == expected,
            "frame {frame} changed"
        );
    }
    let mut slow_stream = soon(writer).await.expect("writer");
    slow_peer.write(Kind::Frame, b"answer").await;
    assert_eq!(
        slow_stream.record().await,
        (Kind::Frame, b"answer".to_vec())
    );
}

#[tokio::test]
async fn closing_the_circuit_ends_every_route_on_it() {
    let mut world = World::start(|_| ()).await;
    let (leaver, stayer) = (world.member().await, world.member().await);
    let mut peers = Vec::new();
    for _ in 0..3 {
        let ticket = world.ticket(|_| ());
        peers.push(world.join(&leaver, &ticket).await);
    }
    let ticket = world.ticket(|_| ());
    let (mut stream, mut peer) = world.join(&stayer, &ticket).await;
    leaver.connection.close(0_u32.into(), b"gone");
    for (_, peer) in &mut peers {
        // A close record may come first, depending on what the route saw first.
        while peer.read().await.is_some() {}
    }
    stream.write(Kind::Frame, b"here").await;
    assert_eq!(peer.read().await, Some((Kind::Frame, b"here".to_vec())));
    let counters = world.stop().await;
    assert_eq!((counters.opened, counters.active), (4, 0));
}

#[tokio::test]
async fn a_relay_that_stops_lets_an_open_route_finish() {
    let mut world = World::start(|_| ()).await;
    world
        .restart_with(|config| config.shutdown.drain_timeout_millis = 600_000)
        .await;
    let member = world.member().await;
    let ticket = world.ticket(|_| ());
    let (mut stream, mut peer) = world.join(&member, &ticket).await;
    let (counters, ()) = tokio::join!(world.stop(), async {
        stream.write(Kind::Frame, b"last words").await;
        assert_eq!(
            peer.read().await,
            Some((Kind::Frame, b"last words".to_vec()))
        );
        stream.write(Kind::Close, &[Close::Left as u8]).await;
        assert_eq!(peer.closed().await, Close::Left);
        assert_eq!(stream.closed().await, Close::Left);
    });
    assert_eq!((counters.opened, counters.active), (1, 0));
    assert_eq!(counters.closed[Close::Left as usize], 1);
}

#[tokio::test]
async fn a_full_relay_refuses_without_spending_the_ticket() {
    for per_circuit in [true, false] {
        let mut world = World::start(|route| {
            if per_circuit {
                route.max_sessions_per_circuit = 1;
            } else {
                route.max_sessions = 1;
            }
        })
        .await;
        let first = world.member().await;
        let second = if per_circuit {
            None
        } else {
            Some(world.member().await)
        };
        let second = second.as_ref().unwrap_or(&first);
        let ticket = world.ticket(|_| ());
        let (mut stream, _peer) = world.join(&first, &ticket).await;
        let waiting = world.ticket(|_| ());
        assert_eq!(
            world.open(second, &waiting).await.closed().await,
            Close::Busy
        );
        stream.write(Kind::Close, &[Close::Left as u8]).await;
        assert_eq!(stream.closed().await, Close::Left);
        opens_once_there_is_room(&mut world, second, &waiting).await;
    }
}

#[tokio::test]
async fn a_relay_without_hubs_refuses_every_route() {
    let mut world = World::start(|route| route.hubs.clear()).await;
    let member = world.member().await;
    let mut stream = member.stream().await;
    stream.route(&CHANNEL).await;
    stream.read().await.expect_err("the stream is reset");
    assert_eq!(world.hub.dials(), 0);
    let counters = world.stop().await;
    assert_eq!((counters.opened, counters.refused), (0, [0; 8]));
    let log = world.compliance_log();
    assert!(log.contains("exit_route_rejected") && log.contains("stream_disabled"));
}

#[tokio::test]
async fn logs_name_no_credential_channel_or_hub() {
    let mut world = World::start(|_| ()).await;
    let member = world.member().await;
    let ticket = world.ticket(|_| ());
    let (mut stream, peer) = world.join(&member, &ticket).await;
    assert_eq!(
        world.open(&member, &ticket).await.closed().await,
        Close::Refused
    );
    stream.write(Kind::Frame, b"secret payload").await;
    stream.write(Kind::Close, &[Close::Left as u8]).await;
    assert_eq!(stream.closed().await, Close::Left);
    drop(peer);
    world.stop().await;

    let log = world.compliance_log();
    let events: Vec<Value> = log
        .lines()
        .map(|line| norito::json::from_str(line).expect("log entry"))
        .filter(|entry: &Value| entry["stream"].as_str() == Some("kaigi-stream"))
        .collect();
    let seen: Vec<_> = events
        .iter()
        .map(|entry| (entry["event"].as_str(), entry["reason"].as_str()))
        .collect();
    assert_eq!(
        seen,
        [
            (Some("exit_route_opened"), None),
            (Some("exit_route_rejected"), Some("credential_replayed")),
            (Some("exit_route_closed"), Some("member_left")),
        ]
    );
    let secret = |bytes: &[u8]| hex::encode(bytes);
    let body = &ticket.body;
    for forbidden in [
        secret(&CHANNEL),
        secret(&body.session_id),
        secret(&body.route_id),
        secret(&body.holder_public_key),
        secret(&ticket.signature),
        secret(&public(HUB)),
        "secret payload".to_owned(),
        world.hub.url().to_owned(),
    ] {
        assert!(!log.contains(&forbidden), "the log contains {forbidden}");
    }
}

#[tokio::test]
async fn a_relay_that_cannot_serve_its_hubs_safely_does_not_start() {
    let refused = |bridge, prepare: fn(&std::path::Path)| async move {
        let directory = secure_test_tempdir();
        let hub = TestHub::start(directory.path(), "hub", Answer::Serve).await;
        let route = KaigiStreamRoutingConfig {
            hubs: vec![hub.config()],
            replay_store_path: directory.path().join("replays.norito"),
            revocation_store_path: directory.path().join("revocations.norito"),
            ..KaigiStreamRoutingConfig::default()
        };
        prepare(directory.path());
        startup_error(directory.path(), bridge, &route)
    };
    let enabled = CapabilityToggle::Enabled;
    for (error, expected) in [
        (
            refused(CapabilityToggle::Disabled, |_| ()).await,
            "Kaigi bridge capability",
        ),
        (
            refused(enabled, |path| {
                std::fs::write(path.join("replays.norito"), b"broken").expect("broken ledger");
            })
            .await,
            "Kaigi replay ledger",
        ),
        (
            refused(enabled, |path| {
                std::fs::write(path.join("revocations.norito"), b"broken").expect("broken store");
            })
            .await,
            "Kaigi revocation store",
        ),
        (
            refused(enabled, |path| {
                std::fs::remove_file(path.join("hub.pem")).expect("remove trust anchor");
            })
            .await,
            "Kaigi hub trust anchor",
        ),
    ] {
        assert!(error.contains(expected), "{error}");
    }
}
