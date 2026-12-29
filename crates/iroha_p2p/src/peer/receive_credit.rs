//! Receiver-issued reservations for one-message authenticated transport records.
//!
//! Each grant owns source bytes, alignment scratch, dispatch bytes and one exact
//! occurrence before its header may be written. A run funds every record independently.
//! No capacity acquisition remains
//! between a granted data header and its payload. The unique reader owns every
//! unspent grant; delivered guards retain the `PeerId` registry owner after reconnect.
//!
//! Production peer startup requires authenticated geometry and the grant stream.
//! TODO: compile and qualify the composed actor/post/subscriber/consumer owners
//! with the native retention, malformed-frame and real peer lifecycle controls.

pub(super) mod negotiation;
pub(super) mod record;
pub(super) mod stream;
#[cfg(test)]
mod tests;

use super::*;
use crate::{TransportAdmissionClass as Class, network::message::ClassifyTopic};
use message::{AuthenticatedSourceCreditGuard, AuthenticatedSourceCredits};
use record::{Header, Kind};

/// Maximum fixed native parser, request, grant and writer cells per tenure.
/// This is charged once against the existing per-PeerId progress reserve.
const CONTROL_BYTES: usize = 64 * 1024;
/// Largest nonce and tag pair funded for any authenticated record.
const MAX_CRYPTO_OVERHEAD: usize = 64;
/// Conservative per-message envelope allowance, including the bounded header.
pub(super) const ENVELOPE_BYTES: usize = record::HEADER_CAP + 4 + MAX_CRYPTO_OVERHEAD;
const CLASS_COUNT: usize = Class::ALL.len();
/// Maximum number of outstanding records in each direction and class.
/// Unanswered requests and unspent grants share the same fixed window.
const CREDIT_WINDOW: usize = 8;

/// The per-source partitions are shared by current and draining tenures.
#[derive(Debug)]
pub(super) struct SourcePartition {
    pub(super) geometry: [u8; 32],
    counts: [Arc<SharedByteBudget>; CLASS_COUNT],
    control_cells: Arc<SharedByteBudget>,
    _cells: SharedByteLease,
    fallback: [Arc<SharedByteBudget>; CLASS_COUNT],
}

/// Shared class sublimits over the existing physical byte pools.
#[derive(Debug)]
pub struct Pool {
    frames: InboundFrameByteBudgets,
    dispatch: InboundDispatchByteBudgets,
    geometry: [u8; 32],
    max_plaintext: [usize; CLASS_COUNT],
    /// Charged bytes that one stream may hold in unspent grants per class.
    grant_limits: [usize; CLASS_COUNT],
    /// Combined optional Low charges per source. Even if all sources hold
    /// their full advances, a maximum ordinary Low frame still fits.
    advance_charge: usize,
    class_bytes: [Arc<SharedByteBudget>; CLASS_COUNT],
    counts: [usize; CLASS_COUNT],
    fallback: [usize; CLASS_COUNT],
    changed: Notify,
    /// Streams currently waiting for released capacity to grant a request.
    ///
    /// Releases wake `changed` only while this is non-zero, so ordinary
    /// traffic never wakes every peer task on every delivered message.
    blocked: AtomicUsize,
}

fn partition(total: usize, index: usize, shares: usize) -> usize {
    total / shares + usize::from(index < total % shares)
}

impl Pool {
    /// Partition the configured pools without increasing any aggregate ceiling.
    /// Six nonzero ordinary-high count shares require `per_lane_count >= 6`.
    /// Every primary byte share must admit its declared maximum frame. Private
    /// fallback funds source, scratch and dispatch together from P; its maximum
    /// is `(private_class_bytes / 3) - ENVELOPE_BYTES`, never the global maximum. Configuration owners must invoke this before opening listeners.
    pub(crate) fn new(
        frames: InboundFrameByteBudgets,
        dispatch: InboundDispatchByteBudgets,
        per_lane_count: usize,
        max_plaintext: [usize; CLASS_COUNT],
    ) -> Result<Arc<Self>, Error> {
        if per_lane_count > Semaphore::MAX_PERMITS
            || per_lane_count
                .checked_mul(3)
                .and_then(|n| n.checked_mul(frames.source_geometry.max_sources))
                .is_none()
        {
            return Err(Error::Format);
        }
        if per_lane_count < Class::ORDINARY_HIGH.len()
            || frames.progress_reserve_bytes_per_peer <= CONTROL_BYTES
        {
            return Err(Error::Format);
        }
        let mut counts = [0; CLASS_COUNT];
        let mut byte_caps = [0; CLASS_COUNT];
        let mut grant_limits = [0; CLASS_COUNT];
        let mut fallback = [0; CLASS_COUNT];
        for class in Class::ALL {
            let i = class.index();
            let bytes = max_plaintext[i]
                .checked_add(ENVELOPE_BYTES)
                .ok_or(Error::FrameTooLarge)?;
            if max_plaintext[i] == 0 {
                return Err(Error::Format);
            }
            counts[i] = match class {
                Class::Safety => per_lane_count,
                class if class.is_low() => {
                    partition(per_lane_count, i - Class::HIGH.len(), Class::LOW.len())
                }
                _ => partition(per_lane_count, i - 1, Class::ORDINARY_HIGH.len()),
            };
            byte_caps[i] = if class.is_low() {
                partition(
                    frames.low.max_bytes,
                    i - Class::HIGH.len(),
                    Class::LOW.len(),
                )
                .min(partition(
                    frames.low_decode_scratch.max_bytes,
                    i - Class::HIGH.len(),
                    Class::LOW.len(),
                ))
                .min(partition(
                    dispatch.low.max_bytes,
                    i - Class::HIGH.len(),
                    Class::LOW.len(),
                ))
            } else {
                partition(frames.high.max_bytes, i, Class::HIGH.len())
                    .min(partition(
                        frames.high_decode_scratch.max_bytes,
                        i,
                        Class::HIGH.len(),
                    ))
                    .min(partition(dispatch.high.max_bytes, i, Class::HIGH.len()))
            };
            if bytes > byte_caps[i] {
                return Err(Error::FrameTooLarge);
            }
            // Only ordinary Low traffic can use spare capacity for lookahead.
            // Divide by the configured source bound, never the current number
            // of connections. A peer cannot claim a larger window just
            // because other peers are offline.
            // This is a ceiling on offers, not a reservation or a new pool.
            grant_limits[i] = if class == Class::Low {
                let share = byte_caps[i]
                    .checked_div(frames.source_geometry.max_sources)
                    .ok_or(Error::Format)?;
                share.max(bytes)
            } else {
                bytes
            };
        }
        let low = Class::Low.index();
        let advance_charge = (byte_caps[low] - (max_plaintext[low] + ENVELOPE_BYTES))
            / frames.source_geometry.max_sources;
        // Fund the protected Safety maximum completely first. All other high
        // classes retain a positive minimal private rank. Distribute only the
        // checked residual.
        let available = frames
            .progress_reserve_bytes_per_peer
            .checked_sub(CONTROL_BYTES)
            .ok_or(Error::Format)?;
        let mut required = 0usize;
        for class in Class::HIGH {
            let payload = if class == Class::Safety {
                max_plaintext[class.index()]
            } else {
                1
            };
            let minimum = payload
                .checked_add(ENVELOPE_BYTES)
                .and_then(|n| n.checked_mul(3))
                .ok_or(Error::FrameTooLarge)?;
            fallback[class.index()] = minimum;
            required = required.checked_add(minimum).ok_or(Error::FrameTooLarge)?;
        }
        let residual = available
            .checked_sub(required)
            .ok_or(Error::FrameTooLarge)?;
        for (i, value) in fallback[..Class::HIGH.len()].iter_mut().enumerate() {
            *value = value
                .checked_add(partition(residual, i, Class::HIGH.len()))
                .ok_or(Error::FrameTooLarge)?;
        }
        // The Safety maximum must fit its private corridor.
        let safety_private_maximum = (fallback[Class::Safety.index()] / 3)
            .checked_sub(ENVELOPE_BYTES)
            .ok_or(Error::FrameTooLarge)?;
        if max_plaintext[Class::Safety.index()] > safety_private_maximum {
            return Err(Error::FrameTooLarge);
        }
        // The existing dispatch safety reserve is part of its total, not extra
        // capacity. The ordinary-high shares must fit its ordinary ceiling.
        let ordinary = byte_caps[1..Class::HIGH.len()]
            .iter()
            .try_fold(0usize, |a, b| a.checked_add(*b))
            .ok_or(Error::Format)?;
        if ordinary > dispatch.high.class_max_bytes(false) {
            return Err(Error::Format);
        }
        let encoded = norito::core::to_bytes(&(
            1u8,
            counts.map(|n| n as u64),
            byte_caps.map(|n| n as u64),
            fallback.map(|n| n as u64),
            max_plaintext.map(|n| n as u64),
            grant_limits.map(|n| n as u64),
            advance_charge as u64,
        ))
        .map_err(Error::NoritoCodec)?;
        let geometry = iroha_crypto::Hash::new(&encoded).into();
        let cache = Arc::clone(&frames.receive_credit_pool);
        let mut existing = cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(pool) = existing.upgrade() {
            if pool.geometry != geometry
                || !Arc::ptr_eq(&pool.dispatch.high, &dispatch.high)
                || !Arc::ptr_eq(&pool.dispatch.low, &dispatch.low)
            {
                return Err(Error::Format);
            }
            return Ok(pool);
        }
        let class_bytes =
            byte_caps.map(|n| SharedByteBudget::new(n, 0).expect("validated nonzero sublimit"));
        let pool = Arc::new(Self {
            frames,
            dispatch,
            geometry,
            max_plaintext,
            grant_limits,
            advance_charge,
            class_bytes,
            counts,
            fallback,
            changed: Notify::new(),
            blocked: AtomicUsize::new(0),
        });
        *existing = Arc::downgrade(&pool);
        Ok(pool)
    }

    /// Largest complete canonical frame guaranteed by this class's private P
    /// partition when its own byte/count owners are available. All three byte
    /// allocations are charged; this is never a maximum-Topic-size promise.
    #[cfg(test)]
    pub(super) fn private_maximum(&self, class: Class) -> Option<usize> {
        if class.is_low() {
            return None;
        }
        (self.fallback[class.index()] / 3).checked_sub(ENVELOPE_BYTES)
    }

    /// Bind one authenticated source to the existing strong `PeerId` count owner.
    /// Control cells are reserved before constructing a reader or writer.
    pub(super) fn bind(self: &Arc<Self>, peer: &PeerId) -> Result<BoundSource, Error> {
        let credits = self
            .frames
            .source_credits(peer, self.counts[0])
            .ok_or(Error::Format)?;
        if credits.receive_capacity() < Class::ORDINARY_HIGH.len()
            || self.counts[0] != credits.receive_capacity()
        {
            return Err(Error::Format);
        }
        let source = self.frames.high(peer).ok_or(Error::Format)?;
        let reserve = source.peer_reserve.ok_or(Error::Format)?;
        let partition = credits.receive_partition(self.geometry, || {
            let cells = reserve
                .try_reserve(CONTROL_BYTES, false)
                .ok_or(Error::Format)?;
            Ok(SourcePartition {
                geometry: self.geometry,
                counts: self
                    .counts
                    .map(|n| SharedByteBudget::new(n, 0).expect("nonzero count partition")),
                control_cells: SharedByteBudget::new(CONTROL_BYTES, 0)
                    .expect("fixed control partition"),
                _cells: cells,
                // Zero Low fallback is inert and never selected.
                fallback: self.fallback.map(|n| {
                    SharedByteBudget::new(n.max(1), 0).expect("bounded fallback partition")
                }),
            })
        })?;
        // One active reader per PeerId; the base cell lease lives as long as
        // any delivered source guard, including the shared source metadata.
        let control_limit = partition
            .control_cells
            .try_reserve(CONTROL_BYTES, false)
            .ok_or(Error::Format)?;
        Ok(BoundSource {
            peer: Arc::new(peer.clone()),
            pool: Arc::clone(self),
            credits,
            partition,
            reserve,
            _control_limit: control_limit,
        })
    }
}

/// One control-cell lease per connection tenure; not cloneable.
#[derive(Debug)]
pub(super) struct BoundSource {
    peer: Arc<PeerId>,
    pool: Arc<Pool>,
    credits: AuthenticatedSourceCredits,
    partition: Arc<SourcePartition>,
    reserve: Arc<SharedByteBudget>,
    _control_limit: SharedByteLease,
}

impl BoundSource {
    /// All optional records in a complete four-record run have identical
    /// charges. Take each shared budget lock once, then distribute ownership.
    /// The mandatory head has already passed the frame and class checks.
    fn run_successors(&self, size: usize) -> Option<[Reservation; record::GOSSIP_RUN - 1]> {
        let class = Class::Low;
        let i = class.index();
        if size == 0 || size > self.pool.max_plaintext[i] {
            return None;
        }
        let charge = size.checked_add(ENVELOPE_BYTES)?;
        let total = charge.checked_mul(record::GOSSIP_RUN - 1)?;
        let credits = self.credits.try_low_successors()?;
        let mut counts = self.partition.counts[i].try_reserve(credits.len(), false)?;
        let mut class_bytes = self.pool.class_bytes[i].try_reserve(total, false)?;
        let mut source = self.pool.frames.low.try_reserve(total, false)?;
        let mut scratch = self
            .pool
            .frames
            .low_decode_scratch
            .try_reserve(total, false)?;
        let mut dispatch = self.pool.dispatch.low.try_reserve(total, false)?;
        // No budget capacity changes hands during the split. Each part
        // becomes independently releasable, including on a partial Return.
        let split = |lease: &mut SharedByteLease, bytes: usize| {
            lease.bytes = lease.bytes.checked_sub(bytes).expect("exact run charge");
            SharedByteLease {
                budget: Arc::clone(&lease.budget),
                bytes,
                safety: lease.safety,
            }
        };
        let make = |credit, count, class_bytes, source, scratch, dispatch| Reservation {
            authenticated_via: Arc::clone(&self.peer),
            class,
            plaintext: size,
            scope: GrantScope::Run,
            wire_buffer: Vec::new(),
            decode_buffer: Vec::new(),
            scratch,
            retention: GrantRetention {
                class,
                _credit: credit,
                _count: count,
                class_bytes: Some(class_bytes),
                _source: source,
                _private: None,
                _dispatch: dispatch,
                _released: ReleaseNotify(Arc::clone(&self.pool)),
            },
        };
        // The last successor takes the original five leases, each reduced to
        // one charge. Avoid cloning and dropping their budget owners again.
        let mut split_one = |credit| {
            make(
                credit,
                split(&mut counts, 1),
                split(&mut class_bytes, charge),
                split(&mut source, charge),
                split(&mut scratch, charge),
                split(&mut dispatch, charge),
            )
        };
        let [first, second, last] = credits;
        Some([
            split_one(first),
            split_one(second),
            make(last, counts, class_bytes, source, scratch, dispatch),
        ])
    }
    fn reserve(&self, class: Class, plaintext: usize) -> Option<Reservation> {
        let i = class.index();
        if plaintext == 0 || plaintext > self.pool.max_plaintext[i] {
            return None;
        }
        let bytes = plaintext.checked_add(ENVELOPE_BYTES)?;
        let count = self.partition.counts[i].try_reserve(1, false)?;
        let credit = self.credits.try_receive_count(class)?;
        let high = !class.is_low();
        let (primary, scratch, dispatch) = if high {
            (
                &self.pool.frames.high,
                &self.pool.frames.high_decode_scratch,
                &self.pool.dispatch.high,
            )
        } else {
            (
                &self.pool.frames.low,
                &self.pool.frames.low_decode_scratch,
                &self.pool.dispatch.low,
            )
        };
        // Every failed primary attempt drops its partial leases before trying
        // the separate PeerId corridor. No global class or scratch prerequisite
        // is retained by the fallback path.
        let primary = (|| {
            let class_bytes = self.pool.class_bytes[i].try_reserve(bytes, false)?;
            Some((
                class_bytes,
                primary.try_reserve(bytes, false)?,
                scratch.try_reserve(bytes, false)?,
                dispatch.try_reserve(bytes, class == Class::Safety)?,
            ))
        })();
        let (class_bytes, source, scratch, dispatch, private) = match primary {
            Some((class_bytes, source, scratch, dispatch)) => {
                (Some(class_bytes), source, scratch, dispatch, None)
            }
            None if high => {
                // P already belongs to the configured total physical envelope.
                // Its private class share funds all three allocations, so an
                // unrelated peer's global source/scratch/dispatch cannot block
                // a request within this smaller admitted fallback maximum.
                let total = bytes.checked_mul(3)?;
                if total > self.pool.fallback[i] {
                    return None;
                }
                let private = self.partition.fallback[i].try_reserve(total, false)?;
                (
                    None,
                    self.reserve.try_reserve(bytes, false)?,
                    self.reserve.try_reserve(bytes, false)?,
                    self.reserve.try_reserve(bytes, false)?,
                    Some(private),
                )
            }
            None => return None,
        };
        Some(Reservation {
            authenticated_via: Arc::clone(&self.peer),
            class,
            plaintext,
            scope: GrantScope::Class,
            wire_buffer: Vec::new(),
            decode_buffer: Vec::new(),
            scratch,
            retention: GrantRetention {
                class,
                _credit: credit,
                _count: count,
                class_bytes,
                _source: source,
                _private: private,
                _dispatch: dispatch,
                _released: ReleaseNotify(Arc::clone(&self.pool)),
            },
        })
    }
}

/// A grant's permanent leases move through `PeerMessage` into its final consumer.
#[derive(Debug)]
pub(super) struct GrantRetention {
    pub(super) class: Class,
    // try_receive_count keeps the registry owner alive. That owner retains
    // the installed partition across tenures, including its control cells.
    _credit: AuthenticatedSourceCreditGuard,
    _count: SharedByteLease,
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "class custody is released only when the retained grant drops"
        )
    )]
    class_bytes: Option<SharedByteLease>,
    _source: SharedByteLease,
    _private: Option<SharedByteLease>,
    _dispatch: SharedByteLease,
    // Owns the pool through the release of every sublease above.
    _released: ReleaseNotify,
}
#[derive(Debug)]
struct ReleaseNotify(Arc<Pool>);
impl Drop for ReleaseNotify {
    fn drop(&mut self) {
        // This is the final field: all byte/count subleases are already
        // released. A waiter registers in `blocked`, then fences, then retries
        // its reservation. With a `SeqCst` fence on both sides, either that
        // retry observes this release or this load observes the registration,
        // whatever ordering the individual budgets use internally (mutexes or
        // semaphore atomics); no wake-up can be lost.
        std::sync::atomic::fence(Ordering::SeqCst);
        if self.0.blocked.load(Ordering::SeqCst) > 0 {
            self.0.changed.notify_waiters();
        }
    }
}
/// Registration of one stream that waits for released receive capacity.
///
/// Register and create the `changed` notification before retrying the
/// reservation. Drop the registration once the stream stops waiting.
pub(super) struct BlockedOnRelease<'a>(&'a Pool);
impl<'a> BlockedOnRelease<'a> {
    pub(super) fn register(pool: &'a Pool) -> Self {
        pool.blocked.fetch_add(1, Ordering::SeqCst);
        // Pairs with the fence in `ReleaseNotify::drop` (store-buffer order).
        std::sync::atomic::fence(Ordering::SeqCst);
        Self(pool)
    }
}
impl Drop for BlockedOnRelease<'_> {
    fn drop(&mut self) {
        self.0.blocked.fetch_sub(1, Ordering::SeqCst);
    }
}

/// A downgraded request still requires public gossip, but only a fully
/// funded run can be followed by an idle tail marker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GrantScope {
    Class,
    PublicGossip,
    Run,
}

/// Single-use exact byte/count ownership; cannot be cloned or reconstructed.
struct Reservation {
    // Share the authenticated transport identity independently of the
    // semantic peer that a trusted relay may rewrite at delivery.
    authenticated_via: Arc<PeerId>,
    class: Class,
    plaintext: usize,
    scope: GrantScope,
    // Drop reused storage before its source and scratch leases, including on teardown.
    wire_buffer: Vec<u8>,
    decode_buffer: Vec<u8>,
    scratch: SharedByteLease,
    retention: GrantRetention,
}
impl Reservation {
    fn delivered<T: Pload>(
        self,
        peer: iroha_model_base::peer::Peer,
        payload: T,
        connection: ConnectionId,
    ) -> message::PeerMessage<T> {
        // Canonical decoding finished. Source and dispatch leases remain held.
        drop(self.decode_buffer);
        drop(self.scratch);
        message::PeerMessage::from_receive_grant(
            peer,
            self.authenticated_via,
            payload,
            self.plaintext,
            connection,
            self.retention,
        )
    }
}

struct PendingRequest {
    header: Header,
    reservation: Option<Reservation>,
    /// Only an uncommitted suffix of advances can be handed back.
    advance: bool,
}

/// The unique stream reader owns unspent grants. Dropping it first closes the
/// reader, then releases the ledger; no clone or standalone revoke can reclaim
/// a grant while a reader still has authority to consume its data record.
struct Ledger {
    // Source/control cells drop last, after all unspent grants are reclaimed.
    requests: [VecDeque<PendingRequest>; CLASS_COUNT],
    /// The granted prefix owns exact reservations. Only its head may spend
    /// one and only the first ungranted request may acquire one.
    granted: [usize; CLASS_COUNT],
    /// Sum of canonical lengths plus one envelope per outstanding grant.
    /// Consuming a header advances this window, not the physical leases.
    unspent_bytes: [usize; CLASS_COUNT],
    /// Sequence at the head, advanced only by an exact Data header.
    next: [u64; CLASS_COUNT],
    cursor: usize,
    #[cfg(test)]
    reservation_attempts: [usize; CLASS_COUNT],
    source: BoundSource,
}
impl Ledger {
    fn new(source: BoundSource) -> Self {
        Self {
            source,
            requests: std::array::from_fn(|_| VecDeque::with_capacity(CREDIT_WINDOW)),
            granted: [0; CLASS_COUNT],
            unspent_bytes: [0; CLASS_COUNT],
            next: [1; CLASS_COUNT],
            cursor: 0,
            #[cfg(test)]
            reservation_attempts: [0; CLASS_COUNT],
        }
    }
    /// Each grant must fit in full, regardless of its eventual representation.
    fn grant_candidate(&self, i: usize) -> Option<usize> {
        let request = self.requests[i].get(self.granted[i])?;
        let size = usize::try_from(request.header.plaintext).ok()?;
        let charge = size.checked_add(ENVELOPE_BYTES)?;
        (self.unspent_bytes[i].checked_add(charge)? <= self.source.pool.grant_limits[i])
            .then_some(size)
    }
    /// A full byte window needs Data or a handback on this stream.
    fn has_grant_candidate(&self) -> bool {
        (0..CLASS_COUNT).any(|i| self.grant_candidate(i).is_some())
    }
    fn request(&mut self, header: Header) -> Result<(), Error> {
        let i = header.class()?.index();
        if header.sequence == u64::MAX {
            return Err(Error::Format);
        }
        match header.kind()? {
            Kind::Request => {}
            Kind::RequestRun => header.check_advance()?,
            _ => return Err(Error::Format),
        }
        if usize::try_from(header.plaintext).map_err(|_| Error::Format)?
            > self.source.pool.max_plaintext[i]
        {
            return Err(Error::FrameTooLarge);
        }
        // A real request can cross the grant in flight. It relinquishes
        // the unused suffix even when it asks for exactly the same length.
        if self.requests[i]
            .back()
            .is_some_and(|last| last.advance && header.sequence <= last.header.sequence)
        {
            self.release_suffix(header.sequence, None)?;
        }
        let queue = &mut self.requests[i];
        if queue.len() >= CREDIT_WINDOW
            || self.next[i].checked_add(queue.len() as u64) != Some(header.sequence)
        {
            return Err(Error::Format);
        }
        queue.push_back(PendingRequest {
            header,
            reservation: None,
            advance: false,
        });
        Ok(())
    }
    /// Credit never expires locally. A Return identifies the entire
    /// unspent suffix by its first exact sequence and length.
    fn return_advance(&mut self, header: Header) -> Result<(), Error> {
        self.release_suffix(header.sequence, Some(header))
    }
    fn release_suffix(&mut self, sequence: u64, handback: Option<Header>) -> Result<(), Error> {
        let i = Class::Low.index();
        let queue = &mut self.requests[i];
        let index = sequence
            .checked_sub(self.next[i])
            .and_then(|offset| usize::try_from(offset).ok())
            .ok_or(Error::Format)?;
        let first = queue.get(index).ok_or(Error::Format)?.header;
        if handback.is_some_and(|h| h != first.with_kind(Kind::Return))
            || !queue.iter().skip(index).all(|p| p.advance)
        {
            return Err(Error::Format);
        }
        // There can be only one run, with one common canonical charge.
        let count = queue.len() - index;
        self.granted[i] -= count;
        self.unspent_bytes[i] -= count * (first.plaintext as usize + ENVELOPE_BYTES);
        queue.truncate(index);
        // A handback can precede Data already committed by the sender.
        // Never allow a second handback to walk that boundary backwards.
        for request in queue {
            request.advance = false;
        }
        Ok(())
    }
    /// The required head is already funded. Take the optional group in
    /// one pass, falling back immediately to a pair or the head alone.
    fn extend_grant(&mut self, header: Header, size: usize) -> Kind {
        let i = Class::Low.index();
        let charge = size + ENVELOPE_BYTES;
        let pool = &self.source.pool;
        let fits = |count: usize| {
            header.sequence <= u64::MAX - count as u64
                && count <= pool.counts[i]
                && charge <= pool.advance_charge / (count - 1)
                && charge <= pool.grant_limits[i] / count
        };
        let mut next = header.with_kind(Kind::Request);
        let mut push = |mut reservation: Reservation| {
            next.sequence += 1;
            reservation.scope = GrantScope::Run;
            self.requests[i].push_back(PendingRequest {
                header: next,
                reservation: Some(reservation),
                advance: true,
            });
            self.granted[i] += 1;
            self.unspent_bytes[i] += charge;
        };
        if fits(record::GOSSIP_RUN) {
            if let Some(extra) = self.source.run_successors(size) {
                for reservation in extra {
                    push(reservation);
                }
                return Kind::GrantRun;
            }
            // A failed group may have briefly held multiple other budgets.
            // Drop them all before notifying streams waiting on this pool.
            drop(ReleaseNotify(Arc::clone(pool)));
        }
        if fits(2)
            && let Some(second) = self.source.reserve(Class::Low, size)
        {
            push(second);
            Kind::GrantPair
        } else {
            Kind::Grant
        }
    }
    fn next_grant(&mut self) -> Result<Option<Header>, Error> {
        // Repeated ranks determine service weight. A blocked class gets
        // one attempt per pass, never a cheaper request from further back.
        let mut blocked = [false; CLASS_COUNT];
        for offset in 0..Class::SCHEDULE.len() {
            let rank = (self.cursor + offset) % Class::SCHEDULE.len();
            let i = Class::SCHEDULE[rank].index();
            if blocked[i] {
                continue;
            }
            let Some(size) = self.grant_candidate(i) else {
                continue;
            };
            let index = self.granted[i];
            let header = self.requests[i][index].header;
            #[cfg(test)]
            {
                self.reservation_attempts[i] += 1;
            }
            let Some(mut reservation) = self.source.reserve(header.class()?, size) else {
                blocked[i] = true;
                continue;
            };
            self.granted[i] += 1;
            let charge = size + ENVELOPE_BYTES;
            self.unspent_bytes[i] += charge;
            self.cursor = (rank + 1) % Class::SCHEDULE.len();
            let grant = if header.kind()? == Kind::RequestRun {
                // A real queued successor always gets its own grant.
                let kind = if self.requests[i].len() == 1 {
                    self.extend_grant(header, size)
                } else {
                    Kind::Grant
                };
                reservation.scope = if kind == Kind::Grant {
                    GrantScope::PublicGossip
                } else {
                    GrantScope::Run
                };
                kind
            } else {
                Kind::Grant
            };
            self.requests[i][index].reservation = Some(reservation);
            return Ok(Some(header.with_kind(grant)));
        }
        Ok(None)
    }
    /// Only a real, equally funded Low successor can take storage after decode.
    fn low_storage_successor(&mut self, plaintext: u64) -> Option<&mut Reservation> {
        let next = self.requests[Class::Low.index()].front_mut()?;
        if next.advance {
            return None;
        }
        next.reservation
            .as_mut()
            .filter(|grant| grant.plaintext as u64 == plaintext)
    }

    fn consume(&mut self, data: &Header) -> Result<Reservation, Error> {
        let i = data.class()?.index();
        let queue = &mut self.requests[i];
        let head = queue.front_mut().ok_or(Error::Format)?;
        // Compression only changes the stored body. The logical frame must
        // match the exact grant, including the full canonical length.
        let mut expected = head.header.with_kind(Kind::Data);
        expected.zstd_len = data.zstd_len;
        if expected != *data || data.body_len().is_err() {
            return Err(Error::Format);
        }
        let next = self.next[i].checked_add(1).ok_or(Error::Format)?;
        let reservation = head.reservation.take().ok_or(Error::Format)?;
        queue.pop_front();
        self.granted[i] -= 1;
        self.unspent_bytes[i] -= reservation.plaintext + ENVELOPE_BYTES;
        self.next[i] = next;
        Ok(reservation)
    }
}

/// Fixed writer partitions replace the previous connection-local frame pools.
/// Network startup checks local maxima; negotiation can only reduce them.
pub fn writer_partitions(
    maximum: [usize; CLASS_COUNT],
    limits: OutboundFrameQueueLimits,
) -> Result<[usize; CLASS_COUNT], Error> {
    // These replace the old per-connection plaintext/encrypted queue pools.
    // Retain the conservative two-body charge even though sealing is in place.
    let mut bytes = [0; CLASS_COUNT];
    for (i, maximum) in maximum.iter().enumerate() {
        if *maximum == 0 {
            return Err(Error::Format);
        }
        bytes[i] = maximum
            .checked_mul(2)
            .and_then(|n| n.checked_add(ENVELOPE_BYTES))
            .ok_or(Error::FrameTooLarge)?;
    }
    let high = bytes[..Class::HIGH.len()]
        .iter()
        .try_fold(CONTROL_BYTES, |a, b| a.checked_add(*b))
        .ok_or(Error::FrameTooLarge)?;
    let low = Class::LOW
        .into_iter()
        .try_fold(0usize, |sum, class| sum.checked_add(bytes[class.index()]))
        .ok_or(Error::FrameTooLarge)?;
    if high > limits.high_max_bytes
        || low > limits.low_max_bytes
        || limits.high_max_frames < Class::HIGH.len()
        || limits.low_max_frames < Class::LOW.len()
    {
        return Err(Error::FrameTooLarge);
    }
    Ok(bytes)
}
