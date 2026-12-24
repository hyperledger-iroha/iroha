//! Lane workers behind the real codec, scheduler and credit accounting.

use super::*;
use iroha_crypto::{
    SessionKey,
    soranet::constant_rate::{ConstantRateOpener, ConstantRateSealer, SendCredit},
};

const CHANNEL: MuxChannel = MuxChannel::Measurement;
const CLASS: AuthenticatedCellClass = AuthenticatedCellClass::Control;
const TICK: Duration = Duration::from_millis(5);

fn frame(lane: u64, flags: u8, payload: &[u8]) -> MuxFrame {
    let flags = MuxFlags::new(flags).unwrap();
    MuxFrame::new(CHANNEL, CLASS, lane, flags, payload.to_vec()).unwrap()
}

/// The relay's lanes and the peer that drives them, joined without a network.
struct Circuit {
    lanes: StrictLanes,
    peer: (ConstantRateSealer, ConstantRateOpener),
    opener: ConstantRateOpener,
    sender: strict_transport::StrictDatagramSender,
}

impl Circuit {
    fn new(maximum_lanes: usize) -> Self {
        let records = |endpoint| RecordLayer::new(SessionKey::new(vec![7; 32]), endpoint).unwrap();
        let (sealer, opener) = constant_rate_codec(&records(RecordEndpoint::Relay)).unwrap();
        let now = TokioInstant::now();
        let (sender, outbound) =
            strict_transport::StrictDatagramSender::new(maximum_lanes, TICK, sealer, now);
        Self {
            lanes: StrictLanes::new(outbound, maximum_lanes),
            peer: constant_rate_codec(&records(RecordEndpoint::Client)).unwrap(),
            opener,
            sender,
        }
    }

    fn open<F, U>(&mut self, lane: u64, handler: F) -> Result<(), StrictLaneError>
    where
        F: FnOnce(DuplexStream) -> U + Send + 'static,
        U: std::future::Future<Output = io::Result<()>> + Send + 'static,
    {
        self.lanes.open((CHANNEL, lane), CLASS, handler)
    }

    /// Carry one transition from the peer to its lane.
    fn route(&mut self, sent: MuxFrame) -> Result<(), StrictLaneError> {
        let (cell, _) = self
            .peer
            .0
            .seal_tick(|credit| {
                assert!(
                    credit == SendCredit::Any || sent.flags.is_reset(),
                    "no credit"
                );
                sent
            })
            .unwrap();
        for delivery in self.opener.open(&cell.encode()).unwrap() {
            self.lanes.route(delivery)?;
        }
        Ok(())
    }

    /// Run slots until the relay sends payload, and return it.
    async fn answer(&mut self) -> MuxFrame {
        for _ in 0..1_000 {
            let (cell, _) = self.sender.seal().unwrap();
            if let Some(delivery) = self.peer.1.open(&cell.encode()).unwrap().pop() {
                return delivery.frame;
            }
            tokio::task::yield_now().await;
        }
        panic!("the lane never answered")
    }

    /// Run slots until all workers are idle, and check that nothing is sent.
    async fn settle(&mut self) {
        for _ in 0..64 {
            let (cell, _) = self.sender.seal().unwrap();
            assert!(self.peer.1.open(&cell.encode()).unwrap().is_empty());
            tokio::task::yield_now().await;
        }
    }
}

#[tokio::test]
async fn an_empty_request_gets_one_fin_and_frees_the_only_slot() {
    let mut circuit = Circuit::new(1);
    let empty = MuxFlags::OPEN | MuxFlags::FIN;
    for lane in 1..=8 {
        circuit
            .open(lane, |mut io| async move {
                assert_eq!(io.read(&mut [0]).await?, 0);
                Ok(())
            })
            .unwrap();
        circuit.route(frame(lane, empty, b"")).unwrap();
        assert_eq!(circuit.answer().await, frame(lane, empty, b""));
        circuit.settle().await;
    }
}

#[tokio::test]
async fn identifiers_rise_and_open_lanes_are_bounded() {
    let mut circuit = Circuit::new(2);
    let idle = |_| std::future::pending();
    circuit.open(5, idle).unwrap();
    for reused in [5, 4] {
        assert!(matches!(
            circuit.open(reused, idle),
            Err(StrictLaneError::ReusedIdentifier(lane)) if lane == reused
        ));
    }
    circuit.open(6, idle).unwrap();
    assert!(matches!(
        circuit.open(7, idle),
        Err(StrictLaneError::TooManyLanes)
    ));
    circuit.route(frame(5, MuxFlags::OPEN, b"")).unwrap();
    // Finishing the request is not enough while its worker still runs.
    circuit.route(frame(5, MuxFlags::FIN, b"")).unwrap();
    circuit.settle().await;
    assert!(matches!(
        circuit.open(7, idle),
        Err(StrictLaneError::TooManyLanes)
    ));
}

#[tokio::test]
async fn reset_cancels_a_blocked_reader_and_is_answered_in_kind() {
    let mut circuit = Circuit::new(1);
    for lane in 1..=8 {
        circuit
            .open(lane, |mut io| async move {
                let _ = io.read_u8().await;
                panic!("a reset must cancel the reader, never deliver EOF")
            })
            .unwrap();
        circuit.route(frame(lane, MuxFlags::OPEN, b"")).unwrap();
        circuit.settle().await;
        circuit.route(frame(lane, MuxFlags::RESET, b"")).unwrap();
        let aborted = MuxFlags::OPEN | MuxFlags::RESET;
        assert_eq!(circuit.answer().await, frame(lane, aborted, b""));
    }
}

#[tokio::test]
async fn reset_reaches_a_stalled_lane_that_holds_the_whole_window() {
    let mut circuit = Circuit::new(1);
    circuit
        .open(1, |mut io| async move {
            io.write_all(b"partial").await?;
            std::future::pending().await
        })
        .unwrap();
    circuit.route(frame(1, MuxFlags::OPEN, b"")).unwrap();
    assert_eq!(circuit.answer().await, frame(1, MuxFlags::OPEN, b"partial"));
    // The bridge takes a few cells. The rest waits in the lane's own queue.
    let payload = [1; CONSTANT_RATE_MAX_PAYLOAD_BYTES];
    let mut held = 0;
    loop {
        circuit.settle().await;
        let mut blocked = false;
        let (cell, _) = circuit
            .peer
            .0
            .seal_tick(|credit| {
                blocked = credit == SendCredit::ResetOnly;
                if blocked {
                    MuxFrame::cover()
                } else {
                    frame(1, 0, &payload)
                }
            })
            .unwrap();
        for delivery in circuit.opener.open(&cell.encode()).unwrap() {
            circuit.lanes.route(delivery).unwrap();
        }
        if blocked {
            break;
        }
        held += 1;
    }
    assert!(held >= CONSTANT_RATE_DELIVERY_WINDOW);
    circuit.route(frame(1, MuxFlags::RESET, b"")).unwrap();
    assert_eq!(circuit.answer().await, frame(1, MuxFlags::RESET, b""));
    circuit.settle().await;
    // The cancelled worker returned the credit, so the next lane can start.
    circuit.open(2, |_| async { Ok(()) }).unwrap();
    circuit.route(frame(2, MuxFlags::OPEN, b"next")).unwrap();
}

#[tokio::test]
async fn fin_drains_a_whole_window_before_the_handler_sees_the_end() {
    const CELLS: usize = CONSTANT_RATE_DELIVERY_WINDOW;
    let mut circuit = Circuit::new(1);
    circuit
        .open(1, |mut io| async move {
            let mut request = Vec::new();
            io.read_to_end(&mut request).await?;
            let (cells, rest) = request.as_chunks::<CONSTANT_RATE_MAX_PAYLOAD_BYTES>();
            assert!(rest.is_empty() && cells.len() == CELLS);
            for (index, cell) in cells.iter().enumerate() {
                assert!(cell.iter().all(|byte| usize::from(*byte) == index));
            }
            io.write_all(b"complete").await
        })
        .unwrap();
    for index in 0..CELLS {
        let flags = match index {
            0 => MuxFlags::OPEN,
            _ if index + 1 == CELLS => MuxFlags::FIN,
            _ => 0,
        };
        let payload = [index as u8; CONSTANT_RATE_MAX_PAYLOAD_BYTES];
        circuit.route(frame(1, flags, &payload)).unwrap();
    }
    assert_eq!(
        circuit.answer().await,
        frame(1, MuxFlags::OPEN, b"complete")
    );
    assert_eq!(circuit.answer().await, frame(1, MuxFlags::FIN, b""));
}

/// The relay itself produces a response, so a full queue makes it wait and never ends the circuit.
#[tokio::test]
async fn a_response_larger_than_every_queue_arrives_whole() {
    let response: Vec<u8> = (0..200 * 1024).map(|index| (index % 251) as u8).collect();
    let expected = response.clone();
    let mut circuit = Circuit::new(1);
    circuit
        .open(1, |mut io| async move { io.write_all(&response).await })
        .unwrap();
    let request = MuxFlags::OPEN | MuxFlags::FIN;
    circuit.route(frame(1, request, b"")).unwrap();
    let mut received = Vec::new();
    loop {
        let answer = circuit.answer().await;
        assert!(!answer.flags.is_reset());
        received.extend_from_slice(&answer.payload);
        if answer.flags.is_fin() {
            break;
        }
        // The cover of the peer reports what has arrived, which gives the relay new credit.
        let (cover, _) = circuit.peer.0.seal_tick(|_| MuxFrame::cover()).unwrap();
        assert!(circuit.opener.open(&cover.encode()).unwrap().is_empty());
    }
    assert!(received == expected, "{} bytes arrived", received.len());
}

#[tokio::test]
async fn a_failed_handler_resets_its_lane_and_spares_the_circuit() {
    let mut circuit = Circuit::new(2);
    let echo = |mut io: DuplexStream| async move {
        let byte = io.read_u8().await?;
        io.write_all(&[byte]).await
    };
    circuit.open(1, echo).unwrap();
    circuit.route(frame(1, MuxFlags::OPEN, b"")).unwrap();
    circuit
        .open(2, |mut io| async move {
            io.write_all(b"unfinished").await?;
            assert_eq!(io.read_u8().await?, 9);
            Err(io::ErrorKind::InvalidData.into())
        })
        .unwrap();
    circuit.route(frame(2, MuxFlags::OPEN, &[9])).unwrap();
    // A failure must never look like a completed response.
    let mut answer = circuit.answer().await;
    if !answer.flags.is_reset() {
        assert_eq!(answer, frame(2, MuxFlags::OPEN, b"unfinished"));
        answer = circuit.answer().await;
    }
    assert!(answer.flags.is_reset() && answer.lane_id == 2);
    circuit.route(frame(2, 0, b"already on its way")).unwrap();
    circuit.route(frame(2, MuxFlags::FIN, b"")).unwrap();
    circuit.route(frame(1, MuxFlags::FIN, b"x")).unwrap();
    assert_eq!(circuit.answer().await, frame(1, MuxFlags::OPEN, b"x"));
    assert_eq!(circuit.answer().await, frame(1, MuxFlags::FIN, b""));
}

#[tokio::test]
async fn a_handler_that_stops_reading_can_still_be_cancelled() {
    let mut circuit = Circuit::new(1);
    let (dropped, cancelled) = oneshot::channel::<()>();
    circuit
        .open(1, |io| async move {
            let _held = dropped;
            let (reader, _writer) = tokio::io::split(io);
            drop(reader);
            std::future::pending().await
        })
        .unwrap();
    circuit.route(frame(1, MuxFlags::OPEN, b"unread")).unwrap();
    circuit.settle().await;
    circuit.route(frame(1, MuxFlags::RESET, b"")).unwrap();
    assert!(circuit.answer().await.flags.is_reset());
    assert!(cancelled.await.is_err(), "the handler was dropped");
}

#[tokio::test]
async fn a_panicking_worker_is_noticed_while_only_cover_arrives() {
    let mut circuit = Circuit::new(1);
    circuit
        .open(1, |_| async { panic!("injected worker failure") })
        .unwrap();
    let (_cover_only, mut inbound) = mpsc::channel(1);
    let failed = timeout(Duration::from_secs(5), circuit.lanes.next(&mut inbound))
        .await
        .expect("a worker failure wakes the mux without payload");
    assert!(matches!(failed, Err(StrictLaneError::Worker(error)) if error.is_panic()));
}

#[tokio::test]
async fn shutdown_joins_workers_before_it_returns() {
    let mut circuit = Circuit::new(4);
    let resource = Arc::new(());
    for lane in 1..=4 {
        let held = Arc::clone(&resource);
        circuit
            .open(lane, |mut io| async move {
                let _held = held;
                io.read_u8().await.map(|_| ())
            })
            .unwrap();
        circuit.route(frame(lane, MuxFlags::OPEN, b"")).unwrap();
    }
    circuit.settle().await;
    circuit.lanes.shutdown().await;
    assert_eq!(Arc::strong_count(&resource), 1);
}
