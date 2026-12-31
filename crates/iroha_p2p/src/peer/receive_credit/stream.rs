//! One-record sender/reader service over the authenticated ordered connection.
//! Control records use the tenure's precharged cells, never data grants.
use super::*;
use crate::network::message::Topic;
use bytes::BufMut;
use record::{BULK_LOW_MIN, Binding, MEDIUM_LOW_MIN};
use tokio::time::Instant;

mod path_delay;

#[cfg(feature = "bench")]
#[path = "benchmark.rs"]
pub mod benchmark;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Waiting,
    Requested,
    Granted,
    GrantedRun,
}

impl Phase {
    fn granted(self) -> bool {
        matches!(self, Self::Granted | Self::GrantedRun)
    }
}

// Each scheduled class contributes Request, Data and a shared grant rank.
// The last two ranks belong to Ping and Pong. Keep the same weighted order
// even when the cursor starts partway through a repeated class.
const PING_RANK: usize = Class::SCHEDULE.len() * 3;
const PONG_RANK: usize = PING_RANK + 1;
const RANKS: usize = PONG_RANK + 1;
const _: () = assert!(RANKS == u32::BITS as usize);
const REQUEST_RANKS: [u32; Class::COUNT] = {
    let mut ranks = [0; Class::COUNT];
    let mut i = 0;
    while i < Class::SCHEDULE.len() {
        ranks[Class::SCHEDULE[i].index()] |= 1 << (3 * i);
        i += 1;
    }
    ranks
};
const GRANT_RANKS: u32 = {
    let mut ranks = 0;
    let mut i = 0;
    while i < Class::COUNT {
        ranks |= REQUEST_RANKS[i] << 2;
        i += 1;
    }
    ranks
};

fn ready_ranks(queues: &[(bool, bool); Class::COUNT], grants: bool, ping: bool, pong: bool) -> u32 {
    let mut ready = if grants { GRANT_RANKS } else { 0 };
    for (&(request, data), ranks) in queues.iter().zip(REQUEST_RANKS) {
        if request {
            ready |= ranks;
        }
        if data {
            ready |= ranks << 1;
        }
    }
    ready | (u32::from(ping) << PING_RANK) | (u32::from(pong) << PONG_RANK)
}

fn next_ready_rank(ready: u32, cursor: usize) -> Option<usize> {
    if ready == 0 {
        return None;
    }
    let offset = ready.rotate_right(cursor as u32).trailing_zeros() as usize;
    Some((cursor + offset) % RANKS)
}

// Give a later real write first chance to expose a missing TCP segment.
// The deadline never holds up Data, its flush acknowledgement or delivery.
const TAIL_DELAY: Duration = Duration::from_millis(20);

/// A tail marker is bound to one run Data record in this direction.
/// The record parser independently checks class, binding, version and raw layout.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Tail {
    sequence: u64,
    plaintext: u64,
}
impl From<Header> for Tail {
    fn from(header: Header) -> Self {
        Self {
            sequence: header.sequence,
            plaintext: header.plaintext,
        }
    }
}

/// Only the head may occupy the class's one encoded writer partition.
/// Later requests keep their original posts and admission leases.
enum Body<T> {
    // Keep the fixed ring cells independent of application message size.
    Retained(Box<T>),
    Prepared(record::PreparedRecord, Charge),
}

struct Queued<T> {
    header: Header,
    phase: Phase,
    body: Body<T>,
    ownership: OutboundPostOwnership,
}

/// Only storage and its writer charge may cross a completed Data flush.
/// The next post always supplies its own ownership, header and nonce.
struct FlushedData {
    record: Vec<u8>,
    spare_raw: Vec<u8>,
    lease: Charge,
}

/// One Data record or a bounded write of independently sealed controls.
struct Writing {
    record: Vec<u8>,
    spare_raw: Vec<u8>,
    offset: usize,
    class: Option<Class>,
    tail: Option<Tail>,
    ownership: Option<OutboundPostOwnership>,
    bytes: Option<Charge>,
}
impl Writing {
    /// Transport controls with independently authenticated empty bodies.
    fn controls<E: Enc>(
        crypto: &cryptographer::Cryptographer<E>,
        layout: &ncore::FixedFrameLayout<Header>,
        headers: &[Header],
        buffer: Vec<u8>,
    ) -> Result<Self, Error> {
        Ok(Self {
            record: record::seal_controls(crypto, layout, headers, buffer)?,
            spare_raw: Vec::new(),
            offset: 0,
            class: None,
            tail: None,
            ownership: None,
            bytes: None,
        })
    }
    /// Seal the granted Data record in place, retaining its original charge.
    fn data<E: Enc, T>(
        crypto: &cryptographer::Cryptographer<E>,
        queued: Queued<T>,
        class: Class,
    ) -> Result<Self, Error> {
        let Body::Prepared(mut prepared, bytes) = queued.body else {
            return Err(Error::Format);
        };
        let spare_raw = std::mem::take(&mut prepared.spare_raw);
        let record = prepared.seal(crypto)?;
        Ok(Self {
            record,
            spare_raw,
            offset: 0,
            class: Some(class),
            tail: (queued.phase == Phase::GrantedRun && queued.header.allows_tail_length())
                .then(|| Tail::from(queued.header)),
            ownership: Some(queued.ownership),
            bytes: Some(bytes),
        })
    }
    /// Commit one nonempty prefix. A pending first write has no effect.
    async fn write_chunk(
        &mut self,
        write: &mut (dyn AsyncWrite + Send + Unpin),
    ) -> Result<(), Error> {
        // Offer the whole remaining record, including its prefix and header.
        let written = write.write(&self.record[self.offset..]).await?;
        if written == 0 {
            return Err(Error::Io(
                std::io::Error::from(std::io::ErrorKind::WriteZero).into(),
            ));
        }
        self.offset += written;
        Ok(())
    }
    async fn advance(
        &mut self,
        write: &mut (dyn AsyncWrite + Send + Unpin),
    ) -> Result<bool, Error> {
        if self.offset < self.record.len() {
            self.write_chunk(write).await?;
        }
        if self.offset != self.record.len() {
            return Ok(false);
        }
        // Cancellation after the final write resumes this flush, never rewrites
        // the record or acknowledges an unflushed post.
        write.flush().await?;
        if let Some(owner) = self.ownership.take() {
            owner.acknowledge_flush();
        }
        Ok(true)
    }
}

/// Largest receive buffer kept in the parser's fixed control cells.
/// A larger allocation must belong to a specific funded Data record.
const RETAINED_RECEIVE_BYTES: usize = 16 * 1024;
/// Amortize the outer peer select across buffered TLS fragments while
/// keeping the writer and other classes eligible between bounded reads.
const BODY_READ_BUDGET: usize = 4;
/// Bound a group in both directions by one turn and one fixed control cell.
const CONTROL_GROUP: usize = 4;

/// A 128 KiB body can span eight ready 16 KiB TLS fragments. Limit the
/// longer turn to bulk Low records when there is no scheduled writer.
/// Never wait to fill the turn or delay a grant or heartbeat for it.
const BULK_READ_BUDGET: usize = 8;

fn groupable_request(header: &Header) -> bool {
    header.plaintext >= MEDIUM_LOW_MIN as u64
        && matches!(header.kind(), Ok(Kind::Request))
        && matches!(header.class(), Ok(Class::Low))
}

/// Each slot includes its own length, header, nonce and authentication tag.
fn control_slots<E: Enc>(layout: &ncore::FixedFrameLayout<Header>) -> Result<usize, Error> {
    let width = 4 + layout.frame_len() + record::encrypted_len::<E>(0)?;
    if width > ENVELOPE_BYTES {
        return Err(Error::FrameTooLarge);
    }
    Ok((ENVELOPE_BYTES / width).min(CONTROL_GROUP))
}

impl Ledger {
    /// Offer the remaining three control slots as one reservation when
    /// all three name real, equally sized requests. The first Low grant
    /// already advanced the cursor past the only Low rank in the cycle.
    /// With no other contenders three more Low grants leave it there.
    fn fund_equal_low_grants(&mut self, slots: &mut [Header; 3]) -> Option<()> {
        let low = Class::Low.index();
        let start = self.granted[low];
        let queue = &mut self.requests[low];
        if queue.len() < start + slots.len() {
            return None;
        }
        let length = queue[start].header.plaintext;
        for n in 0..slots.len() {
            let header = queue[start + n].header;
            if header.plaintext != length || !groupable_request(&header) {
                return None;
            }
        }
        let size = usize::try_from(length).ok()?;
        let total = size.checked_add(ENVELOPE_BYTES)?.checked_mul(slots.len())?;
        let unspent = self.unspent_bytes[low].checked_add(total)?;
        if unspent > self.source.pool.grant_limits[low] {
            return None;
        }
        #[cfg(test)]
        {
            self.reservation_attempts[low] += 1;
        }
        let Some(funded) = self.source.reserve_low_triple(size) else {
            // Partial charges have all been dropped. Wake concurrent waiters
            // before trying the ordinary FIFO one request at a time.
            drop(ReleaseNotify(Arc::clone(&self.source.pool)));
            return None;
        };
        for (n, reservation) in funded.into_iter().enumerate() {
            let request = &mut queue[start + n];
            request.reservation = Some(reservation);
            slots[n] = request.header.with_kind(Kind::Grant);
        }
        self.granted[low] += slots.len();
        self.unspent_bytes[low] = unspent;
        Some(())
    }
    /// The scheduler has already funded the first grant. Only continue
    /// through ordinary Low requests when no other class is waiting.
    fn extend_low_grants(&mut self, slots: &mut [Header]) -> Result<usize, Error> {
        let low = Class::Low.index();
        if (0..Class::COUNT).any(|i| i != low && self.requests[i].len() != self.granted[i]) {
            return Ok(0);
        }
        if let Ok(triple) = <&mut [Header; 3]>::try_from(&mut *slots)
            && self.fund_equal_low_grants(triple).is_some()
        {
            return Ok(3);
        }
        let mut count = 0;
        for slot in slots {
            let Some(next) = self.requests[low].get(self.granted[low]) else {
                break;
            };
            if !groupable_request(&next.header) {
                break;
            }
            // Use the same FIFO, window and reservation checks for each
            // request. On pressure, send the funded prefix immediately.
            let Some(grant) = self.next_grant()? else {
                break;
            };
            *slot = grant;
            count += 1;
        }
        Ok(count)
    }
}

/// Incremental reader of one record. Every completed offset is committed
/// before another await, so a cancelled read resumes exactly.
struct Reading {
    payload_align: usize,
    layout: ncore::FixedFrameLayout<Header>,
    /// The length and header. Spare space may receive this control's nonce and tag.
    prefixed_header: [u8; 4 + record::HEADER_CAP],
    header_read: usize,
    parsed: Option<Header>,
    /// Alignment padding followed by exactly the sealed bytes read so far.
    body: Vec<u8>,
    /// Empty control-sized allocation parked while a grant funds the body.
    parked_control: Vec<u8>,
    body_start: usize,
    body_end: usize,
    reservation: Option<Reservation>,
}
/// Position of a sealed body inside `buffer` whose plaintext, `nonce` bytes
/// after its start, begins at a multiple of `align` (a power of two).
pub(super) fn aligned_body_start(buffer: &[u8], nonce: usize, align: usize) -> usize {
    let misalignment = (buffer.as_ptr() as usize).wrapping_add(nonce) % align;
    (align - misalignment) % align
}
impl Reading {
    fn new(payload_align: usize, crypto_overhead: usize) -> Result<Self, Error> {
        if crypto_overhead > MAX_CRYPTO_OVERHEAD
            || !payload_align.is_power_of_two()
            || payload_align - 1 > ENVELOPE_BYTES - crypto_overhead
        {
            return Err(Error::Format);
        }
        let layout = Header::layout()?;
        if layout.frame_len() > record::HEADER_CAP {
            return Err(Error::FrameTooLarge);
        }
        Ok(Self {
            payload_align,
            layout,
            prefixed_header: [0; 4 + record::HEADER_CAP],
            header_read: 0,
            parsed: None,
            body: Vec::new(),
            parked_control: Vec::new(),
            body_start: 0,
            body_end: 0,
            reservation: None,
        })
    }
    /// Read toward one complete record; `Ok(true)` once it is complete.
    fn advance<'a, E: Enc>(
        &'a mut self,
        read: &'a mut (dyn AsyncRead + Send + Unpin),
        ledger: &'a mut Ledger,
        binding: &'a Binding,
        writer_pending: bool,
    ) -> impl Future<Output = Result<bool, Error>> + 'a {
        self.advance_record::<E, false>(read, ledger, binding, writer_pending)
    }

    /// While collecting requests, leave any other header for its ordinary
    /// read turn. No body or application reservation is touched in that case.
    async fn advance_record<E: Enc, const REQUEST_ONLY: bool>(
        &mut self,
        read: &mut (dyn AsyncRead + Send + Unpin),
        ledger: &mut Ledger,
        binding: &Binding,
        writer_pending: bool,
    ) -> Result<bool, Error> {
        let mut body_reads = 0;
        if self.parsed.is_none() {
            let end = 4 + self.layout.frame_len();
            let start = self.header_read;
            let mut received = start;
            if start < end {
                // With no unspent grant, only a control can be legal. Offer
                // room for its fixed nonce and tag in the same read. Never
                // wait for the extra bytes before validating the header.
                // A request probe must leave any other body untouched.
                let limit = if !REQUEST_ONLY && ledger.granted == [0; CLASS_COUNT] {
                    (end + record::encrypted_len::<E>(0)?).min(self.prefixed_header.len())
                } else {
                    end
                };
                let n = read.read(&mut self.prefixed_header[start..limit]).await?;
                if n == 0 {
                    return Err(Error::ConnectionResetByPeer);
                }
                received += n;
                self.header_read = received.min(end);
            }
            if start < 4 && self.header_read >= 4 {
                let prefix = self.prefixed_header[..4]
                    .try_into()
                    .map_err(|_| Error::Format)?;
                if u32::from_be_bytes(prefix) as usize != self.layout.frame_len() {
                    return Err(Error::Format);
                }
            }
            if self.header_read != end {
                return Ok(false);
            }
            let header = Header::decode_with_layout(&self.layout, &self.prefixed_header[4..end])?;
            if REQUEST_ONLY && !groupable_request(&header) {
                return Ok(false);
            }
            let expected = if matches!(
                header.kind()?,
                Kind::Grant | Kind::GrantPair | Kind::GrantRun | Kind::Pong
            ) {
                &binding.outgoing
            } else {
                &binding.incoming
            };
            header.check(expected)?;
            let (plaintext, align) = if header.kind()? == Kind::Data {
                // This exact existing reservation is consumed before allocating
                // any variable-size payload. No semaphore or byte wait follows.
                self.reservation = Some(ledger.consume(&header)?);
                (header.body_len()?, self.payload_align)
            } else {
                (0, 1)
            };
            let encrypted = record::encrypted_len::<E>(plaintext)?;
            let needed = encrypted
                .checked_add(align - 1)
                .ok_or(Error::FrameTooLarge)?;
            if let Some(grant) = self.reservation.as_mut() {
                // Large Data uses its own charge. Preserve the fixed cell
                // for the next control across both fresh and reused bodies.
                if needed > RETAINED_RECEIVE_BYTES && self.body.capacity() <= MAX_CRYPTO_OVERHEAD {
                    self.parked_control = std::mem::take(&mut self.body);
                }
                // A different compression ratio can change the wire extent
                // even for identical grants. Drop undersized storage before
                // allocating a replacement under this grant.
                let buffer = std::mem::take(&mut grant.wire_buffer);
                if needed > RETAINED_RECEIVE_BYTES && buffer.capacity() >= needed {
                    self.body = buffer;
                }
            }
            if needed > self.body.capacity() {
                let capacity = if needed <= RETAINED_RECEIVE_BYTES {
                    needed.next_power_of_two()
                } else if header.zstd_len != 0 {
                    // Even at a fixed compression level, a different tag or
                    // payload can push a successor over a 1 KiB boundary.
                    // Round more coarsely only for an already funded handoff.
                    // At 64 KiB the 1/8 saving covers 8 KiB of slack.
                    let quantum = if header.plaintext >= MEDIUM_LOW_MIN as u64
                        && ledger.low_storage_successor(header.plaintext).is_some()
                    {
                        4096
                    } else {
                        1024
                    };
                    needed.next_multiple_of(quantum)
                } else {
                    needed
                };
                self.body
                    .try_reserve_exact(capacity)
                    .map_err(|_| Error::FrameTooLarge)?;
            }
            self.body_start =
                aligned_body_start(&self.body, core::mem::size_of::<aead::Nonce<E>>(), align);
            self.body.resize(self.body_start, 0);
            self.body_end = self.body_start + encrypted;
            if received > end {
                // Keep even a partial control suffix through cancellation.
                // This already counts as the first body fragment this turn.
                self.body
                    .extend_from_slice(&self.prefixed_header[end..received]);
                body_reads = 1;
            }
            self.parsed = Some(header);
        }
        let budget = if !REQUEST_ONLY
            && !writer_pending
            && self
                .reservation
                .as_ref()
                .is_some_and(|grant| grant.class == Class::Low && grant.plaintext >= BULK_LOW_MIN)
        {
            BULK_READ_BUDGET
        } else {
            BODY_READ_BUDGET
        };
        for attempt in body_reads..budget {
            let remaining = self.body_end - self.body.len();
            if remaining == 0 {
                break;
            }
            // The retained allocation can fit multiple small records. Expose
            // only this body's remaining bytes to the transport.
            let mut dst = (&mut self.body).limit(remaining);
            let next = read.read_buf(&mut dst);
            let n = if attempt == 0 {
                next.await?
            } else {
                // After making progress, never park waiting for another
                // fragment. Return to the writer and grant scheduler.
                let Some(result) = futures::future::poll_immediate(next).await else {
                    break;
                };
                result?
            };
            if n == 0 {
                return Err(Error::ConnectionResetByPeer);
            }
        }
        Ok(self.body.len() == self.body_end)
    }
    /// Release the completed record's state, keeping a small buffer.
    fn reset(&mut self) {
        self.header_read = 0;
        self.parsed = None;
        self.body_start = 0;
        self.body_end = 0;
        self.body.clear();
        // The large body may already have moved into the next grant.
        if self.body.capacity() > RETAINED_RECEIVE_BYTES || self.parked_control.capacity() != 0 {
            self.body = std::mem::take(&mut self.parked_control);
        }
        // On authentication or decode failure, free the body before its
        // reservation wakes another reader waiting for those bytes.
        self.reservation = None;
    }
}

/// Full concrete stream framing component. The parent run-loop integration must
/// replace both old `MessageSender` and `MessageReader`; it must not wrap only one.
/// There is no legacy frame parser or optional protocol switch in this owner.
///
/// Readiness is defined per semantic class, so an ungranted Payload post does not
/// prevent enqueuing another class or emitting the bounded grant-control path.
pub(in crate::peer) struct CreditStream<E: Enc, T: Pload + ClassifyTopic> {
    // Field order matters: the read half is dropped before the unspent ledger.
    read: Box<dyn AsyncRead + Send + Unpin>,
    write: Box<dyn AsyncWrite + Send + Unpin>,
    reading: Reading,
    writing: Option<Writing>,
    /// One precharged control cell, empty while a control write owns it.
    control_buffer: Vec<u8>,
    read_first: bool,
    ledger: Ledger,
    queued: [VecDeque<Queued<T>>; CLASS_COUNT],
    send_bytes: [Arc<Partition>; CLASS_COUNT],
    maximum: [usize; CLASS_COUNT],
    next: [u64; CLASS_COUNT],
    cursor: usize,
    binding: Binding,
    crypto: cryptographer::Cryptographer<E>,
    peer: iroha_model_base::peer::Peer,
    connection: ConnectionId,
    caps: crate::network::TopicFrameCaps,
    failed: bool,
    ping: Option<(Header, bool)>,
    pong: Option<Header>,
    next_ping: u64,
    next_peer_ping: u64,
    authenticated_records: u64,
    remote_pings: run::InboundPingLimiter,
    path_delay: path_delay::PathDelay,
    last_gossip_len: usize,
    /// Two equal-size ordinary requests establish demand independently of
    /// scheduler jitter. Spending an advance cannot train this counter.
    isolated_requests: u8,
    /// Next exact successor and number of remaining consecutive grants.
    advance: Option<(Header, usize)>,
    /// One cleared record buffer under the Low writer charge, only while an
    /// authenticated successor is outstanding and the Low writer is idle.
    advance_storage: Option<FlushedData>,
    /// At most one timer on an otherwise idle delayed stream. No per-step allocation.
    pending_tail: Option<(std::pin::Pin<Box<tokio::time::Sleep>>, Tail)>,
    /// Consumed by the very next authenticated inbound record, whatever its kind.
    expected_tail: Option<Tail>,
}
/// Negotiated frame limits and liveness policy installed on one credit stream.
pub(in crate::peer) struct CreditStreamConfig {
    pub(in crate::peer) caps: crate::network::TopicFrameCaps,
    pub(in crate::peer) maximum: [usize; CLASS_COUNT],
    pub(in crate::peer) limits: OutboundFrameQueueLimits,
    pub(in crate::peer) idle_timeout: Duration,
}

impl<E: Enc, T: Pload + ClassifyTopic> CreditStream<E, T> {
    /// Construct only after verifying the signed mandatory record/geometry
    /// handshake. Local/remote class maxima are independent admissions.
    pub(in crate::peer) fn new(
        transport: negotiation::OwnedTransport,
        binding: Binding,
        crypto: cryptographer::Cryptographer<E>,
        peer: iroha_model_base::peer::Peer,
        connection: ConnectionId,
        CreditStreamConfig {
            caps,
            maximum,
            limits,
            idle_timeout,
        }: CreditStreamConfig,
    ) -> Result<Self, Error> {
        // NET1 restores the rejected constructor's premature source release.
        #[cfg(all(test, sumeragi_p2p_mutation = "NET1"))]
        let negotiation::OwnedTransport {
            read,
            write,
            source,
        } = transport;
        #[cfg(all(test, sumeragi_p2p_mutation = "NET1"))]
        let peer_matches = source.peer.as_ref() == peer.id();
        #[cfg(not(all(test, sumeragi_p2p_mutation = "NET1")))]
        let peer_matches = transport.source.peer.as_ref() == peer.id();
        if !peer_matches {
            return Err(Error::Format);
        }
        let reading = Reading::new(
            ncore::archived_payload_align::<T>(),
            record::encrypted_len::<E>(0)?,
        )?;
        let bytes = super::writer_partitions(maximum, limits)?;
        // Keep read/write/source in their ordered owner until every fallible
        // admission has passed. Rejection must close I/O before source reuse.
        #[cfg(not(all(test, sumeragi_p2p_mutation = "NET1")))]
        let negotiation::OwnedTransport {
            read,
            write,
            source,
        } = transport;
        Ok(Self {
            read,
            write,
            reading,
            writing: None,
            control_buffer: Vec::new(),
            read_first: false,
            ledger: Ledger::new(source),
            queued: std::array::from_fn(|_| VecDeque::new()),
            send_bytes: bytes.map(Partition::new),
            maximum,
            next: [1; CLASS_COUNT],
            cursor: 0,
            binding,
            crypto,
            peer,
            connection,
            caps,
            failed: false,
            ping: None,
            pong: None,
            next_ping: 1,
            next_peer_ping: 1,
            authenticated_records: 0,
            remote_pings: run::InboundPingLimiter::new(Instant::now(), idle_timeout),
            path_delay: path_delay::PathDelay::default(),
            last_gossip_len: 0,
            isolated_requests: 0,
            advance: None,
            advance_storage: None,
            pending_tail: None,
            expected_tail: None,
        })
    }
    /// Authenticated progress for idle detection. Tail markers never refresh it.
    pub(in crate::peer) fn authenticated_records(&self) -> u64 {
        self.authenticated_records
    }
    #[cfg(test)]
    pub(super) fn probe_pending(&self) -> bool {
        self.ping.is_some()
    }

    /// One bounded probe at a time. Probes never borrow application grants.
    pub(in crate::peer) fn request_ping(&mut self) -> Result<(), Error> {
        if self.failed {
            return Err(Error::Format);
        }
        if self.ping.is_none() {
            self.ping = Some((Header::ping(self.binding.outgoing, self.next_ping)?, false));
            self.isolated_requests = 0;
        }
        Ok(())
    }
    pub(in crate::peer) fn can_enqueue(&self, class: Class) -> bool {
        let writing = self.writing.as_ref().and_then(|w| w.class) == Some(class);
        !self.failed && self.queued[class.index()].len() + usize::from(writing) < CREDIT_WINDOW
    }
    /// Counted at peer admission, encoded only when this class's writer is free.
    fn prepare(
        &self,
        header: Header,
        payload: &T,
        topic: Topic,
        flushed: Option<FlushedData>,
    ) -> Result<Body<T>, Error> {
        let length = usize::try_from(header.plaintext).map_err(|_| Error::Format)?;
        let charge = length
            .checked_mul(2)
            .and_then(|n| n.checked_add(ENVELOPE_BYTES))
            .ok_or(Error::FrameTooLarge)?;
        // An equal-size successor already owns the same class partition.
        // On a size change release the previous record and its charge
        // before attempting the new reservation.
        let class = header.class()?;
        let budget = &self.send_bytes[class.index()];
        let reuse = flushed.filter(|old| old.lease.matches(budget, charge));
        let (recycled, bytes) = if let Some(old) = reuse {
            ((old.record, old.spare_raw), old.lease)
        } else {
            let bytes = budget.try_reserve(charge).ok_or(Error::Format)?;
            ((Vec::new(), Vec::new()), bytes)
        };
        // During promotion the new head is still in slot zero. A matching
        // successor can arrive while the head awaits its grant or flush.
        // Keep its cleared raw allocation under the same two-body charge
        // unless the next post is already known to have a different size.
        let keep_raw = class == Class::Low
            && self.queued[class.index()]
                .get(1)
                .map_or(length >= MEDIUM_LOW_MIN, |next| {
                    next.header.plaintext == header.plaintext
                });
        let record = record::PreparedRecord::data::<E>(
            header,
            &self.reading.layout,
            payload,
            topic,
            self.path_delay.path().level(length),
            recycled,
            keep_raw,
        )?;
        Ok(Body::Prepared(record, bytes))
    }
    /// A blocked post is returned intact. Invalid encoding also returns its
    /// actual owner; the caller must preserve/report failure, never retry with
    /// a synthesized ownership token or drop an accepted upstream occurrence.
    #[expect(
        clippy::result_large_err,
        reason = "capacity refusal returns the original retained post without a new allocation or loss of upstream custody"
    )]
    pub(in crate::peer) fn enqueue(
        &mut self,
        post: RetainedPost<T>,
    ) -> Result<(), (Error, RetainedPost<T>)> {
        let payload = &post.message;
        let topic = payload.topic();
        let class = Class::ordinary_for_topic(topic);
        let i = class.index();
        if !self.can_enqueue(class) {
            return Err((Error::Format, post));
        }
        // Admission counted this exact payload. Recheck negotiated limits
        // here and verify the actual encoded extent in PreparedRecord::new.
        let length = post.payload_frame_len;
        if let Err(e) = run::check_receive_credit_len::<E>(length, self.maximum[i]) {
            return Err((e, post));
        }
        if length > self.caps.for_topic(topic) {
            return Err((Error::InboundTopicCapExceeded, post));
        }
        let Some(next) = self.next[i].checked_add(1) else {
            return Err((Error::Format, post));
        };
        let mut header = match Header::request(self.binding.outgoing, class, self.next[i], length) {
            Ok(h) => h,
            Err(e) => return Err((e, post)),
        };
        let immediate =
            self.queued[i].is_empty() && self.writing.as_ref().and_then(|w| w.class) != Some(class);
        let run_eligible = immediate
            && class == Class::Low
            && length <= record::GOSSIP_ADVANCE_MAX as usize
            && topic == Topic::TxGossip;
        let (body, ownership) = if immediate {
            // A mismatched Low post must release the idle writer charge
            // before reserving a new one. Other classes have separate budgets.
            let storage = if class == Class::Low {
                self.advance_storage.take().filter(|_| {
                    run_eligible && self.advance.is_some_and(|(next, _)| next == header)
                })
            } else {
                None
            };
            let prepared = match self.prepare(header, payload, topic, storage) {
                Ok(body) => body,
                Err(e) => return Err((e, post)),
            };
            (prepared, post.into_parts().1)
        } else {
            let (message, ownership) = post.into_parts();
            (Body::Retained(Box::new(message)), ownership)
        };
        // Commit only after admission and preparation succeed. A real
        // Request for this sequence relinquishes any mismatched advance.
        let mut phase = Phase::Waiting;
        if class == Class::Low {
            let advance = self.advance.take();
            if !run_eligible || self.last_gossip_len != length {
                self.isolated_requests = 0;
            }
            if run_eligible {
                if let Some((next_header, remaining)) = advance
                    && next_header == header
                {
                    if remaining > 1 {
                        let mut successor = header;
                        successor.sequence = next;
                        self.advance = Some((successor, remaining - 1));
                    }
                    phase = Phase::GrantedRun;
                } else if self.isolated_requests == 2 && next < u64::MAX {
                    header = header.with_kind(Kind::RequestRun);
                } else {
                    self.isolated_requests = (self.isolated_requests + 1).min(2);
                }
            }
            self.last_gossip_len = if run_eligible { length } else { 0 };
        }
        self.pending_tail = None;
        self.queued[i].push_back(Queued {
            header,
            phase,
            body,
            ownership,
        });
        self.next[i] = next;
        Ok(())
    }
    #[cfg(test)]
    fn schedule(&mut self, check_grants: bool) -> Result<(), Error> {
        self.schedule_with_wait(check_grants, || ()).map(drop)
    }

    /// A capacity release can affect the next poll only when grants are
    /// the sole ready action and no grant can be funded. Any other ready
    /// action installs a writer or fails the stream before it can park.
    fn schedule_with_wait<W>(
        &mut self,
        check_grants: bool,
        register: impl Fn() -> W,
    ) -> Result<Option<W>, Error> {
        if self.writing.is_some() {
            return Ok(None);
        }
        // Grants form a FIFO prefix and unsent requests a suffix. Inspect
        // the ends once per class, then search only the winning request FIFO.
        let queues = self.queued.each_ref().map(|queue| {
            (
                queue.back().is_some_and(|p| p.phase == Phase::Waiting),
                queue.front().is_some_and(|p| p.phase.granted()),
            )
        });
        let mut ready = ready_ranks(
            &queues,
            check_grants,
            self.ping.as_ref().is_some_and(|(_, sent)| !*sent),
            self.pong.is_some(),
        );
        let mut controls = |headers: &[Header]| {
            Writing::controls(
                &self.crypto,
                &self.reading.layout,
                headers,
                std::mem::take(&mut self.control_buffer),
            )
        };
        while let Some(rank) = next_ready_rank(ready, self.cursor) {
            let writing = if rank == PING_RANK {
                let (header, sent) = self.ping.as_mut().expect("ready ping");
                if let Some((advance, _)) = self.advance.take() {
                    // The next heartbeat provides a bounded opportunity to
                    // return unused capacity without a separate idle timer.
                    self.advance_storage = None;
                    self.pending_tail = None;
                    self.writing = Some(controls(&[advance.with_kind(Kind::Return)])?);
                    return Ok(None);
                }
                let writing = controls(std::slice::from_ref(header))?;
                *sent = true;
                writing
            } else if rank == PONG_RANK {
                controls(&[self.pong.take().expect("ready pong")])?
            } else {
                let i = Class::SCHEDULE[rank / 3].index();
                match rank % 3 {
                    0 => {
                        let backlog = self.queued[i].len() > 1;
                        // Before a ready Data turn, only a bulk head and bulk
                        // requests justify putting extra controls on the wire.
                        // Without Data, keep grouping above the small gossip limit.
                        let data_ready = queues[i].1;
                        let group_min = if data_ready {
                            BULK_LOW_MIN as u64
                        } else {
                            u64::from(record::SMALL_GOSSIP_MAX) + 1
                        };
                        let can_group = backlog
                            && i == Class::Low.index()
                            && !check_grants
                            && ready & !(REQUEST_RANKS[i] << 1) == REQUEST_RANKS[i]
                            && (!data_ready || self.queued[i][0].header.plaintext >= group_min);
                        let mut waiting = self.queued[i].iter_mut();
                        let post = waiting
                            .find(|p| p.phase == Phase::Waiting)
                            .expect("ready request");
                        if backlog && post.header.kind()? == Kind::RequestRun {
                            post.header = post.header.with_kind(Kind::Request);
                        }
                        post.phase = Phase::Requested;
                        if i == Class::Low.index() {
                            self.path_delay.sent(post.header.sequence);
                        }
                        if can_group && post.header.plaintext >= group_min {
                            // Determine the group before sealing so that even
                            // a full control cell only needs one allocation.
                            let slots = control_slots::<E>(&self.reading.layout)?;
                            let mut headers = [post.header; CONTROL_GROUP];
                            let mut count = 1;
                            for next in waiting.take(slots.saturating_sub(1)) {
                                if next.header.plaintext < group_min
                                    || next.header.kind()? != Kind::Request
                                {
                                    break;
                                }
                                headers[count] = next.header;
                                count += 1;
                                next.phase = Phase::Requested;
                            }
                            controls(&headers[..count])?
                        } else {
                            controls(std::slice::from_ref(&post.header))?
                        }
                    }
                    1 => {
                        let post = self.queued[i].pop_front().expect("checked granted post");
                        let class = post.header.class()?;
                        Writing::data(&self.crypto, post, class)?
                    }
                    _ => {
                        // All grant ranks share one ledger. A blocked pass
                        // removes every grant rank for this turn. Only an
                        // uncontested Low grant can fund more requests.
                        let waiting = (ready == GRANT_RANKS).then(&register);
                        let Some(header) = self.ledger.next_grant()? else {
                            if waiting.is_some() {
                                return Ok(waiting);
                            }
                            ready &= !GRANT_RANKS;
                            continue;
                        };
                        // Capacity is now committed. No need to wake this
                        // stream for other releases while grouping or sealing.
                        drop(waiting);
                        let low = Class::Low.index();
                        if ready == GRANT_RANKS
                            && header.class()? == Class::Low
                            && header.kind()? == Kind::Grant
                            && header.plaintext >= MEDIUM_LOW_MIN as u64
                            && self.ledger.requests[low].len() > self.ledger.granted[low]
                        {
                            let slots = control_slots::<E>(&self.reading.layout)?;
                            let mut headers = [header; CONTROL_GROUP];
                            let count =
                                1 + self.ledger.extend_low_grants(&mut headers[1..slots])?;
                            controls(&headers[..count])?
                        } else {
                            controls(&[header])?
                        }
                    }
                }
            };
            self.pending_tail = None;
            self.writing = Some(writing);
            self.cursor = (rank + 1) % RANKS;
            return Ok(None);
        }
        Ok(None)
    }
    /// Give an isolated request its grant turn immediately. When there is
    /// already a Low backlog, accept a bounded prefix of buffered requests
    /// before replying. Never park or read another kind of body here.
    fn receive_turn(
        &mut self,
        cx: &mut std::task::Context<'_>,
    ) -> Result<Option<PeerMessage<T>>, Error> {
        let collect = self.writing.is_none()
            && !self.ledger.requests[Class::Low.index()].is_empty()
            && self.reading.parsed.as_ref().is_some_and(groupable_request);
        let message = self.receive()?;
        if collect {
            for _ in 1..CONTROL_GROUP {
                let ready = {
                    let read = std::pin::pin!(self.reading.advance_record::<E, true>(
                        &mut *self.read,
                        &mut self.ledger,
                        &self.binding,
                        false,
                    ));
                    read.poll(cx)
                };
                // A partial prefix, header or tag resumes on the normal path.
                let std::task::Poll::Ready(complete) = ready else {
                    break;
                };
                if !complete? {
                    break;
                }
                if self.receive()?.is_some() {
                    return Err(Error::Format);
                }
            }
        }
        Ok(message)
    }

    /// Authenticate and apply the record completed by `self.reading`.
    fn receive(&mut self) -> Result<Option<PeerMessage<T>>, Error> {
        let header = self.reading.parsed.take().ok_or(Error::Format)?;
        let prefixed_header = self.reading.prefixed_header;
        let mut body = core::mem::take(&mut self.reading.body);
        let outcome = self.receive_sealed(
            header,
            &prefixed_header[4..self.reading.header_read],
            &mut body,
        );
        self.reading.body = body;
        self.reading.reset();
        outcome
    }
    fn receive_sealed(
        &mut self,
        header: Header,
        header_bytes: &[u8],
        body: &mut Vec<u8>,
    ) -> Result<Option<PeerMessage<T>>, Error> {
        let sealed = &mut body[self.reading.body_start..];
        let plaintext = record::open(&self.crypto, header_bytes, sealed)?;
        let expected_tail = self.expected_tail.take();
        let outcome = match header.kind()? {
            Kind::Tail => {
                if !plaintext.is_empty() || expected_tail != Some(Tail::from(header)) {
                    return Err(Error::Format);
                }
                // A marker is one-way. It earns no credit and cannot refresh liveness.
                return Ok(None);
            }
            Kind::Ping => {
                if !plaintext.is_empty()
                    || self.pong.is_some()
                    || header.sequence != self.next_peer_ping
                    || !self.remote_pings.admit_at(Instant::now())
                {
                    return Err(Error::Format);
                }
                self.next_peer_ping = self.next_peer_ping.checked_add(1).ok_or(Error::Format)?;
                self.pong = Some(header.with_kind(Kind::Pong));
                None
            }
            Kind::Pong => {
                if !plaintext.is_empty()
                    || !self
                        .ping
                        .as_ref()
                        .is_some_and(|(ping, sent)| *sent && ping.with_kind(Kind::Pong) == header)
                {
                    return Err(Error::Format);
                }
                // This exact authenticated response retires the sole local probe.
                // It does not spend or replenish the remote Ping request budget.
                self.next_ping = self.next_ping.checked_add(1).ok_or(Error::Format)?;
                self.ping = None;
                None
            }
            Kind::Request | Kind::RequestRun => {
                if !plaintext.is_empty() {
                    return Err(Error::Format);
                }
                // Ordinary Low requests do not identify their topic. A run
                // commits every record to public gossip before reservation.
                if header.kind()? == Kind::RequestRun
                    && header.plaintext
                        > self
                            .caps
                            .for_topic(crate::network::message::Topic::TxGossip)
                            as u64
                {
                    return Err(Error::InboundTopicCapExceeded);
                }
                self.ledger.request(header)?;
                None
            }
            Kind::Return => {
                if !plaintext.is_empty() {
                    return Err(Error::Format);
                }
                self.ledger.return_advance(header)?;
                None
            }
            Kind::Grant | Kind::GrantPair | Kind::GrantRun => {
                if !plaintext.is_empty() {
                    return Err(Error::Format);
                }
                let class = header.class()?;
                let queue = &mut self.queued[class.index()];
                let sole = queue.len() == 1;
                let post = queue
                    .iter_mut()
                    .find(|p| !p.phase.granted())
                    .ok_or(Error::Format)?;
                let kind = header.kind()?;
                if post.phase != Phase::Requested || post.header.with_kind(kind) != header {
                    return Err(Error::Format);
                }
                post.phase = if matches!(kind, Kind::GrantPair | Kind::GrantRun) {
                    if post.header.kind()? != Kind::RequestRun || self.advance.is_some() {
                        return Err(Error::Format);
                    }
                    // A queued successor already has its own Request. It
                    // declines the entire advance in stream order.
                    if sole {
                        let mut next = header.with_kind(Kind::Request);
                        next.sequence += 1;
                        let remaining = if kind == Kind::GrantRun {
                            record::GOSSIP_RUN - 1
                        } else {
                            1
                        };
                        self.advance = Some((next, remaining));
                    }
                    Phase::GrantedRun
                } else {
                    Phase::Granted
                };
                if class == Class::Low {
                    self.path_delay.granted(header.sequence);
                }
                None
            }
            Kind::Data => {
                let reservation = self.reading.reservation.as_mut().ok_or(Error::Format)?;
                if plaintext.len() != header.body_len()? {
                    return Err(Error::Format);
                }
                let decoded = if header.zstd_len == 0 {
                    let required = (reservation.scope != GrantScope::Class)
                        .then_some(crate::network::message::Topic::TxGossip);
                    run::receive_credit_decode::<T>(
                        plaintext,
                        reservation.class,
                        self.caps,
                        required,
                    )?
                } else {
                    // The AEAD tag has verified. Expand only into storage
                    // covered by this grant's scratch lease.
                    let topic = crate::network::message::Topic::TxGossip;
                    if reservation.plaintext > self.caps.for_topic(topic) {
                        return Err(Error::InboundTopicCapExceeded);
                    }
                    let frame = record::expand_gossip(
                        plaintext,
                        reservation.plaintext,
                        self.reading.payload_align,
                        &mut reservation.decode_buffer,
                    )?;
                    run::receive_credit_decode::<T>(
                        frame,
                        reservation.class,
                        self.caps,
                        Some(topic),
                    )?
                };
                // Transfer cleared buffers only after authentication and
                // decoding, and only to a matching, independently funded
                // successor. Controls and speculative advances never get one.
                if reservation.class == Class::Low
                    && (header.zstd_len != 0 || body.capacity() > RETAINED_RECEIVE_BYTES)
                    && let Some(grant) = self.ledger.low_storage_successor(header.plaintext)
                {
                    if body.capacity() > RETAINED_RECEIVE_BYTES {
                        body.clear();
                        grant.wire_buffer = std::mem::take(body);
                    }
                    if header.zstd_len != 0 {
                        reservation.decode_buffer.clear();
                        grant.decode_buffer = std::mem::take(&mut reservation.decode_buffer);
                    }
                }
                if reservation.scope == GrantScope::Run && header.allows_tail_length() {
                    self.expected_tail = Some(Tail::from(header));
                }
                let grant = self.reading.reservation.take().ok_or(Error::Format)?;
                Some(grant.delivered(self.peer.clone(), decoded, self.connection))
            }
        };
        self.authenticated_records = self
            .authenticated_records
            .checked_add(1)
            .ok_or(Error::Format)?;
        Ok(outcome)
    }
    /// Service real read/write halves and local released-credit wakeups. Every
    /// error fences this tenure. A caller may drop it only after retaining its
    /// failure outcome; resuming its partially consumed ledger is forbidden.
    pub(in crate::peer) async fn step(&mut self) -> Result<Option<PeerMessage<T>>, Error> {
        if self.failed {
            return Err(Error::Format);
        }
        let result = self.step_inner().await;
        if result.is_err() {
            self.failed = true;
        }
        result
    }
    async fn step_inner(&mut self) -> Result<Option<PeerMessage<T>>, Error> {
        let pool = (self.writing.is_none() && self.ledger.has_grant_candidate())
            .then(|| Arc::clone(&self.ledger.source.pool));
        let (waiting, changed) = self
            .schedule_with_wait(pool.is_some(), || {
                // Register before the single reservation pass. notify_waiters
                // covers Notified from creation, even before its first poll.
                let pool = pool.as_deref().expect("grant rank requires a candidate");
                let registration = super::BlockedOnRelease::register(pool);
                (registration, pool.changed.notified())
            })?
            .unzip();
        enum Progress {
            Read(bool),
            Write(bool),
            Released,
        }
        let progress = {
            let read = self.reading.advance::<E>(
                &mut *self.read,
                &mut self.ledger,
                &self.binding,
                self.writing.is_some(),
            );
            let write = async {
                if self.writing.is_none() {
                    let Some((timer, key)) = &mut self.pending_tail else {
                        return std::future::pending().await;
                    };
                    timer.await;
                    let header = Header::request(
                        self.binding.outgoing,
                        Class::Low,
                        key.sequence,
                        usize::try_from(key.plaintext).map_err(|_| Error::Format)?,
                    )?
                    .with_kind(Kind::Tail);
                    // Cancellation while the socket is blocked must leave
                    // the writer free for a real post, grant or heartbeat.
                    // Only this idle marker races a live read that borrows
                    // the stream layout. Resolve its layout on timer expiry.
                    let mut marker = Writing::controls(
                        &self.crypto,
                        &Header::layout()?,
                        &[header],
                        std::mem::take(&mut self.control_buffer),
                    )?;
                    marker.write_chunk(&mut *self.write).await?;
                    self.pending_tail = None;
                    // From the first byte through flush, preserve the offset
                    // across every select, just as for an application record.
                    let partial = marker.offset < marker.record.len();
                    self.writing = Some(marker);
                    if partial {
                        return Ok(false);
                    }
                }
                self.writing
                    .as_mut()
                    .expect("scheduled writer")
                    .advance(&mut *self.write)
                    .await
            };
            let released = futures::future::OptionFuture::from(changed);
            // Alternate first poll after progress. A ready request or grant
            // must not repeatedly lose to buffered reads, and a busy writer
            // must still service the peer. A blocked half never holds up I/O.
            if self.read_first {
                tokio::select! {
                    biased;
                    r = read => Progress::Read(r?),
                    w = write => Progress::Write(w?),
                    Some(()) = released, if waiting.is_some() => Progress::Released,
                }
            } else {
                tokio::select! {
                    biased;
                    w = write => Progress::Write(w?),
                    Some(()) = released, if waiting.is_some() => Progress::Released,
                    r = read => Progress::Read(r?),
                }
            }
        };
        self.read_first = !matches!(progress, Progress::Read(_));
        match progress {
            Progress::Read(true) => {
                // Keep the opportunistic read off the suspended future. It
                // always finishes within the current poll and uses its waker.
                std::future::poll_fn(|cx| std::task::Poll::Ready(self.receive_turn(cx))).await
            }
            Progress::Read(false) | Progress::Write(false) | Progress::Released => Ok(None),
            Progress::Write(true) => {
                // Only a completed flush can transfer storage. The exact post
                // has already received its acknowledgement in advance().
                let flushed = self.writing.take().expect("completed writer");
                let Some(class) = flushed.class else {
                    if flushed.record.capacity() <= ENVELOPE_BYTES {
                        self.control_buffer = flushed.record;
                        self.control_buffer.clear();
                    }
                    return Ok(None);
                };
                if let Some(key) = flushed.tail
                    && self.path_delay.path() == record::GossipPath::Delayed
                    && self.queued.iter().all(VecDeque::is_empty)
                {
                    self.pending_tail = Some((Box::pin(tokio::time::sleep(TAIL_DELAY)), key));
                }
                let queue = &self.queued[class.index()];
                let mut storage = FlushedData {
                    record: flushed.record,
                    spare_raw: flushed.spare_raw,
                    lease: flushed.bytes.ok_or(Error::Format)?,
                };
                if let Some(head) = queue.front() {
                    let Body::Retained(payload) = &head.body else {
                        return Err(Error::Format);
                    };
                    let prepared =
                        self.prepare(head.header, payload, payload.topic(), Some(storage))?;
                    self.queued[class.index()][0].body = prepared;
                } else if class == Class::Low
                    && let Some((next, _)) = self.advance
                {
                    // Raw records include the envelope. For medium compressed
                    // records cap the idle allocation itself, even if only a
                    // small fraction held the encoded message.
                    let keep = if next.plaintext <= u64::from(record::SMALL_GOSSIP_MAX) {
                        storage.record.len() as u64 > next.plaintext
                    } else {
                        next.plaintext >= MEDIUM_LOW_MIN as u64
                            && storage.record.capacity() <= MEDIUM_LOW_MIN
                    };
                    if keep {
                        storage.record.clear();
                        storage.spare_raw = Vec::new();
                        self.advance_storage = Some(storage);
                    }
                }
                Ok(None)
            }
        }
    }
}

#[cfg(test)]
#[tokio::test]
async fn malformed_tag_fences_reader_without_delivery_or_unspent_grant_reuse() {
    use super::tests::{crypto, peer, pool};
    use crate::network::admission_class_tests::AdmissionFixture as Fixture;
    use iroha_crypto::encryption::ChaCha20Poly1305;
    let p = pool(3);
    let remote = peer(31);
    let local = peer(32);
    let cipher = crypto();
    let binding = Binding::verified(
        &test_network_id("malformed grant data"),
        local.id(),
        remote.id(),
        cipher.session_binding,
        [71; 32],
        p.geometry,
        p.geometry,
    )
    .unwrap();
    let incoming = binding.incoming;
    let (mut raw, receiver) = tokio::io::duplex(7);
    let (read, write) = tokio::io::split(receiver);
    let mut stream = CreditStream::<ChaCha20Poly1305, Fixture>::new(
        negotiation::OwnedTransport {
            read: Box::new(read),
            write: Box::new(write),
            source: p.bind(remote.id()).unwrap(),
        },
        binding,
        cipher.clone(),
        remote.clone(),
        99,
        CreditStreamConfig {
            caps: crate::network::TopicFrameCaps::uniform(1024),
            maximum: [1024; CLASS_COUNT],
            limits: OutboundFrameQueueLimits::new_with_progress_reserve(
                256 * 1024,
                128 * 1024,
                256 * 1024,
                32,
                32,
            ),
            idle_timeout: Duration::from_secs(20),
        },
    )
    .unwrap();
    let mut plaintext = Vec::new();
    run::receive_credit_encode(&Fixture::Payload(1), &mut plaintext).unwrap();
    let request = Header::request(incoming, Class::Payload, 1, plaintext.len()).unwrap();
    stream.ledger.request(request).unwrap();
    let grant = stream.ledger.next_grant().unwrap().unwrap();
    stream
        .ledger
        .request(Header::request(incoming, Class::Lane, 1, 200).unwrap())
        .unwrap();
    stream.ledger.next_grant().unwrap().unwrap();
    let (header, mut ciphertext) =
        record::seal(&cipher, &grant.with_kind(Kind::Data), &plaintext).unwrap();
    *ciphertext.last_mut().unwrap() ^= 1;
    let send = async {
        raw.write_all(&u32::try_from(header.len()).unwrap().to_be_bytes())
            .await
            .unwrap();
        raw.write_all(&header).await.unwrap();
        raw.write_all(&ciphertext).await.unwrap();
    };
    let receive = async {
        loop {
            match stream.step().await {
                Ok(None) => {}
                Ok(Some(_)) => panic!("forged AEAD data reached the application"),
                Err(_) => break,
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(send, receive);
    })
    .await
    .unwrap();
    assert!(stream.failed);
    assert!(stream.reading.reservation.is_none());
    assert!(stream.reading.body.is_empty());
    assert_eq!(
        stream.authenticated_records(),
        0,
        "unauthenticated partial bytes never refresh idle liveness"
    );
    assert!(stream.step().await.is_err());
    assert!(
        p.bind(remote.id()).is_err(),
        "failed but unclosed reader still owns its control tenure"
    );
    assert_eq!(
        stream.ledger.source.partition.counts[Class::Lane.index()].retained_total(),
        1,
        "unspent grant remains owned until reader close"
    );
    drop(stream);
    let next = p.bind(remote.id()).unwrap();
    assert!(next.reserve(Class::Lane, 200).is_some());
}

#[cfg(test)]
#[tokio::test]
async fn data_record_is_sealed_when_granted_not_when_enqueued() {
    use super::tests::{crypto, peer, pool};
    use crate::network::admission_class_tests::AdmissionFixture as Fixture;
    use iroha_crypto::encryption::ChaCha20Poly1305;
    let p = pool(3);
    let remote = peer(35);
    let local = peer(36);
    let cipher = crypto();
    let binding = Binding::verified(
        &test_network_id("grant-time data sealing"),
        local.id(),
        remote.id(),
        cipher.session_binding,
        [73; 32],
        p.geometry,
        p.geometry,
    )
    .unwrap();
    let outgoing = binding.outgoing;
    let (_raw, transport) = tokio::io::duplex(64);
    let (read, write) = tokio::io::split(transport);
    let mut stream = CreditStream::<ChaCha20Poly1305, Fixture>::new(
        negotiation::OwnedTransport {
            read: Box::new(read),
            write: Box::new(write),
            source: p.bind(remote.id()).unwrap(),
        },
        binding,
        cipher.clone(),
        remote.clone(),
        102,
        CreditStreamConfig {
            caps: crate::network::TopicFrameCaps::uniform(1024),
            maximum: [1024; CLASS_COUNT],
            limits: OutboundFrameQueueLimits::new_with_progress_reserve(
                256 * 1024,
                128 * 1024,
                256 * 1024,
                32,
                32,
            ),
            idle_timeout: Duration::from_secs(20),
        },
    )
    .unwrap();
    let mut expected = Vec::new();
    run::receive_credit_encode(&Fixture::Payload(7), &mut expected).unwrap();
    let (post, _flush_ack) = super::tests::post(Fixture::Payload(7));
    assert!(stream.enqueue(post).is_ok());
    let queued = stream.queued[Class::Payload.index()]
        .front_mut()
        .expect("enqueued post");
    let Body::Prepared(record, _) = &queued.body else {
        panic!("head must be prepared")
    };
    let prepared = record.bytes();
    let allocation = prepared.as_ptr();
    let start = 4
        + queued.header.with_kind(Kind::Data).bytes().unwrap().len()
        + core::mem::size_of::<aead::Nonce<ChaCha20Poly1305>>();
    assert_eq!(
        &prepared[start..start + expected.len()],
        expected.as_slice(),
        "enqueue keeps the canonical plaintext; sealing waits for the grant"
    );
    queued.phase = Phase::Granted;
    stream
        .schedule(stream.ledger.has_grant_candidate())
        .unwrap();
    let writing = stream.writing.as_ref().expect("granted data is scheduled");
    assert_eq!(writing.class, Some(Class::Payload));
    let record = &writing.record;
    assert_eq!(
        record.as_ptr(),
        allocation,
        "grant keeps the queued allocation"
    );
    let header_len = u32::from_be_bytes(record[..4].try_into().unwrap()) as usize;
    let header_bytes = &record[4..4 + header_len];
    assert_eq!(
        Header::decode(header_bytes).unwrap(),
        Header::request(outgoing, Class::Payload, 1, expected.len())
            .unwrap()
            .with_kind(Kind::Data)
    );
    let mut sealed = record[4 + header_len..].to_vec();
    assert_eq!(
        &*record::open(&cipher, header_bytes, &mut sealed).unwrap(),
        expected.as_slice(),
        "the grant-time record carries exactly the enqueued plaintext"
    );
}

#[cfg(test)]
#[tokio::test]
async fn authenticated_health_burst_keeps_original_limit_and_cannot_refresh_idle_forever() {
    use super::tests::{crypto, peer, pool};
    use crate::network::admission_class_tests::AdmissionFixture as Fixture;
    use iroha_crypto::encryption::ChaCha20Poly1305;
    let p = pool(3);
    let remote = peer(33);
    let local = peer(34);
    let cipher = crypto();
    let binding = Binding::verified(
        &test_network_id("bounded native health controls"),
        local.id(),
        remote.id(),
        cipher.session_binding,
        [72; 32],
        p.geometry,
        p.geometry,
    )
    .unwrap();
    let incoming = binding.incoming;
    let (mut raw, receiver) = tokio::io::duplex(7);
    let (read, write) = tokio::io::split(receiver);
    let mut stream = CreditStream::<ChaCha20Poly1305, Fixture>::new(
        negotiation::OwnedTransport {
            read: Box::new(read),
            write: Box::new(write),
            source: p.bind(remote.id()).unwrap(),
        },
        binding,
        cipher.clone(),
        remote.clone(),
        100,
        CreditStreamConfig {
            caps: crate::network::TopicFrameCaps::uniform(1024),
            maximum: [1024; CLASS_COUNT],
            limits: OutboundFrameQueueLimits::new_with_progress_reserve(
                256 * 1024,
                128 * 1024,
                256 * 1024,
                32,
                32,
            ),
            idle_timeout: Duration::from_secs(20),
        },
    )
    .unwrap();
    let sender = async {
        for sequence in 1..=3 {
            let (header, ciphertext) =
                record::seal(&cipher, &Header::ping(incoming, sequence).unwrap(), &[]).unwrap();
            raw.write_all(&u32::try_from(header.len()).unwrap().to_be_bytes())
                .await
                .unwrap();
            raw.write_all(&header).await.unwrap();
            raw.write_all(&ciphertext).await.unwrap();
            if sequence < 3 {
                let length = raw.read_u32().await.unwrap() as usize;
                assert!(length <= record::HEADER_CAP);
                let mut reply_header = vec![0; length];
                raw.read_exact(&mut reply_header).await.unwrap();
                let mut reply = vec![0; record::encrypted_len::<ChaCha20Poly1305>(0).unwrap()];
                raw.read_exact(&mut reply).await.unwrap();
                assert!(
                    record::open(&cipher, &reply_header, &mut reply)
                        .unwrap()
                        .is_empty()
                );
            }
        }
    };
    let receiver = async {
        loop {
            match stream.step().await {
                Ok(None) => {}
                Ok(Some(_)) => panic!("transport health is not application data"),
                Err(_) => break,
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(3), async {
        tokio::join!(sender, receiver);
    })
    .await
    .unwrap();
    assert!(stream.failed);
    assert_eq!(
        stream.authenticated_records(),
        2,
        "excess authenticated health must not refresh idle liveness"
    );
    drop(stream);
    assert!(p.bind(remote.id()).is_ok());
}

#[cfg(test)]
mod health_tests;

#[cfg(test)]
mod reading_tests;

#[cfg(test)]
mod constructor_tests {
    use super::super::tests::{crypto, peer, pool};
    use super::*;
    use crate::network::admission_class_tests::AdmissionFixture as Fixture;
    use iroha_crypto::encryption::ChaCha20Poly1305;
    use std::{
        pin::Pin,
        sync::{
            Mutex,
            atomic::{AtomicBool, Ordering},
        },
        task::{Context, Poll},
    };

    #[derive(Default)]
    struct ClosureObservation {
        order: Mutex<Vec<&'static str>>,
        reclaimed_before_io_closed: AtomicBool,
    }
    struct ObservedIo<I> {
        io: I,
        pool: Arc<Pool>,
        peer: PeerId,
        label: &'static str,
        observation: Arc<ClosureObservation>,
    }
    impl<I: AsyncRead + Unpin> AsyncRead for ObservedIo<I> {
        fn poll_read(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buffer: &mut tokio::io::ReadBuf<'_>,
        ) -> Poll<std::io::Result<()>> {
            Pin::new(&mut self.io).poll_read(cx, buffer)
        }
    }
    impl<I: AsyncWrite + Unpin> AsyncWrite for ObservedIo<I> {
        fn poll_write(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            bytes: &[u8],
        ) -> Poll<std::io::Result<usize>> {
            Pin::new(&mut self.io).poll_write(cx, bytes)
        }
        fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Pin::new(&mut self.io).poll_flush(cx)
        }
        fn poll_shutdown(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
        ) -> Poll<std::io::Result<()>> {
            Pin::new(&mut self.io).poll_shutdown(cx)
        }
    }
    impl<I> Drop for ObservedIo<I> {
        fn drop(&mut self) {
            if self.pool.bind(&self.peer).is_ok() {
                self.observation
                    .reclaimed_before_io_closed
                    .store(true, Ordering::SeqCst);
            }
            self.observation.order.lock().unwrap().push(self.label);
        }
    }
    #[derive(Clone, Copy)]
    enum Construction {
        Accepted,
        WrongPeer,
        UnfundedWriter,
    }
    fn assert_constructor_tenure(outcome: Construction) {
        let p = pool(3);
        let local = peer(81);
        let remote = peer(82);
        let cipher = crypto();
        let binding = Binding::verified(
            &test_network_id("credit constructor custody"),
            local.id(),
            remote.id(),
            cipher.session_binding,
            [83; 32],
            p.geometry,
            p.geometry,
        )
        .unwrap();
        let observation = Arc::new(ClosureObservation::default());
        let transport = negotiation::OwnedTransport {
            read: Box::new(ObservedIo {
                io: tokio::io::empty(),
                pool: Arc::clone(&p),
                peer: remote.id().clone(),
                label: "read",
                observation: Arc::clone(&observation),
            }),
            write: Box::new(ObservedIo {
                io: tokio::io::sink(),
                pool: Arc::clone(&p),
                peer: remote.id().clone(),
                label: "write",
                observation: Arc::clone(&observation),
            }),
            source: p.bind(remote.id()).unwrap(),
        };
        let configured_peer = if matches!(outcome, Construction::WrongPeer) {
            peer(84)
        } else {
            remote.clone()
        };
        let high_bytes = if matches!(outcome, Construction::UnfundedWriter) {
            1
        } else {
            256 * 1024
        };
        let result = CreditStream::<ChaCha20Poly1305, Fixture>::new(
            transport,
            binding,
            cipher,
            configured_peer,
            85,
            CreditStreamConfig {
                caps: crate::network::TopicFrameCaps::uniform(1024),
                maximum: [1024; CLASS_COUNT],
                limits: OutboundFrameQueueLimits::new_with_progress_reserve(
                    high_bytes,
                    128 * 1024,
                    256 * 1024,
                    32,
                    32,
                ),
                idle_timeout: Duration::from_secs(20),
            },
        );
        match outcome {
            Construction::Accepted => {
                let stream = result.unwrap();
                assert!(observation.order.lock().unwrap().is_empty());
                assert!(
                    p.bind(remote.id()).is_err(),
                    "live stream must retain its exact source"
                );
                drop(stream);
            }
            Construction::WrongPeer => assert!(matches!(result, Err(Error::Format))),
            Construction::UnfundedWriter => assert!(matches!(result, Err(Error::FrameTooLarge))),
        }
        assert!(
            !observation
                .reclaimed_before_io_closed
                .load(Ordering::SeqCst),
            "source cannot be rebound while either I/O half remains alive"
        );
        assert_eq!(*observation.order.lock().unwrap(), ["read", "write"]);
        assert!(
            p.bind(remote.id()).is_ok(),
            "closed transport releases its source exactly once"
        );
    }
    #[test]
    fn constructor_peer_mismatch_closes_io_before_source_reuse() {
        assert_constructor_tenure(Construction::WrongPeer);
    }
    #[test]
    fn constructor_writer_refusal_closes_io_before_source_reuse() {
        assert_constructor_tenure(Construction::UnfundedWriter);
    }
    #[test]
    fn constructor_success_transfers_original_io_and_source_until_drop() {
        assert_constructor_tenure(Construction::Accepted);
    }
}
