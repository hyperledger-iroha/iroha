//! One paid VPN session from the helper's tunnel interface to the settlement file.
//!
//! The parts are the shipped ones: the helper library with its QUIC client, the relay with its
//! accept loop, meter and stores, the backend's session server behind a real Unix socket, and the
//! settlement tool. Each QUIC side is entered through its loopback constructor, because the
//! shipping ones stay closed until the transport is qualified. Only the tunnel interfaces and the
//! host commands of the exit are replaced.
#![cfg(unix)]

mod network;

use std::{
    future::Future,
    net::Ipv4Addr,
    pin::pin,
    time::{Duration, Instant},
};

use iroha_data_model::soranet::{vpn::VpnSessionReceiptV1, vpn_session::VpnCircuitEndV1};
use iroha_primitives::numeric::Quantity;
use network::{
    Host, LONG, MTU, Site, TestSession, Ticket, Tun, UdpPath, active_ms, now_ms, packet,
    router_solicitation, soon, tun,
};
use sora_vpn_helper::{
    payment::CreditCaps,
    session::{Connector as _, SessionEnd},
    tunnel::{CellIdentity, Circuit, CircuitError, SessionStatus},
};
use soranet_relay::config::VpnConfig;
use tokio::{sync::watch, time::sleep};

/// A host on the Internet that the client talks to.
const PEER: Ipv4Addr = Ipv4Addr::new(9, 9, 9, 9);

/// Least service time of a session whose receipt is checked. Without it a fast machine ends the
/// session within its first millisecond, which is not charged.
const SERVED: Duration = Duration::from_millis(20);

/// Check that a receipt charges the service since `started`, and no other time.
fn assert_charges_the_service_time(receipt: &VpnSessionReceiptV1, started: Instant) {
    let charged = Duration::from_millis(active_ms(receipt));
    let elapsed = started.elapsed();
    assert!(
        (SERVED..=elapsed).contains(&charged),
        "{charged:?} of {elapsed:?}"
    );
}

/// Carry the packets of `device` while `script` runs, and then abandon the session like a client
/// whose process is killed.
async fn carry_and_vanish(session: TestSession, device: &Tun, script: impl Future<Output = ()>) {
    let (_stop, stopping) = watch::channel(false);
    tokio::select! {
        end = session.run(device, stopping) => panic!("the session ended early: {end:?}"),
        () = script => {}
    }
}

/// Carry the packets of `device` while `script` runs, and then stop the session as a user does.
async fn carry_and_stop(session: TestSession, device: &Tun, script: impl Future<Output = ()>) {
    let (stop, stopping) = watch::channel(false);
    let mut run = pin!(session.run(device, stopping));
    tokio::select! {
        end = &mut run => panic!("the session ended early: {end:?}"),
        () = script => {}
    }
    stop.send_replace(true);
    let end = soon("the end of the session", run).await;
    assert!(matches!(end, SessionEnd::Stopped), "{end:?}");
}

/// Send one packet of `length` bytes each way, and check that both arrive unchanged.
async fn exchange(site: &mut Site, computer: &mut Host, ticket: &Ticket, length: u16, number: u32) {
    let client = ticket.addresses().ipv4;
    let up = packet(client, PEER, length, number);
    computer.send(up.clone());
    assert_eq!(site.internet.receive().await, up);
    let down = packet(PEER, client, length, number);
    site.internet.send(down.clone());
    assert_eq!(computer.receive().await, down);
}

fn traffic(receipt: &VpnSessionReceiptV1) -> (u64, u64) {
    (receipt.ingress_bytes, receipt.egress_bytes)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_carries_packets_both_ways_and_is_settled_once() {
    let started = Instant::now();
    let mut site = Site::start().await;
    let ticket = site.ticket(LONG);
    let (device, mut computer) = tun();
    let caps = CreditCaps::default();
    let session = site
        .open(site.relay_address(), &ticket, caps)
        .await
        .expect("session");
    let status = session.status();
    carry_and_stop(session, &device, async {
        // Both kernels send such packets on their own. They do not belong to the session.
        computer.send(router_solicitation());
        exchange(&mut site, &mut computer, &ticket, MTU, 1).await;
        site.internet.send(router_solicitation());
        exchange(&mut site, &mut computer, &ticket, 24, 2).await;
        site.internet.assert_silent();
        computer.assert_silent();
        sleep(SERVED).await;
    })
    .await;
    let bytes = u64::from(MTU) + 24;
    assert_eq!(status.traffic(), (bytes, bytes));

    // The ticket paid for one session, which its owner has ended.
    site.settled().await;
    // A stalled machine can lose the reason of a close. The client then tries again.
    let refusal = soon("the refusal", async {
        loop {
            match site.open(site.relay_address(), &ticket, caps).await {
                Err(CircuitError::Connect(_)) => {}
                result => break result.err(),
            }
        }
    })
    .await;
    assert!(
        matches!(
            refusal,
            Some(CircuitError::Ended(VpnCircuitEndV1::TicketRefused))
        ),
        "{refusal:?}"
    );
    assert_eq!(site.interfaces_created(), 1);

    let receipt = site.settlement(&ticket).await;
    assert_eq!(traffic(&receipt), (bytes, bytes));
    assert_charges_the_service_time(&receipt, started);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_resumed_session_is_charged_once() {
    let started = Instant::now();
    let mut site = Site::start().await;
    let ticket = site.ticket(LONG);
    let (device, mut computer) = tun();
    let caps = CreditCaps::default();
    let path = UdpPath::to(site.relay_address()).await;
    let session = site
        .open(path.address, &ticket, caps)
        .await
        .expect("session");
    carry_and_vanish(session, &device, async {
        exchange(&mut site, &mut computer, &ticket, 100, 1).await;
        // The relay restarts, and the same client resumes the session at its next address.
        site.stop_relay().await;
        site.start_relay();
        path.lead_to(site.relay_address());
        site.interface(2).await;
        exchange(&mut site, &mut computer, &ticket, 200, 2).await;
        // The relay cannot notice that this client disappears now.
        path.block();
    })
    .await;

    // The restarted helper has nothing but the ticket and the key.
    let (device, mut computer) = tun();
    let session = site
        .open(site.relay_address(), &ticket, caps)
        .await
        .expect("resumed session");
    let status = session.status();
    carry_and_stop(session, &device, async {
        site.interface(3).await;
        exchange(&mut site, &mut computer, &ticket, 400, 3).await;
        sleep(SERVED).await;
    })
    .await;
    assert_eq!(status.traffic(), (400, 400));
    assert_eq!(site.interfaces_created(), 3);

    let receipt = site.settlement(&ticket).await;
    assert_eq!(traffic(&receipt), (700, 700));
    assert_charges_the_service_time(&receipt, started);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_path_that_stalls_for_eleven_seconds_keeps_its_circuit() {
    let mut site = Site::start().await;
    let ticket = site.ticket(LONG);
    let (device, mut computer) = tun();
    let relay = site.relay_address();
    let path = UdpPath::to(relay).await;
    let session = site
        .open(path.address, &ticket, CreditCaps::default())
        .await
        .expect("session");
    let status = session.status();
    carry_and_stop(session, &device, async {
        exchange(&mut site, &mut computer, &ticket, 100, 1).await;
        path.block();
        sleep(Duration::from_secs(11)).await;
        path.lead_to(relay);
        exchange(&mut site, &mut computer, &ticket, 200, 2).await;
        assert!(status.connected());
    })
    .await;
    assert_eq!(site.interfaces_created(), 1);
    assert_eq!(traffic(&site.settlement(&ticket).await), (300, 300));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_with_little_credit_receives_every_packet_in_order() {
    const PACKETS: u32 = 640;
    let site = Site::start().await;
    let ticket = site.ticket(LONG);
    let client = ticket.addresses().ipv4;
    let (device, mut computer) = tun();
    // Two packets use up this credit, so the relay must wait for a voucher after each pair.
    let caps = CreditCaps {
        bytes: 2 * u64::from(MTU),
        active_ms: 30_000,
    };
    let session = site
        .open(site.relay_address(), &ticket, caps)
        .await
        .expect("session");
    let status = session.status();
    carry_and_stop(session, &device, async {
        for number in 0..PACKETS {
            site.internet.send(packet(PEER, client, MTU, number));
        }
        for number in 0..PACKETS {
            assert_eq!(computer.receive().await, packet(PEER, client, MTU, number));
        }
    })
    .await;
    assert_eq!(site.interfaces_created(), 1);
    let bytes = u64::from(PACKETS) * u64::from(MTU);
    assert_eq!(status.traffic(), (0, bytes));

    let receipt = site.settlement(&ticket).await;
    assert_eq!(traffic(&receipt), (0, bytes));
    // An earlier relay accepted 256 vouchers in the life of a session.
    assert!(receipt.highest_voucher_sequence > 256);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_backend_with_another_secret_serves_nothing_and_costs_nothing() {
    let site = Site::start_with_relay_secret([0x43; 32]).await;
    let ticket = site.ticket(Duration::from_secs(15));
    let (device, _computer) = tun();
    let mut payer = ticket.payer(CreditCaps::default());
    let mut connector = site.connector(site.relay_address());
    let io = soon("the handshake", connector.connect(&mut payer))
        .await
        .expect("the relay admits the ticket");
    let identity = CellIdentity::new(ticket.session_id(), VpnConfig::default().padding_budget_ms);
    let circuit = soon(
        "the terms",
        Circuit::attach(io, identity, &mut payer, now_ms),
    )
    .await
    .expect("the relay offers its terms");
    let status = SessionStatus::default();
    let (_stop, mut stopping) = watch::channel(false);
    let served = circuit.serve(
        &mut payer,
        &device,
        ticket.addresses(),
        &status,
        &mut stopping,
    );
    let end = soon("the refusal", served).await.expect_err("no service");
    assert!(
        matches!(
            end,
            CircuitError::Ended(VpnCircuitEndV1::BackendUnavailable)
        ),
        "{end:?}"
    );
    assert_eq!(site.interfaces_created(), 0);

    // The client could still resume, so the relay settles when the ticket expires.
    let receipt = site.settlement(&ticket).await;
    assert_eq!((traffic(&receipt), active_ms(&receipt)), ((0, 0), 0));
    assert_eq!(receipt.earned_fee, Quantity::zero());
}
