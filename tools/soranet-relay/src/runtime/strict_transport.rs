//! Strict constant-rate transport: at most one authenticated cell per tick.
//!
//! Only the clock wakes the sender. It then takes whatever the lanes have
//! queued, so payload changes neither when a cell leaves nor how large it is.
//! A tick that the host or the path misses is skipped. It is never made up,
//! because a burst would mark the moment.

use super::*;
use iroha_crypto::soranet::constant_rate::{
    CONSTANT_RATE_RESET_ALLOWANCE, Delivery, MuxLifecycle, WireCell,
};
use quinn::congestion::{Controller, ControllerFactory};
use tokio::sync::SemaphorePermit;

pub(super) const STRICT_CONSTANT_RATE_CLOSE_CODE: u32 = 0x53_4e_01;

/// Frames that one class may queue for the schedule. At one cell per tick a
/// longer queue adds delay but no throughput.
const CLASS_QUEUE_FRAMES: usize = 8;

/// Largest UDP payload that Quinn sends on an Ethernet path.
const MAXIMUM_PACKET_BYTES: u64 = 1_500;

/// Bytes in flight that a strict circuit may reach.
///
/// The schedule sets the rate, so an adaptive window could only delay cells
/// and mark the times of loss. This one covers the longest tolerated silence
/// and a round trip of the same length. The receivers end a circuit whose path
/// cannot carry the rate.
const IN_FLIGHT_BYTES: u64 =
    2 * STRICT_CONSTANT_RATE_RECEIVE_GRACE_TICKS as u64 * MAXIMUM_PACKET_BYTES;

#[derive(Debug, Clone)]
pub(super) struct FixedWindow;

impl ControllerFactory for FixedWindow {
    fn build(self: Arc<Self>, _now: Instant, _current_mtu: u16) -> Box<dyn Controller> {
        self.clone_box()
    }
}

impl Controller for FixedWindow {
    fn on_congestion_event(
        &mut self,
        _now: Instant,
        _sent: Instant,
        _persistent: bool,
        _lost: u64,
    ) {
    }

    fn on_mtu_update(&mut self, _new_mtu: u16) {}

    fn window(&self) -> u64 {
        IN_FLIGHT_BYTES
    }

    fn clone_box(&self) -> Box<dyn Controller> {
        Box::new(self.clone())
    }

    fn initial_window(&self) -> u64 {
        IN_FLIGHT_BYTES
    }

    fn into_any(self: Box<Self>) -> Box<dyn std::any::Any> {
        self
    }
}

/// Hands frames from the lanes to the schedule. Each class has its own room,
/// so waiting bulk traffic cannot delay control traffic.
#[derive(Clone)]
pub(super) struct StrictOutbound {
    queue: mpsc::UnboundedSender<MuxFrame>,
    /// Free places for each class. The sender returns one when a frame leaves.
    room: Arc<[Semaphore; 3]>,
}

/// Room for one frame, returned to the class if it is dropped unused.
pub(super) struct Room<'a> {
    queue: &'a mpsc::UnboundedSender<MuxFrame>,
    place: SemaphorePermit<'a>,
}

impl Room<'_> {
    pub(super) fn send(self, frame: MuxFrame) {
        // A failed send means that the circuit is over.
        if self.queue.send(frame).is_ok() {
            self.place.forget();
        }
    }
}

impl StrictOutbound {
    /// Wait until the schedule has room for one frame of this class.
    pub(super) async fn reserve(&self, class: AuthenticatedCellClass) -> io::Result<Room<'_>> {
        let place = self.room[class as usize]
            .acquire()
            .await
            .map_err(|_| io::ErrorKind::ConnectionAborted)?;
        Ok(Room {
            queue: &self.queue,
            place,
        })
    }

    pub(super) async fn send(&self, frame: MuxFrame) -> io::Result<()> {
        self.reserve(frame.class).await?.send(frame);
        Ok(())
    }

    /// Abandon a lane. Its queued frames are dropped, and this waits neither
    /// for room nor for the peer's credit. Each lane may do it once.
    pub(super) fn reset(&self, frame: MuxFrame) {
        debug_assert!(frame.flags.is_reset());
        let _ = self.queue.send(frame);
    }
}

pub(super) struct StrictMuxTransport {
    pub(super) outbound: StrictOutbound,
    pub(super) inbound: mpsc::Receiver<Delivery>,
    pub(super) maximum_lanes: usize,
}

#[derive(Debug, Error)]
pub(super) enum StrictConstantRateRuntimeError {
    #[error("QUIC DATAGRAM support is unavailable or smaller than the 1024-byte strict cell")]
    DatagramUnavailable,
    #[error("strict constant-rate codec or scheduler rejected a frame: {0}")]
    Protocol(#[from] ConstantRateError),
    #[error("strict constant-rate incoming consumer stopped")]
    IncomingQueueUnavailable,
    #[error("strict constant-rate DATAGRAM send failed: {0}")]
    Send(#[from] quinn::SendDatagramError),
    #[error("strict constant-rate connection ended: {}", connection_failure(.0))]
    Connection(#[from] quinn::ConnectionError),
    #[error("strict constant-rate receiver observed no cell within {deadline:?}")]
    ReceiveTickMissing { deadline: Duration },
    #[error(
        "strict constant-rate receiver observed a cell ahead of the negotiated pacing envelope"
    )]
    ReceiveRateExceeded,
    #[error("strict constant-rate sender sent no cell for {ticks} ticks")]
    SendStalled { ticks: u64 },
}

impl StrictConstantRateRuntimeError {
    /// Stable metric label.
    pub(super) const fn reason(&self) -> &'static str {
        match self {
            Self::DatagramUnavailable | Self::Send(_) => "datagram_unavailable",
            Self::Protocol(ConstantRateError::RepairExhausted) => "repair_deadline",
            Self::Protocol(ConstantRateError::PathOverloaded) => "path_overloaded",
            Self::Protocol(_) => "protocol",
            Self::IncomingQueueUnavailable => "consumer_stopped",
            Self::Connection(
                quinn::ConnectionError::ApplicationClosed(_)
                | quinn::ConnectionError::LocallyClosed,
            ) => "closed",
            Self::Connection(_) => "connection_lost",
            Self::ReceiveTickMissing { .. } => "peer_silent",
            Self::ReceiveRateExceeded => "peer_too_fast",
            Self::SendStalled { .. } => "send_stalled",
        }
    }
}

pub(super) fn ensure_strict_datagram_available(
    connection: &Connection,
) -> Result<(), StrictConstantRateRuntimeError> {
    if connection
        .max_datagram_size()
        .is_none_or(|maximum| maximum < CONSTANT_RATE_CELL_BYTES)
    {
        return Err(StrictConstantRateRuntimeError::DatagramUnavailable);
    }
    Ok(())
}

pub(super) fn spawn_strict_constant_rate_transport(
    connection: Connection,
    spec: ConstantRateProfileSpec,
    metrics: Arc<Metrics>,
    record_layer: &RecordLayer,
) -> Result<(JoinHandle<()>, StrictMuxTransport), StrictConstantRateRuntimeError> {
    ensure_strict_datagram_available(&connection)?;
    let (sealer, opener) = constant_rate_codec(record_layer)?;
    let maximum_lanes = usize::from(spec.lane_cap.max(1));
    let tick = milliseconds_to_duration(spec.tick_millis);
    let now = TokioInstant::now();
    let (mut sender, outbound) = StrictDatagramSender::new(maximum_lanes, tick, sealer, now);
    let (mut receiver, inbound) = StrictDatagramReceiver::new(opener, maximum_lanes, tick, now);
    let task = tokio::spawn(async move {
        let result = supervise_strict_datagrams(
            &connection,
            sender.run(&connection, &metrics),
            receiver.run(&connection),
        )
        .await;
        if let Err(error) = result {
            metrics.record_constant_rate_closure(error.reason());
            if error.reason() == "closed" {
                debug!(%error, "strict constant-rate transport ended");
            } else {
                warn!(%error, "strict constant-rate transport failed closed");
            }
        }
    });
    Ok((
        task,
        StrictMuxTransport {
            outbound,
            inbound,
            maximum_lanes,
        },
    ))
}

pub(super) async fn supervise_strict_datagrams(
    connection: &Connection,
    send: impl std::future::Future<Output = Result<(), StrictConstantRateRuntimeError>>,
    receive: impl std::future::Future<Output = Result<(), StrictConstantRateRuntimeError>>,
) -> Result<(), StrictConstantRateRuntimeError> {
    let result = tokio::select! {
        result = send => result,
        result = receive => result,
    };
    connection.close(
        VarInt::from_u32(STRICT_CONSTANT_RATE_CLOSE_CODE),
        b"strict constant-rate transport failure",
    );
    result
}

/// Assigns the current time to a slot of the fixed schedule.
#[derive(Debug, Clone, Copy)]
pub(super) struct SlotClock {
    tick: Duration,
    next: TokioInstant,
}

impl SlotClock {
    pub(super) const fn new(tick: Duration, first: TokioInstant) -> Self {
        Self { tick, next: first }
    }

    pub(super) const fn next_slot(&self) -> TokioInstant {
        self.next
    }

    /// Claim the slot that contains `now` and count the slots that passed
    /// unused. No slot can be claimed twice.
    pub(super) fn claim(&mut self, now: TokioInstant) -> u32 {
        let late = now.saturating_duration_since(self.next).as_nanos();
        let missed = u32::try_from(late / self.tick.as_nanos()).unwrap_or(u32::MAX);
        self.next += self.tick.saturating_mul(missed.saturating_add(1));
        missed
    }
}

/// How the sender used one slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Slot {
    Sent(TickKind),
    /// The previous cell still waits inside Quinn.
    Blocked,
}

pub(super) struct StrictDatagramSender {
    scheduler: AuthenticatedFixedRateScheduler,
    sealer: ConstantRateSealer,
    queue: mpsc::UnboundedReceiver<MuxFrame>,
    room: Arc<[Semaphore; 3]>,
    /// Places of each class held by frames in the scheduler.
    held: [usize; 3],
    clock: SlotClock,
    silent_ticks: u64,
}

impl StrictDatagramSender {
    pub(super) fn new(
        lanes: usize,
        tick: Duration,
        sealer: ConstantRateSealer,
        first_slot: TokioInstant,
    ) -> (Self, StrictOutbound) {
        let (frames, queue) = mpsc::unbounded_channel();
        let room = Arc::new(std::array::from_fn(|_| Semaphore::new(CLASS_QUEUE_FRAMES)));
        let sender = Self {
            scheduler: AuthenticatedFixedRateScheduler::new(CLASS_QUEUE_FRAMES, lanes),
            sealer,
            queue,
            room: Arc::clone(&room),
            held: [0; 3],
            clock: SlotClock::new(tick, first_slot),
            silent_ticks: 0,
        };
        (
            sender,
            StrictOutbound {
                queue: frames,
                room,
            },
        )
    }

    /// Move every waiting frame into the scheduler. The places bound them.
    fn collect(&mut self) -> Result<(), ConstantRateError> {
        while let Ok(frame) = self.queue.try_recv() {
            if !frame.flags.is_reset() {
                self.held[frame.class as usize] += 1;
            }
            self.scheduler.enqueue(frame)?;
        }
        Ok(())
    }

    /// Return the places of frames that were sent or abandoned.
    fn release_room(&mut self) {
        let depths = self.scheduler.queue_depths();
        let queued = [depths.control, depths.interactive, depths.bulk];
        for ((room, held), queued) in self.room.iter().zip(&mut self.held).zip(queued) {
            room.add_permits(*held - queued);
            *held = queued;
        }
    }

    /// Seal the cell of the current slot.
    pub(super) fn seal(&mut self) -> Result<(WireCell, TickKind), ConstantRateError> {
        self.collect()?;
        let sealed = self
            .sealer
            .seal_tick(|credit| self.scheduler.next_frame(credit))?;
        self.release_room();
        Ok(sealed)
    }

    /// Use the slot that contains `now`.
    pub(super) fn send_slot(
        &mut self,
        connection: &Connection,
        metrics: &Metrics,
        now: TokioInstant,
    ) -> Result<Slot, StrictConstantRateRuntimeError> {
        let missed = u64::from(self.clock.claim(now));
        metrics.record_constant_rate_late_slots(missed);
        self.silent_ticks += missed;
        ensure_strict_datagram_available(connection)?;
        let blocked = connection.datagram_send_buffer_space() + CONSTANT_RATE_CELL_BYTES
            <= QUIC_DATAGRAM_BUFFER_BYTES_V1;
        if blocked {
            metrics.record_constant_rate_blocked_slot();
            self.silent_ticks += 1;
        }
        // The peer gives up at the same point, so the circuit is lost.
        if self.silent_ticks >= u64::from(STRICT_CONSTANT_RATE_RECEIVE_GRACE_TICKS) {
            return Err(StrictConstantRateRuntimeError::SendStalled {
                ticks: self.silent_ticks,
            });
        }
        if blocked {
            return Ok(Slot::Blocked);
        }
        let (cell, kind) = self.seal()?;
        connection.send_datagram(Bytes::copy_from_slice(&cell.encode()))?;
        self.silent_ticks = 0;
        metrics.record_constant_rate_cell(kind);
        Ok(Slot::Sent(kind))
    }

    async fn run(
        &mut self,
        connection: &Connection,
        metrics: &Metrics,
    ) -> Result<(), StrictConstantRateRuntimeError> {
        loop {
            tokio::time::sleep_until(self.clock.next_slot()).await;
            self.send_slot(connection, metrics, TokioInstant::now())?;
        }
    }
}

impl Drop for StrictDatagramSender {
    /// Fail the producers that wait for room, since no slot will free any.
    fn drop(&mut self) {
        self.room.iter().for_each(Semaphore::close);
    }
}

pub(super) struct StrictDatagramReceiver {
    opener: ConstantRateOpener,
    lifecycle: MuxLifecycle,
    pacing: ConstantRateReceivePacer,
    inbound: mpsc::Sender<Delivery>,
    first_cell_at: Option<TokioInstant>,
    expires: TokioInstant,
    deadline: Duration,
}

impl StrictDatagramReceiver {
    pub(super) fn new(
        opener: ConstantRateOpener,
        maximum_lanes: usize,
        tick: Duration,
        now: TokioInstant,
    ) -> (Self, mpsc::Receiver<Delivery>) {
        let deadline = tick.saturating_mul(STRICT_CONSTANT_RATE_RECEIVE_GRACE_TICKS);
        // The codec never releases more than this beyond what the consumers
        // have dropped, so a live consumer always has room.
        let (inbound, deliveries) =
            mpsc::channel(CONSTANT_RATE_DELIVERY_WINDOW + CONSTANT_RATE_RESET_ALLOWANCE);
        let receiver = Self {
            opener,
            lifecycle: MuxLifecycle::new(maximum_lanes),
            pacing: ConstantRateReceivePacer::new(tick).expect("strict profile tick is non-zero"),
            inbound,
            first_cell_at: None,
            expires: now + deadline,
            deadline,
        };
        (receiver, deliveries)
    }

    // The supervisor closes both directions on any error. No asynchronous
    // suspension separates authentication, lane validation and queue admission.
    pub(super) fn receive(
        &mut self,
        datagram: &[u8],
        arrived_at: TokioInstant,
    ) -> Result<(), StrictConstantRateRuntimeError> {
        // timeout_at can return an already-ready datagram when the reactor
        // resumes after the deadline. A backlog must not revive a silent peer.
        if arrived_at >= self.expires {
            return Err(StrictConstantRateRuntimeError::ReceiveTickMissing {
                deadline: self.deadline,
            });
        }
        let first_cell_at = *self.first_cell_at.get_or_insert(arrived_at);
        if !self
            .pacing
            .admit(arrived_at.saturating_duration_since(first_cell_at))
        {
            return Err(StrictConstantRateRuntimeError::ReceiveRateExceeded);
        }
        let ready = match self.opener.open(datagram) {
            Err(ConstantRateError::Replay) => return Ok(()),
            other => other?,
        };
        self.expires = arrived_at + self.deadline;
        if ready.is_empty() {
            return Ok(());
        }
        // A repair may release an entire window. Check every transition and
        // reserve all queue slots before making its first byte visible.
        for delivery in &ready {
            self.lifecycle.accept(&delivery.frame)?;
        }
        let permits = self
            .inbound
            .try_reserve_many(ready.len())
            .map_err(|_| StrictConstantRateRuntimeError::IncomingQueueUnavailable)?;
        for (permit, delivery) in permits.zip(ready) {
            permit.send(delivery);
        }
        Ok(())
    }

    async fn run(&mut self, connection: &Connection) -> Result<(), StrictConstantRateRuntimeError> {
        loop {
            let datagram = tokio::time::timeout_at(self.expires, connection.read_datagram())
                .await
                .map_err(|_| StrictConstantRateRuntimeError::ReceiveTickMissing {
                    deadline: self.deadline,
                })??;
            self.receive(&datagram, TokioInstant::now())?;
        }
    }
}

#[cfg(test)]
pub(super) mod tests;
