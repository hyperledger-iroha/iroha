//! Lifecycle tests with the same duplex bridge and task ownership as the relay.

use super::super::tests::strict_test_quic_pair;
use super::*;

const KEY: StrictLaneKey = (MuxChannel::Measurement, 17);
const CLASS: AuthenticatedCellClass = AuthenticatedCellClass::Control;

fn frame(flags: u8, payload: &[u8]) -> MuxFrame {
    MuxFrame::new(
        KEY.0,
        CLASS,
        KEY.1,
        MuxFlags::new(flags).unwrap(),
        payload.to_vec(),
    )
    .unwrap()
}

async fn reap(tasks: &mut JoinSet<StrictLaneKey>) {
    let mut owners = HashSet::from([KEY]);
    while !tasks.is_empty() {
        tokio::task::yield_now().await;
        reap_completed_strict_lane_tasks(tasks, &mut owners).unwrap();
    }
    assert!(owners.is_empty());
}

#[tokio::test]
async fn worker_failure_is_observed_while_only_cover_is_arriving() {
    let (_tx, mut inbound) = mpsc::channel(1);
    let mut tasks = JoinSet::new();
    let mut owners = HashSet::from([KEY]);
    tasks.spawn(std::future::pending()).abort();
    let failed = timeout(
        Duration::from_secs(5),
        StrictLane::next_frame(&mut inbound, &mut tasks, &mut owners),
    )
    .await
    .expect("worker failure must wake the mux without inbound data");
    assert!(matches!(failed, Err(StrictLaneTaskError::Join(error)) if error.is_cancelled()));
    assert!(tasks.is_empty());
    assert!(owners.contains(&KEY));

    // A completion without a corresponding reservation is also fatal.
    tasks.spawn(async { KEY });
    owners.clear();
    let unowned = timeout(
        Duration::from_secs(5),
        StrictLane::next_frame(&mut inbound, &mut tasks, &mut owners),
    )
    .await
    .unwrap();
    assert!(matches!(
        unowned,
        Err(StrictLaneTaskError::Ownership { .. })
    ));
}

#[tokio::test]
async fn empty_request_finishes_once_and_releases_ownership_before_the_next_open() {
    timeout(Duration::from_secs(10), async {
        let (_server, _client, connection, _peer) = strict_test_quic_pair().await;
        let (outbound, mut output) = mpsc::channel(1);
        let (tx, mut inbound) = mpsc::channel(1);
        let mut tasks = JoinSet::new();
        let mut owners = HashSet::from([KEY]);
        let lane = StrictLane::spawn(
            &mut tasks,
            connection.clone(),
            outbound,
            KEY,
            CLASS,
            |mut io| async move {
                let mut byte = [0];
                assert_eq!(io.read(&mut byte).await?, 0);
                Ok(())
            },
        );
        let mut lanes = HashMap::from([(KEY, lane)]);
        let empty = frame(MuxFlags::OPEN | MuxFlags::FIN, &[]);
        StrictLane::route(&mut lanes, empty.clone()).unwrap();
        assert_eq!(output.recv().await, Some(empty));
        assert!(output.recv().await.is_none());
        let next = frame(MuxFlags::OPEN, b"next");
        tx.send(next.clone()).await.unwrap();
        assert_eq!(
            StrictLane::next_frame(&mut inbound, &mut tasks, &mut owners)
                .await
                .unwrap(),
            Some(next)
        );
        assert!(owners.is_empty() && lanes.is_empty() && tasks.is_empty());
        assert!(connection.close_reason().is_none());
    })
    .await
    .expect("empty request failed to complete");
}

#[tokio::test]
async fn reset_cancels_blocked_input_and_releases_the_lane_without_fin() {
    timeout(Duration::from_secs(10), async {
        let (_server, _client, connection, _peer) = strict_test_quic_pair().await;
        let (outbound, mut output) = mpsc::channel(4);
        let mut tasks = JoinSet::new();
        let mut lanes = HashMap::new();
        for _ in 0..8 {
            let (started, waiting) = oneshot::channel();
            let lane = StrictLane::spawn(
                &mut tasks,
                connection.clone(),
                outbound.clone(),
                KEY,
                CLASS,
                move |mut io| async move {
                    started.send(()).unwrap();
                    let _ = io.read_u8().await;
                    panic!("a reset must cancel the reader, never deliver EOF")
                },
            );
            assert!(lanes.insert(KEY, lane).is_none());
            StrictLane::route(&mut lanes, frame(MuxFlags::OPEN, &[])).unwrap();
            waiting.await.unwrap();
            StrictLane::route(&mut lanes, frame(MuxFlags::RESET, &[])).unwrap();
            assert!(lanes.is_empty());
            reap(&mut tasks).await;
            assert!(matches!(
                output.try_recv(),
                Err(mpsc::error::TryRecvError::Empty)
            ));
            assert!(connection.close_reason().is_none());
        }
    })
    .await
    .expect("RESET stranded a lane");
}

#[tokio::test]
async fn reset_bypasses_a_full_input_queue_and_aborts_the_open_response() {
    timeout(Duration::from_secs(10), async {
        let (_server, _client, connection, _peer) = strict_test_quic_pair().await;
        let (outbound, mut output) = mpsc::channel(4);
        let mut tasks = JoinSet::new();
        let lane = StrictLane::spawn(
            &mut tasks,
            connection.clone(),
            outbound.clone(),
            KEY,
            CLASS,
            |mut io| async move {
                io.write_all(b"partial").await?;
                std::future::pending().await
            },
        );
        let mut lanes = HashMap::from([(KEY, lane)]);
        StrictLane::route(&mut lanes, frame(MuxFlags::OPEN, &[])).unwrap();
        assert_eq!(
            output.recv().await.unwrap(),
            frame(MuxFlags::OPEN, b"partial")
        );
        // No yield in this current-thread test until the entire window and
        // the out-of-band cancellation are queued.
        for _ in 0..CONSTANT_RATE_DELIVERY_WINDOW {
            StrictLane::route(&mut lanes, frame(0, b"pending")).unwrap();
        }
        assert_eq!(
            StrictLane::route(&mut lanes, frame(0, b"over"))
                .unwrap_err()
                .kind(),
            io::ErrorKind::WouldBlock
        );
        StrictLane::route(&mut lanes, frame(MuxFlags::RESET, &[])).unwrap();
        assert_eq!(output.recv().await.unwrap(), frame(MuxFlags::RESET, &[]));
        reap(&mut tasks).await;
        assert!(output.try_recv().is_err());
        assert!(connection.close_reason().is_none());
    })
    .await
    .expect("full input prevented RESET");
}

#[tokio::test]
async fn fin_drains_a_whole_repaired_window_and_keeps_the_response_open() {
    timeout(Duration::from_secs(10), async {
        let (_server, _client, connection, _peer) = strict_test_quic_pair().await;
        let (outbound, mut output) = mpsc::channel(4);
        let mut tasks = JoinSet::new();
        let lane = StrictLane::spawn(
            &mut tasks,
            connection.clone(),
            outbound.clone(),
            KEY,
            CLASS,
            |mut io| async move {
                let mut request = Vec::new();
                io.read_to_end(&mut request).await?;
                assert_eq!(
                    request.len(),
                    CONSTANT_RATE_DELIVERY_WINDOW * CONSTANT_RATE_MAX_PAYLOAD_BYTES
                );
                let (payloads, remainder) = request.as_chunks::<CONSTANT_RATE_MAX_PAYLOAD_BYTES>();
                assert!(remainder.is_empty());
                for (index, payload) in payloads.iter().enumerate() {
                    assert!(payload.iter().all(|&byte| usize::from(byte) == index));
                }
                io.write_all(b"complete").await
            },
        );
        let mut lanes = HashMap::from([(KEY, lane)]);
        for index in 0..CONSTANT_RATE_DELIVERY_WINDOW {
            let flags = if index == 0 {
                MuxFlags::OPEN
            } else if index + 1 == CONSTANT_RATE_DELIVERY_WINDOW {
                MuxFlags::FIN
            } else {
                0
            };
            StrictLane::route(
                &mut lanes,
                frame(flags, &[index as u8; CONSTANT_RATE_MAX_PAYLOAD_BYTES]),
            )
            .unwrap();
        }
        assert!(lanes.is_empty());
        reap(&mut tasks).await;
        assert_eq!(
            output.try_recv().unwrap(),
            frame(MuxFlags::OPEN, b"complete")
        );
        assert_eq!(output.try_recv().unwrap(), frame(MuxFlags::FIN, &[]));
        assert!(output.try_recv().is_err());
        assert!(connection.close_reason().is_none());
    })
    .await
    .expect("FIN did not drain");
}

#[tokio::test]
async fn handler_failure_closes_the_circuit_without_a_success_frame() {
    timeout(Duration::from_secs(10), async {
        let (_server, _client, connection, peer) = strict_test_quic_pair().await;
        let (outbound, mut output) = mpsc::channel(4);
        let mut tasks = JoinSet::new();
        let lane = StrictLane::spawn(
            &mut tasks,
            connection.clone(),
            outbound,
            KEY,
            CLASS,
            |mut io| async move {
                assert_eq!(io.read_u8().await?, 9);
                Err(io::ErrorKind::InvalidData.into())
            },
        );
        let mut lanes = HashMap::from([(KEY, lane)]);
        StrictLane::route(&mut lanes, frame(MuxFlags::OPEN | MuxFlags::FIN, &[9])).unwrap();
        reap(&mut tasks).await;
        assert!(output.recv().await.is_none());
        assert!(
            matches!(peer.closed().await, quinn::ConnectionError::ApplicationClosed(close)
            if close.error_code == STRICT_CONSTANT_RATE_CLOSE_CODE.into())
        );
    })
    .await
    .expect("failed handler did not terminate");
}
