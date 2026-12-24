//! Authenticated fixed-size cells for strict `SoraNet` constant-rate transport.
//!
//! Every tick seals one record with a fresh number. A separate delivery
//! sequence covers only mux transitions, so lost cover needs no repair.
//!
//! Every cell, cover included, reports which records arrived and how many
//! deliveries the local consumers have released. Cells flow at a constant
//! rate, so a missing record shows up a few ticks after its successors arrive,
//! whether or not more payload follows. Repairs use ordinary scheduled slots.
//! A slow consumer withholds credit and the sender emits cover instead, so
//! neither loss nor backpressure changes the schedule. RESET needs no credit,
//! so a lane whose consumer has stalled can still be cancelled. A path that
//! cannot carry the rate fails closed without an alternate stream.

use super::record::{
    DatagramRecordOpener, DuplexRecordLayer, RECORD_HEADER_LEN, RECORD_TAG_LEN, RecordEndpoint,
    RecordError, RecordLayer, RecordReceipts, RecordSealer, RecordStreamContext, RecordStreamKind,
};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use thiserror::Error;

/// Exact QUIC DATAGRAM payload size advertised by `snnet.constant_rate` v1.
pub const CONSTANT_RATE_CELL_BYTES: usize = 1_024;
/// Bytes used by the outer fixed-cell header.
pub const CONSTANT_RATE_CELL_HEADER_BYTES: usize = 4;
/// Maximum authenticated record carried by one fixed cell.
pub const CONSTANT_RATE_CELL_RECORD_BYTES: usize =
    CONSTANT_RATE_CELL_BYTES - CONSTANT_RATE_CELL_HEADER_BYTES;
/// Maximum number of scheduled cells that a strict receiver accepts ahead of elapsed wall time.
///
/// Two ticks tolerate ordinary scheduler and network jitter while preventing an authenticated peer
/// from turning the fixed-rate receiver into a line-rate record-opening loop.
pub const CONSTANT_RATE_RECEIVE_EARLY_GRACE_TICKS: u32 = 2;
/// Fresh-cell silence deadline in ticks. Also bounds how many current and
/// delayed slots can be consumed together, before the early jitter allowance.
/// One second at the core tick rides out a stalled wireless link or a handover.
pub const STRICT_CONSTANT_RATE_RECEIVE_GRACE_TICKS: u32 = 200;

const CELL_TYPE_DATA: u8 = 1;
const CELL_CLASS_CONTROL: u8 = 0;
const CELL_CLASS_INTERACTIVE: u8 = 1;
const CELL_CLASS_BULK: u8 = 2;
// The sole V1 strict mux layout includes the delivery and feedback fields.
const MUX_MAGIC: [u8; 4] = *b"SNF1";
const MUX_HEADER_BYTES: usize = 50;
/// Mux transitions that one direction may send ahead of the peer's consumers.
///
/// At the core tick this covers a 300 ms round trip and one repair of it.
pub const CONSTANT_RATE_DELIVERY_WINDOW: usize = 128;
/// RESET transitions that may exceed the delivery window. An open lane can be
/// reset once and opening one needs credit, so this also caps strict lanes.
pub const CONSTANT_RATE_RESET_ALLOWANCE: usize = 16;
/// A missing record counts as lost once one that is this much newer has arrived.
/// Being overtaken by fewer records costs no repair slot.
const REORDER_TOLERANCE_TICKS: u64 = 6;
/// Longest time that one transition may stay unacknowledged. It covers a path
/// outage just inside the silence deadline and the repair of a full window.
const REPAIR_DEADLINE_TICKS: u64 =
    3 * (STRICT_CONSTANT_RATE_RECEIVE_GRACE_TICKS as u64) + CONSTANT_RATE_DELIVERY_WINDOW as u64;
/// Interval over which a receiver judges whether its path carries the rate.
/// One tolerated outage is a tenth of it, well inside the limit below.
const LOSS_WINDOW_TICKS: u64 = 2_048;
/// Highest record loss tolerated over one window. The schedule ignores
/// congestion, so sustained loss must end the circuit instead.
const MAX_LOSS_PERCENT: u64 = 20;
const MUX_ALLOWED_FLAGS: u8 = MuxFlags::OPEN | MuxFlags::FIN | MuxFlags::RESET;
const CONSTANT_RATE_RECORD_CONTEXT_INDEX: u64 = u64::MAX;

/// Maximum logical payload in one authenticated strict constant-rate cell.
pub const CONSTANT_RATE_MAX_PAYLOAD_BYTES: usize =
    CONSTANT_RATE_CELL_RECORD_BYTES - RECORD_HEADER_LEN - RECORD_TAG_LEN - MUX_HEADER_BYTES;

/// Bounded arrival envelope for a strict constant-rate receiver.
///
/// The receiver cannot know how late a cell is, and that includes the first
/// one. So it accepts at any time what a punctual peer could have sent since
/// the silence deadline began, and two early slots. Every accepted cell uses
/// one tick of that room, and each tick gives one back. This bounds a coalesced
/// burst at the start and after prolonged sparse traffic alike.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConstantRateReceivePacer {
    tick_nanos: u128,
    next_due_nanos: u128,
}

impl ConstantRateReceivePacer {
    /// Construct a receiver pacing guard for a non-zero negotiated tick duration.
    #[must_use]
    pub const fn new(tick_duration: Duration) -> Option<Self> {
        if tick_duration.is_zero() {
            return None;
        }
        Some(Self {
            tick_nanos: tick_duration.as_nanos(),
            next_due_nanos: 0,
        })
    }

    /// Admit one received cell. `elapsed` is the time since the receiver started.
    ///
    /// Returns `false` when the cell exceeds the envelope. A rejected observation
    /// does not advance the schedule. The transport separately enforces the
    /// deadline for a fresh authenticated cell.
    #[must_use]
    pub fn admit(&mut self, elapsed: Duration) -> bool {
        const ROOM_TICKS: u32 =
            STRICT_CONSTANT_RATE_RECEIVE_GRACE_TICKS - 1 + CONSTANT_RATE_RECEIVE_EARLY_GRACE_TICKS;
        let now = elapsed.as_nanos();
        if self.next_due_nanos > now + self.tick_nanos * u128::from(ROOM_TICKS) {
            return false;
        }
        // Expire older unused slots. Keep the fractional tick so crossing
        // a clock boundary cannot immediately refill a depleted allowance.
        self.next_due_nanos = self.next_due_nanos.max(now) + self.tick_nanos;
        true
    }
}

/// Traffic class committed inside every authenticated constant-rate cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum CellClass {
    /// Handshake, liveness, measurement, and other control traffic.
    Control = CELL_CLASS_CONTROL,
    /// Latency-sensitive application traffic.
    Interactive = CELL_CLASS_INTERACTIVE,
    /// Bulk application traffic and idle cover.
    Bulk = CELL_CLASS_BULK,
}

impl CellClass {
    fn from_wire(value: u8) -> Result<Self, ConstantRateError> {
        match value {
            CELL_CLASS_CONTROL => Ok(Self::Control),
            CELL_CLASS_INTERACTIVE => Ok(Self::Interactive),
            CELL_CLASS_BULK => Ok(Self::Bulk),
            _ => Err(ConstantRateError::UnknownClass(value)),
        }
    }

    const fn scheduler_index(self) -> usize {
        match self {
            Self::Control => 0,
            Self::Interactive => 1,
            Self::Bulk => 2,
        }
    }

    const fn scheduler_weight(self) -> i32 {
        match self {
            Self::Control => 8,
            Self::Interactive => 4,
            Self::Bulk => 1,
        }
    }
}

/// Authenticated logical consumer carried by the fixed-rate mux.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum MuxChannel {
    /// An authenticated cover tick with no application payload.
    Cover = 0,
    /// General `SoraNet` application payload.
    Application = 1,
    /// Exit-adapter request or response payload.
    Exit = 2,
    /// Relay measurement payload.
    Measurement = 3,
    /// Sora VPN helper payload.
    Vpn = 4,
}

impl MuxChannel {
    fn from_wire(value: u8) -> Result<Self, ConstantRateError> {
        match value {
            0 => Ok(Self::Cover),
            1 => Ok(Self::Application),
            2 => Ok(Self::Exit),
            3 => Ok(Self::Measurement),
            4 => Ok(Self::Vpn),
            _ => Err(ConstantRateError::UnknownChannel(value)),
        }
    }
}

/// Logical stream transition flags authenticated by the `SoraNet` record layer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct MuxFlags(u8);

impl MuxFlags {
    /// This cell starts a new logical lane.
    pub const OPEN: u8 = 1 << 0;
    /// This cell finishes the sending direction of a logical lane.
    pub const FIN: u8 = 1 << 1;
    /// This cell aborts the sending direction of a logical lane. RESET cannot
    /// carry payload. Combined with OPEN it aborts a direction before any data.
    pub const RESET: u8 = 1 << 2;

    /// Construct a checked set of logical transition flags.
    ///
    /// # Errors
    /// Returns [`ConstantRateError::InvalidFlags`] for any reserved bit.
    pub const fn new(bits: u8) -> Result<Self, ConstantRateError> {
        if bits & !MUX_ALLOWED_FLAGS != 0 {
            return Err(ConstantRateError::InvalidFlags(bits));
        }
        Ok(Self(bits))
    }

    /// Return the exact wire bits.
    #[must_use]
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// Whether this transition opens a lane.
    #[must_use]
    pub const fn is_open(self) -> bool {
        self.0 & Self::OPEN != 0
    }

    /// Whether this transition cleanly finishes a lane direction.
    #[must_use]
    pub const fn is_fin(self) -> bool {
        self.0 & Self::FIN != 0
    }

    /// Whether this transition aborts a lane.
    #[must_use]
    pub const fn is_reset(self) -> bool {
        self.0 & Self::RESET != 0
    }
}

/// One authenticated logical transition before record sealing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MuxFrame {
    /// Logical consumer of this payload.
    pub channel: MuxChannel,
    /// Scheduler class authenticated with the payload.
    pub class: CellClass,
    /// Non-zero logical lane identifier. Cover uses the reserved zero lane.
    pub lane_id: u64,
    /// Logical lane transition flags.
    pub flags: MuxFlags,
    /// Bounded application bytes carried by this tick.
    pub payload: Vec<u8>,
}

impl MuxFrame {
    /// Construct a checked application frame.
    ///
    /// # Errors
    /// Rejects the cover channel, lane zero, oversized/empty progress, and
    /// RESET transitions that attempt to carry application bytes.
    pub fn new(
        channel: MuxChannel,
        class: CellClass,
        lane_id: u64,
        flags: MuxFlags,
        payload: Vec<u8>,
    ) -> Result<Self, ConstantRateError> {
        let frame = Self {
            channel,
            class,
            lane_id,
            flags,
            payload,
        };
        frame.validate()?;
        Ok(frame)
    }

    /// Construct the authenticated cover transition used for an idle tick.
    #[must_use]
    pub fn cover() -> Self {
        Self {
            channel: MuxChannel::Cover,
            class: CellClass::Bulk,
            lane_id: 0,
            flags: MuxFlags::default(),
            payload: Vec::new(),
        }
    }

    fn validate(&self) -> Result<(), ConstantRateError> {
        if self.payload.len() > CONSTANT_RATE_MAX_PAYLOAD_BYTES {
            return Err(ConstantRateError::PayloadTooLarge {
                actual: self.payload.len(),
                maximum: CONSTANT_RATE_MAX_PAYLOAD_BYTES,
            });
        }
        if self.channel == MuxChannel::Cover {
            if self.class != CellClass::Bulk
                || self.lane_id != 0
                || self.flags.bits() != 0
                || !self.payload.is_empty()
            {
                return Err(ConstantRateError::InvalidCover);
            }
            return Ok(());
        }
        if self.lane_id == 0 {
            return Err(ConstantRateError::ReservedLane);
        }
        if self.flags.is_reset() && !self.payload.is_empty() {
            return Err(ConstantRateError::ResetWithPayload);
        }
        if self.flags.is_reset() && self.flags.is_fin() {
            return Err(ConstantRateError::ContradictoryFlags(self.flags.bits()));
        }
        if self.payload.is_empty() && self.flags.bits() == 0 {
            return Err(ConstantRateError::EmptyProgress);
        }
        Ok(())
    }

    fn encode(&self, delivery: u64, feedback: Feedback) -> Result<Vec<u8>, ConstantRateError> {
        self.validate()?;
        let payload_len =
            u16::try_from(self.payload.len()).map_err(|_| ConstantRateError::PayloadTooLarge {
                actual: self.payload.len(),
                maximum: CONSTANT_RATE_MAX_PAYLOAD_BYTES,
            })?;
        let mut encoded = Vec::with_capacity(MUX_HEADER_BYTES + self.payload.len());
        encoded.extend_from_slice(&MUX_MAGIC);
        encoded.push(self.channel as u8);
        encoded.push(self.class as u8);
        encoded.push(self.flags.bits());
        encoded.push(0);
        encoded.extend_from_slice(&self.lane_id.to_be_bytes());
        encoded.extend_from_slice(&payload_len.to_be_bytes());
        encoded.extend_from_slice(&delivery.to_be_bytes());
        encoded.extend_from_slice(&feedback.receipts.frontier.to_be_bytes());
        encoded.extend_from_slice(&feedback.receipts.seen.to_be_bytes());
        encoded.extend_from_slice(&feedback.released.to_be_bytes());
        encoded.extend_from_slice(&self.payload);
        Ok(encoded)
    }

    fn decode(encoded: &[u8]) -> Result<(Self, u64, Feedback), ConstantRateError> {
        if encoded.len() < MUX_HEADER_BYTES {
            return Err(ConstantRateError::TruncatedMux {
                actual: encoded.len(),
                minimum: MUX_HEADER_BYTES,
            });
        }
        if encoded[..4] != MUX_MAGIC {
            return Err(ConstantRateError::InvalidMuxMagic);
        }
        if encoded[7] != 0 {
            return Err(ConstantRateError::NonCanonicalMuxReserved);
        }
        let channel = MuxChannel::from_wire(encoded[4])?;
        let class = CellClass::from_wire(encoded[5])?;
        let flags = MuxFlags::new(encoded[6])?;
        let lane_id = u64::from_be_bytes(
            encoded[8..16]
                .try_into()
                .expect("checked constant-rate mux header width"),
        );
        let payload_len = usize::from(u16::from_be_bytes([encoded[16], encoded[17]]));
        let expected = MUX_HEADER_BYTES
            .checked_add(payload_len)
            .ok_or(ConstantRateError::LengthOverflow)?;
        if encoded.len() != expected {
            return Err(ConstantRateError::MuxLengthMismatch {
                declared: payload_len,
                actual: encoded.len().saturating_sub(MUX_HEADER_BYTES),
            });
        }
        let word = |at: usize| {
            u64::from_be_bytes(encoded[at..at + 8].try_into().expect("checked mux header"))
        };
        let delivery = word(18);
        let feedback = Feedback {
            receipts: RecordReceipts {
                frontier: word(26),
                seen: word(34),
            },
            released: word(42),
        };
        if (delivery == 0) != (channel == MuxChannel::Cover) {
            return Err(ConstantRateError::InvalidDelivery);
        }
        let frame = Self::new(
            channel,
            class,
            lane_id,
            flags,
            encoded[MUX_HEADER_BYTES..].to_vec(),
        )?;
        Ok((frame, delivery, feedback))
    }
}

/// Receiver state repeated in every cell, so losing one report is harmless.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Feedback {
    receipts: RecordReceipts,
    /// Deliveries whose memory the receiver's consumers have released.
    released: u64,
}

/// Per-class queue depths in a strict fixed-rate scheduler.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct QueueDepths {
    /// Queued control frames.
    pub control: usize,
    /// Queued latency-sensitive frames.
    pub interactive: usize,
    /// Queued bulk frames.
    pub bulk: usize,
}

impl QueueDepths {
    /// Total number of queued authenticated frames.
    #[must_use]
    pub const fn total(self) -> usize {
        self.control + self.interactive + self.bulk
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct LaneKey {
    channel: MuxChannel,
    lane_id: u64,
}

/// Directional logical-lane validator for the authenticated DATAGRAM mux.
///
/// A separate instance is used for each sending direction. It prevents data
/// before OPEN, duplicate OPEN, class changes that could reorder one lane in
/// the weighted scheduler, and use after FIN/RESET.
#[derive(Debug)]
pub struct MuxLifecycle {
    lanes: HashMap<LaneKey, CellClass>,
    maximum_lanes: usize,
}

impl MuxLifecycle {
    /// Construct a bounded directional lane registry.
    #[must_use]
    pub fn new(maximum_lanes: usize) -> Self {
        Self {
            lanes: HashMap::new(),
            maximum_lanes,
        }
    }

    /// Validate and commit one mux transition.
    ///
    /// Cover does not consume a lane. OPEN reserves a non-zero lane, FIN and
    /// RESET release it, and all intervening frames must retain the OPEN class.
    ///
    /// # Errors
    /// Returns a canonical-frame or lane-lifecycle failure without mutating
    /// state when the transition is rejected.
    pub fn accept(&mut self, frame: &MuxFrame) -> Result<(), ConstantRateError> {
        frame.validate()?;
        if frame.channel == MuxChannel::Cover {
            return Ok(());
        }

        let key = LaneKey {
            channel: frame.channel,
            lane_id: frame.lane_id,
        };
        if frame.flags.is_open() {
            if self.lanes.contains_key(&key) {
                return Err(ConstantRateError::DuplicateOpen {
                    channel: frame.channel,
                    lane_id: frame.lane_id,
                });
            }
            if self.lanes.len() >= self.maximum_lanes {
                return Err(ConstantRateError::LaneCapacity {
                    maximum: self.maximum_lanes,
                });
            }
            if !frame.flags.is_fin() && !frame.flags.is_reset() {
                self.lanes
                    .try_reserve(1)
                    .map_err(|_| ConstantRateError::LaneAllocation)?;
                self.lanes.insert(key, frame.class);
            }
            return Ok(());
        }

        let Some(open_class) = self.lanes.get(&key).copied() else {
            return Err(ConstantRateError::LaneNotOpen {
                channel: frame.channel,
                lane_id: frame.lane_id,
            });
        };
        if frame.class != open_class {
            return Err(ConstantRateError::LaneClassChanged {
                channel: frame.channel,
                lane_id: frame.lane_id,
                opened: open_class,
                actual: frame.class,
            });
        }
        if frame.flags.is_fin() || frame.flags.is_reset() {
            self.lanes.remove(&key);
        }
        Ok(())
    }

    /// Number of currently open lanes in this direction.
    #[must_use]
    pub fn open_lanes(&self) -> usize {
        self.lanes.len()
    }
}

/// Bounded, deterministic scheduler used by strict constant-rate send loops.
///
/// Queues never evict payload of a live lane, since a dropped frame would
/// break the logical reliability contract. Producers must hold back instead.
/// Calling [`Self::next_frame`] once per negotiated tick emits exactly one
/// authenticated payload frame or canonical cover.
///
/// RESET abandons its lane. It replaces whatever the lane still has queued and
/// leaves before all other traffic, since it frees resources at both ends.
#[derive(Debug)]
pub struct FixedRateScheduler {
    queues: [VecDeque<MuxFrame>; 3],
    /// At most one for each lane.
    resets: VecDeque<MuxFrame>,
    queue_capacity_per_class: usize,
    lifecycle: MuxLifecycle,
    reserved_lanes: HashSet<LaneKey>,
    maximum_lanes: usize,
    deficit: [i32; 3],
}

impl FixedRateScheduler {
    /// Construct a scheduler with explicit first-release resource bounds.
    #[must_use]
    pub fn new(queue_capacity_per_class: usize, maximum_lanes: usize) -> Self {
        Self {
            queues: [VecDeque::new(), VecDeque::new(), VecDeque::new()],
            resets: VecDeque::new(),
            queue_capacity_per_class,
            lifecycle: MuxLifecycle::new(maximum_lanes),
            reserved_lanes: HashSet::new(),
            maximum_lanes,
            deficit: [0; 3],
        }
    }

    /// Enqueue one logical transition for a future fixed-rate tick.
    ///
    /// # Errors
    /// Rejects caller-supplied cover, a full class queue, or an invalid lane
    /// transition. No existing payload is evicted on failure. RESET is accepted
    /// even when its class queue is full.
    pub fn enqueue(&mut self, mut frame: MuxFrame) -> Result<(), ConstantRateError> {
        if frame.channel == MuxChannel::Cover {
            return Err(ConstantRateError::CoverEnqueue);
        }
        let index = frame.class.scheduler_index();
        let queue = if frame.flags.is_reset() {
            &mut self.resets
        } else if self.queues[index].len() < self.queue_capacity_per_class {
            &mut self.queues[index]
        } else {
            return Err(ConstantRateError::QueueFull {
                class: frame.class,
                maximum: self.queue_capacity_per_class,
            });
        };
        queue
            .try_reserve(1)
            .map_err(|_| ConstantRateError::QueueAllocation)?;
        let key = LaneKey {
            channel: frame.channel,
            lane_id: frame.lane_id,
        };
        if frame.flags.is_open() {
            if self.reserved_lanes.contains(&key) {
                return Err(ConstantRateError::DuplicateOpen {
                    channel: frame.channel,
                    lane_id: frame.lane_id,
                });
            }
            if self.reserved_lanes.len() >= self.maximum_lanes {
                return Err(ConstantRateError::LaneCapacity {
                    maximum: self.maximum_lanes,
                });
            }
            self.reserved_lanes
                .try_reserve(1)
                .map_err(|_| ConstantRateError::LaneAllocation)?;
        }
        self.lifecycle.accept(&frame)?;
        if frame.flags.is_open() {
            let inserted = self.reserved_lanes.insert(key);
            debug_assert!(inserted, "checked scheduler lane reservation uniqueness");
        }
        if frame.flags.is_reset() {
            let mut unsent_open = false;
            self.queues[index].retain(|queued| {
                let abandoned = queued.channel == frame.channel && queued.lane_id == frame.lane_id;
                unsent_open |= abandoned && queued.flags.is_open();
                !abandoned
            });
            if unsent_open {
                // The peer has never seen this lane.
                frame.flags = MuxFlags::new(MuxFlags::OPEN | MuxFlags::RESET)?;
            }
            self.resets.push_back(frame);
        } else {
            self.queues[index].push_back(frame);
        }
        Ok(())
    }

    /// Select the next transition that `credit` allows: resets first, then
    /// smooth 8:4:1 weighted round-robin.
    ///
    /// Canonical cover is returned only when no allowed transition is queued.
    #[must_use]
    pub fn next_frame(&mut self, credit: SendCredit) -> MuxFrame {
        if let Some(frame) = self.resets.pop_front() {
            self.release_lane(&frame);
            return frame;
        }
        if credit == SendCredit::ResetOnly {
            return MuxFrame::cover();
        }
        let classes = [CellClass::Control, CellClass::Interactive, CellClass::Bulk];
        let mut active_weight = 0_i32;
        let mut selected = None;
        for class in classes {
            let index = class.scheduler_index();
            if self.queues[index].is_empty() {
                self.deficit[index] = 0;
                continue;
            }
            let weight = class.scheduler_weight();
            active_weight += weight;
            self.deficit[index] += weight;
            if selected.is_none_or(|winner| self.deficit[index] > self.deficit[winner]) {
                selected = Some(index);
            }
        }
        let Some(index) = selected else {
            return MuxFrame::cover();
        };
        self.deficit[index] -= active_weight;
        let frame = self.queues[index]
            .pop_front()
            .expect("selected constant-rate queue is non-empty");
        if frame.flags.is_fin() {
            self.release_lane(&frame);
        }
        if self.queues[index].is_empty() {
            self.deficit[index] = 0;
        }
        frame
    }

    fn release_lane(&mut self, terminal: &MuxFrame) {
        let removed = self.reserved_lanes.remove(&LaneKey {
            channel: terminal.channel,
            lane_id: terminal.lane_id,
        });
        debug_assert!(
            removed,
            "terminal frame must release a reserved scheduler lane"
        );
    }

    /// Snapshot current queue depths. Waiting resets are not included.
    #[must_use]
    pub fn queue_depths(&self) -> QueueDepths {
        QueueDepths {
            control: self.queues[CellClass::Control.scheduler_index()].len(),
            interactive: self.queues[CellClass::Interactive.scheduler_index()].len(),
            bulk: self.queues[CellClass::Bulk.scheduler_index()].len(),
        }
    }
}

/// Fragment one logical byte sequence into canonical mux transitions.
///
/// OPEN is attached to the first fragment and FIN to the last. An empty
/// sequence is representable only when at least one lifecycle flag is present.
///
/// # Errors
/// Returns canonical-frame validation failures.
pub fn fragment_payload(
    channel: MuxChannel,
    class: CellClass,
    lane_id: u64,
    payload: &[u8],
    open: bool,
    fin: bool,
) -> Result<Vec<MuxFrame>, ConstantRateError> {
    if payload.is_empty() {
        if !open && !fin {
            return Ok(Vec::new());
        }
        let mut bits = 0;
        if open {
            bits |= MuxFlags::OPEN;
        }
        if fin {
            bits |= MuxFlags::FIN;
        }
        return Ok(vec![MuxFrame::new(
            channel,
            class,
            lane_id,
            MuxFlags::new(bits)?,
            Vec::new(),
        )?]);
    }

    let chunk_count = payload.len().div_ceil(CONSTANT_RATE_MAX_PAYLOAD_BYTES);
    payload
        .chunks(CONSTANT_RATE_MAX_PAYLOAD_BYTES)
        .enumerate()
        .map(|(index, chunk)| {
            let mut bits = 0;
            if open && index == 0 {
                bits |= MuxFlags::OPEN;
            }
            if fin && index + 1 == chunk_count {
                bits |= MuxFlags::FIN;
            }
            MuxFrame::new(
                channel,
                class,
                lane_id,
                MuxFlags::new(bits)?,
                chunk.to_vec(),
            )
        })
        .collect()
}

/// Exact fixed-size cell transmitted as one QUIC DATAGRAM.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WireCell {
    class: CellClass,
    record: Vec<u8>,
}

impl WireCell {
    fn new(class: CellClass, record: Vec<u8>) -> Result<Self, ConstantRateError> {
        if record.is_empty() || record.len() > CONSTANT_RATE_CELL_RECORD_BYTES {
            return Err(ConstantRateError::RecordLength {
                actual: record.len(),
                maximum: CONSTANT_RATE_CELL_RECORD_BYTES,
            });
        }
        Ok(Self { class, record })
    }

    /// Return the authenticated scheduler class.
    #[must_use]
    pub const fn class(&self) -> CellClass {
        self.class
    }

    /// Serialize into the exact v1 DATAGRAM size with canonical zero padding.
    #[must_use]
    pub fn encode(&self) -> [u8; CONSTANT_RATE_CELL_BYTES] {
        let mut encoded = [0_u8; CONSTANT_RATE_CELL_BYTES];
        encoded[0] = CELL_TYPE_DATA;
        encoded[1] = self.class as u8;
        let record_len =
            u16::try_from(self.record.len()).expect("the fixed cell record bound fits in a u16");
        encoded[2..4].copy_from_slice(&record_len.to_be_bytes());
        encoded[4..4 + self.record.len()].copy_from_slice(&self.record);
        encoded
    }

    /// Parse one canonical fixed-size cell.
    ///
    /// # Errors
    /// Rejects alternate sizes/types/classes, empty or oversized records, and
    /// any non-zero padding byte.
    pub fn decode(encoded: &[u8]) -> Result<Self, ConstantRateError> {
        if encoded.len() != CONSTANT_RATE_CELL_BYTES {
            return Err(ConstantRateError::CellLength {
                actual: encoded.len(),
                expected: CONSTANT_RATE_CELL_BYTES,
            });
        }
        if encoded[0] != CELL_TYPE_DATA {
            return Err(ConstantRateError::UnknownCellType(encoded[0]));
        }
        let class = CellClass::from_wire(encoded[1])?;
        let record_len = usize::from(u16::from_be_bytes([encoded[2], encoded[3]]));
        if record_len == 0 || record_len > CONSTANT_RATE_CELL_RECORD_BYTES {
            return Err(ConstantRateError::RecordLength {
                actual: record_len,
                maximum: CONSTANT_RATE_CELL_RECORD_BYTES,
            });
        }
        let end = CONSTANT_RATE_CELL_HEADER_BYTES + record_len;
        if encoded[end..].iter().any(|byte| *byte != 0) {
            return Err(ConstantRateError::NonCanonicalCellPadding);
        }
        Self::new(class, encoded[4..end].to_vec())
    }
}

/// Traffic selected for a scheduled DATAGRAM.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TickKind {
    /// First transmission of a logical transition.
    Data,
    /// A retained transition retransmitted with a fresh record number.
    Repair,
    /// No logical transition, including when the delivery window is full.
    Cover,
}

/// Transitions that the peer's window currently allows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendCredit {
    /// Any transition.
    Any,
    /// The window is full, so only RESET may be sent.
    ResetOnly,
}

/// One transition that the peer has not acknowledged.
struct Pending {
    delivery: u64,
    frame: MuxFrame,
    first_record: u64,
    /// The most recent transmission. An older one may still arrive, in which
    /// case the receiver discards whichever copy comes second.
    record: u64,
}

/// How far a transition may run ahead of the peer's consumers.
const fn delivery_limit(reset: bool) -> u64 {
    let allowance = if reset {
        CONSTANT_RATE_RESET_ALLOWANCE
    } else {
        0
    };
    (CONSTANT_RATE_DELIVERY_WINDOW + allowance) as u64
}

/// State that joins the two halves of one codec. No lock is held across
/// application callbacks or I/O.
struct Exchange {
    /// Records sealed locally. The next record takes this number.
    sealed: u64,
    /// Transitions sealed locally.
    sent: u64,
    /// Peer receipts are known for every record below this frontier.
    reported: u64,
    /// Local transitions that the peer's consumers have released.
    released: u64,
    pending: VecDeque<Pending>,
    /// Receipts to report for the peer's records.
    receipts: RecordReceipts,
}

impl Exchange {
    fn accept(&mut self, feedback: Feedback) -> Result<(), ConstantRateError> {
        if feedback.receipts.frontier > self.sealed || feedback.released > self.sent {
            return Err(ConstantRateError::InvalidAcknowledgement);
        }
        // A delayed cell carries older feedback, which remains true. Delivery
        // is in order, so releasing `n` transitions proves the first `n`
        // arrived, including any whose receipts were lost in an outage.
        self.reported = self.reported.max(feedback.receipts.frontier);
        self.released = self.released.max(feedback.released);
        self.pending.retain(|item| {
            item.delivery > self.released && !feedback.receipts.contains(item.record)
        });
        Ok(())
    }

    /// Oldest transition whose latest transmission the peer has passed over.
    fn lost(&self) -> Option<usize> {
        self.pending
            .iter()
            .position(|item| self.reported > item.record + REORDER_TOLERANCE_TICKS)
    }
}

/// Sending half of the strict authenticated cell codec.
pub struct ConstantRateSealer {
    records: RecordSealer,
    exchange: Arc<parking_lot::Mutex<Exchange>>,
    /// Peer transitions that local consumers have released.
    consumed: Arc<AtomicU64>,
}

impl ConstantRateSealer {
    /// Seal exactly one scheduled cell. The producer is polled only when no
    /// repair is due, and returns a transition that the credit allows or cover.
    ///
    /// # Errors
    /// Rejects malformed transitions, one beyond the credit, exhausted
    /// sequences or memory, and a transition that stayed unacknowledged beyond
    /// the repair deadline.
    pub fn seal_tick(
        &mut self,
        next: impl FnOnce(SendCredit) -> MuxFrame,
    ) -> Result<(WireCell, TickKind), ConstantRateError> {
        let (record, receipts, lost, sent, outstanding) = {
            let exchange = self.exchange.lock();
            let record = exchange.sealed;
            if exchange
                .pending
                .front()
                .is_some_and(|item| record - item.first_record > REPAIR_DEADLINE_TICKS)
            {
                return Err(ConstantRateError::RepairExhausted);
            }
            let lost = exchange.lost().map(|index| {
                let item = &exchange.pending[index];
                (item.delivery, item.frame.clone())
            });
            let outstanding = exchange.sent - exchange.released;
            (record, exchange.receipts, lost, exchange.sent, outstanding)
        };
        let sealed = record
            .checked_add(1)
            .ok_or(RecordError::SequenceExhausted)?;
        let (frame, delivery, kind) = if let Some((delivery, frame)) = lost {
            (frame, delivery, TickKind::Repair)
        } else {
            let frame = next(if outstanding < delivery_limit(false) {
                SendCredit::Any
            } else {
                SendCredit::ResetOnly
            });
            if frame.channel == MuxChannel::Cover {
                (frame, 0, TickKind::Cover)
            } else if outstanding < delivery_limit(frame.flags.is_reset()) {
                let delivery = sent.checked_add(1).ok_or(RecordError::SequenceExhausted)?;
                (frame, delivery, TickKind::Data)
            } else {
                return Err(ConstantRateError::InvalidDelivery);
            }
        };
        let feedback = Feedback {
            receipts,
            released: self.consumed.load(Ordering::Acquire),
        };
        let cell = WireCell::new(
            frame.class,
            self.records.seal(&frame.encode(delivery, feedback)?)?,
        )?;
        let mut exchange = self.exchange.lock();
        exchange.sealed = sealed;
        match kind {
            TickKind::Data => {
                exchange
                    .pending
                    .try_reserve(1)
                    .map_err(|_| ConstantRateError::QueueAllocation)?;
                exchange.pending.push_back(Pending {
                    delivery,
                    frame,
                    first_record: record,
                    record,
                });
                exchange.sent = delivery;
            }
            // The receipt may have arrived while this repair was being sealed.
            TickKind::Repair => {
                if let Some(item) = exchange
                    .pending
                    .iter_mut()
                    .find(|item| item.delivery == delivery)
                {
                    item.record = record;
                }
            }
            TickKind::Cover => {}
        }
        Ok((cell, kind))
    }
}

/// Memory claim of one delivered transition. The peer may send another one
/// only after this is dropped.
#[derive(Debug)]
struct Credit(Arc<AtomicU64>);

impl Drop for Credit {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::Release);
    }
}

/// One transition released in order. Dropping it returns window credit to the
/// peer, so a consumer keeps it until the payload has left its own buffers.
#[derive(Debug)]
pub struct Delivery {
    /// The authenticated transition.
    pub frame: MuxFrame,
    _credit: Credit,
}

/// Receiving half of the strict authenticated cell codec.
pub struct ConstantRateOpener {
    records: DatagramRecordOpener,
    exchange: Arc<parking_lot::Mutex<Exchange>>,
    consumed: Arc<AtomicU64>,
    /// Every transition up to this number was released in order.
    received: u64,
    buffered: HashMap<u64, MuxFrame>,
    gap_ticks: u64,
    loss: LossWindow,
}

/// Counts fresh records between two points of the peer's record sequence.
#[derive(Default)]
struct LossWindow {
    start: u64,
    fresh: u64,
}

impl LossWindow {
    fn observe(&mut self, frontier: u64) -> Result<(), ConstantRateError> {
        self.fresh += 1;
        let expected = frontier - self.start;
        if expected < LOSS_WINDOW_TICKS {
            return Ok(());
        }
        let lost = expected.saturating_sub(self.fresh);
        *self = Self {
            start: frontier,
            fresh: 0,
        };
        if lost * 100 > expected * MAX_LOSS_PERCENT {
            return Err(ConstantRateError::PathOverloaded);
        }
        Ok(())
    }
}

impl ConstantRateOpener {
    /// Authenticate one cell and release the newly contiguous transitions in order.
    /// Cover and repeated deliveries release no data. A wire replay is explicitly
    /// reported so it cannot refresh a transport's liveness deadline.
    ///
    /// # Errors
    /// Rejects stale slots, authentication failures, invalid feedback,
    /// conflicting transitions, traffic beyond the granted credit, sustained
    /// loss and exhausted repair budgets.
    pub fn open(&mut self, encoded: &[u8]) -> Result<Vec<Delivery>, ConstantRateError> {
        let cell = WireCell::decode(encoded)?;
        let plaintext = self
            .records
            .open(&cell.record)?
            .ok_or(ConstantRateError::Replay)?;
        let (frame, delivery, feedback) = MuxFrame::decode(&plaintext)?;
        if frame.class != cell.class {
            return Err(ConstantRateError::ClassMismatch {
                outer: cell.class,
                authenticated: frame.class,
            });
        }
        let receipts = self.records.receipts();
        self.loss.observe(receipts.frontier)?;
        {
            let mut exchange = self.exchange.lock();
            exchange.accept(feedback)?;
            exchange.receipts = receipts;
        }
        let ready = self.release(delivery, frame)?;
        if self.buffered.is_empty() || !ready.is_empty() {
            self.gap_ticks = 0;
        } else {
            self.gap_ticks += 1;
            if self.gap_ticks > REPAIR_DEADLINE_TICKS {
                return Err(ConstantRateError::RepairExhausted);
            }
        }
        Ok(ready)
    }

    fn release(
        &mut self,
        delivery: u64,
        frame: MuxFrame,
    ) -> Result<Vec<Delivery>, ConstantRateError> {
        if delivery <= self.received {
            return Ok(Vec::new());
        }
        // The peer can know at most the credit released so far.
        let ahead = delivery - self.consumed.load(Ordering::Acquire);
        if ahead > delivery_limit(frame.flags.is_reset()) {
            return Err(ConstantRateError::InvalidDelivery);
        }
        if delivery != self.received + 1 {
            if let Some(previous) = self.buffered.get(&delivery) {
                if *previous != frame {
                    return Err(ConstantRateError::InvalidDelivery);
                }
                return Ok(Vec::new());
            }
            self.buffered
                .try_reserve(1)
                .map_err(|_| ConstantRateError::QueueAllocation)?;
            self.buffered.insert(delivery, frame);
            return Ok(Vec::new());
        }
        let mut ready = Vec::new();
        ready
            .try_reserve(1 + self.buffered.len())
            .map_err(|_| ConstantRateError::QueueAllocation)?;
        let mut next = Some(frame);
        while let Some(frame) = next {
            self.received += 1;
            ready.push(Delivery {
                frame,
                _credit: Credit(Arc::clone(&self.consumed)),
            });
            next = self.buffered.remove(&(self.received + 1));
        }
        Ok(ready)
    }
}

/// Derive the one reserved record context used by strict constant-rate cells.
///
/// The context index is outside QUIC's stream-index space. Each direction has
/// an independent slot sequence and logical delivery window.
///
/// # Errors
/// Forwards record-layer key derivation and context-uniqueness failures.
pub fn codec(
    records: &RecordLayer,
) -> Result<(ConstantRateSealer, ConstantRateOpener), ConstantRateError> {
    let DuplexRecordLayer { sealer, opener } = records.stream(RecordStreamContext::new(
        RecordEndpoint::Client,
        RecordStreamKind::Bidirectional,
        CONSTANT_RATE_RECORD_CONTEXT_INDEX,
    ))?;
    let records = DatagramRecordOpener::new(
        opener,
        u64::from(
            STRICT_CONSTANT_RATE_RECEIVE_GRACE_TICKS + CONSTANT_RATE_RECEIVE_EARLY_GRACE_TICKS,
        ),
    );
    let exchange = Arc::new(parking_lot::Mutex::new(Exchange {
        sealed: 0,
        sent: 0,
        reported: 0,
        released: 0,
        pending: VecDeque::new(),
        receipts: records.receipts(),
    }));
    let consumed = Arc::new(AtomicU64::new(0));
    Ok((
        ConstantRateSealer {
            records: sealer,
            exchange: Arc::clone(&exchange),
            consumed: Arc::clone(&consumed),
        },
        ConstantRateOpener {
            records,
            exchange,
            consumed,
            received: 0,
            buffered: HashMap::new(),
            gap_ticks: 0,
            loss: LossWindow::default(),
        },
    ))
}

/// Strict constant-rate framing failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum ConstantRateError {
    /// Duplicate or stale DATAGRAM record slot.
    #[error("constant-rate record slot was already spent")]
    Replay,
    /// The delivery identifier conflicts with the mux or receive window.
    #[error("invalid constant-rate delivery identifier")]
    InvalidDelivery,
    /// Feedback covered records or transitions that were never sealed.
    #[error("constant-rate feedback exceeds sent data")]
    InvalidAcknowledgement,
    /// The path lost more cells than the fixed schedule may ignore.
    #[error("constant-rate path loses too many cells")]
    PathOverloaded,
    /// A missing transition could not be recovered within the fixed schedule.
    #[error("constant-rate repair budget exhausted")]
    RepairExhausted,
    /// Fixed cell did not have the negotiated size.
    #[error("constant-rate cell has {actual} bytes; expected {expected}")]
    CellLength {
        /// Received byte length.
        actual: usize,
        /// Exact negotiated byte length.
        expected: usize,
    },
    /// Fixed cell used an undefined type.
    #[error("constant-rate cell uses unknown type {0:#04x}")]
    UnknownCellType(u8),
    /// Fixed cell or authenticated mux used an undefined scheduler class.
    #[error("constant-rate cell uses unknown class {0:#04x}")]
    UnknownClass(u8),
    /// Fixed cell carried an invalid authenticated record length.
    #[error("constant-rate record has {actual} bytes; maximum is {maximum}")]
    RecordLength {
        /// Received or declared record length.
        actual: usize,
        /// Maximum record length that fits one cell.
        maximum: usize,
    },
    /// Fixed cell padding was not canonical zero fill.
    #[error("constant-rate cell has non-zero canonical padding")]
    NonCanonicalCellPadding,
    /// Authenticated mux header was truncated.
    #[error("constant-rate mux has {actual} bytes; minimum is {minimum}")]
    TruncatedMux {
        /// Received mux length.
        actual: usize,
        /// Minimum complete mux-header length.
        minimum: usize,
    },
    /// Authenticated mux magic/version was invalid.
    #[error("constant-rate mux magic or version is invalid")]
    InvalidMuxMagic,
    /// Authenticated mux used a reserved channel identifier.
    #[error("constant-rate mux uses unknown channel {0:#04x}")]
    UnknownChannel(u8),
    /// Authenticated mux used reserved flag bits.
    #[error("constant-rate mux uses invalid flags {0:#04x}")]
    InvalidFlags(u8),
    /// Authenticated mux reserved byte was not canonical zero.
    #[error("constant-rate mux reserved byte is non-zero")]
    NonCanonicalMuxReserved,
    /// Authenticated mux length arithmetic overflowed.
    #[error("constant-rate mux length overflow")]
    LengthOverflow,
    /// Authenticated mux payload length did not match the record.
    #[error("constant-rate mux declared {declared} payload bytes but carried {actual}")]
    MuxLengthMismatch {
        /// Payload length committed by the mux header.
        declared: usize,
        /// Payload bytes actually present.
        actual: usize,
    },
    /// Authenticated mux payload exceeded one cell.
    #[error("constant-rate payload has {actual} bytes; maximum is {maximum}")]
    PayloadTooLarge {
        /// Supplied payload length.
        actual: usize,
        /// Maximum payload length in one authenticated cell.
        maximum: usize,
    },
    /// The zero lane is reserved for cover.
    #[error("constant-rate logical lane zero is reserved for cover")]
    ReservedLane,
    /// Cover did not use its one canonical representation.
    #[error("constant-rate cover transition is not canonical")]
    InvalidCover,
    /// RESET attempted to carry payload bytes.
    #[error("constant-rate RESET transition must not carry payload")]
    ResetWithPayload,
    /// Mutually exclusive lifecycle transitions were combined.
    #[error("constant-rate mux uses contradictory lifecycle flags {0:#04x}")]
    ContradictoryFlags(u8),
    /// A non-cover cell made no payload or lifecycle progress.
    #[error("constant-rate application transition is empty")]
    EmptyProgress,
    /// A caller attempted to enqueue cover instead of letting the scheduler generate it.
    #[error("constant-rate cover cells may only be generated by the fixed-rate scheduler")]
    CoverEnqueue,
    /// A bounded scheduler queue cannot accept another frame.
    #[error("constant-rate {class:?} queue reached its {maximum}-frame capacity")]
    QueueFull {
        /// Scheduler class whose queue is full.
        class: CellClass,
        /// Configured per-class frame capacity.
        maximum: usize,
    },
    /// A scheduler queue could not reserve memory.
    #[error("constant-rate scheduler queue allocation failed")]
    QueueAllocation,
    /// A logical lane was opened more than once in one direction.
    #[error("constant-rate {channel:?} lane {lane_id} received duplicate OPEN")]
    DuplicateOpen {
        /// Logical consumer owning the lane.
        channel: MuxChannel,
        /// Duplicate non-zero lane identifier.
        lane_id: u64,
    },
    /// A logical transition referred to a lane that is not open.
    #[error("constant-rate {channel:?} lane {lane_id} is not open")]
    LaneNotOpen {
        /// Logical consumer named by the transition.
        channel: MuxChannel,
        /// Non-zero lane identifier that has no open state.
        lane_id: u64,
    },
    /// A lane changed scheduler class after OPEN, which could reorder its bytes.
    #[error("constant-rate {channel:?} lane {lane_id} changed class from {opened:?} to {actual:?}")]
    LaneClassChanged {
        /// Logical consumer owning the lane.
        channel: MuxChannel,
        /// Non-zero lane identifier.
        lane_id: u64,
        /// Scheduler class authenticated by OPEN.
        opened: CellClass,
        /// Scheduler class supplied by the rejected transition.
        actual: CellClass,
    },
    /// Too many logical lanes are open in one direction.
    #[error("constant-rate logical lane capacity {maximum} is exhausted")]
    LaneCapacity {
        /// Configured maximum number of simultaneous lanes.
        maximum: usize,
    },
    /// The lane registry could not reserve memory.
    #[error("constant-rate logical lane registry allocation failed")]
    LaneAllocation,
    /// Outer scheduling class disagreed with the authenticated mux class.
    #[error(
        "constant-rate outer class {outer:?} does not match authenticated class {authenticated:?}"
    )]
    ClassMismatch {
        /// Unauthenticated routing class in the fixed outer header.
        outer: CellClass,
        /// Authenticated routing class in the opened mux frame.
        authenticated: CellClass,
    },
    /// Post-handshake authentication or continuity failed.
    #[error(transparent)]
    Record(#[from] RecordError),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SessionKey;

    fn codecs() -> (
        ConstantRateSealer,
        ConstantRateOpener,
        ConstantRateSealer,
        ConstantRateOpener,
    ) {
        let key = (0_u8..32).collect::<Vec<_>>();
        let client = RecordLayer::new(SessionKey::new(key.clone()), RecordEndpoint::Client)
            .expect("client records");
        let relay =
            RecordLayer::new(SessionKey::new(key), RecordEndpoint::Relay).expect("relay records");
        let (client_sealer, client_opener) = codec(&client).expect("client codec");
        let (relay_sealer, relay_opener) = codec(&relay).expect("relay codec");
        (client_sealer, client_opener, relay_sealer, relay_opener)
    }

    fn send(sealer: &mut ConstantRateSealer, frame: MuxFrame) -> [u8; CONSTANT_RATE_CELL_BYTES] {
        sealer.seal_tick(|_| frame).expect("seal tick").0.encode()
    }

    /// Open one cell and release its transitions at once.
    fn open(opener: &mut ConstantRateOpener, cell: &[u8]) -> Vec<MuxFrame> {
        let ready = opener.open(cell).expect("open cell");
        ready.into_iter().map(|delivery| delivery.frame).collect()
    }

    #[test]
    fn authenticated_payload_and_cover_round_trip_both_directions() {
        let (mut client_sealer, mut client_opener, mut relay_sealer, mut relay_opener) = codecs();
        let packet = frame(
            MuxChannel::Vpn,
            CellClass::Interactive,
            7,
            MuxFlags::OPEN,
            b"packet",
        );
        let encoded = send(&mut client_sealer, packet.clone());
        assert_eq!(encoded.len(), CONSTANT_RATE_CELL_BYTES);
        assert_eq!(open(&mut relay_opener, &encoded), [packet]);
        assert_eq!(client_sealer.exchange.lock().pending.len(), 1);
        let encoded = send(&mut relay_sealer, MuxFrame::cover());
        assert!(client_opener.open(&encoded).expect("open cover").is_empty());
        assert!(client_sealer.exchange.lock().pending.is_empty());
        assert_eq!(client_sealer.exchange.lock().released, 1);
    }

    #[test]
    fn lost_cover_reordering_and_replay_preserve_exactly_once_delivery() {
        let (mut sealer, _, _, mut opener) = codecs();
        let lost_cover = send(&mut sealer, MuxFrame::cover());
        let first = frame(
            MuxChannel::Application,
            CellClass::Bulk,
            1,
            MuxFlags::OPEN,
            b"a",
        );
        let last = frame(
            MuxChannel::Application,
            CellClass::Bulk,
            1,
            MuxFlags::FIN,
            b"z",
        );
        let earlier = send(&mut sealer, first.clone());
        let later = send(&mut sealer, last.clone());
        assert!(opener.open(&later).expect("buffer").is_empty());
        assert_eq!(opener.open(&later).unwrap_err(), ConstantRateError::Replay);
        assert_eq!(open(&mut opener, &earlier), [first, last]);
        assert!(opener.open(&lost_cover).expect("late cover").is_empty());
        assert_eq!(
            opener.open(&earlier).unwrap_err(),
            ConstantRateError::Replay
        );
        assert!(opener.buffered.is_empty());
    }

    fn bulk(flags: u8, payload: &[u8]) -> MuxFrame {
        frame(MuxChannel::Exit, CellClass::Bulk, 1, flags, payload)
    }

    #[test]
    fn repair_follows_the_reorder_tolerance_and_uses_a_fresh_record() {
        let (mut tx, mut back, mut reply, mut rx) = codecs();
        let first = bulk(MuxFlags::OPEN, b"one");
        let second = bulk(MuxFlags::FIN, b"two");
        let lost = send(&mut tx, first.clone());
        assert!(open(&mut rx, &send(&mut tx, second.clone())).is_empty());
        for _ in 1..REORDER_TOLERANCE_TICKS {
            open(&mut back, &send(&mut reply, MuxFrame::cover()));
            let (cell, kind) = tx
                .seal_tick(|_| MuxFrame::cover())
                .expect("within tolerance");
            assert_eq!(kind, TickKind::Cover);
            assert!(open(&mut rx, &cell.encode()).is_empty());
        }
        // Six later records have now arrived. Only the first is missing.
        let _lost_report = send(&mut reply, MuxFrame::cover());
        open(&mut back, &send(&mut reply, MuxFrame::cover()));
        let (repair, kind) = tx
            .seal_tick(|_| panic!("a repair must not dequeue a payload"))
            .expect("repair");
        assert_eq!(kind, TickKind::Repair);
        let repair = repair.encode();
        // Distinct authenticated record numbers mean distinct nonces.
        assert_ne!(lost[8..16], repair[8..16]);
        assert_eq!(open(&mut rx, &repair), [first, second]);
        assert!(open(&mut rx, &lost).is_empty(), "delayed original");
        assert_eq!(rx.open(&repair).unwrap_err(), ConstantRateError::Replay);
        open(&mut back, &send(&mut reply, MuxFrame::cover()));
        assert!(tx.exchange.lock().pending.is_empty());
        let (_, kind) = tx.seal_tick(|_| MuxFrame::cover()).expect("idle");
        assert_eq!(kind, TickKind::Cover);
    }

    #[test]
    fn a_held_delivery_withholds_credit_until_the_consumer_drops_it() {
        let (mut tx, mut back, mut reply, mut rx) = codecs();
        let mut held = Vec::new();
        for index in 0..CONSTANT_RATE_DELIVERY_WINDOW {
            let flags = if index == 0 { MuxFlags::OPEN } else { 0 };
            held.extend(rx.open(&send(&mut tx, bulk(flags, b"x"))).unwrap());
            open(&mut back, &send(&mut reply, MuxFrame::cover()));
        }
        assert_eq!(held.len(), CONSTANT_RATE_DELIVERY_WINDOW);
        assert!(tx.exchange.lock().pending.is_empty(), "all are received");
        // Backpressure is invisible on the schedule: cover replaces payload.
        for _ in 0..3 {
            let (cell, kind) = tx.seal_tick(stalled).unwrap();
            assert_eq!(kind, TickKind::Cover);
            open(&mut rx, &cell.encode());
        }
        held.pop();
        open(&mut back, &send(&mut reply, MuxFrame::cover()));
        let (_, kind) = tx.seal_tick(|_| bulk(0, b"y")).unwrap();
        assert_eq!(kind, TickKind::Data);
        let (_, kind) = tx.seal_tick(stalled).unwrap();
        assert_eq!(kind, TickKind::Cover);
    }

    /// A producer that finds the window full and has nothing to reset.
    fn stalled(credit: SendCredit) -> MuxFrame {
        assert_eq!(credit, SendCredit::ResetOnly);
        MuxFrame::cover()
    }

    #[test]
    fn a_stalled_consumer_cannot_block_the_reset_of_its_lane() {
        let (mut tx, _, _, mut rx) = codecs();
        let held: Vec<_> = (0..CONSTANT_RATE_DELIVERY_WINDOW)
            .flat_map(|index| {
                let flags = if index == 0 { MuxFlags::OPEN } else { 0 };
                rx.open(&send(&mut tx, bulk(flags, b"unread"))).unwrap()
            })
            .collect();
        assert_eq!(held.len(), CONSTANT_RATE_DELIVERY_WINDOW);
        assert_eq!(
            tx.seal_tick(|_| bulk(0, b"beyond the credit")).unwrap_err(),
            ConstantRateError::InvalidDelivery
        );
        let reset = bulk(MuxFlags::RESET, b"");
        let mut resets = Vec::new();
        for _ in 0..CONSTANT_RATE_RESET_ALLOWANCE {
            let (cell, kind) = tx.seal_tick(|_| reset.clone()).unwrap();
            assert_eq!(kind, TickKind::Data);
            resets.extend(rx.open(&cell.encode()).unwrap());
            assert_eq!(resets.last().unwrap().frame, reset);
        }
        assert_eq!(
            tx.seal_tick(|_| reset.clone()).unwrap_err(),
            ConstantRateError::InvalidDelivery
        );
    }

    #[test]
    fn a_receiver_grants_only_reset_the_allowance_beyond_the_window() {
        let window = CONSTANT_RATE_DELIVERY_WINDOW as u64;
        let allowance = CONSTANT_RATE_RESET_ALLOWANCE as u64;
        for (flags, delivery, accepted) in [
            (0, window, true),
            (0, window + 1, false),
            (MuxFlags::FIN, window + 1, false),
            (MuxFlags::RESET, window + allowance, true),
            (MuxFlags::RESET, window + allowance + 1, false),
        ] {
            let (mut tx, _, _, mut rx) = codecs();
            let payload: &[u8] = if flags == MuxFlags::RESET { b"" } else { b"x" };
            let feedback = Feedback {
                receipts: rx.records.receipts(),
                released: 0,
            };
            let bytes = bulk(flags, payload).encode(delivery, feedback).unwrap();
            let record = tx.records.seal(&bytes).unwrap();
            let cell = WireCell::new(CellClass::Bulk, record).unwrap().encode();
            assert_eq!(rx.open(&cell).is_ok(), accepted, "{flags} {delivery}");
        }
    }

    #[test]
    fn an_unacknowledged_transition_expires_at_the_repair_deadline() {
        let (mut tx, _, _, _) = codecs();
        send(&mut tx, bulk(MuxFlags::OPEN, b"lost"));
        for _ in 0..REPAIR_DEADLINE_TICKS {
            tx.seal_tick(|_| MuxFrame::cover())
                .expect("before the deadline");
        }
        assert_eq!(
            tx.seal_tick(|_| MuxFrame::cover()).unwrap_err(),
            ConstantRateError::RepairExhausted
        );
    }

    #[test]
    fn strict_mux_rejects_unbound_delivery_future_feedback_and_conflicts() {
        let (mut tx, _, _, mut rx) = codecs();
        let none = Feedback {
            receipts: RecordReceipts {
                frontier: 0,
                seen: u64::MAX,
            },
            released: 0,
        };
        let make = |frame: &MuxFrame, delivery, feedback| frame.encode(delivery, feedback).unwrap();
        let payload = frame(MuxChannel::Exit, CellClass::Bulk, 2, 0, b"payload");
        let cover = MuxFrame::cover();
        let mut open = |bytes: &[u8]| {
            let wire = WireCell::new(CellClass::Bulk, tx.records.seal(bytes).expect("seal"))
                .expect("cell");
            rx.open(&wire.encode()).map(|ready| ready.len())
        };
        for (cell, error) in [
            (make(&cover, 1, none), ConstantRateError::InvalidDelivery),
            (make(&payload, 0, none), ConstantRateError::InvalidDelivery),
            (
                make(&payload, CONSTANT_RATE_DELIVERY_WINDOW as u64 + 1, none),
                ConstantRateError::InvalidDelivery,
            ),
            (
                make(
                    &cover,
                    0,
                    Feedback {
                        released: 1,
                        ..none
                    },
                ),
                ConstantRateError::InvalidAcknowledgement,
            ),
            (
                make(
                    &cover,
                    0,
                    Feedback {
                        receipts: RecordReceipts {
                            frontier: 1,
                            seen: 1,
                        },
                        ..none
                    },
                ),
                ConstantRateError::InvalidAcknowledgement,
            ),
        ] {
            assert_eq!(open(&cell), Err(error));
        }
        let mut obsolete = make(&cover, 0, none);
        obsolete[..4].copy_from_slice(b"SNM1");
        assert_eq!(open(&obsolete), Err(ConstantRateError::InvalidMuxMagic));
        assert_eq!(open(&make(&payload, 2, none)), Ok(0), "buffered");
        let conflicting = frame(MuxChannel::Exit, CellClass::Bulk, 2, 0, b"changed");
        assert_eq!(
            open(&make(&conflicting, 2, none)),
            Err(ConstantRateError::InvalidDelivery)
        );
        for _ in 1..REPAIR_DEADLINE_TICKS {
            assert_eq!(open(&make(&cover, 0, none)), Ok(0), "within the deadline");
        }
        assert_eq!(
            open(&make(&cover, 0, none)),
            Err(ConstantRateError::RepairExhausted)
        );
    }

    type Cell = [u8; CONSTANT_RATE_CELL_BYTES];

    /// One endpoint that offers unlimited numbered payload.
    struct Endpoint {
        sealer: ConstantRateSealer,
        opener: ConstantRateOpener,
        offered: u64,
        received: u64,
        repairs: u64,
        delays: Vec<u64>,
    }

    impl Endpoint {
        fn new(sealer: ConstantRateSealer, opener: ConstantRateOpener) -> Self {
            Self {
                sealer,
                opener,
                offered: 0,
                received: 0,
                repairs: 0,
                delays: Vec::new(),
            }
        }

        fn send(&mut self, tick: u64) -> Result<Cell, ConstantRateError> {
            let offered = &mut self.offered;
            let (cell, kind) = self.sealer.seal_tick(|credit| {
                if credit == SendCredit::ResetOnly {
                    return MuxFrame::cover();
                }
                let flags = if *offered == 0 { MuxFlags::OPEN } else { 0 };
                let mut payload = offered.to_be_bytes().to_vec();
                payload.extend_from_slice(&tick.to_be_bytes());
                *offered += 1;
                bulk(flags, &payload)
            })?;
            self.repairs += u64::from(kind == TickKind::Repair);
            Ok(cell.encode())
        }

        fn receive(&mut self, cell: &Cell, tick: u64) -> Result<(), ConstantRateError> {
            for delivery in self.opener.open(cell)? {
                let word = |at: usize| {
                    u64::from_be_bytes(delivery.frame.payload[at..at + 8].try_into().unwrap())
                };
                assert_eq!(word(0), self.received, "lost, repeated or reordered");
                self.received += 1;
                self.delays.push(tick - word(8));
            }
            Ok(())
        }

        fn delay(&self, per_mille: usize) -> u64 {
            let mut sorted = self.delays.clone();
            sorted.sort_unstable();
            sorted[(sorted.len() - 1) * per_mille / 1_000]
        }
    }

    /// Run a duplex link. `arrival` gives the tick at which a cell reaches the
    /// other end, or `None` when the link loses it.
    fn exchange(
        ticks: u64,
        mut arrival: impl FnMut(usize, u64) -> Option<u64>,
    ) -> Result<[Endpoint; 2], ConstantRateError> {
        let (client_sealer, client_opener, relay_sealer, relay_opener) = codecs();
        let mut ends = [
            Endpoint::new(client_sealer, client_opener),
            Endpoint::new(relay_sealer, relay_opener),
        ];
        let mut wires: [std::collections::BTreeMap<(u64, u64), Cell>; 2] = Default::default();
        for tick in 0..ticks {
            for from in 0..2 {
                let cell = ends[from].send(tick)?;
                if let Some(at) = arrival(from, tick) {
                    assert!(at > tick);
                    wires[from].insert((at, tick), cell);
                }
            }
            for from in 0..2 {
                while let Some(entry) = wires[from].first_entry() {
                    if entry.key().0 > tick {
                        break;
                    }
                    ends[1 - from].receive(&entry.remove(), tick)?;
                }
            }
        }
        Ok(ends)
    }

    /// Deterministic pseudo-random draw in `0..1_000`.
    fn draw(state: &mut u64) -> u64 {
        *state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (*state >> 33) % 1_000
    }

    #[test]
    fn a_clear_link_carries_payload_in_every_slot_up_to_a_300_ms_round_trip() {
        for one_way in [1, 5, 30] {
            let ends = exchange(1_000, |_, tick| Some(tick + one_way)).unwrap();
            for end in ends {
                assert_eq!(end.repairs, 0);
                assert_eq!(end.offered, 1_000);
                assert_eq!(end.received, 1_000 - one_way);
                assert_eq!(end.delay(1_000), one_way);
            }
        }
    }

    #[test]
    fn independent_loss_is_repaired_within_two_round_trips() {
        for (loss, floor) in [(10, 3_900), (50, 3_600), (100, 3_000)] {
            let mut state = loss;
            let ends = exchange(4_000, |_, tick| {
                (draw(&mut state) >= loss).then_some(tick + 5)
            })
            .unwrap();
            for end in ends {
                assert!(end.received >= floor, "{loss}: {}", end.received);
                assert!(
                    end.repairs >= 4_000 * loss / 1_300,
                    "{loss}: {}",
                    end.repairs
                );
                if loss == 10 {
                    // The loss, its report and the repair each cross the link,
                    // and both turnarounds wait for the next slot.
                    let one_repair = 3 * 5 + REORDER_TOLERANCE_TICKS + 2;
                    assert!(end.delay(990) <= one_repair, "{}", end.delay(990));
                }
            }
        }
    }

    #[test]
    fn reordering_within_the_tolerance_never_costs_a_repair() {
        let mut state = 7;
        let ends = exchange(2_000, |_, tick| {
            Some(tick + 10 + draw(&mut state) % REORDER_TOLERANCE_TICKS)
        })
        .unwrap();
        for end in ends {
            assert_eq!(end.repairs, 0);
            assert!(end.received >= 1_980);
        }
    }

    #[test]
    fn an_outage_inside_the_silence_deadline_recovers_everything() {
        let outage = u64::from(STRICT_CONSTANT_RATE_RECEIVE_GRACE_TICKS) - 10;
        for lost in [[true, true], [true, false], [false, true]] {
            let ends = exchange(1_500, |from, tick| {
                (!lost[from] || !(300..300 + outage).contains(&tick)).then_some(tick + 5)
            })
            .unwrap();
            for end in ends {
                // At most the outage, one full window and one round trip are
                // spent on cover and repairs.
                assert!(end.received >= 1_100, "{}", end.received);
                assert!(end.delay(1_000) <= REPAIR_DEADLINE_TICKS);
            }
        }
    }

    #[test]
    fn sustained_loss_ends_the_circuit_and_tolerable_loss_does_not() {
        for (loss, survives) in [(150, true), (300, false)] {
            let mut state = 3;
            let result = exchange(LOSS_WINDOW_TICKS + 100, |from, tick| {
                (from == 1 || draw(&mut state) >= loss).then_some(tick + 5)
            });
            match result {
                Ok(_) => assert!(survives, "{loss}"),
                Err(error) => {
                    assert!(!survives, "{loss}: {error}");
                    assert_eq!(error, ConstantRateError::PathOverloaded);
                }
            }
        }
    }

    #[test]
    fn tampering_and_noncanonical_padding_fail_closed() {
        let (mut client_sealer, _, _, mut relay_opener) = codecs();
        let mut encoded = send(&mut client_sealer, MuxFrame::cover());
        encoded[CONSTANT_RATE_CELL_HEADER_BYTES + RECORD_HEADER_LEN] ^= 1;
        assert!(matches!(
            relay_opener.open(&encoded),
            Err(ConstantRateError::Record(RecordError::Authentication))
        ));

        let (mut client_sealer, _, _, mut relay_opener) = codecs();
        let mut encoded = send(&mut client_sealer, MuxFrame::cover());
        encoded[CONSTANT_RATE_CELL_BYTES - 1] = 1;
        assert_eq!(
            relay_opener.open(&encoded).unwrap_err(),
            ConstantRateError::NonCanonicalCellPadding
        );
    }

    #[test]
    fn mux_bounds_and_reserved_shapes_are_rejected() {
        assert!(matches!(
            MuxFrame::new(
                MuxChannel::Application,
                CellClass::Bulk,
                0,
                MuxFlags::new(MuxFlags::OPEN).expect("flags"),
                vec![1],
            ),
            Err(ConstantRateError::ReservedLane)
        ));
        assert!(matches!(
            MuxFrame::new(
                MuxChannel::Vpn,
                CellClass::Control,
                1,
                MuxFlags::new(MuxFlags::RESET).expect("flags"),
                vec![1],
            ),
            Err(ConstantRateError::ResetWithPayload)
        ));
        assert!(matches!(
            MuxFrame::new(
                MuxChannel::Measurement,
                CellClass::Control,
                1,
                MuxFlags::default(),
                Vec::new(),
            ),
            Err(ConstantRateError::EmptyProgress)
        ));
        assert!(matches!(
            MuxFrame::new(
                MuxChannel::Application,
                CellClass::Bulk,
                1,
                MuxFlags::default(),
                vec![0; CONSTANT_RATE_MAX_PAYLOAD_BYTES + 1],
            ),
            Err(ConstantRateError::PayloadTooLarge { .. })
        ));
        assert!(matches!(
            MuxFrame::new(
                MuxChannel::Exit,
                CellClass::Bulk,
                1,
                MuxFlags::new(MuxFlags::FIN | MuxFlags::RESET).expect("flags"),
                Vec::new(),
            ),
            Err(ConstantRateError::ContradictoryFlags(_))
        ));
    }

    fn frame(
        channel: MuxChannel,
        class: CellClass,
        lane_id: u64,
        flags: u8,
        payload: &[u8],
    ) -> MuxFrame {
        MuxFrame::new(
            channel,
            class,
            lane_id,
            MuxFlags::new(flags).expect("flags"),
            payload.to_vec(),
        )
        .expect("frame")
    }

    #[test]
    fn lane_lifecycle_is_directional_bounded_and_fail_closed() {
        let mut lanes = MuxLifecycle::new(1);
        let open = frame(
            MuxChannel::Vpn,
            CellClass::Interactive,
            7,
            MuxFlags::OPEN,
            b"a",
        );
        lanes.accept(&open).expect("open lane");
        assert_eq!(lanes.open_lanes(), 1);
        assert!(matches!(
            lanes.accept(&open),
            Err(ConstantRateError::DuplicateOpen { lane_id: 7, .. })
        ));
        assert!(matches!(
            lanes.accept(&frame(
                MuxChannel::Exit,
                CellClass::Bulk,
                8,
                MuxFlags::OPEN,
                b"b",
            )),
            Err(ConstantRateError::LaneCapacity { maximum: 1 })
        ));
        assert!(matches!(
            lanes.accept(&frame(MuxChannel::Vpn, CellClass::Control, 7, 0, b"b",)),
            Err(ConstantRateError::LaneClassChanged { lane_id: 7, .. })
        ));
        lanes
            .accept(&frame(
                MuxChannel::Vpn,
                CellClass::Interactive,
                7,
                MuxFlags::FIN,
                b"z",
            ))
            .expect("finish lane");
        assert_eq!(lanes.open_lanes(), 0);
        assert!(matches!(
            lanes.accept(&frame(
                MuxChannel::Vpn,
                CellClass::Interactive,
                7,
                0,
                b"late",
            )),
            Err(ConstantRateError::LaneNotOpen { lane_id: 7, .. })
        ));
        // A direction aborted before its first byte never becomes open.
        let aborted = MuxFlags::OPEN | MuxFlags::RESET;
        lanes
            .accept(&frame(MuxChannel::Exit, CellClass::Bulk, 9, aborted, b""))
            .expect("abort an unopened direction");
        assert_eq!(lanes.open_lanes(), 0);
    }

    #[test]
    fn strict_scheduler_preserves_payload_and_never_evicts_on_overflow() {
        let mut scheduler = FixedRateScheduler::new(2, 3);
        scheduler
            .enqueue(frame(
                MuxChannel::Measurement,
                CellClass::Control,
                1,
                MuxFlags::OPEN,
                b"one",
            ))
            .expect("first");
        scheduler
            .enqueue(frame(
                MuxChannel::Measurement,
                CellClass::Control,
                1,
                0,
                b"two",
            ))
            .expect("second");
        let overflow = scheduler.enqueue(frame(
            MuxChannel::Measurement,
            CellClass::Control,
            1,
            0,
            b"three",
        ));
        assert!(matches!(
            overflow,
            Err(ConstantRateError::QueueFull {
                class: CellClass::Control,
                maximum: 2
            })
        ));
        assert_eq!(
            scheduler.next_frame(SendCredit::ResetOnly),
            MuxFrame::cover()
        );
        assert_eq!(scheduler.next_frame(SendCredit::Any).payload, b"one");
        assert_eq!(scheduler.next_frame(SendCredit::Any).payload, b"two");
        assert_eq!(scheduler.next_frame(SendCredit::Any), MuxFrame::cover());
    }

    #[test]
    fn reset_replaces_the_queued_frames_of_its_lane_and_leaves_first() {
        let lane = |lane_id, flags, payload| {
            frame(MuxChannel::Exit, CellClass::Bulk, lane_id, flags, payload)
        };
        for open_sent in [false, true] {
            let mut scheduler = FixedRateScheduler::new(2, 2);
            scheduler
                .enqueue(lane(1, MuxFlags::OPEN, b"first"))
                .unwrap();
            if open_sent {
                assert_eq!(scheduler.next_frame(SendCredit::Any).payload, b"first");
                scheduler.enqueue(lane(1, 0, b"abandoned")).unwrap();
            }
            scheduler
                .enqueue(lane(2, MuxFlags::OPEN, b"other"))
                .unwrap();
            // The class queue is full. Neither it nor a full window blocks this.
            scheduler.enqueue(lane(1, MuxFlags::RESET, b"")).unwrap();
            assert_eq!(scheduler.queue_depths().total(), 1);
            // The peer learns of a lane only through OPEN.
            let expected = if open_sent {
                MuxFlags::RESET
            } else {
                MuxFlags::OPEN | MuxFlags::RESET
            };
            assert_eq!(
                scheduler.next_frame(SendCredit::ResetOnly),
                lane(1, expected, b"")
            );
            assert_eq!(scheduler.next_frame(SendCredit::Any).payload, b"other");
            assert_eq!(scheduler.next_frame(SendCredit::Any), MuxFrame::cover());
            scheduler
                .enqueue(lane(3, MuxFlags::OPEN, b"reuses the slot"))
                .unwrap();
        }
    }

    #[test]
    fn scheduler_lane_reuse_waits_until_the_terminal_frame_is_selected() {
        let mut scheduler = FixedRateScheduler::new(4, 1);
        scheduler
            .enqueue(frame(
                MuxChannel::Application,
                CellClass::Bulk,
                19,
                MuxFlags::OPEN,
                b"first",
            ))
            .expect("open first lane generation");
        scheduler
            .enqueue(frame(
                MuxChannel::Application,
                CellClass::Bulk,
                19,
                MuxFlags::FIN,
                b"last",
            ))
            .expect("queue terminal frame");

        let replacement = || {
            frame(
                MuxChannel::Application,
                CellClass::Control,
                19,
                MuxFlags::OPEN | MuxFlags::FIN,
                b"replacement",
            )
        };
        assert!(matches!(
            scheduler.enqueue(replacement()),
            Err(ConstantRateError::DuplicateOpen { lane_id: 19, .. })
        ));
        assert_eq!(scheduler.next_frame(SendCredit::Any).payload, b"first");
        assert!(matches!(
            scheduler.enqueue(replacement()),
            Err(ConstantRateError::DuplicateOpen { lane_id: 19, .. })
        ));
        assert_eq!(scheduler.next_frame(SendCredit::Any).payload, b"last");

        scheduler
            .enqueue(replacement())
            .expect("reuse is safe after the terminal frame is selected");
        assert_eq!(
            scheduler.next_frame(SendCredit::Any).payload,
            b"replacement"
        );
    }

    #[test]
    fn strict_scheduler_honors_weighted_classes() {
        let mut scheduler = FixedRateScheduler::new(16, 3);
        for (channel, class, lane) in [
            (MuxChannel::Measurement, CellClass::Control, 1),
            (MuxChannel::Vpn, CellClass::Interactive, 2),
            (MuxChannel::Exit, CellClass::Bulk, 3),
        ] {
            for index in 0..13_u8 {
                scheduler
                    .enqueue(frame(
                        channel,
                        class,
                        lane,
                        if index == 0 { MuxFlags::OPEN } else { 0 },
                        &[index],
                    ))
                    .expect("enqueue class backlog");
            }
        }
        let mut counts = [0_usize; 3];
        for _ in 0..13 {
            let frame = scheduler.next_frame(SendCredit::Any);
            counts[frame.class.scheduler_index()] += 1;
        }
        assert_eq!(counts, [8, 4, 1]);
    }

    #[test]
    fn fragmentation_marks_only_boundary_transitions() {
        let payload = vec![0x5a; CONSTANT_RATE_MAX_PAYLOAD_BYTES * 2 + 1];
        let frames = fragment_payload(
            MuxChannel::Application,
            CellClass::Bulk,
            9,
            &payload,
            true,
            true,
        )
        .expect("fragment");
        assert_eq!(frames.len(), 3);
        assert!(frames[0].flags.is_open());
        assert!(!frames[0].flags.is_fin());
        assert_eq!(frames[1].flags.bits(), 0);
        assert!(!frames[2].flags.is_open());
        assert!(frames[2].flags.is_fin());
        assert_eq!(
            frames
                .iter()
                .flat_map(|frame| frame.payload.iter().copied())
                .collect::<Vec<_>>(),
            payload
        );
    }

    #[test]
    fn every_payload_channel_and_cover_share_fixed_cells_across_hops() {
        let first_session_key = (0_u8..32).collect::<Vec<_>>();
        let second_session_key = (32_u8..64).collect::<Vec<_>>();
        let first_client = RecordLayer::new(
            SessionKey::new(first_session_key.clone()),
            RecordEndpoint::Client,
        )
        .expect("first client records");
        let first_relay =
            RecordLayer::new(SessionKey::new(first_session_key), RecordEndpoint::Relay)
                .expect("first relay records");
        let second_client = RecordLayer::new(
            SessionKey::new(second_session_key.clone()),
            RecordEndpoint::Client,
        )
        .expect("second client records");
        let second_relay =
            RecordLayer::new(SessionKey::new(second_session_key), RecordEndpoint::Relay)
                .expect("second relay records");
        let (mut first_sealer, _) = codec(&first_client).expect("first sender");
        let (_, mut first_opener) = codec(&first_relay).expect("first receiver");
        let (mut second_sealer, _) = codec(&second_client).expect("second sender");
        let (_, mut second_opener) = codec(&second_relay).expect("second receiver");
        let frames = [
            frame(
                MuxChannel::Application,
                CellClass::Bulk,
                1,
                MuxFlags::OPEN | MuxFlags::FIN,
                b"application",
            ),
            frame(
                MuxChannel::Exit,
                CellClass::Bulk,
                2,
                MuxFlags::OPEN | MuxFlags::FIN,
                b"exit",
            ),
            frame(
                MuxChannel::Measurement,
                CellClass::Control,
                3,
                MuxFlags::OPEN | MuxFlags::FIN,
                b"measurement",
            ),
            frame(
                MuxChannel::Vpn,
                CellClass::Interactive,
                4,
                MuxFlags::OPEN | MuxFlags::FIN,
                b"vpn",
            ),
            MuxFrame::cover(),
        ];
        for expected in frames {
            let first_wire = send(&mut first_sealer, expected.clone());
            assert_eq!(first_wire.len(), CONSTANT_RATE_CELL_BYTES);
            let mut forwarded = open(&mut first_opener, &first_wire);
            let second_wire = send(
                &mut second_sealer,
                forwarded.pop().unwrap_or_else(MuxFrame::cover),
            );
            assert_eq!(second_wire.len(), CONSTANT_RATE_CELL_BYTES);
            let received = open(&mut second_opener, &second_wire);
            if expected.channel == MuxChannel::Cover {
                assert!(received.is_empty());
            } else {
                assert_eq!(received, [expected]);
            }
        }
    }

    const GRACE: u32 = STRICT_CONSTANT_RATE_RECEIVE_GRACE_TICKS;
    const BURST: u32 = GRACE + CONSTANT_RATE_RECEIVE_EARLY_GRACE_TICKS;

    /// The first cells may wait until the receiver starts. The cells after them are punctual,
    /// not early.
    #[test]
    fn receive_pacer_does_not_hold_a_late_first_cell_against_the_next_ones() {
        let tick = Duration::from_millis(5);
        for late in [3, 6, GRACE - 1] {
            let mut pacing = ConstantRateReceivePacer::new(tick).expect("non-zero tick");
            for slot in 0..4 * GRACE {
                assert!(
                    pacing.admit(tick * slot.saturating_sub(late)),
                    "slot {slot} after a first cell that was {late} ticks late"
                );
            }
        }
    }

    #[test]
    fn receive_pacer_accepts_exact_rate() {
        let tick = Duration::from_millis(5);
        let mut pacing = ConstantRateReceivePacer::new(tick).expect("non-zero tick");
        for index in 0..32_u32 {
            assert!(
                pacing.admit(tick.saturating_mul(index)),
                "cell {index} follows the exact negotiated cadence"
            );
        }
    }

    #[test]
    fn receive_pacer_accepts_delayed_coalesced_cells() {
        let tick = Duration::from_millis(5);
        let mut pacing = ConstantRateReceivePacer::new(tick).expect("non-zero tick");
        assert!(pacing.admit(Duration::ZERO));
        let delayed = tick.saturating_mul(4);
        for _ in 0..4 {
            assert!(
                pacing.admit(delayed),
                "elapsed time must earn slots for a coalesced delivery"
            );
        }
    }

    #[test]
    fn receive_pacer_expires_unused_slots_after_sparse_arrivals() {
        let tick = Duration::from_millis(5);
        let mut pacing = ConstantRateReceivePacer::new(tick).expect("non-zero tick");
        // Each fresh arrival precedes the silence deadline. Missed slots must
        // not accumulate for the lifetime of the connection.
        for index in 0..100_u32 {
            assert!(pacing.admit(tick * ((GRACE - 1) * index)));
        }
        let arrived = tick * (GRACE - 1) * 100;
        for _ in 0..BURST {
            assert!(pacing.admit(arrived));
        }
        assert!(!pacing.admit(arrived));
        assert!(pacing.admit(arrived + tick));
        assert!(!pacing.admit(arrived + tick));
    }

    #[test]
    fn receive_pacer_refills_one_tick_after_a_fractional_catch_up() {
        let tick = Duration::from_millis(5);
        let mut pacing = ConstantRateReceivePacer::new(tick).expect("non-zero tick");
        assert!(pacing.admit(Duration::ZERO));
        assert!(pacing.admit(tick * (GRACE - 1)));
        let full = tick * (2 * (GRACE - 1));
        let arrived = full.checked_sub(Duration::from_nanos(1)).unwrap();
        for _ in 0..BURST {
            assert!(pacing.admit(arrived));
        }
        let exhausted = pacing;
        assert!(!pacing.admit(full));
        let refill = arrived + tick;
        assert!(!pacing.admit(refill.checked_sub(Duration::from_nanos(1)).unwrap()));
        assert_eq!(pacing, exhausted);
        assert!(pacing.admit(refill));
        assert!(!pacing.admit(refill));
    }

    #[test]
    fn receive_pacer_handles_extreme_tick_lengths_without_overflow() {
        assert!(ConstantRateReceivePacer::new(Duration::ZERO).is_none());
        let mut pacing = ConstantRateReceivePacer::new(Duration::MAX).unwrap();
        for _ in 0..BURST {
            assert!(pacing.admit(Duration::ZERO));
        }
        assert!(!pacing.admit(Duration::ZERO));
        assert!(pacing.admit(Duration::MAX));
        assert!(!pacing.admit(Duration::MAX));
    }

    #[test]
    fn receive_pacer_rejects_one_cell_beyond_cumulative_envelope() {
        let tick = Duration::from_millis(5);
        let mut pacing = ConstantRateReceivePacer::new(tick).expect("non-zero tick");
        for cell in 0..BURST {
            assert!(
                pacing.admit(Duration::ZERO),
                "cell {cell} of the first burst"
            );
        }
        assert!(!pacing.admit(Duration::ZERO));
        let delayed = tick.saturating_mul(4);
        for _ in 0..4 {
            assert!(pacing.admit(delayed));
        }
        assert!(!pacing.admit(delayed), "each tick gives one slot back");
    }
}
