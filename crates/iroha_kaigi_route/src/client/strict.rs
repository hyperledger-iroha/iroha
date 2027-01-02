//! A dedicated, single-lane strict Core circuit for loopback qualification.
//!
//! A member has one exit and never opens a second one. All records, including route control,
//! share that lane. Only the clock may send. The authenticated codec owns loss repair, credit,
//! and the cover cells that fill unused slots.
use super::RouteError;
use bytes::Bytes;
use iroha_crypto::soranet::{
    constant_rate::{
        CONSTANT_RATE_CELL_BYTES, CONSTANT_RATE_DELIVERY_WINDOW, CONSTANT_RATE_MAX_PAYLOAD_BYTES,
        CONSTANT_RATE_RESET_ALLOWANCE, CellClass, ConstantRateError, ConstantRateOpener,
        ConstantRateReceivePacer, ConstantRateSealer, Delivery, MuxChannel, MuxFlags, MuxFrame,
        MuxLifecycle, STRICT_CONSTANT_RATE_RECEIVE_GRACE_TICKS, SendCredit, codec,
    },
    record::RecordLayer,
};
use quinn::{Connection, TransportConfig};
use std::{io, time::Duration};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _, DuplexStream, ReadHalf, WriteHalf},
    sync::mpsc,
    task::JoinHandle,
    time::{Instant, sleep_until, timeout_at},
};

pub(super) const LANE: u64 = 1;
const TICK: Duration = Duration::from_millis(5);
const BUFFER: usize = 64 * CONSTANT_RATE_CELL_BYTES;
const DEADLINE: Duration = TICK.saturating_mul(STRICT_CONSTANT_RATE_RECEIVE_GRACE_TICKS);

pub(super) fn configure(transport: &mut TransportConfig) {
    transport
        .datagram_receive_buffer_size(Some(BUFFER))
        .datagram_send_buffer_size(BUFFER)
        .mtu_discovery_config(None)
        .enable_segmentation_offload(false);
}

pub(super) fn start(
    connection: Connection,
    records: &RecordLayer,
) -> Result<(DuplexStream, JoinHandle<()>), RouteError> {
    if connection
        .max_datagram_size()
        .is_none_or(|size| size < CONSTANT_RATE_CELL_BYTES)
    {
        return Err(RouteError::Protocol("the peer cannot carry strict cells"));
    }
    let (sealer, opener) =
        codec(records).map_err(|error| RouteError::Circuit(error.to_string()))?;
    let (io, bridge) = tokio::io::duplex(4 * CONSTANT_RATE_CELL_BYTES);
    let (source, sink) = tokio::io::split(bridge);
    let (out, queue) = mpsc::channel(4);
    let (incoming, deliveries) =
        mpsc::channel(CONSTANT_RATE_DELIVERY_WINDOW + CONSTANT_RATE_RESET_ALLOWANCE);
    let task = tokio::spawn(async move {
        tokio::select! {
            _ = connection.closed() => return,
            _ = read(source, out) => {},
            _ = send(&connection, sealer, queue) => {},
            _ = receive(&connection, opener, incoming) => {},
            _ = deliver(deliveries, sink) => {},
        }
        connection.close(0x53_4e_01u32.into(), b"strict transport ended");
    });
    Ok((io, task))
}

/// Backpressure can stall this producer without stalling the sender's clock.
async fn read(mut source: ReadHalf<DuplexStream>, out: mpsc::Sender<MuxFrame>) -> io::Result<()> {
    let mut flags = MuxFlags::OPEN;
    let mut buffer = [0; CONSTANT_RATE_MAX_PAYLOAD_BYTES];
    loop {
        let n = source.read(&mut buffer).await?;
        if n == 0 {
            flags |= MuxFlags::FIN;
        }
        let frame = MuxFlags::new(flags)
            .and_then(|flags| {
                MuxFrame::new(
                    MuxChannel::Exit,
                    CellClass::Bulk,
                    LANE,
                    flags,
                    buffer[..n].to_vec(),
                )
            })
            .map_err(io::Error::other)?;
        out.send(frame).await.map_err(io::Error::other)?;
        if n == 0 {
            // A FIN ends one direction. Keep sending cover, receipts and repairs.
            return std::future::pending().await;
        }
        flags = 0;
    }
}

fn claim_slot(next: &mut Instant, now: Instant) -> u32 {
    let late = now.saturating_duration_since(*next);
    let missed = u32::try_from(late.as_nanos() / TICK.as_nanos()).unwrap_or(u32::MAX);
    *next += TICK.saturating_mul(missed.saturating_add(1));
    missed
}

async fn send(
    connection: &Connection,
    mut sealer: ConstantRateSealer,
    mut queue: mpsc::Receiver<MuxFrame>,
) -> io::Result<()> {
    let mut next = Instant::now();
    let mut silent = 0u32;
    loop {
        sleep_until(next).await;
        let missed = claim_slot(&mut next, Instant::now());
        // Do not overwrite a queued DATAGRAM or make up skipped slots with a burst.
        let blocked = connection.datagram_send_buffer_space() + CONSTANT_RATE_CELL_BYTES <= BUFFER;
        silent = silent
            .saturating_add(missed)
            .saturating_add(u32::from(blocked));
        if silent >= STRICT_CONSTANT_RATE_RECEIVE_GRACE_TICKS {
            return Err(io::ErrorKind::TimedOut.into());
        }
        if blocked {
            continue;
        }
        let (cell, _) = sealer
            .seal_tick(|credit| {
                if credit == SendCredit::Any
                    && let Ok(frame) = queue.try_recv()
                {
                    return frame;
                }
                MuxFrame::cover()
            })
            .map_err(io::Error::other)?;
        connection
            .send_datagram(Bytes::copy_from_slice(&cell.encode()))
            .map_err(io::Error::other)?;
        silent = 0;
    }
}

struct Lane {
    lifecycle: MuxLifecycle,
    finished: bool,
}

impl Lane {
    fn new() -> Self {
        Self {
            lifecycle: MuxLifecycle::new(1),
            finished: false,
        }
    }

    fn accept(&mut self, frame: &MuxFrame) -> io::Result<()> {
        if self.finished
            || frame.channel != MuxChannel::Exit
            || frame.class != CellClass::Bulk
            || frame.lane_id != LANE
            || frame.flags.is_reset()
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        self.lifecycle.accept(frame).map_err(io::Error::other)?;
        self.finished = frame.flags.is_fin();
        Ok(())
    }
}

async fn receive(
    connection: &Connection,
    mut opener: ConstantRateOpener,
    incoming: mpsc::Sender<Delivery>,
) -> io::Result<()> {
    let mut lane = Lane::new();
    let started = Instant::now();
    let mut expires = started + DEADLINE;
    let mut pacing = ConstantRateReceivePacer::new(TICK).expect("the Core tick is positive");
    loop {
        let bytes = timeout_at(expires, connection.read_datagram())
            .await
            .map_err(io::Error::other)?
            .map_err(io::Error::other)?;
        let now = Instant::now();
        if now >= expires || !pacing.admit(now.saturating_duration_since(started)) {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let ready = match opener.open(&bytes) {
            Err(ConstantRateError::Replay) => continue,
            result => result.map_err(io::Error::other)?,
        };
        expires = now + DEADLINE;
        if ready.is_empty() {
            continue;
        }
        // Authenticate and admit the whole batch before exposing its first byte.
        for delivery in &ready {
            lane.accept(&delivery.frame)?;
        }
        let permits = incoming
            .try_reserve_many(ready.len())
            .map_err(io::Error::other)?;
        for (permit, delivery) in permits.zip(ready) {
            permit.send(delivery);
        }
    }
}

async fn deliver(
    mut deliveries: mpsc::Receiver<Delivery>,
    mut sink: WriteHalf<DuplexStream>,
) -> io::Result<()> {
    while let Some(delivery) = deliveries.recv().await {
        // Hold the codec's credit until the application has room for the complete fragment.
        sink.write_all(&delivery.frame.payload).await?;
        if delivery.frame.flags.is_fin() {
            sink.shutdown().await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn cancelling_partial_delivery_releases_the_entire_strict_window() {
        use futures::FutureExt as _;
        use iroha_crypto::{
            SessionKey,
            soranet::{constant_rate::TickKind, record::RecordEndpoint},
        };
        use iroha_data_model::soranet::kaigi_route::{
            KaigiHubFrameV1 as Frame, KaigiRouteRecordKindV1 as Kind,
        };

        let pair = |endpoint| {
            let layer = RecordLayer::new(SessionKey::new(vec![17; 32]), endpoint).unwrap();
            codec(&layer).unwrap()
        };
        let (mut tx, mut back) = pair(RecordEndpoint::Relay);
        let (mut reply, mut rx) = pair(RecordEndpoint::Client);
        let mut feedback = || {
            let (cell, _) = reply.seal_tick(|_| MuxFrame::cover()).unwrap();
            assert!(back.open(&cell.encode()).unwrap().is_empty());
        };
        let body = Frame::PeerJoined { label: 7 }.encode_wire().unwrap();
        let mut wire = Kind::Frame.header(body.len()).unwrap().to_vec();
        wire.extend_from_slice(&body);

        // A whole window of fragments of a single padded record. The first
        // cannot fit through the pipe until the consumer reads again.
        let window = CONSTANT_RATE_DELIVERY_WINDOW;
        let (incoming, queue) = mpsc::channel(window + CONSTANT_RATE_RESET_ALLOWANCE);
        let fragment = |i: usize, open| {
            let flags = MuxFlags::new(if open { MuxFlags::OPEN } else { 0 }).unwrap();
            let bytes = &wire[i * wire.len() / window..(i + 1) * wire.len() / window];
            MuxFrame::new(
                MuxChannel::Exit,
                CellClass::Bulk,
                LANE,
                flags,
                bytes.to_vec(),
            )
            .unwrap()
        };
        for i in 0..window {
            let (cell, kind) = tx.seal_tick(|_| fragment(i, i == 0)).unwrap();
            assert_eq!(kind, TickKind::Data);
            let mut ready = rx.open(&cell.encode()).unwrap();
            assert_eq!(ready.len(), 1);
            incoming.try_send(ready.pop().unwrap()).unwrap();
            feedback();
        }
        assert_eq!(incoming.capacity(), CONSTANT_RATE_RESET_ALLOWANCE);
        let (mut app, bridge) = tokio::io::duplex(1);
        let (_, sink) = tokio::io::split(bridge);
        {
            let mut worker = std::pin::pin!(deliver(queue, sink));
            assert!(worker.as_mut().now_or_never().is_none());
            assert_eq!(incoming.capacity(), CONSTANT_RATE_RESET_ALLOWANCE + 1);
            feedback();
            let (cell, kind) = tx
                .seal_tick(|credit| {
                    assert_eq!(credit, SendCredit::ResetOnly);
                    MuxFrame::cover()
                })
                .unwrap();
            assert_eq!(kind, TickKind::Cover);
            assert!(rx.open(&cell.encode()).unwrap().is_empty());
            // Drop the pending write and the queued deliveries together.
        }
        assert!(incoming.is_closed());
        let mut partial = Vec::new();
        crate::tests::soon(app.read_to_end(&mut partial))
            .await
            .unwrap();
        assert_eq!(partial, &wire[..1]);

        // Probe the sender's entire credit after just one feedback cell. No
        // further receipts can hide a leaked slot in either the pipe or queue.
        feedback();
        for i in 0..window {
            let (_, kind) = tx
                .seal_tick(|credit| {
                    assert_eq!(credit, SendCredit::Any);
                    fragment(i, false)
                })
                .unwrap();
            assert_eq!(kind, TickKind::Data);
        }
    }

    #[test]
    fn late_slots_expire_instead_of_bursting() {
        let start = Instant::now();
        let mut next = start;
        assert_eq!(claim_slot(&mut next, start), 0);
        assert_eq!(claim_slot(&mut next, start + Duration::from_millis(19)), 2);
        assert_eq!(next, start + Duration::from_millis(20));
    }

    #[tokio::test]
    async fn only_one_exit_and_no_reopening_even_after_fin() {
        let (mut app, bridge) = tokio::io::duplex(4096);
        let (source, _sink) = tokio::io::split(bridge);
        let (out, mut queue) = mpsc::channel(2);
        let producer = tokio::spawn(read(source, out));
        app.write_all(&[1; CONSTANT_RATE_MAX_PAYLOAD_BYTES + 1])
            .await
            .unwrap();
        app.shutdown().await.unwrap();
        let mut lane = Lane::new();
        let first = queue.recv().await.unwrap();
        assert_eq!(first.payload.len(), CONSTANT_RATE_MAX_PAYLOAD_BYTES);
        for other in [
            MuxFrame {
                lane_id: 2,
                ..first.clone()
            },
            MuxFrame {
                class: CellClass::Control,
                ..first.clone()
            },
            MuxFrame {
                channel: MuxChannel::Application,
                ..first.clone()
            },
            MuxFrame {
                flags: MuxFlags::new(MuxFlags::RESET).unwrap(),
                payload: vec![],
                ..first.clone()
            },
        ] {
            assert!(lane.accept(&other).is_err());
        }
        lane.accept(&first).unwrap();
        assert!(lane.accept(&first).is_err());
        lane.accept(&queue.recv().await.unwrap()).unwrap();
        lane.accept(&queue.recv().await.unwrap()).unwrap();
        assert!(lane.finished);
        assert!(lane.accept(&first).is_err());
        producer.abort();
    }
}
