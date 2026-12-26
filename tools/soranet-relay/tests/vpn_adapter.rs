//! Cells of one VPN circuit, sent and read with the functions that the relay runs.
use iroha_data_model::soranet::vpn::{
    VPN_CELL_LEN, VpnCellClassV1, VpnCellError, VpnCellFlagsV1, VpnCellV1, VpnFlowLabelV1,
    VpnPaddedCellV1,
};
use soranet_relay::{
    config::{VpnConfig, VpnCoverTrafficConfig},
    metrics::Metrics,
    vpn::{VpnFrameIoError, VpnOverlay, VpnSession, VpnSessionStateError},
    vpn_adapter::{VpnAdapter, VpnBridge},
};
use std::sync::Arc;

const CIRCUIT: [u8; 16] = [0x65; 16];

fn flow_label(value: u32) -> VpnFlowLabelV1 {
    VpnFlowLabelV1::from_u32(value).expect("flow label")
}

/// One direction of a circuit and the metrics of the relay that serves it.
struct Direction {
    adapter: VpnAdapter,
    metrics: Arc<Metrics>,
}

impl Direction {
    fn new(cover: VpnCoverTrafficConfig) -> Self {
        let metrics = Arc::new(Metrics::new());
        let overlay = VpnOverlay::from_config(VpnConfig {
            cover,
            ..VpnConfig::default()
        });
        Self {
            adapter: VpnAdapter::new(VpnSession::from_parts(Arc::clone(&metrics)), overlay),
            metrics,
        }
    }

    fn without_cover() -> Self {
        Self::new(VpnCoverTrafficConfig {
            enabled: false,
            ..VpnCoverTrafficConfig::default()
        })
    }

    fn bridge(&self) -> VpnBridge {
        VpnBridge::new(self.adapter.clone(), CIRCUIT, flow_label(6)).expect("cover seed")
    }

    /// Read one cell of the circuit from the front of `wire`.
    async fn read(&self, wire: &mut &[u8]) -> Result<VpnCellV1, VpnFrameIoError> {
        let mut frame = VpnPaddedCellV1::zeroed();
        self.adapter
            .read_bound_ingress_into(wire, &mut frame, CIRCUIT, flow_label(6))
            .await
            .map(VpnCellV1::from)
    }

    /// Padded data cell as a peer sends it.
    fn cell(&self, circuit_id: [u8; 16], flow_label: VpnFlowLabelV1, sequence: u64) -> Vec<u8> {
        let flags = VpnCellFlagsV1::new(false, false, false, false);
        let overlay = self.adapter.overlay();
        let cell = overlay
            .data_cell(circuit_id, flow_label, sequence, 0, flags, vec![0xCA; 12])
            .expect("data cell");
        let padded = overlay.pad_cell(cell).expect("padded cell");
        VpnPaddedCellV1::as_ref(&padded.frame).to_vec()
    }
}

#[tokio::test]
async fn cover_and_data_share_one_sequence_and_are_counted_apart() {
    // At 1,000 permille and a burst cap of one, every data cell follows a cover cell.
    let cover = || VpnCoverTrafficConfig {
        enabled: true,
        cover_to_data_per_mille: 1_000,
        heartbeat_ms: 1,
        max_cover_burst: 1,
        max_jitter_millis: 1,
    };
    let (sender, receiver) = (Direction::new(cover()), Direction::new(cover()));
    let mut bridge = sender.bridge();
    let max = VpnCellV1::max_payload_len();
    let (mut sequence, mut data_frames, mut data_bytes) = (0, 0, 0);
    for len in [0, max, max + 1, 0, 3 * max + 7] {
        let buffer: Vec<u8> = (0..=u8::MAX).cycle().take(len).collect();
        let mut wire = Vec::new();
        let sent = bridge
            .send_buffer(&mut wire, &buffer)
            .await
            .expect("send buffer");
        assert_eq!(sent.data_frames, len.div_ceil(max), "{len} bytes");
        assert_eq!(sent.cover_frames, sent.data_frames, "{len} bytes");
        assert_eq!(wire.len(), 2 * sent.data_frames * VPN_CELL_LEN);
        let (mut rest, mut received) = (wire.as_slice(), Vec::new());
        for _ in 0..sent.data_frames {
            for class in [VpnCellClassV1::Cover, VpnCellClassV1::Data] {
                let cell = receiver.read(&mut rest).await.expect("cell");
                assert_eq!(
                    (cell.header.class, cell.header.sequence, cell.header.ack),
                    (class, sequence, 0)
                );
                assert!(class == VpnCellClassV1::Data || cell.payload.is_empty());
                sequence += 1;
                received.extend_from_slice(&cell.payload);
            }
        }
        assert_eq!(received, buffer, "{len} bytes");
        data_frames += sent.data_frames as u64;
        data_bytes += len as u64;
    }
    assert!(data_frames > 0);
    let sent = sender.metrics.snapshot();
    assert_eq!(
        (sent.vpn_data_egress_frames, sent.vpn_cover_egress_frames),
        (data_frames, data_frames)
    );
    assert_eq!(
        (sent.vpn_data_egress_bytes, sent.vpn_cover_egress_bytes),
        (data_bytes, 0)
    );
    assert_eq!((sent.vpn_ingress_frames, sent.vpn_ingress_bytes), (0, 0));
    let received = receiver.metrics.snapshot();
    assert_eq!(
        (
            received.vpn_data_ingress_frames,
            received.vpn_cover_ingress_frames
        ),
        (data_frames, data_frames)
    );
    assert_eq!(
        (
            received.vpn_data_ingress_bytes,
            received.vpn_cover_ingress_bytes
        ),
        (data_bytes, 0)
    );
    assert_eq!(
        (received.vpn_egress_frames, received.vpn_egress_bytes),
        (0, 0)
    );
}

#[tokio::test]
async fn a_buffer_is_split_at_the_cell_size() {
    let direction = Direction::without_cover();
    let max = VpnCellV1::max_payload_len();
    let mut wire = Vec::new();
    let sent = direction
        .bridge()
        .send_buffer(&mut wire, &vec![0xDE; max + 5])
        .await
        .expect("send buffer");
    assert_eq!((sent.data_frames, sent.cover_frames), (2, 0));
    let mut rest = wire.as_slice();
    for (sequence, len) in [(0, max), (1, 5)] {
        let cell = direction.read(&mut rest).await.expect("cell");
        assert_eq!(cell.header.sequence, sequence);
        assert_eq!(cell.payload, vec![0xDE; len]);
    }
    assert!(rest.is_empty());
    let snapshot = direction.metrics.snapshot();
    assert_eq!(snapshot.vpn_cover_frames, 0);
    assert_eq!(snapshot.vpn_data_egress_bytes, max as u64 + 5);
}

#[tokio::test]
async fn control_cells_are_counted_apart_from_traffic() {
    let direction = Direction::without_cover();
    let mut wire = Vec::new();
    direction
        .bridge()
        .send_control(&mut wire, vec![0xBB; 5])
        .await
        .expect("send control cell");
    let cell = direction
        .read(&mut wire.as_slice())
        .await
        .expect("control cell");
    assert_eq!(cell.header.class, VpnCellClassV1::Control);
    assert_eq!(cell.payload, vec![0xBB; 5]);
    let snapshot = direction.metrics.snapshot();
    assert_eq!((snapshot.vpn_frames, snapshot.vpn_bytes), (0, 0));
    assert_eq!(
        (
            snapshot.vpn_control_egress_frames,
            snapshot.vpn_control_egress_bytes
        ),
        (1, 5)
    );
    assert_eq!(
        (
            snapshot.vpn_control_ingress_frames,
            snapshot.vpn_control_ingress_bytes
        ),
        (1, 5)
    );
}

#[tokio::test]
async fn a_truncated_cell_is_refused_and_not_counted() {
    let direction = Direction::without_cover();
    let cell = direction.cell(CIRCUIT, flow_label(6), 5);
    let error = direction
        .read(&mut &cell[..64])
        .await
        .expect_err("a part of a cell");
    assert!(matches!(
        error,
        VpnFrameIoError::FrameLength {
            expected: VPN_CELL_LEN,
            actual: 64
        }
    ));
    let snapshot = direction.metrics.snapshot();
    assert_eq!((snapshot.vpn_frames, snapshot.vpn_bytes), (0, 0));
}

#[tokio::test]
async fn cells_of_a_foreign_session_are_refused_before_accounting() {
    let direction = Direction::without_cover();
    for foreign in [
        direction.cell([0x66; 16], flow_label(6), 0),
        direction.cell(CIRCUIT, flow_label(7), 0),
    ] {
        let error = direction
            .read(&mut foreign.as_slice())
            .await
            .expect_err("a foreign cell must fail closed");
        assert!(matches!(error, VpnFrameIoError::SessionBindingMismatch));
        let snapshot = direction.metrics.snapshot();
        assert_eq!(
            (snapshot.vpn_ingress_frames, snapshot.vpn_ingress_bytes),
            (0, 0)
        );
    }
    let valid = direction.cell(CIRCUIT, flow_label(6), 0);
    let cell = direction
        .read(&mut valid.as_slice())
        .await
        .expect("the refused cells must not use up the sequence");
    assert_eq!(cell.payload, vec![0xCA; 12]);
    let snapshot = direction.metrics.snapshot();
    assert_eq!(
        (snapshot.vpn_ingress_frames, snapshot.vpn_ingress_bytes),
        (1, 12)
    );
}

#[tokio::test]
async fn a_repeated_or_earlier_sequence_is_refused() {
    // The largest sequence must not start the count again.
    for (last, actual) in [(10, 10), (10, 9), (u64::MAX, 0)] {
        let direction = Direction::without_cover();
        let first = direction.cell(CIRCUIT, flow_label(6), last);
        direction
            .read(&mut first.as_slice())
            .await
            .expect("first cell");
        let repeated = direction.cell(CIRCUIT, flow_label(6), actual);
        let error = direction
            .read(&mut repeated.as_slice())
            .await
            .expect_err("a sequence that does not increase");
        let expected = VpnCellError::NonMonotonicSequence { last, actual };
        assert!(
            matches!(
                &error,
                VpnFrameIoError::SessionState(VpnSessionStateError::Cell(refused))
                    if *refused == expected
            ),
            "{error:?}"
        );
        assert_eq!(direction.metrics.snapshot().vpn_ingress_frames, 1);
    }
}

/// `specs/soranet_vpn.md` documents this throughput for the default configuration.
#[tokio::test(start_paused = true)]
async fn full_packets_reach_the_documented_throughput() {
    const PACKET_BYTES: usize = 1_280;
    const PACKETS: usize = 61_035;
    let direction = Direction::new(VpnCoverTrafficConfig::default());
    let mut bridge = direction.bridge();
    // A packet travels with its two-byte length.
    let packet = vec![0x45; 2 + PACKET_BYTES];
    let start = tokio::time::Instant::now();
    for _ in 0..PACKETS {
        bridge
            .send_buffer(&mut tokio::io::sink(), &packet)
            .await
            .expect("packet");
    }
    let megabits_per_sec =
        (PACKETS * PACKET_BYTES * 8) as f64 / start.elapsed().as_secs_f64() / 1_000_000.0;
    assert!(
        (62.0..63.0).contains(&megabits_per_sec),
        "measured {megabits_per_sec} Mbit/s"
    );
}
