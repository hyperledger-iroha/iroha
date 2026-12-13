//! Logical core-profile slots exercise the relay's actual receiver without wall-clock sleeps.

use super::*;
use iroha_crypto::SessionKey;

mod quic;

const TICK: Duration = Duration::from_millis(5);
const REPAIR_TICKS: u32 = 48;
type Cell = [u8; CONSTANT_RATE_CELL_BYTES];

struct Peer {
    sender: StrictDatagramSender,
    receiver: StrictDatagramReceiver,
    inbound: mpsc::Receiver<MuxFrame>,
    sent: Vec<MuxFrame>,
    delivered: Vec<MuxFrame>,
    repairs: Vec<u32>,
}

impl Peer {
    fn new(endpoint: RecordEndpoint, key: u8, now: TokioInstant) -> Self {
        let records = RecordLayer::new(SessionKey::new(vec![key; 32]), endpoint).unwrap();
        Self::with_records(&records, now)
    }

    fn with_records(records: &RecordLayer, now: TokioInstant) -> Self {
        let core = crate::constant_rate::profile_by_name("core").unwrap();
        assert_eq!(milliseconds_to_duration(core.tick_millis), TICK);
        let lanes = usize::from(core.lane_cap);
        let capacity = lanes * 4;
        let (sender, opener) = constant_rate_codec(records).unwrap();
        let (tx, inbound) = mpsc::channel(capacity + CONSTANT_RATE_DELIVERY_WINDOW);
        Self {
            sender: StrictDatagramSender::new(core, sender),
            receiver: StrictDatagramReceiver::new(
                opener,
                tx,
                lanes,
                TICK,
                strict_constant_rate_receive_deadline(TICK),
                now,
            ),
            inbound,
            sent: Vec::new(),
            delivered: Vec::new(),
            repairs: Vec::new(),
        }
    }

    // Fill all three scheduler classes. Every payload identifies its source,
    // logical lane and index even when both sides simultaneously start a lane.
    fn fill(&mut self, source: u8) {
        Self::populate(&mut self.sender.scheduler, source);
    }

    fn populate(scheduler: &mut AuthenticatedFixedRateScheduler, source: u8) {
        for (channel, class, lane) in [
            (MuxChannel::Measurement, AuthenticatedCellClass::Control, 1),
            (MuxChannel::Vpn, AuthenticatedCellClass::Interactive, 2),
            (MuxChannel::Application, AuthenticatedCellClass::Bulk, 3),
        ] {
            for index in 0..48 {
                let flags = match index {
                    0 => MuxFlags::OPEN,
                    47 => MuxFlags::FIN,
                    _ => 0,
                };
                let mut payload = vec![source; CONSTANT_RATE_MAX_PAYLOAD_BYTES];
                payload[1] = lane;
                payload[2] = index;
                scheduler
                    .enqueue(
                        MuxFrame::new(
                            channel,
                            class,
                            u64::from(lane),
                            MuxFlags::new(flags).unwrap(),
                            payload,
                        )
                        .unwrap(),
                    )
                    .unwrap();
            }
        }
    }

    fn send(&mut self, slot: u32) -> Result<(Cell, TickKind), ConstantRateError> {
        let (cell, kind) = self.sender.sealer.seal_tick(|| {
            let next = self.sender.scheduler.next_frame();
            if next.channel != MuxChannel::Cover {
                self.sent.push(next.clone());
            }
            next
        })?;
        let bytes = cell.encode();
        assert_eq!(&bytes[8..16], &u64::from(slot).to_be_bytes());
        if kind == TickKind::Repair {
            self.repairs.push(slot);
        }
        Ok((bytes, kind))
    }

    fn receive(&mut self, cell: &Cell, now: TokioInstant) {
        self.receiver.receive(cell, now).unwrap();
        while let Ok(frame) = self.inbound.try_recv() {
            self.delivered.push(frame);
        }
    }

    fn check_delivery(&self, source: &Peer) {
        assert_eq!(self.delivered.len(), 3 * 48);
        assert_eq!(source.sender.scheduler.queue_depths().total(), 0);
        assert_eq!(self.delivered, source.sent);
        assert_eq!(self.receiver.lifecycle.open_lanes(), 0);
        for lane in 1..=3 {
            let indexes = self
                .delivered
                .iter()
                .filter(|frame| frame.lane_id == lane)
                .map(|frame| frame.payload[2]);
            assert!(indexes.eq(0..48));
        }
    }
}

// A single direction of the link. Release the second slot before the first,
// lose a burst and its oldest repair, then substitute two replays for cover.
// The repeated record at 85 is still inside the bitmap, the one at 86 is stale.
#[derive(Default)]
struct Link {
    first: Option<Cell>,
    replay: Option<Cell>,
}

impl Link {
    fn deliver(
        &mut self,
        peer: &mut Peer,
        cell: Cell,
        slot: u32,
        now: TokioInstant,
        lost: std::ops::Range<u32>,
    ) {
        match slot {
            0 => self.first = Some(cell),
            1 => {
                peer.receive(&cell, now);
                peer.receive(self.first.as_ref().unwrap(), now);
            }
            40 => {
                self.replay = Some(cell);
                peer.receive(&cell, now);
            }
            85 | 86 => {
                let saved = if slot == 85 {
                    self.replay.take()
                } else {
                    self.first.take()
                };
                let deadline = peer.receiver.expires;
                peer.receive(&saved.unwrap(), now);
                assert_eq!(peer.receiver.expires, deadline);
            }
            _ if lost.contains(&slot) || slot == lost.start + REPAIR_TICKS => {}
            _ => peer.receive(&cell, now),
        }
    }
}

#[test]
fn strict_duplex_core_repairs_bursts_reordering_and_lost_payload_acks() {
    let epoch = TokioInstant::now();
    for burst in 1..=6 {
        let other_burst = 7 - burst;
        let mut client = Peer::new(RecordEndpoint::Client, burst as u8, epoch);
        let mut relay = Peer::new(RecordEndpoint::Relay, burst as u8, epoch);
        client.fill(1);
        relay.fill(2);
        let mut forward = Link::default();
        let mut reverse = Link::default();
        for slot in 0..320 {
            // Both records are sealed before either endpoint consumes this
            // slot, so an ACK cannot reach the sender on the same tick.
            let (up, up_kind) = client.send(slot).unwrap();
            let (down, down_kind) = relay.send(slot).unwrap();
            let now = epoch + TICK * slot;
            if slot == 108 {
                // First ACK for the reverse repair is on new forward data.
                // Losing it must cause a further repair at 156.
                assert_eq!(up_kind, TickKind::Data);
            } else {
                forward.deliver(&mut relay, up, slot, now, 2..2 + burst);
            }
            if (99..=101).contains(&slot) {
                // Three successive ACKs on cover after the forward repair.
                assert_eq!(down_kind, TickKind::Cover);
            } else {
                reverse.deliver(&mut client, down, slot, now, 11..11 + other_burst);
            }
            if (1..98).contains(&slot) {
                assert_eq!(relay.delivered.len(), 2);
            }
            if (11..107).contains(&slot) {
                assert_eq!(client.delivered.len(), 11);
            }
            if slot == 98 && burst == 1 {
                assert_eq!(relay.delivered.len(), 2 + CONSTANT_RATE_DELIVERY_WINDOW);
            }
            if slot == 107 && other_burst == 1 {
                assert_eq!(client.delivered.len(), 11 + CONSTANT_RATE_DELIVERY_WINDOW);
            }
            if matches!(slot, 85 | 86 | 280..=319) {
                assert_eq!((up_kind, down_kind), (TickKind::Cover, TickKind::Cover));
            }
        }
        assert_eq!(&client.repairs[..2], &[50, 98]);
        assert_eq!(&relay.repairs[..2], &[59, 107]);
        assert_eq!(client.repairs.last(), Some(&156));
        assert_eq!(client.repairs.len(), burst as usize + 2);
        assert_eq!(relay.repairs.len(), other_burst as usize + 1);
        relay.check_delivery(&client);
        client.check_delivery(&relay);
    }
}

#[test]
fn strict_permanent_payload_loss_exhausts_repairs_despite_reverse_progress() {
    let epoch = TokioInstant::now();
    for (sender, recipient, key) in [
        (RecordEndpoint::Relay, RecordEndpoint::Client, 0xb1),
        (RecordEndpoint::Client, RecordEndpoint::Relay, 0xb2),
    ] {
        let mut a = Peer::new(sender, key, epoch);
        let mut b = Peer::new(recipient, key, epoch);
        a.fill(1);
        b.fill(2);
        for slot in 0..240 {
            let (up, kind) = a.send(slot).unwrap();
            let (down, _) = b.send(slot).unwrap();
            let now = epoch + TICK * slot;
            if slot != 0 && kind != TickKind::Repair {
                b.receive(&up, now);
            }
            a.receive(&down, now);
            assert!(b.delivered.is_empty());
            assert!(a.sent.len() <= CONSTANT_RATE_DELIVERY_WINDOW);
        }
        assert_eq!(a.repairs, [48, 96, 144, 192]);
        assert_eq!(a.sent.len(), CONSTANT_RATE_DELIVERY_WINDOW);
        assert_eq!(a.send(240), Err(ConstantRateError::RepairExhausted));
        assert_eq!(
            a.sender.scheduler.queue_depths().total(),
            144 - CONSTANT_RATE_DELIVERY_WINDOW
        );
        a.check_delivery(&b);
        assert!(b.repairs.is_empty());
    }
}

#[test]
fn strict_sparse_authenticated_arrivals_cannot_bank_a_larger_burst() {
    let epoch = TokioInstant::now();
    let mut client = Peer::new(RecordEndpoint::Client, 71, epoch);
    let mut relay = Peer::new(RecordEndpoint::Relay, 71, epoch);
    for i in 0..80 {
        let (cell, _) = client.send(i).unwrap();
        relay.receive(&cell, epoch + TICK * (7 * i));
    }
    let now = epoch + TICK * 560;
    let (first, _) = client.send(80).unwrap();
    relay.receive(&first, now);
    // Replays also pay for opening a record. They cannot refresh the
    // deadline or leave the entire burst allowance for fresh records.
    let expires = relay.receiver.expires;
    for _ in 0..4 {
        relay.receive(&first, now);
    }
    for i in 81..86 {
        relay.receive(&client.send(i).unwrap().0, now);
    }
    client.fill(1);
    let (eleventh, _) = client.send(86).unwrap();
    assert!(matches!(
        relay
            .receiver
            .receive(&eleventh, now + TICK - Duration::from_nanos(1)),
        Err(StrictConstantRateRuntimeError::ReceiveRateExceeded)
    ));
    assert_eq!(relay.receiver.expires, expires);
    assert!(relay.inbound.is_empty());
    assert!(relay.delivered.is_empty());
}

#[test]
fn strict_ready_datagram_cannot_revive_a_replayed_or_silent_stream() {
    let epoch = TokioInstant::now();
    for delay in [8, 9] {
        let mut client = Peer::new(RecordEndpoint::Client, delay as u8, epoch);
        let mut relay = Peer::new(RecordEndpoint::Relay, delay as u8, epoch);
        let (first, _) = client.send(0).unwrap();
        relay.receive(&first, epoch);
        for slot in 1..8 {
            client.send(slot).unwrap();
            relay.receive(&first, epoch + TICK * slot);
        }
        client.fill(1);
        let (fresh, _) = client.send(8).unwrap();
        assert!(matches!(
            relay.receiver.receive(&fresh, epoch + TICK * delay),
            Err(StrictConstantRateRuntimeError::ReceiveTickMissing { deadline })
                if deadline == Duration::from_millis(40)
        ));
        assert!(relay.inbound.is_empty());
    }
}

#[test]
fn strict_gap_release_checks_whole_batch_before_handoff() {
    let epoch = TokioInstant::now();
    for invalid in [false, true] {
        let key = if invalid { 0xe1 } else { 0xe2 };
        let mut client = Peer::new(RecordEndpoint::Client, key, epoch);
        let mut relay = Peer::new(RecordEndpoint::Relay, key, epoch);
        let (tx, mut inbound) = mpsc::channel(if invalid { 2 } else { 1 });
        relay.receiver.inbound = tx;
        let mut seal = |flags| {
            let frame = MuxFrame::new(
                MuxChannel::Application,
                AuthenticatedCellClass::Bulk,
                1,
                MuxFlags::new(flags).unwrap(),
                vec![7],
            )
            .unwrap();
            client.sender.sealer.seal_tick(|| frame).unwrap().0.encode()
        };
        let open = seal(MuxFlags::OPEN);
        let later = seal(if invalid {
            MuxFlags::OPEN
        } else {
            MuxFlags::FIN
        });
        relay.receiver.receive(&later, epoch).unwrap();
        let error = relay.receiver.receive(&open, epoch + TICK).unwrap_err();
        if invalid {
            assert!(matches!(
                error,
                StrictConstantRateRuntimeError::Protocol(ConstantRateError::DuplicateOpen { .. })
            ));
        } else {
            assert!(matches!(
                error,
                StrictConstantRateRuntimeError::IncomingQueueUnavailable
            ));
        }
        assert!(matches!(
            inbound.try_recv(),
            Err(mpsc::error::TryRecvError::Empty)
        ));
    }
}
