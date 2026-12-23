//! Bounded admission for Soracloud tenant traffic.
//!
//! Tenant code and tenant clients decide how long a hosted exchange lasts, so their requests
//! never share permits with transactions, queries or reads. A lane limits all requests together,
//! each service and each remote end. A response body returns its permit when it ends, when the
//! client goes away, or when the hold deadline passes, whichever comes first.

use std::{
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
use parking_lot::Mutex;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::shares::{Share, Shares};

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
    /// Requests of one remote end: a client address, or the peer at the other end.
    pub per_remote: usize,
}

/// Permits for one direction of tenant traffic.
#[derive(Clone, Debug)]
pub struct TenantLane {
    global: Arc<Semaphore>,
    capacity: usize,
    services: Shares,
    remotes: Shares,
}

/// One of the lane's global permits, counted against its remote end. The service is not known yet.
#[derive(Debug)]
pub struct TenantLaneSlot {
    _global: OwnedSemaphorePermit,
    _remote: Share,
}

/// One request's place in the lane, counted against its service too.
#[derive(Debug)]
pub struct TenantLanePermit {
    _slot: TenantLaneSlot,
    _service: Share,
}

impl TenantLane {
    /// Create a lane within `limits`.
    pub fn new(limits: LaneLimits) -> Self {
        let share = |limit: usize| Shares::new(u64::try_from(limit).unwrap_or(u64::MAX));
        Self {
            global: Arc::new(Semaphore::new(limits.total)),
            capacity: limits.total,
            services: share(limits.per_service),
            remotes: share(limits.per_remote),
        }
    }

    /// Take a global permit and the share of `remote` without waiting.
    pub fn try_enter(&self, remote: impl Into<String>) -> Option<TenantLaneSlot> {
        let permit = Arc::clone(&self.global).try_acquire_owned().ok()?;
        Some(TenantLaneSlot {
            _global: permit,
            _remote: self.remotes.try_take(remote, 1)?,
        })
    }

    /// Count an entered request against `service`, or give its slot back.
    pub fn try_claim(&self, slot: TenantLaneSlot, service: &str) -> Option<TenantLanePermit> {
        Some(TenantLanePermit {
            _slot: slot,
            _service: self.services.try_take(service, 1)?,
        })
    }

    /// Take a global permit and the shares of `remote` and `service` without waiting.
    pub fn try_acquire(
        &self,
        remote: impl Into<String>,
        service: &str,
    ) -> Option<TenantLanePermit> {
        self.try_enter(remote)
            .and_then(|slot| self.try_claim(slot, service))
    }

    /// Most requests the lane holds at once.
    #[cfg(feature = "connect")]
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Global permits nobody holds.
    #[cfg(test)]
    pub fn available_permits(&self) -> usize {
        self.global.available_permits()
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
        let Held { state, waker } = &mut *held;
        let Some(live) = state.as_mut() else {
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
        self.held
            .lock()
            .state
            .as_ref()
            .is_some_and(|state| state.queued.is_empty() && state.body.is_end_stream())
    }

    fn size_hint(&self) -> SizeHint {
        let held = self.held.lock();
        let Some(state) = held.state.as_ref() else {
            return SizeHint::default();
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

    fn lane(total: usize, per_service: usize, per_remote: usize) -> TenantLane {
        TenantLane::new(LaneLimits {
            total,
            per_service,
            per_remote,
        })
    }

    #[test]
    fn one_service_cannot_take_another_services_permits() {
        let lane = lane(4, 2, 4);
        let busy = [
            lane.try_acquire("client", "a").unwrap(),
            lane.try_acquire("client", "a").unwrap(),
        ];
        assert!(
            lane.try_acquire("client", "a").is_none(),
            "service `a` has its share"
        );
        assert_eq!(lane.available_permits(), 2, "the refused slot was returned");
        assert_eq!(lane.remotes.held("client"), 2, "and so was its share");
        let other = lane
            .try_acquire("client", "b")
            .expect("service `b` still has room");
        drop(busy);
        assert!(lane.try_acquire("client", "a").is_some());
        drop(other);
        assert_eq!(lane.available_permits(), 4);
    }

    #[test]
    fn one_remote_end_cannot_fill_the_lane_through_many_services() {
        let lane = lane(4, 2, 2);
        let _slow = [
            lane.try_acquire("slow", "a").unwrap(),
            lane.try_acquire("slow", "b").unwrap(),
        ];
        assert!(lane.try_enter("slow").is_none());
        assert_eq!(
            lane.available_permits(),
            2,
            "the refused permit was returned"
        );
        assert!(lane.try_acquire("other", "a").is_some());
    }

    #[test]
    fn the_global_limit_bounds_all_requests_together() {
        let lane = lane(2, 2, 2);
        let _held = [
            lane.try_acquire("client", "a").unwrap(),
            lane.try_acquire("other", "b").unwrap(),
        ];
        assert!(lane.try_enter("third").is_none());
        assert_eq!(lane.remotes.held("third"), 0);
    }

    #[tokio::test]
    async fn a_live_body_keeps_its_permit_until_it_is_dropped() {
        let lane = lane(1, 1, 1);
        let response = hold_in_response_body(
            endless(b"partial"),
            lane.try_acquire("client", "a").unwrap(),
            bounds(1_024),
        );
        let mut body = response.into_body();
        let frame = body.frame().await.unwrap().unwrap().into_data().unwrap();
        assert_eq!(frame.as_ref(), b"partial");
        assert!(lane.try_enter("client").is_none());
        drop(body);
        assert!(
            lane.try_enter("client").is_some(),
            "dropping the body is enough"
        );
    }

    #[tokio::test]
    async fn a_finished_body_returns_its_permit_before_it_is_dropped() {
        let lane = lane(1, 1, 1);
        let response = hold_in_response_body(
            Response::new(Body::from("done")),
            lane.try_acquire("client", "a").unwrap(),
            bounds(4),
        );
        assert_eq!(response.body().size_hint().exact(), Some(4));
        let mut body = response.into_body();
        assert!(body.frame().await.unwrap().is_ok());
        assert!(body.frame().await.is_none());
        assert!(lane.try_enter("client").is_some());
    }

    #[tokio::test(start_paused = true)]
    async fn an_idle_stream_ends_at_the_hold_deadline() {
        let lane = lane(1, 1, 1);
        let response = hold_in_response_body(
            endless(b"first"),
            lane.try_acquire("client", "a").unwrap(),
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
        assert!(lane.try_enter("client").is_some());
    }

    #[tokio::test(start_paused = true)]
    async fn a_client_that_never_reads_loses_the_permit_at_the_hold_deadline() {
        let lane = lane(1, 1, 1);
        let _unread = hold_in_response_body(
            Response::new(Body::from("unread")),
            lane.try_acquire("client", "a").unwrap(),
            bounds(1_024),
        );
        tokio::time::sleep(HOLD - Duration::from_millis(1)).await;
        assert!(lane.try_enter("client").is_none());
        tokio::time::sleep(Duration::from_millis(2)).await;
        assert!(lane.try_enter("client").is_some());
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
