//! Exercise repaired lane transitions through the relay's measurement handler.

use super::*;

fn measurement(lane: u64, flags: u8, payload: &[u8]) -> MuxFrame {
    MuxFrame::new(
        MuxChannel::Measurement,
        AuthenticatedCellClass::Control,
        lane,
        MuxFlags::new(flags).unwrap(),
        payload.to_vec(),
    )
    .unwrap()
}

#[tokio::test]
async fn strict_quic_repaired_reset_cancels_a_partial_request_and_allows_reuse() {
    timeout(Duration::from_secs(30), async {
        let (_server, _dialer, relay, client) =
            super::super::super::tests::strict_test_quic_pair().await;
        let (client_keys, relay_keys, resources) = authenticated_records(&client, &relay);
        let epoch = TokioInstant::now();
        let mut source = Peer::with_records(&client_keys, epoch);
        let mut sink = Peer::with_records(&relay_keys, epoch);
        let metrics = Arc::clone(&resources.metrics);
        let (outbound, mut responses) = mpsc::channel(4);
        let transport = StrictMuxTransport {
            outbound,
            inbound: sink.inbound,
            maximum_lanes: 2,
        };
        let monitor = tokio::spawn(RelayRuntime::monitor_circuit(
            relay.clone(),
            relay.remote_address(),
            1,
            None,
            None,
            Some(transport),
            None,
            resources,
            None,
            None,
            Arc::new(relay_keys),
        ));
        // The first reader is blocked halfway through a length prefix. A
        // synthetic EOF would make the real measurement parser reject it.
        let empty = MuxFlags::OPEN | MuxFlags::FIN;
        let other = measurement(2, empty, &[]);
        let reuse = measurement(1, empty, &[]);
        for frame in [
            measurement(1, MuxFlags::OPEN, &[0, 0]),
            measurement(1, MuxFlags::RESET, &[]),
            other.clone(),
        ] {
            source.sender.scheduler.enqueue(frame).unwrap();
        }
        let repair = 1 + REPAIR_TICKS;
        for slot in 0..=repair + 2 {
            let now = epoch + TICK * slot;
            if slot == repair + 1 {
                source.sender.scheduler.enqueue(reuse.clone()).unwrap();
            }
            let up = source
                .sender
                .send_slot(&client, &metrics, now, || now)
                .unwrap();
            let down = sink
                .sender
                .send_slot(&relay, &metrics, now, || now)
                .unwrap();
            let (request, response) = tokio::join!(relay.read_datagram(), client.read_datagram());
            let request = request.unwrap();
            assert_eq!(&request[8..16], &u64::from(slot).to_be_bytes());
            source.receive(response.unwrap().as_ref().try_into().unwrap(), now);
            if slot == 1 {
                assert_eq!(up, TickKind::Data);
                continue; // Lose RESET after Quinn, before record opening.
            }
            sink.receiver.receive(&request, now).unwrap();
            assert_eq!(up == TickKind::Repair, slot == repair);
            assert_eq!(down == TickKind::Data, slot > repair);
            if slot == repair || slot == repair + 1 {
                let response = responses.recv().await.unwrap();
                assert_eq!(&response, if slot == repair { &other } else { &reuse });
                sink.sender.scheduler.enqueue(response).unwrap();
            }
        }
        assert_eq!(source.delivered, [other, reuse]);
        assert_eq!(source.receiver.lifecycle.open_lanes(), 0);
        assert_eq!(sink.receiver.lifecycle.open_lanes(), 0);
        assert!(responses.is_empty());
        assert!(relay.close_reason().is_none());
        for peer in [&client, &relay] {
            let stats = peer.stats();
            assert_eq!(stats.frame_tx.datagram, u64::from(repair + 3));
            assert_eq!(stats.frame_tx.stream, 0);
        }
        client.close(0u32.into(), b"finished");
        monitor.await.unwrap();
    })
    .await
    .expect("lost RESET stalled the relay mux");
}
