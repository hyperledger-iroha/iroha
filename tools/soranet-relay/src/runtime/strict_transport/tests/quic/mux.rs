//! Repaired lane transitions through the relay's measurement handler.

use super::*;
use crate::runtime::{
    live_circuit::{self, LiveCircuit, Transport},
    shutdown::Circuits,
};

fn measurement(lane: u8, flags: u8, payload: &[u8]) -> MuxFrame {
    let (channel, class, _) = CLASSES[0];
    frame((channel, class, lane), flags, payload)
}

#[tokio::test]
async fn a_repaired_reset_cancels_a_partial_request_and_frees_its_lane() {
    timeout(Duration::from_secs(60), async {
        let (_server, _dialer, relay, client) = strict_test_quic_pair().await;
        let (client_keys, relay_keys, resources) = authenticated_records(&client, &relay);
        let epoch = TokioInstant::now();
        let mut source = Peer::with_records(&client_keys, epoch);
        let mut sink = Peer::with_records(&relay_keys, epoch);
        let metrics = Arc::clone(&resources.metrics);
        let transport = StrictMuxTransport {
            outbound: sink.outbound.clone(),
            inbound: sink.inbound,
            maximum_lanes: 2,
        };
        let circuit = LiveCircuit {
            connection: relay.clone(),
            transport: Transport::Lanes(transport),
            record_layer: Arc::new(relay_keys),
            vpn: None,
            place: live_circuit::tests::place(relay.remote_address(), None, &resources),
        };
        let circuits = Circuits::new();
        let served = tokio::spawn(circuit.serve(circuits.signal()));
        let empty = MuxFlags::OPEN | MuxFlags::FIN;
        // The first reader is blocked halfway through a length prefix. An
        // invented EOF would make the real parser reject the request.
        let requests = [
            (0, measurement(1, MuxFlags::OPEN, &[0, 0])),
            (1, measurement(1, MuxFlags::RESET, &[])),
            (2, measurement(2, empty, &[])),
            // Both places are in use until the reset is repaired.
            (1 + REPAIR_SLOTS + 1, measurement(3, empty, &[])),
        ];
        let mut answers = Vec::new();
        for slot in 0..40 {
            let now = epoch + TICK * slot;
            for (_, request) in requests.iter().filter(|(at, _)| *at == slot) {
                if request.flags.is_reset() {
                    source.outbound.reset(request.clone());
                } else {
                    source.outbound.send(request.clone()).await.unwrap();
                }
            }
            let up = source.sender.send_slot(&client, &metrics, now).unwrap();
            sink.sender.send_slot(&relay, &metrics, now).unwrap();
            let (request, response) = tokio::join!(relay.read_datagram(), client.read_datagram());
            source.receive(&response.unwrap().as_ref().try_into().unwrap(), now);
            answers.append(&mut source.delivered);
            assert_eq!(up == Slot::Sent(TickKind::Repair), slot == 1 + REPAIR_SLOTS);
            if slot != 1 {
                // The reset is lost after Quinn, before the record opens.
                sink.receiver.receive(&request.unwrap(), now).unwrap();
            }
            // Let the workers react before the next slot collects frames.
            for _ in 0..32 {
                tokio::task::yield_now().await;
            }
        }
        answers.sort_by_key(|answer| answer.lane_id);
        let reset = MuxFlags::OPEN | MuxFlags::RESET;
        assert_eq!(
            answers,
            [(1, reset), (2, empty), (3, empty)].map(|(lane, flags)| measurement(lane, flags, &[]))
        );
        assert_eq!(source.receiver.lifecycle.open_lanes(), 0);
        assert_eq!(sink.receiver.lifecycle.open_lanes(), 0);
        assert!(relay.close_reason().is_none());
        for peer in [&client, &relay] {
            let stats = peer.stats();
            assert_eq!((stats.frame_tx.datagram, stats.frame_tx.stream), (40, 0));
        }
        client.close(0u32.into(), b"finished");
        served.await.unwrap();
    })
    .await
    .expect("a lost RESET stalled the relay mux");
}
