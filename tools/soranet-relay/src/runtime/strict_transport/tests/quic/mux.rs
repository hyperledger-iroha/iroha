//! Lanes of a strict circuit through the relay's own services.

use super::*;
use crate::{
    exit::{ExitStreamTag, RouteOpenFrame},
    runtime::{
        live_circuit::{self, LiveCircuit, Transport},
        shutdown::Circuits,
        tests::{compliance_log_in, compliance_records, secure_test_tempdir},
    },
};

const WHOLE: u8 = MuxFlags::OPEN | MuxFlags::FIN;
const REFUSED: u8 = MuxFlags::OPEN | MuxFlags::RESET;

fn measurement(lane: u8, flags: u8, payload: &[u8]) -> MuxFrame {
    let (channel, class, _) = CLASSES[0];
    frame((channel, class, lane), flags, payload)
}

/// A relay that serves the lanes of one circuit while the test moves every cell.
struct Served {
    client: Connection,
    relay: Connection,
    source: Peer,
    sender: StrictDatagramSender,
    receiver: StrictDatagramReceiver,
    metrics: Arc<Metrics>,
    epoch: TokioInstant,
    circuit: JoinHandle<()>,
    /// Dropping these stops the circuit.
    _circuits: Circuits,
    _endpoints: (Endpoint, Endpoint),
}

impl Served {
    async fn start(compliance: Option<Arc<ComplianceLogger>>) -> Self {
        let (server, dialer, relay, client) = strict_test_quic_pair().await;
        let (client_keys, relay_keys, mut resources) = authenticated_records(&client, &relay);
        resources.compliance = compliance;
        let epoch = TokioInstant::now();
        let Peer {
            sender,
            outbound,
            receiver,
            inbound,
            ..
        } = Peer::with_records(&relay_keys, epoch);
        let transport = StrictMuxTransport {
            outbound,
            inbound,
            maximum_lanes: 2,
        };
        let circuits = Circuits::new();
        let circuit = LiveCircuit {
            connection: relay.clone(),
            transport: Transport::Lanes(transport),
            record_layer: Arc::new(relay_keys),
            vpn: None,
            place: live_circuit::tests::place(relay.remote_address(), None, &resources),
        };
        Self {
            source: Peer::with_records(&client_keys, epoch),
            sender,
            receiver,
            metrics: Arc::clone(&resources.metrics),
            epoch,
            circuit: tokio::spawn(circuit.serve(circuits.signal())),
            _circuits: circuits,
            client,
            relay,
            _endpoints: (server, dialer),
        }
    }

    /// Carry one cell in each direction. A `lost` cell of the client disappears after Quinn,
    /// before its record is opened.
    async fn exchange(&mut self, slot: u32, lost: bool) -> Slot {
        let now = self.epoch + TICK * slot;
        let (client, relay, metrics) = (&self.client, &self.relay, &self.metrics);
        let up = self.source.sender.send_slot(client, metrics, now).unwrap();
        self.sender.send_slot(relay, metrics, now).unwrap();
        let (request, response) = tokio::join!(relay.read_datagram(), client.read_datagram());
        let response: Cell = response.unwrap().as_ref().try_into().unwrap();
        self.source.receive(&response, now);
        if !lost {
            self.receiver.receive(&request.unwrap(), now).unwrap();
        }
        // Let the workers react before the next slot collects frames.
        for _ in 0..32 {
            tokio::task::yield_now().await;
        }
        up
    }

    /// No lane is open any more, and the circuit lives until its client closes it.
    async fn finish(self, slots: u64) {
        assert_eq!(self.source.receiver.lifecycle.open_lanes(), 0);
        assert_eq!(self.receiver.lifecycle.open_lanes(), 0);
        assert!(self.relay.close_reason().is_none());
        for peer in [&self.client, &self.relay] {
            let stats = peer.stats();
            assert_eq!((stats.frame_tx.datagram, stats.frame_tx.stream), (slots, 0));
        }
        self.client.close(0u32.into(), b"finished");
        self.circuit.await.unwrap();
    }
}

#[tokio::test]
async fn a_repaired_reset_cancels_a_partial_request_and_frees_its_lane() {
    timeout(Duration::from_secs(60), async {
        let mut served = Served::start(None).await;
        // The first reader is blocked halfway through a length prefix. An
        // invented EOF would make the real parser reject the request.
        let requests = [
            (0, measurement(1, MuxFlags::OPEN, &[0, 0])),
            (1, measurement(1, MuxFlags::RESET, &[])),
            (2, measurement(2, WHOLE, &[])),
            // Both places are in use until the reset is repaired.
            (1 + REPAIR_SLOTS + 1, measurement(3, WHOLE, &[])),
        ];
        for slot in 0..40 {
            for (_, request) in requests.iter().filter(|(at, _)| *at == slot) {
                if request.flags.is_reset() {
                    served.source.outbound.reset(request.clone());
                } else {
                    let sent = served.source.outbound.send(request.clone()).await;
                    sent.unwrap();
                }
            }
            // The reset is lost.
            let up = served.exchange(slot, slot == 1).await;
            assert_eq!(up == Slot::Sent(TickKind::Repair), slot == 1 + REPAIR_SLOTS);
        }
        let mut answers = std::mem::take(&mut served.source.delivered);
        answers.sort_by_key(|answer| answer.lane_id);
        assert_eq!(
            answers,
            [(1, REFUSED), (2, WHOLE), (3, WHOLE)].map(|(lane, flags)| measurement(
                lane,
                flags,
                &[]
            ))
        );
        served.finish(40).await;
    })
    .await
    .expect("a lost RESET stalled the relay mux");
}

/// The operator finds the refusal in the same record as for a stream of its own.
#[tokio::test]
async fn a_refused_exit_lane_is_recorded_and_spares_the_circuit() {
    timeout(Duration::from_secs(60), async {
        let directory = secure_test_tempdir();
        let (log, path) = compliance_log_in(directory.path());
        let mut served = Served::start(Some(Arc::clone(&log))).await;
        let exit = |flags, payload: &[u8]| frame(CLASSES[2], flags, payload);
        let mut open = [7; RouteOpenFrame::length()];
        open[..2].copy_from_slice(&[ExitStreamTag::NoritoStream.as_u8(), 0]);
        let route = exit(WHOLE, &open);
        served.source.outbound.send(route).await.unwrap();
        for slot in 0..20 {
            if slot == 10 {
                let request = measurement(4, WHOLE, &[]);
                served.source.outbound.send(request).await.unwrap();
            }
            served.exchange(slot, false).await;
        }
        assert_eq!(
            std::mem::take(&mut served.source.delivered),
            [exit(REFUSED, &[]), measurement(4, WHOLE, &[])]
        );
        served.finish(20).await;
        assert_eq!(log.flush(Duration::from_secs(10)).await, 0);
        let refusals = compliance_records(&path, "exit_route_rejected");
        let [refusal] = refusals.as_slice() else {
            panic!("one record of one refusal, got {refusals:?}");
        };
        assert_eq!(refusal["stream"].as_str(), Some("norito-stream"));
        assert_eq!(refusal["reason"].as_str(), Some("stream_disabled"));
    })
    .await
    .expect("a refused exit lane stalled the relay mux");
}
