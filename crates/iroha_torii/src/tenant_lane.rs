//! Bounded admission for Soracloud tenant traffic.
//!
//! Tenant code and tenant clients decide how long a hosted exchange lasts, so their requests
//! never share permits with transactions, queries or reads. A lane limits all requests together,
//! each service and each client. The lanes between nodes limit each peer too. A response body
//! returns its permit when it ends, when the client goes away, or when the hold deadline passes,
//! whichever comes first.

use std::{
    net::IpAddr,
    pin::Pin,
    sync::{Arc, Weak},
    task::{Context, Poll, Waker},
    time::Duration,
};

use axum::{
    body::{Body, Bytes, HttpBody},
    response::Response,
};
use hyper::body::{Frame, SizeHint};
#[cfg(feature = "connect")]
use iroha_model_base::peer::PeerId;
use parking_lot::Mutex;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::shares::{Share, Shares, client_key};

/// Largest piece of a buffered body handed to the HTTP writer at once.
///
/// The writer keeps a piece until the client reads it, so a stalled client can retain one piece
/// after the hold deadline instead of the whole body.
const HELD_BODY_CHUNK_BYTES: usize = 64 * 1024;

/// How many requests a lane holds at once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LaneLimits {
    /// All requests together.
    pub total: usize,
    /// Requests of one service.
    pub per_service: usize,
    /// Requests of one client address. Requests without an address count together.
    pub per_client: usize,
}

/// Permits for one direction of tenant traffic.
#[derive(Clone, Debug)]
pub struct TenantLane {
    global: Arc<Semaphore>,
    services: Shares,
    clients: Shares,
}

/// One of the lane's global permits, counted against its client. The service is not known yet.
#[derive(Debug)]
pub struct TenantLaneSlot {
    _global: OwnedSemaphorePermit,
    _client: Share,
}

/// One request's place in the lane, counted against its service too.
#[derive(Debug)]
pub struct TenantLanePermit {
    _slot: TenantLaneSlot,
    _service: Share,
}

/// Count single requests against shares of `limit`.
fn request_shares(limit: usize) -> Shares {
    Shares::new(u64::try_from(limit).unwrap_or(u64::MAX))
}

impl TenantLane {
    /// Create a lane within `limits`.
    pub fn new(limits: LaneLimits) -> Self {
        Self {
            global: Arc::new(Semaphore::new(limits.total)),
            services: request_shares(limits.per_service),
            clients: request_shares(limits.per_client),
        }
    }

    /// Take a global permit and the share of `client` without waiting.
    pub fn try_enter(&self, client: Option<IpAddr>) -> Option<TenantLaneSlot> {
        let permit = Arc::clone(&self.global).try_acquire_owned().ok()?;
        Some(TenantLaneSlot {
            _global: permit,
            _client: self.clients.try_take(client_key(client), 1)?,
        })
    }

    /// Count an entered request against `service`, or give its slot back.
    pub fn try_claim(&self, slot: TenantLaneSlot, service: &str) -> Option<TenantLanePermit> {
        Some(TenantLanePermit {
            _slot: slot,
            _service: self.services.try_take(service, 1)?,
        })
    }

    /// Take a global permit and the shares of `client` and `service` without waiting.
    #[cfg(any(test, feature = "connect"))]
    pub fn try_acquire(&self, client: Option<IpAddr>, service: &str) -> Option<TenantLanePermit> {
        self.try_enter(client)
            .and_then(|slot| self.try_claim(slot, service))
    }

    /// Global permits nobody holds.
    #[cfg(test)]
    pub fn available_permits(&self) -> usize {
        self.global.available_permits()
    }
}

/// Permits for one direction of the tenant traffic between nodes.
///
/// The client counts here as it does at the public gateway. Without its share, a few slow clients
/// could occupy the exchange between two nodes for every service whose replicas run elsewhere.
#[cfg(feature = "connect")]
#[derive(Clone, Debug)]
pub struct PeerLane {
    lane: TenantLane,
    peers: Shares,
    capacity: usize,
}

/// One request's place in a [`PeerLane`], counted against its client, its service and its peer.
#[cfg(feature = "connect")]
#[derive(Debug)]
pub struct PeerLanePermit {
    _permit: TenantLanePermit,
    _peer: Share,
}

#[cfg(feature = "connect")]
impl PeerLane {
    /// Create a lane within `limits` that holds at most `per_peer` requests of one peer.
    pub fn new(limits: LaneLimits, per_peer: usize) -> Self {
        Self {
            lane: TenantLane::new(limits),
            peers: request_shares(per_peer),
            capacity: limits.total,
        }
    }

    /// Take a permit and the shares of `peer`, `client` and `service` without waiting.
    pub fn try_acquire(
        &self,
        peer: &PeerId,
        client: Option<IpAddr>,
        service: &str,
    ) -> Option<PeerLanePermit> {
        Some(PeerLanePermit {
            _permit: self.lane.try_acquire(client, service)?,
            _peer: self.peers.try_take(peer.to_string(), 1)?,
        })
    }

    /// Most requests the lane holds at once.
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Permits nobody holds.
    #[cfg(test)]
    pub fn available_permits(&self) -> usize {
        self.lane.available_permits()
    }
}

/// How much of a tenant response Torii passes on, and for how long.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResponseBodyBounds {
    /// Most data bytes the client may receive.
    pub max_bytes: usize,
    /// Longest time the body may keep its permits.
    pub hold: Duration,
}

struct HeldState<G> {
    body: Body,
    queued: Bytes,
    remaining: usize,
    _guard: G,
}

struct Held<G> {
    state: Option<HeldState<G>>,
    /// The body ended by itself, and not at a bound.
    finished: bool,
    waker: Option<Waker>,
}

struct HeldBody<G> {
    held: Arc<Mutex<Held<G>>>,
    expiry: tokio::task::AbortHandle,
}

/// Keep `guard` for as long as the response body is live, within `bounds`.
///
/// Trailers are dropped: a tenant could use them to forge fields that Torii removes from the
/// response headers. A body that exceeds its byte limit or its hold deadline ends in an error,
/// which closes the client connection instead of presenting a truncated body as complete.
pub fn hold_in_response_body<G: Send + 'static>(
    response: Response,
    guard: G,
    bounds: ResponseBodyBounds,
) -> Response {
    let (parts, body) = response.into_parts();
    let held = Arc::new(Mutex::new(Held {
        state: Some(HeldState {
            body,
            queued: Bytes::new(),
            remaining: bounds.max_bytes,
            _guard: guard,
        }),
        finished: false,
        waker: None,
    }));
    let expiry = tokio::spawn(expire(Arc::downgrade(&held), bounds.hold)).abort_handle();
    Response::from_parts(parts, Body::new(HeldBody { held, expiry }))
}

async fn expire<G: Send + 'static>(held: Weak<Mutex<Held<G>>>, hold: Duration) {
    tokio::time::sleep(hold).await;
    let Some(held) = held.upgrade() else { return };
    let (state, waker) = {
        let mut held = held.lock();
        (held.state.take(), held.waker.take())
    };
    drop(state);
    // A stalled client or an idle tenant stream is not polling, so tell it that the body ended.
    if let Some(waker) = waker {
        waker.wake();
    }
}

fn next_piece(queued: &mut Bytes) -> Bytes {
    let piece = queued.split_to(queued.len().min(HELD_BODY_CHUNK_BYTES));
    // Copy so that the piece does not keep the rest of the allocation alive.
    Bytes::copy_from_slice(&piece)
}

impl<G: Send + 'static> HttpBody for HeldBody<G> {
    type Data = Bytes;
    type Error = std::io::Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Self::Error>>> {
        let mut held = self.held.lock();
        let Held {
            state,
            finished,
            waker,
        } = &mut *held;
        let Some(live) = state.as_mut() else {
            if *finished {
                return Poll::Ready(None);
            }
            return Poll::Ready(Some(Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "the tenant response body ended at its hold deadline",
            ))));
        };
        let failure = loop {
            if !live.queued.is_empty() {
                return Poll::Ready(Some(Ok(Frame::data(next_piece(&mut live.queued)))));
            }
            match Pin::new(&mut live.body).poll_frame(context) {
                Poll::Pending => {
                    *waker = Some(context.waker().clone());
                    return Poll::Pending;
                }
                Poll::Ready(None) => {
                    *state = None;
                    *finished = true;
                    return Poll::Ready(None);
                }
                Poll::Ready(Some(Err(error))) => break std::io::Error::other(error),
                Poll::Ready(Some(Ok(frame))) => {
                    let Ok(data) = frame.into_data() else {
                        continue;
                    };
                    let Some(remaining) = live.remaining.checked_sub(data.len()) else {
                        break std::io::Error::new(
                            std::io::ErrorKind::FileTooLarge,
                            "the tenant response body exceeds its limit",
                        );
                    };
                    live.remaining = remaining;
                    if data.len() <= HELD_BODY_CHUNK_BYTES {
                        return Poll::Ready(Some(Ok(Frame::data(data))));
                    }
                    live.queued = data;
                }
            }
        };
        *state = None;
        Poll::Ready(Some(Err(failure)))
    }

    fn is_end_stream(&self) -> bool {
        let held = self.held.lock();
        held.state.as_ref().map_or(held.finished, |state| {
            state.queued.is_empty() && state.body.is_end_stream()
        })
    }

    fn size_hint(&self) -> SizeHint {
        let held = self.held.lock();
        let Some(state) = held.state.as_ref() else {
            return if held.finished {
                SizeHint::with_exact(0)
            } else {
                SizeHint::default()
            };
        };
        let queued = u64::try_from(state.queued.len()).unwrap_or(u64::MAX);
        let body = state.body.size_hint();
        let mut hint = SizeHint::new();
        hint.set_lower(body.lower().saturating_add(queued));
        if let Some(upper) = body.upper().and_then(|upper| upper.checked_add(queued)) {
            hint.set_upper(upper);
        }
        hint
    }
}

impl<G> Drop for HeldBody<G> {
    fn drop(&mut self) {
        self.expiry.abort();
        // The expiry task can still own the allocation until the runtime polls it again.
        self.held.lock().state = None;
    }
}

#[cfg(test)]
mod tests {
    use axum::body::to_bytes;
    use futures::StreamExt as _;
    use http_body_util::BodyExt as _;

    use super::*;

    const HOLD: Duration = Duration::from_secs(120);

    fn bounds(max_bytes: usize) -> ResponseBodyBounds {
        ResponseBodyBounds {
            max_bytes,
            hold: HOLD,
        }
    }

    fn endless(first: &'static [u8]) -> Response {
        Response::new(Body::from_stream(
            futures::stream::once(
                async move { Ok::<_, std::io::Error>(Bytes::from_static(first)) },
            )
            .chain(futures::stream::pending()),
        ))
    }

    fn lane(total: usize, per_service: usize, per_client: usize) -> TenantLane {
        TenantLane::new(LaneLimits {
            total,
            per_service,
            per_client,
        })
    }

    /// The address of one test client.
    fn client(last: u8) -> Option<IpAddr> {
        Some(IpAddr::from([192, 0, 2, last]))
    }

    #[test]
    fn one_service_cannot_take_another_services_permits() {
        let lane = lane(4, 2, 4);
        let busy = [
            lane.try_acquire(client(1), "a").unwrap(),
            lane.try_acquire(client(1), "a").unwrap(),
        ];
        assert!(
            lane.try_acquire(client(1), "a").is_none(),
            "service `a` has its share"
        );
        assert_eq!(lane.available_permits(), 2, "the refused slot was returned");
        assert_eq!(
            lane.clients.held(&client_key(client(1))),
            2,
            "and so was its share"
        );
        let other = lane
            .try_acquire(client(1), "b")
            .expect("service `b` still has room");
        drop(busy);
        assert!(lane.try_acquire(client(1), "a").is_some());
        drop(other);
        assert_eq!(lane.available_permits(), 4);
    }

    #[test]
    fn one_client_cannot_fill_the_lane_through_many_services() {
        let lane = lane(4, 2, 2);
        let _slow = [
            lane.try_acquire(client(1), "a").unwrap(),
            lane.try_acquire(client(1), "b").unwrap(),
        ];
        assert!(lane.try_enter(client(1)).is_none());
        assert_eq!(
            lane.available_permits(),
            2,
            "the refused permit was returned"
        );
        assert!(lane.try_acquire(client(2), "a").is_some());
    }

    #[test]
    fn a_whole_ipv6_network_and_all_unknown_addresses_are_one_client_each() {
        let lane = lane(4, 4, 1);
        let host = |address: &str| Some(address.parse::<IpAddr>().unwrap());
        let _held = [
            lane.try_enter(host("2001:db8:1:2::1")).unwrap(),
            lane.try_enter(None).unwrap(),
        ];
        assert!(lane.try_enter(host("2001:db8:1:2:ffff::9")).is_none());
        assert!(lane.try_enter(None).is_none());
        assert!(lane.try_enter(host("2001:db8:1:3::1")).is_some());
    }

    #[test]
    fn the_global_limit_bounds_all_requests_together() {
        let lane = lane(2, 2, 2);
        let _held = [
            lane.try_acquire(client(1), "a").unwrap(),
            lane.try_acquire(client(2), "b").unwrap(),
        ];
        assert!(lane.try_enter(client(3)).is_none());
        assert_eq!(lane.clients.held(&client_key(client(3))), 0);
    }

    #[cfg(feature = "connect")]
    #[test]
    fn a_lane_between_nodes_limits_the_client_the_service_and_the_peer() {
        let peer = |seed: u8| {
            let key =
                iroha_crypto::KeyPair::from_seed(vec![seed; 32], iroha_crypto::Algorithm::Ed25519);
            PeerId::from(key.public_key().clone())
        };
        let lane = PeerLane::new(
            LaneLimits {
                total: 6,
                per_service: 3,
                per_client: 1,
            },
            2,
        );
        assert_eq!(lane.capacity(), 6);
        let first = lane.try_acquire(&peer(1), client(1), "a").unwrap();
        assert!(
            lane.try_acquire(&peer(2), client(1), "b").is_none(),
            "a client keeps its one share whichever peer and service it uses"
        );
        let _second = lane.try_acquire(&peer(1), client(2), "a").unwrap();
        assert!(
            lane.try_acquire(&peer(1), client(3), "b").is_none(),
            "the peer has its share"
        );
        assert_eq!(lane.available_permits(), 4, "a refusal returns every share");
        let _third = lane.try_acquire(&peer(2), client(3), "a").unwrap();
        assert!(
            lane.try_acquire(&peer(2), client(4), "a").is_none(),
            "the service has its share"
        );
        assert!(lane.try_acquire(&peer(2), client(4), "b").is_some());
        drop(first);
        assert!(lane.try_acquire(&peer(1), client(1), "a").is_some());
    }

    #[tokio::test]
    async fn a_live_body_keeps_its_permit_until_it_is_dropped() {
        let lane = lane(1, 1, 1);
        let response = hold_in_response_body(
            endless(b"partial"),
            lane.try_acquire(client(1), "a").unwrap(),
            bounds(1_024),
        );
        let mut body = response.into_body();
        let frame = body.frame().await.unwrap().unwrap().into_data().unwrap();
        assert_eq!(frame.as_ref(), b"partial");
        assert!(lane.try_enter(client(1)).is_none());
        drop(body);
        assert!(
            lane.try_enter(client(1)).is_some(),
            "dropping the body is enough"
        );
    }

    #[tokio::test]
    async fn a_finished_body_returns_its_permit_before_it_is_dropped() {
        let lane = lane(1, 1, 1);
        let response = hold_in_response_body(
            Response::new(Body::from("done")),
            lane.try_acquire(client(1), "a").unwrap(),
            bounds(4),
        );
        assert_eq!(response.body().size_hint().exact(), Some(4));
        let mut body = response.into_body();
        assert!(body.frame().await.unwrap().is_ok());
        assert!(body.frame().await.is_none());
        assert!(lane.try_enter(client(1)).is_some());
        assert!(body.is_end_stream());
        assert_eq!(body.size_hint().exact(), Some(0));
        assert!(
            body.frame().await.is_none(),
            "a finished body stays finished, and does not turn into an expired one"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn an_idle_stream_ends_at_the_hold_deadline() {
        let lane = lane(1, 1, 1);
        let response = hold_in_response_body(
            endless(b"first"),
            lane.try_acquire(client(1), "a").unwrap(),
            bounds(1_024),
        );
        let mut body = response.into_body();
        assert!(body.frame().await.unwrap().is_ok());
        let started = tokio::time::Instant::now();
        let error = body
            .frame()
            .await
            .expect("an expired body is not a finished body")
            .expect_err("the hold deadline ends the stream");
        assert_eq!(started.elapsed(), HOLD);
        assert!(error.to_string().contains("hold deadline"));
        assert!(lane.try_enter(client(1)).is_some());
    }

    #[tokio::test(start_paused = true)]
    async fn a_client_that_never_reads_loses_the_permit_at_the_hold_deadline() {
        let lane = lane(1, 1, 1);
        let _unread = hold_in_response_body(
            Response::new(Body::from("unread")),
            lane.try_acquire(client(1), "a").unwrap(),
            bounds(1_024),
        );
        tokio::time::sleep(HOLD.saturating_sub(Duration::from_millis(1))).await;
        assert!(lane.try_enter(client(1)).is_none());
        tokio::time::sleep(Duration::from_millis(2)).await;
        assert!(lane.try_enter(client(1)).is_some());
    }

    #[tokio::test]
    async fn a_body_past_its_limit_fails_instead_of_ending_early() {
        for (limit, delivered) in [(6, true), (5, false)] {
            let response =
                hold_in_response_body(Response::new(Body::from("sixsix")), (), bounds(limit));
            assert_eq!(to_bytes(response.into_body(), 64).await.is_ok(), delivered);
        }
    }

    #[tokio::test]
    async fn large_buffers_are_split_into_independent_pieces() {
        let data: Vec<u8> = (0..HELD_BODY_CHUNK_BYTES * 2 + 7)
            .map(|index| u8::try_from(index % 251).unwrap())
            .collect();
        let response = hold_in_response_body(
            Response::new(Body::from(data.clone())),
            (),
            bounds(data.len()),
        );
        let expected = u64::try_from(data.len()).unwrap();
        assert_eq!(response.body().size_hint().exact(), Some(expected));
        let mut body = response.into_body();
        let mut received = Vec::new();
        while let Some(frame) = body.frame().await {
            let piece = frame.unwrap().into_data().unwrap();
            assert!(piece.len() <= HELD_BODY_CHUNK_BYTES);
            received.extend_from_slice(&piece);
            assert_eq!(
                body.size_hint().exact(),
                Some(expected - u64::try_from(received.len()).unwrap())
            );
        }
        assert_eq!(received, data);
    }
}
