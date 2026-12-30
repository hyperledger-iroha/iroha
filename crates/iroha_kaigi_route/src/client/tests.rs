//! The member side against a real hub, through a relay on loopback QUIC.
use super::{
    AdmissionRequest, IssueAdmission, IssuedTicket, KaigiRoute, KaigiSession, RelayAdmission,
    RelayTarget, Retry, RouteError, RouteEvent, RouteLimits, SessionConfig, SessionError,
    SessionEvent, TicketError, TicketRequest, TicketSource,
};
use crate::{
    hub::HubLimits,
    tests::{
        Issuer, NOW,
        hub::{Member, TestHub},
        public, random_key, soon,
    },
};
use futures::{FutureExt as _, future::BoxFuture};
use iroha_crypto::{
    PrivateKey,
    soranet::puzzle::{ChallengeBinding, mint_ticket},
};
use iroha_data_model::soranet::kaigi_route::{
    KAIGI_ROUTE_PAYLOAD_MAX_BYTES_V1, KaigiHubFrameV1 as Frame, KaigiRouteClassV1 as Class,
    KaigiRouteCloseV1 as Close, KaigiRouteError, KaigiRouteRecordKindV1 as Kind,
    KaigiRouteTicketBodyV1, KaigiRouteTicketV1,
};
use relay::{Behaviour, RunningRelay, TestRelay, puzzle_parameters};
use std::{
    io,
    pin::pin,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
    time::{Duration, UNIX_EPOCH},
};
use tokio::sync::Notify;

pub(crate) mod relay;

#[test]
fn no_close_code_is_final_and_unusable_credentials_are() {
    for code in [
        Close::Left,
        Close::Refused,
        Close::Expired,
        Close::Revoked,
        Close::Budget,
        Close::Slow,
        Close::Busy,
        Close::Unavailable,
    ] {
        assert!(RouteError::Closed(code).recoverable());
        assert!(RouteError::HubClosed(code).recoverable());
    }
    assert!(RouteError::Hub.recoverable());
    assert!(RouteError::Timeout("waiting").recoverable());
    assert!(RouteError::from(io::Error::other("network")).recoverable());
    assert!(!RouteError::NotPermitted.recoverable());
    assert!(!RouteError::from(KaigiRouteError::Binding).recoverable());
}

/// One hub, one channel and one relay that connects them.
struct Setup {
    hub: Arc<TestHub>,
    issuer: Issuer,
    relay: RunningRelay,
}

impl Setup {
    async fn new() -> Self {
        Self::with(Behaviour::Bridge).await
    }

    async fn with(behaviour: impl FnOnce(Arc<TestHub>) -> Behaviour) -> Self {
        let hub = Arc::new(TestHub::start(HubLimits::default()).await);
        let issuer = Issuer::new(&hub.identity, 16);
        let relay = TestRelay::identity().serve(behaviour(Arc::clone(&hub)));
        Self { hub, issuer, relay }
    }

    fn ticket(
        &self,
        holder: &PrivateKey,
        edit: impl FnOnce(&mut KaigiRouteTicketBodyV1),
    ) -> KaigiRouteTicketV1 {
        self.issuer
            .ticket(self.relay.relay.relay_id(), holder, edit)
    }

    async fn dial(
        &self,
        target: &RelayTarget,
        ticket: KaigiRouteTicketV1,
        holder: PrivateKey,
    ) -> Result<KaigiRoute, RouteError> {
        KaigiRoute::connect(
            target,
            self.hub.identity.public_key(),
            self.issuer.grant.clone(),
            ticket,
            holder,
            RouteLimits::default(),
        )
        .await
    }

    async fn join(
        &self,
        edit: impl FnOnce(&mut KaigiRouteTicketBodyV1),
    ) -> Result<(KaigiRoute, PrivateKey), RouteError> {
        let holder = random_key();
        let ticket = self.ticket(&holder, edit);
        let route = self
            .dial(&self.relay.target(), ticket, holder.clone())
            .await?;
        Ok((route, holder))
    }
}

async fn event(route: &KaigiRoute) -> RouteEvent {
    soon(route.recv()).await.expect("live route")
}

async fn closed(route: &KaigiRoute) -> Close {
    loop {
        match soon(route.recv()).await {
            Ok(_) => {}
            Err(RouteError::Closed(code) | RouteError::HubClosed(code)) => return code,
            Err(error) => panic!("expected a close code, not {error}"),
        }
    }
}

#[tokio::test]
async fn strict_core_carries_padded_frames_and_authenticated_revocation_on_one_lane() {
    let setup = Setup::with(Behaviour::Strict).await;
    let mut listener = setup.hub.join(&setup.issuer, |_| {}).await;
    let target = setup.relay.target().with_strict_constant_rate().unwrap();
    assert!(
        setup
            .relay
            .target()
            .with_strict_constant_rate()
            .unwrap()
            .with_strict_constant_rate()
            .is_err()
    );
    assert!(
        setup
            .relay
            .target()
            .with_strict_constant_rate()
            .unwrap()
            .with_address("192.0.2.1:443".parse().unwrap())
            .resolve()
            .await
            .is_err()
    );
    let holder = random_key();
    let route = setup
        .dial(&target, setup.ticket(&holder, |_| {}), holder)
        .await
        .unwrap();
    assert_eq!(
        listener.link.next_frame().await,
        Frame::PeerJoined {
            label: route.label()
        }
    );
    let payload = vec![0x55; 3_780];
    route
        .send(Class::Media, Some(listener.label), payload.clone())
        .await
        .unwrap();
    listener
        .deliver(Class::Media, route.label(), &payload)
        .await;
    listener
        .payload(Class::Control, Some(route.label()), &payload)
        .await;
    assert_eq!(
        event(&route).await,
        RouteEvent::Payload {
            class: Class::Control,
            from: listener.label,
            payload,
        }
    );
    listener
        .revoke(&setup.issuer.revocation(1, 0, &[route.ticket().session_id]))
        .await;
    for _ in 0..2 {
        assert!(matches!(
            soon(route.recv()).await,
            Err(RouteError::HubClosed(Close::Revoked))
        ));
    }
}

#[tokio::test]
async fn strict_hub_close_keeps_its_opening_binding_after_renewal() {
    let setup = Setup::with(Behaviour::Strict).await;
    let mut listener = setup.hub.join(&setup.issuer, |_| {}).await;
    let target = setup.relay.target().with_strict_constant_rate().unwrap();
    let holder = random_key();
    let first = setup.ticket(&holder, |_| {});
    let original = first.body.session_id;
    let next = setup.ticket(&holder, |body| body.renews = Some(original));
    let renewed = next.body.session_id;
    assert_ne!(original, renewed);
    let route = setup.dial(&target, first, holder).await.unwrap();
    let label = route.label();
    assert_eq!(
        listener.link.next_frame().await,
        Frame::PeerJoined { label }
    );

    route.renew(next).await.unwrap();
    assert_eq!(event(&route).await, RouteEvent::Renewed);
    assert_eq!(route.ticket().session_id, renewed);
    assert_eq!(route.label(), label);
    listener
        .revoke(&setup.issuer.revocation(1, 0, &[renewed]))
        .await;
    // Revocation targets the new lease. The close still signs the original
    // ticket digest and opening challenge for this uninterrupted circuit.
    for _ in 0..2 {
        assert!(matches!(
            soon(route.recv()).await,
            Err(RouteError::HubClosed(Close::Revoked))
        ));
    }
}

#[tokio::test]
async fn a_strict_offer_rejects_a_signed_best_effort_answer() {
    let setup = Setup::with(|_| Behaviour::Downgrade).await;
    let target = setup.relay.target().with_strict_constant_rate().unwrap();
    let result = super::RelayCircuit::open(&target, RouteLimits::default()).await;
    assert!(
        matches!(result, Err(RouteError::Circuit(message)) if message.contains("signed relay transport profile"))
    );
}

#[tokio::test]
async fn the_ordinary_datagram_channel_accepts_only_padding() {
    let setup = Setup::with(|_| Behaviour::InvalidPadding).await;
    let result = setup.join(|_| {}).await;
    assert!(matches!(
        result,
        Err(RouteError::Closed(Close::Unavailable))
    ));
}

#[tokio::test]
async fn a_corrupted_terminal_record_is_never_a_hub_decision() {
    let setup = Setup::with(Behaviour::CorruptClose).await;
    let mut listener = setup.hub.join(&setup.issuer, |_| {}).await;
    let (route, _) = setup.join(|_| {}).await.unwrap();
    listener
        .revoke(&setup.issuer.revocation(1, 0, &[route.ticket().session_id]))
        .await;
    assert!(matches!(
        soon(route.recv()).await,
        Err(RouteError::Protocol(_))
    ));
    assert!(matches!(
        soon(route.recv()).await,
        Err(RouteError::Closed(Close::Unavailable))
    ));
}

#[tokio::test]
async fn members_exchange_payloads_through_their_relay() {
    let setup = Setup::new().await;
    let (first, _) = setup.join(|_| {}).await.expect("first member");
    assert!(first.peers().is_empty());
    let (second, _) = setup.join(|_| {}).await.expect("second member");
    assert_eq!(second.peers(), [first.label()]);
    assert_ne!(first.label(), second.label());
    assert_eq!(event(&first).await, RouteEvent::PeerJoined(second.label()));

    let longest = vec![7; KAIGI_ROUTE_PAYLOAD_MAX_BYTES_V1];
    first
        .send(Class::Media, None, longest.clone())
        .await
        .expect("broadcast");
    first
        .send(Class::Control, Some(second.label()), b"key".to_vec())
        .await
        .expect("to one session");
    let from = first.label();
    // Control payloads overtake media at the hub when both wait.
    let mut received = [event(&second).await, event(&second).await];
    received.sort_by_key(
        |event| matches!(event, RouteEvent::Payload { class, .. } if *class == Class::Media),
    );
    assert_eq!(
        received,
        [
            RouteEvent::Payload {
                class: Class::Control,
                from,
                payload: b"key".to_vec()
            },
            RouteEvent::Payload {
                class: Class::Media,
                from,
                payload: longest
            },
        ]
    );

    for refused in [vec![], vec![0; KAIGI_ROUTE_PAYLOAD_MAX_BYTES_V1 + 1]] {
        assert!(matches!(
            first.send(Class::Media, None, refused).await,
            Err(RouteError::Credential(_))
        ));
    }
}

#[tokio::test]
async fn unusable_credentials_are_refused_before_a_packet_is_sent() {
    let setup = Setup::new().await;
    let target = setup.relay.target();
    let holder = random_key();
    let elsewhere = setup.issuer.ticket(&public(&random_key()), &holder, |_| {});
    let continuing = setup.ticket(&holder, |body| body.renews = Some([1; 32]));
    let own = setup.ticket(&holder, |_| {});
    let mut altered = own.clone();
    altered.body.max_bytes += 1;
    for (ticket, holder) in [
        (elsewhere, holder.clone()),
        (continuing, holder.clone()),
        (altered, holder.clone()),
        (own.clone(), random_key()),
    ] {
        assert!(matches!(
            setup.dial(&target, ticket, holder).await,
            Err(RouteError::Credential(_))
        ));
    }

    // A grant for another hub.
    let refused = KaigiRoute::connect(
        &target,
        &public(&random_key()),
        setup.issuer.grant.clone(),
        own,
        holder,
        RouteLimits::default(),
    )
    .await;
    assert!(matches!(refused, Err(RouteError::Credential(_))));
    assert_eq!(setup.relay.circuits(), 0);
}

#[tokio::test]
async fn a_relay_without_the_pinned_keys_gets_no_credential() {
    let setup = Setup::new().await;
    let mut other_tls = setup.relay.relay.directory();
    other_tls.relay.certificate.endpoints[0].tls_spki_sha256 = [9; 32];
    let mut other_identity = setup.relay.relay.directory();
    let other_relay = TestRelay::identity().directory();
    other_identity.relay.certificate.identity_mldsa65 =
        other_relay.relay.certificate.identity_mldsa65;
    for directory in [other_tls, other_identity] {
        let holder = random_key();
        let ticket = setup.ticket(&holder, |_| {});
        let refused = setup
            .dial(&setup.relay.target_from(&directory), ticket, holder)
            .await;
        assert!(
            matches!(refused, Err(RouteError::Circuit(_))),
            "{refused:?}"
        );
    }
    assert_eq!(setup.hub.hub.status().sessions, 0);
}

#[tokio::test]
async fn a_relay_cannot_pose_as_the_hub() {
    let setup = Setup::with(|_| Behaviour::PoseAsHub).await;
    let refused = setup.join(|_| {}).await.map(drop);
    assert!(matches!(refused, Err(RouteError::Hub)), "{refused:?}");
}

#[tokio::test]
async fn refusals_reach_the_member_with_their_reason() {
    for code in [Close::Refused, Close::Busy, Close::Unavailable] {
        let setup = Setup::with(|_| Behaviour::Refuse(code)).await;
        match setup.join(|_| {}).await.map(drop) {
            Err(RouteError::Closed(reason)) => assert_eq!(reason, code),
            other => panic!("expected {code:?}, not {other:?}"),
        }
    }
    // The hub's own refusal passes the relay unchanged: the grant admits one session.
    let hub = Arc::new(TestHub::start(HubLimits::default()).await);
    let setup = Setup {
        issuer: Issuer::new(&hub.identity, 1),
        relay: TestRelay::identity().serve(Behaviour::Bridge(Arc::clone(&hub))),
        hub,
    };
    let (_present, _) = setup.join(|_| {}).await.expect("the one session");
    let full = setup.join(|_| {}).await.map(drop);
    assert!(
        matches!(full, Err(RouteError::Closed(Close::Busy))),
        "{full:?}"
    );
}

#[tokio::test]
async fn a_silent_relay_is_given_up() {
    let setup = Setup::with(|_| Behaviour::Stall).await;
    let holder = random_key();
    let ticket = setup.ticket(&holder, |_| {});
    let given_up = KaigiRoute::connect(
        &setup.relay.target(),
        setup.hub.identity.public_key(),
        setup.issuer.grant.clone(),
        ticket,
        holder,
        RouteLimits {
            open: Duration::from_millis(200),
            ..RouteLimits::default()
        },
    )
    .await;
    assert!(
        matches!(given_up, Err(RouteError::Timeout(_))),
        "{given_up:?}"
    );
}

#[tokio::test]
async fn a_route_ends_with_its_lease_even_if_nobody_says_so() {
    // The clock of this hub stands still, so neither it nor the relay ends the lease.
    let setup = Setup::new().await;
    let holder = random_key();
    let ticket = setup.ticket(&holder, |body| {
        body.open_before_ms = NOW + 100;
        body.expires_at_ms = NOW + 100;
    });
    let route = KaigiRoute::connect(
        &setup.relay.target(),
        setup.hub.identity.public_key(),
        setup.issuer.grant.clone(),
        ticket,
        holder,
        RouteLimits {
            close: Duration::from_millis(100),
            ..RouteLimits::default()
        },
    )
    .await
    .expect("member");
    assert!(matches!(
        soon(route.recv()).await,
        Err(RouteError::Timeout(_))
    ));
    assert!(matches!(
        route.send(Class::Media, None, vec![1]).await,
        Err(RouteError::Closed(Close::Unavailable))
    ));
}

/// Signs what the test relay checks: a puzzle ticket, here obtained elsewhere.
struct Desk {
    relay: [u8; 32],
}

impl IssueAdmission for Desk {
    fn issue(&self, request: AdmissionRequest) -> BoxFuture<'_, io::Result<Vec<u8>>> {
        assert_eq!(request.relay_id, self.relay);
        async move {
            mint_ticket(
                &puzzle_parameters(),
                &ChallengeBinding::new(
                    &request.descriptor_commit,
                    &request.relay_id,
                    &request.transcript_hash,
                ),
                Duration::from_secs(120),
                &mut rand::rngs::SysRng,
            )
            .map(|ticket| ticket.to_vec())
            .map_err(io::Error::other)
        }
        .boxed()
    }
}

#[tokio::test]
async fn an_issued_credential_opens_a_circuit() {
    let setup = Setup::new().await;
    let desk = Desk {
        relay: *setup.relay.relay.relay_id(),
    };
    let target = RelayTarget::new(
        &setup.relay.relay.directory(),
        RelayAdmission::Issued(Arc::new(desk)),
    )
    .expect("target")
    .with_address(setup.relay.address);
    let holder = random_key();
    let ticket = setup.ticket(&holder, |_| {});
    setup
        .dial(&target, ticket, holder)
        .await
        .expect("route with an issued credential");
}

#[tokio::test]
async fn a_renewal_keeps_the_label_and_takes_effect_in_order() {
    let resume = Arc::new(Notify::new());
    let setup = Setup::with({
        let resume = Arc::clone(&resume);
        |hub| Behaviour::BridgeLater(hub, resume)
    })
    .await;
    let mut listener = setup.hub.join(&setup.issuer, |_| {}).await;
    let (route, holder) = setup.join(|_| {}).await.expect("member");
    assert_eq!(
        listener.link.next_frame().await,
        Frame::PeerJoined {
            label: route.label()
        }
    );

    let next = |renews, may_broadcast| {
        setup.ticket(&holder, |body| {
            body.renews = Some(renews);
            body.may_broadcast = may_broadcast;
        })
    };
    let first = route.ticket().session_id;
    for unusable in [
        next([9; 32], true),
        setup.ticket(&holder, |_| {}),
        setup.ticket(&random_key(), |body| body.renews = Some(first)),
    ] {
        assert!(matches!(
            route.renew(unusable).await,
            Err(RouteError::Credential(_))
        ));
    }

    route
        .send(Class::Media, None, b"before".to_vec())
        .await
        .expect("permitted");
    let silent = next(first, false);
    let second = silent.body.session_id;
    route.renew(silent).await.expect("queued");
    // The relay has not read it yet, but it goes ahead of everything sent from now on.
    assert!(matches!(
        route.send(Class::Media, None, b"after".to_vec()).await,
        Err(RouteError::NotPermitted)
    ));
    assert!(matches!(
        route.renew(next(first, true)).await,
        Err(RouteError::Credential(KaigiRouteError::Binding))
    ));
    route
        .send(Class::Media, Some(listener.label), b"to one".to_vec())
        .await
        .expect("targeted payloads need no permission");
    assert_eq!(route.ticket().session_id, first);

    resume.notify_one();
    assert_eq!(event(&route).await, RouteEvent::Renewed);
    assert_eq!(route.ticket().session_id, second);
    listener
        .deliver(Class::Media, route.label(), b"before")
        .await;
    listener
        .deliver(Class::Media, route.label(), b"to one")
        .await;

    route.renew(next(second, true)).await.expect("queued");
    assert_eq!(event(&route).await, RouteEvent::Renewed);
    route
        .send(Class::Media, None, b"again".to_vec())
        .await
        .expect("permitted again");
    listener
        .deliver(Class::Media, route.label(), b"again")
        .await;
}

#[tokio::test]
async fn a_revocation_passed_on_by_its_issuer_ends_the_named_session() {
    let setup = Setup::new().await;
    let (host, _) = setup.join(|_| {}).await.expect("host");
    let (stays, _) = setup.join(|_| {}).await.expect("member");
    let (leaves, _) = setup.join(|_| {}).await.expect("member");
    let revocation = setup.issuer.revocation(1, 0, &[leaves.ticket().session_id]);

    let stranger = Issuer::new(&setup.hub.identity, 1);
    assert!(matches!(
        host.revoke(&stranger.revocation(1, 0, &[])).await,
        Err(RouteError::Credential(_))
    ));
    host.revoke(&revocation).await.expect("queued");
    assert_eq!(closed(&leaves).await, Close::Revoked);
    assert!(matches!(
        leaves.send(Class::Media, None, vec![1]).await,
        Err(RouteError::HubClosed(Close::Revoked))
    ));
    loop {
        if event(&stays).await == RouteEvent::PeerLeft(leaves.label()) {
            break;
        }
    }
}

#[tokio::test]
async fn closing_delivers_what_is_queued_and_leaves() {
    let setup = Setup::new().await;
    let mut listener = setup.hub.join(&setup.issuer, |_| {}).await;
    let (route, _) = setup.join(|_| {}).await.expect("member");
    let label = route.label();
    assert_eq!(
        listener.link.next_frame().await,
        Frame::PeerJoined { label }
    );
    for payload in 0..20 {
        route
            .send(Class::Control, None, vec![payload])
            .await
            .expect("queued");
    }
    soon(route.close()).await;
    for payload in 0..20 {
        listener.deliver(Class::Control, label, &[payload]).await;
    }
    assert_eq!(listener.link.next_frame().await, Frame::PeerLeft { label });
    assert_eq!(closed(&route).await, Close::Left);
    assert!(matches!(
        route.send(Class::Media, None, vec![1]).await,
        Err(RouteError::Closed(Close::Left))
    ));
    route.close().await;
}

#[tokio::test]
async fn a_dropped_route_and_a_failed_relay_end_the_session() {
    let setup = Setup::new().await;
    let mut listener = setup.hub.join(&setup.issuer, |_| {}).await;
    let (dropped, _) = setup.join(|_| {}).await.expect("member");
    let label = dropped.label();
    assert_eq!(
        listener.link.next_frame().await,
        Frame::PeerJoined { label }
    );
    drop(dropped);
    assert_eq!(listener.link.next_frame().await, Frame::PeerLeft { label });

    let (route, _) = setup.join(|_| {}).await.expect("member");
    let label = route.label();
    assert_eq!(
        listener.link.next_frame().await,
        Frame::PeerJoined { label }
    );
    setup.relay.fail();
    assert_eq!(closed(&route).await, Close::Unavailable);
    assert_eq!(closed(&route).await, Close::Unavailable);
    assert_eq!(listener.link.next_frame().await, Frame::PeerLeft { label });
}

/// Far more polls than any packet on loopback needs.
const PATIENT: usize = 20_000;

/// A relay can drop what it still holds when the circuit closes.
#[tokio::test]
async fn closing_keeps_the_circuit_until_the_relay_has_passed_everything_on() {
    let resume = Arc::new(Notify::new());
    let setup = Setup::with({
        let resume = Arc::clone(&resume);
        |hub| Behaviour::BridgeLater(hub, resume)
    })
    .await;
    let mut victim = setup.hub.join(&setup.issuer, |_| {}).await;
    let holder = random_key();
    let host = KaigiRoute::connect(
        &setup.relay.target(),
        setup.hub.identity.public_key(),
        setup.issuer.grant.clone(),
        setup.ticket(&holder, |_| {}),
        holder,
        RouteLimits {
            // Only the relay ends this wait, however slow the machine is.
            close: Duration::from_secs(600),
            ..RouteLimits::default()
        },
    )
    .await
    .expect("host");
    let revocation = setup
        .issuer
        .revocation(1, 0, &[victim.ticket.body.session_id]);
    host.revoke(&revocation).await.expect("queued");
    let mut closing = pin!(host.close());
    for _ in 0..PATIENT {
        assert!(
            closing.as_mut().now_or_never().is_none(),
            "the relay has read nothing yet"
        );
        tokio::task::yield_now().await;
    }
    resume.notify_one();
    soon(closing).await;
    assert_eq!(evicted(&mut victim).await, Close::Revoked);
}

/// Sending waits once the relay stops reading, and a send dropped while it waits has sent nothing.
#[tokio::test]
async fn sending_waits_for_a_relay_that_does_not_read() {
    const PAYLOAD: usize = 32 * 1_024;
    let resume = Arc::new(Notify::new());
    let setup = Setup::with({
        let resume = Arc::clone(&resume);
        |hub| Behaviour::BridgeLater(hub, resume)
    })
    .await;
    let mut listener = setup.hub.join(&setup.issuer, |_| {}).await;
    let (route, _) = setup.join(|_| {}).await.expect("member");
    let label = route.label();
    assert_eq!(
        listener.link.next_frame().await,
        Frame::PeerJoined { label }
    );

    let payload = |number: u32| {
        let mut payload = vec![0; PAYLOAD];
        payload[..4].copy_from_slice(&number.to_be_bytes());
        payload
    };
    let mut sent = 0;
    loop {
        let mut send = pin!(route.send(Class::Control, None, payload(sent)));
        let mut waited = 0;
        let ready = loop {
            if let Some(result) = send.as_mut().now_or_never() {
                result.expect("live route");
                break true;
            }
            if waited == PATIENT {
                break false;
            }
            waited += 1;
            tokio::task::yield_now().await;
        };
        if !ready {
            break;
        }
        sent += 1;
        assert!(
            sent as usize * PAYLOAD < 2 * 1_024 * 1_024,
            "nothing held the sender back"
        );
    }
    resume.notify_one();
    route
        .send(Class::Control, None, b"last".to_vec())
        .await
        .expect("the relay reads again");
    for number in 0..sent {
        listener
            .deliver(Class::Control, label, &payload(number))
            .await;
    }
    listener.deliver(Class::Control, label, b"last").await;
}

/// A ticket source that answers from the test's issuer, as told.
struct Host {
    issuer: Issuer,
    lease_ms: u64,
    // How many requests fail before the first ticket, and whether renewals are given.
    unavailable: AtomicU32,
    denied: bool,
    requests: parking_lot::Mutex<Vec<TicketRequest>>,
}

impl Host {
    fn new(issuer: &Issuer) -> Self {
        Self {
            issuer: issuer.clone(),
            lease_ms: 600_000,
            unavailable: AtomicU32::new(0),
            denied: false,
            requests: parking_lot::Mutex::default(),
        }
    }
}

impl TicketSource for Arc<Host> {
    async fn ticket(&self, request: TicketRequest) -> Result<IssuedTicket, TicketError> {
        self.requests.lock().push(request);
        if self.denied {
            return Err(TicketError::Denied);
        }
        if self
            .unavailable
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |left| {
                left.checked_sub(1)
            })
            .is_ok()
        {
            return Err(TicketError::Unavailable);
        }
        let ticket = self
            .issuer
            .ticket(&request.relay_id, &random_key(), |body| {
                body.holder_public_key = request.holder_public_key;
                body.renews = request.renews;
                body.open_before_ms = NOW + self.lease_ms.min(60_000);
                body.expires_at_ms = NOW + self.lease_ms;
            });
        Ok(IssuedTicket {
            grant: self.issuer.grant.clone(),
            ticket,
        })
    }
}

fn config(hub: &TestHub, relays: Vec<RelayTarget>) -> SessionConfig {
    SessionConfig {
        hub_public_key: *hub.identity.public_key(),
        relays,
        // The clocks of the hub and the relay stand still, so a lease here ends only this long
        // after its own time. No test waits for these, however slow the machine is.
        limits: RouteLimits {
            open: Duration::from_secs(600),
            close: Duration::from_secs(600),
            ..RouteLimits::default()
        },
        retry: Retry {
            first_delay: Duration::from_millis(1),
            longest_delay: Duration::from_millis(20),
            ..Retry::default()
        },
        event_queue: 16,
    }
}

fn start(hub: &TestHub, relays: &[&RunningRelay], host: &Arc<Host>) -> KaigiSession {
    let relays = relays.iter().map(|relay| relay.target()).collect();
    KaigiSession::start(config(hub, relays), Arc::clone(host)).expect("session")
}

async fn next(session: &KaigiSession) -> SessionEvent {
    soon(session.recv()).await.expect("running session")
}

async fn joined(session: &KaigiSession) -> ([u8; 32], u32, Vec<u32>) {
    loop {
        match next(session).await {
            SessionEvent::Joined {
                relay_id,
                label,
                peers,
            } => return (relay_id, label, peers),
            SessionEvent::Ended(error) => panic!("the session ended: {error}"),
            SessionEvent::Interrupted { .. } | SessionEvent::Route(_) => {}
        }
    }
}

#[tokio::test]
async fn a_session_fails_over_to_the_next_relay_and_reports_its_new_place() {
    let hub = Arc::new(TestHub::start(HubLimits::default()).await);
    let issuer = Issuer::new(&hub.identity, 4);
    let relays = [(); 2].map(|()| TestRelay::identity().serve(Behaviour::Bridge(Arc::clone(&hub))));
    let host = Arc::new(Host::new(&issuer));
    let session = start(&hub, &[&relays[0], &relays[1]], &host);
    let (relay, first, peers) = joined(&session).await;
    assert_eq!((&relay, peers), (relays[0].relay.relay_id(), vec![]));
    let mut listener = hub.join(&issuer, |_| {}).await;
    assert_eq!(listener.peers, [first]);
    assert!(matches!(
        next(&session).await,
        SessionEvent::Route(RouteEvent::PeerJoined(label)) if label == listener.label
    ));

    relays[0].fail();
    match next(&session).await {
        SessionEvent::Interrupted { relay_id, error } => {
            assert_eq!(&relay_id, relays[0].relay.relay_id());
            assert!(matches!(
                error,
                SessionError::Route(RouteError::Closed(Close::Unavailable))
            ));
        }
        other => panic!("expected an interruption, not {other:?}"),
    }
    assert!(matches!(
        session.send(Class::Media, None, vec![1]).await,
        Err(RouteError::Closed(Close::Unavailable))
    ));
    let (relay, second, peers) = joined(&session).await;
    assert_eq!(&relay, relays[1].relay.relay_id());
    assert_ne!(second, first);
    assert!(peers.contains(&listener.label));

    session
        .send(Class::Media, None, b"back".to_vec())
        .await
        .expect("new route");
    // The hub may notice the lost circuit only after the member is back.
    let (mut left, mut heard) = (false, false);
    while !(left && heard) {
        match listener.link.next_frame().await {
            Frame::PeerLeft { label } => {
                assert_eq!(label, first);
                left = true;
            }
            Frame::PeerJoined { label } => assert_eq!(label, second),
            Frame::Deliver { from, payload, .. } => {
                assert_eq!((from, payload.as_slice()), (second, &b"back"[..]));
                heard = true;
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    let requests = host.requests.lock().clone();
    assert_eq!(requests.len(), 2);
    assert!(requests.iter().all(|request| request.renews.is_none()));
    assert_ne!(
        requests[0].holder_public_key, requests[1].holder_public_key,
        "each circuit has its own key"
    );
    soon(session.close()).await;
    assert_eq!(
        listener.link.next_frame().await,
        Frame::PeerLeft { label: second }
    );
}

#[tokio::test]
async fn a_session_renews_its_lease_before_it_ends() {
    let setup = Setup::new().await;
    // The hub's clock stands still, so only the member's own timer asks for renewals.
    let host = Arc::new(Host {
        lease_ms: 300,
        ..Host::new(&setup.issuer)
    });
    let session = start(&setup.hub, &[&setup.relay], &host);
    let (_, label, _) = joined(&session).await;
    for _ in 0..3 {
        renewed(&session).await;
    }
    let requests = host.requests.lock().clone();
    assert!(requests.len() >= 4);
    assert!(requests.windows(2).all(|pair| {
        pair[0].holder_public_key == pair[1].holder_public_key
            && pair[1].renews.is_some()
            && pair[0].renews != pair[1].renews
    }));
    let mut listener = setup.hub.join(&setup.issuer, |_| {}).await;
    assert_eq!(listener.peers, [label]);
    drop(session);
    assert_eq!(listener.link.next_frame().await, Frame::PeerLeft { label });
}

async fn renewed(session: &KaigiSession) {
    match next(session).await {
        SessionEvent::Route(RouteEvent::Renewed) => {}
        other => panic!("expected a renewal, not {other:?}"),
    }
}

#[tokio::test]
async fn a_renewal_that_is_due_waits_until_the_one_before_it_is_confirmed() {
    let setup = Setup::new().await;
    // Each ticket is due for its renewal before the hub can confirm it.
    let host = Arc::new(Host {
        lease_ms: 1,
        ..Host::new(&setup.issuer)
    });
    let session = start(&setup.hub, &[&setup.relay], &host);
    joined(&session).await;
    for _ in 0..5 {
        renewed(&session).await;
    }
    let requests = host.requests.lock().clone();
    assert!(
        requests
            .windows(2)
            .all(|pair| pair[1].renews.is_some() && pair[0].renews != pair[1].renews),
        "each request renews the session that the one before it made"
    );
}

#[tokio::test]
async fn a_session_waits_for_its_issuer_and_ends_when_denied() {
    let setup = Setup::new().await;
    let host = Arc::new(Host {
        unavailable: AtomicU32::new(2),
        ..Host::new(&setup.issuer)
    });
    let session = start(&setup.hub, &[&setup.relay], &host);
    for _ in 0..2 {
        assert!(matches!(
            next(&session).await,
            SessionEvent::Interrupted {
                error: SessionError::Ticket(TicketError::Unavailable),
                ..
            }
        ));
    }
    assert!(matches!(next(&session).await, SessionEvent::Joined { .. }));
    assert_eq!(
        setup.relay.circuits(),
        1,
        "one circuit waited for the ticket"
    );

    let denied = Arc::new(Host {
        denied: true,
        ..Host::new(&setup.issuer)
    });
    let session = start(&setup.hub, &[&setup.relay], &denied);
    assert!(matches!(
        next(&session).await,
        SessionEvent::Ended(SessionError::Ticket(TicketError::Denied))
    ));
    assert!(soon(session.recv()).await.is_none());
}

#[tokio::test]
async fn a_relay_that_cannot_be_used_costs_no_ticket() {
    let setup = Setup::new().await;
    let host = Arc::new(Host::new(&setup.issuer));
    let mut directory = TestRelay::identity().directory();
    directory.relay.certificate.endpoints[0].tls_spki_sha256 = [9; 32];
    let unusable = setup.relay.target_from(&directory);
    let config = config(&setup.hub, vec![unusable, setup.relay.target()]);
    let session = KaigiSession::start(config, Arc::clone(&host)).expect("session");
    assert!(matches!(
        next(&session).await,
        SessionEvent::Interrupted {
            error: SessionError::Route(RouteError::Circuit(_)),
            ..
        }
    ));
    let (relay, ..) = joined(&session).await;
    assert_eq!(&relay, setup.relay.relay.relay_id());
    assert_eq!(host.requests.lock().len(), 1);
}

/// The issuer is away until the first relay's entry has expired. A circuit that waits at that relay
/// must not be taken for one at the next.
#[tokio::test]
async fn a_waiting_circuit_is_not_used_for_another_relay() {
    let hub = Arc::new(TestHub::start(HubLimits::default()).await);
    let issuer = Issuer::new(&hub.identity, 4);
    let relays = [(); 2].map(|()| TestRelay::identity().serve(Behaviour::Bridge(Arc::clone(&hub))));
    let mut directory = relays[0].relay.directory();
    // Time for one circuit. On a machine that needs longer, the session just moves on earlier.
    let now = UNIX_EPOCH.elapsed().expect("time after 1970").as_secs();
    directory.snapshot_valid_until_unix = i64::try_from(now).expect("small time") + 5;
    let host = Arc::new(Host {
        unavailable: AtomicU32::new(u32::MAX),
        ..Host::new(&issuer)
    });
    let targets = vec![relays[0].target_from(&directory), relays[1].target()];
    let session = KaigiSession::start(config(&hub, targets), Arc::clone(&host)).expect("session");
    loop {
        match next(&session).await {
            SessionEvent::Interrupted {
                error: SessionError::Ticket(TicketError::Unavailable),
                ..
            } => {}
            SessionEvent::Interrupted {
                error: SessionError::Route(RouteError::Relay(_)),
                ..
            } => break,
            event => panic!("unexpected {event:?}"),
        }
    }
    host.unavailable.store(0, Ordering::Relaxed);
    let (relay, ..) = joined(&session).await;
    assert_eq!(&relay, relays[1].relay.relay_id());
}

#[tokio::test]
async fn a_relay_cannot_end_a_session_with_any_code() {
    let setup = Setup::new().await;
    let host = Arc::new(Host::new(&setup.issuer));
    for code in [
        Close::Left,
        Close::Refused,
        Close::Expired,
        Close::Revoked,
        Close::Budget,
    ] {
        let lying = TestRelay::identity().serve(Behaviour::Refuse(code));
        let session = start(&setup.hub, &[&lying, &setup.relay], &host);
        match next(&session).await {
            SessionEvent::Interrupted { relay_id, error } => {
                assert_eq!(&relay_id, lying.relay.relay_id());
                assert!(matches!(
                    error,
                    SessionError::Route(RouteError::Closed(given)) if given == code
                ));
            }
            other => panic!("expected an interruption, not {other:?}"),
        }
        assert_eq!(&joined(&session).await.0, setup.relay.relay.relay_id());
    }
}

#[tokio::test]
async fn a_revoked_member_returns_if_its_issuer_still_admits_it() {
    let setup = Setup::new().await;
    let host = Arc::new(Host::new(&setup.issuer));
    let session = start(&setup.hub, &[&setup.relay], &host);
    let (_, first, _) = joined(&session).await;
    let mut issuer = setup.hub.join(&setup.issuer, |_| {}).await;
    assert_eq!(issuer.peers, [first]);
    let named = session
        .shared
        .route
        .borrow()
        .as_ref()
        .expect("route")
        .ticket();
    issuer
        .revoke(&setup.issuer.revocation(1, 0, &[named.session_id]))
        .await;
    loop {
        match next(&session).await {
            SessionEvent::Route(RouteEvent::PeerJoined(_)) => {}
            SessionEvent::Interrupted { error, .. } => {
                assert!(matches!(
                    error,
                    SessionError::Route(RouteError::HubClosed(Close::Revoked))
                ));
                break;
            }
            other => panic!("expected the revocation, not {other:?}"),
        }
    }
    let (_, second, peers) = joined(&session).await;
    assert_ne!(second, first);
    assert_eq!(peers, [issuer.label]);
}

#[tokio::test]
async fn a_revocation_given_while_disconnected_is_sent_on_the_next_route() {
    let setup = Setup::new().await;
    let mut victim = setup.hub.join(&setup.issuer, |_| {}).await;
    let host = Arc::new(Host::new(&setup.issuer));
    let session = start(&setup.hub, &[&setup.relay], &host);
    // This test's runtime has not run the supervisor yet, so no route is open.
    let stranger = Issuer::new(&setup.hub.identity, 1);
    session
        .revoke(stranger.revocation(9, 0, &[]))
        .await
        .expect("kept");
    session
        .revoke(stranger.revocation(8, 0, &[]))
        .await
        .expect("older than the one kept");
    joined(&session).await;
    let kept = || session.shared.kept.borrow().revocation.clone();
    // One that this channel's issuer did not sign is forgotten once a route shows it.
    soon(async {
        while kept().is_some() {
            tokio::task::yield_now().await;
        }
    })
    .await;
    let revocation = setup
        .issuer
        .revocation(1, 0, &[victim.ticket.body.session_id]);
    session.revoke(revocation.clone()).await.expect("sent");
    assert_eq!(kept(), Some(revocation.clone()));
    assert_eq!(evicted(&mut victim).await, Close::Revoked);

    // A new session of the issuer sends what it was given before it had a route.
    let mut victim = setup.hub.join(&setup.issuer, |_| {}).await;
    let session = start(&setup.hub, &[&setup.relay], &host);
    session
        .revoke(
            setup
                .issuer
                .revocation(2, 0, &[victim.ticket.body.session_id]),
        )
        .await
        .expect("kept");
    joined(&session).await;
    assert_eq!(evicted(&mut victim).await, Close::Revoked);
}

/// The issuer can end a call at a moment when its own route is down.
#[tokio::test]
async fn a_closing_session_first_passes_on_a_revocation_that_waits_for_a_route() {
    let setup = Setup::new().await;
    let mut victim = setup.hub.join(&setup.issuer, |_| {}).await;
    let revocation = |sequence| {
        let session = victim.ticket.body.session_id;
        setup.issuer.revocation(sequence, 0, &[session])
    };
    // More failures than there is room for events, which nobody takes any more.
    let host = Arc::new(Host {
        unavailable: AtomicU32::new(20),
        ..Host::new(&setup.issuer)
    });
    let session = start(&setup.hub, &[&setup.relay], &host);
    session.revoke(revocation(1)).await.expect("kept");
    let next = revocation(2);
    soon(session.close()).await;
    assert_eq!(evicted(&mut victim).await, Close::Revoked);

    // Without a ticket there will be no route, so there is nothing to wait for.
    let denied = Arc::new(Host {
        denied: true,
        ..Host::new(&setup.issuer)
    });
    let session = start(&setup.hub, &[&setup.relay], &denied);
    session.revoke(next).await.expect("kept");
    soon(session.close()).await;
}

/// Read a session's records up to its close code.
async fn evicted(member: &mut Member) -> Close {
    loop {
        match soon(member.link.next()).await {
            Some((kind @ Kind::HubClose, body)) => return member.link.close_code(kind, &body),
            Some(_) => {}
            None => panic!("the hub closed without a reason"),
        }
    }
}

#[tokio::test]
async fn a_session_needs_a_relay_and_room_for_an_event() {
    let setup = Setup::new().await;
    let host = Arc::new(Host::new(&setup.issuer));
    for (relays, event_queue) in [(vec![], 1), (vec![setup.relay.target()], 0)] {
        let refused = KaigiSession::start(
            SessionConfig {
                hub_public_key: *setup.hub.identity.public_key(),
                relays,
                limits: RouteLimits::default(),
                retry: Retry::default(),
                event_queue,
            },
            Arc::clone(&host),
        );
        assert_eq!(
            refused.expect_err("unusable configuration").kind(),
            io::ErrorKind::InvalidInput
        );
    }
}
