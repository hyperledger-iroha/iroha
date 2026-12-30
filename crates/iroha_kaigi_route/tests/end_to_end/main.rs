//! A call over the real relay, the real hub and the SDK's rooms, tickets and encrypted media.
//!
//! The relays are `soranet_relay` runtimes with complete configuration files and a signed guard
//! directory. The hub is the one `kaigi-hub` serves. Between them stands a tap that keeps every
//! message, so that the tests can state what both have handled.
//!
//! `call` drives the SDK's rooms and tickets step by step over this crate's sessions. `live` runs
//! whole calls with the SDK's own driver and adapter, and with rosters certified by a chain.
#![cfg(unix)]

use call::{Call, HOST, assert_unnamed};
use iroha_data_model::soranet::kaigi_route::KaigiRouteCloseV1 as Close;
use iroha_kaigi_route::client::{RouteError, SessionError, TicketError};
use live::LiveCall;
use local::Network;

mod call;
mod ledger;
mod live;
mod local;
mod network;
mod node;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_call_carries_media_and_evicts_one_listener() {
    let mut network = Network::start().await;
    let relays = [network.relay(0), network.relay(1)];
    // The host and the member it evicts know one relay each, so a route that has to be opened
    // again cannot bring them to the same relay. The hub joins their routes.
    let mut call = Call::open(&network, &[&relays[..1], &relays, &relays[1..]]).await;
    let (stays, evicted) = (1, 2);
    assert_ne!(call.members[HOST].relay_id, call.members[evicted].relay_id);
    call.start_speaking(HOST).await;
    call.start_speaking(stays).await;
    call.speak(HOST, b"first sentence, in the clear only at the members")
        .await;
    call.speak(stays, b"the answer of a member who is not the host")
        .await;
    call.speak(HOST, &[0xA7; 40_000]).await;
    for member in &call.members {
        assert!(member.refused.is_empty(), "{:?}", member.refused);
    }

    call.evict(evicted).await;
    let member = &call.members[evicted];
    assert!(
        matches!(
            member.interruption,
            Some(SessionError::Route(
                RouteError::Closed(Close::Revoked) | RouteError::HubClosed(Close::Revoked)
            ))
        ),
        "{:?}",
        member.interruption
    );
    // Its session tried to come back, and the host gave it no ticket.
    assert!(
        matches!(member.end, Some(SessionError::Ticket(TicketError::Denied))),
        "{:?}",
        member.end
    );
    call.speak(HOST, b"second sentence, after the eviction of one listener")
        .await;
    call.speak(stays, b"and the member who stayed still answers")
        .await;
    let secrets = call.close().await;
    network.stop().await;
    secrets.assert_absent(&network);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn members_return_after_a_hub_restart_and_a_failed_relay() {
    let mut network = Network::start().await;
    let relays = [network.relay(0), network.relay(1)];
    let mut call = Call::open(&network, &[&relays, &relays, &relays]).await;
    call.start_speaking(HOST).await;
    call.speak(HOST, b"before anything fails").await;

    let labels = call.labels();
    network.restart_hub().await;
    call.returned(&[0, 1, 2]).await;
    assert!(call.labels().iter().all(|label| !labels.contains(label)));
    call.speak(HOST, b"after the hub restart").await;

    let failed = call.members[HOST].relay_id;
    let affected: Vec<_> = (0..3)
        .filter(|member| call.members[*member].relay_id == failed)
        .collect();
    network
        .stop_relay(usize::from(failed != *relays[0].relay_id()))
        .await;
    call.returned(&affected).await;
    for member in &call.members {
        assert_ne!(member.relay_id, failed);
    }
    call.speak(HOST, b"through the other relay").await;
    let secrets = call.close().await;
    network.stop().await;
    secrets.assert_absent(&network);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_whole_call_goes_on_through_every_change() {
    let mut network = Network::start().await;
    let (first, second) = (network.relay(0), network.relay(1));
    let forward = [first.clone(), second.clone()];
    let backward = [second, first];
    let relays: [&[_]; 3] = [&forward, &forward, &backward];
    let mut call = LiveCall::start(&network, "kaigi-whole-call", &relays).await;
    let (stays, evicted) = (1, 2);
    for speaker in [HOST, stays, evicted] {
        call.start_speaking(speaker);
    }
    call.say(HOST, b"the host speaks to two members").await;
    call.say(stays, b"one of them answers the host").await;
    call.say(evicted, b"the other one says something too").await;

    call.evict(evicted).await;
    call.say(HOST, b"after the eviction of one member").await;
    call.say(stays, b"the member who stayed still answers")
        .await;

    let newcomer = call.admit(&network, &backward).await;
    call.start_speaking(newcomer);
    call.say(HOST, b"a new member hears the host").await;
    call.say(newcomer, b"and everyone hears the new member")
        .await;

    // The host and one member have used this relay so far.
    let before = call.entries();
    network.stop_relay(0).await;
    call.returned(&[HOST, stays], &before).await;
    call.say(HOST, b"through the relay that is left").await;
    call.say(newcomer, b"whose own relay did not fail").await;

    let before = call.entries();
    network.restart_hub().await;
    call.returned(&[HOST, stays, newcomer], &before).await;
    call.say(HOST, b"the hub is back after its restart").await;
    call.say(stays, b"and so is everyone with a seat").await;

    call.stays_out(evicted).await;
    let secrets = call.end(&network).await;
    network.stop().await;
    assert_unnamed(&network, &secrets);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_host_ends_a_call_for_everybody_at_once() {
    let mut network = Network::start().await;
    let (first, second) = ([network.relay(0)], [network.relay(1)]);
    // The last member's relay hears of the end only from the hub.
    let mut call = LiveCall::start(&network, "kaigi-end", &[&first, &first, &second]).await;
    call.start_speaking(HOST);
    call.say(HOST, b"that is all for today").await;
    let secrets = call.end(&network).await;
    network.stop().await;
    assert_unnamed(&network, &secrets);
}
