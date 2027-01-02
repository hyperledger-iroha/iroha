//! A peer can miss a whole public incarnation while replaying Global. Once the live
//! route is gone, answer its ordinary Status, sync and row requests from immutable
//! committed frames. No signer, safety record, writable store or lane driver is opened.

use std::{
    collections::BTreeMap,
    io,
    sync::{Arc, atomic::Ordering},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use iroha_allocation::AllocationReservation;
use iroha_data_model::block::consensus::SumeragiRootScope;
use iroha_sumeragi::{
    message::WireMessage,
    types::{Hash32, PublicKey},
};
use parking_lot::Mutex;

use super::{Inner, LaneRunnerInputs};
use crate::{
    execution_attempt::ExecutionAttemptError as Attempt,
    state::is_stable_state_view_generation,
    sumeragi::{
        crypto::core_key,
        driver::serve::ServeLimits,
        lanes::store::LaneFrameRead,
        net::{LaneHistorySink, Routed},
        schedule::scheduled_committee,
    },
};

mod authority;
mod response;
use authority::{Authority, Resolver};
use response::{Request, Response};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Query {
    instance: Hash32,
    height: u64,
    request: Request,
}

// One pending metadata request and one payload per authorized peer, independent
// of the number of retired lanes. No caller can queue a body or supply a route.
#[derive(Default)]
struct Pending {
    metadata: Option<Query>,
    payload: Option<Query>,
}

struct Inbox {
    global: Hash32,
    frame_limit: usize,
    max_peers: usize,
    peers: Mutex<BTreeMap<PublicKey, Pending>>,
    worker: thread::Thread,
}

impl LaneHistorySink for Inbox {
    fn request(&self, from: &PublicKey, instance: Hash32, bytes: &[u8]) -> Routed {
        if instance == self.global
            || !self
                .peers
                .try_lock()
                .is_some_and(|peers| peers.contains_key(from))
        {
            return Routed::UnknownInstance;
        }
        let Ok(message) = WireMessage::decode(bytes, self.frame_limit) else {
            return Routed::Refused;
        };
        if *message.instance() != instance {
            return Routed::Refused;
        }
        let (height, request) = match message {
            // A peer with no first QC has no sync target. Return the original
            // certificate for its *current* height, never a synthetic Status.
            WireMessage::Status(s) if !cfg!(all(test, sumeragi_core_mutation = "HC884")) => {
                (s.height, Request::Certificate)
            }
            WireMessage::SyncRequest(s) if s.max_count != 0 && s.max_bytes != 0 => {
                (s.from_height, Request::Sync)
            }
            WireMessage::PayloadRequest(p) => (p.height, Request::Payload(p.block_hash)),
            _ => return Routed::UnknownInstance,
        };
        let Some(mut peers) = self.peers.try_lock() else {
            return Routed::Refused;
        };
        let payload = matches!(request, Request::Payload(_));
        if peers
            .values()
            .filter(|p| {
                if payload {
                    p.payload.is_some()
                } else {
                    p.metadata.is_some()
                }
            })
            .count()
            >= self.max_peers
        {
            return Routed::Refused;
        }
        let Some(peer) = peers.get_mut(from) else {
            return Routed::UnknownInstance;
        };
        let slot = if payload {
            &mut peer.payload
        } else {
            &mut peer.metadata
        };
        if height == 0 || slot.is_some() {
            return Routed::Refused;
        }
        *slot = Some(Query {
            instance,
            height,
            request,
        });
        drop(peers);
        self.worker.unpark();
        Routed::Delivered
    }
}

struct Job {
    query: Query,
    resolver: Resolver,
    read: Option<LaneFrameRead>,
    refusal: Option<Attempt<io::Error>>,
    response: Option<Response>,
    _credit: AllocationReservation,
}

struct Peer {
    tokens: i128,
    fractional: u128,
    at: Instant,
    job: Option<Box<Job>>,
    // A retired merged prefix cannot grow. Reuse its pinned credential for the
    // subsequent row request, but keep no open reader after delivery.
    authority: Option<Authority>,
    last_delivery: Instant,
}

impl Peer {
    fn new(limits: ServeLimits, now: Instant) -> Self {
        Self {
            tokens: limits.burst_bytes.into(),
            fractional: 0,
            at: now,
            job: None,
            authority: None,
            last_delivery: now,
        }
    }

    fn refill(&mut self, limits: ServeLimits, now: Instant) {
        // A short idle grace joins the first QC to its payload request. Do not
        // retain a funded archive payload indefinitely for a disconnected peer.
        if self.job.is_none()
            && now.saturating_duration_since(self.last_delivery) >= Duration::from_secs(5)
        {
            self.authority = None;
        }
        let elapsed = now.saturating_duration_since(self.at).as_nanos();
        if elapsed != 0 {
            self.at = now;
            let gained = elapsed
                .saturating_mul(u128::from(limits.bytes_per_sec))
                .saturating_add(self.fractional);
            let gain = gained / 1_000_000_000;
            self.tokens = self
                .tokens
                .saturating_add(i128::try_from(gain).unwrap_or(i128::MAX))
                .min(i128::from(limits.burst_bytes));
            self.fractional = if self.tokens == i128::from(limits.burst_bytes) {
                0
            } else {
                gained % 1_000_000_000
            };
        }
    }

    // Inspect only the exact owned leaf before doing any chain-wide work. Its
    // presence can save a scan for an unknown id but never grants authority.
    fn begin(&mut self, inputs: &LaneRunnerInputs, query: Query) -> io::Result<()> {
        let path = LaneFrameRead::path(inputs.stores.root(), query.instance, query.height);
        let dir = iroha_fs::OwnerDirectory::open(path.parent().expect("lane directory"))?;
        if dir
            .open_regular_optional(path.file_name().expect("frame"))?
            .is_none()
        {
            return Ok(());
        }
        if self
            .authority
            .as_ref()
            .is_some_and(|a| a.schedule.instance() != query.instance)
        {
            self.authority = None;
        }
        let credit = inputs
            .state
            .ivm_execution_budget()
            .try_reserve_bytes(size_of::<Job>())
            .map_err(io::Error::other)?;
        self.job = Some(Box::new(Job {
            query,
            resolver: Resolver::new(inputs, query.instance),
            read: None,
            refusal: None,
            response: None,
            _credit: credit,
        }));
        Ok(())
    }

    fn poll(
        &mut self,
        inputs: &LaneRunnerInputs,
        peer: &PublicKey,
        generation: u64,
    ) -> Result<bool, Attempt<io::Error>> {
        let Some(job) = &mut self.job else {
            return Ok(true);
        };
        let query = job.query;
        if self.authority.is_none() {
            let std::task::Poll::Ready(resolved) = job.resolver.poll(inputs)? else {
                return Ok(false);
            };
            self.authority = resolved;
        }
        let Some(authority) = &self.authority else {
            return Ok(true);
        };
        if authority.schedule.instance() != query.instance || query.height > authority.merged {
            return Ok(true);
        }
        if job.response.is_none() {
            if job.read.is_none() {
                let path = LaneFrameRead::path(inputs.stores.root(), query.instance, query.height);
                job.read = Some(LaneFrameRead::open(
                    &path,
                    query.height,
                    inputs.crypto.clone(),
                    inputs.state.ivm_execution_budget(),
                    Arc::clone(&authority.schedule),
                )?);
            }
            let (body, qc) = job.read.as_mut().expect("pinned historical frame").poll()?;
            if !authority.matches_frontier(&qc) {
                return Err(
                    io::Error::other("historical frame is not on the merged frontier").into(),
                );
            }
            job.response = Some(Response::new(query.request, body, qc)?);
        }
        // Authority may have changed while authenticating an old frame. The
        // worker rejoins the new committee before polling even an existing ticket.
        if !is_stable_state_view_generation(generation, inputs.state.state_view_generation())
            || inputs.state.kura().native_consensus_gate().is_closed()
        {
            return Ok(false);
        }
        let (done, bytes) = job
            .response
            .as_mut()
            .expect("authenticated response")
            .poll(
                &*inputs.net,
                &inputs.state.ivm_execution_budget(),
                &*inputs.crypto,
                peer,
                || {
                    is_stable_state_view_generation(
                        generation,
                        inputs.state.state_view_generation(),
                    ) && !inputs.state.kura().native_consensus_gate().is_closed()
                },
            )?;
        self.tokens -= i128::from(bytes);
        if bytes > 0 {
            self.last_delivery = Instant::now();
        }
        Ok(done)
    }
}

// Refresh on every publication and discard the work of a removed reader
// outside the inbox lock. An unavailable projection is never a stale grant.
fn refresh(
    inputs: &LaneRunnerInputs,
    inbox: &Inbox,
    peers: &mut BTreeMap<PublicKey, Peer>,
) -> Option<(u64, Vec<PublicKey>)> {
    let generation = inputs.state.state_view_generation();
    let next = {
        let view = inputs.state.try_view_once().ok()?;
        let height = u64::try_from(view.height()).ok()?.checked_add(1)?;
        scheduled_committee(view.world(), height).ok()?
    };
    let own = inputs.key_pair.public_key();
    let members = next
        .iter()
        .filter(|p| p.public_key() != own)
        .map(|p| core_key(p.public_key()))
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    if !is_stable_state_view_generation(generation, inputs.state.state_view_generation()) {
        return None;
    }
    peers.retain(|peer, _| members.contains(peer));
    let mut allowed = inbox.peers.lock();
    allowed.retain(|peer, _| members.contains(peer));
    for peer in &members {
        allowed.entry(peer.clone()).or_default();
        peers
            .entry(peer.clone())
            .or_insert_with(|| Peer::new(inputs.driver.serve, Instant::now()));
    }
    Some((generation, members))
}

fn run(inner: &Inner, inbox: &Inbox) {
    let inputs = &inner.inputs;
    let gate = inputs.state.kura().native_consensus_gate();
    let limits = inputs.driver.serve;
    let mut peers = BTreeMap::new();
    let mut cut: Option<(u64, Vec<PublicKey>)> = None;
    let mut cursor = 0;
    while !inner.stop.load(Ordering::Acquire) && !gate.is_closed() {
        if !cut.as_ref().is_some_and(|(g, _)| {
            is_stable_state_view_generation(*g, inputs.state.state_view_generation())
        }) {
            cut = refresh(inputs, inbox, &mut peers);
        }
        let Some((generation, ref members)) = cut else {
            thread::park_timeout(Duration::from_millis(50));
            continue;
        };
        let mut active = peers.values().filter(|p| p.job.is_some()).count();
        // Resume at the next reader even if a new publication interrupts a round.
        for _ in 0..members.len() {
            if inner.stop.load(Ordering::Acquire)
                || !is_stable_state_view_generation(
                    generation,
                    inputs.state.state_view_generation(),
                )
            {
                break;
            }
            let Some(_operation) = gate.enter() else {
                return;
            };
            cursor %= members.len();
            let key = &members[cursor];
            cursor += 1;
            let peer = peers.get_mut(key).expect("member of refreshed committee");
            peer.refill(limits, Instant::now());
            if peer.tokens <= 0 {
                continue;
            }
            if peer.job.is_none() && active < limits.max_peers {
                let next = inbox
                    .peers
                    .lock()
                    .get_mut(key)
                    .and_then(|p| p.payload.take().or_else(|| p.metadata.take()));
                if let Some(query) = next {
                    // An absent or unadmitted request is retried by the peer's
                    // normal Status/fetch timer. No live work is displaced.
                    let _ = peer.begin(inputs, query);
                    active += usize::from(peer.job.is_some());
                }
            }
            if peer.job.is_none() {
                continue;
            }
            match peer.poll(inputs, key, generation) {
                Ok(false) => {}
                Err(error) if error.io_kind() == io::ErrorKind::WouldBlock => {
                    peer.job.as_mut().expect("original job").refusal = Some(error);
                }
                Ok(true) | Err(_) => {
                    peer.job = None;
                    active -= 1;
                }
            }
        }
        // This thread has no live lane to delay. One turn is short, so stop stays prompt.
        if let Some(_operation) = gate.enter() {
            inputs.stores.follow();
        }
        thread::park_timeout(if active == 0 {
            super::IDLE_CHECK
        } else {
            Duration::from_millis(5)
        });
    }
}

pub(super) fn spawn(inner: &Arc<Inner>) -> io::Result<Option<JoinHandle<()>>> {
    let inputs = &inner.inputs;
    let Some(ingress) = inputs.ingress.clone() else {
        return Ok(None);
    };
    if inputs.state.authenticated_root_scope() != Some(SumeragiRootScope::Global) {
        return Ok(None);
    }
    let inner = Arc::clone(inner);
    let handle = crate::sumeragi::threads::sumeragi_thread_builder("sumeragi-lane-history").spawn(
        move || {
            let inbox = Arc::new(Inbox {
                global: inner.inputs.global_instance,
                frame_limit: usize::try_from(inner.inputs.driver.frame_limit).unwrap_or(usize::MAX),
                max_peers: inner.inputs.driver.serve.max_peers,
                peers: Mutex::new(BTreeMap::new()),
                worker: thread::current(),
            });
            let weak = Arc::downgrade(&inbox);
            ingress.set_lane_history(weak);
            run(&inner, &inbox);
        },
    )?;
    Ok(Some(handle))
}

#[cfg(test)]
mod tests;
