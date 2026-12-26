//! Logical core-profile slots drive the relay's own sender and receiver, so no
//! assertion here depends on the speed of the host.

use super::*;
use futures_util::FutureExt as _;
use iroha_crypto::{SessionKey, soranet::constant_rate::SendCredit};
use std::collections::VecDeque;

pub(in crate::runtime) mod quic;

const TICK: Duration = Duration::from_millis(5);
const LANES: usize = 12;
/// Slots from a loss to its repair on a link without delay: six later records
/// pass it, the report travels back, and the next slot repeats it.
const REPAIR_SLOTS: u32 = 8;
const LANE_FRAMES: u8 = 48;
const CLASSES: [(MuxChannel, AuthenticatedCellClass, u8); 3] = [
    (MuxChannel::Measurement, AuthenticatedCellClass::Control, 1),
    (MuxChannel::Vpn, AuthenticatedCellClass::Interactive, 2),
    (MuxChannel::Application, AuthenticatedCellClass::Bulk, 3),
];
type Cell = [u8; CONSTANT_RATE_CELL_BYTES];

fn frame(
    (channel, class, lane): (MuxChannel, AuthenticatedCellClass, u8),
    flags: u8,
    payload: &[u8],
) -> MuxFrame {
    let flags = MuxFlags::new(flags).unwrap();
    MuxFrame::new(channel, class, lane.into(), flags, payload.to_vec()).unwrap()
}

/// A complete lane whose payload names its source, lane and position.
fn lane(source: u8, at: (MuxChannel, AuthenticatedCellClass, u8)) -> VecDeque<MuxFrame> {
    (0..LANE_FRAMES)
        .map(|index| {
            let mut payload = vec![source; CONSTANT_RATE_MAX_PAYLOAD_BYTES];
            payload[1..3].copy_from_slice(&[at.2, index]);
            let flags = match index {
                0 => MuxFlags::OPEN,
                _ if index + 1 == LANE_FRAMES => MuxFlags::FIN,
                _ => 0,
            };
            frame(at, flags, &payload)
        })
        .collect()
}

/// The order in which an undisturbed schedule sends three full lanes.
fn undisturbed(source: u8) -> Vec<MuxFrame> {
    let mut scheduler = AuthenticatedFixedRateScheduler::new(LANE_FRAMES.into(), LANES);
    for at in CLASSES {
        for frame in lane(source, at) {
            scheduler.enqueue(frame).unwrap();
        }
    }
    (0..3 * LANE_FRAMES)
        .map(|_| scheduler.next_frame(SendCredit::Any))
        .collect()
}

struct Peer {
    sender: StrictDatagramSender,
    outbound: StrictOutbound,
    receiver: StrictDatagramReceiver,
    inbound: mpsc::Receiver<Delivery>,
    /// Frames that producers hold back until the schedule has room.
    backlog: [VecDeque<MuxFrame>; 3],
    delivered: Vec<MuxFrame>,
    repairs: Vec<u32>,
}

impl Peer {
    fn new(endpoint: RecordEndpoint, key: u8, now: TokioInstant) -> Self {
        let records = RecordLayer::new(SessionKey::new(vec![key; 32]), endpoint).unwrap();
        Self::with_records(&records, now)
    }

    fn with_records(records: &RecordLayer, now: TokioInstant) -> Self {
        let (sealer, opener) = constant_rate_codec(records).unwrap();
        let (sender, outbound) = StrictDatagramSender::new(LANES, TICK, sealer, now);
        let (receiver, inbound) = StrictDatagramReceiver::new(opener, LANES, TICK, now);
        Self {
            sender,
            outbound,
            receiver,
            inbound,
            backlog: Default::default(),
            delivered: Vec::new(),
            repairs: Vec::new(),
        }
    }

    fn fill(&mut self, source: u8) {
        self.backlog = CLASSES.map(|at| lane(source, at));
    }

    /// Hand over as many frames as the schedule has room for.
    fn offer(&mut self) {
        for waiting in &mut self.backlog {
            while let Some(next) = waiting.front()
                && let Some(room) = self.outbound.reserve(next.class).now_or_never()
            {
                room.unwrap().send(waiting.pop_front().unwrap());
            }
        }
    }

    fn send(&mut self, slot: u32) -> (Cell, TickKind) {
        self.offer();
        let (cell, kind) = self.sender.seal().unwrap();
        let bytes = cell.encode();
        assert_eq!(&bytes[8..16], &u64::from(slot).to_be_bytes());
        if kind == TickKind::Repair {
            self.repairs.push(slot);
        }
        (bytes, kind)
    }

    fn receive(&mut self, cell: &Cell, now: TokioInstant) {
        self.receiver.receive(cell, now).unwrap();
        while let Ok(delivery) = self.inbound.try_recv() {
            self.delivered.push(delivery.frame);
        }
    }

    fn check_complete(&self, source: u8) {
        assert_eq!(self.delivered, undisturbed(source));
        assert_eq!(self.receiver.lifecycle.open_lanes(), 0);
    }
}

/// One direction of a link. Releases the second cell before the first, loses a
/// burst and the first repair, and substitutes two replays for fresh cells.
/// The replay at 85 is inside the receipt bitmap, the one at 86 is long stale.
struct Link {
    burst: std::ops::Range<u32>,
    first: Option<Cell>,
    replay: Option<Cell>,
    repair_lost: bool,
    /// Payload cells that never arrived.
    lost: usize,
}

impl Link {
    fn new(burst: std::ops::Range<u32>) -> Self {
        Self {
            burst,
            first: None,
            replay: None,
            repair_lost: false,
            lost: 0,
        }
    }

    fn deliver(
        &mut self,
        peer: &mut Peer,
        (cell, kind): (Cell, TickKind),
        slot: u32,
        now: TokioInstant,
    ) {
        let first_repair = kind == TickKind::Repair && !self.repair_lost;
        match slot {
            0 => self.first = Some(cell),
            1 => {
                peer.receive(&cell, now);
                peer.receive(self.first.as_ref().unwrap(), now);
            }
            85 | 86 => {
                self.lost += usize::from(kind != TickKind::Cover);
                let saved = if slot == 85 {
                    &self.replay
                } else {
                    &self.first
                };
                let deadline = peer.receiver.expires;
                peer.receive(&saved.unwrap(), now);
                assert_eq!(
                    peer.receiver.expires, deadline,
                    "a replay proves no progress"
                );
            }
            _ if self.burst.contains(&slot) || first_repair => {
                self.repair_lost |= first_repair;
                self.lost += usize::from(kind != TickKind::Cover);
            }
            _ => {
                if slot == 40 {
                    self.replay = Some(cell);
                }
                peer.receive(&cell, now);
            }
        }
    }
}

#[test]
fn duplex_repairs_every_loss_exactly_once_despite_lost_reports() {
    let epoch = TokioInstant::now();
    for burst in 1..=6 {
        let mut client = Peer::new(RecordEndpoint::Client, burst as u8, epoch);
        let mut relay = Peer::new(RecordEndpoint::Relay, burst as u8, epoch);
        client.fill(1);
        relay.fill(2);
        let mut forward = Link::new(2..2 + burst);
        let mut reverse = Link::new(11..11 + (7 - burst));
        for slot in 0..200 {
            // Both cells are sealed before either arrives, so a report cannot
            // reach the sender within the same slot.
            let up = client.send(slot);
            let down = relay.send(slot);
            let now = epoch + TICK * slot;
            forward.deliver(&mut relay, up, slot, now);
            reverse.deliver(&mut client, down, slot, now);
        }
        relay.check_complete(1);
        client.check_complete(2);
        assert_eq!(client.repairs[0], 2 + REPAIR_SLOTS);
        assert_eq!(client.repairs.len(), forward.lost, "burst {burst}");
        assert_eq!(relay.repairs.len(), reverse.lost, "burst {burst}");
        let last = client.repairs.iter().chain(&relay.repairs).max().unwrap();
        assert!(*last < 180, "the last slots only carry cover");
    }
}

#[test]
fn a_transition_that_never_arrives_ends_the_circuit() {
    let epoch = TokioInstant::now();
    let mut client = Peer::new(RecordEndpoint::Client, 0xb1, epoch);
    let mut relay = Peer::new(RecordEndpoint::Relay, 0xb1, epoch);
    client.fill(1);
    relay.fill(2);
    let mut slot = 0;
    let error = loop {
        client.offer();
        let (up, kind) = match client.sender.seal() {
            Ok((cell, kind)) => (cell.encode(), kind),
            Err(error) => break error,
        };
        let (down, _) = relay.send(slot);
        let now = epoch + TICK * slot;
        // Every other lost cell is repaired, but never the first one.
        if slot != 0 && kind != TickKind::Repair {
            relay.receive(&up, now);
        }
        client.receive(&down, now);
        slot += 1;
    };
    assert_eq!(error, ConstantRateError::RepairExhausted);
    assert!(slot > 2 * STRICT_CONSTANT_RATE_RECEIVE_GRACE_TICKS);
    assert!(
        relay.delivered.is_empty(),
        "nothing after the gap is visible"
    );
    client.check_complete(2);
    let sent = 3 * usize::from(LANE_FRAMES)
        - client.backlog.iter().map(VecDeque::len).sum::<usize>()
        - client.sender.scheduler.queue_depths().total();
    assert_eq!(sent, CONSTANT_RATE_DELIVERY_WINDOW);
}

/// The peer starts its schedule before the relay has finished the handshake, and a path delays
/// its first cells more than the later ones.
#[test]
fn a_late_first_cell_does_not_end_the_circuit() {
    let epoch = TokioInstant::now();
    let mut client = Peer::new(RecordEndpoint::Client, 0xc7, epoch);
    let mut relay = Peer::new(RecordEndpoint::Relay, 0xc7, epoch);
    client.fill(1);
    let late = 12;
    for slot in 0..3 * STRICT_CONSTANT_RATE_RECEIVE_GRACE_TICKS {
        let (up, _) = client.send(slot);
        relay.receive(&up, epoch + TICK * slot.max(late));
        let (down, _) = relay.send(slot);
        client.receive(&down, epoch + TICK * slot);
    }
    relay.check_complete(1);
    assert!(client.repairs.is_empty());
}

#[test]
fn sparse_arrivals_bank_no_more_than_the_silence_deadline() {
    let epoch = TokioInstant::now();
    let mut client = Peer::new(RecordEndpoint::Client, 71, epoch);
    let mut relay = Peer::new(RecordEndpoint::Relay, 71, epoch);
    for slot in 0..80 {
        let (cell, _) = client.send(slot);
        relay.receive(&cell, epoch + TICK * (7 * slot));
    }
    let now = epoch + TICK * 560;
    let (first, _) = client.send(80);
    relay.receive(&first, now);
    // Replays also pay for opening a record. They cannot refresh the deadline
    // or leave the whole allowance for fresh records.
    let expires = relay.receiver.expires;
    for _ in 0..4 {
        relay.receive(&first, now);
    }
    let banked = STRICT_CONSTANT_RATE_RECEIVE_GRACE_TICKS + 2;
    for slot in 81..81 + banked - 5 {
        relay.receive(&client.send(slot).0, now);
    }
    client.fill(1);
    let (excess, _) = client.send(81 + banked - 5);
    assert!(matches!(
        relay
            .receiver
            .receive(&excess, now + TICK - Duration::from_nanos(1)),
        Err(StrictConstantRateRuntimeError::ReceiveRateExceeded)
    ));
    assert_eq!(relay.receiver.expires, expires);
    assert!(relay.delivered.is_empty() && relay.inbound.is_empty());
}

#[test]
fn a_ready_datagram_cannot_revive_a_replayed_or_silent_stream() {
    const GRACE: u32 = STRICT_CONSTANT_RATE_RECEIVE_GRACE_TICKS;
    let epoch = TokioInstant::now();
    for (arrival, alive) in [(GRACE - 1, true), (GRACE, false), (GRACE + 1, false)] {
        let mut client = Peer::new(RecordEndpoint::Client, 9, epoch);
        let mut relay = Peer::new(RecordEndpoint::Relay, 9, epoch);
        let (first, _) = client.send(0);
        relay.receive(&first, epoch);
        for slot in [1, 5, GRACE / 2] {
            relay.receive(&first, epoch + TICK * slot);
        }
        client.fill(1);
        let (fresh, _) = client.send(1);
        let received = relay.receiver.receive(&fresh, epoch + TICK * arrival);
        assert_eq!(received.is_ok(), alive, "{arrival}");
        assert_eq!(relay.inbound.is_empty(), !alive);
        if let Err(error) = received {
            assert_eq!(error.reason(), "peer_silent");
        }
    }
}

#[test]
fn a_released_gap_is_checked_as_a_whole_before_any_handoff() {
    let epoch = TokioInstant::now();
    for (second, reason) in [
        (MuxFlags::OPEN, "protocol"),
        (MuxFlags::FIN, "consumer_stopped"),
    ] {
        let mut client = Peer::new(RecordEndpoint::Client, 0xe1, epoch);
        let mut relay = Peer::new(RecordEndpoint::Relay, 0xe1, epoch);
        let (short, mut inbound) = mpsc::channel(1);
        relay.receiver.inbound = short;
        let mut seal = |flags| {
            let frame = frame(CLASSES[2], flags, &[7]);
            let (cell, _) = client.sender.sealer.seal_tick(|_| frame).unwrap();
            cell.encode()
        };
        let open = seal(MuxFlags::OPEN);
        let later = seal(second);
        relay.receiver.receive(&later, epoch).unwrap();
        let error = relay.receiver.receive(&open, epoch + TICK).unwrap_err();
        assert_eq!(error.reason(), reason);
        assert!(inbound.try_recv().is_err());
    }
}

#[test]
fn a_late_clock_skips_whole_slots_and_never_reuses_one() {
    let start = TokioInstant::now();
    let mut clock = SlotClock::new(TICK, start);
    let at = |micros| start + Duration::from_micros(micros);
    for (now, missed, next) in [
        (0, 0, 5_000),
        (5_900, 0, 10_000),
        (14_999, 0, 15_000),
        (20_000, 1, 25_000),
        (47_000, 4, 50_000),
        // A clock that wakes early still consumes the slot it waited for.
        (49_000, 0, 55_000),
    ] {
        assert_eq!(clock.claim(at(now)), missed, "{now}");
        assert_eq!(clock.next, at(next), "{now}");
    }
}

#[test]
fn a_full_class_waits_alone_and_reset_never_waits() {
    let mut peer = Peer::new(RecordEndpoint::Client, 5, TokioInstant::now());
    peer.fill(1);
    peer.offer();
    let bulk = AuthenticatedCellClass::Bulk;
    for (_, class, _) in CLASSES {
        assert!(peer.outbound.reserve(class).now_or_never().is_none());
    }
    // Resetting the bulk lane frees its places with the next slot.
    let mut reset = frame(CLASSES[2], MuxFlags::RESET, b"");
    peer.outbound.reset(reset.clone());
    peer.sender.collect().unwrap();
    reset.flags = MuxFlags::new(MuxFlags::OPEN | MuxFlags::RESET).unwrap();
    assert_eq!(
        peer.sender.scheduler.next_frame(SendCredit::ResetOnly),
        reset
    );
    peer.sender.release_room();
    let rooms: Vec<_> = (0..CLASS_QUEUE_FRAMES)
        .map(|_| peer.outbound.reserve(bulk).now_or_never().unwrap().unwrap())
        .collect();
    assert!(peer.outbound.reserve(bulk).now_or_never().is_none());
    // Room that is not used goes back.
    drop(rooms);
    assert!(peer.outbound.reserve(bulk).now_or_never().is_some());
}

#[tokio::test]
async fn producers_fail_once_the_schedule_is_gone() {
    let mut peer = Peer::new(RecordEndpoint::Client, 6, TokioInstant::now());
    peer.fill(1);
    peer.offer();
    let outbound = peer.outbound.clone();
    let waiting = tokio::spawn(async move {
        outbound
            .reserve(AuthenticatedCellClass::Control)
            .await
            .is_err()
    });
    tokio::task::yield_now().await;
    drop(peer);
    assert!(waiting.await.unwrap());
}

#[test]
fn text_that_the_peer_chooses_for_its_close_is_not_part_of_the_error() {
    let ended = quinn::ConnectionError::ApplicationClosed(quinn::ApplicationClose {
        error_code: 7u32.into(),
        reason: Bytes::from_static(b"text of the client"),
    });
    assert!(ended.to_string().contains("text of the client"));
    let error = StrictConstantRateRuntimeError::from(ended);
    assert_eq!(error.reason(), "closed");
    assert_eq!(
        error.to_string(),
        "strict constant-rate connection ended: closed by the client (code 7)"
    );
}

#[test]
fn every_profile_can_reset_all_of_its_lanes() {
    for name in ["core", "home", "null"] {
        let profile = crate::constant_rate::profile_by_name(name).unwrap();
        assert!(usize::from(profile.lane_cap) <= CONSTANT_RATE_RESET_ALLOWANCE);
    }
    let core = crate::constant_rate::profile_by_name("core").unwrap();
    assert_eq!(usize::from(core.lane_cap), LANES);
    assert_eq!(milliseconds_to_duration(core.tick_millis), TICK);
}
